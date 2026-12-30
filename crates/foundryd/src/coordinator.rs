//! The priority order and the shared settings sequence.
//!
//! [`acting`] says which machine holds the coordinator role: the first machine in the priority
//! order that this machine can reach. Only that machine numbers edits to the shared settings
//! ([`numbered`]); every other machine forwards an edit to it. Copies of the settings meet
//! through [`merge()`], one setting at a time, so a machine never loses an edit it has not
//! passed on yet, and every machine reaches the same result whatever order copies arrive in.
//!
//! "Later" is the higher number, never wall time: of two edits to one setting the higher
//! stamp holds ([`Stamp`]'s order). Two stamps conflict only when neither copy has seen the
//! other's, which is two sides of a split each editing the setting. A conflict leaves a
//! "setting overwritten" item, itself a setting, holding both values. One exception: a machine
//! removed from the machine list stays removed, so its removal holds over any later entry for
//! it, and a removed machine is never listed again ([`SharedSettings::is_removed`]).
//!
//! An edit is sent under an [`EditId`] its sender picks, and the acting machine answers it with
//! an [`Outcome`]: numbered, with its stamp, or refused. The sender keeps the edit until the
//! answer, or a copy of the settings that holds the id's stamp ([`remember`]), arrives, and
//! sends it again when the link or the role moves. An id is numbered once by any machine that
//! holds the copy that numbered it, so its sender learns what became of the edit; two sides of
//! a split that cannot reach each other can still number it once each.
//!
//! A machine reports an edit refused, or failed with a store error, only when no machine can
//! have numbered its id ([`may_refuse`], the one place that decides). Otherwise the outcome is
//! the stamp, or [`CoordinatorError::NoAnswer`] when [`KEEP_FORWARDED`] passes without it. So a
//! sender's refusal is final only when the edit went to one machine, whose own copy holds every
//! id it numbered; once an edit went to two, a refusal from either is ignored, as the other may
//! have numbered it. What a machine knows of an id ([`Known`]: who it sent it to, the answer)
//! outlasts the task that sent it by [`KEEP_FORWARDED`], so an edit sent again is judged on it.
//!
//! The edits one machine forwards are sent on, and numbered, in the order they arrived, also
//! when sent again ([`in_turn`]), so of two edits to one setting the later one holds.
//!
//! The acting machine checks the project rules as it numbers an edit, against its own copy and
//! store ([`breaks`]): it refuses a new project whose name another project has, and the removal
//! of a project its store holds a live workspace of, with [`CoordinatorError::Conflict`], which
//! [`may_refuse`] governs as any refusal. It refuses an entry for a machine its copy shows
//! removed the same way. Two sides of a split each number their own edits, so
//! neither check holds across a split. An edit with no id is checked only for the settings it
//! keeps ([`edit_rules::keep_unnamed`]): nobody answers it, so a refusal is logged here.
//!
//! [`Coordinator`] runs this on a machine. Record links hand it every copy of the settings a
//! peer sends and every edit forwarded to this machine ([`crate::sync::Peers::coordinate`]).
//! A machine that comes to act numbers nothing until it has taken a copy from every other
//! machine it can reach, so a returning machine catches up before it edits; an edit that
//! reaches it before then waits, at most [`OFFLINE_AFTER`].
//!
//! Host settings ([`SettingKey::is_host`]) are numbered like any setting, but a machine before
//! [`HOSTS_SINCE`](foundry_proto::messages::HOSTS_SINCE) cannot read them: its copy has none
//! ([`SharedSettings::for_protocol`]), a copy it sends back leaves the ones held here as they are
//! ([`keep_family`]), whether a side had seen the other's edit of one is read from the host edits
//! each copy includes (`merge::family_seen`), and an edit of one is not sent to an acting machine
//! whose last copy came on a link in an older protocol ([`Coordinator::uncarried`]).
//!
//! Scheduled tasks ([`SettingKey::is_schedule`]) follow the same pattern from [`SCHEDULES_SINCE`]:
//! [`keep_family`], `merge::family_seen` and a refusal to pass an edit of one to an
//! acting machine before it. [`breaks`] judges their five edits, reads the [`WallClock`] for a
//! create, a resume and a change of time, and rewrites each accepted create, pause, fired or
//! change edit to a [`Edit::CreateSchedule`] with the whole value, and [`merge()`] keeps the
//! later `fired` of two copies and never brings a removed schedule back.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{HostRun, IdentityKey, Power, Provider, UnendedRun};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, WorkspaceId};
use foundry_proto::messages::{
    ALLOWED_MACHINES_SINCE, AWAY_SINCE, DIRECTOR_SETTINGS_SINCE, POOL_SINCE,
    PROJECT_DEFAULTS_SINCE, PROJECT_MODEL_SINCE, QUEUE_RECORD_SINCE, RE_ADDS_SINCE,
    RELAY_TURNS_SINCE, SCHEDULE_CHANGES_SINCE, SCHEDULE_EFFORT_SINCE,
};
#[cfg(test)]
use foundry_proto::messages::{
    HOST_GATES_SINCE, HOSTS_SINCE, LESSONS_SINCE, MIN_PROTOCOL, OVERFLOW_SINCE, SCHEDULES_SINCE,
    SKILLS_SINCE,
};
use foundry_proto::record::{Record, Workspace};
use foundry_proto::settings::{
    Edit, EditId, Family, Machine, Outcome, ReAddId, Returned, SettingKey, SettingValue,
    SharedSettings, Stamp, StampKey,
};
use foundry_proto::units::EpochMs;
use tokio::time::Instant;

use crate::accounts::{NotOrdered, Orders};
use crate::factory::vims::Listed;
use crate::factory::vims::Vims;
use crate::factory::vims::admission::{Book, Count, Grant, Placed, Reply, RoomAsk};
use crate::factory::vims::relay::keys::{WorkspaceStep, create_key_of, workspace_key};
use crate::factory::vims::relay::manual::{refusal_state, taken};
use crate::factory::vims::rules::{self, Refusal, VimsAsk, field};
use crate::factory::{ActingCoordinator, Answering};
use crate::lessons::{Edits, NotAdded};
use crate::lock::lock;
use crate::schedule::{Fires, NotFired};
use crate::store::{Store, StoreError};
use crate::sync::{Coordinates, OFFLINE_AFTER, Peers, Unsent, on_store};
use crate::wall::{SystemWall, WallClock};
pub(crate) use crate::workspaces::fold;
pub(crate) use edit_rules::{
    ANTIGRAVITY_HAS_NO_ACCOUNTS, GROK_ACCOUNT_IS_ONE_MACHINES, agent_name, codex_behind,
    fill_unnamed,
};
use futures::future::BoxFuture;

mod edit_rules;
mod merge;

use edit_rules::{
    Held, LESSON_ROLLOUT, breaks, changes_defaults, changes_director, changes_machines,
    changes_merge_queue, changes_model, changes_pool, changes_schedule, changes_schedule_effort,
    changes_schedule_limit, codex_listing_refusal, held_back_for_codex, held_back_for_defaults,
    held_back_for_director, held_back_for_machines, held_back_for_merge_queue, held_back_for_model,
    held_back_for_pool, held_back_for_relay, held_back_for_schedule_change,
    held_back_for_schedule_effort, held_back_for_schedule_limit, held_pool, keep_defaults,
    keep_schedule_effort, keep_unnamed, passed_on_refusal_of, relay_refusal, template_of,
    turns_relay_on, unseeded_refusal,
};
#[cfg(test)]
use merge::with_copy;
#[cfg(test)]
use merge::{NUMBERED_KEPT, same_settings, stamp};
use merge::{Value, defaults_of, known, normalized, put, vouch, with_copy_among};
pub use merge::{keep_family, keep_keys, merge, numbered, remember};

const MANUAL_UNSIZED_VCPU: u32 = 4;

/// How often an edit that waits looks again.
const STEP: Duration = Duration::from_millis(100);

/// How long an edit sent to the acting machine waits for an answer or its stamp, from when it
/// was made or arrived. It is also how long an edit a peer forwarded is kept, from when it
/// arrived, while this machine cannot send it to the machine it takes to act: no link to it is
/// open, or its links speak a protocol that does not carry the edit. A machine silent for
/// [`OFFLINE_AFTER`] is no longer reachable, so by twice that the role has moved to one this
/// machine can reach, unless the acting machine is reachable and older.
const KEEP_FORWARDED: Duration = OFFLINE_AFTER.saturating_mul(2);

/// How many times a turn-on is checked with Vims before it is refused for the project changing
/// under it each time ([`Coordinator::number`]).
const ASKS: usize = 3;

/// How long the calls to Vims for one turn-on may take together, all the asks of one numbering
/// included. An edit may have waited [`OFFLINE_AFTER`] before it is numbered, and its sender
/// gives up [`KEEP_FORWARDED`] after it arrived, twice that, so what is left when Vims is asked
/// is at least [`OFFLINE_AFTER`]. This sits well under it, so a slow Vims is answered with a
/// refusal the sender sees, not with the silence of [`CoordinatorError::NoAnswer`], which leaves
/// open whether the edit was numbered.
const ASK_LIMIT: Duration = Duration::from_secs(10);

/// Why an edit was not made.
#[derive(Debug, thiserror::Error)]
pub enum CoordinatorError {
    #[error("no link to {0}, the acting coordinator, is open, so the edit was not sent")]
    NotLinked(MachineId),
    /// The acting machine's link speaks a protocol older than the edit needs: one before a
    /// [`Family`]'s [`Family::since`] carries no setting of that family (factory, host, schedule,
    /// skill, lesson or account).
    #[error("{acting}, the acting coordinator, speaks protocol {speaks}, {}", older(*speaks))]
    Older { acting: MachineId, speaks: u16 },
    /// The edit was refused. `field` is the key of the field of the edited setting it names,
    /// when it names one ([`rules::field`]).
    #[error("the edit was refused: {reason}")]
    Refused {
        reason: String,
        field: Option<String>,
    },
    /// The edit breaks a project rule. `field` is as it is for [`CoordinatorError::Refused`].
    #[error("the edit breaks a project rule: {reason}")]
    Conflict {
        reason: String,
        field: Option<String>,
        runs: Vec<UnendedRun>,
    },
    #[error("{sentence}")]
    RefusedInFull { sentence: String, conflict: bool },
    #[error(
        "no answer came from {acting}, the acting coordinator, within {KEEP_FORWARDED:?}; the \
         edit may or may not have been numbered"
    )]
    NoAnswer { acting: MachineId },
    #[error("the edit cannot be written, so it was not sent: {0}")]
    Unwritable(serde_json::Error),
    #[error(
        "an edit {from} forwarded was dropped: {KEEP_FORWARDED:?} after it arrived this \
         machine still cannot send it to {acting}, which acts as it sees it"
    )]
    Unsettled { from: MachineId, acting: MachineId },
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Why an acting machine that speaks `speaks` was not sent an edit, for
/// [`CoordinatorError::Older`].
fn older(speaks: u16) -> String {
    let mut missing: Vec<Family> = Family::ALL
        .into_iter()
        .filter(|family| family.since() > speaks)
        .collect();
    if missing.is_empty() {
        missing.extend(Family::ALL.last());
    }
    let names: Vec<String> = missing.iter().map(|f| f.name().to_owned()).collect();
    let whens: Vec<String> = missing
        .iter()
        .enumerate()
        .map(|(at, family)| {
            let since = family.since();
            let noun = older_noun(*family);
            if at == 0 {
                format!("{noun} can be edited once the acting coordinator speaks protocol {since}")
            } else {
                format!("{noun} once it speaks protocol {since}")
            }
        })
        .collect();
    format!(
        "which does not carry {} settings, so the edit was not sent; {}",
        listed(&names, "or"),
        listed(&whens, "and")
    )
}

fn older_noun(family: Family) -> &'static str {
    match family {
        Family::Factory => "a factory setting",
        Family::Host => "a host setting",
        Family::Schedule => "a schedule",
        Family::Skill => "a skill",
        Family::Lesson => "a lesson",
        Family::Account => "an account setting",
        Family::Director => "a Director setting",
        Family::Learning => "a learning",
        Family::Pause => "a machine pause",
        Family::Council => "a council setting",
        Family::Away => "a notification setting",
        Family::Codex => "a Codex account setting",
        Family::Queue => "a merge queue setting",
        Family::Dismissed => "a dismissed card",
        Family::FleetLimits => "a fleet limit",
    }
}

fn listed(items: &[String], last: &str) -> String {
    match items {
        [rest @ .., final_item] if !rest.is_empty() => {
            format!("{} {last} {final_item}", rest.join(", "))
        }
        _ => items.join(", "),
    }
}

/// Why an edit of `setting` is not passed on to `acting`, which speaks protocol `speaks`: the
/// fixed phrase a refused forwarded edit carries. It names no setting value.
fn passed_on_refusal(setting: &SettingKey, acting: MachineId, speaks: u16) -> String {
    let family = setting.family().unwrap_or(Family::Factory);
    let (what, needs) = (family.name(), family.since());
    let article = match family {
        Family::Account => "an",
        Family::Factory
        | Family::Host
        | Family::Schedule
        | Family::Skill
        | Family::Lesson
        | Family::Director
        | Family::Council
        | Family::Learning
        | Family::Pause
        | Family::Away
        | Family::Codex
        | Family::Queue
        | Family::Dismissed
        | Family::FleetLimits => "a",
    };
    format!(
        "cannot pass {article} {what} setting on to {acting}, the acting coordinator, which \
         speaks protocol {speaks}: {what} settings need protocol {needs}"
    )
}

/// This machine's part in the coordinator role: it numbers edits while it acts, forwards them
/// while another machine does, and merges every copy of the settings a peer sends.
pub struct Coordinator {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    /// The machines this one has taken a copy of the settings from, and when it last took one.
    /// Each link sends its copy before anything else, so a machine is in here by the time it
    /// is heard from. Written and read for a waiting edit under the store's lock, with the
    /// settings, so a copy counted here is always in the settings read with it.
    taken: Arc<Mutex<BTreeMap<MachineId, Instant>>>,
    /// The protocol of the link each machine's last copy of the settings came on, kept until its
    /// next copy. A machine is never heard from on a link before its copy is taken, so this holds
    /// every reachable machine; while a machine links again in another protocol, it holds the old
    /// one until the first copy on the new link.
    speaks: Mutex<BTreeMap<MachineId, u16>>,
    /// When this machine started. Until every listed machine's copy is in, or
    /// [`OFFLINE_AFTER`] has passed, its own copy may be an old one.
    started: Instant,
    /// The forwarded edits with a task queued or running, so an edit sent again while its first
    /// copy waits is not made twice, and edits from one machine go in the order they arrived.
    queue: Mutex<Queue>,
    /// What this machine knows of each id it waits on, or waited on within [`KEEP_FORWARDED`].
    known: Mutex<BTreeMap<EditId, Known>>,
    /// The Vims this machine asks before it numbers a turn-on ([`breaks`]). With none, a turn-on
    /// that reaches the checks Vims answers is refused.
    vims: Option<Arc<dyn Vims>>,
    /// How long the calls to Vims for one turn-on may take together: [`ASK_LIMIT`].
    ask_limit: Duration,
    /// The wall clock a schedule edit is judged by ([`breaks`]): the system's, unless given.
    wall: Arc<dyn WallClock>,
    grants: Mutex<Book>,
    creates: Mutex<CreateMemory>,
}

impl Coordinator {
    pub fn new(me: MachineId, store: Arc<Mutex<Store>>, peers: Peers) -> Self {
        let speaks = kept(&store);
        Self {
            me,
            store,
            peers,
            taken: Arc::new(Mutex::new(BTreeMap::new())),
            speaks: Mutex::new(speaks),
            started: Instant::now(),
            queue: Mutex::new(Queue::default()),
            known: Mutex::new(BTreeMap::new()),
            vims: None,
            ask_limit: ASK_LIMIT,
            wall: Arc::new(SystemWall),
            grants: Mutex::new(Book::default()),
            creates: Mutex::new(CreateMemory::default()),
        }
    }

    /// The coordinator giving the calls to Vims for one turn-on `limit` in place of [`ASK_LIMIT`],
    /// for tests.
    #[cfg(test)]
    fn with_ask_limit(mut self, limit: Duration) -> Self {
        self.ask_limit = limit;
        self
    }

    /// The coordinator asking `vims` whether a project may be turned onto it.
    pub fn with_vims(mut self, vims: Arc<dyn Vims>) -> Self {
        self.vims = Some(vims);
        self
    }

    /// The coordinator judging schedule edits by `wall` in place of the system's clock.
    pub fn with_wall_clock(mut self, wall: Arc<dyn WallClock>) -> Self {
        self.wall = wall;
        self
    }

    pub fn room(&self, ask: RoomAsk) -> Reply {
        let reply = lock(&self.grants).ask(ask.clone());
        self.note_ask(&ask, reply.granted);
        reply
    }

    fn note_ask(&self, ask: &RoomAsk, granted: bool) {
        if let Some((workspace, attempt)) = create_key_of(&ask.key) {
            let mut memory = lock(&self.creates);
            let asked = memory.asked.entry(workspace).or_insert(0);
            *asked = (*asked).max(attempt);
            if granted {
                memory.grant(workspace, attempt);
            }
        }
    }

    pub async fn room_now(&self, ask: RoomAsk) -> Result<Reply, StoreError> {
        let limit = rules::vcpu_limit(&self.held().await?);
        let reply = {
            let mut book = lock(&self.grants);
            book.limit_to(limit);
            book.ask(ask.clone())
        };
        self.note_ask(&ask, reply.granted);
        Ok(reply)
    }

    pub fn grant_room(
        &self,
        records: &[HostRun],
        vims: Option<&dyn Vims>,
        vcpu_limit: u32,
        now: Duration,
    ) -> Vec<Grant> {
        let (in_flight, known, drops) = {
            let mut book = lock(&self.grants);
            if book.idle() {
                book.forget_count();
                return Vec::new();
            }
            (book.in_flight(now), book.known_settled(), book.drops())
        };
        let (listing, unlisted) = match vims {
            None => (
                None,
                Some(
                    "the acting coordinator holds no Vims token, so it cannot tell which \
                     workspaces run"
                        .to_owned(),
                ),
            ),
            Some(vims) => match vims.list() {
                Ok(listing) => (Some(listing), None),
                Err(error) => {
                    tracing::warn!(
                        "coordinator: the Vims listing for room failed: {}",
                        crate::secrets::redact(&error.to_string())
                    );
                    (None, None)
                }
            },
        };
        let mut count = Count::read(records, listing.as_deref());
        count.unlisted = unlisted;
        self.count_manual(&mut count, listing.as_deref(), vims, &in_flight);
        if let Some(vims) = vims {
            count.show_ending(vims);
        }
        let settings = lock(&self.store).settings().ok();
        let mut sizes: BTreeMap<String, Option<u32>> = BTreeMap::new();
        count.size_unsized(
            |run, role| {
                let name = template_of(settings.as_ref()?, run.repo(), role)?;
                *sizes.entry(name.clone()).or_insert_with(|| {
                    vims.and_then(|vims| vims.template(&name).ok())
                        .and_then(|template| template.vcpu)
                })
            },
            vcpu_limit,
        );
        let evident = count.settle(vims, &known, &in_flight);
        let mut settled = known;
        settled.extend(
            evident
                .iter()
                .filter(|key| !count.ended_since_listing.contains(*key))
                .cloned(),
        );
        let mut book = lock(&self.grants);
        if book.drops() != drops {
            return Vec::new();
        }
        book.remember_settled(evident);
        book.keep_settled(|key| count.calls.contains_key(key));
        let granted = book.pass(&count, &settled, vcpu_limit, now);
        drop(book);
        let mut memory = lock(&self.creates);
        for grant in &granted {
            if let Some((workspace, attempt)) = create_key_of(&grant.key) {
                memory.grant(workspace, attempt);
            }
        }
        granted
    }

    fn count_manual(
        &self,
        count: &mut Count,
        listing: Option<&[Listed]>,
        vims: Option<&dyn Vims>,
        in_flight: &HashSet<String>,
    ) {
        let held = match lock(&self.store).manual_workspaces() {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(
                    "coordinator: the manual workspaces for room were not read: {error}"
                );
                return;
            }
        };
        let mut memory = lock(&self.creates);
        let unmade: HashSet<WorkspaceId> = held
            .iter()
            .filter(|workspace| !workspace.removed && workspace.vims_id.is_none())
            .map(|workspace| workspace.workspace)
            .collect();
        memory
            .first
            .retain(|workspace, _| unmade.contains(workspace));
        memory
            .granted
            .retain(|workspace, _| unmade.contains(workspace));
        memory
            .asked
            .retain(|workspace, _| unmade.contains(workspace));
        for workspace in held.into_iter().filter(|workspace| !workspace.removed) {
            let name = workspace.workspace.to_string();
            let vcpu = workspace.vcpu.unwrap_or(MANUAL_UNSIZED_VCPU);
            let Some(id) = workspace.vims_id else {
                memory.count(count, vims, in_flight, workspace.workspace, &name, vcpu);
                continue;
            };
            let key = workspace_key(workspace.workspace, &WorkspaceStep::Create, 1);
            count.calls.insert(key.clone(), (name.clone(), vcpu));
            count.done.insert(key);
            let power = listing.map_or(Power::Unknown, |listing| {
                listing
                    .iter()
                    .find(|listed| listed.vims_id == id)
                    .map_or(Power::Stopped, |listed| listed.power)
            });
            count.workspaces.push(Placed {
                workspace: name,
                vcpu,
                power,
                last: power,
            });
        }
    }

    pub fn drop_room(&self) {
        lock(&self.grants).drop_all();
    }

    /// The machine that holds the role, as this machine sees it now.
    pub async fn acting(&self) -> Result<MachineId, StoreError> {
        let held = self.held().await?;
        Ok(acting(&held.priority, &self.peers.online()))
    }

    /// Makes `edit` and returns its stamp. On the acting machine it is numbered once this
    /// machine has caught up, or after [`OFFLINE_AFTER`]. On any other machine it is sent to the
    /// acting one under a new [`EditId`], and this waits for the answer or for a copy of the
    /// settings that holds the stamp, sending it again to whichever machine acts when the link
    /// closes or the role moves. It fails with the refusal's reason when the one machine it was
    /// sent to refuses it; with [`CoordinatorError::NoAnswer`] when [`KEEP_FORWARDED`] passes
    /// with neither an answer nor the stamp, whatever else failed since it was sent, or when it
    /// went to two machines and one refused; and with an error that says nothing was sent when
    /// no link to the acting machine is open or it speaks a protocol that does not answer
    /// edits, when the edit cannot be written, or when the store fails before any send.
    pub async fn edit(&self, edit: Edit) -> Result<Stamp, CoordinatorError> {
        self.edit_as(EditId::random(), edit).await
    }

    pub async fn edit_as(&self, id: EditId, edit: Edit) -> Result<Stamp, CoordinatorError> {
        self.run_edit(None, Instant::now(), id, edit).await
    }

    /// Takes the answer to the edit sent under `id`, when this machine knows the id ([`Known`]).
    /// An answer to an id it does not know is dropped.
    pub(crate) fn take_answer(&self, id: EditId, outcome: Outcome) {
        if let Some(known) = self.known().get_mut(&id) {
            // A stamp from any machine settles the edit, so it replaces a refusal.
            if known.answer.is_none() || matches!(outcome, Outcome::Numbered { .. }) {
                known.answer = Some(outcome);
            }
        }
    }

    /// Merges a copy of the settings `peer` sent into the held copy ([`with_copy`]).
    pub(crate) async fn take_settings(
        &self,
        peer: MachineId,
        speak: u16,
        settings: SharedSettings,
    ) -> Result<(), StoreError> {
        let (took, at) = (Arc::clone(&self.taken), Instant::now());
        let (me, online) = (self.me, self.peers.online());
        let speaks = {
            let mut speaks = lock(&self.speaks);
            speaks.insert(peer, speak);
            speaks.clone()
        };
        on_store(&self.store, move |store| {
            let held = store.settings()?;
            let (merged, refused) = with_copy_among(&held, speak, settings, &speaks);
            let merged = match acting(&merged.priority, &online) == me {
                true => normalized(&merged, me).unwrap_or(merged),
                false => merged,
            };
            if !refused.is_empty() {
                let refused: Vec<String> = refused.iter().map(ToString::to_string).collect();
                tracing::warn!(
                    "coordinator: keeps its own {} in place of the copy from {peer}, which speaks {speak}: the copy carries a factory settings change by a machine whose change or protocol is not known here",
                    refused.join(", ")
                );
            }
            if merged != held {
                store.apply_settings(merged)?;
            }
            lock(&took).insert(peer, at);
            if let Err(error) = note_link(store, peer, speak) {
                tracing::warn!(
                    "coordinator: cannot note that the link to {peer} speaks {speak}: {error}"
                );
            }
            Ok(())
        })
        .await
    }

    /// Makes an edit `peer` forwarded, in the background, so the link that carried it goes on
    /// reading while the edit waits. The edits one machine forwards are sent on, and numbered,
    /// in the order they arrived, also when sent again ([`in_turn`]), and each one's waits count
    /// from when it arrived, not from its turn. When the edit came with an `id`, `peer` is
    /// answered under it: numbered, or refused with a fixed reason that names no setting value.
    /// A refusal is final for its id: an edit sent again under it is refused again, for
    /// [`KEEP_FORWARDED`]. An edit sent again by the same machine while its first copy is queued
    /// or running is dropped: that copy answers. An edit with no id is passed on, or numbered
    /// here, with the settings it keeps filled in, and never answered.
    pub(crate) fn take_edit(self: Arc<Self>, peer: MachineId, id: Option<EditId>, edit: Edit) {
        let arrived = Instant::now();
        let Some(queued) = Queued::new(&self, peer, id) else {
            return;
        };
        tokio::spawn(async move {
            let Some(id) = id else {
                if let Err(error) = self.pass_on(&queued, arrived, edit).await {
                    tracing::warn!("coordinator: {error}");
                }
                return;
            };
            let outcome = match self.refusal(id) {
                Some(refused) => Some(refused),
                None => {
                    let result = self.run_edit(Some(&queued), arrived, id, edit).await;
                    if let Err(error) = &result {
                        tracing::warn!("coordinator: {error}");
                    }
                    outcome(result)
                }
            };
            if let Some(refused @ (Outcome::Refused { .. } | Outcome::RefusedInFull { .. })) =
                &outcome
            {
                self.remember_refusal(id, refused.clone());
            }
            // Only now may the next edit from `peer` go on: a copy of this id sees the refusal.
            drop(queued);
            if let Some(outcome) = outcome
                && !self.peers.send_answer(peer, id, outcome).await
            {
                tracing::warn!(
                    "coordinator: no link to {peer} took the answer to an edit it forwarded"
                );
            }
        });
    }

    /// What this machine knows of each id, without the ids it no longer keeps: those no task
    /// here waits on, whose last task ended [`KEEP_FORWARDED`] ago or more. A timeout, not an
    /// order of records, so the clock is fine here.
    fn known(&self) -> std::sync::MutexGuard<'_, BTreeMap<EditId, Known>> {
        let mut known = lock(&self.known);
        known.retain(|_, known| known.kept());
        known
    }

    /// The refusal this machine gave `id` within [`KEEP_FORWARDED`], if it did.
    fn refusal(&self, id: EditId) -> Option<Outcome> {
        self.known()
            .get(&id)
            .and_then(|known| known.refused.clone())
    }

    /// Notes that this machine answered `id` with `refused`: a refusal is final for its id.
    fn remember_refusal(&self, id: EditId, refused: Outcome) {
        let mut known = self.known();
        let known = known.entry(id).or_default();
        known.refused = Some(refused);
        if known.waiting == 0 {
            known.ended.get_or_insert_with(Instant::now);
        }
    }

    /// Whether the edit sent under `id`, which `from` forwarded or this machine's own when
    /// `None`, may be reported refused for `cause`, by what this machine knows of the id now
    /// ([`may_refuse`]).
    fn may_refuse(&self, id: EditId, from: Option<MachineId>, cause: Cause) -> bool {
        self.known()
            .get(&id)
            .is_some_and(|known| may_refuse(known, from.is_some(), cause))
    }

    /// A refusal from this machine for `why`: a fixed phrase built from machine ids only, never
    /// a store error's text or a setting value.
    fn refused(&self, why: &str) -> CoordinatorError {
        CoordinatorError::Refused {
            reason: format!("{} {why}", self.me),
            field: None,
        }
    }

    fn held_back(
        &self,
        edit: &Edit,
        acting: MachineId,
        speaks: u16,
        forwarded: bool,
        held: Held,
    ) -> CoordinatorError {
        let said = passed_on_refusal_of(edit, acting, speaks, held);
        if held_back_for_codex(speaks, held) {
            return CoordinatorError::RefusedInFull {
                sentence: said,
                conflict: false,
            };
        }
        if held_back_for_relay(edit, speaks) {
            return CoordinatorError::Refused {
                reason: format!("{} {said}", self.me),
                field: Some(field::RELAY.to_owned()),
            };
        }
        if forwarded
            || held_back_for_pool(edit, speaks, held)
            || held_back_for_director(edit, speaks, held)
            || held_back_for_machines(edit, speaks, held)
            || held_back_for_model(edit, speaks, held)
            || held_back_for_defaults(edit, speaks, held)
            || held_back_for_merge_queue(edit, speaks, held)
            || held_back_for_schedule_change(edit, speaks)
            || held_back_for_schedule_effort(edit, speaks, held)
            || held_back_for_schedule_limit(edit, speaks)
        {
            return self.refused(&said);
        }
        CoordinatorError::Older { acting, speaks }
    }

    /// A refusal from this machine of an edit that breaks a project rule: a fixed phrase,
    /// as [`Coordinator::refused`] builds, or the refusal's own sentence alone.
    fn conflict(&self, refusal: Refusal) -> CoordinatorError {
        if refusal.in_full {
            return CoordinatorError::RefusedInFull {
                sentence: refusal.why,
                conflict: true,
            };
        }
        CoordinatorError::Conflict {
            reason: format!("{} {}", self.me, refusal.why),
            field: refusal.field.map(str::to_owned),
            runs: refusal.runs,
        }
    }

    fn broke(
        &self,
        id: EditId,
        from: Option<MachineId>,
        sent: Sent,
        refusal: Refusal,
        logged: &mut bool,
    ) -> Option<CoordinatorError> {
        if self.may_refuse(id, from, Cause::Here) || (from.is_none() && sent.is_none()) {
            return Some(self.conflict(refusal));
        }
        if !*logged {
            *logged = true;
            tracing::warn!(
                "coordinator: an edit another machine may have numbered breaks a project rule \
                 here; waiting"
            );
        }
        None
    }

    /// Makes `edit`, sent under `id`, which `from` forwarded, or this machine's own when `None`;
    /// `arrived` is when it reached this machine. See [`Coordinator::run_edit`].
    #[cfg(test)]
    async fn edit_from(
        self: &Arc<Self>,
        from: Option<MachineId>,
        arrived: Instant,
        id: EditId,
        edit: Edit,
    ) -> Result<Stamp, CoordinatorError> {
        let queued = from.map(|from| Queued::new(self, from, Some(id)).expect("not queued yet"));
        self.run_edit(queued.as_ref(), arrived, id, edit).await
    }

    /// Makes `edit`, sent under `id`, which a peer forwarded as `queued`, or this machine's own
    /// when `None`; `arrived` is when it reached this machine. Only the acting machine numbers
    /// it, once caught up or [`OFFLINE_AFTER`] after it arrived, and it numbers an `id` once. A
    /// forwarded edit is sent, or numbered, only in its turn ([`in_turn`]).
    ///
    /// Every [`STEP`] it looks again. An answer to `id` settles it, and so does a copy of the
    /// settings that holds a stamp for `id`. Otherwise, while another machine acts, the edit is
    /// sent to it, and sent again when the link it went on closes or another machine acts
    /// ([`Coordinator::look`] says where it goes).
    ///
    /// It reports a refusal only when [`may_refuse`] allows it, and a store error only on this
    /// machine's own edit before it was ever sent. Otherwise a refusal and any store error are
    /// logged and it waits on, and [`KEEP_FORWARDED`] after it arrived it ends as
    /// [`CoordinatorError::NoAnswer`], naming the machine it went to last.
    async fn run_edit(
        &self,
        queued: Option<&Queued>,
        arrived: Instant,
        id: EditId,
        edit: Edit,
    ) -> Result<Stamp, CoordinatorError> {
        let from = queued.map(|queued| queued.peer);
        let _waiting = self.wait_on(id);
        // The acting machine this edit was last sent to, and the number of the link it went on.
        let mut sent: Sent = None;
        // The last read error and the last write error, and whether a refusal was ignored,
        // logged once each: a read that goes right does not clear a write that keeps failing.
        let mut read_logged: Option<String> = None;
        let mut write_logged: Option<String> = None;
        let mut ignored = false;
        let mut broke_logged = false;
        // What Vims said of this edit's turn-on, kept across the rounds so a refusal held back
        // does not ask Vims again every step.
        let mut asked: Option<(VimsAsk, Result<(), Refusal>)> = None;
        loop {
            let answered = self.known().get(&id).and_then(|known| known.answer.clone());
            if let Some(Outcome::Numbered { stamp }) = answered {
                return Ok(stamp);
            }
            let look = self.look(from, arrived).await;
            // A stamp in the held copy settles the id, whatever refusal came for it.
            if let Ok(look) = &look
                && let Some(stamp) = look.held.numbered.get(&id)
            {
                return Ok(self.settled(id, *stamp));
            }
            if let Some(refused) = answered.and_then(refused_with) {
                if self.may_refuse(id, from, Cause::Answered) {
                    return Err(refused);
                }
                if !ignored {
                    ignored = true;
                    tracing::warn!(
                        "coordinator: a refusal of an edit another machine may have numbered; \
                         waiting"
                    );
                }
            }
            // The error to report when the limit passes with nothing settled.
            let mut failed: Option<(StoreError, bool)> = None;
            match look {
                // A read that fails ends only this machine's own edit that was never sent.
                Err(error) if from.is_none() && sent.is_none() => return Err(error.into()),
                Err(error) => failed = Some((error, false)),
                Ok(look) => {
                    read_logged = None;
                    let edit = self.pool_kept(from, &look.held, edit.clone());
                    let edit = self.schedule_effort_kept(from, edit);
                    let (next, on) = match queued {
                        Some(queued) => queued.turn(look.next),
                        None => (look.next, None),
                    };
                    match next {
                        Next::Wait => {}
                        // A failed write here is a cause to refuse; a failed read says nothing
                        // of the id. Any other failure ends only this machine's own edit that
                        // was never sent; otherwise it is logged and tried again.
                        Next::Number => {
                            match self.number_with(Some(id), from, &edit, &mut asked).await {
                                Ok(stamp) => return Ok(self.settled(id, stamp)),
                                // A rule refusal follows the same rule as a failed write; this
                                // machine's own edit never sent fails with it.
                                Err(Unnumbered::Breaks(refusal)) => {
                                    if let Some(error) =
                                        self.broke(id, from, sent, refusal, &mut broke_logged)
                                    {
                                        return Err(error);
                                    }
                                }
                                Err(Unnumbered::Store { error, write }) => {
                                    if write && self.may_refuse(id, from, Cause::Here) {
                                        return Err(self.refused("could not store it"));
                                    }
                                    if from.is_none() && sent.is_none() {
                                        return Err(error.into());
                                    }
                                    failed = Some((error, write));
                                }
                            }
                        }
                        Next::Send(acting) => {
                            let on_its_way = sent.is_some_and(|(to, link)| {
                                to == acting && self.peers.is_open(acting, link)
                            });
                            if !on_its_way {
                                match self.project_factory_kept(from, &look.held, edit) {
                                    Err(refusal) => {
                                        if let Some(error) =
                                            self.broke(id, from, sent, refusal, &mut broke_logged)
                                        {
                                            return Err(error);
                                        }
                                    }
                                    Ok(edit) => {
                                        let uncarried = self.uncarried(
                                            acting,
                                            &edit,
                                            Held::of(&look.held, &edit),
                                        );
                                        let result = match uncarried {
                                            Some(speaks) => Err(Unsent::Older(speaks)),
                                            None => {
                                                self.peers
                                                    .send_edit(acting, Some(id), &edit, on)
                                                    .await
                                            }
                                        };
                                        match result {
                                            Ok(link) => {
                                                sent = Some((acting, link));
                                                self.sent_to(id, acting);
                                                if let Some(queued) = queued {
                                                    queued.sent(acting, link);
                                                }
                                            }
                                            Err(Unsent::Unwritable(_))
                                                if self.may_refuse(id, from, Cause::Here) =>
                                            {
                                                return Err(self
                                                    .refused("could not write it to pass it on"));
                                            }
                                            Err(Unsent::Unwritable(error)) => {
                                                return Err(CoordinatorError::Unwritable(error));
                                            }
                                            Err(Unsent::Older(speaks))
                                                if uncarried.is_some()
                                                    && self.may_refuse(id, from, Cause::Here) =>
                                            {
                                                return Err(self.held_back(
                                                    &edit,
                                                    acting,
                                                    speaks,
                                                    true,
                                                    Held::of(&look.held, &edit),
                                                ));
                                            }
                                            Err(Unsent::NotLinked)
                                                if sent.is_none() && from.is_none() =>
                                            {
                                                return Err(CoordinatorError::NotLinked(acting));
                                            }
                                            Err(Unsent::Older(speaks))
                                                if sent.is_none() && from.is_none() =>
                                            {
                                                return Err(self.held_back(
                                                    &edit,
                                                    acting,
                                                    speaks,
                                                    false,
                                                    Held::of(&look.held, &edit),
                                                ));
                                            }
                                            Err(Unsent::NotLinked | Unsent::Older(_)) => {}
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if look.waited >= KEEP_FORWARDED && failed.is_none() {
                        return Err(match (sent, from) {
                            (Some((to, _)), _) => CoordinatorError::NoAnswer { acting: to },
                            (None, Some(_)) if self.may_refuse(id, from, Cause::Here) => self
                                .refused(&format!(
                                    "could not send it to {}, the acting coordinator",
                                    look.acting
                                )),
                            (None, Some(from)) => CoordinatorError::Unsettled {
                                from,
                                acting: look.acting,
                            },
                            (None, None) => CoordinatorError::NotLinked(look.acting),
                        });
                    }
                }
            }
            if let Some((error, write)) = failed {
                let text = error.to_string();
                let logged = if write {
                    &mut write_logged
                } else {
                    &mut read_logged
                };
                if logged.as_ref() != Some(&text) {
                    tracing::warn!("coordinator: {text}; looking again");
                    *logged = Some(text);
                }
                if arrived.elapsed() >= KEEP_FORWARDED {
                    return Err(match sent {
                        Some((acting, _)) => CoordinatorError::NoAnswer { acting },
                        None => error.into(),
                    });
                }
            }
            tokio::time::sleep(STEP).await;
        }
    }

    /// One look at an edit that waits: reads the settings, and says what it does next and who
    /// acts. This is the one place that decides
    /// where an edit goes, for an edit with an id ([`Coordinator::run_edit`]) and one without
    /// ([`Coordinator::pass_on`]).
    async fn look(&self, from: Option<MachineId>, arrived: Instant) -> Result<Look, StoreError> {
        let (held, sender_spoke) = self.view(from, arrived).await?;
        let online = self.peers.online();
        let waited = arrived.elapsed();
        let caught_up = self.caught_up(&held, &online);
        let next = next(
            self.me,
            from,
            &held,
            &online,
            sender_spoke,
            caught_up,
            waited,
        );
        let acting = acting(&held.priority, &online);
        Ok(Look {
            held,
            next,
            acting,
            waited,
        })
    }

    /// Passes on, or numbers here, an edit a peer forwarded with no id, as `queued`. Nobody
    /// answers it, so this ends once the edit is sent, numbered or refused, and never sends it
    /// again. Only a setting the edit keeps can refuse it, and the caller logs that refusal.
    async fn pass_on(
        &self,
        queued: &Queued,
        arrived: Instant,
        edit: Edit,
    ) -> Result<(), CoordinatorError> {
        let peer = queued.peer;
        let mut logged: Option<String> = None;
        loop {
            match self.look(Some(peer), arrived).await {
                Err(error) => {
                    let text = error.to_string();
                    if logged.as_ref() != Some(&text) {
                        tracing::warn!("coordinator: {text}; looking again");
                        logged = Some(text);
                    }
                    if arrived.elapsed() >= KEEP_FORWARDED {
                        return Err(error.into());
                    }
                }
                Ok(look) => {
                    logged = None;
                    let (next, on) = queued.turn(look.next);
                    match next {
                        Next::Number => {
                            return match self.number_with(None, Some(peer), &edit, &mut None).await
                            {
                                Ok(_) => Ok(()),
                                Err(Unnumbered::Store { error, .. }) => Err(error.into()),
                                Err(Unnumbered::Breaks(refusal)) => Err(self.conflict(refusal)),
                            };
                        }
                        Next::Send(acting) => {
                            let edit = self
                                .project_factory_kept(Some(peer), &look.held, edit.clone())
                                .map_err(|refusal| self.conflict(refusal))?;
                            match self.peers.send_edit(acting, None, &edit, on).await {
                                Ok(link) => {
                                    queued.sent(acting, link);
                                    return Ok(());
                                }
                                Err(Unsent::Unwritable(error)) => {
                                    return Err(CoordinatorError::Unwritable(error));
                                }
                                Err(Unsent::NotLinked | Unsent::Older(_)) => {}
                            }
                        }
                        Next::Wait => {}
                    }
                    if look.waited >= KEEP_FORWARDED {
                        return Err(CoordinatorError::Unsettled {
                            from: peer,
                            acting: look.acting,
                        });
                    }
                }
            }
            tokio::time::sleep(STEP).await;
        }
    }

    /// Registers `id` as an edit this machine waits on, until the guard drops. Edits that wait
    /// on one id are counted, and what this machine knows of it is kept until
    /// [`KEEP_FORWARDED`] after the last of them is done.
    fn wait_on(&self, id: EditId) -> Waiting<'_> {
        let mut known = self.known();
        let known = known.entry(id).or_default();
        known.waiting += 1;
        known.ended = None;
        Waiting {
            known: &self.known,
            id,
        }
    }

    /// Notes that the edit under `id` was numbered with `stamp`, as this machine found in its own
    /// copy or numbered itself, and returns the stamp. Like a stamp answered, it replaces any
    /// refusal held for the id, and it answers the id while it is kept, whatever the shared
    /// copy has forgotten since ([`merge::NUMBERED_KEPT`]).
    fn settled(&self, id: EditId, stamp: Stamp) -> Stamp {
        if let Some(known) = self.known().get_mut(&id) {
            known.answer = Some(Outcome::Numbered { stamp });
        }
        stamp
    }

    /// Notes that a task here sent the edit under `id` to `acting`.
    fn sent_to(&self, id: EditId, acting: MachineId) {
        if let Some(known) = self.known().get_mut(&id) {
            known.sent_to.insert(acting);
        }
    }

    /// Gives the edit the next number, on the copy held at that moment, unless that copy
    /// already holds a stamp for its `id`, which is returned. An edit with an id that breaks a
    /// project rule in that copy and store ([`breaks`]) is not numbered; one with none is checked
    /// only for the settings it keeps. See [`Coordinator::number_with`].
    #[cfg(test)]
    async fn number(&self, id: Option<EditId>, edit: &Edit) -> Result<Stamp, Unnumbered> {
        self.number_with(id, None, edit, &mut None).await
    }

    /// [`Coordinator::number`], keeping in `answer` what Vims said of a turn-on, so a caller that
    /// numbers the same edit again does not ask again while the project asks the same.
    ///
    /// A turn-on that passes every rule that reads only this machine's copy and store is checked
    /// with Vims, which is asked with the store's lock released, as the calls can take as long
    /// as [`ASK_LIMIT`]. The edit is then judged again on the copy held by then, and the answer
    /// is used only if what it was asked is what that copy now asks; else Vims is asked again,
    /// up to [`ASKS`] times within the one [`ASK_LIMIT`].
    async fn number_with(
        &self,
        id: Option<EditId>,
        from: Option<MachineId>,
        edit: &Edit,
        answer: &mut Option<(VimsAsk, Result<(), Refusal>)>,
    ) -> Result<Stamp, Unnumbered> {
        let me = self.me;
        let mut protocols = lock(&self.speaks).clone();
        let sender_speaks = from.and_then(|from| protocols.get(&from).copied());
        protocols.extend(self.peers.protocols());
        let until = Instant::now() + self.ask_limit;
        let mut asks = 0;
        loop {
            let mut edit = edit.clone();
            let facts = Facts {
                me,
                protocols: protocols.clone(),
                now: self.wall.now(),
                vims: answer.clone(),
                sender_speaks,
            };
            let peers = self.peers.clone();
            let asked = on_store(&self.store, move |store| {
                let held = store.settings().map_err(Unnumbered::read)?;
                if let Some(stamp) = id.and_then(|id| held.numbered.get(&id)) {
                    return Ok(Numbering::Numbered(*stamp));
                }
                let offline = listed_but_offline(&held, me, &peers.online());
                if let Some(refusal) = unseeded_refusal(&held, &edit, &offline) {
                    return Err(Unnumbered::Breaks(refusal));
                }
                keep_defaults(&held, &mut edit);
                keep_unnamed(&held, &mut edit, facts.sender_speaks).map_err(Unnumbered::Breaks)?;
                let (edit, enabled, returned) = if id.is_some() {
                    match breaks(store, &held, &edit, &facts).map_err(Unnumbered::read)? {
                        Verdict::Holds(edit) => (edit, None, None),
                        Verdict::Removes {
                            provider,
                            removed,
                            disabled,
                            returned,
                        } => (
                            Edit::SetRemovedAccounts { provider, removed },
                            disabled.map(|disabled| (provider, disabled)),
                            returned.map(|(identity, re_add)| (provider, identity, re_add)),
                        ),
                        Verdict::Breaks(refusal) => return Err(Unnumbered::Breaks(refusal)),
                        Verdict::Ask(turn_on) => return Ok(Numbering::Ask(turn_on)),
                    }
                } else {
                    let returned = match &edit {
                        Edit::RemoveAccount {
                            provider,
                            identity,
                            removed: false,
                            re_add,
                        } => Some((*provider, identity.clone(), *re_add)),
                        _ => None,
                    };
                    (edit, None, returned)
                };
                let mut next = numbered(&held, &edit, me);
                let stamp = Stamp {
                    seq: next.seq,
                    by: me,
                };
                if let Some((provider, disabled)) = enabled {
                    put(
                        &mut next,
                        &StampKey::Setting(SettingKey::AccountDisabled(provider)),
                        Some(Value::Setting(SettingValue::AccountDisabled(disabled))),
                        stamp,
                    );
                }
                vouch(&held, &mut next, stamp);
                if let Some((provider, identity, re_add)) = returned {
                    next.accounts
                        .providers
                        .entry(provider)
                        .or_default()
                        .returned
                        .insert(
                            identity,
                            Returned {
                                re_add,
                                stamp,
                                vouched: stamp,
                            },
                        );
                }
                if let Some(id) = id {
                    remember(&mut next, id, stamp);
                }
                store.apply_settings(next).map_err(Unnumbered::write)?;
                Ok(Numbering::Numbered(stamp))
            })
            .await?;
            let turn_on = match asked {
                Numbering::Numbered(stamp) => return Ok(stamp),
                Numbering::Ask(turn_on) => turn_on,
            };
            let Some(vims) = self.vims.clone() else {
                return Err(Unnumbered::Breaks(rules::no_client(&turn_on)));
            };
            if asks == ASKS {
                return Err(Unnumbered::Breaks(rules::changed_while_asked(&turn_on)));
            }
            asks += 1;
            let result = rules::ask_vims(vims, turn_on.clone(), until).await;
            *answer = Some((turn_on, result));
        }
    }

    /// The settings held, and whether a copy of them was taken from `from` after `arrived`,
    /// read together under the store's lock: a copy counted is in the settings returned.
    async fn view(
        &self,
        from: Option<MachineId>,
        arrived: Instant,
    ) -> Result<(SharedSettings, bool), StoreError> {
        let taken = Arc::clone(&self.taken);
        on_store(&self.store, move |store| {
            let held = store.settings()?;
            let spoke = from.is_some_and(|from| {
                lock(&taken)
                    .get(&from)
                    .is_some_and(|taken| *taken > arrived)
            });
            Ok((held, spoke))
        })
        .await
    }

    /// The protocol `acting` speaks when `edit` changes a setting of a [`Family`] it cannot read,
    /// being older than [`Family::since`]: the edit is not sent to it. `None` when it may go, as a
    /// plain setting may on any link. This is the protocol of `acting`'s last copy, not of the link
    /// `send_edit` picks, so until its first copy on a new link is taken, the old one decides.
    fn uncarried(&self, acting: MachineId, edit: &Edit, held: Held) -> Option<u16> {
        let needs = edit.key().setting().since();
        let needs = if turns_relay_on(edit) {
            needs.max(RELAY_TURNS_SINCE)
        } else {
            needs
        };
        let needs = if changes_pool(edit, held) {
            needs.max(POOL_SINCE)
        } else {
            needs
        };
        let needs = if matches!(
            edit,
            Edit::RemoveAccount {
                removed: true,
                re_add: Some(_),
                ..
            }
        ) {
            needs.max(RE_ADDS_SINCE)
        } else {
            needs
        };
        let needs = if changes_director(edit, held) {
            needs.max(DIRECTOR_SETTINGS_SINCE)
        } else {
            needs
        };
        let needs = if changes_machines(edit, held) {
            needs.max(ALLOWED_MACHINES_SINCE)
        } else {
            needs
        };
        let needs = if changes_model(edit, held) {
            needs.max(PROJECT_MODEL_SINCE)
        } else {
            needs
        };
        let needs = if changes_defaults(edit, held) {
            needs.max(PROJECT_DEFAULTS_SINCE)
        } else {
            needs
        };
        let needs = if changes_merge_queue(edit, held) {
            needs.max(QUEUE_RECORD_SINCE)
        } else {
            needs
        };
        let needs = if changes_schedule(edit) {
            needs.max(SCHEDULE_CHANGES_SINCE)
        } else {
            needs
        };
        let needs = if changes_schedule_effort(edit, held) {
            needs.max(SCHEDULE_EFFORT_SINCE)
        } else {
            needs
        };
        let needs = if changes_schedule_limit(edit) {
            needs.max(AWAY_SINCE)
        } else {
            needs
        };
        lock(&self.speaks)
            .get(&acting)
            .copied()
            .filter(|speaks| *speaks < needs || held_back_for_codex(*speaks, held))
    }

    fn pool_kept(&self, from: Option<MachineId>, held: &SharedSettings, mut edit: Edit) -> Edit {
        let older = from.is_some_and(|from| {
            lock(&self.speaks)
                .get(&from)
                .is_some_and(|speaks| *speaks < POOL_SINCE)
        });
        if older && let Edit::SetFactory { settings } = &mut edit {
            settings.pool = held_pool(held);
        }
        edit
    }

    pub async fn keep_project_defaults(&self) -> Result<bool, StoreError> {
        let held = self.held().await?;
        let seeded = defaults_of(&held).is_some();
        let online = self.peers.online();
        if acting(&held.priority, &online) != self.me || !self.caught_up(&held, &online) {
            return Ok(seeded);
        }
        let me = self.me;
        if seeded {
            return on_store(&self.store, move |store| {
                if let Some(followed) = normalized(&store.settings()?, me) {
                    store.apply_settings(followed)?;
                }
                Ok(true)
            })
            .await;
        }
        if held.projects.is_empty() || !listed_but_offline(&held, me, &online).is_empty() {
            return Ok(false);
        }
        on_store(&self.store, move |store| {
            let held = store.settings()?;
            if defaults_of(&held).is_none() {
                store.apply_settings(merge::seeded(&held, me))?;
            }
            Ok(true)
        })
        .await
    }

    fn schedule_effort_kept(&self, from: Option<MachineId>, mut edit: Edit) -> Edit {
        if let Some(speaks) = from.and_then(|from| lock(&self.speaks).get(&from).copied()) {
            keep_schedule_effort(&mut edit, speaks);
        }
        edit
    }

    fn project_factory_kept(
        &self,
        from: Option<MachineId>,
        held: &SharedSettings,
        mut edit: Edit,
    ) -> Result<Edit, Refusal> {
        let speaks = from.and_then(|from| lock(&self.speaks).get(&from).copied());
        keep_unnamed(held, &mut edit, speaks)?;
        Ok(edit)
    }

    async fn held(&self) -> Result<SharedSettings, StoreError> {
        on_store(&self.store, |store| store.settings()).await
    }

    /// Whether this machine holds what it needs to number: a copy from every other machine it
    /// can reach, and, in its first [`OFFLINE_AFTER`], from every machine `held` lists, so a
    /// machine that has just started and hears from no one yet does not number on an old copy.
    fn caught_up(&self, held: &SharedSettings, online: &BTreeSet<MachineId>) -> bool {
        let taken = lock(&self.taken);
        let has = |id: &MachineId| *id == self.me || taken.contains_key(id);
        let reachable = online.iter().all(has);
        let listed = held.machines.iter().all(|m| has(&m.id));
        reachable && (listed || self.started.elapsed() >= OFFLINE_AFTER)
    }
}

/// An edit this machine waits on, counted in [`Coordinator::known`] until this drops.
struct Waiting<'a> {
    known: &'a Mutex<BTreeMap<EditId, Known>>,
    id: EditId,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(known) = lock(self.known).get_mut(&self.id) {
            known.waiting -= 1;
            if known.waiting == 0 {
                known.ended = Some(Instant::now());
            }
        }
    }
}

/// What this machine knows of one edit id, in [`Coordinator::known`].
#[derive(Debug, Default)]
struct Known {
    /// How many tasks here wait on it.
    waiting: usize,
    /// When the last task that waited on it ended, `None` while one waits. It is kept for
    /// [`KEEP_FORWARDED`] after that: the longest its sender sends it again.
    ended: Option<Instant>,
    /// Its stamp, once this machine numbered it, found it in its copy or was answered it; else
    /// the refusal a machine it was sent to answered.
    answer: Option<Outcome>,
    /// Every machine a task here sent it to.
    sent_to: BTreeSet<MachineId>,
    /// The refusal this machine answered it with: final for the id.
    refused: Option<Outcome>,
}

impl Known {
    fn kept(&self) -> bool {
        self.waiting > 0 || self.ended.is_some_and(|at| at.elapsed() < KEEP_FORWARDED)
    }
}

/// What may end an edit as refused.
#[derive(Clone, Copy, Debug)]
enum Cause {
    /// A machine it was sent to answered it refused.
    Answered,
    /// This machine failed it: could not store it while acting, found it breaks a project rule
    /// while acting, could not write it to send it on, or send it on within [`KEEP_FORWARDED`].
    Here,
}

/// The one rule for refusals: an edit is reported refused for `cause` only when no machine can
/// have numbered its id, by what this machine knows of it, `known`, while a task here waits on
/// it. `forwarded` is whether a peer forwarded the edit: this machine's own edit is not refused
/// for a failure here, it fails with the error.
fn may_refuse(known: &Known, forwarded: bool, cause: Cause) -> bool {
    match cause {
        // The refusing machine's own copy holds every id it numbered, so its refusal is final
        // while no other machine was sent the id.
        Cause::Answered => known.sent_to.len() <= 1,
        // Once a task here sent the id on, the machine it went to may have numbered it, and
        // another task here that waits on it may be numbering it now.
        Cause::Here => forwarded && known.sent_to.is_empty() && known.waiting <= 1,
    }
}

/// Where an edit was last sent: the acting machine and the number of the link, `None` before
/// it was sent.
type Sent = Option<(MachineId, u64)>;

/// The forwarded edits with a task queued or running, in [`Coordinator::queue`].
#[derive(Default)]
struct Queue {
    /// The number the next edit to arrive takes.
    next: u64,
    /// Each edit by the machine that forwarded it and its number: its id, and the machine and
    /// link it was last sent on.
    edits: BTreeMap<(MachineId, u64), (Option<EditId>, Sent)>,
    /// The machine and link each machine's forwarded edit went on last. An edit with no id
    /// leaves [`Queue::edits`] once sent, as it is never sent again, and may still wait unread
    /// on that link.
    last: BTreeMap<MachineId, (MachineId, u64)>,
}

/// An edit `peer` forwarded with a task queued or running, in [`Coordinator::queue`], removed
/// when this drops.
struct Queued {
    coordinator: Arc<Coordinator>,
    peer: MachineId,
    number: u64,
}

impl Queued {
    /// Queues an edit `peer` forwarded under `id`; `None` when one from `peer` under that id is
    /// queued already.
    fn new(coordinator: &Arc<Coordinator>, peer: MachineId, id: Option<EditId>) -> Option<Self> {
        let mut queue = lock(&coordinator.queue);
        let mine = (peer, 0)..=(peer, u64::MAX);
        if id.is_some() && queue.edits.range(mine).any(|(_, (held, _))| *held == id) {
            return None;
        }
        let number = queue.next;
        queue.next += 1;
        queue.edits.insert((peer, number), (id, None));
        Some(Self {
            coordinator: Arc::clone(coordinator),
            peer,
            number,
        })
    }

    /// Notes that the edit went to `acting` on link `link`.
    fn sent(&self, acting: MachineId, link: u64) {
        let mut queue = lock(&self.coordinator.queue);
        if let Some((_, sent)) = queue.edits.get_mut(&(self.peer, self.number)) {
            *sent = Some((acting, link));
        }
        queue.last.insert(self.peer, (acting, link));
    }

    /// What the edit may do now, for `next`, and the link it must go on ([`in_turn`]).
    fn turn(&self, next: Next) -> Turn {
        let (earlier, last): (Vec<Sent>, Sent) = {
            let queue = lock(&self.coordinator.queue);
            let earlier = queue
                .edits
                .range((self.peer, 0)..(self.peer, self.number))
                .map(|(_, (_, sent))| *sent)
                .collect();
            (earlier, queue.last.get(&self.peer).copied())
        };
        let peers = &self.coordinator.peers;
        let last = last.filter(|(machine, link)| peers.is_open(*machine, *link));
        in_turn(next, &earlier, last)
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        lock(&self.coordinator.queue)
            .edits
            .remove(&(self.peer, self.number));
    }
}

/// What a forwarded edit does next, and the number of the link it must go on, `None` for any.
type Turn = (Next, Option<u64>);

/// What a forwarded edit may do now, for `next` from its look, given where each edit the same
/// machine forwarded before it, still queued or running here, was last sent: `earlier`. It is
/// numbered only once none of them is left. It is sent only to the machine they all went to, on
/// the one link they all went on, which the second value names; when that link has closed, it
/// waits until they are sent again. With none earlier it goes on `last`, the open link that
/// machine's edit went on last, when that goes to the same machine, and else on any link
/// (`None`). Otherwise it waits. Links carry messages in order, so edits from one machine reach
/// the acting machine, and take their numbers, in the order they arrived, also when sent again.
fn in_turn(next: Next, earlier: &[Sent], last: Sent) -> Turn {
    match (next, earlier.first()) {
        (Next::Number, None) => (next, None),
        (Next::Send(acting), None) => (
            next,
            last.filter(|(to, _)| *to == acting).map(|(_, link)| link),
        ),
        (Next::Send(acting), Some(&Some((to, link))))
            if to == acting && earlier.iter().all(|sent| *sent == Some((acting, link))) =>
        {
            (next, Some(link))
        }
        _ => (Next::Wait, None),
    }
}

/// What to tell a machine whose forwarded edit ended in `result`: its stamp, or the refusal
/// [`Coordinator::run_edit`] gave under [`may_refuse`]. Any other end leaves open whether the
/// edit was numbered, so nothing is told and the forwarder's own limit reports it.
fn outcome(result: Result<Stamp, CoordinatorError>) -> Option<Outcome> {
    match result {
        Ok(stamp) => Some(Outcome::Numbered { stamp }),
        Err(CoordinatorError::Refused { reason, field }) => Some(Outcome::Refused {
            reason,
            conflict: false,
            field,
            runs: Vec::new(),
        }),
        Err(CoordinatorError::Conflict {
            reason,
            field,
            runs,
        }) => Some(Outcome::Refused {
            reason,
            conflict: true,
            field,
            runs,
        }),
        Err(CoordinatorError::RefusedInFull { sentence, conflict }) => {
            Some(Outcome::RefusedInFull { sentence, conflict })
        }
        Err(_) => None,
    }
}

fn refused_with(outcome: Outcome) -> Option<CoordinatorError> {
    match outcome {
        Outcome::Numbered { .. } => None,
        Outcome::Refused {
            reason,
            conflict: true,
            field,
            runs,
        } => Some(CoordinatorError::Conflict {
            reason,
            field,
            runs,
        }),
        Outcome::Refused { reason, field, .. } => Some(CoordinatorError::Refused { reason, field }),
        Outcome::RefusedInFull { sentence, conflict } => {
            Some(CoordinatorError::RefusedInFull { sentence, conflict })
        }
    }
}

/// Why [`Coordinator::number`] stored no stamp.
enum Unnumbered {
    /// The store's error, and whether it came from the write, after the read found no stamp
    /// for the id, or from the read.
    Store { error: StoreError, write: bool },
    /// The edit breaks a project rule, for this fixed phrase and the field it names
    /// ([`breaks`]).
    Breaks(Refusal),
}

impl Unnumbered {
    fn read(error: StoreError) -> Self {
        Self::Store {
            error,
            write: false,
        }
    }

    fn write(error: StoreError) -> Self {
        Self::Store { error, write: true }
    }
}

/// What one try at numbering an edit came to, when it did not break a rule.
enum Numbering {
    /// The edit holds the stamp.
    Numbered(Stamp),
    /// The edit is a turn-on, or a change of templates with Vims on, that waits on Vims's answer
    /// to this.
    Ask(VimsAsk),
}

/// What [`breaks`] found of an edit.
#[allow(clippy::large_enum_variant)]
enum Verdict {
    /// No rule is broken: number this edit, which is the one given with a login written in.
    Holds(Edit),
    Removes {
        provider: Provider,
        removed: BTreeSet<IdentityKey>,
        disabled: Option<BTreeSet<IdentityKey>>,
        returned: Option<(IdentityKey, Option<ReAddId>)>,
    },
    /// A rule is broken, for this fixed phrase and the field it names.
    Breaks(Refusal),
    /// Every rule that reads this machine's copy and store holds, and the edit is a turn-on, or a
    /// change of templates with Vims on, that Vims has still to answer.
    Ask(VimsAsk),
}

/// What [`breaks`] knows beside the copy and the store.
struct Facts {
    /// This machine, which [`SharedSettings::behind`] skips: a turn-on or a schedule create does
    /// not wait on its protocol.
    me: MachineId,
    /// The protocol each machine speaks, as far as this machine knows: the newest of its open
    /// links, else that of its last copy of the settings.
    protocols: BTreeMap<MachineId, u16>,
    /// The wall clock now, in milliseconds since the epoch: what a schedule is armed at.
    now: u64,
    /// What Vims answered for an ask, with what it was asked. It is used only for the ask the
    /// copy makes now.
    vims: Option<(VimsAsk, Result<(), Refusal>)>,
    sender_speaks: Option<u16>,
}

fn note_link(store: &mut Store, peer: MachineId, speak: u16) -> Result<(), StoreError> {
    if store.factory_catch_up(peer)?.spoke == Some(speak) {
        return Ok(());
    }
    store.note_factory_link(peer, speak)
}

fn kept(store: &Mutex<Store>) -> BTreeMap<MachineId, u16> {
    let store = lock(store);
    let read = store
        .settings()
        .and_then(|held| store.last_links().map(|kept| (held, kept)));
    match read {
        Ok((held, mut kept)) => {
            kept.retain(|machine, _| held.machine(*machine).is_some());
            kept
        }
        Err(error) => {
            tracing::warn!(%error, "coordinator: the kept protocols could not be read");
            BTreeMap::new()
        }
    }
}

/// The live workspaces in `store`, from any machine, made from `project`: the one rule for
/// which workspaces keep a project from being removed. The route that serves a remove and the
/// acting machine's check ([`breaks`]) both read it.
pub fn holding(store: &Store, project: ProjectId) -> Result<Vec<Record<Workspace>>, StoreError> {
    let mut live = store.live_workspaces()?;
    live.retain(|w| w.body.project == project);
    Ok(live)
}

/// What one look at a waiting edit found.
struct Look {
    held: SharedSettings,
    next: Next,
    acting: MachineId,
    waited: Duration,
}

/// What a waiting edit does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// Take the next number here.
    Number,
    /// Go to this machine, which acts.
    Send(MachineId),
    /// Look again in a [`STEP`].
    Wait,
}

/// What an edit on machine `me` does next, from one view: `held`, and `sender_spoke`, whether
/// a copy was taken from `from` (the machine that forwarded it, `None` for `me`'s own) after
/// the edit arrived, read together; `online`, who `me` can reach; `caught_up`, whether `me`
/// holds every copy it needs; `waited`, how long since the edit arrived.
///
/// The acting machine numbers once caught up or after [`OFFLINE_AFTER`]. Any other machine
/// sends the edit to the acting one, except to the machine that forwarded it: the two may
/// still disagree on who acts, so it goes back only once a copy from that machine, taken
/// since the edit arrived, still leaves it acting, or after [`OFFLINE_AFTER`].
fn next(
    me: MachineId,
    from: Option<MachineId>,
    held: &SharedSettings,
    online: &BTreeSet<MachineId>,
    sender_spoke: bool,
    caught_up: bool,
    waited: Duration,
) -> Next {
    let acting = acting(&held.priority, online);
    if acting == me {
        if caught_up || waited >= OFFLINE_AFTER {
            Next::Number
        } else {
            Next::Wait
        }
    } else if Some(acting) != from || sender_spoke || waited >= OFFLINE_AFTER {
        Next::Send(acting)
    } else {
        Next::Wait
    }
}

impl crate::lister::Listing for Coordinator {
    fn relay_refusal(
        &self,
        store: &Store,
        held: &SharedSettings,
        name: &str,
        protocol: Option<u16>,
    ) -> Result<Option<String>, StoreError> {
        relay_refusal(store, held, name, protocol)
    }

    fn codex_refusal(
        &self,
        store: &Store,
        held: &SharedSettings,
        name: &str,
        protocol: Option<u16>,
    ) -> Result<Option<String>, StoreError> {
        codex_listing_refusal(store, held, name, protocol)
    }

    fn set_machine(
        &self,
        machine: Machine,
        protocol: Option<u16>,
    ) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.edit(Edit::SetMachine { machine, protocol })
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }
}

impl ActingCoordinator for Coordinator {
    fn acting(&self) -> Answering<'_, Result<MachineId, StoreError>> {
        Box::pin(Coordinator::acting(self))
    }

    fn room_now(&self, ask: RoomAsk) -> Answering<'_, Result<Reply, StoreError>> {
        Box::pin(Coordinator::room_now(self, ask))
    }

    fn grant_room(
        &self,
        records: &[HostRun],
        vims: Option<&dyn Vims>,
        vcpu_limit: u32,
        now: Duration,
    ) -> Vec<Grant> {
        Coordinator::grant_room(self, records, vims, vcpu_limit, now)
    }

    fn drop_room(&self) {
        Coordinator::drop_room(self);
    }
}

impl Fires for Coordinator {
    fn acting(&self) -> BoxFuture<'_, Result<MachineId, StoreError>> {
        Box::pin(Coordinator::acting(self))
    }

    fn fired(&self, id: ScheduleId, slot: EpochMs) -> BoxFuture<'_, Result<Stamp, NotFired>> {
        Box::pin(async move {
            Coordinator::edit(self, Edit::ScheduleFired { id, slot })
                .await
                .map_err(NotFired::from)
        })
    }

    fn change(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotFired>> {
        Box::pin(async move { Coordinator::edit(self, edit).await.map_err(NotFired::from) })
    }
}

impl From<CoordinatorError> for NotFired {
    fn from(error: CoordinatorError) -> Self {
        match error {
            CoordinatorError::NoAnswer { .. } => Self::Unanswered(error.to_string()),
            _ => Self::Refused(error.to_string()),
        }
    }
}

impl Orders for Coordinator {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        Box::pin(async move {
            Coordinator::edit(self, edit)
                .await
                .map(drop)
                .map_err(NotOrdered::from)
        })
    }
}

impl From<CoordinatorError> for NotOrdered {
    fn from(error: CoordinatorError) -> Self {
        match error {
            CoordinatorError::NotLinked(_)
            | CoordinatorError::NoAnswer { .. }
            | CoordinatorError::Unsettled { .. }
            | CoordinatorError::Store(_) => Self::Passing(error.to_string()),
            CoordinatorError::Older { .. } => Self::Older(error.to_string()),
            CoordinatorError::Refused { .. }
            | CoordinatorError::Conflict { .. }
            | CoordinatorError::RefusedInFull { .. }
            | CoordinatorError::Unwritable(_) => Self::Refused(error.to_string()),
        }
    }
}

impl Edits for Coordinator {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotAdded>> {
        Box::pin(async move { Coordinator::edit(self, edit).await.map_err(NotAdded::from) })
    }
}

impl From<CoordinatorError> for NotAdded {
    fn from(error: CoordinatorError) -> Self {
        match &error {
            CoordinatorError::NoAnswer { .. }
            | CoordinatorError::NotLinked(_)
            | CoordinatorError::Refused { .. }
            | CoordinatorError::RefusedInFull {
                conflict: false, ..
            } => Self::Again(error.to_string()),
            CoordinatorError::Conflict { reason, .. }
                if reason.contains(LESSON_ROLLOUT)
                    || reason.contains("holds no skill with that name") =>
            {
                Self::Again(error.to_string())
            }
            CoordinatorError::Conflict { .. }
            | CoordinatorError::RefusedInFull { conflict: true, .. }
            | CoordinatorError::Older { .. } => Self::Refused(error.to_string()),
            CoordinatorError::Unwritable(_)
            | CoordinatorError::Unsettled { .. }
            | CoordinatorError::Store(_) => Self::Failed(error.to_string()),
        }
    }
}

impl Coordinates for Coordinator {
    fn take_settings(
        &self,
        peer: MachineId,
        speak: u16,
        settings: SharedSettings,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(Coordinator::take_settings(self, peer, speak, settings))
    }

    fn take_edit(self: Arc<Self>, peer: MachineId, id: Option<EditId>, edit: Edit) {
        Coordinator::take_edit(self, peer, id, edit);
    }

    fn take_answer(&self, id: EditId, outcome: Outcome) {
        Coordinator::take_answer(self, id, outcome);
    }
}

const MOST_PROBES: u32 = 8;

#[derive(Default)]
struct CreateMemory {
    first: BTreeMap<WorkspaceId, u32>,
    granted: BTreeMap<WorkspaceId, BTreeSet<u32>>,
    asked: BTreeMap<WorkspaceId, u32>,
}

impl CreateMemory {
    fn grant(&mut self, workspace: WorkspaceId, attempt: u32) {
        if attempt >= self.first.get(&workspace).copied().unwrap_or(0) {
            self.granted.entry(workspace).or_default().insert(attempt);
        }
    }

    fn count(
        &mut self,
        count: &mut Count,
        vims: Option<&dyn Vims>,
        in_flight: &HashSet<String>,
        workspace: WorkspaceId,
        name: &str,
        vcpu: u32,
    ) {
        let mut put = |attempt: u32| {
            let key = workspace_key(workspace, &WorkspaceStep::Create, attempt);
            count.calls.insert(key.clone(), (name.to_owned(), vcpu));
            count.unmade.insert(key);
        };
        let mut seed = self.first.get(&workspace).copied().unwrap_or(1);
        for key in in_flight {
            if let Some((held, attempt)) = create_key_of(key)
                && held == workspace
            {
                put(attempt);
                seed = seed.max(attempt);
            }
        }
        let Some(vims) = vims else {
            put(1);
            return;
        };
        let remembered = self
            .granted
            .get(&workspace)
            .and_then(|set| set.last().copied());
        seed = seed
            .max(remembered.unwrap_or(0))
            .max(self.asked.get(&workspace).copied().unwrap_or(0));
        let mut attempt = seed;
        let mut last = None;
        let mut settled = false;
        for _ in 0..MOST_PROBES {
            let key = workspace_key(workspace, &WorkspaceStep::Create, attempt);
            let Ok(found) = vims.operations_by_key(&key) else {
                put(attempt);
                settled = true;
                break;
            };
            let found = taken(found);
            if found.is_empty() {
                put(attempt);
                settled = true;
                break;
            }
            if found.iter().all(refusal_state) {
                last = Some(attempt);
                attempt += 1;
                continue;
            }
            put(attempt);
            settled = true;
            break;
        }
        if !settled && let Some(last) = last {
            put(last);
        }
        self.first.insert(workspace, attempt);
        if let Some(granted) = self.granted.get_mut(&workspace) {
            granted.retain(|held| *held >= attempt);
            for held in granted.iter() {
                put(*held);
            }
        }
    }
}

pub const KEEP_DEFAULTS_EVERY: Duration = Duration::from_secs(60);

fn listed_but_offline(
    held: &SharedSettings,
    me: MachineId,
    online: &BTreeSet<MachineId>,
) -> Vec<MachineId> {
    held.machines
        .iter()
        .map(|machine| machine.id)
        .filter(|id| *id != me && !online.contains(id))
        .collect()
}

pub async fn keep_project_defaults(coordinator: Arc<Coordinator>) {
    loop {
        tokio::time::sleep(KEEP_DEFAULTS_EVERY).await;
        if let Err(error) = coordinator.keep_project_defaults().await {
            tracing::warn!("coordinator: the project defaults were not kept: {error}");
        }
    }
}

/// The machine that holds the coordinator role: the first in `priority` that is in
/// `reachable`, else the lowest id in `reachable`. `reachable` holds the asking machine, so is
/// never empty in use; when it is, the first in `priority` acts, or the nil id.
pub fn acting(priority: &[MachineId], reachable: &BTreeSet<MachineId>) -> MachineId {
    priority
        .iter()
        .find(|id| reachable.contains(id))
        .or_else(|| reachable.first())
        .or_else(|| priority.first())
        .copied()
        .unwrap_or(Stamp::NONE.by)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::settings::{
        Edit, EditId, KeptFactory, Limits, Machine, Overwritten, Project, SettingKey, SettingValue,
        SharedSettings, Stamp, StampKey,
    };

    use super::merge::{family_seen, seeded_defaults};
    use super::*;
    use crate::sync::{Conn, Dialer};
    use foundry_proto::hex::Hex;
    use foundry_proto::settings::Machine as SettingsMachine;
    use foundry_proto::units::Bytes;
    use futures::future::BoxFuture;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &SettingsMachine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    /// A coordinator alone on its own store: it acts, and has nothing to catch up on.
    pub(super) fn alone() -> (tempfile::TempDir, Arc<Coordinator>) {
        let dir = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        (dir, Arc::new(Coordinator::new(me, store, peers)))
    }

    /// Machine ids in a known order: `id(1) < id(2) < …`.
    fn id(n: u128) -> MachineId {
        MachineId(uuid::Uuid::from_u128(n))
    }

    fn reachable(ids: &[MachineId]) -> BTreeSet<MachineId> {
        ids.iter().copied().collect()
    }

    #[test]
    fn the_first_reachable_machine_in_the_order_acts() {
        let (a, b, c) = (id(3), id(1), id(2));
        let order = [a, b, c];
        assert_eq!(acting(&order, &reachable(&[a, b, c])), a);
        assert_eq!(acting(&order, &reachable(&[b, c])), b);
        assert_eq!(acting(&order, &reachable(&[c])), c);
    }

    #[test]
    fn with_no_reachable_machine_in_the_order_the_lowest_reachable_id_acts() {
        let (a, b, c) = (id(3), id(1), id(2));
        assert_eq!(acting(&[a], &reachable(&[b, c])), b);
        assert_eq!(acting(&[], &reachable(&[c, a])), c);
    }

    const A: u128 = 1;
    const B: u128 = 2;

    fn project(n: u128, name: &str) -> Project {
        Project {
            id: ProjectId(uuid::Uuid::from_u128(n)),
            name: name.into(),
            repo: format!("https://example.invalid/{name}.git"),
        }
    }

    fn limits(max_sessions: u32) -> Limits {
        Limits {
            max_sessions,
            max_load_per_core: 1.0,
            min_free_disk: Bytes(1),
        }
    }

    /// Two machines, both listed, `a` first, as both held them before any split.
    fn base() -> SharedSettings {
        let machines = [id(A), id(B)]
            .iter()
            .enumerate()
            .map(|(i, id)| Machine {
                id: *id,
                name: format!("m{i}"),
                address: format!("100.64.0.{i}"),
                key: Hex::default(),
            })
            .collect();
        SharedSettings {
            seq: 1,
            machines,
            priority: vec![id(A), id(B)],
            ..SharedSettings::default()
        }
    }

    fn set_project(n: u128, name: &str) -> Edit {
        Edit::SetProject {
            project: project(n, name),
        }
    }

    fn project_named(settings: &SharedSettings, n: u128) -> Option<String> {
        settings
            .projects
            .iter()
            .find(|p| p.id.0 == uuid::Uuid::from_u128(n))
            .map(|p| p.name.clone())
    }

    /// Merges both ways, checks both orders agree and merging again changes nothing.
    fn merged(a: &SharedSettings, b: &SharedSettings) -> SharedSettings {
        let ab = merge(a, b);
        let ba = merge(b, a);
        assert_eq!(ab, ba, "the merge depends on its order");
        assert_eq!(
            merge(&ab, a),
            ab,
            "merging a side in again changes the result"
        );
        assert_eq!(
            merge(&ab, b),
            ab,
            "merging a side in again changes the result"
        );
        assert_eq!(merge(&ab, &ab), ab, "a merge with itself changes it");
        ab
    }

    #[test]
    fn a_factory_edit_is_numbered_and_held_like_any_setting() {
        use foundry_proto::factory::{FactorySettings, ProjectFactory};

        let fleet = FactorySettings {
            max_runs: 5,
            ..FactorySettings::default()
        };
        let one = ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: false,
            ..Default::default()
        };
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let held = numbered(
            &base(),
            &Edit::SetFactory {
                settings: fleet.clone(),
            },
            id(A),
        );
        let held = numbered(
            &held,
            &Edit::SetProjectFactory {
                project,
                factory: one.clone(),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            },
            id(A),
        );
        assert_eq!(held.factory, Some(fleet));
        assert_eq!(held.project_factory.get(&project), Some(&one));
        assert_eq!(
            held.stamps[&StampKey::Setting(SettingKey::Factory)],
            Stamp { seq: 2, by: id(A) }
        );
        assert_eq!(
            held.stamps[&StampKey::Setting(SettingKey::ProjectFactory(project))],
            Stamp { seq: 3, by: id(A) }
        );
        // Each is a setting of its own: the other settings are as they were.
        assert_eq!(held.machines, base().machines);
        assert_eq!(held.priority, base().priority);
    }

    #[test]
    fn a_factory_setting_survives_a_merge_and_a_split_over_it_is_overwritten() {
        use foundry_proto::factory::{FactorySettings, ProjectFactory};

        let project = ProjectId(uuid::Uuid::from_u128(7));
        let fleet = |max_runs| FactorySettings {
            max_runs,
            ..FactorySettings::default()
        };
        let one = ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: false,
            ..Default::default()
        };
        let set = numbered(&base(), &Edit::SetFactory { settings: fleet(5) }, id(A));
        let set = numbered(
            &set,
            &Edit::SetProjectFactory {
                project,
                factory: one.clone(),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            },
            id(A),
        );
        // A copy from a machine that has not seen the edits leaves them as they are.
        let kept = merged(&set, &base());
        assert_eq!(kept.factory, Some(fleet(5)));
        assert_eq!(kept.project_factory.get(&project), Some(&one));
        assert_eq!(kept.stamps, set.stamps);
        assert!(kept.overwritten.is_empty(), "{:?}", kept.overwritten);

        // Both sides of a split set the fleet's factory settings: one holds, and the other is
        // kept in a "setting overwritten" item.
        let a = numbered(&base(), &Edit::SetFactory { settings: fleet(4) }, id(A));
        let b = numbered(&base(), &Edit::SetFactory { settings: fleet(6) }, id(B));
        let split = merged(&a, &b);
        let item = &split.overwritten[&SettingKey::Factory];
        let kept = split.factory.clone().expect("one side holds");
        assert_eq!(item.kept, Some(SettingValue::Factory(kept.clone())));
        let lost = if kept == fleet(4) { fleet(6) } else { fleet(4) };
        assert_eq!(item.lost, Some(SettingValue::Factory(lost)));
    }

    // --- the factory `seen` ---

    fn factory_settings(max_runs: u32) -> foundry_proto::factory::FactorySettings {
        foundry_proto::factory::FactorySettings {
            max_runs,
            ..foundry_proto::factory::FactorySettings::default()
        }
    }

    fn set_factory(max_runs: u32) -> Edit {
        Edit::SetFactory {
            settings: factory_settings(max_runs),
        }
    }

    fn factory_value(max_runs: u32) -> SettingValue {
        SettingValue::Factory(factory_settings(max_runs))
    }

    #[test]
    fn only_a_factory_edit_raises_the_factory_seen_of_the_machine_that_numbers_it() {
        let held = numbered(&base(), &set_project(7, "p"), id(A));
        assert!(held.factory_seen.is_empty(), "{:?}", held.factory_seen);
        assert_eq!(held.seen, [(id(A), 2)].into());

        let held = numbered(&held, &set_factory(5), id(B));
        assert_eq!(*held.factory_seen, [(id(B), 3)].into());
        assert_eq!(held.seen, [(id(A), 2), (id(B), 3)].into());

        let held = numbered(&held, &set_project(8, "q"), id(A));
        assert_eq!(*held.factory_seen, [(id(B), 3)].into(), "a project edit");
        let held = numbered(
            &held,
            &Edit::SetLimits {
                machine: id(A),
                limits: limits(2),
            },
            id(B),
        );
        assert_eq!(*held.factory_seen, [(id(B), 3)].into(), "a limits edit");

        let project = ProjectId(uuid::Uuid::from_u128(7));
        let held = numbered(
            &held,
            &Edit::SetProjectFactory {
                project,
                factory: foundry_proto::factory::ProjectFactory::default(),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            },
            id(A),
        );
        assert_eq!(*held.factory_seen, [(id(A), 6), (id(B), 3)].into());
        // A dismissal of a factory item is a factory edit too.
        let held = numbered(
            &held,
            &Edit::Dismiss {
                setting: SettingKey::ProjectFactory(project),
            },
            id(B),
        );
        assert_eq!(*held.factory_seen, [(id(A), 6), (id(B), 7)].into());
        assert_eq!(held.seen, [(id(A), 6), (id(B), 7)].into());
    }

    #[test]
    fn a_merge_takes_the_higher_factory_seen_of_each_machine() {
        let mut a = base();
        *a.factory_seen = [(id(A), 3), (id(B), 1)].into();
        let mut b = base();
        *b.factory_seen = [(id(B), 4), (id(9), 2)].into();
        let out = merged(&a, &b);
        assert_eq!(
            *out.factory_seen,
            [(id(A), 3), (id(B), 4), (id(9), 2)].into()
        );
    }

    #[tokio::test]
    async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_factory_seen() {
        let (_dir, coordinator) = alone();
        let held = numbered(&base(), &set_factory(5), id(A));
        lock(&coordinator.store)
            .apply_settings(held.clone())
            .unwrap();
        let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
        theirs.factory_seen.insert(id(9), 40);

        coordinator
            .take_settings(id(B), MIN_PROTOCOL, theirs)
            .await
            .unwrap();
        let after = lock(&coordinator.store).settings().unwrap();
        assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
        assert_eq!(*after.factory_seen, [(id(A), 2), (id(9), 40)].into());
    }

    #[test]
    fn a_factory_key_is_judged_by_the_factory_seen_and_every_other_key_by_seen() {
        // Each side holds its own edit of a project and of the fleet's factory settings, and a
        // `seen` that covers the other side's edits. Only the factory `seen` says neither side
        // holds the other's factory edit.
        let side = |by: u128, name: &str, max_runs: u32| {
            let mut side = numbered(&base(), &set_project(7, name), id(by));
            side = numbered(&side, &set_factory(max_runs), id(by));
            side.seen = [(id(A), 3), (id(B), 3)].into();
            side
        };
        let (a, b) = (side(A, "a", 4), side(B, "b", 6));
        assert_eq!(*a.factory_seen, [(id(A), 3)].into());
        assert_eq!(*b.factory_seen, [(id(B), 3)].into());

        let out = merged(&a, &b);

        // The equal numbers go to the lower machine, `a`.
        assert_eq!(project_named(&out, 7).as_deref(), Some("a"));
        assert_eq!(
            out.overwritten,
            [(
                SettingKey::Factory,
                Overwritten {
                    kept: Some(factory_value(4)),
                    lost: Some(factory_value(6)),
                    lost_stamp: Stamp { seq: 3, by: id(B) },
                }
            )]
            .into()
        );
        // A factory `seen` that covers the other side's factory edit raises no item.
        let mut covered = b.clone();
        covered.factory_seen.insert(id(A), 3);
        assert!(merged(&a, &covered).overwritten.is_empty());
    }

    /// A copy as the build before the factory `seen` stored it: the fleet's factory settings
    /// set to `max_runs` by machine `by` at `seq`, with `seen`, and no factory `seen`.
    fn stored_before_the_factory_seen(
        by: u128,
        max_runs: u32,
        seq: u64,
        seen: &[(u128, u64)],
    ) -> SharedSettings {
        let mut copy = base();
        copy.factory = Some(factory_settings(max_runs));
        copy.stamps.insert(
            StampKey::Setting(SettingKey::Factory),
            Stamp { seq, by: id(by) },
        );
        copy.seen = seen.iter().map(|(by, seq)| (id(*by), *seq)).collect();
        copy.seq = seq;
        copy
    }

    /// Machines 8 and 9, before this build: 8 set the fleet's factory settings at 2 and 9 set
    /// them again at 3. Every copy holds 9's edit but one, which missed it.
    fn stored_held_and_behind() -> (SharedSettings, SharedSettings) {
        let held = stored_before_the_factory_seen(9, 4, 3, &[(8, 2), (9, 3)]);
        let behind = stored_before_the_factory_seen(8, 2, 2, &[(8, 2)]);
        (held, behind)
    }

    #[test]
    fn a_copy_stored_before_the_factory_seen_has_seen_the_factory_edits_its_seen_counts() {
        let (held, behind) = stored_held_and_behind();
        assert!(held.factory_seen.is_empty() && behind.factory_seen.is_empty());
        let caught_up = merged(&held, &behind);
        assert!(
            caught_up.overwritten.is_empty(),
            "{:?}",
            caught_up.overwritten
        );
        assert_eq!(caught_up.factory, Some(factory_settings(4)));
        // It is stored with the factory `seen` its copies counted.
        assert_eq!(*caught_up.factory_seen, [(id(8), 2), (id(9), 3)].into());

        // A machine on this build numbers the next edit of the setting, over 9's. Every copy
        // takes it with no item, the one still behind included.
        let next = numbered(&held, &set_factory(7), id(A));
        assert_eq!(
            *next.factory_seen,
            [(id(A), 4), (id(8), 2), (id(9), 3)].into()
        );
        for copy in [&held, &behind, &caught_up] {
            let out = merged(copy, &next);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            assert_eq!(out.factory, Some(factory_settings(7)));
        }
    }

    #[test]
    fn a_copy_counts_the_factory_edit_of_each_factory_stamp_it_holds() {
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let mut copy = numbered(&base(), &set_factory(4), id(A));
        copy.stamps.insert(
            StampKey::Overwritten(SettingKey::Factory),
            Stamp { seq: 5, by: id(9) },
        );
        copy.stamps.insert(
            StampKey::Setting(SettingKey::ProjectFactory(project)),
            Stamp { seq: 3, by: id(8) },
        );
        copy.stamps.insert(
            StampKey::Setting(SettingKey::Priority),
            Stamp { seq: 9, by: id(7) },
        );
        assert_eq!(
            family_seen(&copy, Family::Factory),
            [(id(A), 2), (id(8), 3), (id(9), 5)].into()
        );
    }

    #[test]
    fn copies_passed_between_this_build_and_an_older_build_without_the_factory_seen_settle() {
        let held = numbered(&base(), &set_factory(5), id(A));
        let held = numbered(&held, &set_project(7, "p"), id(A));
        let mut newer = held.clone();
        let mut seqs = Vec::new();
        for _ in 0..20 {
            // The older build reads each copy without the factory `seen`, and sends it back so.
            let mut older = newer.clone();
            older.factory_seen.clear();
            let out = with_copy(&newer, MIN_PROTOCOL, older);
            // A store takes a copy only under a higher number.
            if out.seq > newer.seq {
                newer = out;
            }
            seqs.push(newer.seq);
        }
        // The first copy back raises the factory `seen` to its `seen`, under one number; then
        // the number stops.
        assert!(seqs[0] <= held.seq + 1, "{seqs:?}");
        assert!(seqs.iter().all(|seq| *seq == seqs[0]), "{seqs:?}");
        let bare = |copy: &SharedSettings| SharedSettings {
            seq: 0,
            factory_seen: Box::default(),
            ..copy.clone()
        };
        assert_eq!(bare(&newer), bare(&held));

        // An edit of a factory setting the older build numbers over A's raises no item: its
        // `seen` counts the edit it replaced.
        let mut older = numbered(&held, &set_factory(8), id(B));
        older.factory_seen.clear();
        let out = with_copy(&held, MIN_PROTOCOL, older.clone());
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        assert_eq!(out.factory, Some(factory_settings(8)));
        assert_eq!(*out.factory_seen, [(id(A), 3), (id(B), 4)].into());
        assert_eq!(out.seq, older.seq);
    }

    // --- host settings ---

    /// The protocol before host settings.
    const BEFORE_HOSTS: u16 = HOSTS_SINCE - 1;

    fn vims(vcpu_limit: u32) -> foundry_proto::factory::HostSettings {
        foundry_proto::factory::HostSettings::Vims(foundry_proto::factory::VimsSettings {
            vcpu_limit,
            ..foundry_proto::factory::VimsSettings::default()
        })
    }

    fn set_host(vcpu_limit: u32) -> Edit {
        Edit::SetHost {
            settings: vims(vcpu_limit),
        }
    }

    fn project_host(template: &str) -> foundry_proto::factory::ProjectHost {
        foundry_proto::factory::ProjectHost {
            on: true,
            paused: false,
            login: "tomkaczocha".into(),
            options: foundry_proto::factory::HostOptions::Vims(
                foundry_proto::factory::VimsOptions {
                    template: template.into(),
                    gate_template: String::new(),
                },
            ),
        }
    }

    fn set_project_host(n: u128, template: &str) -> Edit {
        Edit::SetProjectHost {
            project: ProjectId(uuid::Uuid::from_u128(n)),
            host: project_host(template),
        }
    }

    fn host_value(vcpu_limit: u32) -> SettingValue {
        SettingValue::Host(vims(vcpu_limit))
    }

    const VIMS: SettingKey = SettingKey::Host(foundry_proto::factory::HostKind::Vims);

    /// `held` after it takes `copy` from a machine on protocol 7.
    fn took_from_protocol_7(held: &SharedSettings, copy: &SharedSettings) -> SharedSettings {
        with_copy(held, BEFORE_HOSTS, copy.clone())
    }

    #[test]
    fn a_host_edit_is_numbered_and_held_like_any_setting_and_raises_only_the_host_seen() {
        let held = numbered(&base(), &set_host(12), id(A));
        let held = numbered(&held, &set_project_host(7, "portal"), id(B));
        let project = ProjectId(uuid::Uuid::from_u128(7));
        assert_eq!(
            held.host.get(&foundry_proto::factory::HostKind::Vims),
            Some(&vims(12))
        );
        assert_eq!(
            held.project_host.get(&project),
            Some(&project_host("portal"))
        );
        assert_eq!(
            held.stamps[&StampKey::Setting(VIMS)],
            Stamp { seq: 2, by: id(A) }
        );
        assert_eq!(
            held.stamps[&StampKey::Setting(SettingKey::ProjectHost(project))],
            Stamp { seq: 3, by: id(B) }
        );
        assert_eq!(*held.host_seen, [(id(A), 2), (id(B), 3)].into());
        assert!(held.factory_seen.is_empty(), "{:?}", held.factory_seen);
        assert_eq!(held.seen, [(id(A), 2), (id(B), 3)].into());

        // A factory edit and a plain one leave the host `seen` as it is.
        let held = numbered(&held, &set_factory(5), id(A));
        let held = numbered(&held, &set_project(8, "q"), id(B));
        assert_eq!(*held.host_seen, [(id(A), 2), (id(B), 3)].into());
        assert_eq!(*held.factory_seen, [(id(A), 4)].into());
        // Each is a setting of its own: the others are as they were.
        assert_eq!(held.machines, base().machines);
        assert_eq!(held.priority, base().priority);
    }

    #[test]
    fn a_host_setting_survives_a_merge_and_a_split_over_it_is_overwritten() {
        let set = numbered(&base(), &set_host(12), id(A));
        let set = numbered(&set, &set_project_host(7, "portal"), id(A));
        let kept = merged(&set, &base());
        assert_eq!(kept.host, set.host);
        assert_eq!(kept.project_host, set.project_host);
        assert_eq!(kept.stamps, set.stamps);
        assert!(kept.overwritten.is_empty(), "{:?}", kept.overwritten);

        let a = numbered(&base(), &set_host(4), id(A));
        let b = numbered(&base(), &set_host(6), id(B));
        let split = merged(&a, &b);
        assert_eq!(
            split.overwritten,
            [(
                VIMS,
                Overwritten {
                    kept: Some(host_value(4)),
                    lost: Some(host_value(6)),
                    lost_stamp: Stamp { seq: 2, by: id(B) },
                }
            )]
            .into()
        );
        assert_eq!(*split.host_seen, [(id(A), 2), (id(B), 2)].into());
    }

    #[test]
    fn a_copy_from_before_host_settings_takes_them_back_whole_and_merges_to_the_held_copy() {
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let a = numbered(&base(), &set_host(4), id(A));
        let b = numbered(&base(), &set_host(6), id(B));
        let held = merged(&a, &b);
        let held = numbered(&held, &set_project_host(7, "portal"), id(A));
        let held = numbered(
            &held,
            &Edit::Dismiss {
                setting: SettingKey::ProjectHost(project),
            },
            id(A),
        );
        let held = numbered(&held, &set_factory(5), id(A));
        assert!(held.overwritten.contains_key(&VIMS));

        // The copy a protocol 7 machine sends back holds none of it, but keeps the factory.
        let mut copy = held.for_protocol(BEFORE_HOSTS);
        assert_ne!(copy, held);
        assert_eq!(copy.factory, held.factory);
        keep_family(&held, &mut copy, Family::Host);
        assert_eq!(copy.pool_stamp, Stamp::NONE);
        copy.pool_stamp = held.pool_stamp;
        assert_eq!(copy, held);
        assert_eq!(took_from_protocol_7(&held, &held.for_protocol(7)), held);

        // A copy with edits of its own, a factory one included, brings them and keeps the host
        // part.
        let theirs = numbered(&held, &set_project(9, "nine"), id(B));
        let theirs = numbered(&theirs, &set_factory(7), id(B)).for_protocol(BEFORE_HOSTS);
        let out = took_from_protocol_7(&held, &theirs);
        assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
        assert_eq!(out.factory, Some(factory_settings(7)));
        assert_eq!(out.host, held.host);
        assert_eq!(out.project_host, held.project_host);
        assert_eq!(out.overwritten, held.overwritten);
        assert_eq!(out.host_seen, held.host_seen);
        for (key, stamp) in held.stamps.iter().filter(|(k, _)| k.setting().is_host()) {
            assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
        }
    }

    #[tokio::test]
    async fn taking_a_copy_raises_the_host_seen_only_from_a_peer_on_protocol_8() {
        let (_dir, coordinator) = alone();
        let held = numbered(&base(), &set_host(5), id(A));
        lock(&coordinator.store)
            .apply_settings(held.clone())
            .unwrap();
        let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
        theirs.host_seen.insert(id(9), 40);

        coordinator
            .take_settings(id(B), BEFORE_HOSTS, theirs.clone())
            .await
            .unwrap();
        let after = lock(&coordinator.store).settings().unwrap();
        assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
        assert_eq!(after.host_seen, held.host_seen, "from protocol 7");

        coordinator
            .take_settings(id(B), HOSTS_SINCE, theirs)
            .await
            .unwrap();
        let after = lock(&coordinator.store).settings().unwrap();
        assert_eq!(*after.host_seen, [(id(A), 2), (id(9), 40)].into());
    }

    #[test]
    fn a_host_key_is_judged_by_the_host_seen_and_not_by_the_factory_seen_or_seen() {
        // Each side holds its own edit of Vims's settings, and a `seen` and a factory `seen`
        // that cover the other side's edits, as a protocol 7 machine passes them on. Only the
        // host `seen` says neither side holds the other's host edit.
        let side = |by: u128, vcpu: u32| {
            let mut side = numbered(&base(), &set_host(vcpu), id(by));
            side.seen = [(id(A), 2), (id(B), 2)].into();
            *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
            side
        };
        let (a, b) = (side(A, 4), side(B, 6));
        let out = merged(&a, &b);
        assert_eq!(
            out.overwritten,
            [(
                VIMS,
                Overwritten {
                    kept: Some(host_value(4)),
                    lost: Some(host_value(6)),
                    lost_stamp: Stamp { seq: 2, by: id(B) },
                }
            )]
            .into()
        );
        let mut covered = b.clone();
        covered.host_seen.insert(id(A), 2);
        assert!(merged(&a, &covered).overwritten.is_empty());
    }

    #[test]
    fn a_split_host_edit_relayed_by_a_protocol_7_machine_raises_an_item_on_meeting() {
        let a = numbered(&base(), &set_host(4), id(A));
        let c = numbered(&base(), &set_host(6), id(9));
        let b = merge(&a.for_protocol(7), &c.for_protocol(7)).for_protocol(7);
        let a = took_from_protocol_7(&a, &b);
        let c = took_from_protocol_7(&c, &b);
        assert_eq!(a.seen, c.seen);
        assert_eq!(a.host.values().next(), Some(&vims(4)));
        assert_eq!(c.host.values().next(), Some(&vims(6)));

        let out = merged(&a, &c);

        assert_eq!(out.host.values().next(), Some(&vims(4)));
        assert_eq!(
            out.overwritten,
            [(
                VIMS,
                Overwritten {
                    kept: Some(host_value(4)),
                    lost: Some(host_value(6)),
                    lost_stamp: Stamp { seq: 2, by: id(9) },
                }
            )]
            .into()
        );
    }

    #[test]
    fn copies_passed_between_a_protocol_7_and_a_protocol_8_machine_keep_their_number() {
        let held = numbered(&base(), &set_host(5), id(A));
        let held = numbered(&held, &set_factory(3), id(A));
        let held = numbered(&held, &set_project(7, "p"), id(A));
        let mut older = held.for_protocol(7);
        let mut newer = held.clone();
        for exchange in 0..20 {
            older = merge(&older, &newer.for_protocol(7)).for_protocol(7);
            newer = took_from_protocol_7(&newer, &older);
            assert_eq!(newer, held, "exchange {exchange}");
            assert_eq!(older.seq, held.seq, "exchange {exchange}");
        }
    }

    #[test]
    fn a_copy_whose_host_seen_falls_short_of_its_host_stamps_keeps_its_number_on_a_merge() {
        // Its host edits are implied by the host stamps it holds, as `host_seen` reads them, so
        // a merge that brings nothing new does not take a new number for the field alone.
        let mut held = numbered(&base(), &set_host(5), id(A));
        held.host_seen.clear();
        let out = merge(&held, &base());
        assert_eq!(out.seq, held.seq, "{out:?}");
        assert_eq!(*out.host_seen, [(id(A), 2)].into());
        // A merge that does bring something new still takes one.
        let theirs = numbered(&base(), &set_project(9, "nine"), id(B));
        assert_eq!(merge(&held, &theirs).seq, held.seq + 1);
    }

    #[test]
    fn a_host_edit_is_not_sent_to_an_acting_machine_on_a_protocol_before_8() {
        let (_dir, coordinator) = alone();
        let dismiss = Edit::Dismiss { setting: VIMS };
        for (speaks, host, factory) in [(7, Some(7), None), (8, None, None)] {
            lock(&coordinator.speaks).insert(id(B), speaks);
            for edit in [set_host(4), set_project_host(7, "portal"), dismiss.clone()] {
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Default::default()),
                    host,
                    "{speaks}: {edit:?}"
                );
            }
            assert_eq!(
                coordinator.uncarried(id(B), &set_factory(4), Default::default()),
                factory,
                "{speaks}"
            );
            assert_eq!(
                coordinator.uncarried(id(B), &set_project(7, "p"), Default::default()),
                None
            );
        }
    }

    #[test]
    fn an_acting_machine_too_old_for_a_setting_says_which_protocol_each_kind_needs() {
        let acting = id(B);
        let text = CoordinatorError::Older { acting, speaks: 7 }.to_string();
        assert!(text.contains("protocol 7"), "{text}");
        assert!(text.contains("host setting"), "{text}");
        assert!(text.contains(&format!("protocol {HOSTS_SINCE}")), "{text}");
    }

    mod settings_family {
        use super::*;

        #[test]
        fn an_acting_machine_too_old_for_some_families_names_each_and_the_protocol_it_needs() {
            use foundry_proto::messages::{
                ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, AWAY_SINCE, COUNCIL_SETTINGS_SINCE,
                DIRECTOR_SETTINGS_SINCE, DISMISSED_SINCE, FLEET_LIMITS_SINCE, LEARNINGS_SINCE,
                MACHINE_PAUSE_SINCE, QUEUE_RECORD_SINCE,
            };
            assert_eq!(
                older(MIN_PROTOCOL),
                format!(
                    "which does not carry host, schedule, skill, lesson, account, director, \
                    learning, machine pause, council, away, Codex account, merge queue, \
                    dismissed card or fleet limit settings, so the edit was not sent; a host setting can be \
                    edited once the acting coordinator speaks protocol {HOSTS_SINCE}, a schedule \
                    once it speaks protocol {SCHEDULES_SINCE}, a skill once it speaks protocol \
                    {SKILLS_SINCE}, a lesson once it speaks protocol {LESSONS_SINCE}, an account \
                    setting once it speaks protocol {ACCOUNTS_SINCE}, a Director setting once it \
                    speaks protocol {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(HOSTS_SINCE),
                format!(
                    "which does not carry schedule, skill, lesson, account, director, learning, \
                    machine pause, council, away, Codex account, merge queue, dismissed card or fleet limit \
                    settings, so the edit was not sent; a schedule can be edited once the acting \
                    coordinator speaks protocol {SCHEDULES_SINCE}, a skill once it speaks protocol \
                    {SKILLS_SINCE}, a lesson once it speaks protocol {LESSONS_SINCE}, an account \
                    setting once it speaks protocol {ACCOUNTS_SINCE}, a Director setting once it \
                    speaks protocol {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(SCHEDULES_SINCE),
                format!(
                    "which does not carry skill, lesson, account, director, learning, machine \
                    pause, council, away, Codex account, merge queue, dismissed card or fleet limit settings, \
                    so the edit was not sent; a skill can be edited once the acting coordinator \
                    speaks protocol {SKILLS_SINCE}, a lesson once it speaks protocol \
                    {LESSONS_SINCE}, an account setting once it speaks protocol {ACCOUNTS_SINCE}, \
                    a Director setting once it speaks protocol {DIRECTOR_SETTINGS_SINCE}, a \
                    learning once it speaks protocol {LEARNINGS_SINCE}, a machine pause once it \
                    speaks protocol {MACHINE_PAUSE_SINCE}, a council setting once it speaks \
                    protocol {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks \
                    protocol {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(SKILLS_SINCE),
                format!(
                    "which does not carry lesson, account, director, learning, machine pause, \
                    council, away, Codex account, merge queue, dismissed card or fleet limit settings, so the \
                    edit was not sent; a lesson can be edited once the acting coordinator speaks \
                    protocol {LESSONS_SINCE}, an account setting once it speaks protocol \
                    {ACCOUNTS_SINCE}, a Director setting once it speaks protocol \
                    {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(LESSONS_SINCE),
                format!(
                    "which does not carry account, director, learning, machine pause, council, \
                    away, Codex account, merge queue, dismissed card or fleet limit settings, so the edit was \
                    not sent; an account setting can be edited once the acting coordinator speaks \
                    protocol {ACCOUNTS_SINCE}, a Director setting once it speaks protocol \
                    {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(ACCOUNTS_SINCE),
                format!(
                    "which does not carry director, learning, machine pause, council, away, Codex \
                    account, merge queue, dismissed card or fleet limit settings, so the edit was not sent; a \
                    Director setting can be edited once the acting coordinator speaks protocol \
                    {DIRECTOR_SETTINGS_SINCE}, a learning once it speaks protocol \
                    {LEARNINGS_SINCE}, a machine pause once it speaks protocol \
                    {MACHINE_PAUSE_SINCE}, a council setting once it speaks protocol \
                    {COUNCIL_SETTINGS_SINCE}, a notification setting once it speaks protocol \
                    {AWAY_SINCE}, a Codex account setting once it speaks protocol \
                    {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks protocol \
                    {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(DIRECTOR_SETTINGS_SINCE),
                format!(
                    "which does not carry learning, machine pause, council, away, Codex account, \
                    merge queue, dismissed card or fleet limit settings, so the edit was not sent; a learning \
                    can be edited once the acting coordinator speaks protocol {LEARNINGS_SINCE}, a \
                    machine pause once it speaks protocol {MACHINE_PAUSE_SINCE}, a council setting \
                    once it speaks protocol {COUNCIL_SETTINGS_SINCE}, a notification setting once \
                    it speaks protocol {AWAY_SINCE}, a Codex account setting once it speaks \
                    protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting once it speaks \
                    protocol {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks protocol \
                    {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(LEARNINGS_SINCE),
                format!(
                    "which does not carry machine pause, council, away, Codex account, merge queue, \
                     dismissed card or fleet limit settings, so the edit was not sent; a machine pause can be \
                    edited once the acting coordinator speaks protocol {MACHINE_PAUSE_SINCE}, a \
                    council setting once it speaks protocol {COUNCIL_SETTINGS_SINCE}, a \
                    notification setting once it speaks protocol {AWAY_SINCE}, a Codex account \
                    setting once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting \
                    once it speaks protocol {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it \
                    speaks protocol {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(MACHINE_PAUSE_SINCE),
                format!(
                    "which does not carry council, away, Codex account, merge queue, dismissed \
                    card or fleet limit settings, so the edit was not sent; a council setting can be edited once \
                    the acting coordinator speaks protocol {COUNCIL_SETTINGS_SINCE}, a \
                    notification setting once it speaks protocol {AWAY_SINCE}, a Codex account \
                    setting once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting \
                    once it speaks protocol {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it \
                    speaks protocol {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(COUNCIL_SETTINGS_SINCE),
                format!(
                    "which does not carry away, Codex account, merge queue, dismissed card or fleet limit \
                    settings, so the edit was not sent; a notification setting can be edited once \
                    the acting coordinator speaks protocol {AWAY_SINCE}, a Codex account setting \
                    once it speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue setting once it \
                    speaks protocol {QUEUE_RECORD_SINCE}, a \
                    dismissed card once it speaks \
                    protocol {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(AGENT_PROVIDERS_SINCE - 1),
                format!(
                    "which does not carry Codex account, merge queue, dismissed card or fleet limit settings, \
                    so the edit was not sent; a Codex account setting can be edited once the \
                    acting coordinator speaks protocol {AGENT_PROVIDERS_SINCE}, a merge queue \
                    setting once it speaks protocol {QUEUE_RECORD_SINCE}, a \
                    dismissed card once \
                    it speaks protocol {DISMISSED_SINCE} and a fleet limit once it speaks protocol \
                    {FLEET_LIMITS_SINCE}"
                )
            );
            assert_eq!(
                older(foundry_proto::messages::PROTOCOL),
                older(FLEET_LIMITS_SINCE - 1)
            );
        }

        #[test]
        fn only_the_factory_family_reads_seen_in_place_of_an_empty_family_seen() {
            let keys = [
                (Family::Factory, SettingKey::Factory),
                (Family::Host, SettingKey::Host(HostKind::Vims)),
                (
                    Family::Schedule,
                    SettingKey::Schedule(foundry_proto::ids::ScheduleId::random()),
                ),
                (
                    Family::Skill,
                    SettingKey::Skill(foundry_proto::ids::SkillId::random()),
                ),
                (
                    Family::Lesson,
                    SettingKey::Lesson(foundry_proto::ids::LessonId([7; 16])),
                ),
                (Family::Account, SettingKey::AccountDefaults),
                (
                    Family::Account,
                    SettingKey::AccountOrder(foundry_proto::factory::Provider::Claude),
                ),
                (Family::Director, SettingKey::Director),
                (
                    Family::Learning,
                    SettingKey::Learning(ProjectId::random(), 1),
                ),
                (Family::Pause, SettingKey::Paused(id(9))),
                (Family::Council, SettingKey::Council),
                (Family::Away, SettingKey::Away),
                (
                    Family::Codex,
                    SettingKey::AccountOrder(foundry_proto::factory::Provider::Codex),
                ),
                (Family::Queue, SettingKey::ProjectQueue(ProjectId::random())),
                (
                    Family::Dismissed,
                    SettingKey::Dismissed("factory_idle:one".into()),
                ),
            ];
            for (family, key) in keys {
                let mut copy = SharedSettings::default();
                copy.stamps
                    .insert(StampKey::Setting(key), Stamp { seq: 2, by: id(A) });
                copy.seen = [(id(A), 2), (id(B), 9)].into();
                let read = family_seen(&copy, family);
                if family == Family::Factory {
                    assert_eq!(read, [(id(A), 2), (id(B), 9)].into(), "{family:?}");
                } else {
                    assert_eq!(read, [(id(A), 2)].into(), "{family:?}");
                }
                copy.seen_mut(family).insert(id(8), 1);
                assert_eq!(
                    family_seen(&copy, family),
                    [(id(A), 2), (id(8), 1)].into(),
                    "{family:?}"
                );
            }
        }

        #[test]
        fn a_forwarded_edit_is_refused_with_its_family_s_name_and_protocol() {
            let acting = id(B);
            assert_eq!(
                passed_on_refusal(&SettingKey::Host(HostKind::Vims), acting, MIN_PROTOCOL),
                format!(
                    "cannot pass a host setting on to {acting}, the acting coordinator, which \
                     speaks protocol {MIN_PROTOCOL}: host settings need protocol {HOSTS_SINCE}"
                )
            );
        }
    }

    // --- what a waiting edit does next ---

    const EARLY: Duration = Duration::from_secs(1);

    #[test]
    fn the_acting_machine_numbers_once_caught_up_or_after_the_offline_limit() {
        let (held, all) = (base(), reachable(&[id(A), id(B)]));
        assert_eq!(
            next(id(A), None, &held, &all, false, true, EARLY),
            Next::Number
        );
        assert_eq!(
            next(id(A), None, &held, &all, false, false, EARLY),
            Next::Wait
        );
        let late = OFFLINE_AFTER;
        assert_eq!(
            next(id(A), None, &held, &all, false, false, late),
            Next::Number
        );
        // A forwarded edit is numbered the same way.
        let from = Some(id(B));
        assert_eq!(
            next(id(A), from, &held, &all, false, true, EARLY),
            Next::Number
        );
    }

    #[test]
    fn an_edit_on_a_machine_that_does_not_act_goes_to_the_one_that_does() {
        let (held, all) = (base(), reachable(&[id(A), id(B)]));
        assert_eq!(
            next(id(B), None, &held, &all, false, false, EARLY),
            Next::Send(id(A))
        );
        let other = Some(id(9));
        assert_eq!(
            next(id(B), other, &held, &all, false, false, EARLY),
            Next::Send(id(A))
        );
        // With the first machine out of reach, the next one acts.
        let alone = reachable(&[id(B)]);
        assert_eq!(
            next(id(B), None, &held, &alone, false, true, EARLY),
            Next::Number
        );
    }

    #[test]
    fn an_edit_from_the_acting_machine_waits_until_it_sends_a_copy_or_the_offline_limit() {
        let (held, all) = (base(), reachable(&[id(A), id(B)]));
        let from = Some(id(A));
        assert_eq!(
            next(id(B), from, &held, &all, false, true, EARLY),
            Next::Wait
        );
        assert_eq!(
            next(id(B), from, &held, &all, true, true, EARLY),
            Next::Send(id(A))
        );
        let late = OFFLINE_AFTER;
        assert_eq!(
            next(id(B), from, &held, &all, false, true, late),
            Next::Send(id(A))
        );
    }

    #[test]
    fn a_copy_from_the_sender_that_hands_this_machine_the_role_numbers_the_edit_here() {
        // The sender's copy, counted as a copy since the edit arrived, put this machine first.
        let mut held = base();
        held.priority = vec![id(B), id(A)];
        let all = reachable(&[id(A), id(B)]);
        assert_eq!(
            next(id(B), Some(id(A)), &held, &all, true, true, EARLY),
            Next::Number
        );
    }

    #[test]
    fn an_edit_takes_the_next_number_and_stamps_its_setting() {
        let held = base();
        let next = numbered(&held, &set_project(7, "p"), id(B));
        assert_eq!(next.seq, 2);
        assert_eq!(next.seen, [(id(B), 2)].into());
        assert_eq!(
            next.stamps[&StampKey::Setting(SettingKey::Project(project(7, "p").id))],
            Stamp { seq: 2, by: id(B) }
        );
        assert_eq!(project_named(&next, 7).as_deref(), Some("p"));
        assert_eq!(next.machines, held.machines);
        assert_eq!(next.priority, held.priority);
    }

    #[test]
    fn a_removal_keeps_its_stamp() {
        let held = numbered(&base(), &set_project(7, "p"), id(A));
        let id7 = project(7, "p").id;
        let next = numbered(&held, &Edit::RemoveProject { id: id7 }, id(A));
        assert_eq!(project_named(&next, 7), None);
        assert_eq!(
            next.stamps[&StampKey::Setting(SettingKey::Project(id7))],
            Stamp { seq: 3, by: id(A) }
        );
    }

    #[test]
    fn each_kind_of_edit_changes_its_setting() {
        let mut held = base();
        let c = Machine {
            id: id(9),
            name: "c".into(),
            address: "100.64.0.9".into(),
            key: Hex::default(),
        };
        held = numbered(
            &held,
            &Edit::SetMachine {
                machine: c.clone(),
                protocol: None,
            },
            id(A),
        );
        assert!(held.machines.contains(&c));
        held = numbered(&held, &Edit::Priority { order: vec![id(9)] }, id(A));
        assert_eq!(held.priority, vec![id(9)]);
        held = numbered(
            &held,
            &Edit::SetLimits {
                machine: id(9),
                limits: limits(3),
            },
            id(A),
        );
        assert_eq!(held.limits[&id(9)], limits(3));
        held = numbered(&held, &Edit::RemoveLimits { machine: id(9) }, id(A));
        assert!(!held.limits.contains_key(&id(9)));
        held = numbered(&held, &Edit::RemoveMachine { id: id(9) }, id(A));
        assert!(!held.machines.contains(&c));
        assert_eq!(held.seq, 6);
    }

    #[test]
    fn a_copy_that_dropped_a_machines_key_does_not_take_it_from_the_same_edit() {
        let c = Machine {
            id: id(9),
            name: "c".into(),
            address: "100.64.0.9".into(),
            key: Hex::of(&[0xab; 32]),
        };
        let keyed = numbered(
            &base(),
            &Edit::SetMachine {
                machine: c.clone(),
                protocol: None,
            },
            id(A),
        );
        // As a machine from before keys were listed holds the same edit.
        let mut stripped = keyed.clone();
        for m in &mut stripped.machines {
            m.key = Hex::default();
        }

        keep_keys(&keyed, &mut stripped);

        assert!(stripped.machines.contains(&c), "{:?}", stripped.machines);
        assert_eq!(
            merged(&keyed, &stripped),
            keyed,
            "the merge takes no new number"
        );
    }

    #[tokio::test]
    async fn a_copy_from_a_machine_that_drops_keys_changes_nothing_held() {
        let (_dir, coordinator) = alone();
        let c = Machine {
            id: id(9),
            name: "c".into(),
            address: "100.64.0.9".into(),
            key: Hex::of(&[0xab; 32]),
        };
        let keyed = numbered(
            &base(),
            &Edit::SetMachine {
                machine: c,
                protocol: None,
            },
            id(A),
        );
        lock(&coordinator.store)
            .apply_settings(keyed.clone())
            .unwrap();
        let mut stripped = keyed.clone();
        for m in &mut stripped.machines {
            m.key = Hex::default();
        }

        coordinator
            .take_settings(id(B), foundry_proto::messages::PROTOCOL, stripped)
            .await
            .unwrap();

        assert_eq!(lock(&coordinator.store).settings().unwrap(), keyed);
    }

    #[test]
    fn a_copy_without_a_key_from_another_edit_keeps_its_own_value() {
        let c = Machine {
            id: id(9),
            name: "c".into(),
            address: "100.64.0.9".into(),
            key: Hex::of(&[0xab; 32]),
        };
        let keyed = numbered(
            &base(),
            &Edit::SetMachine {
                machine: c.clone(),
                protocol: None,
            },
            id(A),
        );
        let renamed = Machine {
            name: "renamed".into(),
            key: Hex::default(),
            ..c
        };
        let mut later = numbered(
            &keyed,
            &Edit::SetMachine {
                machine: renamed.clone(),
                protocol: None,
            },
            id(B),
        );

        keep_keys(&keyed, &mut later);

        assert!(later.machines.contains(&renamed), "{:?}", later.machines);
    }

    #[test]
    fn after_a_split_the_side_with_the_higher_number_holds_and_an_item_shows_both() {
        let id7 = project(7, "x").id;
        // Side a: one edit. Side b: an unrelated edit, then the same setting, later.
        let a = numbered(&base(), &set_project(7, "from a"), id(A));
        let b = numbered(&base(), &Edit::RemoveLimits { machine: id(B) }, id(B));
        let b = numbered(&b, &set_project(7, "from b"), id(B));
        let out = merged(&a, &b);
        assert_eq!(project_named(&out, 7).as_deref(), Some("from b"));
        assert_eq!(
            out.overwritten[&SettingKey::Project(id7)],
            Overwritten {
                kept: Some(SettingValue::Project(project(7, "from b"))),
                lost: Some(SettingValue::Project(project(7, "from a"))),
                lost_stamp: Stamp { seq: 2, by: id(A) },
            }
        );
        assert_eq!(
            out.stamps[&StampKey::Overwritten(SettingKey::Project(id7))],
            Stamp { seq: 3, by: id(B) }
        );
    }

    #[test]
    fn an_equal_number_goes_to_the_lower_machine_id() {
        let a = numbered(&base(), &set_project(7, "from a"), id(A));
        let b = numbered(&base(), &set_project(7, "from b"), id(B));
        let out = merged(&a, &b);
        assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
        assert_eq!(out.overwritten.len(), 1);
    }

    #[test]
    fn three_sides_of_a_split_reach_one_result_in_any_order_and_the_item_keeps_the_runner_up() {
        const C: u128 = 3;
        let id7 = project(7, "x").id;
        // Three sides each edit project 7, numbered 2 by a, 3 by b and 4 by c. As text, a's
        // value sorts after b's, so the item cannot reach b's value by text alone.
        let a = numbered(&base(), &set_project(7, "from the first side"), id(A));
        let b = numbered(&base(), &set_project(8, "b's other"), id(B));
        let b = numbered(&b, &set_project(7, "from b"), id(B));
        let mut c = base();
        for n in [9, 10] {
            c = numbered(&c, &set_project(n, "c's other"), id(C));
        }
        let c = numbered(&c, &set_project(7, "from c"), id(C));

        let copies = [("a", &a), ("b", &b), ("c", &c)];
        let mut results = Vec::new();
        for [x, y, z] in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let ((nx, x), (ny, y), (nz, z)) = (copies[x], copies[y], copies[z]);
            results.push((format!("({nx} {ny}) {nz}"), merge(&merge(x, y), z)));
            // Two machines that each met the third side meet each other.
            results.push((
                format!("({nx} {nz}) ({ny} {nz})"),
                merge(&merge(x, z), &merge(y, z)),
            ));
        }
        let (_, first) = &results[0];
        for (order, result) in &results {
            assert!(
                same_settings(result, first),
                "{order} gives {:?}, not {:?}",
                result.overwritten,
                first.overwritten
            );
        }
        assert_eq!(project_named(first, 7).as_deref(), Some("from c"));
        // The item shows the value that held and the latest edit it replaced.
        assert_eq!(
            first.overwritten[&SettingKey::Project(id7)],
            Overwritten {
                kept: Some(SettingValue::Project(project(7, "from c"))),
                lost: Some(SettingValue::Project(project(7, "from b"))),
                lost_stamp: Stamp { seq: 3, by: id(B) },
            }
        );
    }

    #[test]
    fn edits_to_different_settings_on_each_side_both_hold_with_no_item() {
        let a = numbered(&base(), &set_project(7, "from a"), id(A));
        let b = numbered(
            &base(),
            &Edit::SetLimits {
                machine: id(B),
                limits: limits(2),
            },
            id(B),
        );
        let out = merged(&a, &b);
        assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
        assert_eq!(out.limits[&id(B)], limits(2));
        assert!(out.overwritten.is_empty());
        assert_eq!(out.seen, [(id(A), 2), (id(B), 2)].into());
        // The result is neither input, so it takes a number above both.
        assert_eq!(out.seq, 3);
    }

    #[test]
    fn a_takeover_that_edits_what_the_old_coordinator_edited_is_no_conflict() {
        let old = numbered(&base(), &set_project(7, "by a"), id(A));
        // B took over holding a's copy, and edits the same project.
        let new = numbered(&old, &set_project(7, "by b"), id(B));
        let out = merged(&old, &new);
        assert_eq!(project_named(&out, 7).as_deref(), Some("by b"));
        assert!(out.overwritten.is_empty());
        assert_eq!(out, new);
    }

    #[test]
    fn a_machine_that_was_only_behind_takes_the_newer_copy_unchanged() {
        let behind = base();
        let ahead = numbered(&base(), &set_project(7, "p"), id(A));
        let ahead = numbered(&ahead, &set_project(7, "q"), id(A));
        let out = merged(&behind, &ahead);
        assert_eq!(out, ahead);
    }

    #[test]
    fn a_removal_on_one_side_holds_unless_the_other_side_edited_it_later() {
        let synced = numbered(&base(), &set_project(7, "p"), id(A));
        let id7 = project(7, "p").id;
        let removed = numbered(&synced, &Edit::RemoveProject { id: id7 }, id(A));
        // The other side made no edit to it.
        let other = numbered(&synced, &Edit::RemoveLimits { machine: id(B) }, id(B));
        let out = merged(&removed, &other);
        assert_eq!(project_named(&out, 7), None);
        assert!(out.overwritten.is_empty());
        // The other side edited it later: that edit holds, and both values show.
        let other = numbered(&other, &set_project(7, "kept"), id(B));
        let out = merged(&removed, &other);
        assert_eq!(project_named(&out, 7).as_deref(), Some("kept"));
        assert_eq!(
            out.overwritten[&SettingKey::Project(id7)],
            Overwritten {
                kept: Some(SettingValue::Project(project(7, "kept"))),
                lost: None,
                lost_stamp: Stamp { seq: 3, by: id(A) },
            }
        );
    }

    fn listed_machine(n: u128, address: &str) -> Machine {
        Machine {
            id: id(n),
            name: format!("m{n}"),
            address: address.into(),
            key: Hex::default(),
        }
    }

    fn lists(settings: &SharedSettings, n: u128) -> bool {
        settings.machines.iter().any(|m| m.id == id(n))
    }

    #[test]
    fn a_machine_removed_on_one_side_stays_removed_though_it_listed_itself_later_on_the_other() {
        const C: u128 = 9;
        let key = StampKey::Setting(SettingKey::Machine(id(C)));
        let synced = numbered(
            &base(),
            &Edit::SetMachine {
                machine: listed_machine(C, "100.64.0.9"),
                protocol: None,
            },
            id(A),
        );
        let removed = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
        // C missed the removal and, acting alone, lists itself again at new addresses: its
        // stamp is the higher one.
        let mut on_c = synced.clone();
        for n in 0..3 {
            let machine = listed_machine(C, &format!("100.64.1.{n}"));
            on_c = numbered(
                &on_c,
                &Edit::SetMachine {
                    machine,
                    protocol: None,
                },
                id(C),
            );
        }
        assert!(stamp(&on_c, &key) > stamp(&removed, &key));

        let out = merged(&removed, &on_c);

        assert!(!lists(&out, C), "the removed machine is listed again");
        assert!(out.is_removed(id(C)));
    }

    #[test]
    fn a_machine_that_missed_a_removal_and_took_the_removed_machines_copy_drops_it_on_meeting_the_removal()
     {
        const C: u128 = 9;
        let synced = numbered(
            &base(),
            &Edit::SetMachine {
                machine: listed_machine(C, "100.64.0.9"),
                protocol: None,
            },
            id(A),
        );
        // A and B hold the removal. C missed it and lists itself again; D, offline during the
        // removal, links with C first and takes C's copy.
        let removed = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
        let mut on_c = synced.clone();
        for n in 0..2 {
            let machine = listed_machine(C, &format!("100.64.1.{n}"));
            on_c = numbered(
                &on_c,
                &Edit::SetMachine {
                    machine,
                    protocol: None,
                },
                id(C),
            );
        }
        let on_d = merged(&synced, &on_c);
        assert!(lists(&on_d, C), "D lists C until it hears of the removal");

        // D meets a machine that holds the removal: C is removed on both, in either order, and
        // merging every copy in any grouping gives the same result.
        let out = merged(&on_d, &removed);
        assert!(!lists(&out, C) && out.is_removed(id(C)));
        let other_grouping = merged(&merged(&removed, &on_c), &on_d);
        assert_eq!(out.machines, other_grouping.machines);
        assert_eq!(out.stamps, other_grouping.stamps);
    }

    #[test]
    fn two_removals_of_one_machine_keep_the_higher_stamp() {
        const C: u128 = 9;
        let key = StampKey::Setting(SettingKey::Machine(id(C)));
        let synced = numbered(
            &base(),
            &Edit::SetMachine {
                machine: listed_machine(C, "100.64.0.9"),
                protocol: None,
            },
            id(A),
        );
        let on_a = numbered(&synced, &Edit::RemoveMachine { id: id(C) }, id(A));
        let on_b = numbered(
            &numbered(&synced, &Edit::RemoveLimits { machine: id(B) }, id(B)),
            &Edit::RemoveMachine { id: id(C) },
            id(B),
        );

        let out = merged(&on_a, &on_b);

        assert!(!lists(&out, C));
        assert_eq!(
            stamp(&out, &key),
            stamp(&on_a, &key).max(stamp(&on_b, &key))
        );
    }

    #[test]
    fn a_dismissed_item_stays_dismissed_when_it_meets_a_copy_that_still_holds_it() {
        let a = numbered(&base(), &set_project(7, "from a"), id(A));
        let b = numbered(&base(), &set_project(7, "from b"), id(B));
        let joined = merged(&a, &b);
        let key = SettingKey::Project(project(7, "p").id);
        assert!(joined.overwritten.contains_key(&key));
        let dismissed = numbered(
            &joined,
            &Edit::Dismiss {
                setting: key.clone(),
            },
            id(A),
        );
        assert!(dismissed.overwritten.is_empty());
        let out = merged(&dismissed, &joined);
        assert!(out.overwritten.is_empty());
        assert_eq!(out, dismissed);
        // So does a side that held only one of the split's copies.
        let out = merged(&dismissed, &b);
        assert!(out.overwritten.is_empty());
        assert_eq!(project_named(&out, 7).as_deref(), Some("from a"));
    }

    #[test]
    fn a_dismissal_made_during_a_split_does_not_hide_a_conflict_the_split_raised() {
        let a = numbered(&base(), &set_project(7, "from a"), id(A));
        let b = numbered(&base(), &set_project(7, "from b"), id(B));
        let joined = merged(&a, &b);
        let key = SettingKey::Project(project(7, "p").id);
        // Split again. One side edits the project, then dismisses the old item; the other
        // side edits the project too.
        let x = numbered(&joined, &set_project(7, "x"), id(A));
        let x = numbered(
            &x,
            &Edit::Dismiss {
                setting: key.clone(),
            },
            id(A),
        );
        let y = numbered(&joined, &set_project(7, "y"), id(B));
        let out = merged(&x, &y);
        assert_eq!(project_named(&out, 7).as_deref(), Some("x"));
        assert_eq!(
            out.overwritten.get(&key),
            Some(&Overwritten {
                kept: Some(SettingValue::Project(project(7, "x"))),
                lost: Some(SettingValue::Project(project(7, "y"))),
                lost_stamp: y.stamps[&StampKey::Setting(key.clone())],
            })
        );
        // The new item can itself be dismissed.
        let dismissed = numbered(&out, &Edit::Dismiss { setting: key }, id(A));
        assert!(merged(&dismissed, &y).overwritten.is_empty());
        assert!(merged(&dismissed, &x).overwritten.is_empty());
    }

    #[test]
    fn copies_that_differ_only_in_the_order_of_their_lists_merge_to_one_order() {
        let mut a = numbered(&base(), &set_project(9, "nine"), id(A));
        a = numbered(&a, &set_project(8, "eight"), id(A));
        let mut b = a.clone();
        b.projects.reverse();
        b.machines.reverse();
        assert_eq!(merge(&a, &b).projects, merge(&b, &a).projects);
        assert_eq!(merge(&a, &b).machines, merge(&b, &a).machines);
    }

    #[test]
    fn the_merged_seq_is_the_higher_one_when_the_result_is_that_copy() {
        let a = numbered(&base(), &set_project(7, "p"), id(A));
        let mut same = a.clone();
        same.seq = 9;
        let out = merged(&a, &same);
        assert_eq!(out.seq, 9);
        // A copy with a higher seq that the merge changes is passed by one.
        let mut stale = base();
        stale.seq = 9;
        let out = merged(&a, &stale);
        assert_eq!(project_named(&out, 7).as_deref(), Some("p"));
        assert_eq!(out.seq, 10);
    }

    // --- the ids of numbered edits ---

    #[test]
    fn a_merge_keeps_the_numbered_edit_ids_of_both_copies() {
        let (x, y) = (EditId::random(), EditId::random());
        let mut a = numbered(&base(), &set_project(7, "from a"), id(A));
        remember(&mut a, x, Stamp { seq: 2, by: id(A) });
        let mut b = numbered(&base(), &set_project(8, "from b"), id(B));
        remember(&mut b, y, Stamp { seq: 2, by: id(B) });
        let out = merged(&a, &b);
        assert_eq!(
            out.numbered,
            [
                (x, Stamp { seq: 2, by: id(A) }),
                (y, Stamp { seq: 2, by: id(B) })
            ]
            .into()
        );
    }

    #[test]
    fn one_id_numbered_on_two_sides_of_a_split_keeps_the_higher_stamp() {
        let x = EditId::random();
        let mut a = numbered(&base(), &set_project(7, "p"), id(A));
        remember(&mut a, x, Stamp { seq: 2, by: id(A) });
        let mut b = numbered(&base(), &Edit::RemoveLimits { machine: id(B) }, id(B));
        b = numbered(&b, &set_project(7, "p"), id(B));
        remember(&mut b, x, Stamp { seq: 3, by: id(B) });
        assert_eq!(merged(&a, &b).numbered[&x], Stamp { seq: 3, by: id(B) });
    }

    #[test]
    fn an_id_numbered_far_below_the_newest_is_forgotten_whatever_the_order() {
        let (old, new) = (EditId::random(), EditId::random());
        let low = Stamp { seq: 2, by: id(A) };
        let high = Stamp {
            seq: 2 + NUMBERED_KEPT,
            by: id(B),
        };
        let mut a = base();
        a.seq = low.seq;
        remember(&mut a, old, low);
        let mut b = base();
        b.seq = high.seq;
        remember(&mut b, new, high);
        let out = merged(&a, &b);
        assert_eq!(out.numbered, [(new, high)].into());

        // One number closer, both are kept.
        let mut near = b.clone();
        near.numbered.clear();
        remember(
            &mut near,
            new,
            Stamp {
                seq: high.seq - 1,
                ..high
            },
        );
        assert_eq!(merged(&a, &near).numbered.len(), 2);

        // Remembering a newer id forgets one that falls out of the window.
        remember(&mut a, new, high);
        assert_eq!(a.numbered, [(new, high)].into());
    }

    #[test]
    fn a_factory_setting_with_no_stamp_is_kept_by_a_merge() {
        use foundry_proto::factory::{FactorySettings, ProjectFactory};

        let project = ProjectId(uuid::Uuid::from_u128(7));
        let fleet = FactorySettings {
            max_runs: 5,
            ..FactorySettings::default()
        };
        let one = ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: false,
            ..Default::default()
        };
        let mut a = base();
        a.factory = Some(fleet.clone());
        a.project_factory.insert(project, one.clone());
        let out = merged(&a, &base());
        assert_eq!(out.factory, Some(fleet));
        assert_eq!(out.project_factory.get(&project), Some(&one));
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }

    #[test]
    fn copies_with_no_stamps_merge_with_no_item() {
        let mut a = base();
        a.projects = vec![project(7, "a")];
        let mut b = base();
        b.projects = vec![project(7, "b")];
        let out = merged(&a, &b);
        assert!(out.overwritten.is_empty());
        assert_eq!(out.projects.len(), 1);
    }

    // --- waiting on an id, and numbering one ---

    #[tokio::test]
    async fn two_waiters_on_one_id_each_read_its_answer_after_the_first_stops_waiting() {
        let (_dir, coordinator) = alone();
        let id = EditId::random();
        let first = coordinator.wait_on(id);
        let _second = coordinator.wait_on(id);
        drop(first);
        let outcome = Outcome::Refused {
            reason: "no".into(),
            conflict: false,
            field: None,
            runs: Vec::new(),
        };
        coordinator.take_answer(id, outcome.clone());
        let held = coordinator
            .known()
            .get(&id)
            .and_then(|known| known.answer.clone());
        assert_eq!(held, Some(outcome));
    }

    #[tokio::test]
    async fn one_id_made_twice_at_once_is_numbered_once() {
        let (_dir, coordinator) = alone();
        let id = EditId::random();
        let before = coordinator.held().await.unwrap().seq;
        let (own, forwarded) = tokio::join!(
            coordinator.edit_from(None, Instant::now(), id, set_project(7, "p")),
            coordinator.edit_from(
                Some(MachineId::random()),
                Instant::now(),
                id,
                set_project(7, "p")
            ),
        );
        assert_eq!(own.unwrap(), forwarded.unwrap());
        assert_eq!(coordinator.held().await.unwrap().seq, before + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_forwarded_edit_whose_settings_cannot_be_read_until_the_limit_ends_as_a_store_error()
    {
        let (dir, coordinator) = alone();
        lock(&coordinator.store)
            .apply_settings(SharedSettings {
                seq: 1,
                ..SharedSettings::default()
            })
            .unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute("UPDATE settings SET settings = 'unreadable'", [])
            .unwrap();
        let error = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                set_project(7, "unread"),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, CoordinatorError::Store(_)), "{error}");
    }

    /// A coordinator alone, holding settings, whose store then refuses every write.
    fn refusing_writes() -> (tempfile::TempDir, Arc<Coordinator>) {
        let (dir, coordinator) = alone();
        lock(&coordinator.store)
            .apply_settings(SharedSettings {
                seq: 1,
                ..SharedSettings::default()
            })
            .unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE UPDATE ON settings \
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        (dir, coordinator)
    }

    #[tokio::test(start_paused = true)]
    async fn a_forwarded_edit_that_cannot_be_written_is_refused_when_nothing_else_waits_on_its_id()
    {
        let (_dir, coordinator) = refusing_writes();
        let error = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                set_project(7, "p"),
            )
            .await
            .unwrap_err();
        let reason = format!("{} could not store it", coordinator.me);
        assert!(
            matches!(&error, CoordinatorError::Refused { reason: given, field: None } if *given == reason),
            "{error}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_forwarded_edit_that_cannot_be_written_is_not_refused_while_another_waits_on_its_id()
    {
        let (_dir, coordinator) = refusing_writes();
        let id = EditId::random();
        // Another task here may number the id, so a failed write says nothing about it.
        let _other = coordinator.wait_on(id);
        let error = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                id,
                set_project(7, "p"),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, CoordinatorError::Store(_)), "{error}");
    }

    #[test]
    fn only_a_stamp_or_a_refusal_is_answered_and_every_other_end_is_not() {
        let acting = MachineId::random();
        let stamp = Stamp { seq: 3, by: acting };
        assert_eq!(outcome(Ok(stamp)), Some(Outcome::Numbered { stamp }));
        let refused = CoordinatorError::Refused {
            reason: "no".into(),
            field: None,
        };
        assert_eq!(
            outcome(Err(refused)),
            Some(Outcome::Refused {
                reason: "no".into(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            })
        );
        let broken = CoordinatorError::Conflict {
            reason: "no".into(),
            field: None,
            runs: Vec::new(),
        };
        assert_eq!(
            outcome(Err(broken)),
            Some(Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: None,
                runs: Vec::new(),
            })
        );
        // The field the refusal names goes with it.
        let named = CoordinatorError::Conflict {
            reason: "no".into(),
            field: Some("template".into()),
            runs: Vec::new(),
        };
        assert_eq!(
            outcome(Err(named)),
            Some(Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: Some("template".into()),
                runs: Vec::new(),
            })
        );
        let runs = vec![UnendedRun {
            run: RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
            step: "stuck".into(),
        }];
        let listing = CoordinatorError::Conflict {
            reason: "no".into(),
            field: Some("on".into()),
            runs: runs.clone(),
        };
        assert_eq!(
            outcome(Err(listing)),
            Some(Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: Some("on".into()),
                runs,
            })
        );
        // Each of these leaves open whether the edit was numbered.
        let unwritable = serde_json::from_str::<u8>("x").unwrap_err();
        for error in [
            CoordinatorError::Store(StoreError::TooLarge {
                what: "x",
                value: 1,
            }),
            CoordinatorError::NoAnswer { acting },
            CoordinatorError::NotLinked(acting),
            CoordinatorError::Older {
                acting,
                speaks: MIN_PROTOCOL,
            },
            CoordinatorError::Unwritable(unwritable),
            CoordinatorError::Unsettled {
                from: MachineId::random(),
                acting,
            },
        ] {
            let text = error.to_string();
            assert_eq!(outcome(Err(error)), None, "{text}");
        }
    }

    #[test]
    fn an_edit_is_refused_only_when_no_machine_can_have_numbered_it() {
        let (a, b) = (MachineId::random(), MachineId::random());
        let known = |waiting: usize, sent_to: &[MachineId]| Known {
            waiting,
            sent_to: sent_to.iter().copied().collect(),
            ..Known::default()
        };
        let rows = [
            // (what is known, forwarded, cause, may refuse)
            (known(1, &[a]), true, Cause::Answered, true),
            (known(1, &[a]), false, Cause::Answered, true),
            (known(2, &[a]), true, Cause::Answered, true),
            (known(1, &[a, b]), true, Cause::Answered, false),
            (known(1, &[a, b]), false, Cause::Answered, false),
            (known(1, &[]), true, Cause::Here, true),
            // Its own edit fails with the error instead.
            (known(1, &[]), false, Cause::Here, false),
            // A machine it went to may have numbered it.
            (known(1, &[a]), true, Cause::Here, false),
            // Another task here may be numbering it.
            (known(2, &[]), true, Cause::Here, false),
        ];
        for (known, forwarded, cause, want) in rows {
            assert_eq!(
                may_refuse(&known, forwarded, cause),
                want,
                "{known:?} forwarded {forwarded} {cause:?}"
            );
        }
    }

    #[test]
    fn a_forwarded_edit_goes_only_after_the_ones_its_machine_forwarded_before_it() {
        let (a, b) = (MachineId::random(), MachineId::random());
        let wait = (Next::Wait, None);
        let rows: [(Next, &[Sent], Sent, Turn); 13] = [
            (Next::Number, &[], None, (Next::Number, None)),
            (Next::Number, &[], Some((a, 3)), (Next::Number, None)),
            (Next::Number, &[Some((a, 1))], None, wait),
            (Next::Send(a), &[], None, (Next::Send(a), None)),
            // With none earlier, on the open link the last edit went on, to the same machine.
            (Next::Send(a), &[], Some((a, 3)), (Next::Send(a), Some(3))),
            (Next::Send(a), &[], Some((b, 3)), (Next::Send(a), None)),
            // On the link the earlier ones went on, whether or not it is still open.
            (
                Next::Send(a),
                &[Some((a, 1))],
                Some((a, 3)),
                (Next::Send(a), Some(1)),
            ),
            (
                Next::Send(a),
                &[Some((a, 1)), Some((a, 1))],
                None,
                (Next::Send(a), Some(1)),
            ),
            // An earlier one not sent yet, sent elsewhere, or on another link goes first.
            (Next::Send(a), &[None], None, wait),
            (Next::Send(a), &[Some((b, 1))], None, wait),
            (Next::Send(a), &[Some((a, 1)), Some((a, 2))], None, wait),
            (Next::Send(a), &[Some((a, 1)), None], None, wait),
            (Next::Wait, &[None], None, wait),
        ];
        for (next, earlier, last, want) in rows {
            assert_eq!(
                in_turn(next, earlier, last),
                want,
                "{next:?} {earlier:?} {last:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_forwarded_edit_is_numbered_only_once_the_edit_its_machine_sent_before_is_done() {
        let (_dir, coordinator) = alone();
        let peer = MachineId::random();
        let earlier = Queued::new(&coordinator, peer, Some(EditId::random())).unwrap();
        // Another machine's edits are not held back by it.
        let other = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                set_project(8, "elsewhere"),
            )
            .await;
        assert!(other.is_ok(), "{other:?}");

        let later = tokio::spawn({
            let coordinator = Arc::clone(&coordinator);
            async move {
                coordinator
                    .edit_from(
                        Some(peer),
                        Instant::now(),
                        EditId::random(),
                        set_project(7, "later"),
                    )
                    .await
            }
        });
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!later.is_finished(), "numbered before the earlier edit");
        assert_eq!(project_named(&coordinator.held().await.unwrap(), 7), None);
        drop(earlier);
        let stamp = tokio::time::timeout(Duration::from_secs(1), later)
            .await
            .expect("numbered once the earlier edit is done")
            .unwrap()
            .unwrap();
        let held = coordinator.held().await.unwrap();
        assert_eq!(
            held.stamps[&StampKey::Setting(SettingKey::Project(project(7, "").id))],
            stamp
        );
    }

    #[tokio::test]
    async fn a_refusal_held_for_an_id_whose_stamp_is_in_the_held_copy_is_not_reported() {
        let (_dir, coordinator) = alone();
        let (peer, id) = (MachineId::random(), EditId::random());
        let other = MachineId::random();
        let stamp = Stamp { seq: 5, by: other };
        let mut held = coordinator.held().await.unwrap();
        held.seq = 5;
        remember(&mut held, id, stamp);
        lock(&coordinator.store).apply_settings(held).unwrap();
        let _earlier = coordinator.wait_on(id);
        coordinator.sent_to(id, other);
        coordinator.take_answer(
            id,
            Outcome::Refused {
                reason: "no".into(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            },
        );
        let made = coordinator
            .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
            .await;
        assert_eq!(made.unwrap(), stamp);
    }

    #[tokio::test]
    async fn an_id_this_machine_numbered_keeps_its_stamp_over_later_numbers_and_a_late_refusal() {
        let (_dir, coordinator) = alone();
        let (peer, id) = (MachineId::random(), EditId::random());
        let stamp = coordinator
            .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
            .await
            .unwrap();
        // It went to another machine before the role moved here, and that machine refuses it
        // late, once the shared copy has forgotten the id.
        coordinator.sent_to(id, MachineId::random());
        for n in 0..=NUMBERED_KEPT {
            let id = EditId::random();
            coordinator
                .edit_from(
                    Some(peer),
                    Instant::now(),
                    id,
                    set_project(8, &n.to_string()),
                )
                .await
                .unwrap();
        }
        let held = coordinator.held().await.unwrap();
        assert!(
            !held.numbered.contains_key(&id),
            "the shared copy forgot it"
        );
        coordinator.take_answer(
            id,
            Outcome::Refused {
                reason: "no".into(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            },
        );
        let again = coordinator
            .edit_from(Some(peer), Instant::now(), id, set_project(7, "p"))
            .await;
        assert_eq!(again.unwrap(), stamp);
        assert_eq!(coordinator.held().await.unwrap().seq, held.seq);
    }

    // --- the project rules ---

    /// A coordinator alone holding `projects`.
    fn alone_with(projects: &[Project]) -> (tempfile::TempDir, Arc<Coordinator>) {
        let (dir, coordinator) = alone();
        lock(&coordinator.store)
            .apply_settings(SharedSettings {
                seq: 1,
                projects: projects.to_vec(),
                ..SharedSettings::default()
            })
            .unwrap();
        (dir, coordinator)
    }

    /// Stores a workspace another machine made from project `n`, live or archived.
    fn workspace_of(coordinator: &Coordinator, n: u128, archived: bool) {
        use foundry_proto::ids::WorkspaceId;
        use foundry_proto::record::{AnyRecord, Record, Workspace};
        let owner = MachineId::random();
        let record = AnyRecord::Workspace(Record {
            owner,
            version: 1,
            deleted: archived,
            body: Workspace {
                id: WorkspaceId::random(),
                project: project(n, "").id,
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
                setup: None,
            },
        });
        lock(&coordinator.store).apply(&record, owner).unwrap();
    }

    fn remove_project(n: u128) -> Edit {
        Edit::RemoveProject {
            id: project(n, "").id,
        }
    }

    /// The reason of a rule refusal, failing on any other end.
    fn conflict(made: Result<Stamp, CoordinatorError>) -> String {
        match made {
            Err(CoordinatorError::Conflict { reason, .. }) => reason,
            other => panic!("not a rule refusal: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_forwarded_add_of_a_name_another_project_has_is_refused_naming_no_value() {
        let held = project(1, "Foundry");
        let (_dir, coordinator) = alone_with(std::slice::from_ref(&held));
        let before = coordinator.held().await.unwrap();
        let mut add = project(2, "  fOUNDRY ");
        add.repo = "https://tom:hunter2@example.invalid/other.git".into();
        let made = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                Edit::SetProject { project: add },
            )
            .await;
        let reason = conflict(made);
        assert!(reason.contains(&coordinator.me.to_string()), "{reason}");
        for value in ["oundry", "OUNDRY", "hunter2", "example.invalid"] {
            assert!(!reason.contains(value), "{value} in {reason}");
        }
        assert_eq!(coordinator.held().await.unwrap(), before);
    }

    #[tokio::test]
    async fn the_acting_machines_own_add_of_a_name_another_project_has_is_refused() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
        let made = coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                set_project(2, "Foundry"),
            )
            .await;
        conflict(made);
        assert_eq!(coordinator.held().await.unwrap().projects.len(), 1);
    }

    #[tokio::test]
    async fn an_add_of_a_new_name_or_a_set_of_a_held_project_is_numbered() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
        for edit in [set_project(2, "api"), set_project(1, "foundry")] {
            coordinator
                .edit_from(
                    Some(MachineId::random()),
                    Instant::now(),
                    EditId::random(),
                    edit,
                )
                .await
                .unwrap();
        }
        assert_eq!(coordinator.held().await.unwrap().projects.len(), 2);
    }

    #[tokio::test]
    async fn a_forwarded_remove_of_a_project_with_a_live_workspace_is_refused_naming_no_value() {
        let held = project(1, "foundry");
        let (_dir, coordinator) = alone_with(std::slice::from_ref(&held));
        workspace_of(&coordinator, 1, false);
        let made = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                EditId::random(),
                remove_project(1),
            )
            .await;
        let reason = conflict(made);
        for value in ["foundry", "fix login", "example.invalid"] {
            assert!(!reason.contains(value), "{value} in {reason}");
        }
        assert_eq!(coordinator.held().await.unwrap().projects, [held]);
    }

    #[tokio::test]
    async fn a_remove_of_a_project_whose_workspaces_are_archived_or_elsewhere_is_numbered() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
        workspace_of(&coordinator, 1, true);
        workspace_of(&coordinator, 2, false);
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), remove_project(1))
            .await
            .unwrap();
        assert!(coordinator.held().await.unwrap().projects.is_empty());
    }

    #[test]
    fn a_project_is_held_only_by_its_own_live_workspaces() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry"), project(2, "api")]);
        workspace_of(&coordinator, 1, true);
        workspace_of(&coordinator, 2, false);
        let store = lock(&coordinator.store);
        assert!(holding(&store, project(1, "").id).unwrap().is_empty());
        let held = holding(&store, project(2, "").id).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].body.project, project(2, "").id);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rule_refusal_is_not_reported_while_another_task_waits_on_its_id() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
        let id = EditId::random();
        // Another task here may number the id, so a refusal here says nothing final about it.
        let _other = coordinator.wait_on(id);
        let made = coordinator
            .edit_from(
                Some(MachineId::random()),
                Instant::now(),
                id,
                set_project(2, "foundry"),
            )
            .await;
        assert!(
            !matches!(made, Ok(_) | Err(CoordinatorError::Conflict { .. })),
            "{made:?}"
        );
        assert_eq!(coordinator.held().await.unwrap().projects.len(), 1);
    }

    #[tokio::test]
    async fn the_acting_machine_refuses_to_list_a_machine_its_copy_shows_removed() {
        let (_dir, coordinator) = alone();
        let c = MachineId::random();
        let entry = |address: &str| Edit::SetMachine {
            machine: Machine {
                id: c,
                name: "c".into(),
                address: address.into(),
                key: Hex::default(),
            },
            protocol: None,
        };
        for edit in [entry("100.64.0.9"), Edit::RemoveMachine { id: c }] {
            coordinator
                .number(Some(EditId::random()), &edit)
                .await
                .unwrap_or_else(|_| panic!("not numbered"));
        }

        let again = coordinator
            .number(Some(EditId::random()), &entry("100.64.1.1"))
            .await;

        assert!(
            matches!(again, Err(Unnumbered::Breaks(_))),
            "a removed machine was listed again"
        );
        assert!(coordinator.held().await.unwrap().is_removed(c));
    }

    #[tokio::test]
    async fn an_edit_with_no_id_from_an_older_machine_is_numbered_unchecked() {
        let (_dir, coordinator) = alone_with(&[project(1, "foundry")]);
        // Nobody answers it, so a refusal would drop it without a word.
        coordinator
            .number(None, &set_project(2, "foundry"))
            .await
            .unwrap_or_else(|_| panic!("not numbered"));
        assert_eq!(coordinator.held().await.unwrap().projects.len(), 2);
    }

    #[tokio::test]
    async fn a_refusal_answered_with_its_field_ends_the_edit_with_that_field_and_one_without_has_none()
     {
        for (field, conflict) in [
            (Some("template"), true),
            (None, true),
            (Some("login"), false),
            (None, false),
        ] {
            let (_dir, coordinator) = alone();
            let (peer, id) = (MachineId::random(), EditId::random());
            let _waiting = coordinator.wait_on(id);
            coordinator.sent_to(id, peer);
            coordinator.take_answer(
                id,
                Outcome::Refused {
                    reason: "no".into(),
                    conflict,
                    field: field.map(str::to_owned),
                    runs: Vec::new(),
                },
            );
            let made = coordinator
                .run_edit(None, Instant::now(), id, set_project(7, "p"))
                .await;
            match (made, conflict) {
                (Err(CoordinatorError::Conflict { field: given, .. }), true)
                | (Err(CoordinatorError::Refused { field: given, .. }), false) => {
                    assert_eq!(given.as_deref(), field);
                }
                (other, _) => panic!("not that refusal: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_rule_refusal_answered_to_this_machine_keeps_the_runs_it_names() {
        let (_dir, coordinator) = alone();
        let (peer, id) = (MachineId::random(), EditId::random());
        let _waiting = coordinator.wait_on(id);
        coordinator.sent_to(id, peer);
        let runs = vec![
            UnendedRun {
                run: RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
                step: "stuck".into(),
            },
            UnendedRun {
                run: RunId::new("Trilogy-Care/portal", 915, 1).unwrap(),
                step: "pr-open".into(),
            },
        ];
        coordinator.take_answer(
            id,
            Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: Some("on".into()),
                runs: runs.clone(),
            },
        );
        let made = coordinator
            .run_edit(None, Instant::now(), id, set_project(7, "p"))
            .await;
        match made {
            Err(CoordinatorError::Conflict { runs: given, .. }) => assert_eq!(given, runs),
            other => panic!("not a rule refusal: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_rule_refusal_answered_to_this_machine_ends_its_edit_as_a_rule_refusal() {
        let (_dir, coordinator) = alone();
        let (peer, id) = (MachineId::random(), EditId::random());
        let _waiting = coordinator.wait_on(id);
        coordinator.sent_to(id, peer);
        let refused = Outcome::Refused {
            reason: format!("{peer} holds another project with that name"),
            conflict: true,
            field: None,
            runs: Vec::new(),
        };
        coordinator.take_answer(id, refused);
        // It acts here too, but the answer is read first.
        let made = coordinator
            .run_edit(None, Instant::now(), id, set_project(7, "p"))
            .await;
        assert_eq!(
            conflict(made),
            format!("{peer} holds another project with that name")
        );
    }

    // --- the rules for a host setting ---

    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, Follows, HostKind, HostOptions, HostSettings, HostWorkspace,
        MachineHeld, NotHolding, ProjectFactory, ProjectHost, RunEvent, RunId, VimsOptions,
        VimsSettings,
    };

    use crate::factory::vims::fake::real;
    use crate::factory::vims::{FakeVims, Reply};
    use foundry_proto::messages::REFUSED_FIELDS_SINCE;

    /// A coordinator with a scripted Vims, a project `portal` on GitHub, and a token for the
    /// login `tomkaczocha`.
    struct Hosted {
        _dir: tempfile::TempDir,
        coordinator: Arc<Coordinator>,
        vims: Arc<FakeVims>,
    }

    fn fleet_vims() -> VimsSettings {
        VimsSettings {
            login: "tomkaczocha".into(),
            ..VimsSettings::default()
        }
    }

    fn portal() -> Project {
        Project {
            id: project(1, "").id,
            name: "portal".into(),
            repo: "https://github.com/Trilogy-Care/portal".into(),
        }
    }

    fn machine(n: u128) -> Machine {
        Machine {
            id: id(n),
            name: format!("m{n}"),
            address: format!("100.64.0.{n}"),
            key: Hex::default(),
        }
    }

    fn held_for(coordinator: &Coordinator, logins: &[&str]) {
        let me = coordinator.me;
        let mut store = lock(&coordinator.store);
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version,
                    body: FactoryBody::Held(MachineHeld {
                        agents: Vec::new(),
                        unread_agents: Vec::new(),
                        writes_lessons: false,
                        sandbox: None,
                        sandbox_reason: None,
                        vims: None,
                        logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                        skill: false,
                        default: None,
                        gateway: None,
                        review: false,
                        session_keys: None,
                        claude: None,
                        hub: None,
                        skipped: Vec::new(),
                        unheard: Vec::new(),
                        cli_updates: Vec::new(),
                        notify_webhook: None,
                    }),
                },
                me,
            )
            .unwrap();
    }

    fn hosted(change: impl FnOnce(&mut SharedSettings)) -> Hosted {
        hosted_over(change, |vims, _| vims)
    }

    /// [`hosted`] with the Vims `wrap` makes of the scripted one, given the coordinator's store.
    fn hosted_over(
        change: impl FnOnce(&mut SharedSettings),
        wrap: impl FnOnce(Arc<FakeVims>, Arc<Mutex<Store>>) -> Arc<dyn Vims>,
    ) -> Hosted {
        hosted_limited(ASK_LIMIT, change, wrap)
    }

    /// [`hosted_over`] where the calls to Vims for a turn-on may take `limit`.
    fn hosted_limited(
        limit: Duration,
        change: impl FnOnce(&mut SharedSettings),
        wrap: impl FnOnce(Arc<FakeVims>, Arc<Mutex<Store>>) -> Arc<dyn Vims>,
    ) -> Hosted {
        let dir = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let vims = Arc::new(FakeVims::new());
        let over = wrap(vims.clone(), store.clone());
        let coordinator = Arc::new(
            Coordinator::new(me, store, peers)
                .with_vims(over)
                .with_ask_limit(limit),
        );
        let mut held = SharedSettings {
            seq: 1,
            projects: vec![portal()],
            ..SharedSettings::default()
        };
        held.host
            .insert(HostKind::Vims, HostSettings::Vims(fleet_vims()));
        held.project_factory.insert(
            portal().id,
            ProjectFactory {
                logins: vec!["tomkaczocha".into()],
                ..ProjectFactory::default()
            },
        );
        change(&mut held);
        lock(&coordinator.store).apply_settings(held).unwrap();
        held_for(&coordinator, &["tomkaczocha"]);
        Hosted {
            _dir: dir,
            coordinator,
            vims,
        }
    }

    /// Vims names `login` for Trilogy-Care, has a template `portal` that checks out its repo and a
    /// profile that holds factory-build, to answer one turn-on.
    fn linked(vims: &FakeVims, login: &str) {
        vims.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", login)])),
        );
        vims.on("templates show", good_template());
    }

    fn good_template() -> Reply {
        Reply::ok(real::template(
            "portal",
            None,
            &[("Trilogy-Care/portal", "/w/portal")],
            Some(4),
        ))
    }

    fn host(on: bool, template: &str, gate: &str, login: &str) -> ProjectHost {
        ProjectHost {
            on,
            paused: false,
            login: login.into(),
            options: HostOptions::Vims(VimsOptions {
                template: template.into(),
                gate_template: gate.into(),
            }),
        }
    }

    fn host_edit(on: bool, template: &str, login: &str) -> Edit {
        Edit::SetProjectHost {
            project: portal().id,
            host: host(on, template, "", login),
        }
    }

    fn turn_on(template: &str) -> Edit {
        host_edit(true, template, "")
    }

    /// Vims is on for `portal`, with its login written and template `portal`.
    fn on_already(held: &mut SharedSettings) {
        held.project_host
            .insert(portal().id, host(true, "portal", "", "tomkaczocha"));
    }

    fn fleet_on(held: &mut SharedSettings) {
        held.project_factory.insert(
            portal().id,
            ProjectFactory {
                on: true,
                logins: vec!["tomkaczocha".into()],
                ..ProjectFactory::default()
            },
        );
    }

    fn run_event(h: &Hosted, issue: u64, event: &str) {
        let me = h.coordinator.me;
        let mut store = lock(&h.coordinator.store);
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version,
                    body: FactoryBody::RunEvent(RunEvent {
                        run: RunId::new("Trilogy-Care/portal", issue, 1).unwrap(),
                        generation: 1,
                        ts: "2026-10-04T10:00:00.000Z".into(),
                        ms: 0,
                        event: event.into(),
                        data: serde_json::json!({}),
                        cause: None,
                    }),
                },
                me,
            )
            .unwrap();
    }

    /// `writer` stores, at `version`, a status of `portal` at `generation`, that holds the lease
    /// or not, and lists a workspace still to be removed when `listed`.
    fn store_status(
        h: &Hosted,
        writer: MachineId,
        version: u64,
        holds: bool,
        generation: u64,
        listed: bool,
    ) {
        let mut status = crate::factory::status::not_holding(
            portal().id,
            NotHolding::NoToken {
                login: String::new(),
            },
        );
        status.not_holding = None;
        status.holds = holds;
        status.generation = generation;
        if listed {
            status.to_remove = vec![HostWorkspace {
                kind: HostKind::Vims,
                run: RunId::new("Trilogy-Care/portal", 9, 1).unwrap(),
                name: "portal-9-build".into(),
                waits_on: None,
                on_host: None,
            }];
        }
        lock(&h.coordinator.store)
            .apply_factory(
                &FactoryRecord {
                    owner: writer,
                    version,
                    body: FactoryBody::Status(status),
                },
                writer,
            )
            .unwrap();
    }

    /// This machine stores a status of `portal` that lists a workspace still to be removed.
    fn store_to_remove(h: &Hosted, holds: bool, generation: u64) {
        let me = h.coordinator.me;
        let version = lock(&h.coordinator.store)
            .own_next_factory_version()
            .unwrap();
        store_status(h, me, version, holds, generation, true);
    }

    /// The reason `edit` is refused for, which names no value the settings hold, and the key of
    /// the field it names.
    async fn refusal(h: &Hosted, edit: &Edit) -> (String, Option<&'static str>) {
        match h.coordinator.number(Some(EditId::random()), edit).await {
            Err(Unnumbered::Breaks(Refusal { why, field, .. })) => {
                for value in ["Trilogy-Care", "trilogy-care", "tomkaczocha", "portal"] {
                    assert!(!why.contains(value), "{value} in {why}");
                }
                (why, field)
            }
            Err(Unnumbered::Store { .. }) => panic!("a store error"),
            Ok(_) => panic!("numbered an edit that breaks a rule"),
        }
    }

    /// The reason `edit` is refused for.
    async fn refused(h: &Hosted, edit: &Edit) -> String {
        refusal(h, edit).await.0
    }

    async fn numbered_ok(h: &Hosted, edit: &Edit) {
        match h.coordinator.number(Some(EditId::random()), edit).await {
            Ok(_) => {}
            Err(Unnumbered::Breaks(Refusal { why, .. })) => panic!("refused: {why}"),
            Err(Unnumbered::Store { .. }) => panic!("a store error"),
        }
    }

    async fn stored_host(h: &Hosted) -> Option<ProjectHost> {
        h.coordinator
            .held()
            .await
            .unwrap()
            .project_host
            .get(&portal().id)
            .cloned()
    }

    #[tokio::test]
    async fn a_turn_on_that_passes_every_rule_is_numbered_with_the_fleet_login_written() {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        lock(&h.coordinator.speaks).insert(id(5), OVERFLOW_SINCE);
        linked(&h.vims, "tomkaczocha");
        run_event(&h, 3, "finished");
        numbered_ok(&h, &turn_on("portal")).await;
        let stored = stored_host(&h).await.unwrap();
        assert!(stored.on);
        assert_eq!(stored.login, "tomkaczocha");
        assert_eq!(h.vims.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_turn_on_is_numbered_with_a_listed_machine_on_overflow_since_or_above() {
        for speaks in [OVERFLOW_SINCE, OVERFLOW_SINCE + 1] {
            let h = hosted(|held| held.machines = vec![machine(5)]);
            lock(&h.coordinator.speaks).insert(id(5), speaks);
            linked(&h.vims, "tomkaczocha");
            run_event(&h, 3, "finished");
            numbered_ok(&h, &turn_on("portal")).await;
            assert!(stored_host(&h).await.unwrap().on);
        }
    }

    #[tokio::test]
    async fn the_login_written_at_turn_on_is_the_fleets_not_the_edits() {
        let h = hosted(|held| {
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    login: "robot".into(),
                    ..fleet_vims()
                }),
            );
            held.project_factory.insert(
                portal().id,
                ProjectFactory {
                    logins: vec!["robot".into()],
                    ..ProjectFactory::default()
                },
            );
        });
        held_for(&h.coordinator, &["robot"]);
        linked(&h.vims, "robot");
        numbered_ok(&h, &host_edit(true, "portal", "ROBOT")).await;
        assert_eq!(stored_host(&h).await.unwrap().login, "robot");
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_while_a_listed_machine_speaks_a_protocol_below_8() {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        lock(&h.coordinator.speaks).insert(id(5), HOSTS_SINCE - 1);
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("cannot turn vims on"), "{why}");
        assert!(why.contains(&id(5).to_string()), "{why}");
        assert!(why.contains("protocol 7"), "{why}");
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_while_a_listed_machine_speaks_protocol_10_naming_it() {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        lock(&h.coordinator.speaks).insert(id(5), REFUSED_FIELDS_SINCE);
        linked(&h.vims, "tomkaczocha");
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert_eq!(
            why,
            format!(
                "cannot turn vims on while machine {} speaks protocol 10, below 11",
                id(5)
            )
        );
        assert!(h.vims.calls().is_empty());
        assert_eq!(stored_host(&h).await, None);
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_while_a_listed_machines_protocol_is_not_known() {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("protocol"), "{why}");
        assert!(why.contains("not known"), "{why}");
        assert!(h.vims.calls().is_empty());
    }

    /// Opens a link from machine `n` to the coordinator's peers that says hello in `protocol`,
    /// and waits until the peers count it. The link stays open while the returned end lives.
    async fn link_from(h: &Hosted, n: u128, protocol: u16) -> Conn {
        let (here, there) = Conn::pair();
        let peers = h.coordinator.peers.clone();
        tokio::spawn(async move { peers.accept(here).await });
        let hello = foundry_proto::messages::PeerMessage::Hello {
            protocol,
            machine: id(n),
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        };
        there
            .send
            .send(serde_json::to_string(&hello).unwrap())
            .await
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while h.coordinator.peers.protocols().get(&id(n)) != Some(&protocol) {
            assert!(
                Instant::now() < until,
                "the link from machine {n} never opened"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        there
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_while_a_listed_machines_open_link_speaks_below_11() {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        // Its last copy of the settings came in protocol 11, but its open link speaks 10.
        lock(&h.coordinator.speaks).insert(id(5), HOST_GATES_SINCE);
        let _link = link_from(&h, 5, REFUSED_FIELDS_SINCE).await;
        linked(&h.vims, "tomkaczocha");
        let why = refused(&h, &turn_on("portal")).await;
        assert!(why.contains(&id(5).to_string()), "{why}");
        assert!(why.contains("protocol 10"), "{why}");
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn a_listed_machines_open_link_in_overflow_since_lets_a_turn_on_go_on_over_an_older_copy()
    {
        let h = hosted(|held| held.machines = vec![machine(5)]);
        lock(&h.coordinator.speaks).insert(id(5), REFUSED_FIELDS_SINCE);
        let _link = link_from(&h, 5, OVERFLOW_SINCE).await;
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &turn_on("portal")).await;
        assert!(stored_host(&h).await.unwrap().on);
    }

    #[tokio::test]
    async fn turning_vims_on_with_a_blank_template_is_refused() {
        let h = hosted(|_| {});
        for blank in ["", "  "] {
            let (why, field) = refusal(&h, &turn_on(blank)).await;
            assert_eq!(field, Some("template"));
            assert!(why.contains("blank template"), "{why}");
        }
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn an_edit_that_leaves_vims_on_with_a_blank_template_is_refused() {
        let h = hosted(on_already);
        let (why, field) = refusal(&h, &host_edit(true, "", "")).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("blank template"), "{why}");
    }

    #[tokio::test]
    async fn vims_is_turned_on_for_a_github_project_of_an_owner_no_setting_names() {
        let h = hosted(|held| {
            held.machines = vec![machine(5)];
            held.projects[0].repo = "https://github.com/Acme/widget".into();
        });
        lock(&h.coordinator.speaks).insert(id(5), OVERFLOW_SINCE);
        h.vims.on(
            "github",
            Reply::ok(real::github(&[("Acme", "tomkaczocha")])),
        );
        h.vims.on(
            "templates show",
            Reply::ok(real::template(
                "portal",
                None,
                &[("Acme/widget", "/w/widget")],
                Some(4),
            )),
        );
        run_event(&h, 3, "finished");
        numbered_ok(&h, &host_edit(false, "portal", "")).await;
        numbered_ok(&h, &turn_on("portal")).await;
        assert!(stored_host(&h).await.unwrap().on);
    }

    #[tokio::test]
    async fn a_host_setting_for_a_repo_that_is_not_on_github_is_refused_with_no_field() {
        let h = hosted(|held| {
            held.projects[0].repo = "https://example.invalid/portal.git".into();
        });
        for edit in [turn_on("portal"), host_edit(false, "portal", "")] {
            let (why, field) = refusal(&h, &edit).await;
            assert_eq!(why, rules::NOT_ON_GITHUB);
            assert_eq!(field, None);
        }
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn a_host_setting_edit_is_never_refused_for_owners() {
        let h = hosted(on_already);
        let edit = Edit::SetHost {
            settings: HostSettings::Vims(VimsSettings {
                login: "tomkaczocha".into(),
                vcpu_limit: 16,
                ..VimsSettings::default()
            }),
        };
        numbered_ok(&h, &edit).await;
    }

    #[tokio::test]
    async fn a_host_setting_for_a_project_the_copy_does_not_hold_is_refused() {
        let h = hosted(|_| {});
        let edit = Edit::SetProjectHost {
            project: project(9, "").id,
            host: host(false, "portal", "", ""),
        };
        let (why, field) = refusal(&h, &edit).await;
        assert_eq!(field, None);
        assert!(
            why.contains("holds no project for that host setting"),
            "{why}"
        );
    }

    #[tokio::test]
    async fn turning_vims_on_is_numbered_while_the_project_has_a_fleet_run_that_has_not_ended() {
        let h = hosted(|_| {});
        run_event(&h, 3, "step_changed");
        run_event(&h, 4, "finished");
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &turn_on("portal")).await;
        assert!(stored_host(&h).await.unwrap().on);
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_while_this_machine_holds_no_token_for_the_fleet_login() {
        let h = hosted(|_| {});
        held_for(&h.coordinator, &["someone-else"]);
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("github:<login>"), "{why}");
        assert!(why.contains("host:vims.login"), "{why}");
        assert!(h.vims.calls().is_empty());
        // A login is held without case.
        held_for(&h.coordinator, &["TomKaczocha"]);
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &turn_on("portal")).await;
    }

    #[tokio::test]
    async fn turning_vims_on_with_a_blank_fleet_login_is_refused() {
        let h = hosted(|held| {
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    login: " ".into(),
                    ..fleet_vims()
                }),
            );
        });
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("login"));
        assert_eq!(why, rules::NO_FLEET_LOGIN);
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_unless_vims_names_the_fleet_login_for_the_owner() {
        let h = hosted(|_| {});
        linked(&h.vims, "someone-else");
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("host:vims.login"), "{why}");
        assert!(why.contains("Vims"), "{why}");
        assert!(stored_host(&h).await.is_none());
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_for_a_template_vims_does_not_have() {
        let h = hosted(|_| {});
        h.vims.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
        );
        h.vims
            .on("templates show", Reply::refused("NOT_FOUND", "no such"));
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("the template does not exist on Vims"), "{why}");
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_for_a_retired_template_or_one_for_another_repo() {
        for (answer, words) in [
            (
                Reply::ok(real::retired(&real::template(
                    "t",
                    None,
                    &[("Trilogy-Care/portal", "/w")],
                    Some(4),
                ))),
                "the template is retired",
            ),
            (
                Reply::ok(real::template(
                    "t",
                    None,
                    &[("Trilogy-Care/other", "/w")],
                    Some(4),
                )),
                "the template does not have the project's repo as its source",
            ),
        ] {
            let h = hosted(|_| {});
            h.vims.on(
                "github",
                Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
            );
            h.vims.on("templates show", answer);
            let (why, field) = refusal(&h, &turn_on("portal")).await;
            assert_eq!(field, Some("template"));
            assert!(why.contains(words), "{why}");
        }
    }

    #[tokio::test]
    async fn the_gate_template_is_checked_too() {
        use crate::factory::vims::rules::testing::ByTemplate;
        let h = hosted_over(
            |_| {},
            |_, _| {
                let github = FakeVims::new();
                linked(&github, "tomkaczocha");
                let template = |reply| {
                    let fake = FakeVims::new();
                    fake.on("templates show", reply);
                    fake
                };
                Arc::new(ByTemplate {
                    github,
                    templates: [
                        ("portal".to_owned(), template(good_template())),
                        ("gate".to_owned(), template(Reply::refused("NOT_FOUND", ""))),
                    ]
                    .into(),
                })
            },
        );
        let edit = Edit::SetProjectHost {
            project: portal().id,
            host: host(true, "portal", "gate", ""),
        };
        let (why, field) = refusal(&h, &edit).await;
        assert_eq!(field, Some("gate_template"));
        assert!(
            why.contains("the gate template does not exist on Vims"),
            "{why}"
        );
    }

    #[tokio::test]
    async fn turning_vims_on_is_refused_for_a_template_that_gives_no_vcpu() {
        let h = hosted(|_| {});
        h.vims.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
        );
        h.vims.on(
            "templates show",
            Reply::ok(real::template(
                "t",
                None,
                &[("Trilogy-Care/portal", "/w")],
                None,
            )),
        );
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("the template gives no vCPU"), "{why}");
        assert!(stored_host(&h).await.is_none());
    }

    #[tokio::test]
    async fn a_vims_that_cannot_be_asked_refuses_the_turn_on_without_its_error() {
        let h = hosted(|_| {});
        h.vims.on("github", Reply::not_run("vims is gone"));
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert!(!why.contains("vims is gone"), "{why}");
    }

    #[tokio::test]
    async fn a_coordinator_with_no_vims_client_refuses_a_turn_on_that_needs_to_ask() {
        let (_dir, coordinator) = alone();
        let mut held = SharedSettings {
            seq: 1,
            projects: vec![portal()],
            ..SharedSettings::default()
        };
        held.project_host.clear();
        held.host
            .insert(HostKind::Vims, HostSettings::Vims(fleet_vims()));
        held.project_factory.insert(
            portal().id,
            ProjectFactory {
                logins: vec!["tomkaczocha".into()],
                ..ProjectFactory::default()
            },
        );
        lock(&coordinator.store).apply_settings(held).unwrap();
        held_for(&coordinator, &["tomkaczocha"]);
        match coordinator
            .number(Some(EditId::random()), &turn_on("portal"))
            .await
        {
            Err(Unnumbered::Breaks(Refusal { why, field, .. })) => {
                assert!(why.contains("no Vims client"), "{why}");
                assert_eq!(field, Some("on"));
            }
            _ => panic!("not refused"),
        }
    }

    #[tokio::test]
    async fn an_answer_from_vims_for_another_turn_on_is_not_used() {
        let h = hosted(|_| {});
        let store = lock(&h.coordinator.store);
        let held = store.settings().unwrap();
        let rules = |vims| Facts {
            me: h.coordinator.me,
            protocols: [(h.coordinator.me, HOSTS_SINCE)].into(),
            now: 0,
            vims,
            sender_speaks: None,
        };
        let asks = match breaks(&store, &held, &turn_on("portal"), &rules(None)).unwrap() {
            Verdict::Ask(asks) => asks,
            _ => panic!("not asked"),
        };
        let mut stale = asks.clone();
        stale.template = "another".into();
        let verdict = breaks(
            &store,
            &held,
            &turn_on("portal"),
            &rules(Some((stale, Ok(())))),
        );
        assert!(matches!(verdict.unwrap(), Verdict::Ask(again) if again == asks));
        let verdict = breaks(
            &store,
            &held,
            &turn_on("portal"),
            &rules(Some((asks.clone(), Ok(())))),
        );
        assert!(matches!(verdict.unwrap(), Verdict::Holds(_)));
        let verdict = breaks(
            &store,
            &held,
            &turn_on("portal"),
            &rules(Some((
                asks,
                Err(Refusal::of("cannot turn vims on: no", Some("login"))),
            ))),
        );
        assert!(matches!(
            verdict.unwrap(),
            Verdict::Breaks(Refusal { why, field: Some("login"), .. }) if why.contains("no")
        ));
    }

    #[tokio::test]
    async fn turning_vims_off_is_refused_while_a_run_has_not_ended() {
        let h = hosted(on_already);
        run_event(&h, 3, "pr_opened");
        let (why, field) = refusal(&h, &host_edit(false, "portal", "")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("a run that has not ended"), "{why}");
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn turning_vims_off_or_changing_a_template_is_refused_while_a_workspace_is_to_be_removed()
    {
        let h = hosted(on_already);
        store_to_remove(&h, true, 3);
        for (edit, named) in [
            (host_edit(false, "portal", ""), "on"),
            (host_edit(true, "other", ""), "template"),
        ] {
            let (why, field) = refusal(&h, &edit).await;
            assert_eq!(field, Some(named));
            assert!(why.contains("still to be removed"), "{why}");
        }
    }

    #[tokio::test]
    async fn a_workspace_listed_by_a_status_that_does_not_hold_the_lease_is_not_waited_on() {
        let h = hosted(on_already);
        store_to_remove(&h, false, 9);
        numbered_ok(&h, &host_edit(false, "portal", "")).await;
    }

    #[tokio::test]
    async fn turning_vims_off_with_every_run_ended_and_no_workspace_left_is_numbered() {
        let h = hosted(on_already);
        run_event(&h, 3, "step_changed");
        run_event(&h, 3, "finished");
        numbered_ok(&h, &host_edit(false, "portal", "")).await;
        let stored = stored_host(&h).await.unwrap();
        assert!(!stored.on);
        // Its login stays as it was written.
        assert_eq!(stored.login, "tomkaczocha");
    }

    #[tokio::test]
    async fn an_edit_that_keeps_vims_on_and_its_templates_is_numbered_while_a_run_is_live() {
        let h = hosted(on_already);
        run_event(&h, 3, "step_changed");
        store_to_remove(&h, true, 3);
        let mut host = host(true, "portal", "", "");
        host.paused = true;
        let edit = Edit::SetProjectHost {
            project: portal().id,
            host,
        };
        numbered_ok(&h, &edit).await;
        let stored = stored_host(&h).await.unwrap();
        assert!(stored.paused);
        assert_eq!(stored.login, "tomkaczocha");
    }

    #[tokio::test]
    async fn removing_a_project_is_refused_while_its_vims_switch_is_on() {
        let h = hosted(on_already);
        let why = refused(&h, &remove_project(1)).await;
        assert!(why.contains("while its vims switch is on"), "{why}");
        assert_eq!(h.coordinator.held().await.unwrap().projects.len(), 1);
    }

    #[tokio::test]
    async fn removing_a_project_is_refused_while_a_workspace_is_to_be_removed() {
        let h = hosted(|_| {});
        store_to_remove(&h, true, 2);
        let why = refused(&h, &remove_project(1)).await;
        assert!(why.contains("still to be removed"), "{why}");
    }

    #[tokio::test]
    async fn removing_a_project_with_vims_off_and_nothing_to_remove_is_numbered() {
        let h = hosted(|_| {});
        numbered_ok(&h, &remove_project(1)).await;
        assert!(h.coordinator.held().await.unwrap().projects.is_empty());
    }

    #[tokio::test]
    async fn the_fleet_switch_is_turned_on_while_the_vims_switch_is_on_with_the_vims_login_alone() {
        let h = hosted(on_already);
        let with = |logins: &[&str]| Edit::SetProjectFactory {
            project: portal().id,
            factory: ProjectFactory {
                on: true,
                logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                ..ProjectFactory::default()
            },
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        };
        let (why, field) = refusal(&h, &with(&["someone"])).await;
        assert_eq!(field, Some("logins"));
        assert!(why.contains("host:vims.login alone"), "{why}");
        numbered_ok(&h, &with(&["tomkaczocha"])).await;
        let off = Edit::SetProjectFactory {
            project: portal().id,
            factory: ProjectFactory::default(),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        };
        numbered_ok(&h, &off).await;
    }

    #[tokio::test]
    async fn the_vims_switch_is_turned_on_while_the_fleet_switch_is_on() {
        let h = hosted(fleet_on);
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &turn_on("portal")).await;
        assert!(stored_host(&h).await.unwrap().on);
    }

    #[tokio::test]
    async fn a_vims_projects_login_cannot_be_edited_directly() {
        let h = hosted(on_already);
        let (why, field) = refusal(&h, &host_edit(true, "portal", "mallory")).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("login"), "{why}");
        assert!(why.contains("host:vims.login"), "{why}");
        // Turning off with another login is refused as well, and so is a turn-on.
        assert_eq!(
            refusal(&h, &host_edit(false, "portal", "mallory")).await.1,
            Some("login")
        );
        let fresh = hosted(|_| {});
        let why = refused(&fresh, &host_edit(true, "portal", "mallory")).await;
        assert!(why.contains("host:vims.login"), "{why}");
    }

    #[tokio::test]
    async fn an_edit_that_gives_the_stored_login_or_none_keeps_it() {
        for login in ["", "tomkaczocha", "TOMKACZOCHA"] {
            let h = hosted(on_already);
            let mut host = host(true, "portal", "", login);
            host.paused = true;
            let edit = Edit::SetProjectHost {
                project: portal().id,
                host,
            };
            numbered_ok(&h, &edit).await;
            assert_eq!(stored_host(&h).await.unwrap().login, "tomkaczocha");
        }
    }

    // --- a project's repo, its templates while Vims is on, and the workspaces left on a host ---

    fn set_repo(repo: &str) -> Edit {
        Edit::SetProject {
            project: Project {
                repo: repo.into(),
                ..portal()
            },
        }
    }

    /// Vims is off for `portal`, though its host setting is held.
    fn off_already(held: &mut SharedSettings) {
        held.project_host
            .insert(portal().id, host(false, "portal", "", "tomkaczocha"));
    }

    #[tokio::test]
    async fn a_projects_repo_cannot_change_while_its_vims_switch_is_on() {
        let h = hosted(on_already);
        let why = refused(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
        assert!(why.contains("change a project's repo"), "{why}");
        assert!(why.contains("vims switch is on"), "{why}");
        // Spelt another way, it is the same repo.
        for same in [
            "https://github.com/trilogy-care/PORTAL.git",
            "git@github.com:Trilogy-Care/portal.git",
        ] {
            numbered_ok(&h, &set_repo(same)).await;
        }
    }

    #[tokio::test]
    async fn a_projects_repo_cannot_change_while_a_workspace_is_to_be_removed() {
        let h = hosted(|_| {});
        store_to_remove(&h, true, 2);
        let why = refused(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
        assert!(why.contains("change a project's repo"), "{why}");
        assert!(why.contains("still to be removed"), "{why}");
    }

    /// This machine stores a `host_run` record of `portal`'s run 9 holding `workspaces` build
    /// workspaces: none once the host has removed them all.
    fn store_host_run(h: &Hosted, workspaces: usize) {
        use foundry_proto::factory::{HostRun, HostRunBody, VimsRun, VimsWorkspace, WorkspaceRole};
        let me = h.coordinator.me;
        let mut store = lock(&h.coordinator.store);
        let version = store.own_next_factory_version().unwrap();
        let workspace = VimsWorkspace {
            role: WorkspaceRole::Build,
            source: "golden:aa".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            setup: vec![],
            attempts: [("create".to_owned(), 1), ("stop".to_owned(), 1)].into(),
            vims_id: Some("wsp_1".into()),
            session: None,
            model: None,
            effort: None,
            launch: None,
            sleep_starts: Default::default(),
            gate_source: None,
            provisions: None,
            gate_path: None,
            grant_connection: None,
            rederived: false,
            vcpu: None,
        };
        store
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version,
                    body: FactoryBody::HostRun(HostRun {
                        run: RunId::new("Trilogy-Care/portal", 9, 1).unwrap(),
                        generation: 3,
                        body: HostRunBody::Vims(VimsRun {
                            workspaces: vec![workspace; workspaces],
                            excused: Vec::new(),
                            turn_mode: Default::default(),
                            placed_by: None,
                        }),
                    }),
                },
                me,
            )
            .unwrap();
    }

    /// The records keep a workspace until the host has said it has gone, so a status that lists
    /// nothing (one written by a pass that could not read the host, or before a finished run's
    /// workspace was archived) does not let Vims go off, the project go or its repo change.
    #[tokio::test]
    async fn a_workspace_the_host_run_records_still_hold_is_left_on_the_host_whatever_the_status_says()
     {
        let h = hosted(on_already);
        run_event(&h, 9, "finished");
        store_status(&h, h.coordinator.me, 1, true, 3, false);
        store_host_run(&h, 1);
        for edit in [host_edit(false, "portal", ""), host_edit(true, "other", "")] {
            let why = refused(&h, &edit).await;
            assert!(why.contains("still to be removed"), "{why}");
        }
        let h = hosted(|_| {});
        store_host_run(&h, 1);
        for edit in [
            remove_project(1),
            set_repo("https://github.com/Trilogy-Care/other"),
        ] {
            let why = refused(&h, &edit).await;
            assert!(why.contains("still to be removed"), "{why}");
        }
        // Once the records hold none, nothing is left.
        store_host_run(&h, 0);
        numbered_ok(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
    }

    #[tokio::test]
    async fn a_projects_repo_changes_with_vims_off_and_nothing_to_remove() {
        for off in [false, true] {
            let h = hosted(|held| {
                if off {
                    off_already(held);
                }
            });
            numbered_ok(&h, &set_repo("https://github.com/Trilogy-Care/other")).await;
            let held = h.coordinator.held().await.unwrap();
            assert_eq!(
                held.projects[0].repo,
                "https://github.com/Trilogy-Care/other"
            );
        }
    }

    #[tokio::test]
    async fn the_workspace_to_remove_is_read_at_the_highest_generation_that_holds() {
        let (a, b) = (id(7), id(8));
        let h = hosted(on_already);
        store_status(&h, a, 1, true, 2, true);
        store_status(&h, b, 1, true, 3, false);
        numbered_ok(&h, &host_edit(false, "portal", "")).await;
        let h = hosted(on_already);
        store_status(&h, a, 1, true, 3, true);
        store_status(&h, b, 1, true, 2, false);
        let why = refused(&h, &host_edit(false, "portal", "")).await;
        assert!(why.contains("still to be removed"), "{why}");
    }

    #[tokio::test]
    async fn a_host_setting_that_is_off_does_not_hold_back_a_removal_or_a_fleet_switch() {
        let h = hosted(off_already);
        let on = Edit::SetProjectFactory {
            project: portal().id,
            factory: ProjectFactory {
                on: true,
                logins: vec!["tomkaczocha".into()],
                ..ProjectFactory::default()
            },
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        };
        numbered_ok(&h, &on).await;
        numbered_ok(&h, &remove_project(1)).await;
        assert!(h.coordinator.held().await.unwrap().projects.is_empty());
    }

    #[tokio::test]
    async fn a_turn_on_that_carries_the_stored_login_is_accepted_and_the_fleets_is_written() {
        let h = hosted(|held| {
            held.project_host
                .insert(portal().id, host(false, "portal", "", "legacy"));
        });
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &host_edit(true, "portal", "legacy")).await;
        assert_eq!(stored_host(&h).await.unwrap().login, "tomkaczocha");
        let h = hosted(|_| {});
        let why = refused(&h, &host_edit(true, "portal", "mallory")).await;
        assert!(why.contains("host:vims.login"), "{why}");
    }

    #[tokio::test]
    async fn a_template_name_that_starts_with_a_dash_is_refused_without_asking_vims() {
        let h = hosted(|_| {});
        for (template, gate, named) in [
            ("-x", "", "template"),
            ("--help", "", "template"),
            ("-x", "gate", "template"),
            ("portal", "-gate", "gate_template"),
            ("-x", "-gate", "gate_template"),
        ] {
            let edit = Edit::SetProjectHost {
                project: portal().id,
                host: host(true, template, gate, ""),
            };
            let (why, field) = refusal(&h, &edit).await;
            assert_eq!(field, Some(named));
            assert!(why.contains("starts with `-`"), "{why}");
            assert!(why.contains("template"), "{why}");
        }
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn a_vims_that_does_not_answer_in_time_refuses_the_turn_on_and_does_not_hang_it() {
        use crate::factory::vims::rules::testing::Slow;
        let h = hosted_limited(
            Duration::from_millis(50),
            |_| {},
            |vims, _| {
                linked(&vims, "tomkaczocha");
                Arc::new(Slow {
                    inner: vims,
                    delay: Duration::from_millis(600),
                })
            },
        );
        let started = std::time::Instant::now();
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(why.contains("did not answer in time"), "{why}");
        assert!(stored_host(&h).await.is_none());
    }

    #[tokio::test]
    async fn vims_is_asked_once_across_the_rounds_of_an_edit_that_waits() {
        let h = hosted(|_| {});
        linked(&h.vims, "someone-else");
        let id = EditId::random();
        // Another task here may number the id, so the refusal is held back and the edit looks
        // again every step.
        let _other = h.coordinator.wait_on(id);
        let waited = tokio::time::timeout(
            Duration::from_millis(1000),
            h.coordinator.edit_from(
                Some(MachineId::random()),
                Instant::now(),
                id,
                turn_on("portal"),
            ),
        )
        .await;
        assert!(waited.is_err(), "the edit went on waiting");
        // One ask is two calls: the logins and the template.
        assert_eq!(h.vims.calls().len(), 2, "{:?}", h.vims.calls());
    }

    #[tokio::test]
    async fn factory_logins_changed_while_vims_is_asked_refuse_the_turn_on() {
        use crate::factory::vims::rules::testing::Hooked;
        let h = hosted_over(
            |_| {},
            |vims, store| {
                linked(&vims, "tomkaczocha");
                Arc::new(Hooked {
                    inner: vims,
                    hook: Box::new(move || {
                        let mut store = lock(&store);
                        let mut held = store.settings().unwrap();
                        fleet_on(&mut held);
                        if let Some(factory) = held.project_factory.get_mut(&portal().id) {
                            factory.logins = vec!["someone".into()];
                        }
                        held.seq += 1;
                        store.apply_settings(held).unwrap();
                    }),
                })
            },
        );
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert_eq!(why, rules::LOGINS_NOT_ALONE);
        assert!(stored_host(&h).await.is_none());
    }

    #[tokio::test]
    async fn a_project_that_changes_under_every_ask_is_refused_after_the_ask_limit() {
        use crate::factory::vims::rules::testing::Hooked;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let h = hosted_over(
            |_| {},
            |vims, store| {
                for _ in 0..=ASKS {
                    linked(&vims, "tomkaczocha");
                }
                let calls = AtomicUsize::new(0);
                Arc::new(Hooked {
                    inner: vims,
                    hook: Box::new(move || {
                        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                        let mut store = lock(&store);
                        let mut held = store.settings().unwrap();
                        // Another repo of the same owner, so the ask is not the one answered.
                        held.projects[0].repo = format!("https://github.com/Trilogy-Care/p{n}");
                        held.seq += 1;
                        store.apply_settings(held).unwrap();
                    }),
                })
            },
        );
        let (why, field) = refusal(&h, &turn_on("portal")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("changed while Vims was asked"), "{why}");
        let asks = h
            .vims
            .calls()
            .iter()
            .filter(|call| call.command() == "github")
            .count();
        assert_eq!(asks, ASKS);
        assert!(stored_host(&h).await.is_none());
    }

    fn templates_edit(template: &str, gate: &str, paused: bool) -> Edit {
        let mut host = host(true, template, gate, "");
        host.paused = paused;
        Edit::SetProjectHost {
            project: portal().id,
            host,
        }
    }

    #[tokio::test]
    async fn a_template_name_that_starts_with_a_dash_is_refused_while_vims_is_on_without_asking() {
        let h = hosted(on_already);
        for (template, gate, named) in [
            ("-x", "", "template"),
            ("-x", "gate", "template"),
            ("portal", "--gate", "gate_template"),
            ("-x", "--gate", "gate_template"),
        ] {
            let (why, field) = refusal(&h, &templates_edit(template, gate, false)).await;
            assert_eq!(field, Some(named));
            assert!(why.contains("starts with `-`"), "{why}");
        }
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn a_template_changed_while_vims_is_on_is_checked_with_vims() {
        // One that Vims does not have, and one that is retired.
        for (answer, words) in [
            (
                Reply::refused("NOT_FOUND", ""),
                "the template does not exist on Vims",
            ),
            (
                Reply::ok(real::retired(&real::template(
                    "t",
                    None,
                    &[("Trilogy-Care/portal", "/w")],
                    Some(4),
                ))),
                "the template is retired",
            ),
        ] {
            let h = hosted(on_already);
            h.vims.on(
                "github",
                Reply::ok(real::github(&[("Trilogy-Care", "tomkaczocha")])),
            );
            h.vims.on("templates show", answer);
            let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
            assert_eq!(field, Some("template"));
            assert!(why.contains(words), "{why}");
            let held = stored_host(&h).await.unwrap();
            assert_eq!(
                held.options,
                HostOptions::Vims(VimsOptions {
                    template: "portal".into(),
                    gate_template: String::new()
                })
            );
        }
        let h = hosted(on_already);
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &templates_edit("other", "", false)).await;
        // Only the template is asked of Vims, never the login.
        assert_eq!(h.vims.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_gate_template_changed_while_vims_is_on_is_checked_with_vims() {
        use crate::factory::vims::rules::testing::ByTemplate;
        let h = hosted_over(on_already, |_, _| {
            let github = FakeVims::new();
            linked(&github, "tomkaczocha");
            let template = |reply| {
                let fake = FakeVims::new();
                fake.on("templates show", reply);
                fake
            };
            Arc::new(ByTemplate {
                github,
                templates: [
                    ("portal".to_owned(), template(good_template())),
                    ("gate".to_owned(), template(Reply::refused("NOT_FOUND", ""))),
                ]
                .into(),
            })
        });
        let (why, field) = refusal(&h, &templates_edit("portal", "gate", false)).await;
        assert_eq!(field, Some("gate_template"));
        assert!(
            why.contains("the gate template does not exist on Vims"),
            "{why}"
        );
    }

    #[tokio::test]
    async fn an_edit_that_changes_only_pause_while_vims_is_on_asks_vims_nothing() {
        let h = hosted(on_already);
        numbered_ok(&h, &templates_edit("portal", "", true)).await;
        assert!(stored_host(&h).await.unwrap().paused);
        assert!(h.vims.calls().is_empty());
    }

    #[tokio::test]
    async fn a_workspace_is_waited_on_only_from_a_status_that_holds_the_lease() {
        // A status that does not hold, at a higher generation, lists none; one that holds, at a
        // lower generation, lists one.
        let h = hosted(on_already);
        store_status(&h, id(7), 1, false, 5, false);
        store_status(&h, id(8), 1, true, 2, true);
        let (why, field) = refusal(&h, &host_edit(false, "portal", "")).await;
        assert_eq!(field, Some("on"));
        assert!(why.contains("still to be removed"), "{why}");
    }

    #[tokio::test]
    async fn a_template_change_asks_vims_about_the_templates_only() {
        let h = hosted(on_already);
        linked(&h.vims, "tomkaczocha");
        numbered_ok(&h, &templates_edit("other", "", false)).await;
        let calls = h.vims.calls();
        assert!(
            calls.iter().all(|call| call.command() == "templates show"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn a_template_change_vims_cannot_be_asked_about_names_the_template() {
        let h = hosted(on_already);
        h.vims.on("templates show", Reply::not_run("vims is gone"));
        let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert_eq!(field, Some("template"));
    }

    #[tokio::test]
    async fn a_template_change_is_numbered_for_a_project_whose_login_is_not_the_fleets() {
        let h = hosted(|held| {
            on_already(held);
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    login: "robot".into(),
                    ..fleet_vims()
                }),
            );
        });
        h.vims.on("templates show", good_template());
        numbered_ok(&h, &templates_edit("other", "", false)).await;
        let stored = stored_host(&h).await.unwrap();
        assert_eq!(stored.login, "tomkaczocha");
        assert_eq!(
            stored.options,
            HostOptions::Vims(VimsOptions {
                template: "other".into(),
                gate_template: String::new()
            })
        );
    }

    #[tokio::test]
    async fn a_refused_template_change_says_so_in_its_lead() {
        let h = hosted(on_already);
        h.vims.on(
            "templates show",
            Reply::ok(real::retired(&real::template(
                "t",
                None,
                &[("Trilogy-Care/portal", "/w")],
                Some(4),
            ))),
        );
        let (why, field) = refusal(&h, &templates_edit("other", "", false)).await;
        assert_eq!(field, Some("template"));
        assert_eq!(
            why,
            "cannot change the vims templates: the template is retired"
        );
        let why = refused(&h, &templates_edit("-other", "", false)).await;
        assert!(why.starts_with("cannot change the vims templates"), "{why}");
    }

    #[tokio::test]
    async fn a_template_change_is_numbered_with_a_listed_machine_on_protocol_7() {
        let h = hosted(|held| {
            on_already(held);
            held.machines = vec![machine(5)];
        });
        lock(&h.coordinator.speaks).insert(id(5), HOSTS_SINCE - 1);
        h.vims.on("templates show", good_template());
        numbered_ok(&h, &templates_edit("other", "", false)).await;
    }

    #[tokio::test]
    async fn turning_vims_off_is_numbered_whatever_templates_the_edit_carries_and_asks_nothing() {
        for (template, gate) in [("", ""), ("other", "gate")] {
            let h = hosted(on_already);
            let edit = Edit::SetProjectHost {
                project: portal().id,
                host: host(false, template, gate, ""),
            };
            numbered_ok(&h, &edit).await;
            assert!(!stored_host(&h).await.unwrap().on);
            assert!(h.vims.calls().is_empty());
        }
    }

    #[tokio::test]
    async fn a_non_holding_status_at_the_holders_generation_does_not_hold_back_an_edit() {
        let h = hosted(on_already);
        // The holder, at generation 3, lists nothing; a status that does not hold, at the same
        // generation, lists a workspace.
        store_status(&h, id(7), 1, true, 3, false);
        store_status(&h, id(8), 1, false, 3, true);
        numbered_ok(&h, &host_edit(false, "portal", "")).await;
        assert!(!stored_host(&h).await.unwrap().on);
    }

    // --- scheduled tasks (protocol 9) ---

    mod schedules {
        use std::sync::atomic::{AtomicU64, Ordering};

        use foundry_proto::ids::ScheduleId;
        use foundry_proto::messages::SCHEDULES_SINCE;
        use foundry_proto::settings::{Hour, Minute, Schedule, When};

        use super::*;

        const NOW: u64 = 1_000_000;
        const BEFORE_SCHEDULES: u16 = SCHEDULES_SINCE - 1;

        /// A wall clock that says what it was last told.
        struct FakeClock(AtomicU64);

        impl FakeClock {
            fn at(now: u64) -> Arc<Self> {
                Arc::new(Self(AtomicU64::new(now)))
            }

            fn set(&self, now: u64) {
                self.0.store(now, Ordering::SeqCst);
            }
        }

        impl WallClock for FakeClock {
            fn now(&self) -> u64 {
                self.0.load(Ordering::SeqCst)
            }
        }

        fn sid(n: u128) -> ScheduleId {
            ScheduleId(uuid::Uuid::from_u128(n))
        }

        /// Schedule `n`, of project `p`, named `name`, due daily, armed at 100 and fired at 200.
        fn sched(n: u128, p: u128, name: &str) -> Schedule {
            Schedule {
                id: sid(n),
                project: project(p, "").id,
                base: Some("main".into()),
                name: name.into(),
                model: "opus".into(),
                prompt: "Triage the new issues.".into(),
                when: When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(100),
                fired: Some(EpochMs(200)),
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: Stamp::NONE,
            }
        }

        fn create(schedule: Schedule) -> Edit {
            Edit::CreateSchedule { schedule }
        }

        fn pause(n: u128, paused: bool) -> Edit {
            Edit::PauseSchedule { id: sid(n), paused }
        }

        fn fired(n: u128, slot: u64) -> Edit {
            Edit::ScheduleFired {
                id: sid(n),
                slot: EpochMs(slot),
            }
        }

        fn remove(n: u128) -> Edit {
            Edit::RemoveSchedule { id: sid(n) }
        }

        fn key(n: u128) -> SettingKey {
            SettingKey::Schedule(sid(n))
        }

        /// `base()` with project 1, `portal`, and `schedules` held, each stamped by `A`.
        fn holding(schedules: &[Schedule]) -> SharedSettings {
            let mut held = base();
            held.projects = vec![project(1, "portal")];
            for schedule in schedules {
                held.schedules.insert(schedule.id, schedule.clone());
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Schedule(schedule.id)),
                    Stamp { seq: 1, by: id(A) },
                );
            }
            held
        }

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: NOW,
                vims: None,
                sender_speaks: None,
            }
        }

        /// Both machines of `base()` speak protocol 9.
        fn all_on_9() -> Facts {
            facts(&[(A, SCHEDULES_SINCE), (B, SCHEDULES_SINCE)])
        }

        /// What `breaks` makes of `edit` in `held`: the edit to number, or the refusal.
        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal.why),
                Verdict::Ask(_) => panic!("asked Vims about a schedule"),
                Verdict::Removes { .. } => panic!("took an account out of disabled for a schedule"),
            }
        }

        fn made(held: &SharedSettings, edit: &Edit) -> Schedule {
            match judged(held, edit, &all_on_9()) {
                Ok(Edit::CreateSchedule { schedule }) => schedule,
                other => panic!("not rewritten to a create: {other:?}"),
            }
        }

        // --- the rules ---

        #[test]
        fn a_schedule_for_a_project_this_copy_does_not_hold_is_refused() {
            let held = holding(&[]);
            let why = judged(&held, &create(sched(1, 9, "daily")), &all_on_9()).unwrap_err();
            assert!(why.contains("project"), "{why}");
        }

        #[test]
        fn a_create_is_refused_when_this_copy_holds_a_stamp_for_the_id_live_or_removed() {
            let mut held = holding(&[sched(1, 1, "daily")]);
            let again = create(sched(1, 1, "other"));
            assert!(judged(&held, &again, &all_on_9()).is_err(), "live");
            // Removed: the value is gone and the stamp stays, so a create never revives it.
            held.schedules.clear();
            assert!(held.stamps.contains_key(&StampKey::Setting(key(1))));
            let why = judged(&held, &again, &all_on_9()).unwrap_err();
            assert!(why.contains("schedule"), "{why}");
        }

        #[test]
        fn a_create_is_refused_when_another_schedule_of_the_project_has_a_name_equal_under_fold() {
            let held = holding(&[sched(1, 1, "Fix")]);
            for name in ["fix", "FIX", "Fix"] {
                let why = judged(&held, &create(sched(2, 1, name)), &all_on_9()).unwrap_err();
                assert!(why.contains("name"), "{name}: {why}");
            }
            // Folded as a disk that ignores case does: an sharp s is two s.
            let held = holding(&[sched(1, 1, "weiss")]);
            assert!(judged(&held, &create(sched(2, 1, "wei\u{df}")), &all_on_9()).is_err());
        }

        #[test]
        fn the_same_name_in_another_project_or_another_name_in_one_is_accepted() {
            let mut held = holding(&[sched(1, 1, "daily")]);
            held.projects.push(project(2, "other"));
            assert!(judged(&held, &create(sched(2, 2, "daily")), &all_on_9()).is_ok());
            assert!(judged(&held, &create(sched(3, 1, "weekly")), &all_on_9()).is_ok());
        }

        #[test]
        fn fold_is_the_workspaces_fold() {
            assert_eq!(fold("Fix"), fold("fix"));
            assert_eq!(fold("wei\u{df}"), fold("WEISS"));
            assert_eq!(fold("\u{3c2}"), fold("\u{3c3}"));
            assert_ne!(fold("fix"), fold("fixx"));
        }

        #[test]
        fn an_accepted_create_sets_armed_fired_and_paused_whatever_the_request_carried() {
            let held = holding(&[]);
            let mut asked = sched(1, 1, "daily");
            asked.armed = EpochMs(5);
            asked.fired = Some(EpochMs(3));
            asked.paused = true;
            let made = made(&held, &create(asked.clone()));
            assert_eq!(made.armed, EpochMs(NOW));
            assert_eq!(made.fired, None);
            assert!(!made.paused);
            assert_eq!(
                made,
                Schedule {
                    armed: EpochMs(NOW),
                    fired: None,
                    paused: false,
                    ..asked
                }
            );
        }

        #[test]
        fn a_create_is_refused_unless_every_listed_machine_speaks_protocol_9() {
            let held = holding(&[]);
            let edit = create(sched(1, 1, "daily"));
            // This machine is not asked: it is the one numbering.
            assert!(judged(&held, &edit, &facts(&[(B, SCHEDULES_SINCE)])).is_ok());
            let why = judged(
                &held,
                &edit,
                &facts(&[(A, SCHEDULES_SINCE), (B, BEFORE_SCHEDULES)]),
            )
            .unwrap_err();
            assert!(why.contains(&id(B).to_string()), "{why}");
            assert!(why.contains("protocol 8"), "{why}");
            let why = judged(&held, &edit, &facts(&[(A, SCHEDULES_SINCE)])).unwrap_err();
            assert!(why.contains(&id(B).to_string()), "{why}");
            assert!(why.contains("not known"), "{why}");
        }

        #[test]
        fn a_pause_of_a_schedule_this_copy_does_not_hold_is_refused() {
            let held = holding(&[]);
            assert!(judged(&held, &pause(1, true), &all_on_9()).is_err());
        }

        #[test]
        fn a_pause_keeps_every_held_field_but_paused_and_a_resume_also_re_arms() {
            let held = holding(&[sched(1, 1, "daily")]);
            let paused = made(&held, &pause(1, true));
            assert_eq!(
                paused,
                Schedule {
                    paused: true,
                    ..sched(1, 1, "daily")
                }
            );
            // Pausing again, or "resuming" one that runs, re-arms nothing.
            let held = holding(&[paused]);
            assert_eq!(made(&held, &pause(1, true)).armed, EpochMs(100));
            let resumed = made(&held, &pause(1, false));
            assert_eq!(
                resumed,
                Schedule {
                    armed: EpochMs(NOW),
                    paused: false,
                    ..sched(1, 1, "daily")
                }
            );
            let held = holding(&[resumed]);
            assert_eq!(made(&held, &pause(1, false)).armed, EpochMs(NOW));
            let mut running = sched(1, 1, "daily");
            running.armed = EpochMs(7);
            assert_eq!(
                made(&holding(&[running]), &pause(1, false)).armed,
                EpochMs(7)
            );
        }

        #[test]
        fn an_orphan_whose_project_was_removed_can_still_be_paused() {
            let mut held = holding(&[sched(1, 1, "daily")]);
            held.projects.clear();
            assert!(made(&held, &pause(1, true)).paused);
            // And resumed.
            let mut orphan = sched(1, 1, "daily");
            orphan.paused = true;
            let mut held = holding(&[orphan]);
            held.projects.clear();
            assert!(!made(&held, &pause(1, false)).paused);
        }

        /// The reason `breaks` gives for refusing `edit` in `held`.
        fn refused(held: &SharedSettings, edit: Edit) -> String {
            judged(held, &edit, &all_on_9()).unwrap_err()
        }

        #[test]
        fn a_fired_edit_of_an_unknown_schedule_is_refused() {
            let held = holding(&[sched(1, 1, "daily")]);
            let why = refused(&held, fired(2, 300));
            assert!(why.contains("holds no schedule with that id"), "{why}");
        }

        #[test]
        fn a_fired_edit_of_a_paused_schedule_is_refused() {
            let mut paused = sched(1, 1, "daily");
            paused.paused = true;
            let why = refused(&holding(&[paused]), fired(1, 300));
            assert!(why.contains("holds that schedule paused"), "{why}");
        }

        #[test]
        fn a_fired_edit_of_a_schedule_whose_project_is_not_held_is_refused() {
            let mut orphaned = holding(&[sched(1, 1, "daily")]);
            orphaned.projects.clear();
            let why = refused(&orphaned, fired(1, 300));
            assert!(why.contains("holds no project for that schedule"), "{why}");
        }

        #[test]
        fn a_fired_edit_at_or_before_fired_is_refused() {
            let held = holding(&[sched(1, 1, "daily")]);
            for slot in [200, 150] {
                let why = refused(&held, fired(1, slot));
                assert!(
                    why.contains("holds that slot, or a later one, as fired"),
                    "{slot}: {why}"
                );
            }
        }

        #[test]
        fn a_fired_edit_at_or_before_armed_is_refused() {
            let mut fresh = sched(1, 1, "daily");
            fresh.fired = None;
            fresh.armed = EpochMs(100);
            let held = holding(&[fresh]);
            for slot in [100, 50] {
                let why = refused(&held, fired(1, slot));
                assert!(
                    why.contains("that slot is not after the schedule was armed"),
                    "{slot}: {why}"
                );
            }
        }

        #[test]
        fn an_accepted_fired_edit_sets_fired_and_nothing_else() {
            let held = holding(&[sched(1, 1, "daily")]);
            assert_eq!(
                made(&held, &fired(1, 201)),
                Schedule {
                    fired: Some(EpochMs(201)),
                    ..sched(1, 1, "daily")
                }
            );
            let mut fresh = sched(1, 1, "daily");
            fresh.fired = None;
            assert_eq!(
                made(&holding(&[fresh.clone()]), &fired(1, 101)).fired,
                Some(EpochMs(101))
            );
        }

        #[test]
        fn a_fired_edit_needs_no_other_machine_on_protocol_9() {
            let held = holding(&[sched(1, 1, "daily")]);
            // A listed peer's protocol is unknown, or old: a catch-up run still goes.
            for protocols in [facts(&[]), facts(&[(B, BEFORE_SCHEDULES)])] {
                assert!(judged(&held, &fired(1, 300), &protocols).is_ok());
                assert!(judged(&held, &pause(1, true), &protocols).is_ok());
                assert!(judged(&held, &remove(1), &protocols).is_ok());
            }
        }

        #[test]
        fn a_remove_of_a_schedule_this_copy_does_not_hold_is_refused() {
            let held = holding(&[sched(1, 1, "daily")]);
            assert!(judged(&held, &remove(2), &all_on_9()).is_err());
            assert_eq!(judged(&held, &remove(1), &all_on_9()), Ok(remove(1)));
            // Already removed: the value is gone, so there is nothing to remove.
            let mut gone = held.clone();
            gone.schedules.clear();
            assert!(judged(&gone, &remove(1), &all_on_9()).is_err());
        }

        // --- through the coordinator ---

        /// A coordinator alone, reading `clock`, holding project 1.
        fn clocked(clock: &Arc<FakeClock>) -> (tempfile::TempDir, Arc<Coordinator>) {
            let dir = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(dir.path().join("foundry.db")).unwrap(),
            ));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(
                Coordinator::new(me, store, peers).with_wall_clock(Arc::clone(clock) as _),
            );
            lock(&coordinator.store)
                .apply_settings(SharedSettings {
                    seq: 1,
                    projects: vec![project(1, "portal")],
                    ..SharedSettings::default()
                })
                .unwrap();
            (dir, coordinator)
        }

        #[tokio::test]
        async fn every_refusal_reaches_the_caller_as_a_conflict() {
            let clock = FakeClock::at(NOW);
            let (_dir, coordinator) = clocked(&clock);
            for edit in [
                create(sched(1, 9, "daily")),
                pause(1, true),
                fired(1, 300),
                remove(1),
            ] {
                let why = conflict(coordinator.edit(edit).await);
                assert!(!why.is_empty());
            }
            assert!(coordinator.held().await.unwrap().schedules.is_empty());
        }

        #[tokio::test]
        async fn the_coordinator_stamps_a_schedule_with_the_clock_it_was_given() {
            let clock = FakeClock::at(NOW);
            let (_dir, coordinator) = clocked(&clock);
            let mut asked = sched(1, 1, "daily");
            asked.armed = EpochMs(5);
            let stamp = coordinator.edit(create(asked)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.stamps[&StampKey::Setting(key(1))], stamp);
            assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW));
            assert_eq!(held.schedules[&sid(1)].fired, None);
            assert_eq!(held.schedule_seen.get(&coordinator.me), Some(&stamp.seq));

            coordinator.edit(pause(1, true)).await.unwrap();
            clock.set(NOW + 50);
            coordinator.edit(pause(1, false)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW + 50));
            assert!(!held.schedules[&sid(1)].paused);

            coordinator.edit(fired(1, NOW + 60)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.schedules[&sid(1)].fired, Some(EpochMs(NOW + 60)));
            assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW + 50));
            // A slot already fired is refused.
            conflict(coordinator.edit(fired(1, NOW + 60)).await);

            coordinator.edit(remove(1)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert!(held.schedules.is_empty());
            assert!(held.stamps.contains_key(&StampKey::Setting(key(1))));
            // The id is spent.
            conflict(coordinator.edit(create(sched(1, 1, "again"))).await);
        }

        #[tokio::test]
        async fn a_fired_edit_is_numbered_while_a_listed_peers_protocol_is_unknown() {
            let clock = FakeClock::at(NOW);
            let (_dir, coordinator) = clocked(&clock);
            let mut held = holding(&[sched(1, 1, "daily")]);
            held.seq = 2;
            held.machines = vec![machine(5)];
            lock(&coordinator.store).apply_settings(held).unwrap();
            // A create is refused for the same peer, a fired edit is not.
            let why = conflict(coordinator.edit(create(sched(2, 1, "other"))).await);
            assert!(why.contains("not known"), "{why}");
            coordinator.edit(fired(1, 300)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.schedules[&sid(1)].fired, Some(EpochMs(300)));
        }

        // --- numbering ---

        #[test]
        fn a_schedule_edit_is_numbered_and_raises_only_the_schedule_seen() {
            let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            assert_eq!(held.schedules[&sid(1)], sched(1, 1, "daily"));
            assert_eq!(
                held.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 2, by: id(A) }
            );
            assert_eq!(*held.schedule_seen, [(id(A), 2)].into());
            assert!(held.host_seen.is_empty() && held.factory_seen.is_empty());
            let held = numbered(&held, &set_host(5), id(B));
            let held = numbered(&held, &remove(1), id(B));
            assert!(held.schedules.is_empty());
            assert_eq!(
                held.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 4, by: id(B) }
            );
            assert_eq!(*held.schedule_seen, [(id(A), 2), (id(B), 4)].into());
            assert_eq!(*held.host_seen, [(id(B), 3)].into());
        }

        #[test]
        fn a_raw_pause_or_fired_edit_leaves_the_held_schedule_in_place_and_never_removes_it() {
            let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            for edit in [pause(1, true), fired(1, 300)] {
                let after = numbered(&held, &edit, id(B));
                assert_eq!(after.schedules, held.schedules, "{edit:?}");
                assert_eq!(after.seq, held.seq + 1);
                assert_eq!(
                    after.stamps[&StampKey::Setting(key(1))],
                    Stamp { seq: 3, by: id(B) }
                );
            }
            // One for a schedule not held makes none.
            for edit in [pause(2, true), fired(2, 300)] {
                let after = numbered(&held, &edit, id(B));
                assert_eq!(after.schedules, held.schedules);
                assert!(
                    !after.stamps.contains_key(&StampKey::Setting(key(2))),
                    "{edit:?} stamped a schedule not held: {:?}",
                    after.stamps
                );
            }
        }

        // --- merge ---

        /// Two sides of one split, each numbering `edit` over `held`.
        fn split(held: &SharedSettings, a: &Edit, b: &Edit) -> (SharedSettings, SharedSettings) {
            (numbered(held, a, id(A)), numbered(held, b, id(B)))
        }

        #[test]
        fn when_both_copies_hold_a_schedule_the_merged_fired_is_the_later_of_the_two() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            let mut stale_pause = sched(1, 1, "daily");
            stale_pause.paused = true;
            stale_pause.fired = Some(EpochMs(200));
            // A's pause wins on the stamp (the tie goes to the lower id) but is older.
            let (a, b) = split(&start, &create(stale_pause.clone()), &create(fire.clone()));
            let out = merged(&a, &b);
            assert_eq!(
                out.schedules[&sid(1)],
                Schedule {
                    paused: true,
                    fired: Some(EpochMs(500)),
                    ..sched(1, 1, "daily")
                }
            );
            // The other way: the fire has the higher stamp and the earlier slot.
            let mut early = sched(1, 1, "daily");
            early.fired = Some(EpochMs(250));
            let a = numbered(&start, &create(early), id(A));
            let b = numbered(&start, &create(stale_pause), id(B));
            let out = merged(&a, &b);
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(250)));
            assert!(!out.schedules[&sid(1)].paused);
            // A stamp from a later edit still takes its other fields.
            let later = numbered(&a, &create(fire), id(A));
            assert_eq!(
                merged(&later, &b).schedules[&sid(1)].fired,
                Some(EpochMs(500))
            );
        }

        #[test]
        fn a_side_that_never_fired_takes_the_fired_of_the_other_in_either_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut never = sched(1, 1, "daily");
            never.paused = true;
            never.fired = None;
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            // A's pause wins the tie and never fired; B fired.
            let (a, b) = split(&start, &create(never.clone()), &create(fire.clone()));
            let out = merged(&a, &b);
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
            assert!(out.schedules[&sid(1)].paused);
            // The mirror: the winner fired, the loser never did.
            let (a, b) = split(&start, &create(fire), &create(never));
            let out = merged(&a, &b);
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
        }

        /// Whether the item for schedule 1 holds a paused schedule as its kept and as its lost
        /// value; panics unless both are schedules.
        fn item_paused(settings: &SharedSettings) -> (bool, bool) {
            let item = &settings.overwritten[&key(1)];
            match (&item.kept, &item.lost) {
                (Some(SettingValue::Schedule(kept)), Some(SettingValue::Schedule(lost))) => {
                    (kept.paused, lost.paused)
                }
                other => panic!("not two schedules: {other:?}"),
            }
        }

        #[test]
        fn two_sides_that_differ_only_in_fired_raise_no_overwritten_item_in_either_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut d1 = sched(1, 1, "daily");
            d1.fired = Some(EpochMs(300));
            let mut d2 = sched(1, 1, "daily");
            d2.fired = Some(EpochMs(400));
            // A fires twice (the higher stamp, fired d2); B fires once.
            let a = numbered(
                &numbered(&start, &create(d1.clone()), id(A)),
                &create(d2.clone()),
                id(A),
            );
            let b = numbered(&start, &create(d1.clone()), id(B));
            let out = merged(&a, &b);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(400)));
            // The other way: B has the higher stamp and the earlier slot.
            let a = numbered(&start, &create(d2), id(A));
            let b = numbered(
                &numbered(&start, &create(d1.clone()), id(B)),
                &create(d1),
                id(B),
            );
            let out = merged(&a, &b);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(400)));
        }

        const C: u128 = 3;

        /// Every way of merging three copies, each as `((x y) z)` and as `((x z) (y z))`.
        fn every_order(copies: [&SharedSettings; 3]) -> Vec<(String, SharedSettings)> {
            let mut results = Vec::new();
            for [x, y, z] in [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ] {
                let (cx, cy, cz) = (copies[x], copies[y], copies[z]);
                results.push((format!("({x} {y}) {z}"), merge(&merge(cx, cy), cz)));
                results.push((
                    format!("({x} {z}) ({y} {z})"),
                    merge(&merge(cx, cz), &merge(cy, cz)),
                ));
            }
            results
        }

        /// What `every_order` gives for one pause and two fires: one schedule value and stamp, and
        /// an item showing the pause, though its own stamp and the `fired` and `armed` it stores
        /// may differ between orders.
        fn check_one_pause_two_fires(copies: [&SharedSettings; 3]) {
            let results = every_order(copies);
            let (_, first) = &results[0];
            let item_stamp =
                |settings: &SharedSettings| settings.stamps[&StampKey::Overwritten(key(1))];
            let highest = results.iter().map(|(_, r)| item_stamp(r)).max().unwrap();
            for (order, result) in &results {
                assert_eq!(
                    result.schedules[&sid(1)],
                    first.schedules[&sid(1)],
                    "{order}"
                );
                assert_eq!(
                    result.stamps[&StampKey::Setting(key(1))],
                    first.stamps[&StampKey::Setting(key(1))],
                    "{order}"
                );
                let (kept, lost) = item_paused(result);
                assert_ne!(kept, lost, "{order}: {:?}", result.overwritten);
            }
            for (o1, r1) in &results {
                for (o2, r2) in &results {
                    let ab = merge(r1, r2);
                    let ba = merge(r2, r1);
                    assert!(
                        same_settings(&ab, &ba),
                        "{o1} then {o2}: {:?} against {:?}",
                        ab.overwritten,
                        ba.overwritten
                    );
                    let (kept, lost) = item_paused(&ab);
                    assert_ne!(kept, lost, "{o1} then {o2}");
                    let (s1, s2) = (item_stamp(r1), item_stamp(r2));
                    if s1 < s2 {
                        assert!(same_settings(&ab, r2), "{o1} then {o2}");
                    }
                    if s1 < highest && s2 < highest {
                        assert!(item_stamp(&ab) < highest, "{o1} then {o2}");
                    }
                }
            }
        }

        #[test]
        fn three_sides_pause_fire_fire_reach_one_schedule_and_keep_the_pause_item_in_any_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let mut f400 = sched(1, 1, "daily");
            f400.fired = Some(EpochMs(400));
            // C pauses (one above the start), A fires (two above), B fires (three above).
            let c = numbered(&start, &create(pause.clone()), id(C));
            let a = numbered(
                &numbered(&start, &create(f300.clone()), id(A)),
                &create(f300.clone()),
                id(A),
            );
            let b = numbered(&start, &create(f400.clone()), id(B));
            let b = numbered(
                &numbered(&b, &create(f400.clone()), id(B)),
                &create(f400.clone()),
                id(B),
            );
            check_one_pause_two_fires([&a, &b, &c]);
        }

        #[test]
        fn three_sides_fire_fire_pause_reach_one_schedule_and_keep_the_pause_item_in_any_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            pause.fired = Some(EpochMs(400));
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let mut f400 = sched(1, 1, "daily");
            f400.fired = Some(EpochMs(400));
            // A fires (one above the start), B fires (two above), C pauses (three above).
            let a = numbered(&start, &create(f300), id(A));
            let b = numbered(
                &numbered(&start, &create(f400.clone()), id(B)),
                &create(f400.clone()),
                id(B),
            );
            let mut c = numbered(&start, &create(pause.clone()), id(C));
            c = numbered(
                &numbered(&c, &create(pause.clone()), id(C)),
                &create(pause.clone()),
                id(C),
            );
            check_one_pause_two_fires([&a, &b, &c]);
        }

        #[test]
        fn three_sides_fire_once_fire_twice_and_a_stale_pause_reach_one_schedule_and_keep_the_pause_item_in_any_order()
         {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut f400 = sched(1, 1, "daily");
            f400.fired = Some(EpochMs(400));
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            // F: B fires once. G: C fires twice. X: A pauses, three edits up, with a stale `fired`.
            let f = numbered(&start, &create(f400), id(B));
            let g = numbered(
                &numbered(&start, &create(f300.clone()), id(C)),
                &create(f300),
                id(C),
            );
            let x = numbered(
                &numbered(
                    &numbered(&start, &create(pause.clone()), id(A)),
                    &create(pause.clone()),
                    id(A),
                ),
                &create(pause),
                id(A),
            );
            check_one_pause_two_fires([&f, &g, &x]);
            for (order, result) in every_order([&f, &g, &x]) {
                let schedule = &result.schedules[&sid(1)];
                assert_eq!(schedule.fired, Some(EpochMs(400)), "{order}");
                assert!(schedule.paused, "{order}");
            }
        }

        #[test]
        fn two_resumes_that_differ_only_in_armed_raise_no_item_in_either_order() {
            let mut paused = sched(1, 1, "daily");
            paused.paused = true;
            let start = numbered(&holding(&[]), &create(paused), id(A));
            let mut r1 = sched(1, 1, "daily");
            r1.armed = EpochMs(1000);
            let mut r2 = sched(1, 1, "daily");
            r2.armed = EpochMs(2000);
            let (a, b) = split(&start, &create(r1), &create(r2));
            for out in [merged(&a, &b), merged(&b, &a)] {
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
            // A resume against a fire differs in `armed` and `fired`, whichever side has the
            // higher stamp.
            let mut resume = sched(1, 1, "daily");
            resume.armed = EpochMs(1000);
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            for (resume_edits, fire_edits) in [(2, 1), (1, 2)] {
                let mut a = start.clone();
                for _ in 0..resume_edits {
                    a = numbered(&a, &create(resume.clone()), id(A));
                }
                let mut b = start.clone();
                for _ in 0..fire_edits {
                    b = numbered(&b, &create(fire.clone()), id(B));
                }
                for out in [merge(&a, &b), merge(&b, &a)] {
                    assert!(
                        out.overwritten.is_empty(),
                        "{resume_edits} and {fire_edits}: {:?}",
                        out.overwritten
                    );
                    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
                }
            }
            // A pause against a fire shows: `paused` differs.
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let (a, b) = split(&start, &create(pause), &create(fire));
            let out = merged(&a, &b);
            assert_eq!(out.overwritten.len(), 1, "{:?}", out.overwritten);
            let (kept, lost) = item_paused(&out);
            assert_ne!(kept, lost);
        }

        #[test]
        fn three_sides_that_only_fire_reach_one_value_stamp_and_no_item_in_any_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let fire = |slot: u64| {
                let mut schedule = sched(1, 1, "daily");
                schedule.fired = Some(EpochMs(slot));
                create(schedule)
            };
            // The latest slot is on the lowest stamp.
            let a = numbered(&start, &fire(500), id(A));
            let mut b = start.clone();
            for _ in 0..3 {
                b = numbered(&b, &fire(300), id(B));
            }
            let mut c = start.clone();
            for _ in 0..2 {
                c = numbered(&c, &fire(400), id(C));
            }
            let results = every_order([&a, &b, &c]);
            let (_, first) = &results[0];
            for (order, result) in &results {
                assert_eq!(
                    result.schedules[&sid(1)],
                    first.schedules[&sid(1)],
                    "{order}"
                );
                assert_eq!(
                    result.stamps[&StampKey::Setting(key(1))],
                    first.stamps[&StampKey::Setting(key(1))],
                    "{order}"
                );
                assert_eq!(
                    result.schedules[&sid(1)].fired,
                    Some(EpochMs(500)),
                    "{order}"
                );
                assert!(
                    result.overwritten.is_empty(),
                    "{order}: {:?}",
                    result.overwritten
                );
            }
        }

        #[test]
        fn a_pause_lost_to_a_fire_keeps_its_item_and_stamp_through_a_later_fire_only_split() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let paused = numbered(&start, &create(pause), id(C));
            let fired = numbered(
                &numbered(&start, &create(f300.clone()), id(A)),
                &create(f300),
                id(A),
            );
            // The fire wins; the item shows an unpaused and a paused value.
            let x = merged(&fired, &paused);
            assert_eq!(x.overwritten.len(), 1, "{:?}", x.overwritten);
            let (kept, lost) = item_paused(&x);
            assert_ne!(kept, lost);
            // Then two machines fire different slots.
            let fire = |slot: u64| {
                let mut schedule = sched(1, 1, "daily");
                schedule.fired = Some(EpochMs(slot));
                create(schedule)
            };
            let one = numbered(&x, &fire(400), id(A));
            let two = numbered(&x, &fire(500), id(B));
            for out in [merge(&one, &two), merge(&two, &one)] {
                assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
                assert_eq!(out.overwritten[&key(1)], x.overwritten[&key(1)]);
                assert_eq!(
                    out.stamps[&StampKey::Overwritten(key(1))],
                    x.stamps[&StampKey::Overwritten(key(1))]
                );
            }
        }

        /// A dismissal of an item about a schedule holds in every order of merging, against a
        /// side that fires later without having seen either edit: no item results.
        #[test]
        fn a_dismissal_and_a_later_fire_reach_one_result_in_any_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let mut late = sched(1, 1, "daily");
            late.fired = Some(EpochMs(600));
            let paused = numbered(&start, &create(pause), id(C));
            let fired = numbered(
                &numbered(&start, &create(f300.clone()), id(A)),
                &create(f300),
                id(A),
            );
            // X1 holds an item about the pause that lost to the fire; X2 dismissed it.
            let x1 = merged(&fired, &paused);
            assert_eq!(x1.overwritten.len(), 1);
            let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
            assert!(x2.overwritten.is_empty());
            // B saw neither edit and fired later than the dismissal.
            let mut b = numbered(&start, &create(late.clone()), id(B));
            for _ in 0..4 {
                b = numbered(&b, &create(late.clone()), id(B));
            }
            assert!(
                b.stamps[&StampKey::Setting(key(1))] > x2.stamps[&StampKey::Overwritten(key(1))]
            );
            let results = every_order([&x1, &x2, &b]);
            let (_, first) = &results[0];
            for (order, result) in &results {
                assert!(
                    same_settings(result, first),
                    "{order} gives {:?}, not {:?}",
                    result.overwritten,
                    first.overwritten
                );
                assert!(
                    result.overwritten.is_empty(),
                    "{order}: {:?}",
                    result.overwritten
                );
                assert!(
                    result.stamps.contains_key(&StampKey::Overwritten(key(1))),
                    "{order}: the dismissal is gone"
                );
            }
        }

        /// As above, where B had merged the pause and then resumed.
        #[test]
        fn a_dismissal_and_a_later_resume_that_saw_the_pause_reach_one_result_in_any_order() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let mut resume = sched(1, 1, "daily");
            resume.fired = Some(EpochMs(500));
            let paused = numbered(&start, &create(pause), id(C));
            let fired = numbered(
                &numbered(&start, &create(f300.clone()), id(A)),
                &create(f300),
                id(A),
            );
            let x1 = merged(&fired, &paused);
            let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
            // B merged C's pause, then resumed, five times over.
            let mut b = merged(&start, &paused);
            for _ in 0..5 {
                b = numbered(&b, &create(resume.clone()), id(B));
            }
            let results = every_order([&x1, &x2, &b]);
            let (_, first) = &results[0];
            for (order, result) in &results {
                assert!(
                    same_settings(result, first),
                    "{order} gives {:?}, not {:?}",
                    result.overwritten,
                    first.overwritten
                );
                assert!(
                    result.overwritten.is_empty(),
                    "{order}: {:?}",
                    result.overwritten
                );
                assert!(
                    result.stamps.contains_key(&StampKey::Overwritten(key(1))),
                    "{order}: the dismissal is gone"
                );
            }
        }

        #[test]
        fn a_dismissed_pause_lost_item_stays_dismissed_against_a_later_fire_or_resume_in_any_order()
        {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let mut f300 = sched(1, 1, "daily");
            f300.fired = Some(EpochMs(300));
            let paused = numbered(&start, &create(pause), id(C));
            let fired = numbered(
                &numbered(&start, &create(f300.clone()), id(A)),
                &create(f300.clone()),
                id(A),
            );
            // X1 holds the item about the pause that lost to the fire; X2 dismissed it.
            let x1 = merged(&fired, &paused);
            assert_eq!(x1.overwritten.len(), 1);
            let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
            let dismissal = x2.stamps[&StampKey::Overwritten(key(1))];
            // A later edit of X1 that changes only `fired`, and one that changes only `armed`.
            let mut fire = f300.clone();
            fire.fired = Some(EpochMs(600));
            let mut resume = f300.clone();
            resume.armed = EpochMs(900);
            // A third copy that only fired, from the start.
            let mut third = sched(1, 1, "daily");
            third.fired = Some(EpochMs(700));
            let t = numbered(&start, &create(third), id(4));
            for (what, later) in [("fire", fire), ("resume", resume)] {
                let y = numbered(
                    &numbered(&x1, &create(later.clone()), id(B)),
                    &create(later),
                    id(B),
                );
                for out in [merge(&x2, &y), merge(&y, &x2)] {
                    assert!(out.overwritten.is_empty(), "{what}: {:?}", out.overwritten);
                    assert_eq!(
                        out.stamps[&StampKey::Overwritten(key(1))],
                        dismissal,
                        "{what}"
                    );
                }
                for (order, out) in every_order([&x2, &y, &t]) {
                    assert!(
                        out.overwritten.is_empty(),
                        "{what} {order}: {:?}",
                        out.overwritten
                    );
                    assert_eq!(
                        out.stamps[&StampKey::Overwritten(key(1))],
                        dismissal,
                        "{what} {order}"
                    );
                }
            }
        }

        #[test]
        fn a_removal_against_a_concurrent_live_edit_of_a_schedule_raises_an_item() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            for live in [fire, pause] {
                let removed = numbered(&start, &remove(1), id(A));
                let edited = numbered(&start, &create(live.clone()), id(B));
                for out in [merge(&removed, &edited), merge(&edited, &removed)] {
                    assert!(out.schedules.is_empty(), "{out:?}");
                    assert_eq!(out.overwritten.len(), 1, "{:?}", out.overwritten);
                    let item = &out.overwritten[&key(1)];
                    assert_eq!(item.kept, None);
                    assert!(
                        matches!(&item.lost, Some(SettingValue::Schedule(lost)) if lost.paused == live.paused && lost.fired == live.fired),
                        "{:?}",
                        item.lost
                    );
                }
            }
        }

        #[test]
        fn a_merge_that_takes_the_later_fired_from_the_losing_side_takes_a_new_number() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            let mut pause = sched(1, 1, "daily");
            pause.paused = true;
            let (a, b) = split(&start, &create(pause), &create(fire));
            let out = merge(&a, &b);
            assert!(out.seq > a.seq.max(b.seq), "{}", out.seq);
            // The pause lost its slot to a fire: the item still shows both values.
            let item = &out.overwritten[&key(1)];
            assert!(matches!(&item.kept, Some(SettingValue::Schedule(s)) if s.paused));
            assert!(matches!(&item.lost, Some(SettingValue::Schedule(s)) if !s.paused));
        }

        #[test]
        fn a_removed_schedule_stays_removed_whatever_the_stamps() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let removed = numbered(&start, &remove(1), id(A));
            // The far side numbers edits of the schedule, twice, at a higher stamp.
            let mut fire = sched(1, 1, "daily");
            fire.fired = Some(EpochMs(500));
            let far = numbered(&start, &create(fire.clone()), id(B));
            let far = numbered(&far, &create(fire), id(B));
            assert!(
                far.stamps[&StampKey::Setting(key(1))] > removed.stamps[&StampKey::Setting(key(1))]
            );
            let out = merged(&removed, &far);
            assert!(out.schedules.is_empty(), "{out:?}");
            assert_eq!(
                out.stamps[&StampKey::Setting(key(1))],
                removed.stamps[&StampKey::Setting(key(1))]
            );
            // A raw fired edit is no different.
            let far = numbered(&start, &fired(1, 500), id(B));
            assert!(merged(&removed, &far).schedules.is_empty());
        }

        #[test]
        fn two_removals_keep_the_higher_stamp() {
            let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let a = numbered(&start, &remove(1), id(A));
            let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
            let out = merged(&a, &b);
            assert!(out.schedules.is_empty());
            assert_eq!(
                out.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 4, by: id(B) }
            );
        }

        #[test]
        fn a_schedule_key_is_judged_by_the_schedule_seen_and_not_by_the_other_seen_maps() {
            let side = |by: u128, name: &str| {
                let mut side = numbered(&holding(&[]), &create(sched(1, 1, name)), id(by));
                side.seen = [(id(A), 2), (id(B), 2)].into();
                *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
                *side.host_seen = [(id(A), 2), (id(B), 2)].into();
                side
            };
            let (a, b) = (side(A, "one"), side(B, "two"));
            let out = merged(&a, &b);
            assert_eq!(
                out.overwritten,
                [(
                    key(1),
                    Overwritten {
                        kept: Some(SettingValue::Schedule(sched(1, 1, "one"))),
                        lost: Some(SettingValue::Schedule(sched(1, 1, "two"))),
                        lost_stamp: Stamp { seq: 2, by: id(B) },
                    }
                )]
                .into()
            );
            let mut covered = b.clone();
            covered.schedule_seen.insert(id(A), 2);
            assert!(merged(&a, &covered).overwritten.is_empty());
        }

        #[test]
        fn a_copy_whose_schedule_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
            let mut held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            held.schedule_seen.clear();
            let out = merge(&held, &holding(&[]));
            assert_eq!(out.seq, held.seq, "{out:?}");
            assert_eq!(*out.schedule_seen, [(id(A), 2)].into());
            let theirs = numbered(&holding(&[]), &set_project(9, "nine"), id(B));
            assert_eq!(merge(&held, &theirs).seq, held.seq + 1);
        }

        // --- protocol 8 machines ---

        /// `held` after it takes `copy` from a machine on protocol 8.
        fn took_from_protocol_8(held: &SharedSettings, copy: &SharedSettings) -> SharedSettings {
            with_copy(held, BEFORE_SCHEDULES, copy.clone())
        }

        #[test]
        fn a_copy_from_before_schedules_takes_them_back_whole_and_merges_to_the_held_copy() {
            let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &Edit::Dismiss { setting: key(1) }, id(A));
            let mut copy = held.for_protocol(BEFORE_SCHEDULES);
            assert_ne!(copy, held);
            assert_eq!(copy.host, held.host);
            keep_family(&held, &mut copy, Family::Schedule);
            assert_eq!(copy, held);
            assert_eq!(took_from_protocol_8(&held, &held.for_protocol(8)), held);

            // A copy with edits of its own brings them and keeps the schedules.
            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_SCHEDULES);
            let out = took_from_protocol_8(&held, &theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.schedules, held.schedules);
            assert_eq!(out.schedule_seen, held.schedule_seen);
            assert_eq!(out.overwritten, held.overwritten);
            for (key, stamp) in held
                .stamps
                .iter()
                .filter(|(k, _)| k.setting().is_schedule())
            {
                assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
            }
            // And a copy from before hosts leaves schedules and hosts as they are.
            let mut oldest =
                numbered(&held, &set_project(10, "ten"), id(B)).for_protocol(HOSTS_SINCE - 1);
            oldest.seq += 1;
            let out = with_copy(&held, HOSTS_SINCE - 1, oldest);
            assert_eq!(project_named(&out, 10).as_deref(), Some("ten"));
            assert_eq!(out.schedules, held.schedules);
            assert_eq!(out.host, held.host);
            assert_eq!(out.schedule_seen, held.schedule_seen);
        }

        #[tokio::test]
        async fn taking_a_copy_raises_the_schedule_seen_only_from_a_peer_on_protocol_9() {
            let (_dir, coordinator) = alone();
            let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
            theirs.schedule_seen.insert(id(9), 40);

            coordinator
                .take_settings(id(B), BEFORE_SCHEDULES, theirs.clone())
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
            assert_eq!(after.schedule_seen, held.schedule_seen, "from protocol 8");

            coordinator
                .take_settings(id(B), SCHEDULES_SINCE, theirs)
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(*after.schedule_seen, [(id(A), 2), (id(9), 40)].into());
        }

        #[test]
        fn a_split_schedule_edit_relayed_by_a_protocol_8_machine_raises_an_item_on_meeting() {
            let a = numbered(&holding(&[]), &create(sched(1, 1, "one")), id(A));
            let c = numbered(&holding(&[]), &create(sched(1, 1, "two")), id(9));
            let b = merge(&a.for_protocol(8), &c.for_protocol(8)).for_protocol(8);
            let a = took_from_protocol_8(&a, &b);
            let c = took_from_protocol_8(&c, &b);
            assert_eq!(a.seen, c.seen);
            assert_eq!(a.schedules[&sid(1)].name, "one");
            assert_eq!(c.schedules[&sid(1)].name, "two");

            let out = merged(&a, &c);

            assert_eq!(out.schedules[&sid(1)].name, "one");
            assert_eq!(
                out.overwritten,
                [(
                    key(1),
                    Overwritten {
                        kept: Some(SettingValue::Schedule(sched(1, 1, "one"))),
                        lost: Some(SettingValue::Schedule(sched(1, 1, "two"))),
                        lost_stamp: Stamp { seq: 2, by: id(9) },
                    }
                )]
                .into()
            );
        }

        #[test]
        fn copies_passed_between_a_protocol_8_and_a_protocol_9_machine_keep_their_number() {
            let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &set_project(7, "p"), id(A));
            let mut older = held.for_protocol(8);
            let mut newer = held.clone();
            for exchange in 0..20 {
                older = merge(&older, &newer.for_protocol(8)).for_protocol(8);
                newer = took_from_protocol_8(&newer, &older);
                assert_eq!(newer, held, "exchange {exchange}");
                assert_eq!(older.seq, held.seq, "exchange {exchange}");
            }
        }

        #[test]
        fn a_schedule_edit_is_not_sent_to_an_acting_machine_on_a_protocol_before_9() {
            let (_dir, coordinator) = alone();
            let dismiss = Edit::Dismiss { setting: key(1) };
            for (speaks, expected) in [
                (4, Some(4)),
                (7, Some(7)),
                (8, Some(8)),
                (SCHEDULES_SINCE, None),
            ] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                for edit in [
                    create(sched(1, 1, "daily")),
                    pause(1, true),
                    fired(1, 300),
                    remove(1),
                    dismiss.clone(),
                ] {
                    assert_eq!(
                        coordinator.uncarried(id(B), &edit, Default::default()),
                        expected,
                        "{speaks}: {edit:?}"
                    );
                }
            }
            // A host edit still goes to a machine on 8.
            lock(&coordinator.speaks).insert(id(B), HOSTS_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &set_host(4), Default::default()),
                None
            );
        }

        #[test]
        fn an_acting_machine_too_old_for_schedules_says_so_and_names_protocol_9() {
            let acting = id(B);
            for speaks in [4, 5, 7, 8] {
                let text = CoordinatorError::Older { acting, speaks }.to_string();
                assert!(text.contains(&format!("protocol {speaks}")), "{text}");
                assert!(text.contains("schedule"), "{speaks}: {text}");
                assert!(
                    text.contains(&format!("protocol {SCHEDULES_SINCE}")),
                    "{speaks}: {text}"
                );
            }
            // On 8 it is the only thing missing.
            let text = CoordinatorError::Older { acting, speaks: 8 }.to_string();
            assert!(!text.contains("host setting"), "{text}");
        }

        #[test]
        fn a_forwarded_schedule_edit_is_refused_naming_the_protocol_it_needs() {
            let acting = id(B);
            let text = passed_on_refusal(&key(1), acting, 8);
            assert!(text.contains("schedule settings need protocol 9"), "{text}");
            assert!(text.contains(&acting.to_string()), "{text}");
            assert!(text.contains("protocol 8"), "{text}");
            let host = passed_on_refusal(&SettingKey::Host(HostKind::Vims), acting, 7);
            assert!(host.contains("host settings need protocol 8"), "{host}");
        }

        #[test]
        fn the_default_wall_clock_reads_the_system_time_in_milliseconds() {
            let before = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            let (_dir, coordinator) = alone();
            let now = coordinator.wall.now();
            assert!(now >= before && now < before + 60_000, "{now} vs {before}");
        }
    }

    mod schedule_changes {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::messages::{SCHEDULE_CHANGES_SINCE, SCHEDULES_SINCE};
        use foundry_proto::settings::{Hour, Minute, Schedule, When};

        use super::*;

        const NOW: u64 = 1_000_000;
        const BEFORE_CHANGES: u16 = SCHEDULE_CHANGES_SINCE - 1;

        struct StillClock(u64);

        impl WallClock for StillClock {
            fn now(&self) -> u64 {
                self.0
            }
        }

        fn sid(n: u128) -> ScheduleId {
            ScheduleId(uuid::Uuid::from_u128(n))
        }

        fn at(hour: u8) -> When {
            When::Day {
                hour: Hour::new(hour).unwrap(),
                minute: Minute::new(0).unwrap(),
            }
        }

        fn sched(n: u128) -> Schedule {
            Schedule {
                id: sid(n),
                project: project(1, "").id,
                base: Some("main".into()),
                name: "daily".into(),
                model: "opus".into(),
                prompt: "Triage the new issues.".into(),
                when: at(9),
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(100),
                fired: Some(EpochMs(200)),
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: Stamp::NONE,
            }
        }

        fn change(n: u128, model: &str, prompt: &str, when: When) -> Edit {
            Edit::ChangeSchedule {
                id: sid(n),
                model: model.into(),
                prompt: prompt.into(),
                when,
                effort: None,
                limit_minutes: None,
                on_limit: None,
            }
        }

        fn holding(schedules: &[Schedule]) -> SharedSettings {
            let mut held = base();
            held.projects = vec![project(1, "portal")];
            for schedule in schedules {
                held.schedules.insert(schedule.id, schedule.clone());
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Schedule(schedule.id)),
                    Stamp { seq: 1, by: id(A) },
                );
            }
            held
        }

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: NOW,
                vims: None,
                sender_speaks: None,
            }
        }

        fn all_on_changes() -> Facts {
            facts(&[(A, SCHEDULE_CHANGES_SINCE), (B, SCHEDULE_CHANGES_SINCE)])
        }

        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal.why),
                Verdict::Ask(_) => panic!("asked Vims about a schedule change"),
                Verdict::Removes { .. } => panic!("removed an account for a schedule change"),
            }
        }

        fn made(held: &SharedSettings, edit: &Edit) -> Schedule {
            match judged(held, edit, &all_on_changes()) {
                Ok(Edit::CreateSchedule { schedule }) => schedule,
                other => panic!("not rewritten to a create: {other:?}"),
            }
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a schedule change on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: a schedule change needs protocol \
                 {SCHEDULE_CHANGES_SINCE}"
            )
        }

        mod skills_hub {
            use super::*;

            #[test]
            fn the_rewrite_of_a_plugin_prompt_is_accepted_with_only_its_prompt_changed() {
                let mut held = sched(1);
                held.prompt = "/foundry:weekly-deps now".into();
                let edit = change(1, "opus", "/weekly-deps now", at(9));
                let out = made(&holding(std::slice::from_ref(&held)), &edit);
                assert_eq!(
                    out,
                    Schedule {
                        prompt: "/weekly-deps now".into(),
                        ..held
                    }
                );
            }
        }

        #[test]
        fn a_change_of_a_schedule_this_copy_does_not_hold_is_refused() {
            let edit = change(1, "sonnet", "Triage.", at(15));
            let why = judged(&holding(&[]), &edit, &all_on_changes()).unwrap_err();
            assert_eq!(why, "holds no schedule with that id");
            let mut removed = holding(&[sched(1)]);
            removed.schedules.clear();
            let why = judged(&removed, &edit, &all_on_changes()).unwrap_err();
            assert_eq!(why, "holds no schedule with that id");
        }

        #[test]
        fn a_change_of_a_paused_schedule_or_one_whose_project_is_gone_is_accepted() {
            let mut paused = sched(1);
            paused.paused = true;
            let edit = change(1, "sonnet", "Triage.", at(15));
            let out = made(&holding(&[paused]), &edit);
            assert!(out.paused);
            let mut gone = holding(&[sched(1)]);
            gone.projects.clear();
            assert!(judged(&gone, &edit, &all_on_changes()).is_ok());
        }

        #[test]
        fn an_accepted_change_holds_the_whole_schedule_with_the_three_fields_it_names() {
            let mut held = sched(1);
            held.paused = true;
            let edit = change(1, "sonnet", "Sweep the dependencies.", at(15));
            let out = made(&holding(&[held.clone()]), &edit);
            assert_eq!(
                out,
                Schedule {
                    model: "sonnet".into(),
                    prompt: "Sweep the dependencies.".into(),
                    when: at(15),
                    armed: EpochMs(NOW),
                    ..held
                }
            );
        }

        #[test]
        fn a_time_change_rearms_the_schedule_at_now_and_keeps_fired_and_paused() {
            let held = sched(1);
            let out = made(
                &holding(std::slice::from_ref(&held)),
                &change(1, "opus", "Triage the new issues.", at(15)),
            );
            assert_eq!(out.armed, EpochMs(NOW));
            assert_eq!(out.fired, held.fired);
            assert_eq!(out.paused, held.paused);
        }

        #[test]
        fn a_prompt_only_change_does_not_rearm() {
            let held = sched(1);
            let out = made(
                &holding(std::slice::from_ref(&held)),
                &change(1, "opus", "Sweep the dependencies.", at(9)),
            );
            assert_eq!(out.prompt, "Sweep the dependencies.");
            assert_eq!(out.armed, held.armed);
            assert_eq!(out.fired, held.fired);
        }

        #[test]
        fn a_model_only_change_does_not_rearm() {
            let held = sched(1);
            let out = made(
                &holding(std::slice::from_ref(&held)),
                &change(1, "sonnet", "Triage the new issues.", at(9)),
            );
            assert_eq!(out.model, "sonnet");
            assert_eq!(out.armed, held.armed);
            assert_eq!(out.fired, held.fired);
        }

        #[test]
        fn only_the_acting_machine_has_to_speak_schedule_changes() {
            let held = holding(&[sched(1)]);
            let edit = change(1, "sonnet", "Triage.", at(15));
            let older_peer = facts(&[(A, SCHEDULE_CHANGES_SINCE), (B, SCHEDULES_SINCE)]);
            assert!(judged(&held, &edit, &older_peer).is_ok());
            let unknown_peer = facts(&[(A, SCHEDULE_CHANGES_SINCE)]);
            assert!(judged(&held, &edit, &unknown_peer).is_ok());
        }

        #[test]
        fn a_change_is_not_sent_to_an_acting_machine_below_schedule_changes_since() {
            let (_dir, coordinator) = alone();
            let edit = change(1, "sonnet", "Triage.", at(15));
            let pause = Edit::PauseSchedule {
                id: sid(1),
                paused: true,
            };
            lock(&coordinator.speaks).insert(id(B), BEFORE_CHANGES);
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::default()),
                Some(BEFORE_CHANGES)
            );
            assert_eq!(coordinator.uncarried(id(B), &pause, Held::default()), None);
            lock(&coordinator.speaks).insert(id(B), SCHEDULE_CHANGES_SINCE);
            assert_eq!(coordinator.uncarried(id(B), &edit, Held::default()), None);
        }

        #[test]
        fn a_change_held_back_is_refused_naming_schedule_changes_since_forwarded_or_own() {
            let (_dir, coordinator) = alone();
            let edit = change(1, "sonnet", "Triage the secret marmalade.", at(15));
            for forwarded in [true, false] {
                let error =
                    coordinator.held_back(&edit, id(B), BEFORE_CHANGES, forwarded, Held::default());
                let CoordinatorError::Refused { reason, field } = error else {
                    panic!("{error:?}");
                };
                assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
                assert!(
                    reason.ends_with(&refusal_text(id(B), BEFORE_CHANGES)),
                    "{reason}"
                );
                assert!(!reason.contains("marmalade"), "{reason}");
                assert_eq!(field, None);
            }
            assert_eq!(
                passed_on_refusal_of(&edit, id(B), BEFORE_CHANGES, Held::default()),
                refusal_text(id(B), BEFORE_CHANGES)
            );
        }

        #[test]
        fn only_a_machine_below_schedule_changes_since_holds_a_change_back() {
            let edit = change(1, "sonnet", "Triage.", at(15));
            assert!(held_back_for_schedule_change(&edit, BEFORE_CHANGES));
            assert!(!held_back_for_schedule_change(
                &edit,
                SCHEDULE_CHANGES_SINCE
            ));
            let pause = Edit::PauseSchedule {
                id: sid(1),
                paused: true,
            };
            assert!(!held_back_for_schedule_change(&pause, BEFORE_CHANGES));
        }

        #[test]
        fn a_raw_change_numbered_leaves_the_held_schedule_in_place_and_never_removes_it() {
            let held = holding(&[sched(1)]);
            let after = numbered(&held, &change(1, "sonnet", "Triage.", at(15)), id(B));
            assert_eq!(after.schedules, held.schedules);
            assert_eq!(after.seq, held.seq + 1);
            assert_eq!(
                after.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))],
                Stamp {
                    seq: after.seq,
                    by: id(B)
                }
            );
            let after = numbered(&held, &change(2, "sonnet", "Triage.", at(15)), id(B));
            assert_eq!(after.schedules, held.schedules);
            assert!(
                !after
                    .stamps
                    .contains_key(&StampKey::Setting(SettingKey::Schedule(sid(2)))),
                "{:?}",
                after.stamps
            );
        }

        #[tokio::test]
        async fn a_numbered_change_reaches_a_second_machine_as_the_whole_schedule() {
            let (_dir, acting) = alone_with(&[project(1, "portal")]);
            let acting = Arc::new(
                Arc::try_unwrap(acting)
                    .ok()
                    .unwrap()
                    .with_wall_clock(Arc::new(StillClock(NOW))),
            );
            acting
                .edit(Edit::CreateSchedule { schedule: sched(1) })
                .await
                .unwrap();
            let edit = change(1, "sonnet", "Sweep the dependencies.", at(15));
            let stamp = acting.edit(edit).await.unwrap();
            let held = acting.held().await.unwrap();
            let changed = held.schedules[&sid(1)].clone();
            assert_eq!(changed.model, "sonnet");
            assert_eq!(changed.prompt, "Sweep the dependencies.");
            assert_eq!(changed.when, at(15));
            assert_eq!(changed.name, "daily");
            assert_eq!(
                held.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))],
                stamp
            );

            let copy = held.for_protocol(BEFORE_CHANGES);
            assert_eq!(copy.schedules[&sid(1)], changed);
            assert!(
                !serde_json::to_string(&copy)
                    .unwrap()
                    .contains("change_schedule")
            );

            let (_other_dir, second) = alone_with(&[project(1, "portal")]);
            second
                .take_settings(acting.me, SCHEDULE_CHANGES_SINCE, held.clone())
                .await
                .unwrap();
            assert_eq!(second.held().await.unwrap().schedules[&sid(1)], changed);

            let older = with_copy(&holding(&[]), BEFORE_CHANGES, copy);
            assert_eq!(older.schedules[&sid(1)], changed);
        }
    }

    mod schedule_effort {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::messages::{SCHEDULE_CHANGES_SINCE, SCHEDULE_EFFORT_SINCE};
        use foundry_proto::settings::{Hour, Minute, Schedule, When};

        use super::director_login_older::{acting_peer, factory, portal, sent_edits};
        use super::*;

        const BEFORE_EFFORT: u16 = SCHEDULE_EFFORT_SINCE - 1;

        fn sid(n: u128) -> ScheduleId {
            ScheduleId(uuid::Uuid::from_u128(n))
        }

        fn at(hour: u8) -> When {
            When::Day {
                hour: Hour::new(hour).unwrap(),
                minute: Minute::new(0).unwrap(),
            }
        }

        fn sched(n: u128, effort: Option<&str>) -> Schedule {
            Schedule {
                id: sid(n),
                project: project(1, "").id,
                base: Some("main".into()),
                name: "daily".into(),
                model: "opus".into(),
                prompt: "Triage the new issues.".into(),
                when: at(9),
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(100),
                fired: Some(EpochMs(200)),
                effort: effort.map(str::to_owned),
                limit_minutes: None,
                on_limit: None,
                limit_stamp: Stamp::NONE,
            }
        }

        fn change(n: u128, effort: Option<&str>) -> Edit {
            Edit::ChangeSchedule {
                id: sid(n),
                model: "sonnet".into(),
                prompt: "Sweep the dependencies.".into(),
                when: at(9),
                effort: effort.map(str::to_owned),
                limit_minutes: None,
                on_limit: None,
            }
        }

        fn holding(schedules: &[Schedule]) -> SharedSettings {
            let mut held = base();
            held.projects = vec![project(1, "portal")];
            for schedule in schedules {
                held.schedules.insert(schedule.id, schedule.clone());
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Schedule(schedule.id)),
                    Stamp { seq: 1, by: id(A) },
                );
            }
            held
        }

        fn judged_from(held: &SharedSettings, edit: &Edit, sender: Option<u16>) -> Schedule {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            let facts = Facts {
                me: id(A),
                protocols: [(id(A), SCHEDULE_EFFORT_SINCE)].into_iter().collect(),
                now: 1_000_000,
                vims: None,
                sender_speaks: sender,
            };
            match breaks(&store, held, edit, &facts).unwrap() {
                Verdict::Holds(Edit::CreateSchedule { schedule }) => schedule,
                Verdict::Holds(other) => panic!("not rewritten to a create: {other:?}"),
                Verdict::Breaks(refusal) => panic!("{}", refusal.why),
                Verdict::Ask(_) => panic!("asked Vims about a schedule change"),
                Verdict::Removes { .. } => panic!("removed an account for a schedule change"),
            }
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a schedule's effort on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: a schedule's effort needs protocol \
                 {SCHEDULE_EFFORT_SINCE}"
            )
        }

        #[test]
        fn only_an_edit_that_sets_an_effort_other_than_the_held_one_changes_it() {
            let held = holding(&[sched(1, Some("high"))]);
            let same = change(1, Some("high"));
            let other = change(1, Some("max"));
            let cleared = change(1, Some(""));
            let kept = change(1, None);
            assert!(!changes_schedule_effort(&same, Held::of(&held, &same)));
            assert!(changes_schedule_effort(&other, Held::of(&held, &other)));
            assert!(changes_schedule_effort(&cleared, Held::of(&held, &cleared)));
            assert!(!changes_schedule_effort(&kept, Held::of(&held, &kept)));
            let none = holding(&[sched(1, None)]);
            assert!(!changes_schedule_effort(
                &cleared,
                Held::of(&none, &cleared)
            ));
            let create = Edit::CreateSchedule {
                schedule: sched(2, Some("low")),
            };
            let plain = Edit::CreateSchedule {
                schedule: sched(2, None),
            };
            assert!(changes_schedule_effort(&create, Held::of(&held, &create)));
            assert!(!changes_schedule_effort(&plain, Held::of(&held, &plain)));
            let pause = Edit::PauseSchedule {
                id: sid(1),
                paused: true,
            };
            assert!(!changes_schedule_effort(&pause, Held::of(&held, &pause)));
        }

        #[test]
        fn only_a_machine_below_schedule_effort_since_holds_an_effort_change_back() {
            let held = holding(&[sched(1, None)]);
            let edit = change(1, Some("high"));
            let at = Held::of(&held, &edit);
            assert!(held_back_for_schedule_effort(&edit, BEFORE_EFFORT, at));
            assert!(!held_back_for_schedule_effort(
                &edit,
                SCHEDULE_EFFORT_SINCE,
                at
            ));
            let plain = change(1, None);
            assert!(!held_back_for_schedule_effort(
                &plain,
                BEFORE_EFFORT,
                Held::of(&held, &plain)
            ));
        }

        #[test]
        fn an_effort_change_is_not_sent_to_an_acting_machine_below_schedule_effort_since() {
            let (_dir, coordinator) = alone();
            let held = holding(&[sched(1, None)]);
            let edit = change(1, Some("high"));
            let plain = change(1, None);
            let create = Edit::CreateSchedule {
                schedule: sched(2, Some("max")),
            };
            lock(&coordinator.speaks).insert(id(B), BEFORE_EFFORT);
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                Some(BEFORE_EFFORT)
            );
            assert_eq!(
                coordinator.uncarried(id(B), &create, Held::of(&held, &create)),
                Some(BEFORE_EFFORT)
            );
            assert_eq!(
                coordinator.uncarried(id(B), &plain, Held::of(&held, &plain)),
                None
            );
            lock(&coordinator.speaks).insert(id(B), SCHEDULE_EFFORT_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                None
            );
        }

        #[test]
        fn an_effort_change_held_back_is_refused_naming_schedule_effort_since_forwarded_or_own() {
            let (_dir, coordinator) = alone();
            let held = holding(&[sched(1, None)]);
            let edit = change(1, Some("high"));
            for forwarded in [true, false] {
                let error = coordinator.held_back(
                    &edit,
                    id(B),
                    BEFORE_EFFORT,
                    forwarded,
                    Held::of(&held, &edit),
                );
                let CoordinatorError::Refused { reason, field } = error else {
                    panic!("{error:?}");
                };
                assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
                assert!(
                    reason.ends_with(&refusal_text(id(B), BEFORE_EFFORT)),
                    "{reason}"
                );
                assert!(!reason.contains("Sweep"), "{reason}");
                assert_eq!(field, None);
            }
            assert_eq!(
                passed_on_refusal_of(&edit, id(B), BEFORE_EFFORT, Held::of(&held, &edit)),
                refusal_text(id(B), BEFORE_EFFORT)
            );
            let changes = coordinator.held_back(
                &edit,
                id(B),
                SCHEDULE_CHANGES_SINCE - 1,
                false,
                Held::of(&held, &edit),
            );
            let CoordinatorError::Refused { reason, .. } = changes else {
                panic!("{changes:?}");
            };
            assert!(
                reason.contains("a schedule change needs protocol"),
                "{reason}"
            );
        }

        #[test]
        fn an_older_senders_change_keeps_the_stored_effort() {
            let held = holding(&[sched(1, Some("max"))]);
            for effort in [None, Some(""), Some("low")] {
                let out = judged_from(&held, &change(1, effort), Some(BEFORE_EFFORT));
                assert_eq!(out.effort.as_deref(), Some("max"), "{effort:?}");
                assert_eq!(out.model, "sonnet");
                assert_eq!(out.prompt, "Sweep the dependencies.");
            }
        }

        #[test]
        fn a_sender_that_speaks_schedule_effort_since_clears_or_sets_the_effort() {
            let held = holding(&[sched(1, Some("max"))]);
            for sender in [Some(SCHEDULE_EFFORT_SINCE), None] {
                let cleared = judged_from(&held, &change(1, Some("")), sender);
                assert_eq!(cleared.effort, None, "{sender:?}");
                let set = judged_from(&held, &change(1, Some("low")), sender);
                assert_eq!(set.effort.as_deref(), Some("low"), "{sender:?}");
            }
        }

        #[test]
        fn a_change_with_no_effort_keeps_the_effort_the_acting_coordinator_holds() {
            for held in [None, Some("max")] {
                let holds = holding(&[sched(1, held)]);
                for sender in [Some(SCHEDULE_EFFORT_SINCE), None] {
                    let out = judged_from(&holds, &change(1, None), sender);
                    assert_eq!(out.effort.as_deref(), held, "{sender:?}");
                    assert_eq!(out.model, "sonnet");
                }
            }
        }

        #[tokio::test]
        async fn a_change_with_no_effort_made_after_a_newer_effort_keeps_the_newer_effort() {
            let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
            coordinator
                .edit(Edit::CreateSchedule {
                    schedule: sched(1, None),
                })
                .await
                .unwrap();
            coordinator.edit(change(1, Some("max"))).await.unwrap();
            coordinator.edit(change(1, None)).await.unwrap();
            let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
            assert_eq!(stored.effort.as_deref(), Some("max"));
            assert_eq!(stored.model, "sonnet");
            coordinator.edit(change(1, Some(""))).await.unwrap();
            let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
            assert_eq!(stored.effort, None);
        }

        #[tokio::test]
        async fn a_change_taken_from_a_peer_below_schedule_effort_since_keeps_the_stored_effort() {
            let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
            coordinator
                .edit(Edit::CreateSchedule {
                    schedule: sched(1, Some("max")),
                })
                .await
                .unwrap();
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_EFFORT);
            coordinator
                .edit_from(
                    Some(older),
                    Instant::now(),
                    EditId::random(),
                    change(1, Some("low")),
                )
                .await
                .unwrap();
            let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
            assert_eq!(stored.effort.as_deref(), Some("max"));
            assert_eq!(stored.model, "sonnet");
            let newer = MachineId::random();
            lock(&coordinator.speaks).insert(newer, SCHEDULE_EFFORT_SINCE);
            coordinator
                .edit_from(
                    Some(newer),
                    Instant::now(),
                    EditId::random(),
                    change(1, Some("")),
                )
                .await
                .unwrap();
            let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
            assert_eq!(stored.effort, None);
        }

        #[tokio::test]
        async fn a_change_from_a_peer_below_schedule_effort_since_goes_on_with_the_effort_kept() {
            let (_dir, coordinator, acting, mut there) = acting_peer(SCHEDULE_EFFORT_SINCE).await;
            lock(&coordinator.store)
                .apply_settings(SharedSettings {
                    seq: 2,
                    projects: vec![portal(), project(1, "")],
                    priority: vec![acting, coordinator.me],
                    project_factory: BTreeMap::from([(
                        portal().id,
                        factory(&["builder"], "", "boss"),
                    )]),
                    schedules: BTreeMap::from([(sid(1), sched(1, Some("max")))]),
                    ..SharedSettings::default()
                })
                .unwrap();
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_EFFORT);
            let running = Arc::clone(&coordinator);
            let task = tokio::spawn(async move {
                running
                    .edit_from(
                        Some(older),
                        Instant::now(),
                        EditId::random(),
                        change(1, Some("low")),
                    )
                    .await
            });
            let until = Instant::now() + Duration::from_secs(5);
            let edit = loop {
                if let Some(edit) = sent_edits(&mut there).pop() {
                    break edit;
                }
                assert!(Instant::now() < until, "the edit was never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            task.abort();
            let Edit::ChangeSchedule { effort, model, .. } = edit else {
                panic!("{edit:?}");
            };
            assert_eq!(effort, None);
            assert_eq!(model, "sonnet");
        }

        fn copy_changed(held: &SharedSettings, effort: Option<&str>) -> SharedSettings {
            let mut copy = held.clone();
            let mut changed = sched(1, effort);
            changed.model = "sonnet".into();
            copy.schedules.insert(sid(1), changed);
            copy.seq = held.seq + 1;
            copy.stamps.insert(
                StampKey::Setting(SettingKey::Schedule(sid(1))),
                Stamp {
                    seq: copy.seq,
                    by: id(B),
                },
            );
            copy
        }

        #[test]
        fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_held_effort() {
            let held = holding(&[sched(1, Some("max"))]);
            let out = with_copy(&held, BEFORE_EFFORT, copy_changed(&held, None));
            let merged = &out.schedules[&sid(1)];
            assert_eq!(merged.model, "sonnet");
            assert_eq!(merged.effort.as_deref(), Some("max"));
        }

        #[test]
        fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_held_effort_in_what_it_overwrote()
         {
            let held = holding(&[sched(1, Some("max"))]);
            let mut copy = copy_changed(&held, None);
            copy.overwritten.insert(
                SettingKey::Schedule(sid(1)),
                Overwritten {
                    kept: Some(SettingValue::Schedule(sched(1, None))),
                    lost: Some(SettingValue::Schedule(sched(1, None))),
                    lost_stamp: Stamp { seq: 1, by: id(A) },
                },
            );
            copy.stamps.insert(
                StampKey::Overwritten(SettingKey::Schedule(sid(1))),
                Stamp {
                    seq: copy.seq,
                    by: id(B),
                },
            );
            let out = with_copy(&held, BEFORE_EFFORT, copy);
            let kept = &out.overwritten[&SettingKey::Schedule(sid(1))];
            for value in [&kept.kept, &kept.lost] {
                let Some(SettingValue::Schedule(schedule)) = value else {
                    panic!("{value:?}");
                };
                assert_eq!(schedule.effort.as_deref(), Some("max"));
            }
        }

        #[test]
        fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_efforts_of_the_overwritten_item_already_held()
         {
            let lost_stamp = Stamp { seq: 1, by: id(A) };
            let item = |kept: Option<&str>, lost: Option<&str>| Overwritten {
                kept: Some(SettingValue::Schedule(sched(1, kept))),
                lost: Some(SettingValue::Schedule(sched(1, lost))),
                lost_stamp,
            };
            let mut held = holding(&[sched(1, Some("max"))]);
            held.overwritten.insert(
                SettingKey::Schedule(sid(1)),
                item(Some("high"), Some("low")),
            );
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::Schedule(sid(1))),
                Stamp { seq: 1, by: id(A) },
            );
            let mut copy = copy_changed(&held, None);
            copy.overwritten
                .insert(SettingKey::Schedule(sid(1)), item(None, None));
            copy.stamps.insert(
                StampKey::Overwritten(SettingKey::Schedule(sid(1))),
                Stamp {
                    seq: copy.seq,
                    by: id(B),
                },
            );
            let out = with_copy(&held, BEFORE_EFFORT, copy);
            let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
            let efforts: Vec<_> = [&merged.kept, &merged.lost]
                .into_iter()
                .map(|value| match value {
                    Some(SettingValue::Schedule(schedule)) => schedule.effort.clone(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(efforts, [Some("high".to_owned()), Some("low".to_owned())]);
            assert_eq!(out.schedules[&sid(1)].effort.as_deref(), Some("max"));
        }

        #[test]
        fn a_copy_from_a_peer_that_speaks_schedule_effort_since_sets_the_effort_it_holds() {
            let held = holding(&[sched(1, Some("max"))]);
            let out = with_copy(&held, SCHEDULE_EFFORT_SINCE, copy_changed(&held, None));
            assert_eq!(out.schedules[&sid(1)].effort, None);
            let out = with_copy(
                &held,
                SCHEDULE_EFFORT_SINCE,
                copy_changed(&held, Some("low")),
            );
            assert_eq!(out.schedules[&sid(1)].effort.as_deref(), Some("low"));
        }

        #[test]
        fn two_sides_that_differ_only_in_effort_raise_an_overwritten_item() {
            let start = holding(&[sched(1, None)]);
            let a = numbered(
                &start,
                &Edit::CreateSchedule {
                    schedule: sched(1, Some("high")),
                },
                id(A),
            );
            let b = numbered(
                &start,
                &Edit::CreateSchedule {
                    schedule: sched(1, Some("low")),
                },
                id(B),
            );
            let out = merged(&a, &b);
            let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
            let efforts: Vec<_> = [&item.kept, &item.lost]
                .into_iter()
                .map(|value| match value {
                    Some(SettingValue::Schedule(schedule)) => schedule.effort.clone(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(
                efforts,
                [Some("high".to_owned()), Some("low".to_owned())],
                "{:?}",
                out.overwritten
            );
        }
    }

    mod vims_defaults {
        use super::*;

        #[tokio::test]
        async fn turning_vims_on_while_host_vims_is_unset_is_refused_for_its_blank_login() {
            let h = hosted(|held| {
                held.host.remove(&HostKind::Vims);
            });
            linked(&h.vims, "tomkaczocha");
            let (why, field) = refusal(&h, &turn_on("portal")).await;
            assert_eq!(why, rules::NO_FLEET_LOGIN);
            assert_eq!(field, Some(field::LOGIN));
            assert!(h.vims.calls().is_empty());
            assert_eq!(stored_host(&h).await, None);
        }
    }

    mod overflow {
        use foundry_proto::messages::OVERFLOW_SINCE;

        use super::*;

        const ALONE: &str =
            "cannot overflow to vims while factory:<project>.logins is not host:vims.login alone";
        const LOGINS_CHANGED: &str = "cannot change factory:<project>.logins from host:vims.login \
                                      alone while overflow to vims is on";
        const TEMPLATES_WHILE_RUN: &str =
            "cannot change vims's templates while the project has a vims run that has not ended";
        const FACTORY_OFF_WHILE_RUN: &str =
            "cannot turn the factory off while the project has a vims run that has not ended";
        const REMOVE_WHILE_RUN: &str =
            "cannot remove a project while it has a vims run that has not ended";
        const P2C_OFF: &str = "cannot turn vims off or change its templates while the project \
                               has a run that has not ended";

        fn event(h: &Hosted, issue: u64, event: &str, data: serde_json::Value) {
            let me = h.coordinator.me;
            let mut store = lock(&h.coordinator.store);
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me,
                        version,
                        body: FactoryBody::RunEvent(RunEvent {
                            run: RunId::new("Trilogy-Care/portal", issue, 1).unwrap(),
                            generation: 1,
                            ts: "2026-10-04T10:00:00.000Z".into(),
                            ms: 0,
                            event: event.into(),
                            data,
                            cause: None,
                        }),
                    },
                    me,
                )
                .unwrap();
        }

        fn rewrite(h: &Hosted, change: impl FnOnce(&mut SharedSettings)) {
            let mut held = lock(&h.coordinator.store).settings().unwrap();
            held.seq += 1;
            change(&mut held);
            lock(&h.coordinator.store).apply_settings(held).unwrap();
        }

        fn vims_run(h: &Hosted, issue: u64) {
            event(h, issue, "claimed", serde_json::json!({"machine": "vims"}));
        }

        fn fleet_run(h: &Hosted, issue: u64) {
            event(
                h,
                issue,
                "claimed",
                serde_json::json!({"machine": id(5).to_string()}),
            );
        }

        fn factory(on: bool, paused: bool, logins: &[&str]) -> ProjectFactory {
            ProjectFactory {
                on,
                paused,
                logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                ..ProjectFactory::default()
            }
        }

        fn factory_edit(on: bool, paused: bool, logins: &[&str]) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory: factory(on, paused, logins),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            }
        }

        fn factory_held(held: &mut SharedSettings, on: bool, logins: &[&str]) {
            held.project_factory
                .insert(portal().id, factory(on, false, logins));
        }

        fn host_with(on: bool, template: &str, gate: &str) -> Edit {
            Edit::SetProjectHost {
                project: portal().id,
                host: host(on, template, gate, ""),
            }
        }

        fn off_already(held: &mut SharedSettings) {
            held.project_host
                .insert(portal().id, host(false, "portal", "", "tomkaczocha"));
        }

        fn speaks(h: &Hosted, protocol: Option<u16>) {
            let mut speaks = lock(&h.coordinator.speaks);
            match protocol {
                Some(protocol) => speaks.insert(id(5), protocol),
                None => speaks.remove(&id(5)),
            };
        }

        const STEPS: usize = 10;

        fn broken_from(first: usize, factory_on: bool) -> (Hosted, Edit) {
            let broken = |step: usize| step >= first;
            let h = hosted(|held| {
                held.machines = vec![machine(5)];
                if broken(1) {
                    held.projects[0].repo = "/srv/git/p".into();
                }
                if broken(5) {
                    held.host
                        .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
                }
                let logins: &[&str] = if broken(6) {
                    &["someone"]
                } else {
                    &["tomkaczocha"]
                };
                factory_held(held, factory_on, logins);
            });
            speaks(
                &h,
                Some(if broken(7) {
                    HOST_GATES_SINCE - 1
                } else if broken(8) {
                    OVERFLOW_SINCE - 1
                } else {
                    OVERFLOW_SINCE
                }),
            );
            if broken(9) {
                held_for(&h.coordinator, &["someone"]);
            }
            linked(&h.vims, if broken(10) { "someone" } else { "tomkaczocha" });
            let template = if broken(3) { "" } else { "portal" };
            let gate = if broken(4) { "-g" } else { "" };
            let login = if broken(2) { "someone" } else { "" };
            let edit = Edit::SetProjectHost {
                project: portal().id,
                host: host(true, template, gate, login),
            };
            (h, edit)
        }

        fn expected(step: usize) -> (String, Option<&'static str>) {
            match step {
                1 => (rules::NOT_ON_GITHUB.to_owned(), None),
                2 => (rules::LOGIN_EDITED.to_owned(), Some(field::LOGIN)),
                3 => (
                    "cannot have vims on with a blank template".to_owned(),
                    Some(field::TEMPLATE),
                ),
                4 => (
                    "cannot turn vims on: a template name starts with `-`".to_owned(),
                    Some(field::GATE_TEMPLATE),
                ),
                5 => (rules::NO_FLEET_LOGIN.to_owned(), Some(field::LOGIN)),
                6 => (ALONE.to_owned(), Some(field::ON)),
                7 => (
                    format!(
                        "cannot turn vims on while machine {} speaks protocol {}, below {}",
                        id(5),
                        HOST_GATES_SINCE - 1,
                        HOST_GATES_SINCE
                    ),
                    Some(field::ON),
                ),
                8 => (
                    format!(
                        "cannot overflow to vims while machine {} speaks protocol {}, below {}",
                        id(5),
                        OVERFLOW_SINCE - 1,
                        OVERFLOW_SINCE
                    ),
                    Some(field::ON),
                ),
                9 => (rules::NO_TOKEN.to_owned(), Some(field::LOGIN)),
                _ => unreachable!(),
            }
        }

        async fn each_step_refuses_in_order(factory_on: bool) {
            for step in 1..STEPS {
                let (h, edit) = broken_from(step, factory_on);
                assert_eq!(
                    refusal(&h, &edit).await,
                    expected(step),
                    "step {step}, factory on: {factory_on}"
                );
                assert!(h.vims.calls().is_empty(), "step {step}");
                assert_eq!(stored_host(&h).await, None, "step {step}");
            }
            let (h, edit) = broken_from(STEPS, factory_on);
            let (_, field) = refusal(&h, &edit).await;
            assert_eq!(field, Some(field::LOGIN));
            assert!(!h.vims.calls().is_empty());
            let (h, edit) = broken_from(STEPS + 1, factory_on);
            numbered_ok(&h, &edit).await;
            let stored = stored_host(&h).await.unwrap();
            assert!(stored.on);
            assert_eq!(stored.login, "tomkaczocha");
        }

        #[tokio::test]
        async fn each_turn_on_step_refuses_with_its_text_and_field_in_order_with_the_factory_on() {
            each_step_refuses_in_order(true).await;
        }

        #[tokio::test]
        async fn each_turn_on_step_refuses_with_its_text_and_field_in_order_with_the_factory_off() {
            each_step_refuses_in_order(false).await;
        }

        #[tokio::test]
        async fn a_turn_on_is_refused_at_the_host_gates_step_for_a_machine_whose_protocol_is_not_known()
         {
            let (h, edit) = broken_from(STEPS + 1, true);
            speaks(&h, None);
            assert_eq!(
                refusal(&h, &edit).await,
                (
                    format!(
                        "cannot turn vims on while the protocol of machine {} is not known",
                        id(5)
                    ),
                    Some(field::ON)
                )
            );
        }

        #[test]
        fn the_overflow_step_names_a_machine_below_it_and_one_whose_protocol_is_not_known() {
            assert_eq!(
                rules::overflow_behind(id(5), Some(OVERFLOW_SINCE - 1)),
                format!(
                    "cannot overflow to vims while machine {} speaks protocol {}, below {}",
                    id(5),
                    OVERFLOW_SINCE - 1,
                    OVERFLOW_SINCE
                )
            );
            assert_eq!(
                rules::overflow_behind(id(5), None),
                format!(
                    "cannot overflow to vims while the protocol of machine {} is not known",
                    id(5)
                )
            );
        }

        #[tokio::test]
        async fn the_login_rule_compares_without_case_and_refuses_two_logins() {
            let (h, edit) = broken_from(STEPS + 1, true);
            rewrite(&h, |held| {
                factory_held(held, true, &["tomkaczocha", "someone"])
            });
            assert_eq!(
                refusal(&h, &edit).await,
                (ALONE.to_owned(), Some(field::ON))
            );

            let (h, edit) = broken_from(STEPS + 1, true);
            rewrite(&h, |held| factory_held(held, true, &["TomKaczocha"]));
            numbered_ok(&h, &edit).await;
        }

        #[tokio::test]
        async fn a_turn_on_is_refused_by_the_login_rule_when_the_project_has_no_factory_setting() {
            let (h, edit) = broken_from(STEPS + 1, true);
            rewrite(&h, |held| held.project_factory.clear());
            assert_eq!(
                refusal(&h, &edit).await,
                (ALONE.to_owned(), Some(field::ON))
            );
        }

        #[tokio::test]
        async fn vims_turns_on_with_the_factory_on_and_a_fleet_run_not_ended() {
            let (h, edit) = broken_from(STEPS + 1, true);
            fleet_run(&h, 3);
            event(
                &h,
                3,
                "state_changed",
                serde_json::json!({"from": "ready", "to": "building"}),
            );
            numbered_ok(&h, &edit).await;
            let held = h.coordinator.held().await.unwrap();
            assert!(held.project_host[&portal().id].on);
            assert!(held.project_factory[&portal().id].on);
        }

        #[tokio::test]
        async fn the_factory_turns_on_while_vims_is_on_with_its_logins_the_vims_login_alone() {
            let h = hosted(|held| {
                on_already(held);
                factory_held(held, false, &["tomkaczocha"]);
            });
            numbered_ok(&h, &factory_edit(true, false, &["tomkaczocha"])).await;
            let h = hosted(on_already);
            numbered_ok(&h, &factory_edit(true, false, &["TomKaczocha"])).await;
            assert!(h.coordinator.held().await.unwrap().project_factory[&portal().id].on);
        }

        #[tokio::test]
        async fn the_factory_turned_on_with_another_login_while_vims_is_on_is_refused() {
            for logins in [&["someone"][..], &["tomkaczocha", "someone"][..]] {
                let h = hosted(on_already);
                assert_eq!(
                    refusal(&h, &factory_edit(true, false, logins)).await,
                    (LOGINS_CHANGED.to_owned(), Some(field::LOGINS)),
                    "{logins:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_logins_edit_that_breaks_the_rule_is_refused_while_vims_is_on() {
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            assert_eq!(
                refusal(&h, &factory_edit(true, false, &["someone"])).await,
                (LOGINS_CHANGED.to_owned(), Some(field::LOGINS))
            );
        }

        #[tokio::test]
        async fn a_logins_edit_that_breaks_the_rule_is_allowed_while_vims_is_off() {
            let h = hosted(|held| {
                off_already(held);
                fleet_on(held);
            });
            numbered_ok(&h, &factory_edit(true, false, &["someone"])).await;
            let h = hosted(fleet_on);
            numbered_ok(&h, &factory_edit(true, false, &["someone"])).await;
        }

        #[tokio::test]
        async fn an_edit_that_leaves_the_factory_off_is_not_judged_by_the_login_rule() {
            let h = hosted(|held| {
                on_already(held);
                factory_held(held, false, &["tomkaczocha"]);
            });
            numbered_ok(&h, &factory_edit(false, false, &["someone"])).await;
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            numbered_ok(&h, &factory_edit(false, false, &["someone"])).await;
        }

        #[tokio::test]
        async fn an_edit_of_the_pause_alone_is_allowed_while_vims_is_on() {
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            numbered_ok(&h, &factory_edit(true, true, &["tomkaczocha"])).await;
            let h = hosted(|held| {
                on_already(held);
                factory_held(held, true, &["someone"]);
            });
            numbered_ok(&h, &factory_edit(true, true, &["someone"])).await;
        }

        #[tokio::test]
        async fn an_edit_of_the_vims_login_is_not_refused_for_the_login_rule() {
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            let edit = Edit::SetHost {
                settings: HostSettings::Vims(VimsSettings {
                    login: "someone".into(),
                    ..VimsSettings::default()
                }),
            };
            numbered_ok(&h, &edit).await;
        }

        #[tokio::test]
        async fn vims_turned_off_while_the_factory_is_on_is_allowed_with_a_vims_run_not_ended() {
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            vims_run(&h, 9);
            store_to_remove(&h, true, 1);
            numbered_ok(&h, &host_with(false, "portal", "")).await;
            assert!(!stored_host(&h).await.unwrap().on);
        }

        #[tokio::test]
        async fn vims_turned_off_while_the_factory_is_off_is_refused_with_p2cs_text() {
            for factory_on in [None, Some(false)] {
                for run in [vims_run, fleet_run] {
                    let h = hosted(|held| {
                        on_already(held);
                        if let Some(on) = factory_on {
                            factory_held(held, on, &["tomkaczocha"]);
                        }
                    });
                    run(&h, 9);
                    assert_eq!(
                        refusal(&h, &host_with(false, "portal", "")).await,
                        (P2C_OFF.to_owned(), Some(field::ON))
                    );
                }
                let h = hosted(|held| {
                    on_already(held);
                    if let Some(on) = factory_on {
                        factory_held(held, on, &["tomkaczocha"]);
                    }
                });
                store_to_remove(&h, true, 1);
                assert_eq!(
                    refusal(&h, &host_with(false, "portal", "")).await,
                    (
                        "cannot turn vims off or change its templates while a workspace of \
                         the project is still to be removed from vims"
                            .to_owned(),
                        Some(field::ON)
                    )
                );
            }
        }

        #[tokio::test]
        async fn a_template_change_is_refused_with_a_vims_run_not_ended_with_the_switch_on() {
            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            vims_run(&h, 9);
            assert_eq!(
                refusal(&h, &host_with(true, "other", "")).await,
                (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
            );
            assert_eq!(
                refusal(&h, &host_with(true, "portal", "gate")).await,
                (TEMPLATES_WHILE_RUN.to_owned(), Some(field::GATE_TEMPLATE))
            );
            assert!(h.vims.calls().is_empty());
        }

        #[tokio::test]
        async fn a_template_change_is_refused_with_a_vims_run_not_ended_with_the_switch_off() {
            for factory_on in [true, false] {
                let h = hosted(|held| {
                    off_already(held);
                    factory_held(held, factory_on, &["tomkaczocha"]);
                });
                vims_run(&h, 9);
                event(
                    &h,
                    9,
                    "state_changed",
                    serde_json::json!({"from": "building", "to": "pr-open"}),
                );
                assert_eq!(
                    refusal(&h, &host_with(false, "other", "")).await,
                    (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
                );
                assert_eq!(
                    refusal(&h, &host_with(false, "portal", "gate")).await,
                    (TEMPLATES_WHILE_RUN.to_owned(), Some(field::GATE_TEMPLATE))
                );
            }
        }

        #[tokio::test]
        async fn a_template_change_is_refused_with_a_vims_workspace_still_to_be_removed() {
            let h = hosted(|held| {
                off_already(held);
                fleet_on(held);
            });
            store_to_remove(&h, true, 1);
            assert_eq!(
                refusal(&h, &host_with(false, "other", "")).await,
                (
                    "cannot change its templates while a workspace of the project is still to \
                     be removed from vims"
                        .to_owned(),
                    Some(field::TEMPLATE)
                )
            );
        }

        #[tokio::test]
        async fn a_template_change_is_allowed_with_only_fleet_runs() {
            let h = hosted(|held| {
                off_already(held);
                fleet_on(held);
            });
            fleet_run(&h, 3);
            numbered_ok(&h, &host_with(false, "other", "")).await;

            let h = hosted(|held| {
                on_already(held);
                fleet_on(held);
            });
            fleet_run(&h, 3);
            h.vims.on("templates show", good_template());
            h.vims.on("templates show", good_template());
            numbered_ok(&h, &host_with(true, "portal", "portal")).await;
        }

        #[tokio::test]
        async fn a_vims_run_finished_does_not_refuse_a_template_change() {
            let h = hosted(|held| {
                off_already(held);
                fleet_on(held);
            });
            vims_run(&h, 9);
            event(&h, 9, "finished", serde_json::json!({}));
            numbered_ok(&h, &host_with(false, "other", "")).await;
        }

        #[tokio::test]
        async fn the_factory_turned_off_while_vims_is_off_is_refused_with_a_vims_run_not_ended() {
            for host in [None, Some(off_already as fn(&mut SharedSettings))] {
                let h = hosted(|held| {
                    fleet_on(held);
                    if let Some(host) = host {
                        host(held);
                    }
                });
                vims_run(&h, 9);
                assert_eq!(
                    refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
                    (FACTORY_OFF_WHILE_RUN.to_owned(), Some(field::ON))
                );
            }
        }

        #[tokio::test]
        async fn the_factory_turned_off_while_vims_is_off_is_refused_with_a_vims_workspace_still_to_be_removed()
         {
            let h = hosted(|held| {
                fleet_on(held);
                off_already(held);
            });
            store_to_remove(&h, true, 1);
            assert_eq!(
                refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
                (
                    "cannot turn the factory off while a workspace of the project is still to \
                     be removed from vims"
                        .to_owned(),
                    Some(field::ON)
                )
            );
        }

        #[tokio::test]
        async fn the_factory_turned_off_while_vims_is_off_is_allowed_with_only_fleet_runs() {
            let h = hosted(|held| {
                fleet_on(held);
                off_already(held);
            });
            fleet_run(&h, 3);
            numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
        }

        #[tokio::test]
        async fn a_factory_edit_that_leaves_it_off_is_not_judged_as_turning_it_off() {
            let h = hosted(|held| factory_held(held, false, &["tomkaczocha"]));
            vims_run(&h, 9);
            numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
        }

        #[tokio::test]
        async fn the_factory_turned_off_while_vims_is_on_is_allowed() {
            let h = hosted(|held| {
                fleet_on(held);
                on_already(held);
            });
            vims_run(&h, 9);
            numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
        }

        #[tokio::test]
        async fn removing_a_project_is_refused_while_its_vims_switch_is_on() {
            let h = hosted(on_already);
            assert_eq!(
                refused(&h, &Edit::RemoveProject { id: portal().id }).await,
                "cannot remove a project while its vims switch is on"
            );
        }

        #[tokio::test]
        async fn removing_a_project_is_refused_while_a_workspace_of_it_is_still_to_be_removed() {
            let h = hosted(off_already);
            store_to_remove(&h, true, 1);
            assert_eq!(
                refused(&h, &Edit::RemoveProject { id: portal().id }).await,
                "cannot remove a project while a workspace of the project is still to be \
                 removed from vims"
            );
        }

        #[tokio::test]
        async fn removing_a_project_with_both_switches_off_is_refused_with_a_vims_run_not_ended() {
            for step in [None, Some("pr-open"), Some("stuck")] {
                let h = hosted(|held| {
                    off_already(held);
                    factory_held(held, false, &["tomkaczocha"]);
                });
                vims_run(&h, 9);
                if let Some(step) = step {
                    event(
                        &h,
                        9,
                        "state_changed",
                        serde_json::json!({"from": "building", "to": step}),
                    );
                }
                assert_eq!(
                    refusal(&h, &Edit::RemoveProject { id: portal().id }).await,
                    (REMOVE_WHILE_RUN.to_owned(), None),
                    "{step:?}"
                );
            }
        }

        #[tokio::test]
        async fn removing_a_project_with_only_the_factory_on_is_allowed_with_a_fleet_run_not_ended()
        {
            let h = hosted(|held| {
                fleet_on(held);
                off_already(held);
            });
            fleet_run(&h, 3);
            numbered_ok(&h, &Edit::RemoveProject { id: portal().id }).await;
        }

        #[tokio::test]
        async fn the_factory_turned_on_from_off_with_its_stored_logins_is_refused_while_vims_is_on()
        {
            let h = hosted(|held| {
                on_already(held);
                factory_held(held, false, &["someone"]);
            });
            assert_eq!(
                refusal(&h, &factory_edit(true, false, &["someone"])).await,
                (LOGINS_CHANGED.to_owned(), Some(field::LOGINS))
            );
        }

        #[tokio::test]
        async fn a_vims_run_known_only_by_its_host_run_record_refuses_each_vims_run_check() {
            let claimed_without_machine = |held: fn(&mut SharedSettings)| {
                let h = hosted(held);
                event(&h, 9, "claimed", serde_json::json!({}));
                store_host_run(&h, 0);
                h
            };
            let h = claimed_without_machine(|held| {
                off_already(held);
                factory_held(held, false, &["tomkaczocha"]);
            });
            assert_eq!(
                refusal(&h, &Edit::RemoveProject { id: portal().id }).await,
                (REMOVE_WHILE_RUN.to_owned(), None)
            );
            let h = claimed_without_machine(|held| {
                off_already(held);
                fleet_on(held);
            });
            assert_eq!(
                refusal(&h, &host_with(false, "other", "")).await,
                (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
            );
            let h = claimed_without_machine(|held| {
                off_already(held);
                fleet_on(held);
            });
            assert_eq!(
                refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
                (FACTORY_OFF_WHILE_RUN.to_owned(), Some(field::ON))
            );
        }
    }

    mod merge_queue_turned_on {
        use foundry_proto::factory::{MergeQueue, ProjectQueue};
        use foundry_proto::messages::MERGE_QUEUE_SINCE;

        use super::*;

        fn pid() -> ProjectId {
            ProjectId(uuid::Uuid::from_u128(7))
        }

        const BELOW: u16 = MERGE_QUEUE_SINCE - 1;

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn in_mode(merge_queue: MergeQueue) -> ProjectFactory {
            ProjectFactory::default().with_queue(ProjectQueue {
                merge_queue,
                release_manager: true,
            })
        }

        fn holding(mode: MergeQueue) -> SharedSettings {
            let mut held = base();
            held.project_factory.insert(pid(), in_mode(mode));
            held
        }

        fn sent(mode: MergeQueue, fields: &[&str]) -> Edit {
            Edit::SetProjectFactory {
                project: pid(),
                factory: in_mode(mode),
                fields: fields.iter().map(|field| (*field).to_owned()).collect(),
                keeps: KeptFactory::default(),
            }
        }

        fn turned(mode: MergeQueue) -> Edit {
            sent(mode, &[ProjectFactory::MERGE_QUEUE])
        }

        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<(), Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(_) => Ok(()),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) | Verdict::Removes { .. } => panic!("asked for more"),
            }
        }

        #[test]
        fn a_queue_is_not_turned_on_while_a_listed_machine_is_below_merge_queue_since() {
            let name = base().machine_name(id(B));
            for mode in [MergeQueue::Press, MergeQueue::Auto] {
                for protocols in [&[(A, MERGE_QUEUE_SINCE), (B, BELOW)][..], &[]] {
                    let held = holding(MergeQueue::Off);
                    let refusal = judged(&held, &turned(mode), &facts(protocols)).unwrap_err();
                    assert_eq!(refusal.why, format!("Waits for {name} to update."));
                    assert_eq!(refusal.field, Some(field::MERGE_QUEUE));
                }
            }
        }

        #[test]
        fn a_queue_is_turned_on_once_every_listed_machine_speaks_merge_queue_since() {
            let all = facts(&[(B, MERGE_QUEUE_SINCE)]);
            for mode in [MergeQueue::Press, MergeQueue::Auto] {
                let held = holding(MergeQueue::Off);
                assert_eq!(judged(&held, &turned(mode), &all), Ok(()));
            }
        }

        #[test]
        fn what_turns_no_queue_on_is_saved_beside_an_older_machine() {
            let older = facts(&[(B, BELOW)]);
            let on = holding(MergeQueue::Auto);
            for edit in [
                turned(MergeQueue::Off),
                turned(MergeQueue::Auto),
                sent(MergeQueue::Off, &[]),
                sent(MergeQueue::Press, &[ProjectFactory::RELEASE_MANAGER]),
            ] {
                assert_eq!(judged(&on, &edit, &older), Ok(()), "{edit:?}");
            }
            let refused = judged(&on, &turned(MergeQueue::Press), &older);
            assert_eq!(refused.unwrap_err().field, Some(field::MERGE_QUEUE));
        }
    }

    mod relay_setting {
        use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
        use foundry_proto::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};

        use super::*;

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn relay(on: bool) -> Edit {
            Edit::SetHost {
                settings: HostSettings::Vims(VimsSettings {
                    relay: on,
                    ..VimsSettings::default()
                }),
            }
        }

        fn holding(on: bool) -> SharedSettings {
            let mut held = base();
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    relay: on,
                    ..VimsSettings::default()
                }),
            );
            held
        }

        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about relay"),
                Verdict::Removes { .. } => panic!("took an account out of disabled for relay"),
            }
        }

        #[test]
        fn relay_is_refused_on_while_a_listed_machine_is_below_relay_turns_since() {
            let behind = facts(&[(A, RELAY_TURNS_SINCE), (B, HOST_SESSIONS_SINCE)]);
            let refusal = judged(&holding(false), &relay(true), &behind).unwrap_err();
            assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
            assert!(
                refusal.why.contains(&format!(
                    "protocol {HOST_SESSIONS_SINCE}, below {RELAY_TURNS_SINCE}"
                )),
                "{refusal:?}"
            );
            assert_eq!(refusal.field, Some(field::RELAY));
            let unknown = facts(&[(A, RELAY_TURNS_SINCE)]);
            let refusal = judged(&holding(false), &relay(true), &unknown).unwrap_err();
            assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
            assert!(refusal.why.contains("not known"), "{refusal:?}");
            assert_eq!(refusal.field, Some(field::RELAY));
        }

        #[test]
        fn relay_turns_on_once_every_listed_machine_speaks_relay_turns_since() {
            let all = facts(&[(A, RELAY_TURNS_SINCE), (B, RELAY_TURNS_SINCE)]);
            assert_eq!(judged(&holding(false), &relay(true), &all), Ok(relay(true)));
        }

        #[test]
        fn a_relay_on_edit_is_not_sent_to_an_acting_machine_below_relay_turns_since() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), HOST_SESSIONS_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &relay(true), Default::default()),
                Some(HOST_SESSIONS_SINCE)
            );
            assert_eq!(
                coordinator.uncarried(id(B), &relay(false), Default::default()),
                None
            );
            lock(&coordinator.speaks).insert(id(B), RELAY_TURNS_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &relay(true), Default::default()),
                None
            );
        }

        #[test]
        fn a_relay_edit_refused_on_its_way_names_relay_and_the_protocol_it_needs() {
            let why =
                passed_on_refusal_of(&relay(true), id(B), HOST_SESSIONS_SINCE, Default::default());
            assert!(why.contains(&id(B).to_string()), "{why}");
            assert!(why.contains("relay"), "{why}");
            assert!(
                why.contains(&format!("protocol {HOST_SESSIONS_SINCE}")),
                "{why}"
            );
            assert!(
                why.contains(&format!("protocol {RELAY_TURNS_SINCE}")),
                "{why}"
            );
            let plain =
                passed_on_refusal_of(&relay(false), id(B), MIN_PROTOCOL, Default::default());
            assert_eq!(
                plain,
                passed_on_refusal(&SettingKey::Host(HostKind::Vims), id(B), MIN_PROTOCOL)
            );
        }

        #[test]
        fn a_forwarded_relay_edit_held_back_is_refused_naming_relay_and_its_field() {
            let (_dir, coordinator) = alone();
            let error = coordinator.held_back(
                &relay(true),
                id(B),
                HOST_SESSIONS_SINCE,
                true,
                Default::default(),
            );
            let CoordinatorError::Refused {
                reason,
                field: named,
            } = error
            else {
                panic!("{error:?}");
            };
            assert!(
                reason.contains(&format!("relay needs protocol {RELAY_TURNS_SINCE}")),
                "{reason}"
            );
            assert_eq!(named.as_deref(), Some(field::RELAY));
            let plain =
                coordinator.held_back(&relay(false), id(B), MIN_PROTOCOL, true, Default::default());
            let CoordinatorError::Refused {
                reason,
                field: named,
            } = plain
            else {
                panic!("{plain:?}");
            };
            assert!(
                reason.ends_with(&passed_on_refusal(
                    &SettingKey::Host(HostKind::Vims),
                    id(B),
                    MIN_PROTOCOL
                )),
                "{reason}"
            );
            assert_eq!(named, None);
        }

        #[test]
        fn this_machines_relay_edit_held_back_from_an_older_acting_coordinator_names_relay() {
            let (_dir, coordinator) = alone();
            let error = coordinator.held_back(
                &relay(true),
                id(B),
                HOST_SESSIONS_SINCE,
                false,
                Default::default(),
            );
            let CoordinatorError::Refused {
                reason,
                field: named,
            } = error
            else {
                panic!("{error:?}");
            };
            assert!(reason.contains(&id(B).to_string()), "{reason}");
            assert!(
                reason.contains(&format!("relay needs protocol {RELAY_TURNS_SINCE}")),
                "{reason}"
            );
            assert_eq!(named.as_deref(), Some(field::RELAY));
            let plain = coordinator.held_back(
                &relay(false),
                id(B),
                MIN_PROTOCOL,
                false,
                Default::default(),
            );
            assert!(
                matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
                "{plain:?}"
            );
            let behind_hosts =
                coordinator.held_back(&relay(true), id(B), MIN_PROTOCOL, false, Default::default());
            assert!(
                matches!(behind_hosts, CoordinatorError::Older { speaks, .. } if speaks == MIN_PROTOCOL),
                "{behind_hosts:?}"
            );
        }

        #[test]
        fn relay_off_or_left_as_it_is_holds_with_a_machine_behind() {
            let behind = facts(&[(A, RELAY_TURNS_SINCE), (B, HOST_SESSIONS_SINCE)]);
            assert!(judged(&holding(true), &relay(false), &behind).is_ok());
            assert!(judged(&holding(true), &relay(true), &behind).is_ok());
            assert!(judged(&holding(false), &relay(false), &behind).is_ok());
        }
    }

    mod pool_setting {
        use foundry_proto::factory::{FactorySettings, PoolMode};
        use foundry_proto::messages::POOL_SINCE;

        use super::*;

        fn with_pool(pool: PoolMode, max_runs: u32) -> Edit {
            Edit::SetFactory {
                settings: FactorySettings {
                    pool,
                    max_runs,
                    ..FactorySettings::default()
                },
            }
        }

        fn deferring() -> SharedSettings {
            numbered(&base(), &with_pool(PoolMode::DeferBulk, 3), id(A))
        }

        fn pool_of(settings: &SharedSettings) -> PoolMode {
            settings.factory.as_ref().unwrap().pool
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass the pool setting on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: the pool setting needs protocol {POOL_SINCE}"
            )
        }

        #[test]
        fn a_defer_bulk_edit_over_ignore_is_not_sent_to_an_acting_machine_below_pool_since() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), POOL_SINCE - 1);
            let held = PoolMode::Ignore;
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 3), held.into()),
                Some(POOL_SINCE - 1)
            );
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
                None
            );
            assert_eq!(
                coordinator.uncarried(id(B), &set_factory(5), held.into()),
                None
            );
            lock(&coordinator.speaks).insert(id(B), POOL_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 3), held.into()),
                None
            );
        }

        #[test]
        fn turning_the_pool_off_is_not_sent_to_an_acting_machine_below_pool_since_but_keeping_it_is()
         {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), POOL_SINCE - 1);
            let held = PoolMode::DeferBulk;
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
                Some(POOL_SINCE - 1)
            );
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 9), held.into()),
                None
            );
            lock(&coordinator.speaks).insert(id(B), POOL_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
                None
            );
        }

        #[test]
        fn an_edit_that_changes_the_pool_held_back_is_refused_with_the_older_peer_text_forwarded_or_own()
         {
            let (_dir, coordinator) = alone();
            for (edit, held) in [
                (with_pool(PoolMode::DeferBulk, 3), PoolMode::Ignore),
                (with_pool(PoolMode::Ignore, 3), PoolMode::DeferBulk),
            ] {
                for forwarded in [true, false] {
                    let error =
                        coordinator.held_back(&edit, id(B), POOL_SINCE - 1, forwarded, held.into());
                    let CoordinatorError::Refused { reason, field } = error else {
                        panic!("{error:?}");
                    };
                    assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
                    assert!(
                        reason.ends_with(&refusal_text(id(B), POOL_SINCE - 1)),
                        "{reason}"
                    );
                    assert_eq!(field, None);
                }
            }
        }

        #[test]
        fn an_edit_that_leaves_the_pool_as_it_is_is_held_back_by_nothing_the_pool_adds() {
            let (_dir, coordinator) = alone();
            for (edit, held) in [
                (with_pool(PoolMode::Ignore, 3), PoolMode::Ignore),
                (with_pool(PoolMode::DeferBulk, 9), PoolMode::DeferBulk),
            ] {
                let plain = coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, held.into());
                assert!(
                    matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
                    "{plain:?}"
                );
                assert_eq!(
                    passed_on_refusal_of(&edit, id(B), MIN_PROTOCOL, held.into()),
                    passed_on_refusal(&SettingKey::Factory, id(B), MIN_PROTOCOL)
                );
            }
        }

        #[test]
        fn a_copy_from_a_peer_below_pool_since_that_differs_only_by_the_pool_merges_to_the_held_copy()
         {
            let mut held = deferring();
            let by = id(A);
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp { seq: 2, by },
            );
            held.overwritten.insert(
                SettingKey::Factory,
                Overwritten {
                    kept: Some(SettingValue::Factory(FactorySettings {
                        pool: PoolMode::DeferBulk,
                        ..FactorySettings::default()
                    })),
                    lost: Some(SettingValue::Factory(FactorySettings {
                        pool: PoolMode::DeferBulk,
                        max_runs: 9,
                        ..FactorySettings::default()
                    })),
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
            let copy = held.for_protocol(POOL_SINCE - 1);
            assert_eq!(pool_of(&copy), PoolMode::Ignore);
            assert_ne!(copy, held);
            let out = with_copy(&held, POOL_SINCE - 1, copy);
            assert_eq!(pool_of(&out), PoolMode::DeferBulk);
            assert_eq!(out, held);
        }

        #[test]
        fn a_newer_factory_edit_numbered_by_a_peer_below_pool_since_keeps_the_held_pool() {
            let held = deferring();
            let older = numbered(&held.for_protocol(POOL_SINCE - 1), &set_factory(8), id(B));
            let out = with_copy(&held, POOL_SINCE - 1, older.clone());
            assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
            assert_eq!(pool_of(&out), PoolMode::DeferBulk);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            assert_eq!(out.seq, older.seq);
        }

        #[test]
        fn a_copy_from_a_peer_at_pool_since_may_turn_the_pool_back_to_ignore() {
            let held = deferring();
            let back = numbered(&held, &with_pool(PoolMode::Ignore, 3), id(B));
            let out = with_copy(&held, POOL_SINCE, back);
            assert_eq!(pool_of(&out), PoolMode::Ignore);
        }

        fn relayed_through_an_older_machine(from: PoolMode, to: PoolMode) -> [PoolMode; 2] {
            let common = numbered(&base(), &with_pool(from, 3), id(A));
            let at_a = numbered(&common, &with_pool(to, 3), id(A));
            let at_b = at_a.for_protocol(POOL_SINCE - 1);
            let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
            let at_c = with_copy(&at_c, POOL_SINCE, at_a.clone());
            let at_a = with_copy(&at_a, POOL_SINCE, at_c.clone());
            [pool_of(&at_a), pool_of(&at_c)]
        }

        #[test]
        fn a_pool_turned_on_reaches_a_machine_that_took_it_through_an_older_peer_first() {
            assert_eq!(
                relayed_through_an_older_machine(PoolMode::Ignore, PoolMode::DeferBulk),
                [PoolMode::DeferBulk; 2]
            );
        }

        #[test]
        fn a_pool_turned_off_reaches_a_machine_that_took_it_through_an_older_peer_first() {
            assert_eq!(
                relayed_through_an_older_machine(PoolMode::DeferBulk, PoolMode::Ignore),
                [PoolMode::Ignore; 2]
            );
        }

        #[test]
        fn a_max_runs_edit_numbered_by_an_older_acting_peer_leaves_both_machines_on_the_newer_pool()
        {
            let stale = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let current = numbered(&stale, &with_pool(PoolMode::DeferBulk, 3), id(A));
            let at_b = numbered(
                &current.for_protocol(POOL_SINCE - 1),
                &set_factory(8),
                id(B),
            );
            let at_c = with_copy(&stale, POOL_SINCE - 1, at_b.clone());
            let at_a = with_copy(&current, POOL_SINCE - 1, at_b);
            let a_takes_c = with_copy(&at_a, POOL_SINCE, at_c.clone());
            let c_takes_a = with_copy(&at_c, POOL_SINCE, at_a);
            for out in [a_takes_c, c_takes_a] {
                assert_eq!(pool_of(&out), PoolMode::DeferBulk);
                assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
            }
        }

        const C: u128 = 3;

        fn at_pool_since(held: &SharedSettings, copy: &SharedSettings) -> SharedSettings {
            with_copy(held, POOL_SINCE, copy.clone())
        }

        #[test]
        fn a_pool_turned_off_by_a_machine_whose_held_pool_is_stale_outranks_an_older_pool_stamp() {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
            let at_d = at_pool_since(&common, &at_a);
            let stale_c = numbered(&common, &set_project(7, "p"), id(C));
            let off = numbered(&stale_c, &with_pool(PoolMode::Ignore, 3), id(C));
            assert!(off.seq > at_a.seq);
            let c_takes_d = at_pool_since(&off, &at_d);
            let d_takes_c = at_pool_since(&at_d, &off);
            assert_eq!(pool_of(&c_takes_d), PoolMode::Ignore);
            assert_eq!(pool_of(&d_takes_c), PoolMode::Ignore);
        }

        fn overwritten_pools(out: &SharedSettings) -> (PoolMode, PoolMode) {
            let item = &out.overwritten[&SettingKey::Factory];
            let pool = |value: &Option<SettingValue>| match value {
                Some(SettingValue::Factory(factory)) => factory.pool,
                other => panic!("{other:?}"),
            };
            (pool(&item.kept), pool(&item.lost))
        }

        #[test]
        fn concurrent_factory_saves_at_one_seq_merge_to_one_whole_value_pool_included() {
            let common = numbered(&base(), &with_pool(PoolMode::DeferBulk, 3), id(A));
            for (off_by, on_by) in [(C, A), (A, C)] {
                let off = numbered(&common, &with_pool(PoolMode::Ignore, 3), id(off_by));
                let on = numbered(&common, &with_pool(PoolMode::DeferBulk, 5), id(on_by));
                assert_eq!(off.seq, on.seq);
                let (winner, loser) = if on.pool_stamp > off.pool_stamp {
                    (&on, &off)
                } else {
                    (&off, &on)
                };
                for out in [at_pool_since(&on, &off), at_pool_since(&off, &on)] {
                    assert_eq!(out.factory, winner.factory);
                    assert_eq!(overwritten_pools(&out), (pool_of(winner), pool_of(loser)));
                }
            }
        }

        #[test]
        fn a_lost_concurrent_pool_change_shows_as_overwritten_with_the_pool_its_person_chose() {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let on = numbered(&common, &with_pool(PoolMode::DeferBulk, 5), id(C));
            let off = numbered(&common, &with_pool(PoolMode::Ignore, 5), id(A));
            assert_eq!(on.seq, off.seq);
            let (winner, loser) = if on.pool_stamp > off.pool_stamp {
                (&on, &off)
            } else {
                (&off, &on)
            };
            assert_ne!(pool_of(winner), pool_of(loser));
            for out in [at_pool_since(&on, &off), at_pool_since(&off, &on)] {
                assert_eq!(pool_of(&out), pool_of(winner));
                assert_eq!(out.pool_stamp, winner.pool_stamp);
                assert_eq!(overwritten_pools(&out), (pool_of(winner), pool_of(loser)));
            }
        }

        fn older_numbered_and_pool_set(max_runs: u32) -> (SharedSettings, SharedSettings) {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(C));
            let at_older = numbered(&common.for_protocol(POOL_SINCE - 1), &set_factory(8), id(A));
            let at_b = with_copy(&common, POOL_SINCE - 1, at_older);
            let at_c = numbered(&common, &with_pool(PoolMode::DeferBulk, max_runs), id(C));
            assert!(
                at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
                    > at_c.stamps[&StampKey::Setting(SettingKey::Factory)]
            );
            assert!(at_c.pool_stamp > at_b.pool_stamp);
            (at_b, at_c)
        }

        #[test]
        fn an_overwritten_factory_keeps_the_pool_the_merge_holds_when_an_older_peer_numbered_the_value()
         {
            let (at_b, at_c) = older_numbered_and_pool_set(3);
            for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
                assert_eq!(pool_of(&out), PoolMode::DeferBulk);
                assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
                let item = &out.overwritten[&SettingKey::Factory];
                assert_eq!(item.kept, out.factory.clone().map(SettingValue::Factory));
                assert_eq!(
                    overwritten_pools(&out),
                    (PoolMode::DeferBulk, PoolMode::DeferBulk)
                );
            }
        }

        #[test]
        fn a_value_lost_only_by_a_pool_the_merge_keeps_records_no_overwritten_factory() {
            let (at_b, at_c) = older_numbered_and_pool_set(8);
            for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
                assert_eq!(out.factory, at_c.factory);
                assert!(
                    !out.overwritten.contains_key(&SettingKey::Factory),
                    "{:?}",
                    out.overwritten
                );
            }
        }

        #[test]
        fn an_equal_stamp_merge_differing_only_by_a_guessed_pool_records_no_overwritten_factory() {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
            let at_b = at_a.for_protocol(POOL_SINCE - 1);
            let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
            assert_ne!(at_c.factory, at_a.factory);
            for out in [at_pool_since(&at_c, &at_a), at_pool_since(&at_a, &at_c)] {
                assert!(
                    !out.overwritten.contains_key(&SettingKey::Factory),
                    "{:?}",
                    out.overwritten
                );
                assert_eq!(pool_of(&out), PoolMode::DeferBulk);
            }
        }

        fn older_numbered_and_later_pool_set(max_runs: u32) -> (SharedSettings, SharedSettings) {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(C));
            let at_older = numbered(&common.for_protocol(POOL_SINCE - 1), &set_factory(8), id(A));
            let at_b = with_copy(&common, POOL_SINCE - 1, at_older);
            let later = numbered(&common, &set_project(7, "p"), id(C));
            let at_c = numbered(&later, &with_pool(PoolMode::DeferBulk, max_runs), id(C));
            assert!(
                at_c.stamps[&StampKey::Setting(SettingKey::Factory)]
                    > at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
            );
            assert_eq!(pool_of(&at_b), PoolMode::Ignore);
            (at_b, at_c)
        }

        #[test]
        fn an_older_numbered_value_that_loses_only_by_its_guessed_pool_records_no_overwritten_factory()
         {
            let (at_b, at_c) = older_numbered_and_later_pool_set(8);
            for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
                assert_eq!(out.factory, at_c.factory);
                assert!(
                    !out.overwritten.contains_key(&SettingKey::Factory),
                    "{:?}",
                    out.overwritten
                );
            }
        }

        #[test]
        fn an_older_numbered_value_that_loses_names_the_merges_pool_and_not_its_guessed_one() {
            let (at_b, at_c) = older_numbered_and_later_pool_set(5);
            for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
                assert_eq!(out.factory, at_c.factory);
                let item = &out.overwritten[&SettingKey::Factory];
                assert_eq!(
                    item.lost_stamp,
                    at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
                );
                assert_eq!(
                    overwritten_pools(&out),
                    (PoolMode::DeferBulk, PoolMode::DeferBulk)
                );
            }
        }

        fn factory_item(kept_runs: u32, lost_runs: u32, lost_seq: u64) -> Overwritten {
            let factory = |max_runs| {
                Some(SettingValue::Factory(FactorySettings {
                    max_runs,
                    ..FactorySettings::default()
                }))
            };
            Overwritten {
                kept: factory(kept_runs),
                lost: factory(lost_runs),
                lost_stamp: Stamp {
                    seq: lost_seq,
                    by: id(B),
                },
            }
        }

        fn with_older_item(held: &SharedSettings, item: Overwritten) -> SharedSettings {
            let mut older = held.for_protocol(POOL_SINCE - 1);
            older.seq += 1;
            older.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp {
                    seq: older.seq,
                    by: id(B),
                },
            );
            older.overwritten.insert(SettingKey::Factory, item);
            older
        }

        #[test]
        fn an_overwritten_factory_an_older_peer_recorded_names_the_held_pool_on_both_sides() {
            let held = deferring();
            let older = with_older_item(&held, factory_item(3, 9, 1));
            let out = with_copy(&held, POOL_SINCE - 1, older);
            assert_eq!(
                overwritten_pools(&out),
                (PoolMode::DeferBulk, PoolMode::DeferBulk)
            );
        }

        #[test]
        fn an_older_peer_echoing_the_held_overwritten_factory_keeps_the_pool_its_person_lost() {
            let mut held = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp { seq: 1, by: id(A) },
            );
            let mut item = factory_item(3, 9, 1);
            if let Some(SettingValue::Factory(lost)) = &mut item.lost {
                lost.pool = PoolMode::DeferBulk;
            }
            held.overwritten.insert(SettingKey::Factory, item);
            let out = with_copy(&held, POOL_SINCE - 1, held.for_protocol(POOL_SINCE - 1));
            assert_eq!(
                overwritten_pools(&out),
                (PoolMode::Ignore, PoolMode::DeferBulk)
            );
            assert_eq!(out, held);
        }

        #[test]
        fn an_older_peers_overwritten_factory_takes_no_pool_from_another_conflict_the_machine_holds()
         {
            let mut held = deferring();
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp { seq: 1, by: id(A) },
            );
            let mut other = factory_item(3, 4, 1);
            for side in [&mut other.kept, &mut other.lost] {
                if let Some(SettingValue::Factory(factory)) = side {
                    factory.pool = PoolMode::Ignore;
                }
            }
            held.overwritten.insert(SettingKey::Factory, other);
            let older = with_older_item(&held, factory_item(3, 9, 2));
            let out = with_copy(&held, POOL_SINCE - 1, older);
            assert_eq!(out.overwritten[&SettingKey::Factory].lost_stamp.seq, 2);
            assert_eq!(
                overwritten_pools(&out),
                (PoolMode::DeferBulk, PoolMode::DeferBulk)
            );
        }

        #[test]
        fn a_numbered_set_factory_stamps_the_pool_whether_or_not_it_changes_it() {
            let held = deferring();
            for edit in [
                with_pool(PoolMode::DeferBulk, 9),
                with_pool(PoolMode::Ignore, 3),
            ] {
                let out = numbered(&held, &edit, id(C));
                assert_eq!(
                    out.pool_stamp,
                    Stamp {
                        seq: out.seq,
                        by: id(C)
                    }
                );
            }
        }

        #[test]
        fn a_numbered_edit_of_another_key_leaves_the_pool_stamp_as_it_was() {
            let held = deferring();
            let out = numbered(&held, &set_project(7, "p"), id(C));
            assert_ne!(out.seq, held.seq);
            assert_eq!(out.pool_stamp, held.pool_stamp);
        }

        #[test]
        fn a_merge_takes_the_larger_pool_stamp_and_the_pool_of_the_copy_that_held_it() {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let older = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
            let newer = numbered(&older, &with_pool(PoolMode::Ignore, 3), id(B));
            assert!(newer.pool_stamp > older.pool_stamp);
            assert_ne!(pool_of(&older), pool_of(&newer));
            for out in [merge(&older, &newer), merge(&newer, &older)] {
                assert_eq!(out.pool_stamp, newer.pool_stamp);
                assert_eq!(pool_of(&out), pool_of(&newer));
            }
        }

        #[test]
        fn a_newer_factory_stamp_from_a_peer_below_pool_since_leaves_the_held_pool_stamp() {
            let held = deferring();
            let older = numbered(&held.for_protocol(POOL_SINCE - 1), &set_factory(8), id(B));
            assert!(older.seq > held.seq);
            let out = with_copy(&held, POOL_SINCE - 1, older);
            assert_eq!(out.pool_stamp, held.pool_stamp);
            assert_eq!(pool_of(&out), PoolMode::DeferBulk);
        }

        #[test]
        fn a_third_machine_that_held_the_old_pool_and_meets_only_the_relaying_one_takes_the_new_pool_and_its_stamp()
         {
            let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
            let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
            let at_b = at_a.for_protocol(POOL_SINCE - 1);
            let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
            let at_c = at_pool_since(&at_c, &at_a);
            let at_d = at_pool_since(&common, &at_c);
            let c_takes_d = at_pool_since(&at_c, &at_d);
            for out in [at_d, c_takes_d] {
                assert_eq!(pool_of(&out), PoolMode::DeferBulk);
                assert_eq!(out.pool_stamp, at_a.pool_stamp);
            }
        }

        async fn taken_from(speaks: u16, edit: Edit) -> SharedSettings {
            let (_dir, coordinator) = alone();
            let peer = MachineId::random();
            lock(&coordinator.speaks).insert(peer, speaks);
            let mut held = coordinator.held().await.unwrap();
            held.seq = 5;
            held.factory = Some(FactorySettings {
                pool: PoolMode::DeferBulk,
                ..FactorySettings::default()
            });
            lock(&coordinator.store).apply_settings(held).unwrap();
            coordinator
                .edit_from(Some(peer), Instant::now(), EditId::random(), edit)
                .await
                .unwrap();
            coordinator.held().await.unwrap()
        }

        #[tokio::test]
        async fn a_factory_edit_taken_from_a_peer_below_pool_since_keeps_the_held_pool() {
            let out = taken_from(POOL_SINCE - 1, with_pool(PoolMode::Ignore, 7)).await;
            let factory = out.factory.unwrap();
            assert_eq!(factory.max_runs, 7);
            assert_eq!(factory.pool, PoolMode::DeferBulk);
        }

        #[tokio::test]
        async fn a_factory_edit_taken_from_a_peer_at_pool_since_sets_what_it_says() {
            let out = taken_from(POOL_SINCE, with_pool(PoolMode::Ignore, 7)).await;
            let factory = out.factory.unwrap();
            assert_eq!(factory.max_runs, 7);
            assert_eq!(factory.pool, PoolMode::Ignore);
        }
    }

    mod director_login_older {
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;

        use super::*;

        pub(super) const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;

        pub(super) fn portal() -> Project {
            project(7, "portal")
        }

        pub(super) fn factory(logins: &[&str], arbiter: &str, director: &str) -> ProjectFactory {
            ProjectFactory {
                on: !logins.is_empty(),
                logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                arbiter: arbiter.into(),
                director: director.into(),
                ..ProjectFactory::default()
            }
        }

        pub(super) fn edit_of(factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory,
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            }
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a project's Director login on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: the Director login needs protocol \
                 {DIRECTOR_SETTINGS_SINCE}"
            )
        }

        #[test]
        fn an_edit_naming_a_director_is_not_sent_to_an_acting_machine_below_director_settings_since()
         {
            let (_dir, coordinator) = alone();
            let held = Held::default();
            let naming = edit_of(factory(&["builder"], "", "boss"));
            let blank = edit_of(factory(&["builder"], "", ""));
            lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
            assert_eq!(
                coordinator.uncarried(id(B), &naming, held),
                Some(BEFORE_DIRECTOR)
            );
            assert_eq!(coordinator.uncarried(id(B), &blank, held), None);
            lock(&coordinator.speaks).insert(id(B), DIRECTOR_SETTINGS_SINCE);
            assert_eq!(coordinator.uncarried(id(B), &naming, held), None);
        }

        #[test]
        fn an_edit_naming_a_director_held_back_is_refused_with_the_older_peer_text_forwarded_or_own()
         {
            let (_dir, coordinator) = alone();
            let edit = edit_of(factory(&["builder"], "", "boss"));
            for forwarded in [true, false] {
                let error = coordinator.held_back(
                    &edit,
                    id(B),
                    BEFORE_DIRECTOR,
                    forwarded,
                    Held::default(),
                );
                let CoordinatorError::Refused { reason, field } = error else {
                    panic!("{error:?}");
                };
                assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
                assert!(
                    reason.ends_with(&refusal_text(id(B), BEFORE_DIRECTOR)),
                    "{reason}"
                );
                assert!(!reason.contains("boss"), "{reason}");
                assert_eq!(field, None);
            }
        }

        #[test]
        fn an_edit_with_no_director_is_held_back_by_nothing_the_director_adds() {
            let (_dir, coordinator) = alone();
            let edit = edit_of(factory(&["builder"], "", ""));
            let plain = coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, Held::default());
            assert!(
                matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
                "{plain:?}"
            );
            assert_eq!(
                passed_on_refusal_of(&edit, id(B), BEFORE_DIRECTOR, Held::default()),
                passed_on_refusal(
                    &SettingKey::ProjectFactory(portal().id),
                    id(B),
                    BEFORE_DIRECTOR
                )
            );
        }

        async fn taken_from(
            speaks: Option<u16>,
            held: ProjectFactory,
            sent: ProjectFactory,
        ) -> (Result<Stamp, CoordinatorError>, ProjectFactory) {
            let (_dir, coordinator) = alone_with(&[portal()]);
            coordinator
                .edit_from(None, Instant::now(), EditId::random(), edit_of(held))
                .await
                .unwrap();
            let peer = MachineId::random();
            if let Some(speaks) = speaks {
                lock(&coordinator.speaks).insert(peer, speaks);
            }
            let made = coordinator
                .edit_from(Some(peer), Instant::now(), EditId::random(), edit_of(sent))
                .await;
            let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
            (made, stored)
        }

        fn refused(made: Result<Stamp, CoordinatorError>) -> (String, Option<String>) {
            match made {
                Err(CoordinatorError::Conflict { reason, field, .. }) => (reason, field),
                other => panic!("not a rule refusal: {other:?}"),
            }
        }

        #[tokio::test]
        async fn a_factory_edit_taken_from_a_peer_below_director_settings_since_keeps_the_held_director()
         {
            let held = factory(&["builder"], "judge", "boss");
            let mut sent = factory(&["builder"], "judge", "");
            sent.paused = true;
            let (made, stored) = taken_from(Some(BEFORE_DIRECTOR), held, sent).await;
            made.unwrap();
            assert!(stored.paused);
            assert_eq!(stored.director, "boss");
        }

        #[tokio::test]
        async fn a_factory_edit_taken_from_a_peer_at_director_settings_since_or_of_no_known_protocol_sets_what_it_says()
         {
            for speaks in [Some(DIRECTOR_SETTINGS_SINCE), None] {
                let held = factory(&["builder"], "", "boss");
                let (made, stored) = taken_from(speaks, held, factory(&["builder"], "", "")).await;
                made.unwrap();
                assert_eq!(stored.director, "", "{speaks:?}");
            }
        }

        #[tokio::test]
        async fn a_kept_director_equal_to_one_of_the_edits_logins_in_any_case_is_refused_naming_director()
         {
            for logins in [&["builder", "BOSS"][..], &["Boss"][..]] {
                let held = factory(&["builder"], "", "boss");
                let (made, stored) =
                    taken_from(Some(BEFORE_DIRECTOR), held.clone(), factory(logins, "", "")).await;
                let (reason, field) = refused(made);
                assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
                assert!(
                    reason.contains(&DIRECTOR_SETTINGS_SINCE.to_string()),
                    "{reason}"
                );
                assert!(
                    reason.contains("one of the project's GitHub logins"),
                    "{reason}"
                );
                assert_eq!(stored, held);
            }
        }

        #[tokio::test]
        async fn a_kept_director_equal_to_the_default_login_the_edit_took_is_refused_naming_director()
         {
            let held = factory(&[], "", "coord-bot");
            let (made, stored) = taken_from(
                Some(BEFORE_DIRECTOR),
                held.clone(),
                factory(&["Coord-Bot"], "", ""),
            )
            .await;
            let (reason, field) = refused(made);
            assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
            assert_eq!(stored, held);
        }

        #[tokio::test]
        async fn a_kept_director_equal_to_the_edits_arbiter_in_any_case_is_kept() {
            let held = factory(&["builder"], "judge", "boss");
            let (made, stored) = taken_from(
                Some(BEFORE_DIRECTOR),
                held,
                factory(&["builder"], "Boss", ""),
            )
            .await;
            made.unwrap();
            assert_eq!(stored.director, "boss");
        }

        #[tokio::test]
        async fn a_factory_edit_from_a_peer_below_director_settings_since_with_no_director_held_goes_as_it_was_sent()
         {
            let sent = factory(&["boss"], "judge", "");
            let (made, stored) =
                taken_from(Some(BEFORE_DIRECTOR), factory(&[], "", ""), sent.clone()).await;
            made.unwrap();
            assert_eq!(stored, sent);
        }

        #[tokio::test]
        async fn numbering_an_edit_from_a_machine_below_director_settings_since_keeps_the_director_held_then()
         {
            let (_dir, coordinator) = alone_with(&[portal()]);
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(factory(&["builder"], "", "newboss")),
                )
                .await
                .unwrap();
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
            let stale = edit_of(factory(&["builder"], "", "oldboss"));
            coordinator
                .number_with(Some(EditId::random()), Some(older), &stale, &mut None)
                .await
                .map_err(|_| "not numbered")
                .unwrap();
            let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
            assert_eq!(stored.director, "newboss");
        }

        #[tokio::test]
        async fn numbering_an_edit_from_a_machine_below_director_settings_since_refuses_a_clash_with_the_director_held_then()
         {
            let (_dir, coordinator) = alone_with(&[portal()]);
            let held = factory(&["builder"], "", "newboss");
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(held.clone()),
                )
                .await
                .unwrap();
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
            let stale = edit_of(factory(&["NewBoss"], "", "oldboss"));
            let numbered = coordinator
                .number_with(Some(EditId::random()), Some(older), &stale, &mut None)
                .await;
            let Err(Unnumbered::Breaks(refusal)) = numbered else {
                panic!("not refused by a rule");
            };
            assert_eq!(refusal.field, Some(field::DIRECTOR), "{}", refusal.why);
            let stored = coordinator.held().await.unwrap().project_factory[&portal().id].clone();
            assert_eq!(stored, held);
        }

        pub(super) async fn acting_peer(
            speaks: u16,
        ) -> (tempfile::TempDir, Arc<Coordinator>, MachineId, Conn) {
            let (dir, coordinator) = alone();
            let acting = MachineId::random();
            lock(&coordinator.store)
                .apply_settings(SharedSettings {
                    seq: 1,
                    projects: vec![portal()],
                    priority: vec![acting, coordinator.me],
                    project_factory: BTreeMap::from([(
                        portal().id,
                        factory(&["builder"], "", "boss"),
                    )]),
                    ..SharedSettings::default()
                })
                .unwrap();
            lock(&coordinator.speaks).insert(acting, speaks);
            let (here, there) = Conn::pair();
            let peers = coordinator.peers.clone();
            tokio::spawn(async move { peers.accept(here).await });
            for message in [
                foundry_proto::messages::PeerMessage::Hello {
                    protocol: speaks,
                    machine: acting,
                    versions: BTreeMap::new(),
                    factory_versions: BTreeMap::new(),
                    newer_kinds: None,
                },
                foundry_proto::messages::PeerMessage::Records {
                    protocol: speaks,
                    records: Vec::new(),
                },
            ] {
                there
                    .send
                    .send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let until = Instant::now() + Duration::from_secs(5);
            while !coordinator.peers.online().contains(&acting) {
                assert!(
                    Instant::now() < until,
                    "the acting machine is never heard from"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            (dir, coordinator, acting, there)
        }

        pub(super) fn sent_edits(there: &mut Conn) -> Vec<Edit> {
            let mut edits = Vec::new();
            while let Ok(text) = there.recv.try_recv() {
                if let Ok(foundry_proto::messages::PeerMessage::Edit { edit, .. }) =
                    serde_json::from_str(&text)
                {
                    edits.push(edit);
                }
            }
            edits
        }

        #[tokio::test]
        async fn a_save_naming_a_director_while_a_machine_below_director_settings_since_acts_is_refused_and_never_sent()
         {
            for forwarded in [false, true] {
                let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_DIRECTOR).await;
                let from = forwarded.then(MachineId::random);
                if let Some(from) = from {
                    lock(&coordinator.speaks).insert(from, DIRECTOR_SETTINGS_SINCE);
                }
                let made = coordinator
                    .edit_from(
                        from,
                        Instant::now(),
                        EditId::random(),
                        edit_of(factory(&["builder"], "", "newboss")),
                    )
                    .await;
                let Err(CoordinatorError::Refused { reason, field }) = made else {
                    panic!("{forwarded}: {made:?}");
                };
                assert!(
                    reason.ends_with(&refusal_text(acting, BEFORE_DIRECTOR)),
                    "{reason}"
                );
                assert_eq!(field, None);
                assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
            }
        }

        #[tokio::test]
        async fn a_clash_with_the_kept_director_while_another_machine_acts_is_refused_and_never_sent()
         {
            let (_dir, coordinator, _acting, mut there) =
                acting_peer(DIRECTOR_SETTINGS_SINCE).await;
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
            let made = coordinator
                .edit_from(
                    Some(older),
                    Instant::now(),
                    EditId::random(),
                    edit_of(factory(&["BOSS"], "", "")),
                )
                .await;
            let (reason, field) = refused(made);
            assert_eq!(field.as_deref(), Some(field::DIRECTOR), "{reason}");
            assert!(sent_edits(&mut there).is_empty());
        }

        #[tokio::test]
        async fn a_clash_with_the_kept_director_of_an_id_sent_on_before_is_not_refused_here() {
            let (_dir, coordinator, acting, mut there) = acting_peer(DIRECTOR_SETTINGS_SINCE).await;
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
            let id = EditId::random();
            {
                let mut known = coordinator.known();
                let known = known.entry(id).or_default();
                known.sent_to.insert(acting);
                known.ended = Some(Instant::now());
            }
            let made = coordinator
                .edit_from(
                    Some(older),
                    Instant::now() - KEEP_FORWARDED,
                    id,
                    edit_of(factory(&["BOSS"], "", "")),
                )
                .await;
            assert!(
                matches!(made, Err(CoordinatorError::Unsettled { from, .. }) if from == older),
                "{made:?}"
            );
            assert!(sent_edits(&mut there).is_empty());
        }

        #[tokio::test]
        async fn an_edit_from_a_machine_below_director_settings_since_goes_on_with_the_director_kept()
         {
            let (_dir, coordinator, _acting, mut there) =
                acting_peer(DIRECTOR_SETTINGS_SINCE).await;
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_DIRECTOR);
            let mut sent = factory(&["builder"], "", "");
            sent.paused = true;
            let running = Arc::clone(&coordinator);
            let task = tokio::spawn(async move {
                running
                    .edit_from(Some(older), Instant::now(), EditId::random(), edit_of(sent))
                    .await
            });
            let until = Instant::now() + Duration::from_secs(5);
            let edit = loop {
                if let Some(edit) = sent_edits(&mut there).pop() {
                    break edit;
                }
                assert!(Instant::now() < until, "the edit was never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            task.abort();
            let Edit::SetProjectFactory { factory, .. } = edit else {
                panic!("{edit:?}");
            };
            assert!(factory.paused);
            assert_eq!(factory.director, "boss");
        }
    }

    mod director_login_kept {
        use foundry_proto::factory::{PoolMode, ProjectFactory};
        use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;

        use super::director_login_older::{
            BEFORE_DIRECTOR, acting_peer, edit_of, factory, portal, sent_edits,
        };
        use super::*;

        fn directed() -> SharedSettings {
            numbered(&base(), &edit_of(factory(&["builder"], "", "boss")), id(A))
        }

        fn without_director(value: &mut ProjectFactory) {
            value.director.clear();
        }

        fn as_older(settings: &SharedSettings) -> SharedSettings {
            let mut copy = settings.for_protocol(BEFORE_DIRECTOR);
            copy.project_factory.values_mut().for_each(without_director);
            for item in copy.overwritten.values_mut() {
                for value in [&mut item.kept, &mut item.lost].into_iter().flatten() {
                    if let SettingValue::ProjectFactory(value) = value {
                        without_director(value);
                    }
                }
            }
            copy
        }

        fn from_older(held: &SharedSettings, copy: SharedSettings) -> SharedSettings {
            let speaks =
                BTreeMap::from([(id(A), DIRECTOR_SETTINGS_SINCE), (id(B), BEFORE_DIRECTOR)]);
            with_copy_among(held, BEFORE_DIRECTOR, copy, &speaks).0
        }

        fn director_of(settings: &SharedSettings) -> &str {
            &settings.project_factory[&portal().id].director
        }

        fn paused(director: &str) -> ProjectFactory {
            let mut paused = factory(&["builder"], "", director);
            paused.paused = true;
            paused
        }

        fn off(director: &str) -> ProjectFactory {
            let mut off = factory(&["builder"], "", director);
            off.on = false;
            off
        }

        #[test]
        fn a_newer_factory_edit_numbered_by_a_peer_below_director_settings_since_keeps_the_held_director()
         {
            let held = directed();
            let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
            assert_eq!(director_of(&older), "");
            let out = from_older(&held, older.clone());
            assert!(out.project_factory[&portal().id].paused);
            assert_eq!(director_of(&out), "boss");
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            assert_eq!(out.seq, older.seq);
        }

        #[test]
        fn a_factory_edit_numbered_by_a_peer_at_director_settings_since_sets_the_director_it_says()
        {
            let held = directed();
            for director in ["", "newboss"] {
                let newer = numbered(&held, &edit_of(paused(director)), id(B));
                let out = with_copy(&held, DIRECTOR_SETTINGS_SINCE, newer);
                assert_eq!(director_of(&out), director);
            }
        }

        #[test]
        fn a_project_factory_a_copy_below_director_settings_since_removes_stays_removed() {
            let held = directed();
            let key = StampKey::Setting(SettingKey::ProjectFactory(portal().id));
            let mut older = as_older(&held);
            older.seq = held.seq + 1;
            older.project_factory.remove(&portal().id);
            older.stamps.insert(
                key,
                Stamp {
                    seq: older.seq,
                    by: id(B),
                },
            );
            older.seen.insert(id(B), older.seq);
            older.factory_seen.insert(id(B), older.seq);
            let out = with_copy(&held, BEFORE_DIRECTOR, older);
            assert!(!out.project_factory.contains_key(&portal().id));
        }

        #[test]
        fn a_copy_from_a_peer_below_director_settings_since_that_differs_only_by_directors_merges_to_the_held_copy()
         {
            let mut held = directed();
            let by = id(A);
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::ProjectFactory(portal().id)),
                Stamp { seq: 2, by },
            );
            held.overwritten.insert(
                SettingKey::ProjectFactory(portal().id),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(factory(
                        &["builder"],
                        "",
                        "boss",
                    ))),
                    lost: Some(SettingValue::ProjectFactory(paused("oldboss"))),
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
            let copy = as_older(&held);
            assert_ne!(copy, held);
            let out = with_copy(&held, BEFORE_DIRECTOR, copy);
            assert_eq!(out, held);
        }

        #[test]
        fn each_side_of_a_project_factory_item_a_peer_below_director_settings_since_recorded_takes_the_held_director()
         {
            let held = directed();
            let key = SettingKey::ProjectFactory(portal().id);
            let mut older = as_older(&held);
            older.seq = held.seq + 1;
            older.stamps.insert(
                StampKey::Overwritten(key.clone()),
                Stamp {
                    seq: older.seq,
                    by: id(B),
                },
            );
            older.overwritten.insert(
                key.clone(),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(paused(""))),
                    lost: Some(SettingValue::ProjectFactory(off(""))),
                    lost_stamp: Stamp {
                        seq: older.seq,
                        by: id(B),
                    },
                },
            );
            older.seen.insert(id(B), older.seq);
            older.factory_seen.insert(id(B), older.seq);
            let out = from_older(&held, older);
            let item = &out.overwritten[&key];
            for side in [&item.kept, &item.lost] {
                let Some(SettingValue::ProjectFactory(side)) = side else {
                    panic!("{item:?}");
                };
                assert_eq!(side.director, "boss");
            }
        }

        #[test]
        fn a_kept_director_reaches_a_newer_machine_through_another_newer_one_that_took_the_older_copy()
         {
            let held = directed();
            let older = numbered(&as_older(&held), &edit_of(off("")), id(B));
            let at_c = from_older(&held, older);
            let at_a = with_copy(&held, DIRECTOR_SETTINGS_SINCE, at_c.clone());
            for out in [at_a, at_c] {
                assert!(!out.project_factory[&portal().id].on);
                assert_eq!(director_of(&out), "boss");
            }
        }

        #[test]
        fn a_director_a_newer_machine_numbered_that_reaches_a_lagging_machine_through_an_older_peer_is_not_replaced_by_its_staler_one()
         {
            let stale = directed();
            let at_a = numbered(&stale, &edit_of(factory(&["builder"], "", "amy")), id(A));
            let at_c = with_copy(&stale, BEFORE_DIRECTOR, as_older(&at_a));
            assert_eq!(director_of(&at_c), "boss");
            assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
            let c_takes_a = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_a.clone());
            let a_takes_c = with_copy(&at_a, DIRECTOR_SETTINGS_SINCE, at_c);
            for out in [c_takes_a, a_takes_c] {
                assert_eq!(director_of(&out), "amy");
            }
        }

        #[test]
        fn an_item_whose_lost_side_a_newer_machine_numbered_unseen_here_is_refused_with_the_copys_factory_settings()
         {
            let held = directed();
            let key = SettingKey::ProjectFactory(portal().id);
            let lost_stamp = Stamp {
                seq: held.seq + 1,
                by: id(A),
            };
            let mut older = as_older(&held);
            older.seq = held.seq + 2;
            older.stamps.insert(
                StampKey::Overwritten(key.clone()),
                Stamp {
                    seq: older.seq,
                    by: id(B),
                },
            );
            older.overwritten.insert(
                key.clone(),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(paused(""))),
                    lost: Some(SettingValue::ProjectFactory(off(""))),
                    lost_stamp,
                },
            );
            for seen in [&mut older.seen, &mut older.factory_seen] {
                seen.insert(id(B), older.seq);
            }
            for listed in [false, true] {
                if listed {
                    older.seen.insert(id(A), lost_stamp.seq);
                    older.factory_seen.insert(id(A), lost_stamp.seq);
                }
                let out = from_older(&held, older.clone());
                assert!(!out.overwritten.contains_key(&key), "{:?}", out.overwritten);
                assert_eq!(out.project_factory, held.project_factory);
            }
            older.overwritten.get_mut(&key).unwrap().lost_stamp = Stamp {
                seq: held.seq,
                by: id(A),
            };
            older.seen.insert(id(A), held.seq);
            older.factory_seen.insert(id(A), held.seq);
            let out = from_older(&held, older);
            let item = &out.overwritten[&key];
            for side in [&item.kept, &item.lost] {
                let Some(SettingValue::ProjectFactory(side)) = side else {
                    panic!("{item:?}");
                };
                assert_eq!(side.director, "boss");
            }
        }

        fn factory_stamp(settings: &SharedSettings) -> Stamp {
            settings.stamps[&StampKey::Setting(SettingKey::ProjectFactory(portal().id))]
        }

        #[test]
        fn a_lagging_machine_refuses_an_older_peers_factory_settings_that_carry_a_newer_machines_unseen_director_change()
         {
            let stale = directed();
            let at_a = numbered(&stale, &edit_of(factory(&["builder"], "", "amy")), id(A));
            let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
            let at_c = from_older(&stale, at_b.clone());
            assert_eq!(director_of(&at_c), "boss");
            assert!(!at_c.project_factory[&portal().id].paused);
            assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
            let at_d = from_older(&at_a, at_b.clone());
            assert_eq!(director_of(&at_d), "amy");
            assert_eq!(factory_stamp(&at_d), factory_stamp(&at_b));
            let c_takes_d = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_d.clone());
            let d_takes_c = with_copy(&at_d, DIRECTOR_SETTINGS_SINCE, at_c);
            for out in [c_takes_d, d_takes_c] {
                assert!(out.project_factory[&portal().id].paused);
                assert_eq!(director_of(&out), "amy");
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn a_same_stamp_tie_between_director_logins_is_broken_as_every_build_breaks_it() {
            let set = directed();
            let mut empty = set.clone();
            empty
                .project_factory
                .get_mut(&portal().id)
                .unwrap()
                .director
                .clear();
            let text = |settings: &SharedSettings| {
                serde_json::to_string(&Some(SettingValue::ProjectFactory(
                    settings.project_factory[&portal().id].clone(),
                )))
                .unwrap()
            };
            let winner = if text(&empty) > text(&set) {
                ""
            } else {
                "boss"
            };
            for out in [merge(&set, &empty), merge(&empty, &set)] {
                assert_eq!(director_of(&out), winner);
            }
        }

        #[tokio::test]
        async fn the_coordinator_keeps_the_held_director_when_an_older_peer_sends_a_newer_save_it_numbered()
         {
            let (_dir, coordinator) = alone();
            let held = directed();
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let copy = numbered(&as_older(&held), &edit_of(paused("")), id(B));
            coordinator
                .take_settings(id(B), BEFORE_DIRECTOR, copy.clone())
                .await
                .unwrap();
            let out = coordinator.held().await.unwrap();
            assert!(out.project_factory[&portal().id].paused);
            assert_eq!(director_of(&out), "boss");
            assert_eq!(factory_stamp(&out), factory_stamp(&copy));
        }

        #[tokio::test]
        async fn an_older_peers_copy_of_a_save_numbered_by_a_machine_of_unknown_protocol_is_refused_until_it_is_known()
         {
            const C: u128 = 3;
            let (_dir, coordinator) = alone();
            let held = directed();
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let copy = numbered(&as_older(&held), &edit_of(paused("")), id(B));
            coordinator
                .take_settings(id(C), BEFORE_DIRECTOR, copy.clone())
                .await
                .unwrap();
            let out = coordinator.held().await.unwrap();
            assert_eq!(out.project_factory, held.project_factory);
            assert_eq!(factory_stamp(&out), factory_stamp(&held));
            coordinator
                .take_settings(id(B), BEFORE_DIRECTOR, copy.clone())
                .await
                .unwrap();
            let out = coordinator.held().await.unwrap();
            assert!(out.project_factory[&portal().id].paused);
            assert_eq!(director_of(&out), "boss");
            assert_eq!(factory_stamp(&out), factory_stamp(&copy));
        }

        fn other() -> ProjectId {
            project(8, "other").id
        }

        fn refused_from_older(
            held: &SharedSettings,
            copy: SharedSettings,
        ) -> (SharedSettings, BTreeSet<SettingKey>) {
            let speaks =
                BTreeMap::from([(id(A), DIRECTOR_SETTINGS_SINCE), (id(B), BEFORE_DIRECTOR)]);
            with_copy_among(held, BEFORE_DIRECTOR, copy, &speaks)
        }

        #[test]
        fn an_older_peers_copy_carrying_an_unseen_newer_change_is_refused_only_for_the_projects_it_may_have_touched_and_its_overall_factory_settings_are_taken()
         {
            let stale = directed();
            let (_, refused) = refused_from_older(
                &stale,
                numbered(&as_older(&stale), &edit_of(paused("")), id(B)),
            );
            assert!(refused.is_empty(), "{refused:?}");
            let at_a = numbered(
                &stale,
                &Edit::SetProjectFactory {
                    project: other(),
                    factory: factory(&["builder"], "", "amy"),
                    fields: Vec::new(),
                    keeps: KeptFactory::default(),
                },
                id(A),
            );
            let at_b = numbered(
                &as_older(&at_a),
                &Edit::SetFactory {
                    settings: factory_settings(7),
                },
                id(B),
            );
            let at_b = numbered(&at_b, &edit_of(paused("")), id(B));
            let (at_c, refused) = refused_from_older(&stale, at_b.clone());
            assert_eq!(
                refused,
                BTreeSet::from([
                    SettingKey::ProjectFactory(portal().id),
                    SettingKey::ProjectFactory(other()),
                ])
            );
            assert_eq!(at_c.factory, at_b.factory);
            assert_eq!(at_c.project_factory, stale.project_factory);
            assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
            let (again, refused_again) = refused_from_older(&at_c, at_b);
            assert_eq!(refused_again, refused);
            assert_eq!(again.project_factory, stale.project_factory);
            assert_eq!(again.factory, at_c.factory);
        }

        #[test]
        fn overall_factory_settings_a_newer_machine_changed_unseen_here_are_refused_with_the_projects_an_older_peer_saved_after()
         {
            let stale = directed();
            let at_a = numbered(
                &stale,
                &Edit::SetFactory {
                    settings: factory_settings(7),
                },
                id(A),
            );
            let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
            let (at_c, refused) = refused_from_older(&stale, at_b);
            assert_eq!(
                refused,
                BTreeSet::from([SettingKey::Factory, SettingKey::ProjectFactory(portal().id)])
            );
            assert_eq!(at_c.factory, stale.factory);
            assert_eq!(at_c.project_factory, stale.project_factory);
        }

        fn director_side(side: &Option<SettingValue>) -> &ProjectFactory {
            let Some(SettingValue::ProjectFactory(side)) = side else {
                panic!("{side:?}");
            };
            side
        }

        #[test]
        fn a_kept_director_login_an_upgraded_older_machine_clears_is_reported_as_overwritten_on_every_machine()
         {
            let held = directed();
            let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
            let at_c = from_older(&held, older.clone());
            assert_eq!(director_of(&at_c), "boss");
            let c_takes_b = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, older.clone());
            let b_takes_c = with_copy(&older, DIRECTOR_SETTINGS_SINCE, at_c);
            for out in [c_takes_b, b_takes_c] {
                assert!(out.project_factory[&portal().id].paused);
                assert_eq!(director_of(&out), "");
                let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
                assert_eq!(director_side(&item.kept).director, "");
                assert_eq!(director_side(&item.lost).director, "boss");
                assert!(director_side(&item.lost).paused);
                assert_eq!(item.lost_stamp, factory_stamp(&older));
            }
        }

        #[test]
        fn a_kept_director_login_saved_again_here_is_still_cleared_and_reported_once_an_older_machine_that_took_the_save_is_upgraded()
         {
            let held = directed();
            let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
            let at_c = from_older(&held, older.clone());
            let mut renamed = paused("boss");
            renamed.logins = vec!["builder".to_owned(), "ops".to_owned()];
            let at_c = numbered(&at_c, &edit_of(renamed), id(A));
            assert_eq!(director_of(&at_c), "boss");
            let at_b = as_older(&merge(&older, &as_older(&at_c)));
            assert_eq!(factory_stamp(&at_b), factory_stamp(&at_c));
            let c_takes_b = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_b.clone());
            let b_takes_c = with_copy(&at_b, DIRECTOR_SETTINGS_SINCE, at_c.clone());
            for out in [c_takes_b, b_takes_c] {
                assert_eq!(director_of(&out), "");
                let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
                assert_eq!(director_side(&item.lost).director, "boss");
                assert_eq!(item.lost_stamp, factory_stamp(&at_c));
            }
        }

        #[test]
        fn a_same_stamp_tie_that_keeps_a_set_director_login_or_keeps_the_same_one_records_nothing()
        {
            let held = directed();
            let mut named = held.clone();
            named
                .project_factory
                .get_mut(&portal().id)
                .unwrap()
                .director = "zzz".to_owned();
            for (a, b) in [(&held, &held), (&held, &named), (&named, &held)] {
                assert!(merge(a, b).overwritten.is_empty());
            }
        }

        #[test]
        fn a_later_save_that_clears_the_director_login_records_nothing() {
            let held = directed();
            let cleared = numbered(&held, &edit_of(factory(&["builder"], "", "")), id(A));
            for (a, b) in [(&held, &cleared), (&cleared, &held)] {
                let out = merge(a, b);
                assert_eq!(director_of(&out), "");
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn a_refused_older_save_is_not_claimed_as_seen_so_a_later_save_here_that_overwrites_it_is_reported()
         {
            const C: u128 = 3;
            let stale = directed();
            let at_a = numbered(
                &stale,
                &Edit::SetProjectFactory {
                    project: other(),
                    factory: factory(&["builder"], "", "amy"),
                    fields: Vec::new(),
                    keeps: KeptFactory::default(),
                },
                id(A),
            );
            let at_b = numbered(&as_older(&at_a), &edit_of(off("")), id(B));
            let refused_off = factory_stamp(&at_b);
            let at_b = numbered(
                &at_b,
                &Edit::SetFactory {
                    settings: factory_settings(7),
                },
                id(B),
            );
            let (at_c, refused) = refused_from_older(&stale, at_b.clone());
            assert!(
                refused.contains(&SettingKey::ProjectFactory(portal().id)),
                "{refused:?}"
            );
            assert_eq!(at_c.project_factory, stale.project_factory);
            assert!(
                family_seen(&at_c, Family::Factory)
                    .get(&id(B))
                    .is_none_or(|seq| *seq < refused_off.seq),
                "{:?}",
                family_seen(&at_c, Family::Factory)
            );
            let at_c = numbered(&at_c, &edit_of(paused("boss")), id(C));
            let at_d = from_older(&at_a, at_b);
            assert!(!at_d.project_factory[&portal().id].on);
            let c_takes_d = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_d.clone());
            let d_takes_c = with_copy(&at_d, DIRECTOR_SETTINGS_SINCE, at_c);
            for out in [c_takes_d, d_takes_c] {
                assert!(out.project_factory[&portal().id].paused);
                let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
                assert!(!director_side(&item.lost).on, "{item:?}");
                assert_eq!(item.lost_stamp, refused_off);
            }
        }

        #[test]
        fn a_refused_overall_factory_change_keeps_the_held_pool_and_its_stamp() {
            let pooled = |pool: PoolMode| Edit::SetFactory {
                settings: foundry_proto::factory::FactorySettings {
                    pool,
                    ..factory_settings(3)
                },
            };
            let stale = numbered(&directed(), &pooled(PoolMode::Ignore), id(A));
            let at_a = numbered(&stale, &pooled(PoolMode::DeferBulk), id(A));
            assert_ne!(at_a.pool_stamp, stale.pool_stamp);
            let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
            assert_eq!(at_b.pool_stamp, at_a.pool_stamp);
            let (at_c, refused) = refused_from_older(&stale, at_b);
            assert!(refused.contains(&SettingKey::Factory), "{refused:?}");
            assert_eq!(at_c.pool_stamp, stale.pool_stamp);
            assert_eq!(at_c.factory, stale.factory);
            assert_eq!(
                at_c.factory.as_ref().map(|factory| factory.pool),
                Some(PoolMode::Ignore)
            );
        }

        #[test]
        fn keeping_the_factory_family_keeps_the_held_factory_its_pool_stamp_and_every_project_as_held()
         {
            let pooled = |pool: PoolMode| Edit::SetFactory {
                settings: foundry_proto::factory::FactorySettings {
                    pool,
                    ..factory_settings(3)
                },
            };
            let held = numbered(&directed(), &pooled(PoolMode::Ignore), id(A));
            let mut copy = numbered(&held, &pooled(PoolMode::DeferBulk), id(A));
            copy = numbered(
                &copy,
                &Edit::SetProjectFactory {
                    project: other(),
                    factory: factory(&["builder"], "", "amy"),
                    fields: Vec::new(),
                    keeps: KeptFactory::default(),
                },
                id(B),
            );
            copy.project_factory.remove(&portal().id);
            assert_ne!(copy.pool_stamp, held.pool_stamp);
            keep_family(&held, &mut copy, Family::Factory);
            assert_eq!(copy.factory, held.factory);
            assert_eq!(copy.pool_stamp, held.pool_stamp);
            assert_eq!(copy.project_factory, held.project_factory);
        }

        #[test]
        fn only_an_edit_that_changes_the_held_director_is_not_sent_to_an_acting_machine_below_director_settings_since()
         {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
            let held = directed();
            let ask = |factory: ProjectFactory| {
                let edit = edit_of(factory);
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
            };
            assert_eq!(ask(paused("boss")), None);
            assert_eq!(ask(off("boss")), None);
            assert_eq!(ask(paused("newboss")), Some(BEFORE_DIRECTOR));
            assert_eq!(ask(paused("")), Some(BEFORE_DIRECTOR));
            lock(&coordinator.speaks).insert(id(B), DIRECTOR_SETTINGS_SINCE);
            assert_eq!(ask(paused("newboss")), None);
        }

        #[test]
        fn the_held_director_of_another_project_does_not_count_as_kept() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
            let held = directed();
            let edit = Edit::SetProjectFactory {
                project: project(8, "other").id,
                factory: paused("boss"),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            };
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                Some(BEFORE_DIRECTOR)
            );
        }

        #[test]
        fn a_save_that_keeps_the_held_director_held_back_by_an_older_acting_machine_is_the_plain_older_refusal()
         {
            let (_dir, coordinator) = alone();
            let held = directed();
            let edit = edit_of(paused("boss"));
            let plain =
                coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, Held::of(&held, &edit));
            assert!(
                matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
                "{plain:?}"
            );
            assert_eq!(
                passed_on_refusal_of(&edit, id(B), BEFORE_DIRECTOR, Held::of(&held, &edit)),
                passed_on_refusal(
                    &SettingKey::ProjectFactory(portal().id),
                    id(B),
                    BEFORE_DIRECTOR
                )
            );
        }

        #[tokio::test]
        async fn a_save_that_keeps_the_director_while_a_machine_below_director_settings_since_acts_is_sent_on()
         {
            for (forwarded, sent) in [(false, paused("boss")), (true, off("boss"))] {
                let (_dir, coordinator, _acting, mut there) = acting_peer(BEFORE_DIRECTOR).await;
                let from = forwarded.then(MachineId::random);
                if let Some(from) = from {
                    lock(&coordinator.speaks).insert(from, DIRECTOR_SETTINGS_SINCE);
                }
                let running = Arc::clone(&coordinator);
                let edit = edit_of(sent.clone());
                let task = tokio::spawn(async move {
                    running
                        .edit_from(from, Instant::now(), EditId::random(), edit)
                        .await
                });
                let until = Instant::now() + Duration::from_secs(5);
                let edit = loop {
                    if let Some(edit) = sent_edits(&mut there).pop() {
                        break edit;
                    }
                    assert!(
                        !task.is_finished(),
                        "{forwarded}: the save ended unsent: {:?}",
                        task.await
                    );
                    assert!(Instant::now() < until, "{forwarded}: never sent on");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                };
                task.abort();
                let kept = Edit::SetProjectFactory {
                    project: portal().id,
                    factory: sent,
                    fields: Vec::new(),
                    keeps: KeptFactory {
                        machines: forwarded,
                        model: forwarded,
                        effort: forwarded,
                        follows: if forwarded {
                            Follows::ALL
                        } else {
                            Follows::default()
                        },
                        ..KeptFactory::default()
                    },
                };
                assert_eq!(edit, kept, "{forwarded}");
            }
        }
    }

    mod allowed_machines {
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::messages::{ALLOWED_MACHINES_SINCE, DIRECTOR_SETTINGS_SINCE};

        use super::director_login_older::{BEFORE_DIRECTOR, acting_peer, factory, portal};
        use super::*;

        const BEFORE_ALLOWED: u16 = ALLOWED_MACHINES_SINCE - 1;

        fn limited(machines: &[u128]) -> ProjectFactory {
            ProjectFactory {
                machines: machines.iter().map(|machine| id(*machine)).collect(),
                ..factory(&["builder"], "", "boss")
            }
        }

        fn paused(machines: &[u128]) -> ProjectFactory {
            ProjectFactory {
                paused: true,
                ..limited(machines)
            }
        }

        fn edit_of(factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory,
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            }
        }

        fn held() -> SharedSettings {
            numbered(&base(), &edit_of(limited(&[A])), id(A))
        }

        fn without_list(settings: &SharedSettings) -> SharedSettings {
            let mut copy = settings.for_protocol(BEFORE_ALLOWED);
            for factory in copy.project_factory.values_mut() {
                factory.machines.clear();
            }
            copy
        }

        fn machines_of(settings: &SharedSettings) -> BTreeSet<MachineId> {
            settings.project_factory[&portal().id].machines.clone()
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a project's allowed machines on to {acting}, the acting \
                 coordinator, which speaks protocol {speaks}: the allowed machines need \
                 protocol {ALLOWED_MACHINES_SINCE}"
            )
        }

        #[test]
        fn only_an_edit_that_changes_the_held_list_is_not_sent_to_an_acting_machine_too_old_for_it()
        {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_ALLOWED);
            let held = held();
            let ask = |factory: ProjectFactory| {
                let edit = edit_of(factory);
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
            };
            assert_eq!(ask(paused(&[A])), None);
            assert_eq!(ask(limited(&[B])), Some(BEFORE_ALLOWED));
            assert_eq!(ask(limited(&[])), Some(BEFORE_ALLOWED));
            lock(&coordinator.speaks).insert(id(B), ALLOWED_MACHINES_SINCE);
            assert_eq!(ask(limited(&[B])), None);
        }

        #[tokio::test]
        async fn a_save_of_the_list_while_an_older_machine_acts_is_refused_and_says_what_it_needs()
        {
            for forwarded in [false, true] {
                let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_ALLOWED).await;
                let from = forwarded.then(MachineId::random);
                if let Some(from) = from {
                    lock(&coordinator.speaks).insert(from, ALLOWED_MACHINES_SINCE);
                }
                let made = coordinator
                    .edit_from(
                        from,
                        Instant::now(),
                        EditId::random(),
                        edit_of(limited(&[A])),
                    )
                    .await;
                let Err(CoordinatorError::Refused { reason, field }) = made else {
                    panic!("{forwarded}: {made:?}");
                };
                assert!(
                    reason.ends_with(&refusal_text(acting, BEFORE_ALLOWED)),
                    "{reason}"
                );
                assert_eq!(field, None);
                assert!(
                    super::director_login_older::sent_edits(&mut there).is_empty(),
                    "{forwarded}"
                );
            }
        }

        async fn taken_from(speaks: Option<u16>, sent: ProjectFactory) -> ProjectFactory {
            let (_dir, coordinator) = alone_with(&[portal()]);
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(limited(&[A])),
                )
                .await
                .unwrap();
            let peer = MachineId::random();
            if let Some(speaks) = speaks {
                lock(&coordinator.speaks).insert(peer, speaks);
            }
            coordinator
                .edit_from(Some(peer), Instant::now(), EditId::random(), edit_of(sent))
                .await
                .unwrap();
            coordinator.held().await.unwrap().project_factory[&portal().id].clone()
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_keeps_the_held_list_and_a_newer_ones_sets_it() {
            for speaks in [BEFORE_ALLOWED, BEFORE_DIRECTOR] {
                let stored = taken_from(Some(speaks), paused(&[])).await;
                assert_eq!(stored, paused(&[A]), "{speaks}");
            }
            for speaks in [Some(ALLOWED_MACHINES_SINCE), None] {
                let stored = taken_from(speaks, paused(&[])).await;
                assert_eq!(stored, paused(&[]), "{speaks:?}");
            }
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_goes_on_to_the_acting_one_with_the_held_list() {
            let (_dir, coordinator, _acting, mut there) = acting_peer(ALLOWED_MACHINES_SINCE).await;
            {
                let mut store = lock(&coordinator.store);
                let mut settings = store.settings().unwrap();
                settings.project_factory.insert(portal().id, limited(&[A]));
                settings.seq += 1;
                store.apply_settings(settings).unwrap();
            }
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_ALLOWED);
            let running = Arc::clone(&coordinator);
            let task = tokio::spawn(async move {
                running
                    .edit_from(
                        Some(older),
                        Instant::now(),
                        EditId::random(),
                        edit_of(paused(&[])),
                    )
                    .await
            });
            let until = Instant::now() + Duration::from_secs(5);
            let edit = loop {
                if let Some(edit) = super::director_login_older::sent_edits(&mut there).pop() {
                    break edit;
                }
                assert!(Instant::now() < until, "the edit was never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            task.abort();
            let kept = Edit::SetProjectFactory {
                project: portal().id,
                factory: paused(&[A]),
                fields: Vec::new(),
                keeps: KeptFactory {
                    machines: true,
                    model: true,
                    effort: true,
                    follows: Follows::ALL,
                    ..KeptFactory::default()
                },
            };
            assert_eq!(edit, kept);
        }

        #[test]
        fn a_copy_an_older_machine_numbered_keeps_the_held_list_and_takes_the_rest() {
            let held = held();
            let older = numbered(&without_list(&held), &edit_of(paused(&[])), id(B));
            let speaks = BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_ALLOWED)]);
            let (out, refused) = with_copy_among(&held, BEFORE_ALLOWED, older.clone(), &speaks);
            assert_eq!(out.project_factory[&portal().id], paused(&[A]));
            assert_eq!(out.seq, older.seq);
            assert!(refused.is_empty(), "{refused:?}");
            let newer = numbered(&held, &edit_of(paused(&[])), id(B));
            let out = with_copy(&held, ALLOWED_MACHINES_SINCE, newer);
            assert_eq!(out.project_factory[&portal().id], paused(&[]));
        }

        #[test]
        fn a_copy_from_a_machine_older_than_the_director_setting_too_keeps_both() {
            let held = held();
            let mut sent = without_list(&held);
            for factory in sent.project_factory.values_mut() {
                factory.director.clear();
            }
            let mut change = paused(&[]);
            change.director.clear();
            let older = numbered(&sent, &edit_of(change), id(B));
            let speaks =
                BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_DIRECTOR)]);
            let (out, _) = with_copy_among(&held, BEFORE_DIRECTOR, older, &speaks);
            assert_eq!(out.project_factory[&portal().id], paused(&[A]));
        }

        #[test]
        fn a_director_a_machine_too_old_for_the_list_sets_is_taken() {
            let held = held();
            let mut change = limited(&[]);
            change.director = "newboss".into();
            let older = numbered(&without_list(&held), &edit_of(change), id(B));
            let speaks = BTreeMap::from([
                (id(A), ALLOWED_MACHINES_SINCE),
                (id(B), DIRECTOR_SETTINGS_SINCE),
            ]);
            let (out, _) = with_copy_among(&held, DIRECTOR_SETTINGS_SINCE, older, &speaks);
            assert_eq!(out.project_factory[&portal().id].director, "newboss");
            assert_eq!(machines_of(&out), [id(A)].into());
        }

        #[test]
        fn a_list_a_newer_machine_numbered_is_not_lost_when_an_older_one_passes_the_copy_on() {
            let stale = held();
            let at_a = numbered(&stale, &edit_of(limited(&[B])), id(A));
            let (at_c, refused) = with_copy_among(
                &stale,
                BEFORE_ALLOWED,
                without_list(&at_a),
                &BTreeMap::new(),
            );
            assert_eq!(machines_of(&at_c), [id(A)].into());
            assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
            for out in [
                with_copy(&at_c, ALLOWED_MACHINES_SINCE, at_a.clone()),
                with_copy(&at_a, ALLOWED_MACHINES_SINCE, at_c),
            ] {
                assert_eq!(machines_of(&out), [id(B)].into());
            }
        }

        #[test]
        fn a_list_named_for_a_project_not_held_here_is_not_read_as_any_machine_from_an_older_copy()
        {
            let at_a = held();
            let (out, refused) = with_copy_among(
                &base(),
                BEFORE_ALLOWED,
                without_list(&at_a),
                &BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE)]),
            );
            assert!(!out.project_factory.contains_key(&portal().id));
            assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
        }

        #[test]
        fn a_list_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
            let at_a = held();
            let (lost, refused) = with_copy_among(
                &base(),
                BEFORE_ALLOWED,
                without_list(&at_a),
                &BTreeMap::new(),
            );
            assert!(refused.is_empty(), "{refused:?}");
            assert_eq!(machines_of(&lost), BTreeSet::new());
            for out in [
                with_copy(&lost, ALLOWED_MACHINES_SINCE, at_a.clone()),
                with_copy(&at_a, ALLOWED_MACHINES_SINCE, lost.clone()),
            ] {
                assert_eq!(machines_of(&out), [id(A)].into());
            }
            let cleared = numbered(&at_a, &edit_of(limited(&[])), id(A));
            for out in [
                with_copy(&cleared, ALLOWED_MACHINES_SINCE, at_a.clone()),
                with_copy(&at_a, ALLOWED_MACHINES_SINCE, cleared.clone()),
            ] {
                assert_eq!(machines_of(&out), BTreeSet::new());
            }
        }

        #[test]
        fn each_side_of_an_overwritten_item_from_an_older_machine_takes_the_held_list() {
            let held = held();
            let key = SettingKey::ProjectFactory(portal().id);
            let mut older = without_list(&held);
            older.seq = held.seq + 1;
            let stamp = Stamp {
                seq: older.seq,
                by: id(B),
            };
            older
                .stamps
                .insert(StampKey::Overwritten(key.clone()), stamp);
            older.overwritten.insert(
                key.clone(),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(paused(&[]))),
                    lost: Some(SettingValue::ProjectFactory(limited(&[]))),
                    lost_stamp: stamp,
                },
            );
            older.seen.insert(id(B), older.seq);
            older.factory_seen.insert(id(B), older.seq);
            let speaks = BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_ALLOWED)]);
            let (out, _) = with_copy_among(&held, BEFORE_ALLOWED, older, &speaks);
            let item = &out.overwritten[&key];
            assert_eq!(item.kept, Some(SettingValue::ProjectFactory(paused(&[A]))));
            assert_eq!(item.lost, Some(SettingValue::ProjectFactory(limited(&[A]))));
        }

        #[test]
        fn removing_the_last_allowed_machine_leaves_it_in_the_list() {
            let out = numbered(&held(), &Edit::RemoveMachine { id: id(A) }, id(B));
            assert_eq!(machines_of(&out), [id(A)].into());
        }
    }

    mod project_model {
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::messages::{ALLOWED_MACHINES_SINCE, PROJECT_MODEL_SINCE};

        use super::director_login_older::{acting_peer, factory, portal, sent_edits};
        use super::*;

        const BEFORE_MODEL: u16 = PROJECT_MODEL_SINCE - 1;

        fn on(model: &str, effort: &str) -> ProjectFactory {
            ProjectFactory {
                model: model.into(),
                effort: effort.into(),
                ..factory(&["builder"], "", "boss")
            }
        }

        fn paused(model: &str, effort: &str) -> ProjectFactory {
            ProjectFactory {
                paused: true,
                ..on(model, effort)
            }
        }

        fn edit_of(factory: ProjectFactory) -> Edit {
            keeping(KeptFactory::default(), factory)
        }

        fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory,
                fields: Vec::new(),
                keeps,
            }
        }

        fn held() -> SharedSettings {
            numbered(&base(), &edit_of(on("sonnet", "low")), id(A))
        }

        fn without_model(settings: &SharedSettings) -> SharedSettings {
            let mut copy = settings.for_protocol(BEFORE_MODEL);
            for factory in copy.project_factory.values_mut() {
                factory.model.clear();
                factory.effort.clear();
            }
            copy
        }

        fn model_of(settings: &SharedSettings) -> (String, String) {
            let factory = &settings.project_factory[&portal().id];
            (factory.model.clone(), factory.effort.clone())
        }

        fn pair(model: &str, effort: &str) -> (String, String) {
            (model.to_owned(), effort.to_owned())
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a project's model and effort on to {acting}, the acting \
                 coordinator, which speaks protocol {speaks}: a project's model and effort need \
                 protocol {PROJECT_MODEL_SINCE}"
            )
        }

        #[test]
        fn only_an_edit_that_changes_the_held_model_or_effort_is_not_sent_to_an_acting_machine_too_old_for_it()
         {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_MODEL);
            let held = held();
            let ask = |factory: ProjectFactory| {
                let edit = edit_of(factory);
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
            };
            assert_eq!(ask(paused("sonnet", "low")), None);
            assert_eq!(ask(on("opus", "low")), Some(BEFORE_MODEL));
            assert_eq!(ask(on("sonnet", "max")), Some(BEFORE_MODEL));
            assert_eq!(ask(on("", "")), Some(BEFORE_MODEL));
            lock(&coordinator.speaks).insert(id(B), PROJECT_MODEL_SINCE);
            assert_eq!(ask(on("opus", "max")), None);
        }

        #[tokio::test]
        async fn a_save_of_a_model_or_effort_while_an_older_machine_acts_is_refused_and_says_what_it_needs()
         {
            for (forwarded, sent) in [(false, on("sonnet", "")), (true, on("", "low"))] {
                let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_MODEL).await;
                let from = forwarded.then(MachineId::random);
                if let Some(from) = from {
                    lock(&coordinator.speaks).insert(from, PROJECT_MODEL_SINCE);
                }
                let made = coordinator
                    .edit_from(from, Instant::now(), EditId::random(), edit_of(sent))
                    .await;
                let Err(CoordinatorError::Refused { reason, field }) = made else {
                    panic!("{forwarded}: {made:?}");
                };
                assert!(
                    reason.ends_with(&refusal_text(acting, BEFORE_MODEL)),
                    "{reason}"
                );
                assert_eq!(field, None);
                assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
            }
        }

        async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
            let (_dir, coordinator) = alone_with(&[portal()]);
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(on("sonnet", "low")),
                )
                .await
                .unwrap();
            let peer = MachineId::random();
            if let Some(speaks) = speaks {
                lock(&coordinator.speaks).insert(peer, speaks);
            }
            coordinator
                .edit_from(Some(peer), Instant::now(), EditId::random(), sent)
                .await
                .unwrap();
            coordinator.held().await.unwrap().project_factory[&portal().id].clone()
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_keeps_the_held_model_and_effort_and_a_newer_ones_sets_them()
         {
            for speaks in [BEFORE_MODEL, ALLOWED_MACHINES_SINCE] {
                let stored = taken_from(Some(speaks), edit_of(paused("", ""))).await;
                assert_eq!(stored, paused("sonnet", "low"), "{speaks}");
            }
            for speaks in [Some(PROJECT_MODEL_SINCE), None] {
                let stored = taken_from(speaks, edit_of(paused("", ""))).await;
                assert_eq!(stored, paused("", ""), "{speaks:?}");
            }
        }

        #[tokio::test]
        async fn an_edit_that_leaves_out_the_model_or_the_effort_keeps_the_held_one_on_its_own() {
            let nothing = KeptFactory::default();
            for (keeps, stored) in [
                (
                    KeptFactory {
                        model: true,
                        ..nothing
                    },
                    paused("sonnet", "max"),
                ),
                (
                    KeptFactory {
                        effort: true,
                        ..nothing
                    },
                    paused("opus", "low"),
                ),
                (
                    KeptFactory {
                        model: true,
                        effort: true,
                        ..nothing
                    },
                    paused("sonnet", "low"),
                ),
            ] {
                let sent = keeping(keeps, paused("opus", "max"));
                let stored_now = taken_from(Some(PROJECT_MODEL_SINCE), sent).await;
                assert_eq!(stored_now, stored, "{keeps:?}");
            }
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_goes_on_to_the_acting_one_with_the_held_model_and_effort()
         {
            let (_dir, coordinator, _acting, mut there) = acting_peer(PROJECT_MODEL_SINCE).await;
            {
                let mut store = lock(&coordinator.store);
                let mut settings = store.settings().unwrap();
                settings
                    .project_factory
                    .insert(portal().id, on("sonnet", "low"));
                settings.seq += 1;
                store.apply_settings(settings).unwrap();
            }
            let older = MachineId::random();
            lock(&coordinator.speaks).insert(older, BEFORE_MODEL);
            let running = Arc::clone(&coordinator);
            let task = tokio::spawn(async move {
                running
                    .edit_from(
                        Some(older),
                        Instant::now(),
                        EditId::random(),
                        edit_of(paused("", "")),
                    )
                    .await
            });
            let until = Instant::now() + Duration::from_secs(5);
            let edit = loop {
                if let Some(edit) = sent_edits(&mut there).pop() {
                    break edit;
                }
                assert!(Instant::now() < until, "the edit was never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            task.abort();
            let kept = keeping(
                KeptFactory {
                    model: true,
                    effort: true,
                    follows: Follows::ALL,
                    ..KeptFactory::default()
                },
                paused("sonnet", "low"),
            );
            assert_eq!(edit, kept);
        }

        #[test]
        fn a_copy_an_older_machine_numbered_keeps_the_held_model_and_effort_and_takes_the_rest() {
            let held = held();
            let older = numbered(&without_model(&held), &edit_of(paused("", "")), id(B));
            let speaks = BTreeMap::from([(id(A), PROJECT_MODEL_SINCE), (id(B), BEFORE_MODEL)]);
            let (out, refused) = with_copy_among(&held, BEFORE_MODEL, older.clone(), &speaks);
            assert_eq!(out.project_factory[&portal().id], paused("sonnet", "low"));
            assert_eq!(out.seq, older.seq);
            assert!(refused.is_empty(), "{refused:?}");
            let newer = numbered(&held, &edit_of(paused("", "")), id(B));
            let out = with_copy(&held, PROJECT_MODEL_SINCE, newer);
            assert_eq!(out.project_factory[&portal().id], paused("", ""));
        }

        #[test]
        fn a_model_a_newer_machine_numbered_is_not_lost_when_an_older_one_passes_the_copy_on() {
            let stale = held();
            let at_a = numbered(&stale, &edit_of(on("opus", "max")), id(A));
            let (at_c, refused) =
                with_copy_among(&stale, BEFORE_MODEL, without_model(&at_a), &BTreeMap::new());
            assert_eq!(model_of(&at_c), pair("sonnet", "low"));
            assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
            for out in [
                with_copy(&at_c, PROJECT_MODEL_SINCE, at_a.clone()),
                with_copy(&at_a, PROJECT_MODEL_SINCE, at_c),
            ] {
                assert_eq!(model_of(&out), pair("opus", "max"));
            }
        }

        #[test]
        fn a_model_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
            let at_a = held();
            let (lost, refused) = with_copy_among(
                &base(),
                BEFORE_MODEL,
                without_model(&at_a),
                &BTreeMap::new(),
            );
            assert!(refused.is_empty(), "{refused:?}");
            assert_eq!(model_of(&lost), pair("", ""));
            for out in [
                with_copy(&lost, PROJECT_DEFAULTS_SINCE, at_a.clone()),
                with_copy(&at_a, PROJECT_DEFAULTS_SINCE, lost.clone()),
            ] {
                assert_eq!(model_of(&out), pair("sonnet", "low"));
            }
            let cleared = numbered(&at_a, &edit_of(on("", "")), id(A));
            for out in [
                with_copy(&cleared, PROJECT_DEFAULTS_SINCE, at_a.clone()),
                with_copy(&at_a, PROJECT_DEFAULTS_SINCE, cleared.clone()),
            ] {
                assert_eq!(model_of(&out), pair("", ""));
            }
        }

        #[test]
        fn each_side_of_an_overwritten_item_from_an_older_machine_takes_the_held_model_and_effort()
        {
            let held = held();
            let key = SettingKey::ProjectFactory(portal().id);
            let mut older = without_model(&held);
            older.seq = held.seq + 1;
            let stamp = Stamp {
                seq: older.seq,
                by: id(B),
            };
            older
                .stamps
                .insert(StampKey::Overwritten(key.clone()), stamp);
            older.overwritten.insert(
                key.clone(),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(paused("", ""))),
                    lost: Some(SettingValue::ProjectFactory(on("", ""))),
                    lost_stamp: stamp,
                },
            );
            older.seen.insert(id(B), older.seq);
            older.factory_seen.insert(id(B), older.seq);
            let speaks = BTreeMap::from([(id(A), PROJECT_MODEL_SINCE), (id(B), BEFORE_MODEL)]);
            let (out, _) = with_copy_among(&held, BEFORE_MODEL, older, &speaks);
            let item = &out.overwritten[&key];
            assert_eq!(
                item.kept,
                Some(SettingValue::ProjectFactory(paused("sonnet", "low")))
            );
            assert_eq!(
                item.lost,
                Some(SettingValue::ProjectFactory(on("sonnet", "low")))
            );
        }
    }

    mod project_defaults {
        use foundry_proto::factory::{
            FactorySettings, Follows, PoolMode, Priority, ProjectDefaults, ProjectFactory,
        };
        use foundry_proto::messages::PROJECT_DEFAULTS_SINCE;

        use super::director_login_older::{acting_peer, portal, sent_edits};
        use super::*;

        const BEFORE_DEFAULTS: u16 = PROJECT_DEFAULTS_SINCE - 1;

        fn on_github(n: u128, name: &str) -> Project {
            Project {
                repo: format!("https://github.com/rawphp/{name}"),
                ..project(n, name)
            }
        }

        fn defaults(login: &str, on: bool, priority: Priority) -> ProjectDefaults {
            ProjectDefaults {
                login: login.into(),
                on,
                priority,
            }
        }

        fn set_defaults(defaults: ProjectDefaults) -> Edit {
            Edit::SetFactory {
                settings: FactorySettings {
                    project_defaults: Some(defaults),
                    ..FactorySettings::default()
                },
            }
        }

        fn factory(
            logins: &[&str],
            on: bool,
            priority: Priority,
            follows: Follows,
        ) -> ProjectFactory {
            ProjectFactory {
                on,
                logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                priority,
                follows,
                ..ProjectFactory::default()
            }
        }

        fn edit_of(project: &Project, factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: project.id,
                factory,
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            }
        }

        fn factory_of(settings: &SharedSettings, project: &Project) -> ProjectFactory {
            settings.project_factory[&project.id].clone()
        }

        fn followers_hold_their_defaults(settings: &SharedSettings) {
            let Some(defaults) = defaults_of(settings) else {
                return;
            };
            for (project, factory) in &settings.project_factory {
                assert_eq!(
                    factory.clone().followed(defaults),
                    *factory,
                    "{project} under {defaults:?}"
                );
            }
        }

        fn held_with(
            projects: &[(Project, ProjectFactory)],
            set: ProjectDefaults,
        ) -> SharedSettings {
            let mut held = base();
            for (project, _) in projects {
                held = numbered(
                    &held,
                    &Edit::SetProject {
                        project: project.clone(),
                    },
                    id(A),
                );
            }
            held = numbered(&held, &set_defaults(set), id(A));
            for (project, factory) in projects {
                held = numbered(&held, &edit_of(project, factory.clone()), id(A));
            }
            held
        }

        fn seeded_with(projects: &[Project]) -> (tempfile::TempDir, Arc<Coordinator>) {
            let (dir, coordinator) = alone_with(projects);
            {
                let mut store = lock(&coordinator.store);
                let held = store.settings().unwrap();
                store
                    .apply_settings(merge::seeded(&held, coordinator.me))
                    .unwrap();
            }
            (dir, coordinator)
        }

        fn priority_only() -> Follows {
            Follows {
                priority: true,
                ..Follows::default()
            }
        }

        #[test]
        fn a_default_change_sets_every_follower_and_leaves_one_that_overrides_with_the_same_value()
        {
            let (p, q) = (on_github(7, "p"), on_github(8, "q"));
            let held = held_with(
                &[
                    (
                        p.clone(),
                        factory(&["bot"], true, Priority::High, Follows::ALL),
                    ),
                    (
                        q.clone(),
                        factory(&["bot"], true, Priority::High, Follows::default()),
                    ),
                ],
                defaults("bot", true, Priority::High),
            );
            let next = numbered(
                &held,
                &set_defaults(defaults("new-bot", true, Priority::Low)),
                id(A),
            );
            assert_eq!(
                factory_of(&next, &p),
                factory(&["new-bot"], true, Priority::Low, Follows::ALL)
            );
            assert_eq!(
                factory_of(&next, &q),
                factory(&["bot"], true, Priority::High, Follows::default())
            );
            let at = next.stamps[&StampKey::Setting(SettingKey::ProjectFactory(p.id))];
            assert_eq!(
                at,
                Stamp {
                    seq: next.seq,
                    by: id(A)
                }
            );
            assert_eq!(next.factory_seen.get(&id(A)), Some(&next.seq));
            followers_hold_their_defaults(&next);
        }

        #[test]
        fn an_override_that_equals_a_changed_default_follows_it_and_one_on_an_unchanged_default_stays()
         {
            let (p, q) = (on_github(7, "p"), on_github(8, "q"));
            let held = held_with(
                &[
                    (
                        p.clone(),
                        factory(&["bot"], true, Priority::Low, Follows::default()),
                    ),
                    (
                        q.clone(),
                        factory(&["bot"], true, Priority::High, Follows::default()),
                    ),
                ],
                defaults("bot", true, Priority::High),
            );
            let next = numbered(
                &held,
                &set_defaults(defaults("bot", true, Priority::Low)),
                id(A),
            );
            assert_eq!(
                factory_of(&next, &p),
                factory(
                    &["bot"],
                    true,
                    Priority::Low,
                    Follows {
                        login: false,
                        on: false,
                        priority: true
                    }
                )
            );
            assert_eq!(
                factory_of(&next, &q),
                factory(&["bot"], true, Priority::High, Follows::default())
            );
            followers_hold_their_defaults(&next);
        }

        #[test]
        fn a_follower_of_a_disabled_default_is_paused_and_keeps_its_switch() {
            let p = on_github(7, "p");
            let follows = Follows {
                on: true,
                ..Follows::default()
            };
            let held = held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], true, Priority::Normal, follows),
                )],
                defaults("bot", true, Priority::Normal),
            );
            let next = numbered(
                &held,
                &set_defaults(defaults("bot", false, Priority::Normal)),
                id(A),
            );
            let stored = factory_of(&next, &p);
            assert!(stored.on && stored.paused, "{stored:?}");
        }

        #[test]
        fn seeding_reads_the_most_used_login_the_majority_switch_and_normal() {
            let projects = [
                on_github(1, "a"),
                on_github(2, "b"),
                on_github(3, "c"),
                on_github(4, "d"),
            ];
            let mut held = base();
            held.projects = projects.to_vec();
            let mut put = |n: usize, factory: ProjectFactory| {
                held.project_factory.insert(projects[n].id, factory);
            };
            put(
                0,
                factory(&["bot-b"], true, Priority::Normal, Follows::default()),
            );
            put(
                1,
                factory(&["bot-a"], true, Priority::High, Follows::default()),
            );
            put(
                2,
                factory(
                    &["Bot-A", "second"],
                    true,
                    Priority::Normal,
                    Follows::default(),
                ),
            );
            assert_eq!(
                seeded_defaults(&held),
                defaults("bot-a", true, Priority::Normal)
            );

            held.project_factory.remove(&projects[2].id);
            assert_eq!(
                seeded_defaults(&held).login,
                "bot-b",
                "a tie goes to the first project"
            );
            assert!(
                seeded_defaults(&held).on,
                "two of four disabled is no majority"
            );
            held.project_factory
                .get_mut(&projects[1].id)
                .unwrap()
                .paused = true;
            assert_eq!(
                seeded_defaults(&held),
                defaults("bot-b", false, Priority::Normal)
            );
            held.project_factory.clear();
            assert_eq!(
                seeded_defaults(&held),
                defaults("", false, Priority::Normal)
            );

            put_all(
                &mut held,
                &projects,
                [
                    factory(
                        &["one", "two", "TWO"],
                        true,
                        Priority::Normal,
                        Follows::default(),
                    ),
                    factory(&["one"], true, Priority::Normal, Follows::default()),
                    factory(
                        &["two", "three"],
                        true,
                        Priority::Normal,
                        Follows::default(),
                    ),
                    ProjectFactory {
                        paused: true,
                        ..factory(
                            &["three", "three"],
                            true,
                            Priority::Normal,
                            Follows::default(),
                        )
                    },
                ],
            );
            assert_eq!(
                seeded_defaults(&held).login,
                "one",
                "one and two tie; one is listed first"
            );
            held.project_factory
                .get_mut(&projects[1].id)
                .unwrap()
                .paused = true;
            assert_eq!(
                seeded_defaults(&held).login,
                "two",
                "a paused project counts no login"
            );
        }

        fn put_all(
            held: &mut SharedSettings,
            projects: &[Project],
            factories: [ProjectFactory; 4],
        ) {
            for (project, factory) in projects.iter().zip(factories) {
                held.project_factory.insert(project.id, factory);
            }
        }

        #[test]
        fn seeding_makes_each_project_follow_the_settings_that_equal_the_defaults() {
            let (a, b, c) = (on_github(1, "a"), on_github(2, "b"), on_github(3, "c"));
            let mut held = base();
            held.projects = vec![a.clone(), b.clone(), c.clone()];
            held.project_factory.insert(
                a.id,
                factory(&["bot"], true, Priority::Normal, Follows::default()),
            );
            held.project_factory.insert(
                b.id,
                factory(&["other"], true, Priority::High, Follows::default()),
            );
            let seeded = seeded_defaults(&held);
            let next = numbered(&held, &set_defaults(seeded.clone()), id(A));
            assert_eq!(factory_of(&next, &a).follows, Follows::ALL);
            assert_eq!(
                factory_of(&next, &b).follows,
                Follows {
                    on: true,
                    ..Follows::default()
                }
            );
            let fresh = factory_of(&next, &c);
            assert_eq!(
                fresh.follows,
                Follows {
                    login: true,
                    on: false,
                    priority: true
                }
            );
            assert_eq!(fresh.logins, vec!["bot".to_owned()]);
            assert_eq!(factory_of(&next, &b).logins, vec!["other".to_owned()]);
            followers_hold_their_defaults(&next);
        }

        #[tokio::test]
        async fn seeding_changes_no_value_of_a_project_whose_flags_were_set_before_it() {
            let projects = [on_github(1, "a"), on_github(2, "b"), on_github(3, "c")];
            let (_dir, coordinator) = alone_with(&projects);
            let mine = factory(&["ops"], true, Priority::High, Follows::ALL);
            let bot = factory(&["bot"], true, Priority::Normal, Follows::default());
            for (project, sent) in projects.iter().zip([mine.clone(), bot.clone(), bot]) {
                coordinator
                    .edit_from(
                        None,
                        Instant::now(),
                        EditId::random(),
                        edit_of(project, sent),
                    )
                    .await
                    .unwrap();
            }
            assert!(coordinator.keep_project_defaults().await.unwrap());
            let held = coordinator.held().await.unwrap();
            assert_eq!(
                defaults_of(&held),
                Some(&defaults("bot", true, Priority::Normal))
            );
            let follows = Follows {
                on: true,
                ..Follows::default()
            };
            assert_eq!(
                factory_of(&held, &projects[0]),
                ProjectFactory { follows, ..mine }
            );
        }

        #[tokio::test]
        async fn a_project_with_a_stand_in_login_keeps_both_when_its_first_becomes_the_default() {
            let two = factory(&["bot", "ops"], true, Priority::Normal, Follows::default());
            let p = on_github(1, "a");
            let (_dir, coordinator) = alone_with(std::slice::from_ref(&p));
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(&p, two.clone()),
                )
                .await
                .unwrap();
            assert!(coordinator.keep_project_defaults().await.unwrap());
            let seeded = coordinator.held().await.unwrap();
            assert_eq!(defaults_of(&seeded).unwrap().login, "bot");
            let other = held_with(
                &[(p.clone(), two.clone())],
                defaults("other", true, Priority::Normal),
            );
            let to_bot = set_defaults(defaults("bot", true, Priority::Normal));
            for (why, settings) in [
                ("seeded", seeded),
                ("a default change", numbered(&other, &to_bot, id(A))),
            ] {
                let kept = factory_of(&settings, &p);
                assert_eq!(kept.logins, two.logins, "{why}");
                assert!(!kept.follows.login, "{why}");
            }
        }

        #[tokio::test]
        async fn seeding_runs_once() {
            let (_dir, coordinator) = alone_with(&[on_github(1, "a")]);
            assert!(coordinator.keep_project_defaults().await.unwrap());
            let first = coordinator.held().await.unwrap();
            assert_eq!(
                defaults_of(&first),
                Some(&defaults("", false, Priority::Normal))
            );
            assert!(coordinator.keep_project_defaults().await.unwrap());
            assert_eq!(coordinator.held().await.unwrap().seq, first.seq);
        }

        #[tokio::test]
        async fn a_machine_with_no_projects_seeds_nothing_and_says_what_it_waits_for() {
            let (_dir, coordinator) = alone();
            assert!(!coordinator.keep_project_defaults().await.unwrap());
            assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
            let made = coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    set_defaults(defaults("bot", true, Priority::Low)),
                )
                .await;
            let Err(CoordinatorError::Conflict { reason, .. }) = made else {
                panic!("{made:?}");
            };
            let why = "they are not set yet, and it sets them once there is a project";
            assert!(reason.contains(why), "{reason}");
        }

        #[test]
        fn a_machine_that_seeded_before_it_joined_changes_nothing_a_person_set_in_the_fleet() {
            let p = on_github(7, "p");
            let mut lone = base();
            lone.projects = vec![on_github(9, "own")];
            lone.seq = 50;
            let joiner = merge::seeded(&lone, id(B));
            let all = factory(&["bot"], true, Priority::High, Follows::ALL);
            let set = held_with(
                &[(p.clone(), all.clone())],
                defaults("bot", true, Priority::High),
            );
            let fleet = numbered(
                &set,
                &set_fleet(&set, |settings| {
                    settings.paused = true;
                    settings.max_runs = 7;
                }),
                id(A),
            );
            assert!(joiner.seq > fleet.seq);
            for (first, second) in [(&fleet, &joiner), (&joiner, &fleet)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                let settled = normalized(&met, id(A)).unwrap_or(met);
                assert_eq!(fleet_of(&settled), fleet_of(&fleet));
                assert_eq!(factory_of(&settled, &p), all);
            }
        }

        #[derive(Clone, Copy, Debug)]
        enum Defaulted {
            NotYet,
            Seeded,
            Chosen(Priority),
        }

        fn lone_fleet(
            n: u128,
            stored: &ProjectFactory,
            is: Defaulted,
        ) -> (Project, SharedSettings) {
            let p = on_github(n, "p");
            let mut held = base();
            held.projects = vec![p.clone()];
            held.project_factory.insert(p.id, stored.clone());
            if matches!(is, Defaulted::NotYet) {
                return (p, held);
            }
            let mut held = merge::seeded(&held, id(n));
            if let Defaulted::Chosen(priority) = is {
                let now = ProjectDefaults {
                    priority,
                    ..defaults_of(&held).unwrap().clone()
                };
                held = numbered(&held, &set_defaults(now), id(n));
            }
            (p, held)
        }

        #[test]
        fn fleets_that_seeded_apart_and_then_join_change_no_projects_values() {
            let none = Follows::default();
            let stored = [
                factory(&["bot"], true, Priority::Normal, none),
                factory(&["tom"], true, Priority::Normal, Follows::ALL),
                factory(&[], false, Priority::Normal, none),
                factory(&["ops"], false, Priority::High, Follows::ALL),
            ];
            let states = [
                Defaulted::NotYet,
                Defaulted::Seeded,
                Defaulted::Chosen(Priority::Low),
                Defaulted::Chosen(Priority::High),
            ];
            let meet = |mine: &SharedSettings, theirs: &SharedSettings| {
                let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
                normalized(&met, id(A)).unwrap_or(met)
            };
            let sides = || {
                stored
                    .iter()
                    .flat_map(|s| states.iter().map(move |is| (s, *is)))
            };
            for ((ours, we), (theirs, they)) in sides().flat_map(|a| sides().map(move |b| (a, b))) {
                let (p, fleet) = lone_fleet(7, ours, we);
                let (q, joiner) = lone_fleet(9, theirs, they);
                let mut sent = factory_of(&fleet, &p);
                sent.director = "boss".into();
                let directed = numbered(&fleet, &edit_of(&p, sent.clone()), id(A));
                sent.model = "haiku".into();
                let remodelled = numbered(&fleet, &edit_of(&p, sent), id(A));
                let at_m = meet(&joiner, &fleet);
                let at_b = meet(&fleet, &joiner);
                assert_eq!(
                    (defaults_of(&at_b), at_b.defaults_origin),
                    (defaults_of(&at_m), at_m.defaults_origin)
                );
                let mut all = vec![at_m.clone(), at_b.clone()];
                for apart in [&fleet, &directed, &remodelled] {
                    let at_a = meet(apart, &at_b);
                    all.extend([
                        meet(&at_b, apart),
                        meet(&at_a, &at_m),
                        meet(&at_m, &at_a),
                        meet(&at_a, apart),
                        meet(&at_a, &joiner),
                        meet(&joiner, &at_a),
                        at_a,
                    ]);
                }
                let before = [factory_of(&fleet, &p), factory_of(&joiner, &q)];
                for met in &all {
                    let after = [factory_of(met, &p), factory_of(met, &q)];
                    for (was, now) in before.iter().zip(&after) {
                        assert_eq!(
                            (&now.logins, now.enabled(), now.priority),
                            (&was.logins, was.enabled(), was.priority),
                            "{we:?} {they:?}: {was:?} became {now:?}"
                        );
                    }
                    assert_eq!(normalized(met, id(A)), None);
                }
            }
        }

        #[test]
        fn a_new_project_follows_all_three_unless_its_repo_cannot_have_its_factory_on() {
            let held = numbered(
                &base(),
                &set_defaults(defaults("bot", true, Priority::High)),
                id(A),
            );
            let gh = on_github(7, "p");
            let next = numbered(
                &held,
                &Edit::SetProject {
                    project: gh.clone(),
                },
                id(A),
            );
            let mut on = factory(&["bot"], true, Priority::High, Follows::ALL);
            assert_eq!(factory_of(&next, &gh), on);
            let local = project(8, "q");
            let next = numbered(
                &held,
                &Edit::SetProject {
                    project: local.clone(),
                },
                id(A),
            );
            on.on = false;
            on.follows.on = false;
            assert_eq!(factory_of(&next, &local), on);
            let none = numbered(
                &base(),
                &Edit::SetProject {
                    project: gh.clone(),
                },
                id(A),
            );
            assert!(!none.project_factory.contains_key(&gh.id));
        }

        #[test]
        fn renaming_a_project_with_no_factory_settings_gives_it_none() {
            let gh = on_github(7, "p");
            let held = held_with(&[], defaults("bot", true, Priority::High));
            let held = SharedSettings {
                projects: vec![gh.clone()],
                ..held
            };
            let renamed = Project {
                name: "q".into(),
                ..gh.clone()
            };
            let next = numbered(
                &held,
                &Edit::SetProject {
                    project: renamed.clone(),
                },
                id(A),
            );
            assert_eq!(next.projects, vec![renamed]);
            assert!(!next.project_factory.contains_key(&gh.id));
        }

        #[test]
        fn a_new_project_under_a_blank_default_login_starts_off_and_does_not_follow_factory() {
            let held = numbered(
                &base(),
                &set_defaults(defaults("", true, Priority::High)),
                id(A),
            );
            let gh = on_github(7, "p");
            let next = numbered(
                &held,
                &Edit::SetProject {
                    project: gh.clone(),
                },
                id(A),
            );
            let stored = factory_of(&next, &gh);
            assert!(!stored.on);
            assert!(stored.logins.is_empty());
            assert_eq!(
                stored.follows,
                Follows {
                    on: false,
                    ..Follows::ALL
                }
            );
        }

        fn unseeded_beside(peer: MachineId) -> SharedSettings {
            let mut held = base();
            held.machines = vec![SettingsMachine {
                id: peer,
                name: "peer".into(),
                address: "100.64.0.9".into(),
                key: Hex::default(),
            }];
            held.projects = vec![on_github(1, "a")];
            held.seq += 1;
            held
        }

        fn list(coordinator: &Coordinator, peer: MachineId) {
            let mut store = lock(&coordinator.store);
            let mut held = unseeded_beside(peer);
            held.seq += store.settings().unwrap().seq;
            held.priority = vec![coordinator.me, peer];
            store.apply_settings(held).unwrap();
            drop(store);
            lock(&coordinator.taken).insert(peer, Instant::now());
        }

        #[tokio::test(start_paused = true)]
        async fn the_seeding_loop_waits_for_a_listed_machine_that_is_offline_even_one_heard_before()
        {
            let (_dir, coordinator) = alone();
            list(&coordinator, id(B));
            let seeding = tokio::spawn(super::super::keep_project_defaults(Arc::clone(
                &coordinator,
            )));
            tokio::time::sleep(KEEP_DEFAULTS_EVERY * 3 + STEP).await;
            assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
            seeding.abort();
        }

        #[tokio::test]
        async fn the_defaults_are_seeded_while_every_listed_machine_is_online() {
            let (_dir, coordinator, peer, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
            list(&coordinator, peer);
            assert!(coordinator.keep_project_defaults().await.unwrap());
            assert!(defaults_of(&coordinator.held().await.unwrap()).is_some());
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_no_longer_listed_holds_no_seeding_back() {
            let (_dir, coordinator) = alone();
            let mut held = unseeded_beside(id(B));
            held.machines.clear();
            lock(&coordinator.store).apply_settings(held).unwrap();
            assert!(coordinator.keep_project_defaults().await.unwrap());
        }

        #[test]
        fn defaults_a_copy_lost_on_an_older_build_come_back_from_the_side_that_holds_them() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let older = stripped(&held);
            let upgraded = numbered(
                &older,
                &set_fleet(&older, |settings| settings.max_runs = 4),
                id(B),
            );
            for merged in [
                with_copy(&held, PROJECT_DEFAULTS_SINCE, upgraded.clone()),
                with_copy(&upgraded, PROJECT_DEFAULTS_SINCE, held.clone()),
            ] {
                assert_eq!(defaults_of(&merged), defaults_of(&held));
                assert_eq!(fleet_of(&merged).max_runs, 4);
            }
        }

        #[test]
        fn a_default_change_an_upgraded_machine_dropped_is_not_undone_by_one_that_missed_it() {
            let p = on_github(7, "p");
            let behind = one_follower(&p);
            for change in [
                defaults("bot", false, Priority::High),
                defaults("a-bot", true, Priority::High),
                defaults("z-bot", true, Priority::High),
                defaults("bot", true, Priority::Low),
            ] {
                let full = numbered(&behind, &set_defaults(change.clone()), id(A));
                let upgraded = stripped(&full);
                let woke = with_copy(&behind, PROJECT_DEFAULTS_SINCE, upgraded);
                assert_eq!(factory_stamp(&woke), factory_stamp(&full));
                assert_eq!(defaults_of(&woke), defaults_of(&behind));
                let kept = normalized(&woke, id(9)).unwrap_or_else(|| woke.clone());
                assert_eq!(factory_of(&kept, &p).enabled(), change.on, "{change:?}");
                for theirs in [&woke, &kept] {
                    for (first, second) in [(theirs, &full), (&full, theirs)] {
                        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                        assert_eq!(defaults_of(&met), Some(&change));
                        let settled = normalized(&met, id(A)).unwrap_or(met);
                        assert_eq!(factory_of(&settled, &p).enabled(), change.on, "{change:?}");
                        followers_hold_their_defaults(&settled);
                    }
                }
            }
        }

        #[test]
        fn a_flag_lost_with_a_default_change_an_older_machine_passed_on_comes_back() {
            let p = on_github(7, "p");
            let alone = [
                (
                    Follows {
                        login: true,
                        ..Follows::default()
                    },
                    defaults("z-bot", true, Priority::High),
                ),
                (
                    Follows {
                        on: true,
                        ..Follows::default()
                    },
                    defaults("bot", false, Priority::High),
                ),
                (priority_only(), defaults("bot", true, Priority::Low)),
            ];
            for (follows, now) in alone {
                let was = defaults("bot", true, Priority::High);
                let held = held_with(
                    &[(
                        p.clone(),
                        factory(&["tom"], false, Priority::Normal, Follows::default()),
                    )],
                    was.clone(),
                );
                let one = ProjectFactory {
                    follows,
                    ..factory_of(&held, &p)
                }
                .followed(&was);
                let behind = numbered(&held, &edit_of(&p, one), id(A));
                assert_eq!(factory_of(&behind, &p).follows, follows);
                let full = numbered(&behind, &set_defaults(now), id(A));
                let woke = with_copy(&behind, PROJECT_DEFAULTS_SINCE, stripped(&full));
                assert_eq!(factory_of(&woke, &p).follows, Follows::default());
                for (first, second) in [(&woke, &full), (&full, &woke)] {
                    let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                    assert_eq!(factory_of(&met, &p), factory_of(&full, &p));
                    assert_eq!(normalized(&met, id(A)), None);
                }
            }
        }

        #[test]
        fn a_value_set_on_an_older_machine_stays_when_a_copy_that_still_follows_comes_back() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let older = stripped(&held);
            for set in [
                factory(&["ann"], true, Priority::High, Follows::default()),
                factory(&["bot"], false, Priority::High, Follows::default()),
                factory(&["bot"], true, Priority::Low, Follows::default()),
            ] {
                let on_b = numbered(&older, &edit_of(&p, set.clone()), id(B));
                let taken = with_copy(&held, PROJECT_DEFAULTS_SINCE, on_b);
                let own = factory_of(&taken, &p);
                assert_eq!((&own.logins, own.on), (&set.logins, set.on));
                assert_eq!(own.priority, set.priority);
                for (first, second) in [(&taken, &held), (&held, &taken)] {
                    let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                    assert_eq!(factory_of(&met, &p), own);
                    assert_eq!(normalized(&met, id(A)), None);
                }
            }
        }

        #[test]
        fn a_default_change_and_another_fleet_edit_made_apart_both_hold() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let on_a = numbered(
                &held,
                &set_defaults(defaults("bot", false, Priority::High)),
                id(A),
            );
            let on_b = numbered(
                &held,
                &set_fleet(&held, |settings| settings.max_runs = 3),
                id(B),
            );
            let on_b = numbered(
                &on_b,
                &set_fleet(&on_b, |settings| settings.max_runs = 4),
                id(B),
            );
            assert!(factory_stamp(&on_b) > factory_stamp(&on_a));
            for (first, second) in [(&on_a, &on_b), (&on_b, &on_a)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(fleet_of(&met).max_runs, 4);
                assert_eq!(defaults_of(&met), defaults_of(&on_a));
            }
        }

        #[test]
        fn a_fleet_edit_overwritten_by_a_default_change_it_did_not_see_shows_the_default_that_holds()
         {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let runs = numbered(
                &held,
                &set_fleet(&held, |settings| settings.max_runs = 4),
                id(B),
            );
            let mut changed = held.clone();
            for priority in [Priority::Normal, Priority::Low] {
                changed = numbered(
                    &changed,
                    &set_defaults(defaults("bot", true, priority)),
                    id(A),
                );
            }
            for (first, second) in [(&runs, &changed), (&changed, &runs)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(defaults_of(&met), defaults_of(&changed));
                let Some(SettingValue::Factory(lost)) =
                    met.overwritten[&SettingKey::Factory].lost.clone()
                else {
                    panic!("no overwritten item: {:?}", met.overwritten);
                };
                assert_eq!(lost.max_runs, 4);
                assert_eq!(lost.project_defaults.as_ref(), defaults_of(&changed));
            }
        }

        #[test]
        fn a_kept_factory_brings_back_the_stamp_of_its_defaults() {
            let held = one_follower(&on_github(7, "p"));
            assert_ne!(held.defaults_stamp, Stamp::NONE);
            assert_ne!(held.defaults_origin, Stamp::NONE);
            let mut copy = numbered(
                &held,
                &set_defaults(defaults("bot", false, Priority::High)),
                id(A),
            );
            assert_ne!(copy.defaults_stamp, held.defaults_stamp);
            copy.defaults_origin = Stamp::NONE;
            keep_family(&held, &mut copy, Family::Factory);
            assert_eq!(copy.defaults_stamp, held.defaults_stamp);
            assert_eq!(copy.defaults_origin, held.defaults_origin);
        }

        #[test]
        fn of_two_default_changes_made_apart_the_later_holds_and_the_other_shows_as_overwritten() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let earlier = numbered(
                &held,
                &set_defaults(defaults("bot", true, Priority::Low)),
                id(A),
            );
            let earlier = numbered(
                &earlier,
                &set_fleet(&earlier, |settings| settings.max_runs = 4),
                id(A),
            );
            let mut later = held.clone();
            for login in ["one", "two", "three"] {
                later = numbered(
                    &later,
                    &set_defaults(defaults(login, true, Priority::High)),
                    id(B),
                );
            }
            for (first, second) in [(&earlier, &later), (&later, &earlier)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(defaults_of(&met), defaults_of(&later));
                let Some(SettingValue::Factory(lost)) =
                    met.overwritten[&SettingKey::Factory].lost.clone()
                else {
                    panic!("no overwritten item: {:?}", met.overwritten);
                };
                assert_eq!(lost.project_defaults.as_ref(), defaults_of(&earlier));
            }
        }

        fn copy_edited_on_b(
            held: &SharedSettings,
            project: &Project,
            value: ProjectFactory,
        ) -> SharedSettings {
            numbered(&stripped(held), &edit_of(project, value), id(B))
        }

        fn low_then_high(p: &Project) -> [SharedSettings; 2] {
            let before = held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], true, Priority::Low, priority_only()),
                )],
                defaults("bot", true, Priority::Low),
            );
            let held = numbered(
                &before,
                &set_defaults(defaults("bot", true, Priority::High)),
                id(A),
            );
            [before, held]
        }

        fn renamed_on_b(before: &SharedSettings, p: &Project) -> SharedSettings {
            ["one", "two"]
                .into_iter()
                .fold(stripped(before), |copy, director| {
                    let factory = ProjectFactory {
                        director: director.into(),
                        ..factory_of(&copy, p)
                    };
                    numbered(&copy, &edit_of(p, factory), id(B))
                })
        }

        #[test]
        fn a_copy_from_an_older_machine_with_a_stale_value_leaves_the_flag_on_and_the_value_at_the_default()
         {
            let p = on_github(7, "p");
            let [before, held] = low_then_high(&p);
            let (merged, _) = with_copy_among(
                &held,
                BEFORE_DEFAULTS,
                renamed_on_b(&before, &p),
                &a_new_b_old(),
            );
            assert_eq!(factory_of(&merged, &p).follows, priority_only());
            assert_eq!(factory_of(&merged, &p).director, "two");
            assert_eq!(defaults_of(&merged), defaults_of(&held));
            let next = normalized(&merged, id(A)).expect("the follower is put back");
            assert_eq!(factory_of(&next, &p).priority, Priority::High);
            assert_eq!(next.seq, merged.seq + 1);
            assert!(normalized(&next, id(A)).is_none());
        }

        #[test]
        fn a_value_a_person_changed_on_an_older_machine_that_had_the_current_one_holds() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let was = factory_of(&held, &p);
            for (changed, follows) in [
                (
                    ProjectFactory {
                        paused: true,
                        ..was.clone()
                    },
                    Follows {
                        on: false,
                        ..Follows::ALL
                    },
                ),
                (
                    ProjectFactory {
                        logins: vec!["own".into()],
                        ..was.clone()
                    },
                    Follows {
                        login: false,
                        ..Follows::ALL
                    },
                ),
                (
                    ProjectFactory {
                        priority: Priority::Low,
                        ..was.clone()
                    },
                    Follows {
                        priority: false,
                        ..Follows::ALL
                    },
                ),
                (
                    ProjectFactory {
                        director: "dora".into(),
                        ..was.clone()
                    },
                    Follows::ALL,
                ),
            ] {
                let wanted = ProjectFactory {
                    follows,
                    ..changed.clone()
                };
                let theirs = copy_edited_on_b(&held, &p, changed);
                let (merged, _) =
                    with_copy_among(&held, BEFORE_DEFAULTS, theirs.clone(), &a_new_b_old());
                assert_eq!(factory_of(&merged, &p), wanted);
                assert!(normalized(&merged, id(A)).is_none());
                let (again, _) = with_copy_among(&merged, BEFORE_DEFAULTS, theirs, &a_new_b_old());
                assert_eq!(again, merged);
                for (first, second) in [(&merged, &held), (&held, &merged)] {
                    let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                    assert_eq!(factory_of(&met, &p), wanted);
                }
            }
        }

        #[test]
        fn a_project_turned_off_on_an_older_machine_stays_off_beside_a_later_edit_that_did_not_see_it()
         {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let was = factory_of(&held, &p);
            let paused = ProjectFactory {
                paused: true,
                ..was.clone()
            };
            let theirs = copy_edited_on_b(&held, &p, paused);
            let (off, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
            let unaware = ["one", "two"].into_iter().fold(held, |copy, director| {
                let factory = ProjectFactory {
                    director: director.into(),
                    ..was.clone()
                };
                numbered(&copy, &edit_of(&p, factory), id(9))
            });
            for (first, second) in [(&off, &unaware), (&unaware, &off)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                let met = normalized(&met, id(A)).unwrap_or(met);
                assert!(!factory_of(&met, &p).enabled());
                assert_eq!(factory_of(&met, &p).director, "two");
            }
        }

        #[test]
        fn a_follower_whose_login_an_older_copy_of_the_same_change_lost_still_follows() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let mut theirs = stripped(&held);
            theirs
                .project_factory
                .get_mut(&p.id)
                .unwrap()
                .logins
                .clear();
            let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
            assert_eq!(factory_of(&merged, &p).follows, Follows::ALL);
            let settled = normalized(&merged, id(A)).unwrap_or(merged);
            assert_eq!(factory_of(&settled, &p), factory_of(&held, &p));
        }

        #[test]
        fn copies_passed_to_and_from_an_older_machine_keep_their_number_once_seeded() {
            let held = one_follower(&on_github(7, "p"));
            let (mut newer, mut older) = (held.clone(), stripped(&held));
            for exchange in 0..5 {
                older = stripped(&merge(&older, &stripped(&newer)));
                newer = with_copy(&newer, BEFORE_DEFAULTS, older.clone());
                assert_eq!(newer, held, "exchange {exchange}");
                assert_eq!(older.seq, held.seq, "exchange {exchange}");
            }
        }

        #[tokio::test]
        async fn the_acting_machine_puts_a_follower_back_when_it_takes_an_older_copy() {
            let p = on_github(7, "p");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
            let mut copies = Vec::new();
            for edit in [
                set_defaults(defaults("bot", true, Priority::Low)),
                edit_of(&p, factory(&["bot"], true, Priority::Low, priority_only())),
                set_defaults(defaults("bot", true, Priority::High)),
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
                copies.push(coordinator.held().await.unwrap());
            }
            let older = renamed_on_b(&copies[1], &p);
            coordinator
                .take_settings(id(B), BEFORE_DEFAULTS, older)
                .await
                .unwrap();
            let after = coordinator.held().await.unwrap();
            assert_eq!(
                factory_of(&after, &p),
                ProjectFactory {
                    director: "two".into(),
                    ..factory(&["bot"], true, Priority::High, priority_only())
                }
            );
            followers_hold_their_defaults(&after);
        }

        async fn edited_from_older(sent: ProjectFactory) -> ProjectFactory {
            let p = on_github(7, "p");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
            for edit in [
                set_defaults(defaults("bot", true, Priority::High)),
                edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            let peer = MachineId::random();
            lock(&coordinator.speaks).insert(peer, BEFORE_DEFAULTS);
            coordinator
                .edit_from(
                    Some(peer),
                    Instant::now(),
                    EditId::random(),
                    edit_of(&p, sent),
                )
                .await
                .unwrap();
            factory_of(&coordinator.held().await.unwrap(), &p)
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_that_changes_a_followed_value_turns_only_that_flag_off()
         {
            let stored =
                edited_from_older(factory(&["bot"], true, Priority::Low, Follows::default())).await;
            assert_eq!(
                stored,
                factory(
                    &["bot"],
                    true,
                    Priority::Low,
                    Follows {
                        priority: false,
                        ..Follows::ALL
                    }
                )
            );
            let stored = edited_from_older(ProjectFactory {
                paused: true,
                ..factory(&["bot"], true, Priority::High, Follows::default())
            })
            .await;
            assert_eq!(
                stored.follows,
                Follows {
                    on: false,
                    ..Follows::ALL
                }
            );
            assert!(stored.paused);
            let kept =
                edited_from_older(factory(&["bot"], true, Priority::High, Follows::default()))
                    .await;
            assert_eq!(kept.follows, Follows::ALL);
        }

        #[tokio::test]
        async fn an_edit_from_an_older_machine_that_leaves_priority_out_keeps_following_it() {
            let p = on_github(7, "p");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
            let peer = MachineId::random();
            lock(&coordinator.speaks).insert(peer, BEFORE_DEFAULTS);
            let director_only = Edit::SetProjectFactory {
                project: p.id,
                factory: ProjectFactory {
                    director: "boss".into(),
                    ..factory(&["bot"], true, Priority::Normal, Follows::default())
                },
                fields: Vec::new(),
                keeps: KeptFactory {
                    priority: true,
                    ..KeptFactory::default()
                },
            };
            for (from, edit) in [
                (None, set_defaults(defaults("bot", true, Priority::High))),
                (
                    None,
                    edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
                ),
                (Some(peer), director_only),
            ] {
                coordinator
                    .edit_from(from, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            let stored = factory_of(&coordinator.held().await.unwrap(), &p);
            assert_eq!(stored.director, "boss");
            assert_eq!(stored.priority, Priority::High);
            assert_eq!(stored.follows, Follows::ALL);
        }

        #[test]
        fn an_edit_a_default_changed_under_is_refused_when_the_default_breaks_it() {
            let gh = on_github(7, "p");
            let local = project(8, "q");
            let naming_boss = ProjectFactory {
                director: "boss".into(),
                ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
            };
            let turned_on = factory(&["bot"], true, Priority::Normal, Follows::ALL);
            let left_off = ProjectFactory {
                paused: true,
                ..factory(&["bot"], false, Priority::Normal, Follows::ALL)
            };
            for (p, login, sent, at) in [
                (&gh, "boss", &naming_boss, Some(field::DIRECTOR)),
                (&gh, "", &turned_on, Some(field::LOGINS)),
                (&local, "bot", &left_off, Some(field::ON)),
                (&gh, "bot", &naming_boss, None),
                (&gh, "ops", &turned_on, None),
                (&gh, "bot", &left_off, None),
            ] {
                let mut held = base();
                held.projects = vec![p.clone()];
                held.factory = Some(FactorySettings {
                    project_defaults: Some(defaults(login, true, Priority::Normal)),
                    ..FactorySettings::default()
                });
                let kept = keep_unnamed(&held, &mut edit_of(p, sent.clone()), None);
                assert_eq!(
                    kept.err().and_then(|refusal| refusal.field),
                    at,
                    "{login} {sent:?}"
                );
            }
        }

        async fn edited_leaving_follows_out(sent: ProjectFactory) -> ProjectFactory {
            edited_unnaming(sent, Follows::ALL).await
        }

        async fn edited_unnaming(sent: ProjectFactory, unnamed: Follows) -> ProjectFactory {
            let p = on_github(7, "p");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
            let leaving_follows_out = Edit::SetProjectFactory {
                project: p.id,
                factory: sent,
                fields: Vec::new(),
                keeps: KeptFactory {
                    follows: unnamed,
                    ..KeptFactory::default()
                },
            };
            for edit in [
                set_defaults(defaults("bot", true, Priority::High)),
                edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
                leaving_follows_out,
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            factory_of(&coordinator.held().await.unwrap(), &p)
        }

        #[tokio::test]
        async fn an_edit_that_leaves_follows_out_and_changes_a_followed_value_keeps_it_and_turns_that_flag_off()
         {
            let changed = edited_leaving_follows_out(factory(
                &["ops"],
                true,
                Priority::High,
                Follows::default(),
            ))
            .await;
            assert_eq!(
                changed,
                factory(
                    &["ops"],
                    true,
                    Priority::High,
                    Follows {
                        login: false,
                        ..Follows::ALL
                    }
                )
            );
            let same = edited_leaving_follows_out(factory(
                &["bot"],
                true,
                Priority::High,
                Follows::default(),
            ))
            .await;
            assert_eq!(same.follows, Follows::ALL);
        }

        fn fleet_of(settings: &SharedSettings) -> FactorySettings {
            settings.factory.clone().unwrap()
        }

        fn set_fleet(held: &SharedSettings, change: impl FnOnce(&mut FactorySettings)) -> Edit {
            let mut settings = fleet_of(held);
            change(&mut settings);
            Edit::SetFactory { settings }
        }

        fn stripped(settings: &SharedSettings) -> SharedSettings {
            let mut copy = settings.for_protocol(BEFORE_DEFAULTS);
            if let Some(fleet) = copy.factory.as_mut() {
                fleet.project_defaults = None;
            }
            for factory in copy.project_factory.values_mut() {
                factory.follows = Follows::default();
            }
            copy.own_stamps.clear();
            copy.defaults_stamp = Stamp::NONE;
            copy.defaults_origin = Stamp::NONE;
            copy
        }

        fn a_new_b_old() -> BTreeMap<MachineId, u16> {
            BTreeMap::from([(id(A), PROJECT_DEFAULTS_SINCE), (id(B), BEFORE_DEFAULTS)])
        }

        fn one_follower(p: &Project) -> SharedSettings {
            held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], true, Priority::High, Follows::ALL),
                )],
                defaults("bot", true, Priority::High),
            )
        }

        fn factory_stamp(settings: &SharedSettings) -> Stamp {
            settings.stamps[&StampKey::Setting(SettingKey::Factory)]
        }

        #[test]
        fn a_fleet_setting_an_older_machine_numbered_is_taken_and_the_defaults_are_kept() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let older = stripped(&held);
            let theirs = numbered(
                &older,
                &set_fleet(&older, |settings| settings.max_runs = 4),
                id(B),
            );
            let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
            assert_eq!(fleet_of(&merged).max_runs, 4);
            assert_eq!(defaults_of(&merged), defaults_of(&held));
            assert_eq!(factory_of(&merged, &p), factory_of(&held, &p));
        }

        #[test]
        fn a_default_change_an_older_machine_relays_waits_for_the_copy_that_carries_it() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let full = numbered(
                &held,
                &set_defaults(defaults("new-bot", true, Priority::High)),
                id(A),
            );
            let (relayed, _) =
                with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
            assert_eq!(defaults_of(&relayed), defaults_of(&held));
            assert_eq!(factory_stamp(&relayed), factory_stamp(&held));
            let taken = with_copy(&relayed, PROJECT_DEFAULTS_SINCE, full.clone());
            assert_eq!(defaults_of(&taken), defaults_of(&full));
            assert_eq!(factory_of(&taken, &p), factory_of(&full, &p));
        }

        #[test]
        fn a_pool_change_an_older_machine_relays_waits_for_the_copy_that_carries_it() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let full = numbered(
                &held,
                &set_fleet(&held, |settings| settings.pool = PoolMode::DeferBulk),
                id(A),
            );
            let (relayed, _) =
                with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
            assert_eq!(fleet_of(&relayed).pool, PoolMode::Ignore);
            assert_eq!(relayed.pool_stamp, held.pool_stamp);
            let taken = with_copy(&relayed, PROJECT_DEFAULTS_SINCE, full);
            assert_eq!(fleet_of(&taken).pool, PoolMode::DeferBulk);
        }

        #[test]
        fn a_change_an_older_machine_makes_over_a_default_change_it_dropped_waits_for_the_full_copy()
         {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let full = numbered(
                &held,
                &set_defaults(defaults("bot", true, Priority::Low)),
                id(A),
            );
            let older = stripped(&full);
            let theirs = numbered(
                &older,
                &set_fleet(&older, |settings| settings.max_runs = 4),
                id(B),
            );
            let (behind, refused) =
                with_copy_among(&held, BEFORE_DEFAULTS, theirs.clone(), &a_new_b_old());
            assert!(refused.contains(&SettingKey::Factory), "{refused:?}");
            assert_eq!(factory_stamp(&behind), factory_stamp(&held));
            assert_eq!(defaults_of(&behind), defaults_of(&held));

            let (ahead, _) = with_copy_among(&full, BEFORE_DEFAULTS, theirs, &a_new_b_old());
            assert_eq!(fleet_of(&ahead).max_runs, 4);
            for (first, second) in [(&behind, &ahead), (&ahead, &behind)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(fleet_of(&met).max_runs, 4);
                assert_eq!(defaults_of(&met), defaults_of(&full));
                assert_eq!(factory_of(&met, &p), factory_of(&full, &p));
            }
        }

        #[test]
        fn an_edit_made_without_a_relayed_change_that_was_refused_shows_it_as_overwritten() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let full = numbered(
                &held,
                &set_fleet(&held, |settings| settings.paused = true),
                id(A),
            );
            let (behind, _) =
                with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
            assert!(!fleet_of(&behind).paused);
            let edited = numbered(
                &behind,
                &set_fleet(&behind, |settings| settings.max_runs = 4),
                id(9),
            );
            let met = with_copy(&edited, PROJECT_DEFAULTS_SINCE, full);
            let Some(SettingValue::Factory(lost)) = met
                .overwritten
                .get(&SettingKey::Factory)
                .and_then(|item| item.lost.clone())
            else {
                panic!("no overwritten item: {:?}", met.overwritten);
            };
            assert!(lost.paused);
        }

        #[tokio::test]
        async fn a_default_change_before_the_seeding_is_refused_and_names_who_may_have_seeded() {
            let (_offline_dir, offline) = alone();
            list(&offline, id(B));
            let (_online_dir, online, peer, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
            list(&online, peer);
            for (coordinator, why) in [
                (
                    offline,
                    "they are not set yet, and may already be set on peer, which it cannot \
                     reach now",
                ),
                (
                    online,
                    "they are not set yet, and it sets them itself within about a minute",
                ),
            ] {
                let before = coordinator.held().await.unwrap();
                assert_eq!(defaults_of(&before), None);
                let made = coordinator
                    .edit_from(
                        None,
                        Instant::now(),
                        EditId::random(),
                        set_defaults(defaults("bot", true, Priority::Low)),
                    )
                    .await;
                let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
                    panic!("{made:?}");
                };
                assert_eq!(field.as_deref(), Some("project_defaults"));
                assert!(reason.contains(why), "{reason}");
                assert_eq!(coordinator.held().await.unwrap(), before);
                coordinator
                    .edit_from(
                        None,
                        Instant::now(),
                        EditId::random(),
                        Edit::SetFactory {
                            settings: FactorySettings {
                                max_runs: 4,
                                ..FactorySettings::default()
                            },
                        },
                    )
                    .await
                    .unwrap();
            }
        }

        fn director_changed_by_an_older_build(
            held: &SharedSettings,
            p: &Project,
        ) -> SharedSettings {
            let mut older = stripped(held);
            for factory in older.project_factory.values_mut() {
                factory.model.clear();
                factory.effort.clear();
            }
            let mut sent = factory_of(&older, p);
            sent.director = "boss".into();
            numbered(&older, &edit_of(p, sent), id(B))
        }

        #[test]
        fn a_projects_own_settings_an_older_build_dropped_come_back_once_it_is_upgraded() {
            let p = on_github(7, "p");
            let own = ProjectFactory {
                model: "haiku".into(),
                effort: "low".into(),
                ..factory(&["bot"], true, Priority::High, Follows::ALL)
            };
            let held = held_with(
                &[(p.clone(), own.clone())],
                defaults("bot", true, Priority::High),
            );
            let mut theirs = director_changed_by_an_older_build(&held, &p);
            let wanted = ProjectFactory {
                director: "boss".into(),
                ..own
            };
            for edited_since in [false, true] {
                if edited_since {
                    let mut raised = factory_of(&theirs, &p);
                    raised.priority = Priority::Low;
                    theirs = numbered(&theirs, &edit_of(&p, raised), id(B));
                }
                for (first, second) in [(&held, &theirs), (&theirs, &held)] {
                    let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                    let mut wanted = wanted.clone();
                    if edited_since {
                        wanted.priority = Priority::Low;
                        wanted.follows.priority = false;
                    }
                    assert_eq!(factory_of(&met, &p), wanted);
                }
            }
        }

        #[test]
        fn a_projects_own_settings_a_person_cleared_stay_cleared() {
            let p = on_github(7, "p");
            let own = |model: &str, effort: &str, follows| ProjectFactory {
                model: model.into(),
                effort: effort.into(),
                ..factory(&["bot"], true, Priority::High, follows)
            };
            let not = |unset: fn(&mut Follows)| {
                let mut follows = Follows::ALL;
                unset(&mut follows);
                follows
            };
            let only = |set: fn(&mut Follows)| {
                let mut follows = Follows::default();
                set(&mut follows);
                follows
            };
            for (was, now) in [
                (own("haiku", "", Follows::ALL), own("", "", Follows::ALL)),
                (own("", "low", Follows::ALL), own("", "", Follows::ALL)),
                (
                    own("", "", only(|f| f.login = true)),
                    own("", "", Follows::default()),
                ),
                (
                    own("", "", only(|f| f.on = true)),
                    own("", "", Follows::default()),
                ),
                (
                    own("", "", only(|f| f.priority = true)),
                    own("", "", Follows::default()),
                ),
                (
                    own("", "", Follows::ALL),
                    own("", "", not(|f| f.on = false)),
                ),
            ] {
                let held = held_with(
                    &[(p.clone(), was.clone())],
                    defaults("bot", true, Priority::High),
                );
                let cleared = numbered(&held, &edit_of(&p, now.clone()), id(A));
                let paused = ProjectFactory {
                    director: "boss".into(),
                    ..now.clone()
                };
                let later = numbered(&cleared, &edit_of(&p, paused.clone()), id(B));
                for (newer, wanted) in [(&cleared, &now), (&later, &paused)] {
                    for (first, second) in [(&held, newer), (newer, &held)] {
                        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                        assert_eq!(&factory_of(&met, &p), wanted, "from {was:?}");
                        assert_eq!(met.own_stamps, newer.own_stamps);
                    }
                }
                let set_again = numbered(&later, &edit_of(&p, was.clone()), id(A));
                let theirs = director_changed_by_an_older_build(&set_again, &p);
                let met = with_copy(&set_again, PROJECT_DEFAULTS_SINCE, theirs);
                assert_eq!(
                    factory_of(&met, &p),
                    ProjectFactory {
                        director: "boss".into(),
                        ..was
                    }
                );
            }
        }

        #[test]
        fn a_default_change_on_one_side_and_a_projects_own_change_on_the_other_both_hold() {
            let p = on_github(7, "p");
            let was = defaults("bot", true, Priority::High);
            let now = defaults("ops", false, Priority::Low);
            let held = held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], true, Priority::High, Follows::ALL),
                )],
                was,
            );
            let own = ProjectFactory {
                model: "haiku".into(),
                ..factory(&["bot"], true, Priority::High, Follows::ALL)
            };
            let overridden = ProjectFactory {
                model: "haiku".into(),
                ..factory(&["mine"], true, Priority::Normal, Follows::default())
            };
            let following = ProjectFactory {
                paused: true,
                logins: vec!["ops".into()],
                priority: Priority::Low,
                ..own.clone()
            };
            for (sent, wanted) in [(own, following), (overridden.clone(), overridden)] {
                let edited = numbered(&held, &edit_of(&p, sent), id(B));
                let mut ahead = held.clone();
                ahead.seq = edited.seq;
                let changed = numbered(&ahead, &set_defaults(now.clone()), id(A));
                for (first, second) in [(&edited, &changed), (&changed, &edited)] {
                    let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                    assert_eq!(factory_of(&met, &p), wanted);
                    let again = with_copy(&met, PROJECT_DEFAULTS_SINCE, changed.clone());
                    assert_eq!(factory_of(&again, &p), wanted);
                }
            }
        }

        fn met_all_round(copies: &[SharedSettings]) -> Vec<SharedSettings> {
            let mut met = copies.to_vec();
            for _ in copies {
                for to in 0..met.len() {
                    for from in 0..met.len() {
                        met[to] = with_copy(&met[to], PROJECT_DEFAULTS_SINCE, met[from].clone());
                    }
                }
            }
            met
        }

        fn in_any_order(copies: &[SharedSettings; 3]) -> Vec<Vec<SharedSettings>> {
            [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ]
            .into_iter()
            .map(|order| order.into_iter().map(|at| copies[at].clone()).collect())
            .collect()
        }

        #[test]
        fn a_model_set_beside_an_edit_that_did_not_see_it_is_kept_on_every_machine() {
            let p = on_github(7, "p");
            let held = one_follower(&p);
            let mut own = factory_of(&held, &p);
            own.model = "haiku".into();
            let set = numbered(&held, &edit_of(&p, own.clone()), id(B));
            for by in [A, 9] {
                let mut unaware = factory_of(&held, &p);
                unaware.director = "boss".into();
                let newer = numbered(&held, &edit_of(&p, unaware.clone()), id(by));
                let both = ProjectFactory {
                    director: "boss".into(),
                    ..own.clone()
                };
                let key = StampKey::Setting(SettingKey::ProjectFactory(p.id));
                let wins = newer.stamps[&key] > set.stamps[&key];
                for copies in in_any_order(&[newer, set.clone(), set.clone()]) {
                    for met in met_all_round(&copies) {
                        let wanted = if wins { &both } else { &own };
                        assert_eq!(&factory_of(&met, &p), wanted, "{by}");
                        let key = SettingKey::ProjectFactory(p.id);
                        assert!(met.overwritten.contains_key(&key));
                    }
                }
            }
        }

        #[test]
        fn a_model_a_person_cleared_stays_cleared_when_an_older_build_drops_that_it_was() {
            let p = on_github(7, "p");
            let own = ProjectFactory {
                model: "haiku".into(),
                ..factory(&["bot"], true, Priority::High, Follows::ALL)
            };
            let asleep = held_with(
                &[(p.clone(), own.clone())],
                defaults("bot", true, Priority::High),
            );
            let now = ProjectFactory {
                model: String::new(),
                follows: priority_only(),
                ..own
            };
            let cleared = numbered(&asleep, &edit_of(&p, now.clone()), id(A));
            let upgraded = director_changed_by_an_older_build(&cleared, &p);
            for copies in in_any_order(&[asleep, cleared, upgraded]) {
                for met in met_all_round(&copies) {
                    let wanted = ProjectFactory {
                        director: "boss".into(),
                        ..now.clone()
                    };
                    assert_eq!(factory_of(&met, &p), wanted);
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_takes_over_puts_followers_back_to_the_defaults_with_no_copy_or_edit()
         {
            let p = on_github(7, "p");
            let (_dir, coordinator) = alone();
            let mut held = one_follower(&p);
            held.project_factory.get_mut(&p.id).unwrap().logins = vec!["x".into()];
            lock(&coordinator.store).apply_settings(held).unwrap();
            let keeping = tokio::spawn(super::super::keep_project_defaults(Arc::clone(
                &coordinator,
            )));
            tokio::time::sleep(KEEP_DEFAULTS_EVERY + STEP).await;
            let after = coordinator.held().await.unwrap();
            assert_eq!(factory_of(&after, &p).logins, ["bot"]);
            assert_eq!(factory_of(&after, &p).follows, Follows::ALL);
            tokio::time::sleep(KEEP_DEFAULTS_EVERY * 2).await;
            assert_eq!(coordinator.held().await.unwrap(), after);
            assert!(!keeping.is_finished());
        }

        #[tokio::test]
        async fn an_edit_that_names_one_flag_keeps_the_others_the_project_follows() {
            let unnamed_but_login = Follows {
                login: false,
                ..Follows::ALL
            };
            for (sent, wanted) in [
                (
                    factory(&["ops"], true, Priority::High, Follows::default()),
                    factory(
                        &["ops"],
                        true,
                        Priority::High,
                        Follows {
                            login: false,
                            ..Follows::ALL
                        },
                    ),
                ),
                (
                    factory(
                        &["stale"],
                        true,
                        Priority::High,
                        Follows {
                            login: true,
                            ..Follows::default()
                        },
                    ),
                    factory(&["bot"], true, Priority::High, Follows::ALL),
                ),
                (
                    factory(
                        &["bot"],
                        true,
                        Priority::Low,
                        Follows {
                            login: true,
                            ..Follows::default()
                        },
                    ),
                    factory(
                        &["bot"],
                        true,
                        Priority::Low,
                        Follows {
                            priority: false,
                            ..Follows::ALL
                        },
                    ),
                ),
            ] {
                assert_eq!(edited_unnaming(sent, unnamed_but_login).await, wanted);
            }
        }

        #[tokio::test]
        async fn a_fleet_save_that_names_no_defaults_goes_on_without_the_ones_held_here() {
            for speaks in [BEFORE_DEFAULTS, PROJECT_DEFAULTS_SINCE] {
                let (_dir, coordinator, _acting, mut there) = acting_peer(speaks).await;
                let held = coordinator.held().await.unwrap();
                lock(&coordinator.store)
                    .apply_settings(numbered(
                        &held,
                        &set_defaults(defaults("old-bot", false, Priority::Normal)),
                        id(A),
                    ))
                    .unwrap();
                let settings = FactorySettings {
                    max_runs: 4,
                    ..FactorySettings::default()
                };
                let task = tokio::spawn({
                    let coordinator = Arc::clone(&coordinator);
                    async move { coordinator.edit(Edit::SetFactory { settings }).await }
                });
                let until = Instant::now() + Duration::from_secs(5);
                let sent = loop {
                    if let Some(sent) = sent_edits(&mut there).pop() {
                        break sent;
                    }
                    assert!(!task.is_finished(), "the save ended unsent to {speaks}");
                    assert!(Instant::now() < until, "the save was never sent on");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                };
                task.abort();
                let Edit::SetFactory { settings } = sent else {
                    panic!("{sent:?}");
                };
                assert_eq!(settings.project_defaults, None);
                assert_eq!(settings.max_runs, 4);
            }
        }

        #[tokio::test]
        async fn an_edit_that_keeps_the_director_and_starts_to_follow_that_login_is_refused() {
            let p = on_github(7, "p");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
            let own = ProjectFactory {
                director: "boss".into(),
                ..factory(&["bot"], true, Priority::Normal, Follows::default())
            };
            for edit in [
                set_defaults(defaults("other", true, Priority::Normal)),
                edit_of(&p, own.clone()),
                set_defaults(defaults("boss", true, Priority::Normal)),
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            let before = factory_of(&coordinator.held().await.unwrap(), &p);
            let follows = Edit::SetProjectFactory {
                project: p.id,
                factory: ProjectFactory {
                    director: String::new(),
                    follows: Follows::ALL,
                    ..own
                },
                fields: Vec::new(),
                keeps: KeptFactory {
                    director: true,
                    ..KeptFactory::default()
                },
            };
            let refused = coordinator
                .edit_from(None, Instant::now(), EditId::random(), follows)
                .await
                .unwrap_err();
            assert!(
                matches!(&refused, CoordinatorError::Refused { field, .. } | CoordinatorError::Conflict { field, .. } if field.as_deref() == Some("director")),
                "{refused:?}"
            );
            assert_eq!(factory_of(&coordinator.held().await.unwrap(), &p), before);
        }

        #[test]
        fn defaults_and_follows_dropped_on_the_way_come_back_from_a_copy_of_the_same_change() {
            let p = on_github(7, "p");
            let full = one_follower(&p);
            let dropped = stripped(&full);
            for (held, copy) in [(&dropped, &full), (&full, &dropped)] {
                let merged = with_copy(held, PROJECT_DEFAULTS_SINCE, copy.clone());
                assert_eq!(defaults_of(&merged), defaults_of(&full));
                assert_eq!(factory_of(&merged, &p), factory_of(&full, &p));
            }
        }

        async fn seeded_alone(p: &Project) -> (tempfile::TempDir, Arc<Coordinator>) {
            let (dir, coordinator) = seeded_with(std::slice::from_ref(p));
            for edit in [
                set_defaults(defaults("bot", true, Priority::High)),
                edit_of(p, factory(&["bot"], true, Priority::High, Follows::ALL)),
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            (dir, coordinator)
        }

        #[tokio::test]
        async fn a_fleet_save_that_names_no_defaults_keeps_the_ones_held() {
            let p = on_github(7, "p");
            for speaks in [BEFORE_DEFAULTS, PROJECT_DEFAULTS_SINCE] {
                let (_dir, coordinator) = seeded_alone(&p).await;
                let held = coordinator.held().await.unwrap();
                let peer = MachineId::random();
                lock(&coordinator.speaks).insert(peer, speaks);
                coordinator
                    .edit_from(
                        Some(peer),
                        Instant::now(),
                        EditId::random(),
                        set_fleet(&held, |settings| {
                            settings.max_runs = 4;
                            settings.project_defaults = None;
                        }),
                    )
                    .await
                    .unwrap();
                let after = coordinator.held().await.unwrap();
                assert_eq!(fleet_of(&after).max_runs, 4);
                assert_eq!(defaults_of(&after), defaults_of(&held));
                assert_eq!(factory_of(&after, &p), factory_of(&held, &p));
            }
        }

        #[test]
        fn a_fleet_with_no_enabled_factory_seeds_disabled() {
            let mut held = base();
            held.projects.clear();
            assert_eq!(
                seeded_defaults(&held),
                defaults("", false, Priority::Normal)
            );
        }

        #[test]
        fn a_project_whose_director_is_the_new_default_login_does_not_start_to_follow_it() {
            let p = on_github(7, "p");
            let q = on_github(8, "q");
            let director_only = ProjectFactory {
                director: "Boss".into(),
                ..ProjectFactory::default()
            };
            let boss = defaults("boss", true, Priority::Normal);
            let held = held_with(
                &[(p.clone(), director_only.clone())],
                defaults("bot", true, Priority::Normal),
            );
            let mut unseeded = base();
            unseeded.projects = vec![p.clone(), q.clone()];
            unseeded.project_factory = BTreeMap::from([
                (p.id, director_only),
                (
                    q.id,
                    factory(&["boss"], true, Priority::Normal, Follows::default()),
                ),
            ]);
            assert_eq!(seeded_defaults(&unseeded), boss);
            for held in [held, unseeded] {
                let next = numbered(&held, &set_defaults(boss.clone()), id(A));
                let stored = factory_of(&next, &p);
                assert!(stored.logins.is_empty(), "{stored:?}");
                assert!(!stored.follows.login, "{stored:?}");
            }
        }

        #[tokio::test]
        async fn seeding_keeps_a_fleet_setting_a_peers_copy_brings_while_it_waits() {
            let (_dir, coordinator, _, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
            let peer = coordinator
                .peers
                .online()
                .into_iter()
                .find(|id| *id != coordinator.me)
                .unwrap();
            let held = {
                let mut store = lock(&coordinator.store);
                let mut settings = store.settings().unwrap();
                settings.priority = vec![coordinator.me, peer];
                settings.seq += 1;
                store.apply_settings(settings.clone()).unwrap();
                settings
            };
            let seeding = tokio::spawn({
                let coordinator = Arc::clone(&coordinator);
                async move { coordinator.keep_project_defaults().await }
            });
            tokio::time::sleep(STEP * 2).await;
            assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
            let paused = numbered(
                &held,
                &Edit::SetFactory {
                    settings: FactorySettings {
                        paused: true,
                        max_runs: 1,
                        ..FactorySettings::default()
                    },
                },
                peer,
            );
            coordinator
                .take_settings(peer, PROJECT_DEFAULTS_SINCE, paused)
                .await
                .unwrap();
            if !seeding.await.unwrap().unwrap() {
                assert!(coordinator.keep_project_defaults().await.unwrap());
            }
            let after = coordinator.held().await.unwrap();
            assert!(defaults_of(&after).is_some());
            assert!(fleet_of(&after).paused);
            assert_eq!(fleet_of(&after).max_runs, 1);
        }

        #[tokio::test]
        async fn a_machine_that_does_not_act_seeds_nothing_and_renumbers_no_follower() {
            let (_dir, coordinator, acting, mut there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
            assert!(!coordinator.keep_project_defaults().await.unwrap());
            assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
            assert!(sent_edits(&mut there).is_empty());

            let held = coordinator.held().await.unwrap();
            let mut theirs = numbered(
                &held,
                &set_defaults(defaults("bot", true, Priority::High)),
                acting,
            );
            coordinator
                .take_settings(acting, PROJECT_DEFAULTS_SINCE, theirs.clone())
                .await
                .unwrap();
            let held = coordinator.held().await.unwrap();
            let director = ProjectFactory {
                director: "chief".into(),
                ..factory_of(&held, &portal())
            };
            theirs = numbered(&theirs, &edit_of(&portal(), director), acting);
            let unlike = theirs.project_factory.get_mut(&portal().id).unwrap();
            unlike.follows = priority_only();
            theirs.own_stamps.insert(
                portal().id,
                Stamp {
                    seq: theirs.seq,
                    by: acting,
                },
            );
            unlike.priority = Priority::Normal;
            let seq = theirs.seq;
            coordinator
                .take_settings(acting, PROJECT_DEFAULTS_SINCE, theirs)
                .await
                .unwrap();
            assert!(coordinator.keep_project_defaults().await.unwrap());
            let after = coordinator.held().await.unwrap();
            assert_eq!(factory_of(&after, &portal()).follows, priority_only());
            assert_eq!(factory_of(&after, &portal()).priority, Priority::Normal);
            assert_eq!(after.seq, seq);
            assert!(
                after
                    .stamps
                    .values()
                    .all(|stamp| stamp.by != coordinator.me)
            );
        }

        #[tokio::test]
        async fn a_default_login_a_follower_cannot_act_as_is_refused_whole_and_names_it() {
            for (login, why) in [
                (
                    "boss",
                    "would have its Director login boss as a factory login",
                ),
                ("", "would have its factory on with no login"),
            ] {
                let p = on_github(7, "portal");
                let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
                for edit in [
                    set_defaults(defaults("bot", true, Priority::Normal)),
                    edit_of(
                        &p,
                        ProjectFactory {
                            director: "boss".into(),
                            ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
                        },
                    ),
                ] {
                    coordinator
                        .edit_from(None, Instant::now(), EditId::random(), edit)
                        .await
                        .unwrap();
                }
                let before = coordinator.held().await.unwrap();
                let made = coordinator
                    .edit_from(
                        None,
                        Instant::now(),
                        EditId::random(),
                        set_defaults(defaults(login, true, Priority::Normal)),
                    )
                    .await;
                let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
                    panic!("{login:?}: {made:?}");
                };
                assert_eq!(field.as_deref(), Some("project_defaults"));
                assert!(
                    reason.contains("\"portal\"") && reason.contains(why),
                    "{reason}"
                );
                assert_eq!(coordinator.held().await.unwrap().seq, before.seq);
            }
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass the project defaults on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: the project defaults need protocol \
                 {PROJECT_DEFAULTS_SINCE}"
            )
        }

        #[tokio::test]
        async fn a_save_of_a_default_a_flag_or_a_followed_value_while_an_older_machine_acts_is_refused()
         {
            let held_follows = Follows {
                priority: true,
                ..Follows::default()
            };
            let builder = |priority, follows| ProjectFactory {
                priority,
                follows,
                ..super::director_login_older::factory(&["builder"], "", "boss")
            };
            for edit in [
                set_defaults(defaults("bot", true, Priority::High)),
                edit_of(&portal(), builder(Priority::Normal, Follows::ALL)),
                edit_of(&portal(), builder(Priority::Low, held_follows)),
            ] {
                let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_DEFAULTS).await;
                {
                    let mut store = lock(&coordinator.store);
                    let mut settings = store.settings().unwrap();
                    settings
                        .project_factory
                        .insert(portal().id, builder(Priority::Normal, held_follows));
                    settings.seq += 1;
                    store.apply_settings(settings).unwrap();
                }
                let made = coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit.clone())
                    .await;
                let Err(CoordinatorError::Refused { reason, .. }) = made else {
                    panic!("{edit:?}: {made:?}");
                };
                assert!(
                    reason.ends_with(&refusal_text(acting, BEFORE_DEFAULTS)),
                    "{reason}"
                );
                assert!(sent_edits(&mut there).is_empty());
            }
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_DEFAULTS);
            let mut held = base();
            held.projects = vec![portal()];
            held.project_factory
                .insert(portal().id, builder(Priority::Normal, held_follows));
            let edit = edit_of(
                &portal(),
                ProjectFactory {
                    paused: true,
                    ..builder(Priority::Normal, held_follows)
                },
            );
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                None
            );
        }

        #[tokio::test]
        async fn a_default_change_a_follower_cannot_take_is_refused_whole_and_names_it() {
            let (p, q) = (on_github(7, "portal"), on_github(8, "quay"));
            let (_dir, coordinator) = alone();
            let mut held = held_with(
                &[
                    (
                        p.clone(),
                        factory(&["bot"], true, Priority::Normal, Follows::ALL),
                    ),
                    (
                        q.clone(),
                        factory(&["bot"], true, Priority::Normal, Follows::ALL),
                    ),
                ],
                defaults("bot", true, Priority::Normal),
            );
            held.machines.clear();
            held.priority = vec![coordinator.me];
            held.project_host.insert(q.id, project_host("tpl"));
            lock(&coordinator.store).apply_settings(held).unwrap();
            let before = coordinator.held().await.unwrap();
            let made = coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    set_defaults(defaults("new-bot", true, Priority::Normal)),
                )
                .await;
            let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
                panic!("{made:?}");
            };
            assert_eq!(field.as_deref(), Some("project_defaults"));
            assert!(reason.contains("\"quay\""), "{reason}");
            let after = coordinator.held().await.unwrap();
            assert_eq!(after.seq, before.seq);
            assert_eq!(factory_of(&after, &p).logins, vec!["bot".to_owned()]);

            let local = project(9, "local");
            let (_dir, coordinator) = seeded_with(std::slice::from_ref(&local));
            for edit in [
                set_defaults(defaults("bot", false, Priority::Normal)),
                edit_of(
                    &local,
                    factory(&["bot"], false, Priority::Normal, Follows::ALL),
                ),
            ] {
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
            }
            let made = coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    set_defaults(defaults("bot", true, Priority::Normal)),
                )
                .await;
            let Err(CoordinatorError::Conflict { reason, .. }) = made else {
                panic!("{made:?}");
            };
            assert!(reason.contains("\"local\""), "{reason}");
        }

        fn unsound(project: &Project, factory: &ProjectFactory) -> bool {
            let turned_on = factory.on && !project.repo.starts_with("https://github.com/");
            (factory.on && factory.logins.is_empty())
                || turned_on
                || crate::secrets::lists_login(&factory.logins, &factory.director)
        }

        #[test]
        fn two_changes_made_apart_never_leave_a_project_with_a_login_or_a_switch_it_cannot_take() {
            let p = on_github(7, "p");
            let local = project(3, "local");
            let off = ProjectFactory {
                on: false,
                ..factory(&["bot"], false, Priority::Normal, Follows::ALL)
            };
            let only_login = Follows {
                login: true,
                ..Follows::default()
            };
            let was = defaults("bot", false, Priority::Normal);
            let cases = [
                (
                    "the new default is the Director login",
                    &p,
                    off.clone(),
                    defaults("boss", false, Priority::Normal),
                    ProjectFactory {
                        director: "boss".into(),
                        ..off.clone()
                    },
                ),
                (
                    "the default goes blank as the project is turned on",
                    &p,
                    off.clone(),
                    defaults("", false, Priority::Normal),
                    factory(&["bot"], true, Priority::Normal, only_login),
                ),
                (
                    "the default turns on as a repo it cannot be on for is saved",
                    &local,
                    ProjectFactory {
                        follows: only_login,
                        ..off.clone()
                    },
                    defaults("bot", true, Priority::Normal),
                    off.clone(),
                ),
            ];
            for (why, project, stored, now, sent) in cases {
                let held = held_with(&[(project.clone(), stored)], was.clone());
                for (first, second) in [(id(A), id(B)), (id(B), id(A))] {
                    let edited = numbered(&held, &edit_of(project, sent.clone()), first);
                    let changed = numbered(&held, &set_defaults(now.clone()), second);
                    for (mine, theirs) in [(&edited, &changed), (&changed, &edited)] {
                        let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
                        let settled = normalized(&met, id(A)).unwrap_or(met);
                        let kept = factory_of(&settled, project);
                        assert!(!unsound(project, &kept), "{why}: {kept:?}");
                        assert_eq!(kept.clone().followed(&now), kept, "{why}");
                        assert_eq!(normalized(&settled, id(A)), None, "{why}");
                    }
                }
            }
        }

        #[test]
        fn a_project_turned_off_stays_off_when_the_login_named_with_it_cannot_be_kept() {
            let p = on_github(7, "p");
            let held = held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], true, Priority::Normal, Follows::ALL),
                )],
                defaults("bot", true, Priority::Normal),
            );
            let only_priority = Follows {
                priority: true,
                ..Follows::default()
            };
            let turned_off = ProjectFactory {
                paused: true,
                ..factory(&["boss"], true, Priority::Normal, only_priority)
            };
            let directed = ProjectFactory {
                director: "boss".into(),
                ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
            };
            let off = numbered(&held, &edit_of(&p, turned_off), id(B));
            let director = numbered(&held, &edit_of(&p, directed), id(A));
            for (mine, theirs) in [(&off, &director), (&director, &off)] {
                let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
                let settled = normalized(&met, id(A)).unwrap_or(met);
                let kept = factory_of(&settled, &p);
                assert!(kept.paused, "{kept:?}");
                assert_eq!(kept.logins, vec!["bot".to_owned()]);
                assert_eq!(kept.director, "boss");
                assert!(!kept.follows.on);
            }
        }

        #[test]
        fn an_older_peers_overwritten_factory_keeps_the_defaults_each_side_had() {
            let stored = defaults("ops", true, Priority::Low);
            let lost = defaults("bot", false, Priority::High);
            let side = |defaults: &ProjectDefaults| {
                Some(SettingValue::Factory(FactorySettings {
                    project_defaults: Some(defaults.clone()),
                    ..FactorySettings::default()
                }))
            };
            let lost_stamp = Stamp { seq: 1, by: id(B) };
            let mut held = held_with(&[], stored.clone());
            held.overwritten.insert(
                SettingKey::Factory,
                Overwritten {
                    kept: side(&stored),
                    lost: side(&lost),
                    lost_stamp,
                },
            );
            held.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp { seq: 2, by: id(A) },
            );
            let sides = |settings: &SharedSettings| {
                let item = &settings.overwritten[&SettingKey::Factory];
                [&item.kept, &item.lost].map(|value| match value {
                    Some(SettingValue::Factory(factory)) => factory.project_defaults.clone(),
                    other => panic!("{other:?}"),
                })
            };
            let mut echo = held.for_protocol(BEFORE_DEFAULTS);
            let item = echo.overwritten.get_mut(&SettingKey::Factory).unwrap();
            for value in [&mut item.kept, &mut item.lost] {
                if let Some(SettingValue::Factory(factory)) = value {
                    factory.project_defaults = None;
                }
            }
            let out = with_copy(&held, BEFORE_DEFAULTS, echo.clone());
            assert_eq!(sides(&out), [Some(stored.clone()), Some(lost)]);

            let mut other = echo;
            other.seq += 1;
            other
                .overwritten
                .get_mut(&SettingKey::Factory)
                .unwrap()
                .lost_stamp
                .seq = 2;
            other.stamps.insert(
                StampKey::Overwritten(SettingKey::Factory),
                Stamp {
                    seq: other.seq,
                    by: id(B),
                },
            );
            let out = with_copy(&held, BEFORE_DEFAULTS, other);
            assert_eq!(out.overwritten[&SettingKey::Factory].lost_stamp.seq, 2);
            assert_eq!(sides(&out), [Some(stored.clone()), Some(stored)]);
        }

        #[test]
        fn a_turn_on_made_as_the_default_login_went_blank_stays_on_as_the_login_it_had() {
            let p = on_github(7, "p");
            let held = held_with(
                &[(
                    p.clone(),
                    factory(&["bot"], false, Priority::Normal, Follows::ALL),
                )],
                defaults("bot", false, Priority::Normal),
            );
            let only_login = Follows {
                login: true,
                ..Follows::default()
            };
            let turn_on = edit_of(&p, factory(&["bot"], true, Priority::Normal, only_login));
            let blank = set_defaults(defaults("", false, Priority::Normal));
            for (first, second) in [(id(A), id(B)), (id(B), id(A))] {
                let edited = numbered(&held, &turn_on, first);
                let changed = numbered(&held, &blank, second);
                for (mine, theirs) in [(&edited, &changed), (&changed, &edited)] {
                    let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
                    let settled = normalized(&met, id(A)).unwrap_or(met);
                    let kept = factory_of(&settled, &p);
                    assert!(kept.enabled(), "{first:?}: {kept:?}");
                    assert_eq!(kept.logins, ["bot"], "{first:?}");
                }
            }
        }

        #[test]
        fn a_project_keeps_its_own_login_when_the_default_it_follows_is_one_it_cannot_take() {
            let p = on_github(7, "p");
            let on = ProjectFactory {
                director: "boss".into(),
                ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
            };
            for login in ["boss", ""] {
                let mut held = held_with(
                    &[(p.clone(), on.clone())],
                    defaults("bot", true, Priority::Normal),
                );
                held.factory.as_mut().unwrap().project_defaults =
                    Some(defaults(login, true, Priority::Low));
                let settled = normalized(&held, id(A)).unwrap();
                let follows = Follows {
                    login: false,
                    ..Follows::ALL
                };
                assert_eq!(
                    factory_of(&settled, &p),
                    ProjectFactory {
                        follows,
                        priority: Priority::Low,
                        ..on.clone()
                    },
                    "{login:?}"
                );
                assert_eq!(settled.own_stamps[&p.id].seq, settled.seq);
            }
        }

        struct Rng(u64);

        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }

            fn below(&mut self, n: u64) -> u64 {
                self.next() % n
            }

            fn coin(&mut self) -> bool {
                self.below(2) == 0
            }

            fn priority(&mut self) -> Priority {
                [Priority::High, Priority::Normal, Priority::Low][self.below(3) as usize]
            }

            fn login(&mut self) -> &'static str {
                ["", "bot", "other"][self.below(3) as usize]
            }
        }

        #[test]
        fn every_follower_holds_its_default_after_any_save_merge_or_seeding() {
            let projects = [on_github(1, "a"), on_github(2, "b"), project(3, "c")];
            for seed in 1..=40_u64 {
                let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let mut held = base();
                held.projects = projects.to_vec();
                for step in 0..30 {
                    let by = if rng.coin() { id(A) } else { id(B) };
                    let project = &projects[rng.below(3) as usize];
                    held = match rng.below(6) {
                        0 if defaults_of(&held).is_none() => merge::seeded(&held, by),
                        0 | 1 => {
                            let set = defaults(rng.login(), rng.coin(), rng.priority());
                            numbered(&held, &set_defaults(set), by)
                        }
                        2 => {
                            let follows = Follows {
                                login: rng.coin(),
                                on: rng.coin(),
                                priority: rng.coin(),
                            };
                            let login = rng.login();
                            let value = ProjectFactory {
                                director: ["", "bot", "boss"][rng.below(3) as usize].into(),
                                ..factory(
                                    &[login]
                                        .into_iter()
                                        .filter(|l| !l.is_empty())
                                        .collect::<Vec<_>>(),
                                    rng.coin(),
                                    rng.priority(),
                                    follows,
                                )
                            };
                            if unsound(project, &value) {
                                continue;
                            }
                            numbered(&held, &edit_of(project, value), by)
                        }
                        3 => {
                            let value =
                                factory(&["other"], rng.coin(), rng.priority(), Follows::default());
                            if unsound(project, &value) {
                                continue;
                            }
                            let older = copy_edited_on_b(&held, project, value);
                            let speaks = BTreeMap::from([
                                (id(A), PROJECT_DEFAULTS_SINCE),
                                (id(B), BEFORE_DEFAULTS),
                            ]);
                            let (merged, _) =
                                with_copy_among(&held, BEFORE_DEFAULTS, older, &speaks);
                            normalized(&merged, id(A)).unwrap_or(merged)
                        }
                        4 => {
                            let on = rng.coin();
                            let value = ProjectFactory {
                                director: ["", "bot"][rng.below(2) as usize].into(),
                                ..factory(&["other"], on, rng.priority(), Follows::ALL)
                            };
                            if unsound(project, &value) {
                                continue;
                            }
                            let set = defaults(rng.login(), rng.coin(), rng.priority());
                            let mine = numbered(&held, &edit_of(project, value), id(A));
                            let theirs = numbered(&held, &set_defaults(set), id(B));
                            let merged = with_copy(&mine, PROJECT_DEFAULTS_SINCE, theirs);
                            normalized(&merged, id(A)).unwrap_or(merged)
                        }
                        _ => {
                            let set = defaults(rng.login(), rng.coin(), rng.priority());
                            let theirs = numbered(&held, &set_defaults(set), id(B));
                            let merged = with_copy(&held, PROJECT_DEFAULTS_SINCE, theirs);
                            normalized(&merged, id(A)).unwrap_or(merged)
                        }
                    };
                    for (project, factory) in &held.project_factory {
                        let at = projects.iter().find(|p| p.id == *project).unwrap();
                        assert!(
                            !unsound(at, factory),
                            "seed {seed} step {step}: {project} {factory:?}"
                        );
                        if let Some(defaults) = defaults_of(&held) {
                            assert_eq!(
                                factory.clone().followed(defaults),
                                *factory,
                                "seed {seed} step {step}: {project}"
                            );
                        }
                    }
                }
            }
        }
    }

    mod edits_that_keep_the_rest {
        use foundry_proto::factory::{Priority, ProjectFactory};
        use foundry_proto::messages::{DIRECTOR_SETTINGS_SINCE, QUEUE_RECORD_SINCE};

        use super::director_login_older::{acting_peer, edit_of, factory, portal, sent_edits};
        use super::*;

        const KEEPS_THE_REST: KeptFactory = KeptFactory {
            machines: true,
            director: true,
            priority: true,
            logins: false,
            model: true,
            effort: true,
            follows: Follows::ALL,
        };

        const KEEPS_LOGINS: KeptFactory = KeptFactory {
            machines: false,
            director: false,
            priority: false,
            logins: true,
            model: false,
            effort: false,
            follows: Follows {
                login: false,
                on: false,
                priority: false,
            },
        };

        fn paused(factory: ProjectFactory) -> ProjectFactory {
            ProjectFactory {
                paused: true,
                ..factory
            }
        }

        fn rest(machine: u128, director: &str, priority: Priority) -> ProjectFactory {
            ProjectFactory {
                machines: BTreeSet::from([id(machine)]),
                director: director.into(),
                priority,
                ..factory(&["builder"], "", "boss")
            }
        }

        fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory,
                fields: Vec::new(),
                keeps,
            }
        }

        #[tokio::test]
        async fn a_save_takes_the_machines_the_director_and_the_priority_it_does_not_name_from_what_is_held()
         {
            let nothing = KeptFactory::default();
            for from in [None, Some(Some(QUEUE_RECORD_SINCE)), Some(None)] {
                for edit_id in [None, Some(EditId::random())] {
                    for (keeps, stored) in [
                        (nothing, rest(B, "other", Priority::Normal)),
                        (
                            KeptFactory {
                                machines: true,
                                ..nothing
                            },
                            rest(A, "other", Priority::Normal),
                        ),
                        (
                            KeptFactory {
                                director: true,
                                ..nothing
                            },
                            rest(B, "chief", Priority::Normal),
                        ),
                        (
                            KeptFactory {
                                priority: true,
                                ..nothing
                            },
                            rest(B, "other", Priority::High),
                        ),
                        (KEEPS_THE_REST, rest(A, "chief", Priority::High)),
                    ] {
                        let (_dir, coordinator) = alone_with(&[portal()]);
                        let now = edit_of(rest(A, "chief", Priority::High));
                        coordinator
                            .edit_from(None, Instant::now(), EditId::random(), now)
                            .await
                            .unwrap();
                        let peer = from.map(|speaks| {
                            let peer = MachineId::random();
                            if let Some(speaks) = speaks {
                                lock(&coordinator.speaks).insert(peer, speaks);
                            }
                            peer
                        });
                        let stale = paused(rest(B, "other", Priority::Normal));
                        coordinator
                            .number_with(edit_id, peer, &keeping(keeps, stale), &mut None)
                            .await
                            .map_err(|_| "not numbered")
                            .unwrap();
                        assert_eq!(
                            *portal_of(&coordinator.held().await.unwrap()),
                            paused(stored),
                            "{from:?} {edit_id:?} {keeps:?}"
                        );
                    }
                }
            }
        }

        #[tokio::test]
        async fn a_save_that_keeps_the_rest_goes_on_to_the_acting_machine_with_what_is_held() {
            let (_dir, coordinator, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
            let held = coordinator.held().await.unwrap();
            let now = edit_of(rest(A, "chief", Priority::High));
            lock(&coordinator.store)
                .apply_settings(numbered(&held, &now, id(A)))
                .unwrap();
            let stale = paused(rest(B, "other", Priority::Normal));
            let edit = keeping(KEEPS_THE_REST, stale);
            let sent = sent_on(&coordinator, &mut there, None, edit).await;
            let filled = paused(rest(A, "chief", Priority::High));
            assert_eq!(sent, keeping(KEEPS_THE_REST, filled));
        }

        #[tokio::test]
        async fn a_save_that_makes_the_director_it_keeps_a_factory_login_is_refused_on_the_director()
         {
            let with = |logins: &[&str], director: &str| ProjectFactory {
                logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                ..rest(A, director, Priority::Normal)
            };
            let (_dir, coordinator) = alone_with(&[portal()]);
            let now = edit_of(with(&["builder"], "chief"));
            coordinator
                .edit_from(None, Instant::now(), EditId::random(), now)
                .await
                .unwrap();
            let edit = keeping(KEEPS_THE_REST, with(&["builder", "Chief"], ""));
            let refused = coordinator
                .edit_from(None, Instant::now(), EditId::random(), edit)
                .await;
            let Err(CoordinatorError::Conflict { reason, field, .. }) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(field.as_deref(), Some(field::DIRECTOR));
            assert!(
                reason.contains("keeps the project's Director login"),
                "{reason}"
            );
            assert!(!reason.contains("protocol"), "{reason}");
            let held = coordinator.held().await.unwrap();
            assert_eq!(*portal_of(&held), with(&["builder"], "chief"));

            let clash = edit_of(with(&["builder", "chief"], "chief"));
            lock(&coordinator.store)
                .apply_settings(numbered(&held, &clash, coordinator.me))
                .unwrap();
            let edit = keeping(KEEPS_THE_REST, paused(with(&["Chief", "builder"], "")));
            coordinator
                .edit_from(None, Instant::now(), EditId::random(), edit)
                .await
                .unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(
                *portal_of(&held),
                paused(with(&["Chief", "builder"], "chief"))
            );
        }

        fn acting_as(logins: &[&str], director: &str) -> ProjectFactory {
            ProjectFactory {
                logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                ..rest(A, director, Priority::Normal)
            }
        }

        async fn holds(factory: &ProjectFactory) -> (tempfile::TempDir, Arc<Coordinator>) {
            let (dir, coordinator) = alone_with(&[portal()]);
            coordinator
                .edit_from(
                    None,
                    Instant::now(),
                    EditId::random(),
                    edit_of(factory.clone()),
                )
                .await
                .unwrap();
            (dir, coordinator)
        }

        #[tokio::test]
        async fn a_save_that_names_one_login_keeps_the_logins_held_when_it_is_the_first_of_them() {
            for (held, sent, stored) in [
                (&["builder", "second"][..], &["Builder"][..], None),
                (&["builder", "second"], &["builder", "third"], None),
                (&["other", "second"], &["builder"], Some(&["builder"][..])),
                (
                    &["other", "second"],
                    &["builder", "third"],
                    Some(&["builder"]),
                ),
                (&[], &["builder", "third"], Some(&["builder"])),
            ] {
                let now = acting_as(held, "");
                let (_dir, coordinator) = holds(&now).await;
                let edit = keeping(KEEPS_LOGINS, paused(acting_as(sent, "")));
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
                assert_eq!(
                    *portal_of(&coordinator.held().await.unwrap()),
                    paused(acting_as(stored.unwrap_or(held), "")),
                    "{held:?} {sent:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_save_that_names_a_director_who_is_one_of_the_logins_it_keeps_is_refused() {
            for (held, director, refused) in [
                ("", "Second", true),
                ("other", "second", true),
                ("Second", "second", false),
            ] {
                let now = acting_as(&["builder", "second"], "");
                let (_dir, coordinator) = holds(&now).await;
                let mut settings = coordinator.held().await.unwrap();
                settings.seq += 1;
                let factory = settings.project_factory.get_mut(&portal().id).unwrap();
                factory.director = held.into();
                let now = factory.clone();
                lock(&coordinator.store).apply_settings(settings).unwrap();
                let edit = keeping(KEEPS_LOGINS, paused(acting_as(&["builder"], director)));
                let made = coordinator
                    .edit_from(None, Instant::now(), EditId::random(), edit)
                    .await;
                let stored = coordinator.held().await.unwrap();
                if !refused {
                    made.unwrap();
                    let both = paused(acting_as(&["builder", "second"], director));
                    assert_eq!(*portal_of(&stored), both);
                    continue;
                }
                let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
                    panic!("{held:?} {director:?}: {made:?}");
                };
                assert_eq!(field.as_deref(), Some(field::DIRECTOR));
                assert!(
                    reason.contains("keeps the project's factory logins"),
                    "{reason}"
                );
                assert_eq!(*portal_of(&stored), now);
            }
        }

        async fn passed_on(
            coordinator: &Arc<Coordinator>,
            peer: MachineId,
            edit: Edit,
        ) -> Result<(), CoordinatorError> {
            let queued = Queued::new(coordinator, peer, None).unwrap();
            coordinator.pass_on(&queued, Instant::now(), edit).await
        }

        #[tokio::test]
        async fn an_edit_with_no_id_that_breaks_a_kept_setting_is_dropped_with_its_reason() {
            let now = acting_as(&["builder"], "chief");
            let clash = keeping(KEEPS_THE_REST, acting_as(&["builder", "Chief"], ""));
            let (_dir, alone) = holds(&now).await;
            let (_dir, not_acting, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
            let held = not_acting.held().await.unwrap();
            lock(&not_acting.store)
                .apply_settings(numbered(&held, &edit_of(now.clone()), id(A)))
                .unwrap();
            for coordinator in [&alone, &not_acting] {
                let made = passed_on(coordinator, MachineId::random(), clash.clone()).await;
                let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
                    panic!("{made:?}");
                };
                assert_eq!(field.as_deref(), Some(field::DIRECTOR));
                assert!(
                    reason.contains("keeps the project's Director login"),
                    "{reason}"
                );
                assert_eq!(*portal_of(&coordinator.held().await.unwrap()), now);
            }
            assert_eq!(sent_edits(&mut there), []);
        }

        #[tokio::test]
        async fn an_edit_with_no_id_from_an_older_peer_keeps_the_settings_that_peer_does_not_know()
        {
            let now = rest(A, "chief", Priority::High);
            let sent = paused(ProjectFactory {
                machines: BTreeSet::new(),
                director: String::new(),
                ..now.clone()
            });
            let (_dir, alone) = holds(&now).await;
            let older = MachineId::random();
            lock(&alone.speaks).insert(older, DIRECTOR_SETTINGS_SINCE - 1);
            passed_on(&alone, older, edit_of(sent.clone()))
                .await
                .unwrap();
            let held = alone.held().await.unwrap();
            assert_eq!(*portal_of(&held), paused(now.clone()));

            let (_dir, coordinator, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
            let held = coordinator.held().await.unwrap();
            lock(&coordinator.store)
                .apply_settings(numbered(&held, &edit_of(now.clone()), id(A)))
                .unwrap();
            lock(&coordinator.speaks).insert(older, DIRECTOR_SETTINGS_SINCE - 1);
            passed_on(&coordinator, older, edit_of(sent)).await.unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            let edits = loop {
                let edits = sent_edits(&mut there);
                if !edits.is_empty() {
                    break edits;
                }
                assert!(Instant::now() < until, "the edit is never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            let both = KeptFactory {
                machines: true,
                director: true,
                model: true,
                effort: true,
                follows: Follows::ALL,
                ..KeptFactory::default()
            };
            assert_eq!(edits, [keeping(both, paused(now.clone()))]);
        }

        async fn sent_on(
            coordinator: &Arc<Coordinator>,
            there: &mut Conn,
            from: Option<MachineId>,
            edit: Edit,
        ) -> Edit {
            let running = Arc::clone(coordinator);
            let task = tokio::spawn(async move {
                running
                    .edit_from(from, Instant::now(), EditId::random(), edit)
                    .await
            });
            let until = Instant::now() + Duration::from_secs(5);
            let edit = loop {
                if let Some(edit) = sent_edits(there).pop() {
                    break edit;
                }
                assert!(!task.is_finished(), "the save ended unsent");
                assert!(Instant::now() < until, "the save was never sent on");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            task.abort();
            edit
        }

        fn portal_of(settings: &SharedSettings) -> &ProjectFactory {
            &settings.project_factory[&portal().id]
        }
    }

    mod merge_queue_older {
        use foundry_proto::factory::{MergeQueue, ProjectFactory, ProjectQueue};
        use foundry_proto::messages::{
            ALLOWED_MACHINES_SINCE, DIRECTOR_SETTINGS_SINCE, QUEUE_RECORD_SINCE,
        };

        use super::director_login_older::{acting_peer, edit_of, factory, portal, sent_edits};
        use super::*;

        const BEFORE_QUEUE: u16 = QUEUE_RECORD_SINCE - 1;

        fn queued(merge_queue: MergeQueue) -> ProjectFactory {
            ProjectFactory {
                merge_queue,
                release_manager: false,
                ..factory(&["builder"], "", "boss")
            }
        }

        fn chosen(factory: ProjectFactory) -> Edit {
            naming(
                &[ProjectFactory::MERGE_QUEUE, ProjectFactory::RELEASE_MANAGER],
                factory,
            )
        }

        fn naming(names: &[&str], factory: ProjectFactory) -> Edit {
            Edit::SetProjectFactory {
                project: portal().id,
                factory,
                fields: names.iter().map(|name| (*name).to_owned()).collect(),
                keeps: KeptFactory::default(),
            }
        }

        fn unqueued() -> ProjectFactory {
            factory(&["builder"], "", "boss")
        }

        fn paused(mut from: ProjectFactory) -> ProjectFactory {
            from.paused = true;
            from
        }

        fn off(mut from: ProjectFactory) -> ProjectFactory {
            from.on = false;
            from
        }

        fn queue_of(factory: &ProjectFactory) -> (MergeQueue, bool) {
            (factory.merge_queue, factory.release_manager)
        }

        fn at(settings: &SharedSettings) -> &ProjectFactory {
            &settings.project_factory[&portal().id]
        }

        fn stamp_of(settings: &SharedSettings) -> Stamp {
            settings.stamps[&StampKey::Setting(SettingKey::ProjectFactory(portal().id))]
        }

        fn in_queue() -> SharedSettings {
            numbered(&base(), &chosen(queued(MergeQueue::Press)), id(A))
        }

        fn queue_key() -> SettingKey {
            SettingKey::ProjectQueue(portal().id)
        }

        fn queue_stamp(settings: &SharedSettings) -> Stamp {
            let key = StampKey::Setting(queue_key());
            settings.stamps.get(&key).copied().unwrap_or(Stamp::NONE)
        }

        fn as_older(settings: &SharedSettings) -> SharedSettings {
            settings.for_protocol(BEFORE_QUEUE)
        }

        fn from_older(
            held: &SharedSettings,
            copy: SharedSettings,
        ) -> (SharedSettings, BTreeSet<SettingKey>) {
            let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), BEFORE_QUEUE)]);
            with_copy_among(held, BEFORE_QUEUE, copy, &speaks)
        }

        #[tokio::test]
        async fn a_factory_edit_from_a_peer_below_the_queue_keeps_the_held_queue_and_release_manager()
         {
            let sent = paused(unqueued());
            for (speaks, edit, expected) in [
                (
                    Some(BEFORE_QUEUE),
                    edit_of(sent.clone()),
                    (MergeQueue::Press, false),
                ),
                (None, edit_of(sent.clone()), (MergeQueue::Press, false)),
                (
                    Some(QUEUE_RECORD_SINCE),
                    chosen(sent.clone()),
                    (MergeQueue::Off, true),
                ),
                (None, chosen(sent), (MergeQueue::Off, true)),
            ] {
                let (_dir, coordinator) = alone_with(&[portal()]);
                coordinator
                    .edit_from(
                        None,
                        Instant::now(),
                        EditId::random(),
                        chosen(queued(MergeQueue::Press)),
                    )
                    .await
                    .unwrap();
                let peer = MachineId::random();
                if let Some(speaks) = speaks {
                    lock(&coordinator.speaks).insert(peer, speaks);
                }
                coordinator
                    .edit_from(Some(peer), Instant::now(), EditId::random(), edit)
                    .await
                    .unwrap();
                let stored = coordinator.held().await.unwrap();
                assert!(at(&stored).paused, "{speaks:?}");
                assert_eq!(queue_of(at(&stored)), expected, "{speaks:?}");
            }
        }

        #[tokio::test]
        async fn a_save_that_changes_the_queue_or_the_release_manager_is_not_sent_to_an_older_acting_machine()
         {
            let unmanaged = ProjectFactory {
                release_manager: false,
                ..unqueued()
            };
            let on = ProjectFactory {
                merge_queue: MergeQueue::Auto,
                ..unqueued()
            };
            let on_with_another_director = ProjectFactory {
                director: "another-director".into(),
                ..on.clone()
            };
            for sent in [unmanaged, on, on_with_another_director] {
                let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_QUEUE).await;
                let made = coordinator
                    .edit_from(None, Instant::now(), EditId::random(), chosen(sent))
                    .await;
                let Err(CoordinatorError::Refused { reason, field }) = made else {
                    panic!("{made:?}");
                };
                assert!(
                    reason.ends_with(&format!(
                        "cannot pass a project's merge queue settings on to {acting}, the acting \
                         coordinator, which speaks protocol {BEFORE_QUEUE}: the merge queue \
                         settings need protocol {QUEUE_RECORD_SINCE}"
                    )),
                    "{reason}"
                );
                assert_eq!(field, None);
                assert!(sent_edits(&mut there).is_empty());
            }
        }

        #[test]
        fn a_save_that_leaves_the_queue_as_held_may_go_to_an_older_acting_machine() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_QUEUE);
            let held = in_queue();
            for (edit, uncarried) in [
                (chosen(paused(queued(MergeQueue::Press))), None),
                (edit_of(unqueued()), None),
                (chosen(unqueued()), Some(BEFORE_QUEUE)),
            ] {
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                    uncarried
                );
            }
            let new = chosen(unqueued());
            assert_eq!(
                coordinator.uncarried(id(B), &new, Held::of(&base(), &new)),
                None
            );
        }

        #[test]
        fn a_copy_from_a_peer_below_the_allowed_machines_keeps_the_list_and_the_queue() {
            const BEFORE_ALLOWED: u16 = ALLOWED_MACHINES_SINCE - 1;
            let listed = ProjectFactory {
                machines: [id(A)].into(),
                ..queued(MergeQueue::Press)
            };
            let held = numbered(&base(), &chosen(listed.clone()), id(A));
            for (speak, machines) in [
                (BEFORE_ALLOWED, listed.machines.clone()),
                (ALLOWED_MACHINES_SINCE, BTreeSet::new()),
            ] {
                let mut sent = as_older(&held);
                for factory in sent.project_factory.values_mut() {
                    factory.machines.clear();
                }
                let older = numbered(&sent, &edit_of(paused(unqueued())), id(B));
                let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), speak)]);
                let (out, refused) = with_copy_among(&held, speak, older, &speaks);
                assert!(refused.is_empty(), "{speak}: {refused:?}");
                assert!(at(&out).paused, "{speak}");
                assert_eq!(at(&out).machines, machines, "{speak}");
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false), "{speak}");
            }
        }

        #[test]
        fn a_newer_save_an_older_peer_numbered_keeps_the_held_queue_and_release_manager() {
            let held = in_queue();
            let older = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
            let (out, refused) = from_older(&held, older.clone());
            assert!(refused.is_empty(), "{refused:?}");
            assert!(at(&out).paused);
            assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
            assert_eq!(at(&out).director, "boss");
            assert_eq!(stamp_of(&out), stamp_of(&older));
        }

        #[test]
        fn a_copy_from_a_peer_with_the_director_but_not_the_queue_sets_the_director_it_says() {
            let held = in_queue();
            let mut sent = unqueued();
            sent.director = "newboss".into();
            let (out, _) = from_older(&held, numbered(&as_older(&held), &edit_of(sent), id(B)));
            assert_eq!(at(&out).director, "newboss");
            assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        }

        #[test]
        fn a_copy_from_a_peer_below_the_director_keeps_the_director_and_the_queue() {
            const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;
            let held = in_queue();
            let mut sent = paused(unqueued());
            sent.director.clear();
            let older = numbered(&as_older(&held), &edit_of(sent), id(B));
            let speaks = BTreeMap::from([(id(B), BEFORE_DIRECTOR)]);
            let (out, _) = with_copy_among(&held, BEFORE_DIRECTOR, older, &speaks);
            assert!(at(&out).paused);
            assert_eq!(at(&out).director, "boss");
            assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        }

        #[test]
        fn a_save_numbered_by_a_peer_at_the_queue_sets_the_queue_it_says() {
            let held = in_queue();
            let newer = numbered(&held, &chosen(unqueued()), id(B));
            let speaks = BTreeMap::from([(id(B), QUEUE_RECORD_SINCE)]);
            let (out, _) = with_copy_among(&held, QUEUE_RECORD_SINCE, newer, &speaks);
            assert_eq!(queue_of(at(&out)), (MergeQueue::Off, true));
        }

        #[test]
        fn an_overwritten_factory_an_older_peer_recorded_leaves_the_held_queue() {
            let held = in_queue();
            let key = SettingKey::ProjectFactory(portal().id);
            let mut older = as_older(&held);
            older.seq = held.seq + 1;
            let by_older = Stamp {
                seq: older.seq,
                by: id(B),
            };
            older
                .stamps
                .insert(StampKey::Overwritten(key.clone()), by_older);
            older.overwritten.insert(
                key.clone(),
                Overwritten {
                    kept: Some(SettingValue::ProjectFactory(paused(unqueued()))),
                    lost: Some(SettingValue::ProjectFactory(off(unqueued()))),
                    lost_stamp: by_older,
                },
            );
            older.seen.insert(id(B), older.seq);
            older.factory_seen.insert(id(B), older.seq);
            let (out, _) = from_older(&held, older);
            let item = &out.overwritten[&key];
            for side in [&item.kept, &item.lost] {
                let Some(SettingValue::ProjectFactory(side)) = side else {
                    panic!("{item:?}");
                };
                assert_eq!(queue_of(side), (MergeQueue::Off, true));
            }
            assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
            assert_eq!(queue_stamp(&out), queue_stamp(&held));
        }

        fn holding_an_item() -> SharedSettings {
            let mut held = in_queue();
            let by = id(A);
            held.stamps
                .insert(StampKey::Overwritten(queue_key()), Stamp { seq: 2, by });
            let sides = [queued(MergeQueue::Press), queued(MergeQueue::Auto)];
            let [kept, lost] = sides.map(|side| Some(SettingValue::ProjectQueue(side.queue())));
            let lost_stamp = Stamp { seq: 1, by };
            held.overwritten.insert(
                queue_key(),
                Overwritten {
                    kept,
                    lost,
                    lost_stamp,
                },
            );
            held
        }

        #[test]
        fn two_copies_that_have_seen_different_queue_choices_are_not_the_same() {
            let held = in_queue();
            let mut other_seen = held.clone();
            other_seen.queue_seen.insert(id(B), 3);
            assert!(!same_settings(&held, &other_seen));
            assert!(!same_settings(&other_seen, &held));
        }

        #[test]
        fn an_overwritten_queue_held_here_stays_when_an_older_peer_sends_the_settings_back() {
            let held = holding_an_item();
            let (out, _) = from_older(&held, as_older(&held));
            assert_eq!(out, held);
        }

        #[test]
        fn an_unseen_queue_change_behind_an_older_peer_is_taken_once_a_newer_one_sends_it() {
            let stale = in_queue();
            let changed = after(
                &stale,
                A,
                &[
                    chosen(queued(MergeQueue::Auto)),
                    edit_of(paused(unqueued())),
                ],
            );
            let (at_c, refused) = from_older(&stale, as_older(&changed));
            assert_eq!(refused, BTreeSet::new());
            assert_eq!(at(&at_c), &paused(queued(MergeQueue::Press)));
            assert_eq!(stamp_of(&at_c), stamp_of(&changed));
            assert_eq!(queue_stamp(&at_c), queue_stamp(&stale));
            for out in both_ways(&at_c, &changed) {
                assert_eq!(at(&out), &paused(queued(MergeQueue::Auto)));
                assert_eq!(out.overwritten, BTreeMap::new());
            }
        }

        fn item_queues(settings: &SharedSettings) -> [(MergeQueue, bool); 2] {
            let item = &settings.overwritten[&queue_key()];
            [&item.kept, &item.lost].map(|side| {
                let Some(SettingValue::ProjectQueue(side)) = side else {
                    panic!("{item:?}");
                };
                (side.merge_queue, side.release_manager)
            })
        }

        fn once_updated(held: &SharedSettings, copy: SharedSettings) -> SharedSettings {
            let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), QUEUE_RECORD_SINCE)]);
            let (out, refused) = with_copy_among(held, QUEUE_RECORD_SINCE, copy, &speaks);
            assert!(refused.is_empty(), "{refused:?}");
            out
        }

        #[test]
        fn a_copy_an_updated_machine_stored_before_the_queue_keeps_the_queue_both_ways() {
            let only = |merge_queue, release_manager| ProjectFactory {
                merge_queue,
                release_manager,
                ..unqueued()
            };
            for set in [
                queued(MergeQueue::Press),
                only(MergeQueue::Auto, true),
                only(MergeQueue::Off, false),
            ] {
                let ours = numbered(&base(), &chosen(set.clone()), id(A));
                let stored = as_older(&ours);
                for out in [
                    once_updated(&ours, stored.clone()),
                    once_updated(&stored, ours.clone()),
                ] {
                    assert_eq!(queue_of(at(&out)), queue_of(&set));
                    assert_eq!(at(&out), at(&ours));
                    assert_eq!(stamp_of(&out), stamp_of(&ours));
                    assert_eq!(out.overwritten, BTreeMap::new());
                }
            }
        }

        #[test]
        fn a_save_a_machine_numbered_before_it_was_updated_keeps_the_queue_both_ways() {
            let held = in_queue();
            let stored = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
            let (ours, _) = from_older(&held, stored.clone());
            for out in [
                once_updated(&ours, stored.clone()),
                once_updated(&stored, ours.clone()),
            ] {
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
                assert_eq!(at(&out), &paused(at(&held).clone()));
                assert_eq!(stamp_of(&out), stamp_of(&stored));
                assert_eq!(out.overwritten, BTreeMap::new());
            }
        }

        #[test]
        fn only_a_save_that_changes_the_queue_moves_its_stamp() {
            let save = |held: &SharedSettings, factory: ProjectFactory| {
                numbered(held, &chosen(factory), id(A))
            };
            let last = |settings: &SharedSettings| Stamp {
                seq: settings.seq,
                by: id(A),
            };
            let plain = save(&base(), unqueued());
            assert_eq!(queue_stamp(&plain), Stamp::NONE);
            let pressed = save(&plain, queued(MergeQueue::Press));
            let set = queue_stamp(&pressed);
            assert_eq!(set, last(&pressed));
            let toggled = save(&pressed, paused(queued(MergeQueue::Press)));
            assert_eq!(queue_stamp(&toggled), set);
            assert!(stamp_of(&toggled) > set);
            let managed = save(
                &toggled,
                ProjectFactory {
                    release_manager: true,
                    ..queued(MergeQueue::Press)
                },
            );
            assert_eq!(queue_stamp(&managed), last(&managed));
            let first = save(&base(), queued(MergeQueue::Auto));
            assert_eq!(queue_stamp(&first), last(&first));
        }

        #[test]
        fn a_save_that_changes_only_the_queue_leaves_the_rest_of_the_project_unnumbered() {
            let held = numbered(&base(), &chosen(paused(unqueued())), id(B));
            let managed = ProjectFactory {
                release_manager: false,
                ..paused(unqueued())
            };
            for (names, sent) in [
                (
                    vec![ProjectFactory::MERGE_QUEUE],
                    paused(queued(MergeQueue::Auto)),
                ),
                (vec![ProjectFactory::RELEASE_MANAGER], managed),
            ] {
                let out = numbered(&held, &naming(&names, sent), id(A));
                assert_eq!(out.seq, held.seq + 1, "{names:?}");
                assert_eq!(stamp_of(&out), stamp_of(&held), "{names:?}");
                assert_eq!(out.factory_seen, held.factory_seen, "{names:?}");
                let made = Stamp {
                    seq: out.seq,
                    by: id(A),
                };
                assert_eq!(queue_stamp(&out), made, "{names:?}");
                assert_eq!(*out.queue_seen, BTreeMap::from([(id(A), out.seq)]));
                assert_eq!(out.seen.get(&id(A)), Some(&out.seq), "{names:?}");
            }
        }

        #[test]
        fn a_save_that_changes_the_rest_or_nothing_numbers_the_rest_of_the_project() {
            let held = in_queue();
            let pressed = queued(MergeQueue::Press);
            for sent in [
                pressed.clone(),
                paused(pressed.clone()),
                other_logins(queued(MergeQueue::Auto)),
            ] {
                let out = numbered(&held, &chosen(sent.clone()), id(A));
                assert_eq!(at(&out), &sent);
                assert_eq!(stamp_of(&out).seq, out.seq, "{sent:?}");
                assert_eq!(out.factory_seen[&id(A)], out.seq, "{sent:?}");
            }
        }

        #[test]
        fn a_later_queue_choice_keeps_what_another_machine_saved_in_a_split() {
            let start = numbered(&base(), &chosen(unqueued()), id(A));
            for rest in [
                paused(unqueued()),
                other_logins(unqueued()),
                off(unqueued()),
            ] {
                let at_b = after(&start, B, &[edit_of(rest.clone())]);
                let at_a = after(
                    &start,
                    A,
                    &[
                        set_factory(5),
                        naming(&[ProjectFactory::MERGE_QUEUE], queued(MergeQueue::Auto)),
                    ],
                );
                assert!(queue_stamp(&at_a) > stamp_of(&at_b));
                for out in both_ways(&at_a, &at_b) {
                    let both = ProjectFactory {
                        merge_queue: MergeQueue::Auto,
                        ..rest.clone()
                    };
                    assert_eq!(at(&out), &both);
                    assert_eq!(out.overwritten, BTreeMap::new());
                }
            }
        }

        #[test]
        fn a_queue_a_peer_below_its_protocol_sends_is_not_taken() {
            let sent = numbered(&base(), &chosen(queued(MergeQueue::Auto)), id(B));
            let mut unstamped = sent.clone();
            unstamped.stamps.remove(&StampKey::Setting(queue_key()));
            unstamped.queue_seen.clear();
            for copy in [sent, unstamped] {
                let (out, refused) = from_older(&base(), copy.clone());
                assert_eq!(refused, BTreeSet::new());
                assert_eq!(at(&out), &unqueued());
                assert_eq!(queue_stamp(&out), Stamp::NONE);
                assert_eq!(*out.queue_seen, BTreeMap::new());

                let held = in_queue();
                let mut later = copy;
                later.seq = held.seq + 1;
                let (out, _) = from_older(&held, later);
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
                assert_eq!(queue_stamp(&out), queue_stamp(&held));
                assert_eq!(out.queue_seen, held.queue_seen);
            }
        }

        #[test]
        fn a_pause_saved_from_a_copy_without_the_latest_queue_chooses_no_queue() {
            let stale = in_queue();
            let held = numbered(&stale, &chosen(queued(MergeQueue::Auto)), id(A));
            let unstamped = as_older(&stale);
            let off = numbered(&held, &chosen(queued(MergeQueue::Off)), id(A));
            for sent in [at(&stale), at(&unstamped), at(&off)] {
                let out = numbered(&held, &edit_of(paused(sent.clone())), id(B));
                assert_eq!(at(&out), &paused(at(&held).clone()));
                assert!(stamp_of(&out) > stamp_of(&held));
                for met in [
                    once_updated(&out, off.clone()),
                    once_updated(&off, out.clone()),
                ] {
                    assert_eq!(queue_of(at(&met)), (MergeQueue::Off, false));
                }
            }
        }

        #[test]
        fn a_queue_setting_saved_from_a_stale_copy_sets_only_the_setting_it_names() {
            let stale = in_queue();
            let held = numbered(&stale, &chosen(queued(MergeQueue::Auto)), id(A));
            let sent = ProjectFactory {
                release_manager: true,
                ..at(&stale).clone()
            };
            for (names, queue) in [
                (
                    vec![ProjectFactory::RELEASE_MANAGER],
                    (MergeQueue::Auto, true),
                ),
                (
                    vec![ProjectFactory::MERGE_QUEUE],
                    (MergeQueue::Press, false),
                ),
                (vec!["paused", "not_heard_of"], (MergeQueue::Auto, false)),
            ] {
                let out = numbered(&held, &naming(&names, sent.clone()), id(B));
                assert_eq!(queue_of(at(&out)), queue, "{names:?}");
                let moved = queue_stamp(&out).seq == out.seq;
                assert_eq!(moved, queue != queue_of(at(&held)), "{names:?}");
            }
        }

        #[test]
        fn a_save_numbered_before_an_update_that_first_meets_the_queue_after_it_keeps_the_queue() {
            let held = in_queue();
            let stored = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
            for out in [
                once_updated(&held, stored.clone()),
                once_updated(&stored, held.clone()),
            ] {
                assert!(at(&out).paused);
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
                assert_eq!(stamp_of(&out), stamp_of(&stored));
                assert_eq!(out.overwritten, BTreeMap::new());
            }
        }

        #[test]
        fn a_queue_changed_while_an_older_machine_saves_stays_changed_on_all_three_machines() {
            let set = |merge_queue, release_manager| ProjectFactory {
                merge_queue,
                release_manager,
                ..unqueued()
            };
            for (before, after) in [
                (set(MergeQueue::Auto, true), set(MergeQueue::Off, true)),
                (set(MergeQueue::Press, true), set(MergeQueue::Auto, true)),
                (set(MergeQueue::Off, false), set(MergeQueue::Off, true)),
                (set(MergeQueue::Off, true), set(MergeQueue::Press, false)),
            ] {
                let start = numbered(&base(), &chosen(before), id(A));
                let changed = numbered(&start, &chosen(after.clone()), id(A));
                let mut at_b = as_older(&start);
                for save in [unqueued(), paused(unqueued())] {
                    at_b = numbered(&at_b, &edit_of(save), id(B));
                }
                assert!(stamp_of(&at_b) > stamp_of(&changed));
                let (at_a, _) = from_older(&changed, at_b.clone());
                let (at_c, _) = from_older(&start, at_b.clone());
                assert_eq!(stamp_of(&at_a), stamp_of(&at_c));
                for [first, second, third] in [
                    [&at_a, &at_c, &at_b],
                    [&at_a, &at_b, &at_c],
                    [&at_b, &at_a, &at_c],
                    [&at_b, &at_c, &at_a],
                    [&at_c, &at_a, &at_b],
                    [&at_c, &at_b, &at_a],
                ] {
                    let out = once_updated(&once_updated(first, second.clone()), third.clone());
                    assert!(at(&out).paused);
                    assert_eq!(queue_of(at(&out)), queue_of(&after));
                    assert_eq!(stamp_of(&out), stamp_of(&at_b));
                }
            }
        }

        #[test]
        fn a_queue_set_on_each_side_of_a_split_keeps_the_later_and_shows_the_earlier() {
            let start = in_queue();
            let early = numbered(&start, &chosen(queued(MergeQueue::Auto)), id(A));
            let late = numbered(
                &numbered(&start, &edit_of(paused(queued(MergeQueue::Press))), id(B)),
                &chosen(queued(MergeQueue::Off)),
                id(B),
            );
            let mut resaved = early.clone();
            for _ in 0..2 {
                resaved = numbered(&resaved, &chosen(queued(MergeQueue::Auto)), id(A));
            }
            assert!(stamp_of(&resaved) > stamp_of(&late));
            for early in [early, resaved] {
                for out in [
                    once_updated(&early, late.clone()),
                    once_updated(&late, early.clone()),
                ] {
                    assert_eq!(queue_of(at(&out)), (MergeQueue::Off, false));
                    assert_eq!(
                        item_queues(&out),
                        [(MergeQueue::Off, false), (MergeQueue::Auto, false)]
                    );
                }
            }
        }

        #[test]
        fn a_queue_set_on_one_side_of_a_split_is_kept_and_overwrites_nothing() {
            let start = in_queue();
            for (chooser, pauser) in [(A, B), (B, A)] {
                let set = after(&start, chooser, &[chosen(queued(MergeQueue::Auto))]);
                let toggled = after(
                    &start,
                    pauser,
                    &[edit_of(unqueued()), edit_of(paused(unqueued()))],
                );
                for out in both_ways(&set, &toggled) {
                    assert_eq!(at(&out), &paused(queued(MergeQueue::Auto)));
                    assert!(!out.overwritten.contains_key(&queue_key()), "{out:?}");
                }
            }
        }

        fn among(copies: [&SharedSettings; 3]) -> Vec<SharedSettings> {
            let mut merged = Vec::new();
            for [x, y, z] in [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ]
            .map(|order| order.map(|at| copies[at]))
            {
                let meet = |a: &SharedSettings, b: &SharedSettings| once_updated(a, b.clone());
                merged.push(meet(&meet(x, y), z));
                merged.push(meet(z, &meet(x, y)));
                merged.push(meet(&meet(x, z), &meet(y, z)));
            }
            merged
        }

        #[test]
        fn a_queue_choice_lost_to_a_machine_that_saw_a_later_save_shows_as_overwritten() {
            const C: u128 = 3;
            let start = numbered(&base(), &chosen(queued(MergeQueue::Auto)), id(A));
            let at_a = numbered(&start, &chosen(queued(MergeQueue::Off)), id(A));
            let mut at_b = start.clone();
            for save in [paused(queued(MergeQueue::Auto)), queued(MergeQueue::Auto)] {
                at_b = numbered(&at_b, &edit_of(save), id(B));
            }
            let first = once_updated(&at_a, at_b.clone());
            assert_eq!(queue_of(at(&first)), (MergeQueue::Off, false));
            assert_eq!(first.overwritten, BTreeMap::new());
            let at_c = numbered(
                &once_updated(&start, at_b.clone()),
                &chosen(queued(MergeQueue::Press)),
                id(C),
            );
            let shown = [(MergeQueue::Press, false), (MergeQueue::Off, false)];
            let mut outs = among([&at_a, &at_b, &at_c]);
            for (a, b) in [(&first, &at_c), (&at_c, &first)] {
                outs.push(once_updated(a, b.clone()));
            }
            for out in &outs {
                assert_eq!(queue_of(at(out)), shown[0]);
                assert_eq!(item_queues(out), shown);
                assert!(same_settings(out, &outs[0]), "{out:?}\n{:?}", outs[0]);
            }
        }

        #[test]
        fn a_queue_split_three_ways_shows_the_replaced_choice_in_whatever_order_the_machines_meet()
        {
            const C: u128 = 3;
            let start = in_queue();
            let save = |factories: &[ProjectFactory], by| {
                factories.iter().fold(start.clone(), |held, factory| {
                    numbered(&held, &chosen(factory.clone()), id(by))
                })
            };
            let press = queued(MergeQueue::Press);
            let at_a = save(&[queued(MergeQueue::Auto)], A);
            let at_b = save(&[paused(press.clone()), queued(MergeQueue::Off)], B);
            let at_c = save(
                &[paused(press.clone()), press.clone(), paused(press.clone())],
                C,
            );
            assert!(stamp_of(&at_a) < stamp_of(&at_b));
            assert!(stamp_of(&at_b) < stamp_of(&at_c));
            let outs = among([&at_a, &at_b, &at_c]);
            for out in &outs {
                assert!(at(out).paused);
                assert_eq!(queue_of(at(out)), (MergeQueue::Off, false));
                assert_eq!(
                    item_queues(out),
                    [(MergeQueue::Off, false), (MergeQueue::Auto, false)]
                );
                assert!(same_settings(out, &outs[0]), "{out:?}\n{:?}", outs[0]);
            }
        }

        #[test]
        fn a_three_way_split_shows_the_latest_choice_replaced_and_no_queue_when_none_was() {
            const C: u128 = 3;
            let press = queued(MergeQueue::Press);
            let auto = queued(MergeQueue::Auto);
            let off = queued(MergeQueue::Off);
            let managed = ProjectFactory {
                release_manager: true,
                ..press.clone()
            };
            let pause = |held: &SharedSettings, by| {
                let mut next = at(held).clone();
                next.paused = !next.paused;
                numbered(held, &edit_of(next), by)
            };
            let save = |choices: &[Option<&ProjectFactory>], by| {
                choices.iter().fold(in_queue(), |held, choice| {
                    let next = choice.map(|choice| ProjectFactory {
                        paused: at(&held).paused,
                        ..choice.clone()
                    });
                    match next {
                        Some(next) => numbered(&held, &chosen(next), id(by)),
                        None => pause(&held, id(by)),
                    }
                })
            };
            let split = |a: &[_], b: &[_], c: &[_]| [save(a, A), save(b, B), save(c, C)];
            let cases = [
                (split(&[Some(&auto)], &[None], &[None, None]), &auto, None),
                (
                    split(&[Some(&auto), None], &[None], &[None, None, None, None]),
                    &auto,
                    None,
                ),
                (
                    split(&[Some(&auto)], &[Some(&auto), None], &[None, Some(&off)]),
                    &off,
                    Some(&auto),
                ),
                (
                    split(&[Some(&press)], &[Some(&auto)], &[None, None, None]),
                    &auto,
                    None,
                ),
                (
                    split(
                        &[Some(&off)],
                        &[None, Some(&auto)],
                        &[None, None, Some(&managed)],
                    ),
                    &managed,
                    Some(&auto),
                ),
            ];
            for (n, (copies, kept, lost)) in cases.into_iter().enumerate() {
                for out in among([&copies[0], &copies[1], &copies[2]]) {
                    assert_eq!(queue_of(at(&out)), queue_of(kept), "case {n}");
                    let shown = out
                        .overwritten
                        .contains_key(&queue_key())
                        .then(|| item_queues(&out));
                    let expected = lost.map(|lost| [kept, lost].map(queue_of));
                    assert_eq!(shown, expected, "case {n}");
                }
            }
        }

        #[test]
        fn a_replaced_choice_that_is_in_force_again_gives_way_to_one_that_is_not() {
            const C: u128 = 3;
            let choose = |held: &SharedSettings, queue, pauses: usize, by| {
                let held = (0..pauses).fold(held.clone(), |held, _| {
                    let mut next = at(&held).clone();
                    next.paused = !next.paused;
                    numbered(&held, &edit_of(next), id(by))
                });
                numbered(&held, &chosen(queued(queue)), id(by))
            };
            let start = in_queue();
            let off = choose(&start, MergeQueue::Off, 0, A);
            let auto = choose(&start, MergeQueue::Auto, 1, B);
            let press = choose(
                &choose(&start, MergeQueue::Off, 1, C),
                MergeQueue::Press,
                1,
                C,
            );
            let again = choose(&press, MergeQueue::Auto, 0, C);
            let (now, was) = ((MergeQueue::Auto, false), (MergeQueue::Off, false));
            let one = once_updated(&auto, press.clone());
            assert_eq!(item_queues(&one), [(MergeQueue::Press, false), now]);
            let other = once_updated(&off, again);
            assert_eq!(item_queues(&other), [now, was]);
            for (a, b) in [(&one, &other), (&other, &one)] {
                assert_eq!(item_queues(&once_updated(a, b.clone())), [now, was]);
            }
        }

        #[test]
        fn the_same_queue_set_on_each_side_of_a_split_overwrites_nothing() {
            let start = in_queue();
            let [one, other] =
                [A, B].map(|by| numbered(&start, &chosen(queued(MergeQueue::Auto)), id(by)));
            for out in [
                once_updated(&one, other.clone()),
                once_updated(&other, one.clone()),
            ] {
                assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
                assert_eq!(out.overwritten, BTreeMap::new());
            }
        }

        #[test]
        fn a_copy_stored_before_the_director_and_the_queue_loses_only_the_director_and_says_so() {
            let ours = in_queue();
            let mut stored = as_older(&ours);
            for factory in stored.project_factory.values_mut() {
                factory.director.clear();
            }
            let key = SettingKey::ProjectFactory(portal().id);
            for out in [
                once_updated(&ours, stored.clone()),
                once_updated(&stored, ours.clone()),
            ] {
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
                assert_eq!(out.overwritten.len(), 1);
                let item = &out.overwritten[&key];
                for (side, settings) in [(&item.kept, &out), (&item.lost, &ours)] {
                    let whole = at(settings).clone();
                    let shown = whole.with_queue(ProjectQueue::default());
                    assert_eq!(side, &Some(SettingValue::ProjectFactory(shown)));
                }
            }
        }

        #[test]
        fn an_overwritten_queue_stays_when_a_machine_that_stored_none_is_updated() {
            let ours = holding_an_item();
            for out in both_ways(&ours, &as_older(&ours)) {
                assert_eq!(out.overwritten, ours.overwritten);
                assert_eq!(at(&out), at(&ours));
            }
        }

        fn other_logins(mut from: ProjectFactory) -> ProjectFactory {
            from.logins = ["other".to_owned()].into();
            from
        }

        #[test]
        fn a_lost_queue_and_lost_logins_show_apart_and_are_dismissed_apart() {
            let start = in_queue();
            let lost = other_logins(queued(MergeQueue::Auto));
            let at_a = after(&start, A, &[chosen(lost.clone())]);
            let at_b = after(
                &start,
                B,
                &[
                    edit_of(unqueued()),
                    edit_of(paused(unqueued())),
                    chosen(paused(queued(MergeQueue::Off))),
                ],
            );
            let queues = [(MergeQueue::Off, false), (MergeQueue::Auto, false)];
            let factory_key = SettingKey::ProjectFactory(portal().id);
            for whole in both_ways(&at_a, &at_b) {
                assert_eq!(at(&whole), &paused(queued(MergeQueue::Off)));
                assert_eq!(lost_logins(&whole), Some(lost.logins.clone()));
                assert_eq!(item_queues(&whole), queues);
                assert_eq!(whole.overwritten.len(), 2);

                let logins_seen = numbered(&whole, &dismissing(), id(A));
                let queue_seen = numbered(
                    &whole,
                    &Edit::Dismiss {
                        setting: queue_key(),
                    },
                    id(B),
                );
                for held in [&whole, &at_a, &at_b] {
                    for out in both_ways(&logins_seen, held) {
                        assert!(!out.overwritten.contains_key(&factory_key), "{out:?}");
                        assert_eq!(lost_logins(&out), None);
                        assert_eq!(item_queues(&out), queues);
                    }
                    for out in both_ways(&queue_seen, held) {
                        assert!(!out.overwritten.contains_key(&queue_key()), "{out:?}");
                        assert_eq!(lost_logins(&out), Some(lost.logins.clone()));
                    }
                }
                for out in both_ways(&logins_seen, &queue_seen) {
                    assert_eq!(out.overwritten, BTreeMap::new());
                }
            }
        }

        #[test]
        fn a_change_an_older_peer_brings_from_an_unheard_author_leaves_the_held_queue() {
            let back = numbered(&in_queue(), &chosen(unqueued()), id(A));
            let plain = numbered(&base(), &edit_of(unqueued()), id(A));
            for held in [in_queue(), back, plain] {
                let sent = numbered(&held, &chosen(paused(queued(MergeQueue::Auto))), id(A));
                let (out, refused) =
                    with_copy_among(&held, BEFORE_QUEUE, as_older(&sent), &BTreeMap::new());
                assert_eq!(refused, BTreeSet::new());
                assert_eq!(at(&out), &paused(at(&held).clone()));
                assert_eq!(stamp_of(&out), stamp_of(&sent));
                assert_eq!(queue_stamp(&out), queue_stamp(&held));
                for met in both_ways(&out, &sent) {
                    assert_eq!(queue_of(at(&met)), (MergeQueue::Auto, false));
                    assert_eq!(met.overwritten, BTreeMap::new());
                }
            }
        }

        #[test]
        fn a_project_an_older_peer_has_not_met_keeps_its_queue_both_ways() {
            let held = in_queue();
            let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), BEFORE_QUEUE)]);
            let (out, refused) = with_copy_among(&held, BEFORE_QUEUE, base(), &speaks);
            assert_eq!(refused, BTreeSet::new());
            assert_eq!(out, held);
            for out in both_ways(&held, &base()) {
                assert_eq!(out, held);
            }
        }

        fn after(start: &SharedSettings, by: u128, edits: &[Edit]) -> SharedSettings {
            edits
                .iter()
                .fold(start.clone(), |held, edit| numbered(&held, edit, id(by)))
        }

        fn both_ways(a: &SharedSettings, b: &SharedSettings) -> [SharedSettings; 2] {
            [once_updated(a, b.clone()), once_updated(b, a.clone())]
        }

        fn lost_logins(settings: &SharedSettings) -> Option<Vec<String>> {
            let item = settings
                .overwritten
                .get(&SettingKey::ProjectFactory(portal().id))?;
            let Some(SettingValue::ProjectFactory(lost)) = &item.lost else {
                panic!("{item:?}");
            };
            (lost.logins != at(settings).logins).then(|| lost.logins.clone())
        }

        fn dismissing() -> Edit {
            Edit::Dismiss {
                setting: SettingKey::ProjectFactory(portal().id),
            }
        }

        fn queue_choices(factory: &ProjectFactory, choices: &[MergeQueue]) -> Vec<Edit> {
            choices
                .iter()
                .map(|choice| {
                    chosen(ProjectFactory {
                        merge_queue: *choice,
                        release_manager: false,
                        ..factory.clone()
                    })
                })
                .collect()
        }

        #[test]
        fn a_queue_choice_an_older_relay_dropped_shows_as_overwritten_once_replaced() {
            const C: u128 = 3;
            let plain = numbered(&base(), &edit_of(unqueued()), id(A));
            let at_a = numbered(&plain, &chosen(queued(MergeQueue::Auto)), id(A));
            let (at_c, refused) =
                with_copy_among(&plain, BEFORE_QUEUE, as_older(&at_a), &BTreeMap::new());
            assert_eq!(refused, BTreeSet::new());
            let later = numbered(&at_c, &chosen(queued(MergeQueue::Press)), id(C));
            for out in both_ways(&later, &at_a) {
                assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
                assert_eq!(out.overwritten.len(), 1);
                assert_eq!(
                    item_queues(&out),
                    [(MergeQueue::Press, false), (MergeQueue::Auto, false)]
                );
            }
        }

        #[test]
        fn a_dismissed_loss_stays_dismissed_when_both_holders_meet_a_later_queue_choice() {
            const C: u128 = 3;
            let start = in_queue();
            let lost = other_logins(queued(MergeQueue::Off));
            let at_a = after(
                &start,
                A,
                &[chosen(queued(MergeQueue::Off)), edit_of(lost.clone())],
            );
            let at_b = after(
                &start,
                B,
                &[
                    edit_of(unqueued()),
                    edit_of(off(unqueued())),
                    edit_of(paused(unqueued())),
                ],
            );
            let [met, other] = both_ways(&at_a, &at_b);
            assert_eq!(lost_logins(&met), Some(lost.logins.clone()));
            assert_eq!(lost_logins(&other), Some(lost.logins));
            let dismissed = numbered(&met, &dismissing(), id(A));
            let at_c = after(
                &once_updated(&start, at_b),
                C,
                &queue_choices(
                    &paused(unqueued()),
                    &[MergeQueue::Auto, MergeQueue::Press, MergeQueue::Auto],
                ),
            );
            for here in both_ways(&dismissed, &at_c) {
                for there in both_ways(&other, &at_c) {
                    for out in both_ways(&here, &there) {
                        assert_eq!(lost_logins(&out), None);
                        assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
                    }
                }
            }
        }

        #[test]
        fn a_dismissed_loss_stays_dismissed_when_another_holder_met_a_later_lost_queue() {
            const C: u128 = 3;
            let start = in_queue();
            let lost = other_logins(queued(MergeQueue::Press));
            let at_b = after(&start, B, &[edit_of(unqueued()), edit_of(lost.clone())]);
            let at_a = after(
                &start,
                A,
                &[
                    chosen(queued(MergeQueue::Off)),
                    edit_of(off(unqueued())),
                    edit_of(paused(unqueued())),
                ],
            );
            let met = once_updated(&at_a, at_b.clone());
            assert_eq!(lost_logins(&met), Some(lost.logins));
            let dismissed = numbered(&met, &dismissing(), id(A));
            for from in [&start, &at_b] {
                let mut pauses = vec![edit_of(paused(unqueued())); 3];
                pauses.extend(queue_choices(&paused(unqueued()), &[MergeQueue::Auto]));
                let at_c = after(from, C, &pauses);
                for joined in both_ways(&met, &at_c) {
                    for out in both_ways(&joined, &dismissed) {
                        assert_eq!(lost_logins(&out), None);
                        assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
                    }
                }
            }
        }

        #[test]
        fn an_older_peer_that_knew_only_of_a_lost_queue_sends_back_no_dismissal_of_lost_logins() {
            const C: u128 = 3;
            let start = in_queue();
            let lost = other_logins(queued(MergeQueue::Press));
            let at_b = after(&start, B, &[edit_of(lost.clone())]);
            let at_a = after(
                &start,
                A,
                &[edit_of(unqueued()), chosen(queued(MergeQueue::Off))],
            );
            let at_c = after(
                &start,
                C,
                &[
                    edit_of(unqueued()),
                    edit_of(unqueued()),
                    chosen(queued(MergeQueue::Auto)),
                ],
            );
            let speaks: BTreeMap<_, _> = [A, B, C].map(|by| (id(by), QUEUE_RECORD_SINCE)).into();
            for queues in both_ways(&at_a, &at_c) {
                for whole in both_ways(&queues, &at_b) {
                    assert_eq!(lost_logins(&whole), Some(lost.logins.clone()));
                    let (first, second) = (as_older(&queues), as_older(&whole));
                    for met in both_ways(&first, &second) {
                        let mut sent = as_older(&met);
                        sent.seq += 1;
                        let (out, _) = with_copy_among(&whole, BEFORE_QUEUE, sent, &speaks);
                        assert_eq!(lost_logins(&out), Some(lost.logins.clone()));
                        assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
                    }
                }
            }
        }

        #[test]
        fn a_later_save_from_an_updated_machine_that_turns_the_queue_off_turns_it_off() {
            let ours = in_queue();
            let later = numbered(&ours, &chosen(unqueued()), id(B));
            for out in [
                once_updated(&ours, later.clone()),
                once_updated(&later, ours.clone()),
            ] {
                assert_eq!(queue_of(at(&out)), (MergeQueue::Off, true));
                assert_eq!(out.overwritten, BTreeMap::new());
            }
        }
    }

    mod agent_providers {
        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, AgentModel, FactoryBody, FactoryRecord,
            FactorySettings, IdentityKey, Plan, Provider,
        };
        use foundry_proto::messages::{AGENT_PROVIDERS_SINCE, RELAY_TURNS_SINCE};

        use foundry_holder::protocol::Request;
        use foundry_proto::ids::{AccountId, SessionId, TerminalId, WorkspaceId};
        use foundry_proto::settings::{CODEX_KEYS, EditValue, ProviderAccounts};
        use foundry_proto::state::SessionState;

        use super::*;
        use crate::secrets::{GATEWAY, MemorySecrets, Secrets as _};
        use crate::sessions::{Config, Sessions};
        use crate::terminals::Terminals;

        const BELOW: u16 = AGENT_PROVIDERS_SINCE - 1;
        const OLDER: &str = "m1 runs an older Foundry, which cannot run Codex. Update it, or \
                             remove it from the fleet, then try again.";
        const NOT_KNOWN: &str = "Foundry cannot tell yet whether m1 can run Codex. Bring it \
                                 online, or remove it from the fleet, then try again.";
        const ADD_AGAIN: &str = "studio-mac runs an older Foundry. Update it, then add it again.";

        fn chatgpt() -> IdentityKey {
            IdentityKey::new("chatgpt", "tom")
        }

        fn key() -> IdentityKey {
            IdentityKey::new("key", "ak-1")
        }

        fn claude() -> IdentityKey {
            IdentityKey::new("acme", "dev1@acme.dev")
        }

        fn codex_accounts() -> [(Provider, IdentityKey); 3] {
            [
                (Provider::Codex, chatgpt()),
                (Provider::Codex, key()),
                (Provider::Claude, key()),
            ]
        }

        fn disable(provider: Provider, identity: IdentityKey, disabled: bool) -> Edit {
            Edit::DisableAccount {
                provider,
                identity,
                disabled,
            }
        }

        fn remove(provider: Provider, identity: IdentityKey, removed: bool) -> Edit {
            Edit::RemoveAccount {
                provider,
                identity,
                removed,
                re_add: None,
            }
        }

        fn disabled(provider: Provider, disabled: &[IdentityKey]) -> Edit {
            Edit::SetDisabledAccounts {
                provider,
                disabled: disabled.iter().cloned().collect(),
            }
        }

        fn removed(provider: Provider, removed: &[IdentityKey]) -> Edit {
            Edit::SetRemovedAccounts {
                provider,
                removed: removed.iter().cloned().collect(),
            }
        }

        fn adding() -> Vec<Edit> {
            let mut edits = vec![
                Edit::AppendAccount {
                    provider: Provider::Codex,
                    identity: IdentityKey::new("chatgpt", "ana"),
                },
                Edit::SetAccountOrder {
                    provider: Provider::Codex,
                    order: Vec::new(),
                },
            ];
            for (provider, identity) in codex_accounts() {
                edits.push(disable(provider, identity.clone(), false));
                edits.push(remove(provider, identity, false));
                edits.push(disabled(provider, &[]));
                edits.push(removed(provider, &[]));
            }
            edits
        }

        fn taking_away() -> Vec<Edit> {
            let mut edits = vec![Edit::SetFactory {
                settings: FactorySettings::default(),
            }];
            for (provider, identity) in codex_accounts() {
                edits.push(disable(provider, identity.clone(), true));
                edits.push(remove(provider, identity, true));
                edits.push(disabled(provider, &[chatgpt(), key(), claude()]));
                edits.push(removed(provider, &[chatgpt(), key(), claude()]));
            }
            edits
        }

        fn claudes() -> Vec<Edit> {
            vec![
                Edit::AppendAccount {
                    provider: Provider::Claude,
                    identity: claude(),
                },
                Edit::SetAccountOrder {
                    provider: Provider::Claude,
                    order: vec![claude()],
                },
                disable(Provider::Claude, claude(), false),
                remove(Provider::Claude, claude(), false),
                disabled(Provider::Claude, &[key()]),
                removed(Provider::Claude, &[key()]),
            ]
        }

        fn fleet() -> SharedSettings {
            let mut settings = base();
            settings.factory = Some(FactorySettings {
                codex: Some(AgentModel {
                    model: "gpt-5.5".into(),
                    effort: "high".into(),
                }),
                ..FactorySettings::default()
            });
            for provider in [Provider::Codex, Provider::Claude] {
                let held = settings.accounts.providers.entry(provider).or_default();
                held.disabled = [key(), claude()].into();
                held.removed = [key(), claude()].into();
            }
            let codex = settings
                .accounts
                .providers
                .get_mut(&Provider::Codex)
                .unwrap();
            codex.order = vec![chatgpt()];
            codex.disabled.insert(chatgpt());
            codex.removed.insert(chatgpt());
            settings
        }

        fn acting_here(
            settings: SharedSettings,
            other: Option<u16>,
        ) -> (tempfile::TempDir, Arc<Coordinator>) {
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
            store.apply_settings(settings).unwrap();
            if let Some(protocol) = other {
                store.note_factory_link(id(B), protocol).unwrap();
            }
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(id(A), store.clone(), Arc::new(NoDial));
            (dir, Arc::new(Coordinator::new(id(A), store, peers)))
        }

        struct RunningClaude {
            store: Arc<Mutex<Store>>,
            terminals: Arc<Terminals>,
            _sessions: Sessions,
            data: tempfile::TempDir,
            _worktree: tempfile::TempDir,
            server: tokio::task::JoinHandle<()>,
            id: SessionId,
            terminal: TerminalId,
        }

        impl RunningClaude {
            async fn start(coordinator: &Coordinator) -> Self {
                let data = tempfile::Builder::new()
                    .prefix("fc")
                    .tempdir_in(crate::test_temp::test_temp_root())
                    .unwrap();
                let script = data.path().join("script.yaml");
                std::fs::write(
                    &script,
                    "- wait_input\n\
                     - hook: {event: UserPromptSubmit}\n\
                     - wait_input\n\
                     - hook: {event: Stop}\n\
                     - wait_input\n",
                )
                .unwrap();
                let (me, store) = (coordinator.me, coordinator.store.clone());
                let holder = built("foundry-holder");
                let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let secrets = Arc::new(MemorySecrets::default());
                secrets.set(GATEWAY, "gw-key-madeUp0123456789").unwrap();
                let config = Config {
                    claude: vec![
                        built("foundry-fake-agent").to_string_lossy().into_owned(),
                        "--script".into(),
                        script.to_string_lossy().into_owned(),
                    ],
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude_json: data.path().join(".claude.json"),
                    hook_port: listener.local_addr().unwrap().port(),
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                    sandbox: None,
                };
                let sessions =
                    Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
                        .with_secrets(secrets);
                let hooks = sessions
                    .router()
                    .into_make_service_with_connect_info::<std::net::SocketAddr>();
                let server = tokio::spawn(async move {
                    axum::serve(listener, hooks).await.unwrap();
                });
                let worktree = tempfile::tempdir().unwrap();
                let id = sessions
                    .start(WorkspaceId::random(), worktree.path(), "test-model")
                    .await
                    .unwrap();
                let terminal = lock(&store).session(id).unwrap().unwrap().body.terminal;
                let running = Self {
                    store,
                    terminals,
                    _sessions: sessions,
                    data,
                    _worktree: worktree,
                    server,
                    id,
                    terminal,
                };
                running.enter().await;
                running.until(SessionState::Working).await;
                running
            }

            async fn enter(&self) {
                let line = bytes::Bytes::from_static(b"\n");
                self.terminals.input(self.terminal, line).await.unwrap();
            }

            async fn until(&self, want: SessionState) {
                let until = Instant::now() + Duration::from_secs(20);
                loop {
                    let held = lock(&self.store).session(self.id).unwrap().unwrap();
                    if held.body.state == want {
                        return;
                    }
                    assert!(Instant::now() < until, "still {:?}", held.body.state);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }

        impl Drop for RunningClaude {
            fn drop(&mut self) {
                use std::io::Write as _;

                self.server.abort();
                let Ok(held) = std::fs::read_dir(self.data.path().join("terminals")) else {
                    return;
                };
                for socket in held.flatten() {
                    if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(socket.path()) {
                        let _ = stream.write_all(&Request::Close.encode());
                    }
                }
            }
        }

        fn built(name: &str) -> std::path::PathBuf {
            let exe = std::env::current_exe().unwrap();
            let deps = exe.parent().unwrap();
            let path = deps.parent().unwrap().join(name);
            assert!(path.exists(), "{} is not built", path.display());
            path
        }

        fn waited_long_enough() -> Instant {
            Instant::now().checked_sub(OFFLINE_AFTER).unwrap()
        }

        async fn made(
            coordinator: &Arc<Coordinator>,
            from: Option<MachineId>,
            edit: Edit,
        ) -> Result<Stamp, CoordinatorError> {
            coordinator
                .edit_from(from, waited_long_enough(), EditId::random(), edit)
                .await
        }

        fn said(made: Result<Stamp, CoordinatorError>) -> String {
            let error = made.unwrap_err();
            let shown = error.to_string();
            match NotOrdered::from(error) {
                NotOrdered::Refused(why) => assert_eq!(why, shown),
                other => panic!("not a refusal: {other:?}"),
            }
            shown
        }

        #[tokio::test]
        async fn while_a_machine_cannot_run_codex_each_edit_that_adds_it_is_refused_in_one_sentence()
         {
            for (other, sentence) in [(Some(BELOW), OLDER), (None, NOT_KNOWN)] {
                let (_dir, coordinator) = acting_here(fleet(), other);
                let before = coordinator.held().await.unwrap();
                for edit in adding() {
                    for from in [None, Some(id(B))] {
                        let answer = said(made(&coordinator, from, edit.clone()).await);
                        assert_eq!(answer, sentence, "{edit:?}");
                    }
                }
                assert_eq!(coordinator.held().await.unwrap(), before);
            }
        }

        async fn refused_with_nothing_changed(
            coordinator: &Arc<Coordinator>,
            edits: Vec<Edit>,
            sentence: &str,
        ) {
            for (n, provider, kind, identity) in [
                (1, Provider::Claude, AccountKind::Subscription, claude()),
                (2, Provider::Claude, AccountKind::ApiKey, key()),
                (3, Provider::Codex, AccountKind::Subscription, chatgpt()),
                (4, Provider::Codex, AccountKind::ApiKey, key()),
            ] {
                let account = account_of(id(A), n, provider, kind, identity);
                hold(coordinator, account);
            }
            let claude = RunningClaude::start(coordinator).await;
            let now = || {
                let store = lock(&coordinator.store);
                (
                    store.settings().unwrap(),
                    store.accounts().unwrap(),
                    store.session(claude.id).unwrap().unwrap(),
                    store.terminal(claude.terminal).unwrap().unwrap(),
                )
            };
            let before = now();
            assert_eq!(before.1.len(), 4);
            assert_eq!(before.2.body.provider, Provider::Claude);

            for edit in edits {
                for from in [None, Some(id(B))] {
                    let answer = said(made(coordinator, from, edit.clone()).await);
                    assert_eq!(answer, sentence, "{edit:?}");
                    assert_eq!(now(), before, "{edit:?}");
                }
            }

            claude.enter().await;
            claude.until(SessionState::Idle).await;
        }

        #[tokio::test]
        async fn a_refused_edit_that_adds_codex_leaves_the_accounts_and_a_running_claude_session() {
            for (other, sentence) in [(Some(BELOW), OLDER), (None, NOT_KNOWN)] {
                let (_dir, coordinator) = acting_here(fleet(), other);
                refused_with_nothing_changed(&coordinator, adding(), sentence).await;
            }
        }

        #[tokio::test]
        async fn a_machine_once_seen_at_the_constant_and_now_offline_refuses_nothing() {
            for edit in adding() {
                let (_dir, coordinator) = acting_here(fleet(), Some(AGENT_PROVIDERS_SINCE));
                let made = made(&coordinator, None, edit.clone()).await;
                assert!(made.is_ok(), "{edit:?}: {made:?}");
            }
        }

        #[tokio::test]
        async fn disable_remove_clearing_codex_and_every_claude_edit_are_taken_in_every_fleet() {
            for other in [Some(BELOW), None, Some(AGENT_PROVIDERS_SINCE)] {
                for edit in taking_away().into_iter().chain(claudes()) {
                    let (_dir, coordinator) = acting_here(fleet(), other);
                    let made = made(&coordinator, None, edit.clone()).await;
                    assert!(made.is_ok(), "{edit:?}: {made:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_copy_from_a_machine_below_the_constant_loses_no_codex_account() {
            for edit in taking_away() {
                let mut settings = fleet();
                settings.factory = None;
                let (_dir, coordinator) = acting_here(settings, Some(BELOW));
                made(&coordinator, None, edit.clone()).await.unwrap();
                let held = coordinator.held().await.unwrap();
                assert!(held.accounts.providers.contains_key(&Provider::Codex));

                let older = held.for_protocol(BELOW);
                assert!(!older.accounts.providers.contains_key(&Provider::Codex));
                assert_eq!(with_copy(&held, BELOW, older.clone()), held, "{edit:?}");

                let theirs = numbered(&older, &Edit::Priority { order: vec![id(B)] }, id(B));
                let merged = with_copy(&held, BELOW, theirs.clone());
                assert_eq!(merged.accounts, held.accounts, "{edit:?}");
                assert_eq!(merged.priority, theirs.priority);
                for key in CODEX_KEYS {
                    let key = StampKey::Setting(key);
                    assert_eq!(merged.stamps.get(&key), held.stamps.get(&key), "{edit:?}");
                }
                let back = merged.for_protocol(BELOW);
                assert_eq!(with_copy(&merged, BELOW, back), merged, "{edit:?}");
            }
        }

        #[test]
        fn two_copies_that_have_seen_different_codex_edits_are_not_the_same() {
            let held = fleet();
            let mut other_seen = held.clone();
            other_seen.codex_seen.insert(id(A), 3);
            assert!(!same_settings(&held, &other_seen));
            assert!(!same_settings(&other_seen, &held));
        }

        #[test]
        fn a_codex_edit_a_machine_below_the_constant_could_not_pass_on_is_not_counted_as_seen() {
            type Take = fn(&ProviderAccounts, Provider, IdentityKey) -> Edit;
            let disabling: Take = |held, provider, identity| Edit::SetDisabledAccounts {
                provider,
                disabled: held.disabled.iter().cloned().chain([identity]).collect(),
            };
            let removing: Take = |held, provider, identity| Edit::SetRemovedAccounts {
                provider,
                removed: held.removed.iter().cloned().chain([identity]).collect(),
            };
            let c = id(3);
            let start = fleet();
            for take in [disabling, removing] {
                for (provider, reported) in [(Provider::Codex, true), (Provider::Claude, false)] {
                    let by = |held: &SharedSettings, who: &str, me: MachineId| {
                        let accounts = &held.accounts.providers[&provider];
                        let edit = take(accounts, provider, IdentityKey::new("key", who));
                        (numbered(held, &edit, me), edit)
                    };
                    let (at_a, theirs) = by(&start, "ana", id(A));
                    let at_b = merge(&start.for_protocol(BELOW), &at_a.for_protocol(BELOW));
                    let at_c = with_copy(&start, BELOW, at_b.for_protocol(BELOW));
                    let (acted, _) = by(&at_c, "bo", c);
                    assert!(acted.seq > at_a.seq);

                    for merged in [merge(&at_a, &acted), merge(&acted, &at_a)] {
                        let item = merged.overwritten.get(theirs.key().setting());
                        assert_eq!(item.is_some(), reported, "{theirs:?}");
                        if let Some(item) = item {
                            let EditValue::Sets(lost) = theirs.value() else {
                                panic!("{theirs:?}");
                            };
                            assert_eq!(item.lost, Some(lost), "{theirs:?}");
                            assert_eq!(item.lost_stamp.by, id(A), "{theirs:?}");
                        } else {
                            let held = serde_json::to_string(&merged.accounts).unwrap();
                            assert!(held.contains("key/ana") && held.contains("key/bo"));
                        }
                    }
                }
            }
        }

        #[tokio::test]
        async fn an_edit_that_adds_codex_is_held_back_from_an_acting_machine_below_the_constant() {
            let settings = fleet();
            let (_dir, coordinator) = acting_here(settings.clone(), None);
            for edit in adding() {
                let held = Held::of(&settings, &edit);
                lock(&coordinator.speaks).insert(id(B), BELOW);
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, held),
                    Some(BELOW),
                    "{edit:?}"
                );
                assert_eq!(passed_on_refusal_of(&edit, id(B), BELOW, held), OLDER);
                for forwarded in [false, true] {
                    let error = coordinator.held_back(&edit, id(B), BELOW, forwarded, held);
                    assert_eq!(said(Err(error)), OLDER, "{edit:?}");
                }
                lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
                assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
            }
            lock(&coordinator.speaks).insert(id(B), BELOW);
            for edit in taking_away().into_iter().chain(claudes()) {
                if CODEX_KEYS.contains(edit.key().setting()) {
                    continue;
                }
                let held = Held::of(&settings, &edit);
                assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
            }
        }

        #[tokio::test]
        async fn an_edit_of_a_codex_setting_is_held_back_from_an_acting_machine_that_cannot_read_it()
         {
            let settings = fleet();
            let (_dir, coordinator) = acting_here(settings.clone(), None);
            let of_codex: Vec<Edit> = taking_away()
                .into_iter()
                .filter(|edit| CODEX_KEYS.contains(edit.key().setting()))
                .chain(CODEX_KEYS.map(|setting| Edit::Dismiss { setting }))
                .collect();
            assert_eq!(of_codex.len(), 11);
            for edit in of_codex {
                let held = Held::of(&settings, &edit);
                lock(&coordinator.speaks).insert(id(B), BELOW);
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, held),
                    Some(BELOW),
                    "{edit:?}"
                );
                for forwarded in [false, true] {
                    let error = coordinator.held_back(&edit, id(B), BELOW, forwarded, held);
                    assert_eq!(said(Err(error)), OLDER, "{edit:?}");
                }
                lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
                assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
            }
            lock(&coordinator.speaks).insert(id(B), BELOW);
            let claudes = Edit::Dismiss {
                setting: SettingKey::AccountDisabled(Provider::Claude),
            };
            let held = Held::of(&settings, &claudes);
            assert_eq!(coordinator.uncarried(id(B), &claudes, held), None);
        }

        #[tokio::test]
        async fn a_sentence_another_acting_machine_refused_with_reaches_the_person_as_it_is() {
            let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
            let refused = coordinator
                .edit_from(
                    Some(id(B)),
                    waited_long_enough(),
                    EditId::random(),
                    adding().remove(0),
                )
                .await;
            let told = outcome(refused).unwrap();
            assert_eq!(
                told,
                Outcome::RefusedInFull {
                    sentence: OLDER.into(),
                    conflict: true,
                }
            );
            let (_other_dir, asking) = alone();
            for conflict in [true, false] {
                let edit = EditId::random();
                let _waiting = asking.wait_on(edit);
                asking.sent_to(edit, id(A));
                asking.take_answer(
                    edit,
                    Outcome::RefusedInFull {
                        sentence: OLDER.into(),
                        conflict,
                    },
                );
                let made = asking
                    .run_edit(None, waited_long_enough(), edit, adding().remove(0))
                    .await;
                assert!(
                    matches!(
                        &made,
                        Err(CoordinatorError::RefusedInFull { conflict: told, .. })
                            if *told == conflict
                    ),
                    "{made:?}"
                );
                assert_eq!(said(made), OLDER);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_codex_edit_refused_once_stays_refused_when_it_is_sent_again() {
            async fn taken(coordinator: &Arc<Coordinator>, id: EditId) -> Option<Outcome> {
                let edit = adding().remove(0);
                Arc::clone(coordinator).take_edit(super::id(B), Some(id), edit);
                while !lock(&coordinator.queue).edits.is_empty() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                coordinator.refusal(id)
            }
            let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
            let refused = Outcome::RefusedInFull {
                sentence: OLDER.into(),
                conflict: true,
            };
            let again = EditId::random();
            assert_eq!(taken(&coordinator, again).await, Some(refused.clone()));
            lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
            assert_eq!(taken(&coordinator, again).await, Some(refused));
            let held = || lock(&coordinator.store).settings().unwrap();
            assert_eq!(held(), fleet());
            assert_eq!(taken(&coordinator, EditId::random()).await, None);
            assert_ne!(held(), fleet());
        }

        #[tokio::test]
        async fn every_other_refusal_keeps_its_words() {
            let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
            let twice = Edit::SetAccountOrder {
                provider: Provider::Claude,
                order: vec![claude(), claude()],
            };
            assert_eq!(
                said(made(&coordinator, None, twice).await),
                format!(
                    "the edit breaks a project rule: {} the order lists an account more than once",
                    id(A)
                )
            );
            assert_eq!(
                coordinator.refused("could not store it").to_string(),
                format!("the edit was refused: {} could not store it", id(A))
            );
        }

        fn listing(protocol: Option<u16>) -> Edit {
            Edit::SetMachine {
                machine: Machine {
                    id: id(0x77),
                    name: "studio-mac".into(),
                    address: "100.64.0.7".into(),
                    key: Hex::default(),
                },
                protocol,
            }
        }

        async fn lists(coordinator: &Arc<Coordinator>, protocol: Option<u16>) -> bool {
            let before = coordinator.held().await.unwrap();
            match made(coordinator, None, listing(protocol)).await {
                Ok(_) => true,
                refused => {
                    assert_eq!(said(refused), ADD_AGAIN);
                    assert_eq!(coordinator.held().await.unwrap(), before);
                    false
                }
            }
        }

        fn holding(
            provider: Provider,
            change: impl FnOnce(&mut ProviderAccounts),
        ) -> SharedSettings {
            let mut settings = base();
            change(settings.accounts.providers.entry(provider).or_default());
            settings
        }

        fn account(coordinator: &Coordinator, kind: AccountKind, removed: bool) {
            hold(
                coordinator,
                AccountRecord {
                    removed,
                    ..account_of(coordinator.me, 9, Provider::Claude, kind, key())
                },
            );
        }

        fn account_of(
            owner: MachineId,
            n: u128,
            provider: Provider,
            kind: AccountKind,
            identity: IdentityKey,
        ) -> AccountRecord {
            AccountRecord {
                id: AccountId(uuid::Uuid::from_u128(n)),
                owner,
                provider,
                kind,
                identity,
                email: "tom".into(),
                plan: Plan::default(),
                directory: format!("/accounts/{n}"),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            }
        }

        fn hold(coordinator: &Coordinator, account: AccountRecord) {
            let owner = coordinator.me;
            let mut store = lock(&coordinator.store);
            let version = store.own_next_factory_version().unwrap();
            let body = FactoryBody::Account(account);
            store
                .apply_factory(
                    &FactoryRecord {
                        owner,
                        version,
                        body,
                    },
                    owner,
                )
                .unwrap();
        }

        #[tokio::test]
        async fn a_machine_below_is_not_listed_while_the_settings_hold_a_codex_account_or_a_key() {
            let mut held = Vec::new();
            for (provider, identity) in codex_accounts() {
                let one = identity.clone();
                held.push(holding(provider, |accounts| accounts.order.push(one)));
                let one = identity.clone();
                held.push(holding(provider, |accounts| {
                    accounts.disabled.insert(one);
                }));
                held.push(holding(provider, |accounts| {
                    accounts.removed.insert(identity);
                }));
            }
            for settings in held {
                for protocol in [Some(BELOW), None] {
                    let (_dir, coordinator) = acting_here(settings.clone(), Some(BELOW));
                    assert!(!lists(&coordinator, protocol).await, "{settings:?}");
                }
                let (_dir, coordinator) = acting_here(settings, Some(BELOW));
                assert!(lists(&coordinator, Some(AGENT_PROVIDERS_SINCE)).await);
            }
        }

        #[tokio::test]
        async fn a_machine_below_is_not_listed_while_a_key_or_an_endpoint_is_not_removed() {
            for (kind, removed, listed) in [
                (AccountKind::ApiKey, false, false),
                (AccountKind::Endpoint, false, false),
                (AccountKind::ApiKey, true, true),
                (AccountKind::Endpoint, true, true),
                (AccountKind::Subscription, false, true),
            ] {
                for protocol in [Some(BELOW), None] {
                    let (_dir, coordinator) = acting_here(base(), Some(BELOW));
                    account(&coordinator, kind, removed);
                    assert_eq!(
                        lists(&coordinator, protocol).await,
                        listed,
                        "{kind:?}, removed {removed}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn a_machine_below_is_listed_while_the_fleet_holds_only_claude_accounts() {
            let settings = holding(Provider::Claude, |accounts| {
                accounts.order.push(claude());
                accounts.disabled.insert(claude());
                accounts.removed.insert(claude());
            });
            for protocol in [Some(BELOW), Some(RELAY_TURNS_SINCE), None] {
                let (_dir, coordinator) = acting_here(settings.clone(), Some(BELOW));
                assert!(lists(&coordinator, protocol).await);
            }
        }

        mod seats {
            use foundry_proto::messages::CODEX_SEATS_OPEN_SINCE;
            use foundry_proto::settings::{CouncilSeat, CouncilSettings};

            use super::*;

            const BELOW_SEATS: u16 = CODEX_SEATS_OPEN_SINCE - 1;

            fn on(model: &str, effort: &str) -> CouncilSeat {
                CouncilSeat {
                    agent: None,
                    model: Some("opus".into()),
                    effort: None,
                    codex: Some(AgentModel {
                        model: model.into(),
                        effort: effort.into(),
                    }),
                }
            }

            fn claude_seat() -> CouncilSeat {
                CouncilSeat {
                    model: Some("sonnet".into()),
                    ..CouncilSeat::default()
                }
            }

            fn set(settings: CouncilSettings) -> Edit {
                Edit::SetCouncil { settings }
            }

            fn one(seat: CouncilSeat) -> CouncilSettings {
                CouncilSettings::default().with(foundry_proto::settings::CouncilLens::Intent, seat)
            }

            fn stored(council: CouncilSettings) -> SharedSettings {
                let mut settings = base();
                settings.council = council;
                settings
            }

            fn setting() -> Vec<Edit> {
                vec![
                    set(one(on("gpt-5.4", "high"))),
                    set(one(on("gpt-5.5", "low"))),
                    set(one(on("gpt-5.5", "high")).with(
                        foundry_proto::settings::CouncilLens::Correctness,
                        on("gpt-5.5", "high"),
                    )),
                    set(CouncilSettings::default().with(
                        foundry_proto::settings::CouncilLens::ShippingRisk,
                        on("gpt-5.5", "high"),
                    )),
                ]
            }

            fn clearing() -> Vec<Edit> {
                vec![
                    set(CouncilSettings::default()),
                    set(one(claude_seat())),
                    Edit::Dismiss {
                        setting: SettingKey::Council,
                    },
                ]
            }

            #[tokio::test]
            async fn a_seat_is_not_set_to_codex_while_a_machine_cannot_run_a_codex_seat() {
                let held = one(on("gpt-5.5", "high"));
                for (other, sentence) in [
                    (Some(BELOW_SEATS), OLDER),
                    (Some(BELOW), OLDER),
                    (None, NOT_KNOWN),
                ] {
                    let (_dir, coordinator) = acting_here(stored(held.clone()), other);
                    let before = coordinator.held().await.unwrap();
                    for edit in setting() {
                        for from in [None, Some(id(B))] {
                            let answer = said(made(&coordinator, from, edit.clone()).await);
                            assert_eq!(answer, sentence, "{edit:?}");
                        }
                    }
                    assert_eq!(coordinator.held().await.unwrap(), before);
                }
                for edit in setting() {
                    let (_dir, coordinator) =
                        acting_here(stored(held.clone()), Some(CODEX_SEATS_OPEN_SINCE));
                    made(&coordinator, None, edit.clone()).await.unwrap();
                    let now = coordinator.held().await.unwrap();
                    assert_eq!(set(now.council), edit);
                }
            }

            #[tokio::test]
            async fn a_refused_seat_leaves_the_settings_the_accounts_and_a_running_claude_session()
            {
                for (other, sentence) in [(Some(BELOW_SEATS), OLDER), (None, NOT_KNOWN)] {
                    let mut settings = fleet();
                    settings.council = one(on("gpt-5.5", "high"));
                    let (_dir, coordinator) = acting_here(settings, other);
                    refused_with_nothing_changed(&coordinator, setting(), sentence).await;
                }
            }

            #[tokio::test]
            async fn clearing_a_seats_codex_and_saving_what_is_stored_are_taken_in_every_fleet() {
                let held = one(on("gpt-5.5", "high"));
                let kept = set(held.clone().with(
                    foundry_proto::settings::CouncilLens::Correctness,
                    claude_seat(),
                ));
                for other in [Some(BELOW_SEATS), Some(BELOW), None] {
                    for edit in clearing().into_iter().chain([kept.clone()]) {
                        let (_dir, coordinator) = acting_here(stored(held.clone()), other);
                        made(&coordinator, None, edit).await.unwrap();
                    }
                }
            }

            #[tokio::test]
            async fn a_codex_seat_is_never_passed_on_to_an_acting_machine_below_the_constant() {
                let settings = stored(one(on("gpt-5.5", "high")));
                let (_dir, coordinator) = acting_here(settings.clone(), None);
                for edit in setting() {
                    let held = Held::of(&settings, &edit);
                    for speaks in [BELOW, AGENT_PROVIDERS_SINCE, BELOW_SEATS] {
                        lock(&coordinator.speaks).insert(id(B), speaks);
                        assert_eq!(
                            coordinator.uncarried(id(B), &edit, held),
                            Some(speaks),
                            "{edit:?}"
                        );
                        for forwarded in [false, true] {
                            let error =
                                coordinator.held_back(&edit, id(B), speaks, forwarded, held);
                            assert_eq!(said(Err(error)), OLDER, "{edit:?}");
                        }
                    }
                    lock(&coordinator.speaks).insert(id(B), CODEX_SEATS_OPEN_SINCE);
                    assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
                }
                lock(&coordinator.speaks).insert(id(B), BELOW);
                for edit in clearing() {
                    let held = Held::of(&settings, &edit);
                    assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
                }
            }

            #[tokio::test]
            async fn a_save_that_keeps_a_codex_seat_goes_only_where_the_seat_can_be_read() {
                let settings = stored(one(on("gpt-5.5", "high")));
                let (_dir, coordinator) = acting_here(settings.clone(), None);
                let kept = set(settings.council.clone().with(
                    foundry_proto::settings::CouncilLens::Correctness,
                    claude_seat(),
                ));
                let held = Held::of(&settings, &kept);
                lock(&coordinator.speaks).insert(id(B), BELOW);
                assert_eq!(coordinator.uncarried(id(B), &kept, held), Some(BELOW));
                let error = coordinator.held_back(&kept, id(B), BELOW, false, held);
                assert_eq!(said(Err(error)), OLDER);
                lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
                assert_eq!(coordinator.uncarried(id(B), &kept, held), None);
            }

            #[tokio::test]
            async fn a_machine_below_is_not_listed_while_a_seat_has_codex() {
                for council in [
                    one(on("gpt-5.5", "high")),
                    CouncilSettings::default().with(
                        foundry_proto::settings::CouncilLens::Correctness,
                        on("gpt-5.5", "high"),
                    ),
                    CouncilSettings::default().with(
                        foundry_proto::settings::CouncilLens::ShippingRisk,
                        on("gpt-5.5", "high"),
                    ),
                ] {
                    for protocol in [Some(BELOW_SEATS), Some(BELOW), None] {
                        let (_dir, coordinator) = acting_here(stored(council.clone()), Some(BELOW));
                        assert!(!lists(&coordinator, protocol).await, "{council:?}");
                    }
                    let (_dir, coordinator) = acting_here(stored(council), Some(BELOW));
                    assert!(lists(&coordinator, Some(CODEX_SEATS_OPEN_SINCE)).await);
                }
                let (_dir, coordinator) = acting_here(stored(one(claude_seat())), Some(BELOW));
                assert!(lists(&coordinator, Some(BELOW)).await);
            }
        }

        mod codex_builds;
        mod codex_seats_open;
        mod multi_provider_seats;
    }

    mod relay_listing {
        use foundry_proto::factory::{
            FactoryBody, FactoryRecord, HostKind, HostSettings, RunEvent, RunId, VimsSettings,
        };
        use foundry_proto::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};

        use super::*;

        const REPO: &str = "Trilogy-Care/portal";

        fn holding(relay: bool) -> (tempfile::TempDir, Arc<Coordinator>) {
            let (dir, coordinator) = alone();
            let mut held = SharedSettings {
                seq: 1,
                machines: vec![Machine {
                    id: coordinator.me,
                    name: "personal-mac".into(),
                    address: "100.64.0.1".into(),
                    key: Hex::default(),
                }],
                priority: vec![coordinator.me],
                ..SharedSettings::default()
            };
            held.projects.push(Project {
                id: ProjectId(uuid::Uuid::from_u128(0x90)),
                name: "portal".into(),
                repo: format!("https://github.com/{REPO}"),
            });
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    relay,
                    ..VimsSettings::default()
                }),
            );
            lock(&coordinator.store).apply_settings(held).unwrap();
            (dir, coordinator)
        }

        fn joining() -> Machine {
            Machine {
                id: MachineId(uuid::Uuid::from_u128(0x77)),
                name: "studio-mac".into(),
                address: "100.64.0.7".into(),
                key: Hex::default(),
            }
        }

        fn listing(protocol: Option<u16>) -> Edit {
            Edit::SetMachine {
                machine: joining(),
                protocol,
            }
        }

        fn lists_joining(coordinator: &Coordinator) -> bool {
            lock(&coordinator.store)
                .settings()
                .unwrap()
                .machines
                .iter()
                .any(|m| m.id == joining().id)
        }

        fn listers_words(speaks: &str) -> String {
            format!(
                "\"studio-mac\" speaks {speaks}, below {RELAY_TURNS_SINCE}, so it is not listed \
                 while host:vims.relay is on or a relay run has not ended; update it to this \
                 build, then run the command again"
            )
        }

        async fn made(
            coordinator: &Arc<Coordinator>,
            from: Option<MachineId>,
            edit: Edit,
        ) -> Result<Stamp, CoordinatorError> {
            coordinator
                .edit_from(from, Instant::now(), EditId::random(), edit)
                .await
        }

        fn relay_run_not_ended(coordinator: &Coordinator) {
            let me = coordinator.me;
            let mut store = lock(&coordinator.store);
            for (event, data) in [
                (
                    "claimed",
                    serde_json::json!({"machine": "vims", "github_user": "tomkaczocha"}),
                ),
                (
                    "step_changed",
                    serde_json::json!({"step": "turn-mode relay"}),
                ),
            ] {
                let version = store.own_next_factory_version().unwrap();
                store
                    .apply_factory(
                        &FactoryRecord {
                            owner: me,
                            version,
                            body: FactoryBody::RunEvent(RunEvent {
                                run: RunId::new(REPO, 9, 1).unwrap(),
                                generation: 1,
                                ts: "2026-12-05T10:00:00.000Z".into(),
                                ms: 0,
                                event: event.into(),
                                data,
                                cause: None,
                            }),
                        },
                        me,
                    )
                    .unwrap();
            }
        }

        #[tokio::test]
        async fn a_machine_below_relay_turns_since_is_not_listed_while_relay_is_on_in_the_listers_words()
         {
            for from in [Some(id(B)), None] {
                let (_dir, coordinator) = holding(true);
                let before = coordinator.held().await.unwrap();
                let reason =
                    conflict(made(&coordinator, from, listing(Some(HOST_SESSIONS_SINCE))).await);
                assert_eq!(
                    reason,
                    format!(
                        "{} {}",
                        coordinator.me,
                        listers_words(&format!("protocol {HOST_SESSIONS_SINCE}"))
                    )
                );
                assert!(!lists_joining(&coordinator));
                assert_eq!(coordinator.held().await.unwrap(), before);
            }
        }

        #[tokio::test]
        async fn a_listing_that_names_no_protocol_is_not_numbered_while_relay_is_on() {
            let (_dir, coordinator) = holding(true);
            let reason = conflict(made(&coordinator, Some(id(B)), listing(None)).await);
            assert!(reason.ends_with(&listers_words("no protocol")), "{reason}");
            assert!(!lists_joining(&coordinator));
        }

        #[tokio::test]
        async fn a_machine_that_speaks_relay_turns_since_is_listed_while_relay_is_on() {
            let (_dir, coordinator) = holding(true);
            made(&coordinator, Some(id(B)), listing(Some(RELAY_TURNS_SINCE)))
                .await
                .unwrap();
            assert!(lists_joining(&coordinator));
        }

        #[tokio::test]
        async fn a_machine_below_is_listed_with_relay_off_and_no_relay_run() {
            let (_dir, coordinator) = holding(false);
            made(
                &coordinator,
                Some(id(B)),
                listing(Some(HOST_SESSIONS_SINCE)),
            )
            .await
            .unwrap();
            assert!(lists_joining(&coordinator));
        }

        #[tokio::test]
        async fn a_machine_below_is_not_listed_while_a_relay_run_has_not_ended_with_relay_off() {
            let (_dir, coordinator) = holding(false);
            relay_run_not_ended(&coordinator);
            let reason = conflict(
                made(
                    &coordinator,
                    Some(id(B)),
                    listing(Some(HOST_SESSIONS_SINCE)),
                )
                .await,
            );
            assert!(
                reason.ends_with(&listers_words(&format!("protocol {HOST_SESSIONS_SINCE}"))),
                "{reason}"
            );
            assert!(!lists_joining(&coordinator));
        }

        #[tokio::test]
        async fn a_removed_machine_is_refused_as_removed_not_as_below_relay_turns_since() {
            let (_dir, coordinator) = holding(true);
            for edit in [
                listing(Some(RELAY_TURNS_SINCE)),
                Edit::RemoveMachine { id: joining().id },
            ] {
                coordinator
                    .number(Some(EditId::random()), &edit)
                    .await
                    .unwrap_or_else(|_| panic!("not numbered"));
            }
            let reason = conflict(made(&coordinator, Some(id(B)), listing(None)).await);
            assert!(
                reason.ends_with("holds that machine removed from the machine list"),
                "{reason}"
            );
            assert!(!lists_joining(&coordinator));
        }

        #[tokio::test]
        async fn an_entry_of_a_listed_machine_naming_no_protocol_is_numbered_while_relay_is_on() {
            let (_dir, coordinator) = holding(true);
            let listed = coordinator.held().await.unwrap().machines[0].clone();
            let renamed = Machine {
                name: "renamed".into(),
                ..listed
            };
            made(
                &coordinator,
                Some(id(B)),
                Edit::SetMachine {
                    machine: renamed.clone(),
                    protocol: None,
                },
            )
            .await
            .unwrap();
            let held = coordinator.held().await.unwrap();
            assert!(held.machines.contains(&renamed), "{:?}", held.machines);
        }
    }

    mod skills_setting {
        use foundry_proto::ids::SkillId;
        use foundry_proto::messages::SKILLS_SINCE;
        use foundry_proto::settings::Skill;

        use super::*;

        const BEFORE_SKILLS: u16 = SKILLS_SINCE - 1;
        const MIB: u64 = 1024 * 1024;

        fn kid(n: u128) -> SkillId {
            SkillId(uuid::Uuid::from_u128(n))
        }

        fn digest(c: char) -> String {
            c.to_string().repeat(64)
        }

        fn skill(n: u128, name: &str, c: char) -> Skill {
            Skill {
                id: kid(n),
                name: name.into(),
                description: format!("what {name} does"),
                digest: digest(c),
                size: 1000,
                files: 3,
            }
        }

        fn put(skill: Skill) -> Edit {
            Edit::PutSkill { skill }
        }

        fn remove(n: u128) -> Edit {
            Edit::RemoveSkill { id: kid(n) }
        }

        fn key(n: u128) -> SettingKey {
            SettingKey::Skill(kid(n))
        }

        fn holding(skills: &[(Skill, Stamp)]) -> SharedSettings {
            let mut held = base();
            for (skill, stamp) in skills {
                held.skills.insert(skill.id, skill.clone());
                held.stamps
                    .insert(StampKey::Setting(SettingKey::Skill(skill.id)), *stamp);
            }
            held
        }

        fn stamped(skill: Skill) -> (Skill, Stamp) {
            (skill, Stamp { seq: 1, by: id(A) })
        }

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn all_on_12() -> Facts {
            facts(&[(A, SKILLS_SINCE), (B, SKILLS_SINCE)])
        }

        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal.why),
                Verdict::Ask(_) => panic!("asked Vims about a skill"),
                Verdict::Removes { .. } => panic!("took an account out of disabled for a skill"),
            }
        }

        fn refused(held: &SharedSettings, edit: &Edit) -> String {
            judged(held, edit, &all_on_12()).unwrap_err()
        }

        #[test]
        fn a_refused_put_names_the_rule_and_never_repeats_what_the_skill_holds() {
            let secret = "sk-ant-secret0123";
            let held = holding(&[stamped(skill(7, "fine", 'b'))]);
            let leaky = [
                Skill {
                    name: format!("Bad {secret}"),
                    ..skill(1, "fine", 'a')
                },
                Skill {
                    description: format!("{secret} ").repeat(100),
                    ..skill(1, "fine", 'a')
                },
                Skill {
                    description: format!("token {secret}"),
                    digest: format!("{secret}!"),
                    ..skill(1, "fine", 'a')
                },
                Skill {
                    description: format!("token {secret}"),
                    size: 10 * MIB + 1,
                    ..skill(1, "fine", 'a')
                },
                Skill {
                    description: format!("token {secret}"),
                    files: 0,
                    ..skill(1, "fine", 'a')
                },
            ];
            for asked in leaky {
                let why = refused(&held, &put(asked.clone()));
                assert!(why.contains("skill"), "{why}");
                assert!(!why.contains(secret), "{why}");
            }
            let mut removed = holding(&[]);
            removed
                .stamps
                .insert(StampKey::Setting(key(1)), Stamp { seq: 1, by: id(A) });
            let again = Skill {
                description: format!("token {secret}"),
                ..skill(1, "again", 'a')
            };
            let why = refused(&removed, &put(again));
            assert!(!why.contains(secret), "{why}");
        }

        #[test]
        fn a_removal_of_a_held_skill_holds() {
            let held = holding(&[stamped(skill(1, "fine", 'a'))]);
            assert_eq!(judged(&held, &remove(1), &all_on_12()), Ok(remove(1)));
        }

        #[test]
        fn a_remove_of_a_skill_this_copy_does_not_hold_is_refused() {
            let held = holding(&[]);
            assert!(refused(&held, &remove(1)).contains("skill"));
            let mut gone = holding(&[stamped(skill(1, "fine", 'a'))]);
            gone.skills.clear();
            assert!(judged(&gone, &remove(1), &all_on_12()).is_err());
        }

        #[test]
        fn a_remove_passes_with_a_listed_peer_behind_or_unknown() {
            let held = holding(&[stamped(skill(1, "fine", 'a'))]);
            for protocols in [
                facts(&[(A, SKILLS_SINCE), (B, BEFORE_SKILLS)]),
                facts(&[(A, SKILLS_SINCE)]),
                facts(&[]),
            ] {
                assert_eq!(judged(&held, &remove(1), &protocols), Ok(remove(1)));
            }
        }

        #[test]
        fn a_skill_edit_is_numbered_and_raises_only_the_skill_seen() {
            let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            assert_eq!(held.skills[&kid(1)], skill(1, "fine", 'a'));
            assert_eq!(
                held.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 2, by: id(A) }
            );
            assert_eq!(*held.skill_seen, [(id(A), 2)].into());
            assert!(held.host_seen.is_empty() && held.schedule_seen.is_empty());
            let held = numbered(&held, &set_host(5), id(B));
            let held = numbered(&held, &remove(1), id(B));
            assert!(held.skills.is_empty());
            assert_eq!(
                held.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 4, by: id(B) }
            );
            assert_eq!(*held.skill_seen, [(id(A), 2), (id(B), 4)].into());
            assert_eq!(*held.host_seen, [(id(B), 3)].into());
        }

        #[test]
        fn the_higher_stamp_keeps_its_whole_value_in_either_order() {
            let start = holding(&[]);
            let a = numbered(&start, &put(skill(1, "fine", 'a')), id(A));
            let b = numbered(
                &numbered(&a, &set_host(1), id(B)),
                &put(skill(1, "fine", 'b')),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(out.skills[&kid(1)], skill(1, "fine", 'b'));
            assert_eq!(
                out.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 4, by: id(B) }
            );
            assert!(out.overwritten.is_empty());
        }

        #[test]
        fn two_sides_that_put_one_skill_unseen_by_each_other_raise_an_item() {
            let start = holding(&[]);
            let a = numbered(&start, &put(skill(1, "one", 'a')), id(A));
            let b = numbered(&start, &put(skill(1, "two", 'b')), id(B));
            let out = merged(&a, &b);
            assert_eq!(out.skills[&kid(1)].name, "one");
            assert_eq!(
                out.overwritten,
                [(
                    key(1),
                    Overwritten {
                        kept: Some(SettingValue::Skill(skill(1, "one", 'a'))),
                        lost: Some(SettingValue::Skill(skill(1, "two", 'b'))),
                        lost_stamp: Stamp { seq: 2, by: id(B) },
                    }
                )]
                .into()
            );
            let mut covered = b.clone();
            covered.skill_seen.insert(id(A), 2);
            assert!(merged(&a, &covered).overwritten.is_empty());
        }

        #[test]
        fn a_removed_skill_stays_removed_whatever_the_stamps() {
            let start = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            let removed = numbered(&start, &remove(1), id(A));
            let far = numbered(&start, &put(skill(1, "fine", 'b')), id(B));
            let far = numbered(&far, &put(skill(1, "fine", 'c')), id(B));
            assert!(
                far.stamps[&StampKey::Setting(key(1))] > removed.stamps[&StampKey::Setting(key(1))]
            );
            let out = merged(&removed, &far);
            assert!(out.skills.is_empty(), "{out:?}");
            assert_eq!(
                out.stamps[&StampKey::Setting(key(1))],
                removed.stamps[&StampKey::Setting(key(1))]
            );
        }

        #[test]
        fn two_removals_keep_the_higher_stamp() {
            let start = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            let a = numbered(&start, &remove(1), id(A));
            let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
            let out = merged(&a, &b);
            assert!(out.skills.is_empty());
            assert_eq!(
                out.stamps[&StampKey::Setting(key(1))],
                Stamp { seq: 4, by: id(B) }
            );
        }

        #[test]
        fn a_skill_absent_with_no_removed_stamp_is_not_a_removal() {
            let a = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            let out = merged(&a, &holding(&[]));
            assert_eq!(out.skills[&kid(1)], skill(1, "fine", 'a'));
        }

        #[test]
        fn a_skill_key_is_judged_by_the_skill_seen_and_not_by_the_other_seen_maps() {
            let side = |by: u128, name: &str| {
                let mut side = numbered(&holding(&[]), &put(skill(1, name, 'a')), id(by));
                side.seen = [(id(A), 2), (id(B), 2)].into();
                *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
                *side.host_seen = [(id(A), 2), (id(B), 2)].into();
                *side.schedule_seen = [(id(A), 2), (id(B), 2)].into();
                side
            };
            let out = merged(&side(A, "one"), &side(B, "two"));
            assert_eq!(out.overwritten.len(), 1);
        }

        #[test]
        fn a_copy_whose_skill_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
            let mut held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            held.skill_seen.clear();
            let out = merge(&held, &holding(&[]));
            assert_eq!(out.seq, held.seq, "{out:?}");
            assert_eq!(*out.skill_seen, [(id(A), 2)].into());
        }

        #[test]
        fn a_copy_from_before_skills_takes_them_back_whole_and_merges_to_the_held_copy() {
            let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &Edit::Dismiss { setting: key(1) }, id(A));
            let mut copy = held.for_protocol(BEFORE_SKILLS);
            assert_ne!(copy, held);
            assert_eq!(copy.host, held.host);
            keep_family(&held, &mut copy, Family::Skill);
            assert_eq!(copy, held);
            assert_eq!(
                with_copy(&held, BEFORE_SKILLS, held.for_protocol(BEFORE_SKILLS)),
                held
            );

            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_SKILLS);
            let out = with_copy(&held, BEFORE_SKILLS, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.skills, held.skills);
            assert_eq!(out.skill_seen, held.skill_seen);
            assert_eq!(out.overwritten, held.overwritten);
            for (key, stamp) in held.stamps.iter().filter(|(k, _)| k.setting().is_skill()) {
                assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
            }
        }

        #[test]
        fn copies_passed_between_a_protocol_11_and_a_protocol_12_machine_keep_their_number() {
            let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &set_project(7, "p"), id(A));
            let mut older = held.for_protocol(BEFORE_SKILLS);
            let mut newer = held.clone();
            for exchange in 0..20 {
                older =
                    merge(&older, &newer.for_protocol(BEFORE_SKILLS)).for_protocol(BEFORE_SKILLS);
                newer = with_copy(&newer, BEFORE_SKILLS, older.clone());
                assert_eq!(newer, held, "exchange {exchange}");
                assert_eq!(older.seq, held.seq, "exchange {exchange}");
            }
        }

        #[tokio::test]
        async fn taking_a_copy_raises_the_skill_seen_only_from_a_peer_on_protocol_12() {
            let (_dir, coordinator) = alone();
            let held = numbered(&holding(&[]), &put(skill(1, "fine", 'a')), id(A));
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
            theirs.skill_seen.insert(id(9), 40);

            coordinator
                .take_settings(id(B), BEFORE_SKILLS, theirs.clone())
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(after.skill_seen, held.skill_seen, "from protocol 11");

            coordinator
                .take_settings(id(B), SKILLS_SINCE, theirs)
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(*after.skill_seen, [(id(A), 2), (id(9), 40)].into());
        }

        #[test]
        fn a_skill_edit_is_not_sent_to_an_acting_machine_on_a_protocol_before_12() {
            let (_dir, coordinator) = alone();
            let dismiss = Edit::Dismiss { setting: key(1) };
            for (speaks, expected) in [
                (4, Some(4)),
                (8, Some(8)),
                (9, Some(9)),
                (BEFORE_SKILLS, Some(BEFORE_SKILLS)),
                (SKILLS_SINCE, None),
            ] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                for edit in [put(skill(1, "fine", 'a')), remove(1), dismiss.clone()] {
                    assert_eq!(
                        coordinator.uncarried(id(B), &edit, Default::default()),
                        expected,
                        "{speaks}: {edit:?}"
                    );
                }
            }
        }

        #[test]
        fn an_acting_machine_too_old_for_skills_says_so_and_names_protocol_12() {
            let acting = id(B);
            for speaks in [4, 5, 7, 8, 9, 10, 11] {
                let text = CoordinatorError::Older { acting, speaks }.to_string();
                assert!(text.contains(&format!("protocol {speaks}")), "{text}");
            }
            for speaks in [4, 5, 7, 8, 9, 10, 11] {
                let text = CoordinatorError::Older { acting, speaks }.to_string();
                assert!(text.contains("skill"), "{speaks}: {text}");
                assert!(text.contains("protocol 12"), "{speaks}: {text}");
            }
        }

        #[test]
        fn a_forwarded_skill_edit_is_refused_naming_the_protocol_it_needs() {
            let acting = id(B);
            let text = passed_on_refusal(&key(1), acting, 11);
            assert!(text.contains("skill settings need protocol 12"), "{text}");
            assert!(text.contains(&acting.to_string()), "{text}");
            assert!(text.contains("protocol 11"), "{text}");
        }

        #[test]
        fn put_drops_a_skill_whose_id_is_not_its_keys() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let wrong = StampKey::Setting(key(1));
            let value = || Some(Value::Setting(SettingValue::Skill(skill(2, "other", 'b'))));
            let mut settings = base();
            crate::coordinator::put(&mut settings, &wrong, value(), stamp);
            assert!(settings.skills.is_empty());
            let mut settings = holding(&[stamped(skill(1, "one", 'a'))]);
            crate::coordinator::put(&mut settings, &wrong, value(), stamp);
            assert!(settings.skills.is_empty());
        }
    }

    mod skill_library_removal {
        use foundry_proto::ids::SkillId;
        use foundry_proto::messages::PROTOCOL;
        use foundry_proto::settings::Skill;

        use super::*;

        const FROM_THE_HUB: &str = "skills come from each machine's hub";

        fn kid(n: u128) -> SkillId {
            SkillId(uuid::Uuid::from_u128(n))
        }

        fn skill(n: u128, name: &str) -> Skill {
            Skill {
                id: kid(n),
                name: name.into(),
                description: format!("what {name} does"),
                digest: "a".repeat(64),
                size: 1000,
                files: 3,
            }
        }

        fn facts() -> Facts {
            Facts {
                me: id(A),
                protocols: [(id(A), PROTOCOL), (id(B), PROTOCOL)].into(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn holding(skill: Skill) -> SharedSettings {
            numbered(&base(), &Edit::PutSkill { skill }, id(A))
        }

        fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, String> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, &facts()).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal.why),
                Verdict::Ask(_) => panic!("asked Vims about a skill"),
                Verdict::Removes { .. } => panic!("took an account out of disabled for a skill"),
            }
        }

        #[test]
        fn every_put_skill_is_refused_with_its_text() {
            let held = holding(skill(1, "fine"));
            for asked in [skill(2, "new-name"), skill(3, "fine"), skill(1, "fine")] {
                assert_eq!(
                    judged(&held, &Edit::PutSkill { skill: asked }),
                    Err(FROM_THE_HUB.to_owned())
                );
            }
            assert_eq!(
                judged(
                    &base(),
                    &Edit::PutSkill {
                        skill: skill(4, "Bad Name")
                    }
                ),
                Err(FROM_THE_HUB.to_owned())
            );
        }

        #[test]
        fn a_remove_skill_of_a_held_skill_still_holds() {
            let held = holding(skill(1, "fine"));
            let remove = Edit::RemoveSkill { id: kid(1) };
            assert_eq!(judged(&held, &remove), Ok(remove.clone()));
            assert!(judged(&base(), &remove).is_err());
        }

        #[tokio::test]
        async fn the_coordinator_refuses_a_put_skill_and_still_removes_a_held_skill() {
            let (_dir, coordinator) = alone();
            let why = conflict(
                coordinator
                    .edit(Edit::PutSkill {
                        skill: skill(1, "fine"),
                    })
                    .await,
            );
            assert!(why.ends_with(FROM_THE_HUB), "{why}");
            assert!(coordinator.held().await.unwrap().skills.is_empty());

            let me = coordinator.me;
            let held = coordinator.held().await.unwrap();
            lock(&coordinator.store)
                .apply_settings(numbered(
                    &held,
                    &Edit::PutSkill {
                        skill: skill(2, "kept"),
                    },
                    me,
                ))
                .unwrap();
            assert_eq!(coordinator.held().await.unwrap().skills.len(), 1);
            coordinator
                .edit(Edit::RemoveSkill { id: kid(2) })
                .await
                .unwrap();
            let held = coordinator.held().await.unwrap();
            assert!(held.skills.is_empty());
            assert!(
                held.stamps
                    .contains_key(&StampKey::Setting(SettingKey::Skill(kid(2))))
            );
        }
    }

    mod director_learnings {
        use foundry_proto::messages::{LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE};
        use foundry_proto::settings::{LEARNING_MAX_CHARS, LEARNING_TEXT_RULE};

        use super::*;

        const BEFORE_LEARNINGS: u16 = SCHEDULE_CHANGES_SINCE;

        fn portal() -> ProjectId {
            project(7, "portal").id
        }

        fn holding() -> SharedSettings {
            let mut held = base();
            held.projects.push(project(7, "portal"));
            held
        }

        fn facts() -> Facts {
            Facts {
                me: id(A),
                protocols: [(id(A), LEARNINGS_SINCE), (id(B), LEARNINGS_SINCE)].into(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, &facts()).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about a learning"),
                Verdict::Removes { .. } => panic!("took an account out of disabled"),
            }
        }

        fn add(text: &str) -> Edit {
            Edit::AddLearning {
                project: portal(),
                text: text.into(),
            }
        }

        fn set(number: u64, text: &str) -> Edit {
            Edit::SetLearning {
                project: portal(),
                number,
                text: text.into(),
            }
        }

        fn remove(number: u64) -> Edit {
            Edit::RemoveLearning {
                project: portal(),
                number,
            }
        }

        fn added(held: &SharedSettings, text: &str) -> SharedSettings {
            let edit = judged(held, &add(text)).unwrap();
            assert!(matches!(edit, Edit::SetLearning { .. }), "{edit:?}");
            numbered(held, &edit, id(A))
        }

        fn text_of(held: &SharedSettings, number: u64) -> Option<String> {
            held.learnings
                .get(&portal())
                .and_then(|learnings| learnings.get(&number))
                .map(|learning| learning.text.clone())
        }

        fn refusal_of(held: &SharedSettings, edit: &Edit, field: &str) -> Refusal {
            let refusal = judged(held, edit).unwrap_err();
            assert_eq!(refusal.field, Some(field), "{refusal:?}");
            refusal
        }

        #[test]
        fn two_adds_in_a_row_are_numbered_one_and_two() {
            let held = added(&holding(), "first");
            let held = added(&held, "second");
            assert_eq!(text_of(&held, 1).as_deref(), Some("first"));
            assert_eq!(text_of(&held, 2).as_deref(), Some("second"));
            assert_eq!(held.learnings[&portal()].len(), 2);
        }

        #[test]
        fn the_first_add_holds_as_a_set_of_number_one() {
            assert_eq!(judged(&holding(), &add("first")), Ok(set(1, "first")));
        }

        #[test]
        fn a_number_is_not_given_again_after_the_learning_is_removed() {
            let held = added(&added(&holding(), "first"), "second");
            let held = numbered(&held, &remove(2), id(A));
            assert_eq!(text_of(&held, 2), None);
            assert_eq!(judged(&held, &add("third")), Ok(set(3, "third")));
            let held = numbered(&held, &remove(1), id(A));
            let held = numbered(&held, &remove(3), id(A));
            assert_eq!(judged(&held, &add("fourth")), Ok(set(4, "fourth")));
        }

        #[test]
        fn an_add_and_a_set_trim_the_text() {
            let held = holding();
            assert_eq!(judged(&held, &add("  \n padded \n")), Ok(set(1, "padded")));
            let held = added(&held, "first");
            assert_eq!(judged(&held, &set(1, "  edited\n")), Ok(set(1, "edited")));
        }

        #[test]
        fn a_text_of_nothing_or_over_500_characters_is_refused_naming_text() {
            let held = added(&holding(), "first");
            for text in ["", "   ", "\n\t "] {
                refusal_of(&held, &add(text), "text");
                refusal_of(&held, &set(1, text), "text");
            }
            let long = "x".repeat(LEARNING_MAX_CHARS + 1);
            refusal_of(&held, &add(&long), "text");
            refusal_of(&held, &set(1, &long), "text");
            let padded_long = format!("  {}  ", "x".repeat(LEARNING_MAX_CHARS));
            assert_eq!(
                judged(&held, &add(&padded_long)),
                Ok(set(2, &"x".repeat(LEARNING_MAX_CHARS)))
            );
            let wide = "é".repeat(LEARNING_MAX_CHARS);
            assert!(judged(&held, &add(&wide)).is_ok());
        }

        #[test]
        fn a_text_refusal_gives_the_one_rule_the_route_gives() {
            let held = added(&holding(), "first");
            assert_eq!(refusal_of(&held, &add(""), "text").why, LEARNING_TEXT_RULE);
            let long = "x".repeat(LEARNING_MAX_CHARS + 1);
            assert_eq!(
                refusal_of(&held, &set(1, &long), "text").why,
                LEARNING_TEXT_RULE
            );
        }

        #[test]
        fn a_project_that_is_not_held_is_refused_naming_project() {
            let held = base();
            refusal_of(&held, &add("first"), "project");
        }

        #[test]
        fn a_set_or_remove_of_a_number_not_held_is_refused_naming_number() {
            let held = added(&holding(), "first");
            refusal_of(&held, &set(2, "x"), "number");
            refusal_of(&held, &remove(2), "number");
            refusal_of(&held, &set(0, "x"), "number");
            let gone = numbered(&held, &remove(1), id(A));
            refusal_of(&gone, &set(1, "x"), "number");
            refusal_of(&gone, &remove(1), "number");
            assert_eq!(judged(&held, &remove(1)), Ok(remove(1)));
            assert_eq!(judged(&held, &set(1, "x")), Ok(set(1, "x")));
        }

        #[test]
        fn a_set_on_one_learning_never_changes_another() {
            let held = added(&added(&holding(), "first"), "second");
            let after = numbered(&held, &set(1, "changed"), id(A));
            assert_eq!(text_of(&after, 1).as_deref(), Some("changed"));
            assert_eq!(text_of(&after, 2).as_deref(), Some("second"));
            let key = |n| StampKey::Setting(SettingKey::Learning(portal(), n));
            assert_eq!(after.stamps[&key(2)], held.stamps[&key(2)]);
            assert_ne!(after.stamps[&key(1)], held.stamps[&key(1)]);
        }

        #[test]
        fn an_add_is_not_sent_to_an_acting_machine_below_learnings_since() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_LEARNINGS);
            for edit in [add("first"), set(1, "first"), remove(1)] {
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::default()),
                    Some(BEFORE_LEARNINGS),
                    "{edit:?}"
                );
            }
            lock(&coordinator.speaks).insert(id(B), LEARNINGS_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &add("first"), Held::default()),
                None
            );
            assert!(
                older(BEFORE_LEARNINGS).contains(&format!("protocol {LEARNINGS_SINCE}")),
                "{}",
                older(BEFORE_LEARNINGS)
            );
        }

        #[test]
        fn a_remove_on_one_side_wins_over_a_later_change_of_the_same_learning_on_the_other() {
            let start = added(&holding(), "first");
            let removed = numbered(&start, &remove(1), id(A));
            let changed = numbered(
                &numbered(&start, &set(1, "once"), id(B)),
                &set(1, "twice"),
                id(B),
            );
            let both = merged(&removed, &changed);
            assert_eq!(text_of(&both, 1), None);
            let both = with_copy(&removed, LEARNINGS_SINCE, changed.clone());
            assert_eq!(text_of(&both, 1), None);
            let both = with_copy(&changed, LEARNINGS_SINCE, removed);
            assert_eq!(text_of(&both, 1), None);
        }

        #[test]
        fn a_copy_from_a_peer_below_learnings_since_keeps_the_held_learnings() {
            let held = added(&added(&holding(), "first"), "second");
            let mut copy = holding();
            copy.seq = held.seq + 5;
            let out = with_copy(&held, BEFORE_LEARNINGS, copy);
            assert_eq!(out.learnings, held.learnings);
            assert_eq!(out.learning_seen, held.learning_seen);
            let speaks = BTreeMap::from([(id(B), BEFORE_LEARNINGS)]);
            let copy = holding();
            let (out, _) = with_copy_among(&held, BEFORE_LEARNINGS, copy, &speaks);
            assert_eq!(out.learnings, held.learnings);
        }

        #[test]
        fn a_removed_projects_learnings_can_be_removed_but_not_added_to_or_changed() {
            let held = added(&added(&holding(), "first"), "second");
            let gone = numbered(&held, &Edit::RemoveProject { id: portal() }, id(A));
            assert!(gone.projects.iter().all(|p| p.id != portal()));
            assert_eq!(text_of(&gone, 1).as_deref(), Some("first"));
            refusal_of(&gone, &add("third"), "project");
            refusal_of(&gone, &set(1, "x"), "project");
            refusal_of(&gone, &remove(3), "number");
            assert_eq!(judged(&gone, &remove(1)), Ok(remove(1)));
            let after = numbered(&gone, &remove(1), id(A));
            assert_eq!(text_of(&after, 1), None);
            assert_eq!(judged(&after, &remove(2)), Ok(remove(2)));
            let empty = numbered(&after, &remove(2), id(A));
            refusal_of(&empty, &remove(2), "project");
        }

        #[tokio::test]
        async fn an_add_made_twice_under_one_id_is_numbered_once() {
            let (_dir, coordinator) = alone_with(&[project(7, "portal")]);
            let edit = EditId::random();
            let first = coordinator.edit_as(edit, add("first")).await.unwrap();
            let again = coordinator.edit_as(edit, add("first")).await.unwrap();
            assert_eq!(again, first);
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.learnings[&portal()].len(), 1, "{:?}", held.learnings);
            let other = coordinator.edit(add("first")).await.unwrap();
            assert_ne!(other, first);
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.learnings[&portal()].len(), 2);
        }
    }

    mod project_rename {
        use super::*;

        #[tokio::test]
        async fn a_project_edit_for_a_removed_project_is_refused_and_the_removal_stands() {
            let (_dir, coordinator) = alone_with(&[project(7, "portal"), project(8, "other")]);
            coordinator.edit(remove_project(7)).await.unwrap();
            let reason = conflict(coordinator.edit(set_project(7, "forge")).await);
            assert!(reason.ends_with("holds that project removed"), "{reason}");
            let held = coordinator.held().await.unwrap();
            assert_eq!(project_named(&held, 7), None);
            assert_eq!(project_named(&held, 8).as_deref(), Some("other"));
        }

        #[tokio::test]
        async fn a_project_held_or_never_held_is_still_set() {
            let (_dir, coordinator) = alone_with(&[project(7, "portal")]);
            coordinator.edit(set_project(7, "anvil")).await.unwrap();
            coordinator.edit(set_project(7, "forge")).await.unwrap();
            coordinator.edit(set_project(9, "new")).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(project_named(&held, 7).as_deref(), Some("forge"));
            assert_eq!(project_named(&held, 9).as_deref(), Some("new"));
        }

        #[tokio::test]
        async fn a_rename_to_a_name_another_project_has_in_any_case_is_refused_naming_no_value() {
            let (_dir, coordinator) = alone_with(&[project(7, "portal"), project(8, "forge")]);
            let renamed = Edit::SetProject {
                project: Project {
                    name: " FORGE ".into(),
                    ..project(7, "portal")
                },
            };
            let reason = conflict(coordinator.edit(renamed).await);
            assert!(
                reason.ends_with("holds another project with that name"),
                "{reason}"
            );
            assert!(
                !reason.contains("forge") && !reason.contains("FORGE"),
                "{reason}"
            );
            let held = coordinator.held().await.unwrap();
            assert_eq!(project_named(&held, 7).as_deref(), Some("portal"));
        }

        #[tokio::test]
        async fn projects_that_already_share_a_name_can_still_be_edited_keeping_it() {
            let (_dir, coordinator) = alone_with(&[project(7, "dup"), project(8, "dup")]);
            let recased = Edit::SetProject {
                project: Project {
                    name: "DUP".into(),
                    ..project(7, "dup")
                },
            };
            coordinator.edit(recased).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(project_named(&held, 7).as_deref(), Some("DUP"));
            assert_eq!(project_named(&held, 8).as_deref(), Some("dup"));
        }
    }

    mod machine_pause {
        use foundry_proto::messages::{LEARNINGS_SINCE, MACHINE_PAUSE_SINCE};

        use super::*;

        const BEFORE_PAUSE: u16 = LEARNINGS_SINCE;

        fn pause(paused: bool) -> Edit {
            Edit::SetPaused {
                machine: id(B),
                paused,
            }
        }

        fn paused_key() -> StampKey {
            StampKey::Setting(SettingKey::Paused(id(B)))
        }

        fn limited() -> SharedSettings {
            numbered(
                &base(),
                &Edit::SetLimits {
                    machine: id(B),
                    limits: limits(3),
                },
                id(A),
            )
        }

        fn facts() -> Facts {
            Facts {
                me: id(A),
                protocols: [(id(A), MACHINE_PAUSE_SINCE), (id(B), MACHINE_PAUSE_SINCE)].into(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, &facts()).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about a pause"),
                Verdict::Removes { .. } => panic!("took an account out of disabled"),
            }
        }

        #[test]
        fn a_pause_and_an_unpause_change_only_the_pause_and_leave_the_limits() {
            let held = limited();
            let paused = numbered(&held, &pause(true), id(A));
            assert_eq!(paused.paused, [id(B)].into());
            assert_eq!(paused.limits, held.limits);
            assert_eq!(paused.machines, held.machines);
            assert_eq!(
                paused.stamps[&paused_key()],
                Stamp {
                    seq: held.seq + 1,
                    by: id(A)
                }
            );
            assert_eq!(paused.pause_seen.get(&id(A)), Some(&(held.seq + 1)));
            let unpaused = numbered(&paused, &pause(false), id(A));
            assert!(unpaused.paused.is_empty());
            assert_eq!(unpaused.limits, held.limits);
            assert_eq!(
                unpaused.stamps[&paused_key()],
                Stamp {
                    seq: held.seq + 2,
                    by: id(A)
                }
            );
        }

        #[test]
        fn removing_a_paused_machine_clears_its_pause_under_the_removal_s_number() {
            let paused = numbered(&limited(), &pause(true), id(A));
            let gone = numbered(&paused, &Edit::RemoveMachine { id: id(B) }, id(A));
            assert!(gone.is_removed(id(B)));
            assert!(gone.paused.is_empty());
            assert_eq!(
                gone.stamps[&paused_key()],
                Stamp {
                    seq: gone.seq,
                    by: id(A)
                }
            );
            assert_eq!(gone.pause_seen.get(&id(A)), Some(&gone.seq));
            let back = numbered(
                &gone,
                &Edit::SetMachine {
                    machine: base().machines[1].clone(),
                    protocol: None,
                },
                id(A),
            );
            assert!(back.machines.iter().any(|m| m.id == id(B)));
            assert!(back.paused.is_empty());
        }

        #[test]
        fn removing_a_machine_that_is_not_paused_writes_no_pause() {
            let gone = numbered(&limited(), &Edit::RemoveMachine { id: id(B) }, id(A));
            assert!(!gone.stamps.contains_key(&paused_key()));
            assert!(gone.pause_seen.is_empty());
        }

        #[test]
        fn a_removal_on_one_side_wins_over_a_later_pause_on_the_other() {
            let start = limited();
            let gone = numbered(&start, &Edit::RemoveMachine { id: id(B) }, id(A));
            let paused = numbered(&numbered(&start, &pause(false), id(B)), &pause(true), id(B));
            let both = merged(&gone, &paused);
            assert!(both.is_removed(id(B)));
            assert!(both.paused.is_empty());
            let paused_first = numbered(&start, &pause(true), id(A));
            let gone_later = numbered(&paused_first, &Edit::RemoveMachine { id: id(B) }, id(B));
            let both = merged(&paused_first, &gone_later);
            assert!(both.is_removed(id(B)));
            assert!(both.paused.is_empty());
        }

        #[test]
        fn a_copy_from_a_peer_below_machine_pause_since_keeps_the_held_pause() {
            let held = numbered(&limited(), &pause(true), id(A));
            let mut copy = limited();
            copy.seq = held.seq + 5;
            let out = with_copy(&held, BEFORE_PAUSE, copy);
            assert_eq!(out.paused, held.paused);
            assert_eq!(out.pause_seen, held.pause_seen);
            assert_eq!(
                out.stamps.get(&paused_key()),
                held.stamps.get(&paused_key())
            );
            assert_eq!(out.limits, held.limits);
            let speaks = BTreeMap::from([(id(B), BEFORE_PAUSE)]);
            let (out, _) = with_copy_among(&held, BEFORE_PAUSE, limited(), &speaks);
            assert_eq!(out.paused, held.paused);
        }

        #[test]
        fn a_copy_from_a_peer_below_machine_pause_since_that_differs_only_by_the_pause_merges_to_the_held_copy()
         {
            let held = numbered(&limited(), &pause(true), id(A));
            let copy = held.for_protocol(BEFORE_PAUSE);
            assert_ne!(copy, held);
            let out = with_copy(&held, BEFORE_PAUSE, copy);
            assert_eq!(out, held);
        }

        #[test]
        fn a_pause_with_no_stamp_is_kept_by_a_merge() {
            let mut paused = limited();
            paused.paused.insert(id(B));
            let out = merged(&paused, &limited());
            assert_eq!(out.paused, [id(B)].into());
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }

        #[test]
        fn a_removal_in_a_copy_from_a_peer_below_machine_pause_since_still_clears_the_pause() {
            let held = numbered(&limited(), &pause(true), id(A));
            let copy = numbered(
                &held.for_protocol(BEFORE_PAUSE),
                &Edit::RemoveMachine { id: id(B) },
                id(B),
            );
            let out = with_copy(&held, BEFORE_PAUSE, copy);
            assert!(out.is_removed(id(B)));
            assert!(out.paused.is_empty());
        }

        #[test]
        fn a_pause_is_not_sent_to_an_acting_machine_below_machine_pause_since() {
            let (_dir, coordinator) = alone();
            lock(&coordinator.speaks).insert(id(B), BEFORE_PAUSE);
            for edit in [pause(true), pause(false)] {
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::default()),
                    Some(BEFORE_PAUSE),
                    "{edit:?}"
                );
            }
            let set_limits = Edit::SetLimits {
                machine: id(B),
                limits: limits(2),
            };
            assert_eq!(
                coordinator.uncarried(id(B), &set_limits, Held::default()),
                None
            );
            lock(&coordinator.speaks).insert(id(B), MACHINE_PAUSE_SINCE);
            assert_eq!(
                coordinator.uncarried(id(B), &pause(true), Held::default()),
                None
            );
        }

        #[test]
        fn a_pause_passed_on_to_an_older_acting_machine_is_refused_naming_machine_pause() {
            let acting = id(B);
            assert_eq!(
                passed_on_refusal(&SettingKey::Paused(id(B)), acting, BEFORE_PAUSE),
                format!(
                    "cannot pass a machine pause setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE_PAUSE}: machine pause settings need protocol \
                     {MACHINE_PAUSE_SINCE}"
                )
            );
        }

        #[test]
        fn pausing_a_machine_that_is_not_listed_is_refused_naming_machine_and_unpausing_holds() {
            let held = limited();
            assert_eq!(judged(&held, &pause(true)), Ok(pause(true)));
            assert_eq!(judged(&held, &pause(false)), Ok(pause(false)));
            let unknown = Edit::SetPaused {
                machine: id(9),
                paused: true,
            };
            let refusal = judged(&held, &unknown).unwrap_err();
            assert_eq!(refusal.field, Some("machine"), "{refusal:?}");
            let gone = numbered(&held, &Edit::RemoveMachine { id: id(B) }, id(A));
            let refusal = judged(&gone, &pause(true)).unwrap_err();
            assert_eq!(refusal.field, Some("machine"), "{refusal:?}");
            assert_eq!(judged(&gone, &pause(false)), Ok(pause(false)));
        }

        #[tokio::test]
        async fn a_pause_edit_made_on_the_acting_machine_is_held_and_leaves_the_limits() {
            let (_dir, coordinator) = alone();
            let me = coordinator.me;
            let mut only_me = base().machines[1].clone();
            only_me.id = me;
            lock(&coordinator.store)
                .apply_settings(SharedSettings {
                    seq: 1,
                    machines: vec![only_me],
                    ..SharedSettings::default()
                })
                .unwrap();
            coordinator
                .edit(Edit::SetLimits {
                    machine: me,
                    limits: limits(4),
                })
                .await
                .unwrap();
            coordinator
                .edit(Edit::SetPaused {
                    machine: me,
                    paused: true,
                })
                .await
                .unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.paused, [me].into());
            assert_eq!(held.limits[&me], limits(4));
            coordinator
                .edit(Edit::SetPaused {
                    machine: me,
                    paused: false,
                })
                .await
                .unwrap();
            let held = coordinator.held().await.unwrap();
            assert!(held.paused.is_empty());
            assert_eq!(held.limits[&me], limits(4));
        }
    }

    mod dismissed_cards {
        use foundry_proto::messages::DISMISSED_SINCE;

        use super::super::edit_rules::DISMISSED_CARD_MAX;
        use super::super::merge::DISMISSED_KEPT;
        use super::*;

        const BEFORE: u16 = DISMISSED_SINCE - 1;
        const IDLE: &str = "factory_idle:one";
        const LOGIN: &str = "credential:one";

        fn dismiss(card: &str, dismissed: bool) -> Edit {
            Edit::SetDismissed {
                card: card.into(),
                dismissed,
            }
        }

        fn key(card: &str) -> StampKey {
            StampKey::Setting(SettingKey::Dismissed(card.into()))
        }

        fn cards(of: &[&str]) -> std::collections::BTreeSet<String> {
            of.iter().map(|card| (*card).to_owned()).collect()
        }

        fn judged(edit: &Edit) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            let facts = Facts {
                me: id(A),
                protocols: [(id(A), DISMISSED_SINCE)].into(),
                now: 0,
                vims: None,
                sender_speaks: None,
            };
            match breaks(&store, &base(), edit, &facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about a dismissed card"),
                Verdict::Removes { .. } => panic!("took an account out of disabled"),
            }
        }

        #[test]
        fn a_dismissal_and_a_restore_change_only_that_card() {
            let held = numbered(&base(), &dismiss(LOGIN, true), id(A));
            let gone = numbered(&held, &dismiss(IDLE, true), id(A));
            assert_eq!(gone.dismissed, cards(&[IDLE, LOGIN]));
            assert_eq!(gone.machines, held.machines);
            assert_eq!(gone.projects, held.projects);
            assert_eq!(
                gone.stamps[&key(IDLE)],
                Stamp {
                    seq: held.seq + 1,
                    by: id(A)
                }
            );
            assert_eq!(gone.dismissed_seen.get(&id(A)), Some(&(held.seq + 1)));
            let back = numbered(&gone, &dismiss(IDLE, false), id(A));
            assert_eq!(back.dismissed, cards(&[LOGIN]));
        }

        #[test]
        fn dismissals_made_on_two_sides_of_a_split_are_all_held() {
            let a = numbered(&base(), &dismiss(IDLE, true), id(A));
            let b = numbered(&base(), &dismiss(LOGIN, true), id(B));
            for out in [merge(&a, &b), merge(&b, &a)] {
                assert_eq!(out.dismissed, cards(&[IDLE, LOGIN]));
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn a_later_restore_wins_over_the_dismissal_it_saw() {
            let gone = numbered(&base(), &dismiss(IDLE, true), id(A));
            let back = numbered(&gone, &dismiss(IDLE, false), id(B));
            for out in [merge(&gone, &back), merge(&back, &gone)] {
                assert!(out.dismissed.is_empty());
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn removing_a_machine_or_a_project_forgets_the_cards_about_it() {
            let mut held = base();
            held.projects.push(project(7, "seven"));
            let (gone_machine, gone_project) = (id(B), held.projects[0].id);
            let forgotten = [
                (
                    Edit::RemoveMachine { id: gone_machine },
                    vec![format!("machine_offline:{gone_machine}")],
                ),
                (
                    Edit::RemoveProject { id: gone_project },
                    vec![
                        format!("factory_idle:{gone_project}"),
                        format!("foreign_claim:{gone_project}__12"),
                    ],
                ),
            ];
            let kept = format!("machine_offline:{}", id(A));
            for (remove, about) in forgotten {
                let mut before = numbered(&held, &dismiss(&kept, true), id(A));
                for card in &about {
                    before = numbered(&before, &dismiss(card, true), id(A));
                }
                let after = numbered(&before, &remove, id(B));
                assert_eq!(after.dismissed, cards(&[&kept]), "{remove:?}");
                for card in &about {
                    assert!(!after.stamps.contains_key(&key(card)), "{card}");
                }
                for out in [merge(&before, &after), merge(&after, &before)] {
                    assert_eq!(out.dismissed, cards(&[&kept]), "{remove:?}");
                }
            }
        }

        #[test]
        fn only_the_newest_one_off_cards_are_held_and_a_forgotten_one_does_not_return() {
            let standing = format!("machine_offline:{}", id(A));
            let run = |n: usize| format!("run_stuck:o__alpha__{n}__1@{n}");
            let mut held = numbered(&base(), &dismiss(&standing, true), id(A));
            held = numbered(&held, &dismiss(&run(0), true), id(A));
            held = numbered(&held, &dismiss(&run(0), false), id(A));
            for n in 1..=DISMISSED_KEPT {
                held = numbered(&held, &dismiss(&run(n), true), id(A));
            }
            assert_eq!(held.dismissed.len(), DISMISSED_KEPT + 1);
            assert!(!held.stamps.contains_key(&key(&run(0))));
            let next = numbered(&held, &dismiss(&run(DISMISSED_KEPT + 1), true), id(A));
            assert_eq!(next.dismissed.len(), DISMISSED_KEPT + 1);
            assert!(next.dismissed.contains(&standing));
            assert!(!next.dismissed.contains(&run(1)));
            assert!(next.dismissed.contains(&run(2)));
            for out in [merge(&held, &next), merge(&next, &held)] {
                assert_eq!(out.dismissed, next.dismissed);
            }
        }

        #[test]
        fn a_copy_from_a_peer_below_dismissed_since_keeps_the_held_dismissals() {
            let held = numbered(&base(), &dismiss(IDLE, true), id(A));
            let out = with_copy(&held, BEFORE, held.for_protocol(BEFORE));
            assert_eq!(out, held);
            let mut newer = base();
            newer.seq = held.seq + 5;
            let out = with_copy(&held, BEFORE, newer);
            assert_eq!(out.dismissed, held.dismissed);
            assert_eq!(out.dismissed_seen, held.dismissed_seen);
            assert_eq!(out.stamps.get(&key(IDLE)), held.stamps.get(&key(IDLE)));
        }

        #[test]
        fn copies_that_differ_only_in_dismissed_cards_or_their_seen_are_not_the_same_settings() {
            let held = base();
            let mut other = held.clone();
            other.dismissed.insert(IDLE.into());
            assert!(!same_settings(&held, &other));
            assert!(!same_settings(&other, &held));
            let mut seen = held.clone();
            seen.dismissed_seen.insert(id(A), 3);
            assert!(!same_settings(&held, &seen));
            assert!(!same_settings(&seen, &held));
        }

        #[test]
        fn a_dismissal_is_not_sent_to_an_acting_machine_below_dismissed_since() {
            let (_dir, coordinator) = alone();
            for (speaks, blocked) in [(BEFORE, Some(BEFORE)), (DISMISSED_SINCE, None)] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                for edit in [dismiss(IDLE, true), dismiss(IDLE, false)] {
                    assert_eq!(
                        coordinator.uncarried(id(B), &edit, Held::default()),
                        blocked,
                        "{edit:?}"
                    );
                }
            }
            let acting = id(B);
            assert_eq!(
                passed_on_refusal(&SettingKey::Dismissed(IDLE.into()), acting, BEFORE),
                format!(
                    "cannot pass a dismissed card setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE}: dismissed card settings need protocol \
                     {DISMISSED_SINCE}"
                )
            );
        }

        #[test]
        fn only_a_card_key_of_a_kind_and_what_it_is_about_is_dismissed() {
            for card in [IDLE, "setting_overwritten:dismissed:factory_idle:one@4.x"] {
                for dismissed in [true, false] {
                    let edit = dismiss(card, dismissed);
                    assert_eq!(judged(&edit), Ok(edit.clone()), "{card}");
                }
            }
            let longest = format!("run_stuck:{}", "x".repeat(DISMISSED_CARD_MAX - 10));
            assert!(judged(&dismiss(&longest, true)).is_ok());
            for bad in [
                "".to_owned(),
                "factory_idle".to_owned(),
                "factory_idle:".to_owned(),
                ":one".to_owned(),
                "Factory Idle:one".to_owned(),
                "factory_idle:one\ntwo".to_owned(),
                format!("{longest}x"),
            ] {
                let refusal = judged(&dismiss(&bad, true)).unwrap_err();
                assert_eq!(refusal.field, Some("card"), "{bad:?} {refusal:?}");
                assert_eq!(
                    refusal.why,
                    format!(
                        "takes no card by that key: a key is a kind, a colon and what the card is \
                         about, at most {DISMISSED_CARD_MAX} bytes"
                    )
                );
            }
        }

        #[tokio::test]
        async fn a_dismissed_card_is_still_held_when_the_store_is_opened_again() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("foundry.db");
            let settings = numbered(&base(), &dismiss(IDLE, true), id(A));
            Store::open(&path)
                .unwrap()
                .apply_settings(settings.clone())
                .unwrap();
            let held = Store::open(&path).unwrap().settings().unwrap();
            assert_eq!(held.dismissed, cards(&[IDLE]));
        }
    }

    mod lesson_setting {
        use foundry_proto::ids::{LessonId, SessionId, SkillId};
        use foundry_proto::messages::LESSONS_SINCE;
        use foundry_proto::settings::{Lesson, Skill};

        use super::*;

        const BEFORE_LESSONS: u16 = LESSONS_SINCE - 1;
        const SKILL: &str = "weekly-deps";
        const SECRET: &str = "sk-ant-secret0123";

        fn lid(n: u8) -> LessonId {
            LessonId([n; 16])
        }

        fn lesson(n: u8) -> Lesson {
            Lesson {
                id: lid(n),
                skill: SKILL.into(),
                text: format!("- lesson {n}"),
                session: SessionId(uuid::Uuid::from_u128(1)),
                project: None,
                at: 5,
                exported: false,
            }
        }

        fn written(n: u8) -> Lesson {
            Lesson {
                exported: true,
                ..lesson(n)
            }
        }

        fn of_skill(n: u8, name: &str) -> Lesson {
            Lesson {
                skill: name.into(),
                ..lesson(n)
            }
        }

        fn skill(n: u128, name: &str) -> Skill {
            Skill {
                id: SkillId(uuid::Uuid::from_u128(n)),
                name: name.into(),
                description: format!("what {name} does"),
                digest: "a".repeat(64),
                size: 1000,
                files: 3,
            }
        }

        fn add(lesson: Lesson) -> Edit {
            Edit::AddLesson { lesson }
        }

        fn export(n: u8) -> Edit {
            Edit::ExportLesson { id: lid(n) }
        }

        fn remove(n: u8) -> Edit {
            Edit::RemoveLesson { id: lid(n) }
        }

        fn key(n: u8) -> SettingKey {
            SettingKey::Lesson(lid(n))
        }

        fn stamp_key(n: u8) -> StampKey {
            StampKey::Setting(key(n))
        }

        fn with_skills(names: &[(u128, &str)]) -> SharedSettings {
            let mut held = base();
            for (n, name) in names {
                let skill = skill(*n, name);
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Skill(skill.id)),
                    Stamp { seq: 1, by: id(A) },
                );
                held.skills.insert(skill.id, skill);
                held.skill_seen.insert(id(A), 1);
            }
            held
        }

        fn holding(lessons: &[Lesson]) -> SharedSettings {
            let mut held = with_skills(&[(100, SKILL), (101, "other")]);
            for lesson in lessons {
                held.lessons.insert(lesson.id, lesson.clone());
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Lesson(lesson.id)),
                    Stamp { seq: 1, by: id(A) },
                );
            }
            held
        }

        fn facts(protocols: &[(u128, u16)]) -> Facts {
            Facts {
                me: id(A),
                protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn all_on_13() -> Facts {
            facts(&[(A, LESSONS_SINCE), (B, LESSONS_SINCE)])
        }

        fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, facts).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about a lesson"),
                Verdict::Removes { .. } => panic!("took an account out of disabled for a lesson"),
            }
        }

        fn made(held: &SharedSettings, edit: &Edit) -> Lesson {
            match judged(held, edit, &all_on_13()) {
                Ok(Edit::AddLesson { lesson }) => lesson,
                other => panic!("not an add: {other:?}"),
            }
        }

        fn refused(held: &SharedSettings, edit: &Edit) -> Refusal {
            let refusal = judged(held, edit, &all_on_13()).unwrap_err();
            assert_eq!(refusal.field, Some("lesson"), "{refusal:?}");
            refusal
        }

        fn fifty(skill: &str, from: u8) -> Vec<Lesson> {
            (from..from + 50).map(|n| of_skill(n, skill)).collect()
        }

        #[test]
        fn an_add_of_a_new_lesson_holds_with_exported_false_whatever_was_sent() {
            let held = holding(&[]);
            assert_eq!(made(&held, &add(lesson(1))), lesson(1));
            assert_eq!(made(&held, &add(written(1))), lesson(1));
            let padded = Lesson {
                text: "  \n- spaced out\n\n ".into(),
                ..written(2)
            };
            assert_eq!(
                made(&held, &add(padded)),
                Lesson {
                    text: "- spaced out".into(),
                    ..lesson(2)
                }
            );
        }

        #[test]
        fn an_add_is_refused_when_this_copy_holds_a_stamp_for_the_id_live_or_removed() {
            let mut held = holding(&[lesson(1)]);
            let again = add(Lesson {
                text: SECRET.into(),
                ..lesson(1)
            });
            let refusal = refused(&held, &again);
            assert!(!refusal.why.contains(SECRET), "{refusal:?}");
            held.lessons.clear();
            assert!(held.stamps.contains_key(&stamp_key(1)));
            let refusal = refused(&held, &again);
            assert!(!refusal.why.contains(SECRET), "{refusal:?}");
            assert!(judged(&held, &add(lesson(2)), &all_on_13()).is_ok());
        }

        #[test]
        fn a_live_lesson_id_with_no_stamp_refuses_an_add_under_that_id() {
            let mut held = holding(&[]);
            held.lessons.insert(lid(1), lesson(1));
            assert!(!held.stamps.contains_key(&stamp_key(1)));
            refused(&held, &add(lesson(1)));
        }

        #[test]
        fn an_add_for_a_skill_whose_name_does_not_fit_is_refused() {
            let held = holding(&[]);
            refused(&held, &add(of_skill(1, "Weekly-Deps")));
            refused(&held, &add(of_skill(1, "")));
            refused(&held, &add(of_skill(1, "Bad_Name")));
            assert!(judged(&held, &add(of_skill(1, "other")), &all_on_13()).is_ok());
        }

        mod lessons_for_any_skill {
            use super::*;

            #[test]
            fn an_add_for_a_skill_no_setting_holds_is_accepted_when_the_name_fits() {
                let held = holding(&[]);
                assert!(judged(&held, &add(of_skill(1, "absent")), &all_on_13()).is_ok());
                assert!(judged(&with_skills(&[]), &add(lesson(1)), &all_on_13()).is_ok());
                let mut removed = holding(&[]);
                removed.skills.clear();
                assert!(judged(&removed, &add(lesson(1)), &all_on_13()).is_ok());
            }

            #[test]
            fn an_add_with_a_bad_name_is_refused_with_the_name_text() {
                let refusal = refused(&holding(&[]), &add(of_skill(1, "Bad_Name")));
                assert_eq!(
                    refusal.why,
                    "the skill name is not 1 to 64 lowercase letters, digits and hyphens"
                );
            }

            #[test]
            fn the_cap_of_50_applies_to_a_skill_no_setting_holds() {
                let held = holding(&fifty("absent", 1));
                refused(&held, &add(of_skill(200, "absent")));
            }
        }

        #[test]
        fn an_add_of_empty_or_over_long_text_is_refused_and_the_text_is_counted_trimmed_in_bytes() {
            let held = holding(&[]);
            let with = |text: String| add(Lesson { text, ..lesson(1) });
            for text in [
                String::new(),
                " ".into(),
                "\n\t \u{a0}\n".into(),
                "x".repeat(4097),
                format!("{SECRET}{}", "x".repeat(4096)),
                "\u{e9}".repeat(2049),
                format!("  {}  ", "y".repeat(4097)),
            ] {
                let refusal = refused(&held, &with(text.clone()));
                assert!(!refusal.why.contains(SECRET), "{refusal:?}");
            }
            for text in [
                "x".into(),
                "x".repeat(4096),
                "\u{e9}".repeat(2048),
                format!("\n  {}  \n", "z".repeat(4096)),
            ] {
                let out = made(&held, &with(text.clone()));
                assert_eq!(out.text, text.trim());
            }
        }

        #[test]
        fn the_51st_lesson_of_a_skill_is_refused_new_and_written_alike() {
            let mut lessons = fifty(SKILL, 1);
            for lesson in lessons.iter_mut().step_by(2) {
                lesson.exported = true;
            }
            let held = holding(&lessons);
            assert_eq!(held.lessons.len(), 50);
            let refusal = refused(&held, &add(lesson(200)));
            assert!(!refusal.why.contains("- lesson"), "{refusal:?}");
            refused(&held, &add(written(201)));
            assert!(judged(&held, &add(of_skill(202, "other")), &all_on_13()).is_ok());

            let mut forty_nine = lessons.clone();
            forty_nine.pop();
            assert!(judged(&holding(&forty_nine), &add(lesson(200)), &all_on_13()).is_ok());

            let mut removed = held.clone();
            removed.lessons.remove(&lid(3));
            assert!(judged(&removed, &add(lesson(200)), &all_on_13()).is_ok());

            let others = holding(&fifty("other", 1));
            assert!(judged(&others, &add(lesson(200)), &all_on_13()).is_ok());
            refused(&others, &add(of_skill(200, "other")));
        }

        mod lessons_switch {
            use super::*;

            const WRITTEN_BY_THE_SWITCH: &str =
                "lessons are written by the machine with the lessons switch on";

            #[test]
            fn an_export_is_refused_whether_or_not_the_lesson_is_held() {
                for held in [
                    holding(&[]),
                    holding(&[lesson(1)]),
                    holding(&[written(1)]),
                    holding(&fifty(SKILL, 1)),
                ] {
                    assert_eq!(refused(&held, &export(1)).why, WRITTEN_BY_THE_SWITCH);
                }
            }

            #[test]
            fn an_export_is_refused_whatever_protocol_the_peers_speak() {
                let held = holding(&[lesson(1)]);
                for protocols in [
                    facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
                    facts(&[(A, LESSONS_SINCE)]),
                    facts(&[]),
                ] {
                    let refusal = judged(&held, &export(1), &protocols).unwrap_err();
                    assert_eq!(refusal.why, WRITTEN_BY_THE_SWITCH);
                }
            }

            #[tokio::test]
            async fn an_export_sent_to_the_coordinator_is_refused_and_the_lesson_stays_held() {
                let (_dir, coordinator) = alone();
                coordinator.edit(add(lesson(1))).await.unwrap();
                let why = lesson_refusal(coordinator.edit(export(1)).await).unwrap();
                assert!(why.contains(WRITTEN_BY_THE_SWITCH), "{why}");
                let held = coordinator.held().await.unwrap();
                assert_eq!(held.lessons[&lid(1)], lesson(1));
            }
        }

        #[test]
        fn a_lesson_whose_skill_is_no_longer_held_can_still_be_removed() {
            let mut held = holding(&[lesson(1)]);
            held.skills.clear();
            assert_eq!(judged(&held, &remove(1), &all_on_13()), Ok(remove(1)));
        }

        #[test]
        fn a_remove_holds_only_for_a_held_lesson() {
            let held = holding(&[lesson(1)]);
            assert_eq!(judged(&held, &remove(1), &all_on_13()), Ok(remove(1)));
            refused(&held, &remove(2));
            let mut gone = held.clone();
            gone.lessons.clear();
            refused(&gone, &remove(1));
        }

        #[test]
        fn an_add_is_refused_unless_every_listed_machine_speaks_protocol_13() {
            let held = holding(&[]);
            let edit = add(lesson(1));
            assert!(judged(&held, &edit, &facts(&[(B, LESSONS_SINCE)])).is_ok());
            let refusal = judged(
                &held,
                &edit,
                &facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
            )
            .unwrap_err();
            assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
            assert!(refusal.why.contains("protocol 12"), "{refusal:?}");
            assert!(refusal.why.starts_with(LESSON_ROLLOUT), "{refusal:?}");
            assert_eq!(refusal.field, Some("lesson"));
            let refusal = judged(&held, &edit, &facts(&[(A, LESSONS_SINCE)])).unwrap_err();
            assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
            assert!(refusal.why.contains("not known"), "{refusal:?}");
            assert!(refusal.why.starts_with(LESSON_ROLLOUT), "{refusal:?}");
            assert_eq!(refusal.field, Some("lesson"));
            assert!(judged(&held, &edit, &facts(&[])).is_err());
        }

        #[test]
        fn a_remove_passes_with_a_listed_peer_behind_or_unknown() {
            let held = holding(&[lesson(1)]);
            for protocols in [
                facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
                facts(&[(A, LESSONS_SINCE)]),
                facts(&[(A, 4), (B, 4)]),
                facts(&[]),
            ] {
                assert_eq!(judged(&held, &remove(1), &protocols), Ok(remove(1)));
            }
        }

        #[test]
        fn a_lesson_edit_is_numbered_and_raises_only_the_lesson_seen() {
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            assert_eq!(held.lessons[&lid(1)], lesson(1));
            assert_eq!(held.stamps[&stamp_key(1)], Stamp { seq: 2, by: id(A) });
            assert_eq!(*held.lesson_seen, [(id(A), 2)].into());
            assert!(held.host_seen.is_empty() && held.schedule_seen.is_empty());
            assert_eq!(*held.skill_seen, [(id(A), 1)].into());
            let held = numbered(&held, &set_host(5), id(B));
            let held = numbered(&held, &remove(1), id(B));
            assert!(held.lessons.is_empty());
            assert_eq!(held.stamps[&stamp_key(1)], Stamp { seq: 4, by: id(B) });
            assert_eq!(*held.lesson_seen, [(id(A), 2), (id(B), 4)].into());
            assert_eq!(*held.host_seen, [(id(B), 3)].into());
        }

        #[test]
        fn an_export_numbered_as_its_rewrite_restamps_the_lesson_and_holds_it_written() {
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let out = numbered(&held, &add(written(1)), id(B));
            assert_eq!(out.lessons[&lid(1)], written(1));
            assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 3, by: id(B) });
        }

        #[test]
        fn a_raw_export_handed_to_numbered_leaves_the_held_value_and_never_removes_it() {
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let out = numbered(&held, &export(1), id(B));
            assert_eq!(out.lessons[&lid(1)], lesson(1));
            assert_eq!(out.lessons.len(), 1);
            let missing = numbered(&held, &export(9), id(B));
            assert_eq!(missing, held);
            assert!(missing.lessons.contains_key(&lid(1)));
            let removed = numbered(&held, &remove(1), id(A));
            assert_eq!(numbered(&removed, &export(1), id(B)), removed);
        }

        #[test]
        fn a_lesson_never_raises_an_overwritten_item_whatever_two_sides_did() {
            let start = holding(&[]);
            let a = numbered(&start, &add(lesson(1)), id(A));
            let b = numbered(
                &numbered(&start, &set_host(1), id(B)),
                &add(Lesson {
                    text: "- the other side".into(),
                    ..lesson(1)
                }),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(out.lessons[&lid(1)].text, "- the other side");
            assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 3, by: id(B) });
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

            let removed = numbered(&a, &remove(1), id(A));
            let edited = numbered(&b, &set_host(1), id(B));
            assert!(merged(&removed, &edited).overwritten.is_empty());
        }

        #[test]
        fn two_sides_that_each_add_a_lesson_to_one_skill_keep_both() {
            let start = holding(&[]);
            let a = numbered(&start, &add(lesson(1)), id(A));
            let b = numbered(&start, &add(lesson(2)), id(B));
            let out = merged(&a, &b);
            assert_eq!(out.lessons.len(), 2);
            assert_eq!(out.lessons[&lid(1)], lesson(1));
            assert_eq!(out.lessons[&lid(2)], lesson(2));
            assert_eq!(*out.lesson_seen, [(id(A), 2), (id(B), 2)].into());
            assert!(out.overwritten.is_empty());
            assert_eq!(out.skills, start.skills);
        }

        #[test]
        fn exported_is_the_or_of_the_two_whichever_side_holds_the_higher_stamp() {
            let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let exported = numbered(&start, &add(written(1)), id(A));
            let later = numbered(
                &numbered(&start, &set_host(1), id(B)),
                &add(Lesson {
                    text: "- later text".into(),
                    ..lesson(1)
                }),
                id(B),
            );
            assert!(later.stamps[&stamp_key(1)] > exported.stamps[&stamp_key(1)]);
            let out = merged(&exported, &later);
            assert_eq!(out.lessons[&lid(1)].text, "- later text");
            assert!(out.lessons[&lid(1)].exported);
            assert_eq!(out.stamps[&stamp_key(1)], later.stamps[&stamp_key(1)]);

            let earlier = numbered(&start, &add(lesson(1)), id(A));
            let later_written = numbered(
                &numbered(&start, &set_host(1), id(B)),
                &add(Lesson {
                    text: "- later text".into(),
                    ..written(1)
                }),
                id(B),
            );
            let out = merged(&earlier, &later_written);
            assert!(out.lessons[&lid(1)].exported);
            assert_eq!(out.lessons[&lid(1)].text, "- later text");

            let neither = merged(&start, &earlier);
            assert!(!neither.lessons[&lid(1)].exported);
        }

        #[test]
        fn the_other_fields_follow_the_higher_stamp() {
            let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let high = Lesson {
                text: "- high".into(),
                at: 99,
                project: Some(ProjectId(uuid::Uuid::from_u128(3))),
                session: SessionId(uuid::Uuid::from_u128(77)),
                ..written(1)
            };
            let a = numbered(&start, &add(written(1)), id(A));
            let b = numbered(
                &numbered(&start, &set_host(1), id(B)),
                &add(high.clone()),
                id(B),
            );
            assert_eq!(merged(&a, &b).lessons[&lid(1)], high);
        }

        #[test]
        fn a_removed_lesson_stays_removed_whatever_the_stamps() {
            let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let removed = numbered(&start, &remove(1), id(A));
            let far = numbered(&start, &add(written(1)), id(B));
            let far = numbered(&far, &add(written(1)), id(B));
            assert!(far.stamps[&stamp_key(1)] > removed.stamps[&stamp_key(1)]);
            let out = merged(&removed, &far);
            assert!(out.lessons.is_empty(), "{out:?}");
            assert_eq!(out.stamps[&stamp_key(1)], removed.stamps[&stamp_key(1)]);
            assert!(out.overwritten.is_empty());
        }

        #[test]
        fn two_removals_keep_the_higher_stamp() {
            let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let a = numbered(&start, &remove(1), id(A));
            let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
            let out = merged(&a, &b);
            assert!(out.lessons.is_empty());
            assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 4, by: id(B) });
        }

        #[test]
        fn a_lesson_absent_with_no_removed_stamp_is_not_a_removal() {
            let a = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let out = merged(&a, &holding(&[]));
            assert_eq!(out.lessons[&lid(1)], lesson(1));
        }

        #[test]
        fn a_merge_may_leave_a_skill_over_50_lessons_and_only_new_adds_are_refused() {
            let left = holding(&fifty(SKILL, 1)[..30]);
            let right = holding(&fifty(SKILL, 31)[..30]);
            let out = merged(&left, &right);
            assert_eq!(out.lessons.len(), 60);
            refused(&out, &add(lesson(200)));
            assert_eq!(judged(&out, &remove(5), &all_on_13()), Ok(remove(5)));
            let after = numbered(&out, &add(written(5)), id(A));
            assert_eq!(after.lessons.len(), 60);
        }

        #[test]
        fn a_copy_whose_lesson_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
            let mut held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            held.lesson_seen.clear();
            let out = merge(&held, &holding(&[]));
            assert_eq!(out.seq, held.seq, "{out:?}");
            assert_eq!(*out.lesson_seen, [(id(A), 2)].into());
        }

        #[test]
        fn a_copy_from_before_lessons_takes_them_back_whole_and_merges_to_the_held_copy() {
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &Edit::Dismiss { setting: key(1) }, id(A));
            let mut copy = held.for_protocol(BEFORE_LESSONS);
            assert_ne!(copy, held);
            assert_eq!(copy.host, held.host);
            assert_eq!(copy.skills, held.skills);
            keep_family(&held, &mut copy, Family::Lesson);
            assert_eq!(copy, held);
            assert_eq!(
                with_copy(&held, BEFORE_LESSONS, held.for_protocol(BEFORE_LESSONS)),
                held
            );

            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_LESSONS);
            let out = with_copy(&held, BEFORE_LESSONS, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.lessons, held.lessons);
            assert_eq!(out.lesson_seen, held.lesson_seen);
            assert_eq!(out.overwritten, held.overwritten);
            for (key, stamp) in held.stamps.iter().filter(|(k, _)| k.setting().is_lesson()) {
                assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
            }
        }

        #[test]
        fn copies_passed_between_a_protocol_12_and_a_protocol_13_machine_keep_their_number() {
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            let held = numbered(&held, &set_host(5), id(A));
            let held = numbered(&held, &set_project(7, "p"), id(A));
            let mut older = held.for_protocol(BEFORE_LESSONS);
            let mut newer = held.clone();
            for exchange in 0..20 {
                older =
                    merge(&older, &newer.for_protocol(BEFORE_LESSONS)).for_protocol(BEFORE_LESSONS);
                newer = with_copy(&newer, BEFORE_LESSONS, older.clone());
                assert_eq!(newer, held, "exchange {exchange}");
                assert_eq!(older.seq, held.seq, "exchange {exchange}");
            }
        }

        #[tokio::test]
        async fn taking_a_copy_raises_the_lesson_seen_only_from_a_peer_on_protocol_13() {
            let (_dir, coordinator) = alone();
            let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
            theirs.lesson_seen.insert(id(9), 40);

            coordinator
                .take_settings(id(B), BEFORE_LESSONS, theirs.clone())
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(after.lesson_seen, held.lesson_seen, "from protocol 12");

            coordinator
                .take_settings(id(B), LESSONS_SINCE, theirs)
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(*after.lesson_seen, [(id(A), 2), (id(9), 40)].into());
        }

        #[test]
        fn a_lesson_edit_is_not_sent_to_an_acting_machine_on_a_protocol_before_13() {
            let (_dir, coordinator) = alone();
            let dismiss = Edit::Dismiss { setting: key(1) };
            for (speaks, expected) in [
                (4, Some(4)),
                (8, Some(8)),
                (9, Some(9)),
                (12, Some(12)),
                (BEFORE_LESSONS, Some(BEFORE_LESSONS)),
                (LESSONS_SINCE, None),
            ] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                for edit in [add(lesson(1)), export(1), remove(1), dismiss.clone()] {
                    assert_eq!(
                        coordinator.uncarried(id(B), &edit, Default::default()),
                        expected,
                        "{speaks}: {edit:?}"
                    );
                }
            }
        }

        #[test]
        fn an_acting_machine_too_old_for_lessons_says_so_and_names_protocol_13() {
            let acting = id(B);
            for speaks in [4, 5, 7, 8, 9, 10, 11, 12] {
                let text = CoordinatorError::Older { acting, speaks }.to_string();
                assert!(text.contains(&format!("protocol {speaks}")), "{text}");
                assert!(text.contains("lesson"), "{speaks}: {text}");
                assert!(text.contains("protocol 13"), "{speaks}: {text}");
            }
            let text = CoordinatorError::Older { acting, speaks: 12 }.to_string();
            assert!(!text.contains("skill"), "{text}");
        }

        #[test]
        fn a_forwarded_lesson_edit_is_refused_naming_the_protocol_it_needs() {
            let acting = id(B);
            for setting in [key(1), SettingKey::Lesson(lid(200))] {
                let text = passed_on_refusal(&setting, acting, 12);
                assert!(text.contains("lesson settings need protocol 13"), "{text}");
                assert!(text.contains(&acting.to_string()), "{text}");
                assert!(text.contains("protocol 12"), "{text}");
            }
        }

        fn lesson_refusal(made: Result<Stamp, CoordinatorError>) -> Option<String> {
            match made {
                Err(CoordinatorError::Conflict { reason, field, .. }) => {
                    assert_eq!(field.as_deref(), Some("lesson"), "{reason}");
                    Some(reason)
                }
                other => panic!("not a rule refusal: {other:?}"),
            }
        }

        #[tokio::test]
        async fn a_lesson_is_added_and_removed_through_the_coordinator() {
            let (_dir, coordinator) = alone();
            coordinator.edit(add(written(1))).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.lessons[&lid(1)], lesson(1));
            lesson_refusal(coordinator.edit(add(lesson(1))).await);

            coordinator.edit(add(lesson(2))).await.unwrap();
            coordinator.edit(remove(1)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.lessons.keys().collect::<Vec<_>>(), [&lid(2)]);
            assert!(held.stamps.contains_key(&stamp_key(1)));
            for edit in [
                add(lesson(1)),
                remove(1),
                export(1),
                add(of_skill(3, "Bad_Name")),
            ] {
                let why = lesson_refusal(coordinator.edit(edit).await).unwrap();
                assert!(!why.contains("- lesson"), "{why}");
            }
        }

        #[tokio::test]
        async fn the_51st_lesson_is_refused_through_the_coordinator() {
            let (_dir, coordinator) = alone();
            for n in 1..=50 {
                coordinator.edit(add(lesson(n))).await.unwrap();
            }
            lesson_refusal(coordinator.edit(add(lesson(51))).await);
            let held = coordinator.held().await.unwrap();
            assert_eq!(held.lessons.len(), 50);
        }

        #[test]
        fn put_drops_a_lesson_whose_id_is_not_its_keys() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let wrong = stamp_key(1);
            let value = || Some(Value::Setting(SettingValue::Lesson(lesson(2))));
            let mut settings = base();
            crate::coordinator::put(&mut settings, &wrong, value(), stamp);
            assert!(settings.lessons.is_empty());
            let mut settings = holding(&[lesson(1)]);
            crate::coordinator::put(&mut settings, &wrong, value(), stamp);
            assert!(settings.lessons.is_empty());
            let right = Some(Value::Setting(SettingValue::Lesson(lesson(1))));
            crate::coordinator::put(&mut settings, &wrong, right, stamp);
            assert_eq!(settings.lessons[&lid(1)], lesson(1));
        }

        mod protocol_across_restart {
            use super::*;

            fn reopened(dir: &tempfile::TempDir) -> (Arc<Mutex<Store>>, Arc<Coordinator>) {
                let me = id(A);
                let store = Arc::new(Mutex::new(
                    Store::open(dir.path().join("foundry.db")).unwrap(),
                ));
                let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
                (store.clone(), Arc::new(Coordinator::new(me, store, peers)))
            }

            fn seeded(kept: &[(u128, u16)]) -> tempfile::TempDir {
                let dir = tempfile::tempdir().unwrap();
                let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
                store.apply_settings(holding(&[])).unwrap();
                for (n, protocol) in kept {
                    store.note_factory_link(id(*n), *protocol).unwrap();
                }
                dir
            }

            async fn refusal(coordinator: &Coordinator) -> String {
                match coordinator
                    .number(Some(EditId::random()), &add(lesson(1)))
                    .await
                {
                    Err(Unnumbered::Breaks(Refusal { why, .. })) => why,
                    Err(Unnumbered::Store { .. }) => panic!("a store error"),
                    Ok(_) => panic!("numbered an add that breaks a rule"),
                }
            }

            async fn numbers(coordinator: &Coordinator) {
                match coordinator
                    .number(Some(EditId::random()), &add(lesson(1)))
                    .await
                {
                    Ok(_) => {}
                    Err(Unnumbered::Breaks(Refusal { why, .. })) => panic!("refused: {why}"),
                    Err(Unnumbered::Store { .. }) => panic!("a store error"),
                }
            }

            #[tokio::test]
            async fn a_kept_protocol_numbers_an_add_with_the_machine_not_linked() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                let (_store, coordinator) = reopened(&dir);
                numbers(&coordinator).await;
            }

            #[tokio::test]
            async fn nothing_kept_refuses_an_add_as_not_known() {
                let dir = seeded(&[]);
                let (_store, coordinator) = reopened(&dir);
                let why = refusal(&coordinator).await;
                assert!(why.contains("is not known"), "{why}");
            }

            #[tokio::test(start_paused = true)]
            async fn an_add_refused_for_the_rollout_reaches_the_lessons_queue_as_one_to_wait_out() {
                for kept in [&[][..], &[(B, BEFORE_LESSONS)][..]] {
                    let dir = seeded(kept);
                    let (_store, coordinator) = reopened(&dir);
                    match Edits::edit(&*coordinator, add(lesson(1))).await {
                        Err(NotAdded::Again(text)) => {
                            assert!(text.contains("cannot add a lesson while"), "{text}");
                        }
                        other => panic!("{other:?}"),
                    }
                }
            }

            #[tokio::test(start_paused = true)]
            async fn an_add_every_listed_machine_can_hold_passes_the_lessons_port() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                let (_store, coordinator) = reopened(&dir);
                Edits::edit(&*coordinator, add(lesson(1))).await.unwrap();
            }

            #[tokio::test]
            async fn a_copy_taken_before_a_restart_is_loaded_after_it() {
                let dir = seeded(&[]);
                let (_store, first) = reopened(&dir);
                first
                    .take_settings(id(B), LESSONS_SINCE, holding(&[]))
                    .await
                    .unwrap();
                drop(first);
                let (_store, second) = reopened(&dir);
                assert_eq!(lock(&second.speaks)[&id(B)], LESSONS_SINCE);
                numbers(&second).await;
            }

            #[tokio::test]
            async fn a_lower_protocol_after_a_restart_replaces_the_kept_one() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                let (store, coordinator) = reopened(&dir);
                coordinator
                    .take_settings(id(B), BEFORE_LESSONS, holding(&[]))
                    .await
                    .unwrap();
                assert_eq!(
                    lock(&store).factory_catch_up(id(B)).unwrap().spoke,
                    Some(BEFORE_LESSONS)
                );
                let why = refusal(&coordinator).await;
                assert!(!why.contains("is not known"), "{why}");
                assert!(why.contains(&BEFORE_LESSONS.to_string()), "{why}");
                drop(coordinator);
                let (_store, next) = reopened(&dir);
                let why = refusal(&next).await;
                assert!(!why.contains("is not known"), "{why}");
                assert!(why.contains(&BEFORE_LESSONS.to_string()), "{why}");
            }

            #[tokio::test]
            async fn a_copy_on_the_protocol_already_noted_is_still_merged() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                let (store, coordinator) = reopened(&dir);
                let mut theirs = holding(&[lesson(1)]);
                theirs.seq = 1;
                coordinator
                    .take_settings(id(B), LESSONS_SINCE, theirs)
                    .await
                    .unwrap();
                let store = lock(&store);
                assert_eq!(
                    store.factory_catch_up(id(B)).unwrap().spoke,
                    Some(LESSONS_SINCE)
                );
                assert!(store.settings().unwrap().lessons.contains_key(&lid(1)));
            }

            fn without_the_link_note(dir: &tempfile::TempDir) {
                rusqlite::Connection::open(dir.path().join("foundry.db"))
                    .unwrap()
                    .execute_batch("DROP TABLE factory_catch_up")
                    .unwrap();
            }

            #[tokio::test]
            async fn a_copy_is_taken_when_the_link_note_cannot_be_written() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                let (store, coordinator) = reopened(&dir);
                without_the_link_note(&dir);
                let mut theirs = holding(&[lesson(1)]);
                theirs.seq = 1;
                coordinator
                    .take_settings(id(B), LESSONS_SINCE, theirs)
                    .await
                    .unwrap();
                assert!(
                    lock(&store)
                        .settings()
                        .unwrap()
                        .lessons
                        .contains_key(&lid(1))
                );
                assert_eq!(lock(&coordinator.speaks)[&id(B)], LESSONS_SINCE);
                assert!(lock(&coordinator.taken).contains_key(&id(B)));
            }

            #[tokio::test]
            async fn nothing_is_loaded_when_the_link_notes_cannot_be_read() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                without_the_link_note(&dir);
                let (_store, coordinator) = reopened(&dir);
                assert!(lock(&coordinator.speaks).is_empty());
                let why = refusal(&coordinator).await;
                assert!(why.contains("is not known"), "{why}");
            }

            #[tokio::test]
            async fn a_copy_on_another_protocol_leaves_the_catch_up_mark() {
                let dir = seeded(&[(B, LESSONS_SINCE)]);
                Store::open(dir.path().join("foundry.db"))
                    .unwrap()
                    .factory_caught_up(id(B), LESSONS_SINCE)
                    .unwrap();
                let (store, coordinator) = reopened(&dir);
                coordinator
                    .take_settings(id(B), BEFORE_LESSONS, holding(&[]))
                    .await
                    .unwrap();
                assert_eq!(
                    lock(&store).factory_catch_up(id(B)).unwrap(),
                    crate::store::factory::CatchUp {
                        spoke: Some(BEFORE_LESSONS),
                        done: Some(LESSONS_SINCE)
                    }
                );
            }

            #[tokio::test]
            async fn a_copy_on_a_higher_protocol_notes_the_link_and_no_catch_up() {
                let dir = seeded(&[(B, BEFORE_LESSONS)]);
                let (store, coordinator) = reopened(&dir);
                coordinator
                    .take_settings(id(B), LESSONS_SINCE, holding(&[]))
                    .await
                    .unwrap();
                assert_eq!(
                    lock(&store).factory_catch_up(id(B)).unwrap(),
                    crate::store::factory::CatchUp {
                        spoke: Some(LESSONS_SINCE),
                        done: None
                    }
                );
            }

            #[tokio::test]
            async fn a_copy_on_a_higher_protocol_leaves_a_lower_catch_up_mark() {
                let dir = seeded(&[(B, BEFORE_LESSONS)]);
                Store::open(dir.path().join("foundry.db"))
                    .unwrap()
                    .factory_caught_up(id(B), BEFORE_LESSONS)
                    .unwrap();
                let (store, coordinator) = reopened(&dir);
                coordinator
                    .take_settings(id(B), LESSONS_SINCE, holding(&[]))
                    .await
                    .unwrap();
                assert_eq!(
                    lock(&store).factory_catch_up(id(B)).unwrap(),
                    crate::store::factory::CatchUp {
                        spoke: Some(LESSONS_SINCE),
                        done: Some(BEFORE_LESSONS)
                    }
                );
            }

            #[tokio::test]
            async fn a_loaded_lower_protocol_leaves_an_add_uncarried() {
                let dir = seeded(&[(B, BEFORE_LESSONS)]);
                let (_store, coordinator) = reopened(&dir);
                assert_eq!(
                    coordinator.uncarried(id(B), &add(lesson(1)), Default::default()),
                    Some(BEFORE_LESSONS)
                );
            }

            #[tokio::test]
            async fn a_machine_no_longer_listed_is_not_loaded() {
                let dir = seeded(&[(B, LESSONS_SINCE), (9, LESSONS_SINCE)]);
                let (_store, coordinator) = reopened(&dir);
                let speaks = lock(&coordinator.speaks);
                assert_eq!(speaks.get(&id(B)), Some(&LESSONS_SINCE));
                assert!(!speaks.contains_key(&id(9)));
            }
        }
    }

    mod accounts {
        use foundry_proto::factory::{IdentityKey, Provider};
        use foundry_proto::messages::ACCOUNTS_SINCE;
        use foundry_proto::settings::SessionDefaults;

        use super::*;

        const BEFORE_ACCOUNTS: u16 = ACCOUNTS_SINCE - 1;
        const CLAUDE: Provider = Provider::Claude;

        fn who(n: u8) -> IdentityKey {
            IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
        }

        fn order_key() -> SettingKey {
            SettingKey::AccountOrder(CLAUDE)
        }

        fn set_order(order: &[u8]) -> Edit {
            Edit::SetAccountOrder {
                provider: CLAUDE,
                order: order.iter().map(|n| who(*n)).collect(),
            }
        }

        fn append(n: u8) -> Edit {
            Edit::AppendAccount {
                provider: CLAUDE,
                identity: who(n),
            }
        }

        fn disable(n: u8, disabled: bool) -> Edit {
            Edit::DisableAccount {
                provider: CLAUDE,
                identity: who(n),
                disabled,
            }
        }

        fn remove(n: u8, removed: bool) -> Edit {
            Edit::RemoveAccount {
                provider: CLAUDE,
                identity: who(n),
                removed,
                re_add: None,
            }
        }

        fn defaults(model: &str, effort: &str) -> SessionDefaults {
            SessionDefaults {
                provider: CLAUDE.as_str().into(),
                model: model.into(),
                effort: effort.into(),
            }
        }

        fn order_of(settings: &SharedSettings) -> Vec<IdentityKey> {
            settings
                .accounts
                .providers
                .get(&CLAUDE)
                .map(|held| held.order.clone())
                .unwrap_or_default()
        }

        fn ids(ns: &[u8]) -> Vec<IdentityKey> {
            ns.iter().map(|n| who(*n)).collect()
        }

        fn set_of(ns: &[u8]) -> BTreeSet<IdentityKey> {
            ns.iter().map(|n| who(*n)).collect()
        }

        fn facts() -> Facts {
            Facts {
                me: id(A),
                protocols: [(id(A), ACCOUNTS_SINCE), (id(B), ACCOUNTS_SINCE)].into(),
                now: 0,
                vims: None,
                sender_speaks: None,
            }
        }

        fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            match breaks(&store, held, edit, &facts()).unwrap() {
                Verdict::Holds(edit) => Ok(edit),
                Verdict::Breaks(refusal) => Err(refusal),
                Verdict::Ask(_) => panic!("asked Vims about an account setting"),
                Verdict::Removes {
                    provider,
                    removed,
                    disabled: None,
                    ..
                } => Ok(Edit::SetRemovedAccounts { provider, removed }),
                Verdict::Removes { .. } => {
                    panic!("took an account out of disabled for an account setting")
                }
            }
        }

        fn refused(held: &SharedSettings, edit: &Edit) -> Refusal {
            let refusal = judged(held, edit).unwrap_err();
            assert_eq!(refusal.field, Some("account"), "{refusal:?}");
            refusal
        }

        fn holding(order: &[u8]) -> SharedSettings {
            numbered(&base(), &set_order(order), id(A))
        }

        #[test]
        fn an_account_edit_is_numbered_and_raises_only_the_account_seen() {
            let held = numbered(&base(), &set_order(&[1, 2]), id(A));
            assert_eq!(order_of(&held), ids(&[1, 2]));
            assert_eq!(
                held.stamps[&StampKey::Setting(order_key())],
                Stamp { seq: 2, by: id(A) }
            );
            assert_eq!(*held.account_seen, [(id(A), 2)].into());
            assert!(held.lesson_seen.is_empty() && held.host_seen.is_empty());
            let held = numbered(&held, &set_host(5), id(B));
            let edit = Edit::SetAccountDefaults {
                defaults: defaults("sonnet", "max"),
            };
            let held = numbered(&held, &edit, id(B));
            assert_eq!(held.accounts.session_defaults(), defaults("sonnet", "max"));
            assert_eq!(*held.account_seen, [(id(A), 2), (id(B), 4)].into());
            assert_eq!(*held.host_seen, [(id(B), 3)].into());
            let held = numbered(
                &held,
                &Edit::SetDisabledAccounts {
                    provider: CLAUDE,
                    disabled: set_of(&[2]),
                },
                id(A),
            );
            let held = numbered(
                &held,
                &Edit::SetRemovedAccounts {
                    provider: CLAUDE,
                    removed: set_of(&[3]),
                },
                id(A),
            );
            let claude = &held.accounts.providers[&CLAUDE];
            assert_eq!(claude.disabled, set_of(&[2]));
            assert_eq!(claude.removed, set_of(&[3]));
            assert_eq!(claude.order, ids(&[1, 2]));
        }

        #[test]
        fn with_nothing_set_the_defaults_read_as_claude_opus_high() {
            assert_eq!(base().accounts.session_defaults(), defaults("opus", "high"));
        }

        #[test]
        fn an_append_holds_as_the_order_with_the_identity_at_its_end() {
            assert_eq!(judged(&base(), &append(1)), Ok(set_order(&[1])));
            let held = holding(&[1, 2]);
            assert_eq!(judged(&held, &append(3)), Ok(set_order(&[1, 2, 3])));
        }

        #[test]
        fn an_append_of_an_identity_already_in_the_order_leaves_the_order_as_it_is() {
            let held = holding(&[1, 2]);
            assert_eq!(judged(&held, &append(1)), Ok(set_order(&[1, 2])));
            assert_eq!(judged(&held, &append(2)), Ok(set_order(&[1, 2])));
        }

        #[test]
        fn an_append_applied_twice_leaves_one_entry() {
            let mut held = base();
            for _ in 0..2 {
                let edit = judged(&held, &append(1)).unwrap();
                held = numbered(&held, &edit, id(A));
            }
            assert_eq!(order_of(&held), ids(&[1]));
        }

        #[test]
        fn a_raw_append_handed_to_numbered_leaves_the_held_order() {
            let held = holding(&[1]);
            assert_eq!(order_of(&numbered(&held, &append(2), id(B))), ids(&[1]));
            assert_eq!(numbered(&base(), &append(2), id(B)), base());
        }

        #[test]
        fn disable_and_remove_hold_as_the_held_set_with_the_identity_in_or_out() {
            let held = holding(&[1, 2]);
            assert_eq!(
                judged(&held, &disable(2, true)),
                Ok(Edit::SetDisabledAccounts {
                    provider: CLAUDE,
                    disabled: set_of(&[2]),
                })
            );
            let held = numbered(&held, &judged(&held, &disable(2, true)).unwrap(), id(A));
            assert_eq!(
                judged(&held, &disable(1, true)),
                Ok(Edit::SetDisabledAccounts {
                    provider: CLAUDE,
                    disabled: set_of(&[1, 2]),
                })
            );
            assert_eq!(
                judged(&held, &disable(2, false)),
                Ok(Edit::SetDisabledAccounts {
                    provider: CLAUDE,
                    disabled: set_of(&[]),
                })
            );
            assert_eq!(
                judged(&held, &remove(3, true)),
                Ok(Edit::SetRemovedAccounts {
                    provider: CLAUDE,
                    removed: set_of(&[3]),
                })
            );
            let held = numbered(&held, &judged(&held, &remove(3, true)).unwrap(), id(A));
            assert_eq!(
                judged(&held, &remove(3, true)),
                Ok(Edit::SetRemovedAccounts {
                    provider: CLAUDE,
                    removed: set_of(&[3]),
                })
            );
            assert_eq!(
                judged(&held, &remove(3, false)),
                Ok(Edit::SetRemovedAccounts {
                    provider: CLAUDE,
                    removed: set_of(&[]),
                })
            );
        }

        #[test]
        fn an_empty_set_numbered_leaves_no_provider_entry_behind() {
            let held = numbered(&base(), &judged(&base(), &disable(1, true)).unwrap(), id(A));
            let held = numbered(&held, &judged(&held, &disable(1, false)).unwrap(), id(A));
            assert!(held.accounts.is_empty(), "{:?}", held.accounts);
        }

        #[test]
        fn an_order_that_lists_an_identity_twice_is_refused() {
            let refusal = refused(&base(), &set_order(&[1, 2, 1]));
            assert!(!refusal.why.contains("acme"), "{refusal:?}");
            assert!(judged(&base(), &set_order(&[1, 2])).is_ok());
            assert!(judged(&base(), &set_order(&[])).is_ok());
        }

        #[test]
        fn an_edit_for_a_provider_this_build_does_not_know_is_refused() {
            let unknown = Provider::Unknown;
            for edit in [
                Edit::SetAccountOrder {
                    provider: unknown,
                    order: ids(&[1]),
                },
                Edit::AppendAccount {
                    provider: unknown,
                    identity: who(1),
                },
                Edit::SetDisabledAccounts {
                    provider: unknown,
                    disabled: set_of(&[1]),
                },
                Edit::DisableAccount {
                    provider: unknown,
                    identity: who(1),
                    disabled: true,
                },
                Edit::SetRemovedAccounts {
                    provider: unknown,
                    removed: set_of(&[1]),
                },
                Edit::RemoveAccount {
                    provider: unknown,
                    identity: who(1),
                    removed: true,
                    re_add: None,
                },
                Edit::SetAccountDefaults {
                    defaults: SessionDefaults {
                        provider: unknown.as_str().into(),
                        ..defaults("opus", "high")
                    },
                },
            ] {
                refused(&base(), &edit);
            }
        }

        #[test]
        fn defaults_with_an_empty_model_or_effort_are_refused() {
            for (model, effort) in [("", "high"), ("opus", ""), ("  ", "high"), ("opus", "\n")] {
                refused(
                    &base(),
                    &Edit::SetAccountDefaults {
                        defaults: defaults(model, effort),
                    },
                );
            }
            let edit = Edit::SetAccountDefaults {
                defaults: defaults("claude-opus-5-5", "low"),
            };
            assert_eq!(judged(&base(), &edit), Ok(edit));
        }

        #[test]
        fn a_split_that_edits_the_order_on_both_sides_leaves_an_overwritten_item() {
            let start = holding(&[1, 2]);
            let a = numbered(&start, &set_order(&[2, 1]), id(A));
            let b = numbered(
                &numbered(&start, &set_host(1), id(B)),
                &set_order(&[1, 2, 3]),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(order_of(&out), ids(&[1, 2, 3]));
            assert_eq!(
                out.overwritten[&order_key()],
                Overwritten {
                    kept: Some(SettingValue::AccountOrder(ids(&[1, 2, 3]))),
                    lost: Some(SettingValue::AccountOrder(ids(&[2, 1]))),
                    lost_stamp: Stamp { seq: 3, by: id(A) },
                }
            );
            assert_eq!(*out.account_seen, [(id(A), 3), (id(B), 4)].into());
            let dismissed = numbered(
                &out,
                &Edit::Dismiss {
                    setting: order_key(),
                },
                id(A),
            );
            assert!(dismissed.overwritten.is_empty());
        }

        #[test]
        fn defaults_naming_a_later_builds_provider_are_sent_back_as_they_came() {
            let edit = Edit::SetAccountDefaults {
                defaults: defaults("gpt", "low"),
            };
            let mut sent = serde_json::to_value(numbered(&base(), &edit, id(B))).unwrap();
            sent["accounts"]["defaults"]["provider"] = "gemini".into();
            let theirs: SharedSettings = serde_json::from_value(sent.clone()).unwrap();
            let held = merged(&base(), &theirs);
            let back = serde_json::to_value(&held).unwrap();
            assert_eq!(back["accounts"]["defaults"], sent["accounts"]["defaults"]);
            assert_eq!(back["stamps"], sent["stamps"]);
            let met = merged(&theirs, &serde_json::from_value(back).unwrap());
            assert!(met.overwritten.is_empty(), "{met:?}");
            assert_eq!(
                serde_json::to_value(&met).unwrap()["accounts"]["defaults"],
                sent["accounts"]["defaults"]
            );
            assert_eq!(held.accounts.session_defaults(), defaults("opus", "high"));
        }

        #[test]
        fn a_split_that_edits_different_account_settings_keeps_both_with_no_item() {
            let start = holding(&[1, 2]);
            let a = numbered(&start, &set_order(&[2, 1]), id(A));
            let edit = Edit::SetDisabledAccounts {
                provider: CLAUDE,
                disabled: set_of(&[1]),
            };
            let b = numbered(&start, &edit, id(B));
            let out = merged(&a, &b);
            assert_eq!(order_of(&out), ids(&[2, 1]));
            assert_eq!(out.accounts.providers[&CLAUDE].disabled, set_of(&[1]));
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }

        fn rich() -> SharedSettings {
            let held = holding(&[1, 2]);
            let held = numbered(
                &held,
                &Edit::SetDisabledAccounts {
                    provider: CLAUDE,
                    disabled: set_of(&[2]),
                },
                id(A),
            );
            let held = numbered(
                &held,
                &Edit::SetAccountDefaults {
                    defaults: defaults("sonnet", "max"),
                },
                id(A),
            );
            numbered(&held, &set_host(5), id(A))
        }

        #[test]
        fn a_copy_from_before_accounts_leaves_the_accounts_held_here_as_they_are() {
            let held = rich();
            let mut copy = held.for_protocol(BEFORE_ACCOUNTS);
            assert_ne!(copy, held);
            assert!(copy.accounts.is_empty());
            assert_eq!(copy.host, held.host);
            keep_family(&held, &mut copy, Family::Account);
            assert_eq!(copy, held);
            assert_eq!(
                with_copy(&held, BEFORE_ACCOUNTS, held.for_protocol(BEFORE_ACCOUNTS)),
                held
            );

            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_ACCOUNTS);
            let out = with_copy(&held, BEFORE_ACCOUNTS, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.accounts, held.accounts);
            assert_eq!(out.account_seen, held.account_seen);
            assert_eq!(out.overwritten, held.overwritten);
            for (key, stamp) in held.stamps.iter().filter(|(k, _)| k.setting().is_account()) {
                assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
            }
        }

        #[test]
        fn copies_passed_between_a_machine_before_accounts_and_one_after_keep_their_number() {
            let held = rich();
            let mut older = held.for_protocol(BEFORE_ACCOUNTS);
            let mut newer = held.clone();
            for exchange in 0..20 {
                older = merge(&older, &newer.for_protocol(BEFORE_ACCOUNTS))
                    .for_protocol(BEFORE_ACCOUNTS);
                newer = with_copy(&newer, BEFORE_ACCOUNTS, older.clone());
                assert_eq!(newer, held, "exchange {exchange}");
                assert_eq!(older.seq, held.seq, "exchange {exchange}");
            }
        }

        #[tokio::test]
        async fn taking_a_copy_from_before_accounts_keeps_the_accounts_held_here() {
            let (_dir, coordinator) = alone();
            let held = rich();
            lock(&coordinator.store)
                .apply_settings(held.clone())
                .unwrap();
            let theirs = numbered(&held, &set_order(&[3]), id(B));
            let mut theirs = numbered(&theirs, &set_project(9, "nine"), id(B));
            theirs.account_seen.insert(id(9), 40);

            coordinator
                .take_settings(id(B), BEFORE_ACCOUNTS, theirs.clone())
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(after.accounts, held.accounts);
            assert_eq!(after.account_seen, held.account_seen);
            assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));

            coordinator
                .take_settings(id(B), ACCOUNTS_SINCE, theirs)
                .await
                .unwrap();
            let after = lock(&coordinator.store).settings().unwrap();
            assert_eq!(order_of(&after), ids(&[3]));
            assert_eq!(after.account_seen.get(&id(9)), Some(&40));
        }

        #[test]
        fn an_account_edit_is_not_sent_to_an_acting_machine_before_accounts() {
            let (_dir, coordinator) = alone();
            let dismiss = Edit::Dismiss {
                setting: order_key(),
            };
            for (speaks, expected) in [
                (4, Some(4)),
                (12, Some(12)),
                (LESSONS_SINCE_FOR_TEST, Some(LESSONS_SINCE_FOR_TEST)),
                (BEFORE_ACCOUNTS, Some(BEFORE_ACCOUNTS)),
                (ACCOUNTS_SINCE, None),
            ] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                for edit in [
                    set_order(&[1]),
                    append(1),
                    disable(1, true),
                    remove(1, true),
                    Edit::SetAccountDefaults {
                        defaults: defaults("opus", "high"),
                    },
                    dismiss.clone(),
                ] {
                    assert_eq!(
                        coordinator.uncarried(id(B), &edit, Default::default()),
                        expected,
                        "{speaks}: {edit:?}"
                    );
                }
            }
        }

        const LESSONS_SINCE_FOR_TEST: u16 = foundry_proto::messages::LESSONS_SINCE;

        #[test]
        fn an_acting_machine_too_old_for_accounts_says_so_and_names_accounts_since() {
            let acting = id(B);
            for speaks in [MIN_PROTOCOL, 12, LESSONS_SINCE_FOR_TEST, BEFORE_ACCOUNTS] {
                let text = CoordinatorError::Older { acting, speaks }.to_string();
                assert!(text.contains(&format!("protocol {speaks}")), "{text}");
                assert!(text.contains("account"), "{speaks}: {text}");
                assert!(
                    text.contains(&format!("protocol {ACCOUNTS_SINCE}")),
                    "{speaks}: {text}"
                );
            }
        }

        #[test]
        fn a_forwarded_account_edit_is_refused_naming_the_protocol_it_needs() {
            let acting = id(B);
            for setting in [
                order_key(),
                SettingKey::AccountDisabled(CLAUDE),
                SettingKey::AccountRemoved(CLAUDE),
                SettingKey::AccountDefaults,
            ] {
                let text = passed_on_refusal(&setting, acting, BEFORE_ACCOUNTS);
                assert_eq!(
                    text,
                    format!(
                        "cannot pass an account setting on to {acting}, the acting coordinator, \
                         which speaks protocol {BEFORE_ACCOUNTS}: account settings need protocol \
                         {ACCOUNTS_SINCE}"
                    )
                );
            }
        }

        #[tokio::test]
        async fn a_forwarded_append_is_numbered_by_the_acting_machine_once_however_often_it_comes()
        {
            let (_dir, coordinator) = alone();
            let from = Some(MachineId::random());
            for _ in 0..2 {
                coordinator
                    .edit_from(from, Instant::now(), EditId::random(), append(1))
                    .await
                    .unwrap();
            }
            coordinator.edit(append(2)).await.unwrap();
            coordinator.edit(append(1)).await.unwrap();
            let held = coordinator.held().await.unwrap();
            assert_eq!(order_of(&held), ids(&[1, 2]));
            assert_eq!(held.account_seen.len(), 1);
        }

        #[tokio::test]
        async fn a_refused_account_edit_ends_naming_the_account_field_and_no_identity() {
            let (_dir, coordinator) = alone();
            match coordinator
                .edit_from(
                    Some(MachineId::random()),
                    Instant::now(),
                    EditId::random(),
                    set_order(&[1, 1]),
                )
                .await
            {
                Err(CoordinatorError::Conflict { reason, field, .. }) => {
                    assert_eq!(field.as_deref(), Some("account"), "{reason}");
                    assert!(!reason.contains("acme"), "{reason}");
                }
                other => panic!("not a rule refusal: {other:?}"),
            }
            assert!(coordinator.held().await.unwrap().accounts.is_empty());
        }

        #[test]
        fn put_and_get_carry_each_account_setting() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let mut settings = base();
            let values = [
                (order_key(), SettingValue::AccountOrder(ids(&[1, 2]))),
                (
                    SettingKey::AccountDisabled(CLAUDE),
                    SettingValue::AccountDisabled(set_of(&[2])),
                ),
                (
                    SettingKey::AccountRemoved(CLAUDE),
                    SettingValue::AccountRemoved(set_of(&[3])),
                ),
                (
                    SettingKey::AccountDefaults,
                    SettingValue::AccountDefaults(defaults("sonnet", "max")),
                ),
            ];
            for (key, value) in &values {
                crate::coordinator::put(
                    &mut settings,
                    &StampKey::Setting(key.clone()),
                    Some(Value::Setting(value.clone())),
                    stamp,
                );
            }
            let claude = &settings.accounts.providers[&CLAUDE];
            assert_eq!(claude.order, ids(&[1, 2]));
            assert_eq!(claude.disabled, set_of(&[2]));
            assert_eq!(claude.removed, set_of(&[3]));
            assert_eq!(settings.accounts.defaults, Some(defaults("sonnet", "max")));
            for (key, _) in &values {
                crate::coordinator::put(
                    &mut settings,
                    &StampKey::Setting(key.clone()),
                    None,
                    stamp,
                );
            }
            assert!(settings.accounts.is_empty(), "{:?}", settings.accounts);
        }

        mod remove_takes_out_of_disabled {
            use foundry_proto::settings::ProviderAccounts;

            use super::*;

            fn removed_key() -> StampKey {
                StampKey::Setting(SettingKey::AccountRemoved(CLAUDE))
            }

            fn disabled_key() -> StampKey {
                StampKey::Setting(SettingKey::AccountDisabled(CLAUDE))
            }

            async fn holding_sets(
                removed: &[u8],
                disabled: &[u8],
            ) -> (tempfile::TempDir, Arc<Coordinator>) {
                let (dir, coordinator) = alone();
                let me = coordinator.me;
                let mut held = coordinator.held().await.unwrap();
                for edit in [
                    Edit::SetDisabledAccounts {
                        provider: CLAUDE,
                        disabled: set_of(disabled),
                    },
                    Edit::SetRemovedAccounts {
                        provider: CLAUDE,
                        removed: set_of(removed),
                    },
                ] {
                    held = numbered(&held, &edit, me);
                }
                lock(&coordinator.store).apply_settings(held).unwrap();
                (dir, coordinator)
            }

            fn claude(held: &SharedSettings) -> ProviderAccounts {
                held.accounts
                    .providers
                    .get(&CLAUDE)
                    .cloned()
                    .unwrap_or_default()
            }

            #[tokio::test]
            async fn removing_a_disabled_identity_numbers_removed_and_disabled_under_one_stamp() {
                let (_dir, coordinator) = holding_sets(&[], &[1, 2]).await;
                let before = coordinator.held().await.unwrap();

                let stamp = coordinator.edit(remove(1, true)).await.unwrap();

                let after = coordinator.held().await.unwrap();
                assert_eq!(claude(&after).removed, set_of(&[1]));
                assert_eq!(claude(&after).disabled, set_of(&[2]));
                assert_eq!(after.seq, before.seq + 1);
                assert_eq!(
                    stamp,
                    Stamp {
                        seq: after.seq,
                        by: coordinator.me
                    }
                );
                assert_eq!(after.stamps[&removed_key()], stamp);
                assert_eq!(after.stamps[&disabled_key()], stamp);
                assert_eq!(after.account_seen[&coordinator.me], stamp.seq);
            }

            #[tokio::test]
            async fn putting_back_a_removed_and_disabled_identity_takes_it_out_of_both_under_one_stamp()
             {
                let (_dir, coordinator) = holding_sets(&[1, 3], &[1, 2]).await;
                let before = coordinator.held().await.unwrap();

                let stamp = coordinator.edit(remove(1, false)).await.unwrap();

                let after = coordinator.held().await.unwrap();
                assert_eq!(claude(&after).removed, set_of(&[3]));
                assert_eq!(claude(&after).disabled, set_of(&[2]));
                assert_eq!(after.seq, before.seq + 1);
                assert_eq!(after.stamps[&removed_key()], stamp);
                assert_eq!(after.stamps[&disabled_key()], stamp);
            }

            #[tokio::test]
            async fn removing_an_identity_that_is_not_disabled_leaves_the_disabled_key_and_its_stamp()
             {
                let (_dir, coordinator) = holding_sets(&[], &[2]).await;
                let before = coordinator.held().await.unwrap();

                let stamp = coordinator.edit(remove(1, true)).await.unwrap();

                let after = coordinator.held().await.unwrap();
                assert_eq!(claude(&after).removed, set_of(&[1]));
                assert_eq!(claude(&after).disabled, set_of(&[2]));
                assert_eq!(after.stamps[&removed_key()], stamp);
                assert_eq!(
                    after.stamps.get(&disabled_key()),
                    before.stamps.get(&disabled_key())
                );
            }

            #[tokio::test]
            async fn putting_back_a_disabled_identity_that_is_not_removed_leaves_it_disabled() {
                let (_dir, coordinator) = holding_sets(&[], &[1]).await;
                let before = coordinator.held().await.unwrap();

                coordinator.edit(remove(1, false)).await.unwrap();

                let after = coordinator.held().await.unwrap();
                assert!(claude(&after).removed.is_empty());
                assert_eq!(claude(&after).disabled, set_of(&[1]));
                assert_eq!(
                    after.stamps.get(&disabled_key()),
                    before.stamps.get(&disabled_key())
                );
            }

            #[tokio::test]
            async fn the_same_remove_sent_again_answers_its_stamp_and_changes_nothing() {
                let (_dir, coordinator) = holding_sets(&[], &[]).await;
                let id = EditId::random();
                let stamp = coordinator
                    .edit_from(None, Instant::now(), id, remove(1, true))
                    .await
                    .unwrap();
                coordinator.edit(disable(1, true)).await.unwrap();
                let before = coordinator.held().await.unwrap();

                let again = coordinator
                    .edit_from(None, Instant::now(), id, remove(1, true))
                    .await
                    .unwrap();

                assert_eq!(again, stamp);
                let after = coordinator.held().await.unwrap();
                assert_eq!(after, before);
                assert_eq!(claude(&after).disabled, set_of(&[1]));
                assert_eq!(claude(&after).removed, set_of(&[1]));
            }

            #[tokio::test]
            async fn a_new_remove_of_an_identity_already_removed_and_disabled_takes_it_out_of_disabled()
             {
                let (_dir, coordinator) = holding_sets(&[1], &[1]).await;

                let stamp = coordinator.edit(remove(1, true)).await.unwrap();

                let after = coordinator.held().await.unwrap();
                assert_eq!(claude(&after).removed, set_of(&[1]));
                assert!(claude(&after).disabled.is_empty());
                assert_eq!(after.stamps[&disabled_key()], stamp);
            }

            #[tokio::test]
            async fn an_older_routes_enable_after_the_remove_leaves_both_sets_as_the_remove_left_them()
             {
                let (_dir, coordinator) = holding_sets(&[], &[1, 2]).await;

                coordinator.edit(remove(1, true)).await.unwrap();
                let left = claude(&coordinator.held().await.unwrap());
                coordinator.edit(disable(1, false)).await.unwrap();

                let after = claude(&coordinator.held().await.unwrap());
                assert_eq!(after, left);
                assert_eq!(after.removed, set_of(&[1]));
                assert_eq!(after.disabled, set_of(&[2]));
            }
        }

        mod re_added_since {
            use foundry_proto::messages::RE_ADDS_SINCE;

            use super::*;

            fn un_remove(n: u8, re_add: ReAddId) -> Edit {
                Edit::RemoveAccount {
                    provider: CLAUDE,
                    identity: who(n),
                    removed: false,
                    re_add: Some(re_add),
                }
            }

            fn re_remove(n: u8, re_add: ReAddId) -> Edit {
                Edit::RemoveAccount {
                    provider: CLAUDE,
                    identity: who(n),
                    removed: true,
                    re_add: Some(re_add),
                }
            }

            fn removed_of(held: &SharedSettings) -> BTreeSet<IdentityKey> {
                held.accounts
                    .providers
                    .get(&CLAUDE)
                    .map(|held| held.removed.clone())
                    .unwrap_or_default()
            }

            #[tokio::test]
            async fn an_owed_re_removal_leaves_an_identity_another_machine_re_added_since() {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();

                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_an_identity_nobody_re_added_since() {
                let (_dir, coordinator) = alone();
                let b = ReAddId::random();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();

                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[test]
            fn an_un_remove_s_verdict_names_the_re_add_it_records_and_a_held_re_removal_none() {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                let mut held =
                    numbered(&base(), &judged(&base(), &remove(1, true)).unwrap(), id(A));
                assert_eq!(removed_of(&held), set_of(&[1]));
                let store = lock(&coordinator.store);
                match breaks(&store, &held, &un_remove(1, b), &facts()).unwrap() {
                    Verdict::Removes {
                        removed,
                        disabled: None,
                        returned,
                        ..
                    } => {
                        assert!(removed.is_empty());
                        assert_eq!(returned, Some((who(1), Some(b))));
                    }
                    _ => panic!("an un-remove names no re-add to record"),
                }
                let stamp = Stamp {
                    seq: held.seq,
                    by: id(A),
                };
                held.accounts
                    .providers
                    .get_mut(&CLAUDE)
                    .unwrap()
                    .returned
                    .insert(
                        who(1),
                        Returned {
                            re_add: Some(c),
                            stamp,
                            vouched: stamp,
                        },
                    );
                assert!(matches!(
                    breaks(&store, &held, &re_remove(1, b), &facts()).unwrap(),
                    Verdict::Holds(_)
                ));
            }

            fn returned_of(held: &SharedSettings, n: u8) -> Option<Option<ReAddId>> {
                held.accounts
                    .providers
                    .get(&CLAUDE)
                    .and_then(|held| held.returned.get(&who(n)))
                    .map(|returned| returned.re_add)
            }

            async fn take_an_un_remove_an_older_coordinator_numbered(
                coordinator: &Coordinator,
                n: u8,
            ) {
                take_an_un_remove_an_older_coordinator_numbered_through(
                    coordinator,
                    n,
                    RE_ADDS_SINCE - 1,
                )
                .await;
            }

            async fn take_an_un_remove_an_older_coordinator_numbered_through(
                coordinator: &Coordinator,
                n: u8,
                speak: u16,
            ) {
                let held = coordinator.held().await.unwrap();
                let mut removed = removed_of(&held);
                removed.remove(&who(n));
                let copy = numbered(
                    &held,
                    &Edit::SetRemovedAccounts {
                        provider: CLAUDE,
                        removed,
                    },
                    id(B),
                )
                .for_protocol(RE_ADDS_SINCE - 1);
                coordinator.take_settings(id(B), speak, copy).await.unwrap();
            }

            #[tokio::test]
            async fn an_un_remove_without_an_id_leaves_the_owed_re_removal_unconditional() {
                let (_dir, coordinator) = alone();
                let b = ReAddId::random();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                coordinator.edit(remove(1, false)).await.unwrap();

                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_an_identity_no_machine_has_re_added() {
                let (_dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();

                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn an_owed_re_removal_is_not_held_by_a_re_add_of_another_identity() {
                let (_dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(remove(2, true)).await.unwrap();
                coordinator
                    .edit(un_remove(2, ReAddId::random()))
                    .await
                    .unwrap();

                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered() {
                let (_dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator
                    .edit(un_remove(1, ReAddId::random()))
                    .await
                    .unwrap();
                coordinator.edit(remove(1, true)).await.unwrap();
                take_an_un_remove_an_older_coordinator_numbered(&coordinator, 1).await;
                assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());

                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            async fn a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(
                speak: u16,
            ) -> (tempfile::TempDir, Arc<Coordinator>) {
                let (dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator
                    .edit(un_remove(1, ReAddId::random()))
                    .await
                    .unwrap();
                coordinator.edit(remove(1, true)).await.unwrap();
                take_an_un_remove_an_older_coordinator_numbered_through(&coordinator, 1, speak)
                    .await;
                assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
                (dir, coordinator)
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered_reached_it_through_a_newer_peer()
             {
                let (_dir, coordinator) =
                    a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(RE_ADDS_SINCE)
                        .await;

                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered_and_another_removal_since()
             {
                for speak in [RE_ADDS_SINCE - 1, RE_ADDS_SINCE] {
                    let (_dir, coordinator) =
                        a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(speak).await;
                    coordinator.edit(remove(2, true)).await.unwrap();

                    coordinator
                        .edit(re_remove(1, ReAddId::random()))
                        .await
                        .unwrap();

                    assert_eq!(
                        removed_of(&coordinator.held().await.unwrap()),
                        set_of(&[1, 2]),
                        "speak {speak}"
                    );
                }
            }

            #[tokio::test]
            async fn an_owed_re_removal_leaves_an_identity_re_added_before_another_removal_this_machine_numbered()
             {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();
                coordinator.edit(remove(2, true)).await.unwrap();

                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
            }

            async fn take_from(coordinator: &Coordinator, peer: &Coordinator) {
                coordinator
                    .take_settings(peer.me, RE_ADDS_SINCE, peer.held().await.unwrap())
                    .await
                    .unwrap();
            }

            #[tokio::test]
            async fn an_owed_re_removal_removes_after_a_peer_that_never_held_the_re_add_numbers_a_removal_over_an_older_coordinator_s_un_remove()
             {
                let (_dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator
                    .edit(un_remove(1, ReAddId::random()))
                    .await
                    .unwrap();
                coordinator.edit(remove(1, true)).await.unwrap();
                let held = coordinator.held().await.unwrap();
                let mut removed = removed_of(&held);
                removed.remove(&who(1));
                let older = numbered(
                    &held,
                    &Edit::SetRemovedAccounts {
                        provider: CLAUDE,
                        removed,
                    },
                    id(B),
                )
                .for_protocol(RE_ADDS_SINCE - 1);
                let (_peer_dir, peer) = alone();
                peer.take_settings(id(B), RE_ADDS_SINCE - 1, older)
                    .await
                    .unwrap();
                peer.edit(remove(2, true)).await.unwrap();

                take_from(&coordinator, &peer).await;
                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(
                    removed_of(&coordinator.held().await.unwrap()),
                    set_of(&[1, 2])
                );
            }

            #[tokio::test]
            async fn an_owed_re_removal_leaves_an_identity_a_peer_re_added_since() {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                let (_peer_dir, peer) = alone();
                take_from(&peer, &coordinator).await;
                peer.edit(un_remove(1, c)).await.unwrap();

                take_from(&coordinator, &peer).await;
                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
            }

            #[tokio::test]
            async fn an_owed_re_removal_leaves_an_identity_re_added_before_a_removal_a_peer_numbered()
             {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();
                let (_peer_dir, peer) = alone();
                take_from(&peer, &coordinator).await;
                peer.edit(remove(2, true)).await.unwrap();

                take_from(&coordinator, &peer).await;
                coordinator.edit(re_remove(1, b)).await.unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
            }

            #[tokio::test]
            async fn a_removed_set_an_older_coordinator_numbered_makes_the_re_adds_held_unknown() {
                let (_dir, coordinator) = alone();
                let b = ReAddId::random();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(remove(2, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                assert_eq!(
                    returned_of(&coordinator.held().await.unwrap(), 1),
                    Some(Some(b))
                );

                take_an_un_remove_an_older_coordinator_numbered(&coordinator, 2).await;
                coordinator
                    .edit(re_remove(1, ReAddId::random()))
                    .await
                    .unwrap();

                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn a_merge_keeps_the_later_vouch_of_the_same_re_add() {
                let (_dir, coordinator) = alone();
                let c = ReAddId::random();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();
                let earlier = coordinator.held().await.unwrap();
                coordinator.edit(remove(2, true)).await.unwrap();
                let later = coordinator.held().await.unwrap();
                let vouched = later.accounts.providers[&CLAUDE].returned[&who(1)];
                assert!(
                    vouched.vouched > earlier.accounts.providers[&CLAUDE].returned[&who(1)].vouched
                );

                for out in [merge(&earlier, &later), merge(&later, &earlier)] {
                    assert_eq!(out.accounts.providers[&CLAUDE].returned[&who(1)], vouched);
                    assert!(known(
                        &out,
                        CLAUDE,
                        &out.accounts.providers[&CLAUDE].returned[&who(1)]
                    ));
                }
            }

            #[tokio::test]
            async fn a_remove_made_after_the_re_add_stands_and_the_owed_re_removal_changes_nothing()
            {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();

                coordinator.edit(remove(1, true)).await.unwrap();
                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));

                coordinator.edit(re_remove(1, b)).await.unwrap();
                assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
            }

            #[tokio::test]
            async fn a_re_removal_with_an_id_needs_an_acting_machine_that_speaks_re_adds() {
                let (_dir, coordinator) = alone();
                let b = ReAddId::random();
                lock(&coordinator.speaks).insert(id(B), RE_ADDS_SINCE - 1);
                assert_eq!(
                    coordinator.uncarried(id(B), &re_remove(1, b), Default::default()),
                    Some(RE_ADDS_SINCE - 1)
                );
                assert_eq!(
                    coordinator.uncarried(id(B), &un_remove(1, b), Default::default()),
                    None
                );
                assert_eq!(
                    coordinator.uncarried(id(B), &remove(1, true), Default::default()),
                    None
                );
                lock(&coordinator.speaks).insert(id(B), RE_ADDS_SINCE);
                assert_eq!(
                    coordinator.uncarried(id(B), &re_remove(1, b), Default::default()),
                    None
                );
            }

            #[tokio::test]
            async fn a_copy_from_a_machine_below_re_adds_keeps_the_re_adds_this_machine_holds() {
                let (_dir, coordinator) = alone();
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator
                    .edit(un_remove(1, ReAddId::random()))
                    .await
                    .unwrap();
                let held = coordinator.held().await.unwrap();
                assert!(!held.accounts.providers[&CLAUDE].returned.is_empty());

                let copy = held.for_protocol(RE_ADDS_SINCE - 1);
                assert!(
                    copy.accounts
                        .providers
                        .get(&CLAUDE)
                        .is_none_or(|held| held.returned.is_empty())
                );
                assert_eq!(with_copy(&held, RE_ADDS_SINCE - 1, copy), held);
            }

            #[tokio::test]
            async fn a_merge_keeps_the_later_re_add_of_an_identity() {
                let (_dir, coordinator) = alone();
                let (b, c) = (ReAddId::random(), ReAddId::random());
                coordinator.edit(remove(1, true)).await.unwrap();
                coordinator.edit(un_remove(1, b)).await.unwrap();
                let earlier = coordinator.held().await.unwrap();
                coordinator.edit(un_remove(1, c)).await.unwrap();
                let later = coordinator.held().await.unwrap();
                let kept = later.accounts.providers[&CLAUDE].returned[&who(1)];

                for out in [merge(&earlier, &later), merge(&later, &earlier)] {
                    let returned = out.accounts.providers[&CLAUDE].returned[&who(1)];
                    assert_eq!(returned.re_add, Some(c));
                    assert_eq!(returned.vouched, kept.vouched);
                }
            }
        }
    }

    mod council {
        use foundry_proto::messages::COUNCIL_SETTINGS_SINCE;
        use foundry_proto::settings::{CouncilSeat, CouncilSettings, Family};

        use super::*;

        const BEFORE_COUNCIL: u16 = COUNCIL_SETTINGS_SINCE - 1;

        fn council(model: &str) -> CouncilSettings {
            CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Intent,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some(model.to_owned()),
                    effort: Some("high".to_owned()),
                },
            )
        }

        fn set(settings: CouncilSettings) -> Edit {
            Edit::SetCouncil { settings }
        }

        fn held() -> SharedSettings {
            numbered(&base(), &set(council("opus")), id(A))
        }

        #[test]
        fn a_copy_from_before_the_council_leaves_the_council_held_here_as_it_is() {
            let held = held();
            assert_eq!(held.council, council("opus"));
            let mut copy = held.for_protocol(BEFORE_COUNCIL);
            assert_ne!(copy, held);
            assert!(copy.council.is_default());
            keep_family(&held, &mut copy, Family::Council);
            assert_eq!(copy, held);
            assert_eq!(
                with_copy(&held, BEFORE_COUNCIL, held.for_protocol(BEFORE_COUNCIL)),
                held
            );

            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_COUNCIL);
            let out = with_copy(&held, BEFORE_COUNCIL, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.council, held.council);
            assert_eq!(out.council_seen, held.council_seen);
            let key = StampKey::Setting(SettingKey::Council);
            assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
        }

        #[test]
        fn put_carries_the_council_and_none_puts_back_the_default() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let key = StampKey::Setting(SettingKey::Council);
            let mut settings = base();
            crate::coordinator::put(
                &mut settings,
                &key,
                Some(Value::Setting(SettingValue::Council(council("opus")))),
                stamp,
            );
            assert_eq!(settings.council, council("opus"));
            crate::coordinator::put(&mut settings, &key, None, stamp);
            assert!(settings.council.is_default(), "{:?}", settings.council);
        }

        #[test]
        fn a_council_with_no_stamp_is_kept_by_a_merge() {
            let mut unstamped = base();
            unstamped.council = council("opus");
            let out = merged(&unstamped, &base());
            assert_eq!(out.council, council("opus"));
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }

        #[test]
        fn a_merge_that_changes_only_the_council_takes_a_new_seq() {
            for unseen_stamp in [false, true] {
                let mut other = base();
                other.seq = 7;
                if unseen_stamp {
                    other.stamps.insert(
                        StampKey::Setting(SettingKey::Director),
                        Stamp { seq: 3, by: id(A) },
                    );
                    assert_ne!(
                        &family_seen(&other, Family::Director),
                        other.seen_of(Family::Director)
                    );
                }
                let mut unstamped = other.clone();
                unstamped.council = council("opus");
                let out = merged(&unstamped, &other);
                assert_eq!(out.council, council("opus"), "{unseen_stamp}");
                assert_eq!(out.seq, 8, "{unseen_stamp}");
            }
        }

        #[test]
        fn copies_that_differ_only_in_the_council_or_its_seen_are_not_the_same_settings() {
            let held = base();
            let mut other_council = held.clone();
            other_council.council = council("opus");
            assert!(!same_settings(&held, &other_council));
            assert!(!same_settings(&other_council, &held));
            let mut other_seen = held.clone();
            other_seen.council_seen.insert(id(A), 3);
            assert!(!same_settings(&held, &other_seen));
            assert!(!same_settings(&other_seen, &held));
            assert!(same_settings(&held, &held.clone()));
        }

        #[test]
        fn a_split_that_sets_the_council_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item()
         {
            let start = base();
            let a = numbered(&start, &set(council("opus")), id(A));
            let b = numbered(
                &numbered(&start, &set_project(1, "one"), id(B)),
                &set(council("sonnet")),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(out.council, council("sonnet"));
            assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
            assert_eq!(
                out.overwritten[&SettingKey::Council],
                Overwritten {
                    kept: Some(SettingValue::Council(council("sonnet"))),
                    lost: Some(SettingValue::Council(council("opus"))),
                    lost_stamp: Stamp { seq: 2, by: id(A) },
                }
            );
        }

        #[test]
        fn the_family_names_council_and_the_constant_when_the_acting_machine_is_older() {
            let text = older(BEFORE_COUNCIL);
            assert!(text.contains("council"), "{text}");
            assert!(text.contains("a council setting"), "{text}");
            assert!(
                text.contains(&format!("protocol {COUNCIL_SETTINGS_SINCE}")),
                "{text}"
            );
        }

        #[test]
        fn a_forwarded_council_edit_is_refused_with_its_name_and_protocol() {
            let acting = id(B);
            assert_eq!(
                passed_on_refusal(&SettingKey::Council, acting, BEFORE_COUNCIL),
                format!(
                    "cannot pass a council setting on to {acting}, the acting coordinator, \
                     which speaks protocol {BEFORE_COUNCIL}: council settings need protocol \
                     {COUNCIL_SETTINGS_SINCE}"
                )
            );
        }
    }

    mod away {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::messages::AWAY_SINCE;
        use foundry_proto::settings::{
            AwayKind, AwaySettings, Family, Hour, Minute, OnLimit, Schedule, When,
        };

        use super::*;

        const BEFORE_AWAY: u16 = AWAY_SINCE - 1;
        const C: u128 = 3;

        type Limit = (Option<u32>, Option<OnLimit>);

        const NONE: Limit = (None, None);
        const HELD: Limit = (Some(45), Some(OnLimit::Notify));

        fn sid(n: u128) -> ScheduleId {
            ScheduleId(uuid::Uuid::from_u128(n))
        }

        fn at(hour: u8) -> When {
            When::Day {
                hour: Hour::new(hour).unwrap(),
                minute: Minute::new(0).unwrap(),
            }
        }

        fn sched(n: u128, (limit_minutes, on_limit): Limit) -> Schedule {
            Schedule {
                id: sid(n),
                project: project(1, "").id,
                base: Some("main".into()),
                name: format!("daily {n}"),
                model: "opus".into(),
                prompt: "Triage the new issues.".into(),
                when: at(9),
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(100),
                fired: Some(EpochMs(200)),
                effort: None,
                limit_minutes,
                on_limit,
                limit_stamp: Stamp::NONE,
            }
        }

        fn limit_of(schedule: &Schedule) -> Limit {
            (schedule.limit_minutes, schedule.on_limit)
        }

        fn limit_in(value: &Option<SettingValue>) -> Limit {
            match value {
                Some(SettingValue::Schedule(schedule)) => limit_of(schedule),
                other => panic!("{other:?}"),
            }
        }

        fn create(n: u128, limit: Limit) -> Edit {
            Edit::CreateSchedule {
                schedule: sched(n, limit),
            }
        }

        fn change(n: u128, (limit_minutes, on_limit): Limit) -> Edit {
            Edit::ChangeSchedule {
                id: sid(n),
                model: "sonnet".into(),
                prompt: "Sweep the dependencies.".into(),
                when: at(9),
                effort: None,
                limit_minutes,
                on_limit,
            }
        }

        fn holding(schedules: &[Schedule]) -> SharedSettings {
            let mut held = base();
            held.projects = vec![project(1, "portal")];
            for schedule in schedules {
                held.schedules.insert(schedule.id, schedule.clone());
                held.stamps.insert(
                    StampKey::Setting(SettingKey::Schedule(schedule.id)),
                    Stamp { seq: 1, by: id(A) },
                );
            }
            held
        }

        fn judged(held: &SharedSettings, edit: &Edit) -> Result<Schedule, String> {
            let (_dir, coordinator) = alone();
            let store = lock(&coordinator.store);
            let facts = Facts {
                me: id(A),
                protocols: [(id(A), AWAY_SINCE), (id(B), AWAY_SINCE)]
                    .into_iter()
                    .collect(),
                now: 1_000_000,
                vims: None,
                sender_speaks: None,
            };
            match breaks(&store, held, edit, &facts).unwrap() {
                Verdict::Holds(Edit::CreateSchedule { schedule }) => Ok(schedule),
                Verdict::Breaks(refusal) => Err(refusal.why),
                _ => panic!("neither a schedule nor a refusal for {edit:?}"),
            }
        }

        fn refusal_text(acting: MachineId, speaks: u16) -> String {
            format!(
                "cannot pass a schedule's time limit on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: a schedule's time limit needs protocol \
                 {AWAY_SINCE}"
            )
        }

        #[test]
        fn a_change_keeps_each_limit_field_it_does_not_carry() {
            let held = holding(&[sched(1, HELD)]);
            for (sent, kept) in [
                (NONE, HELD),
                ((Some(90), None), (Some(90), Some(OnLimit::Notify))),
                ((None, Some(OnLimit::Stop)), (Some(45), Some(OnLimit::Stop))),
                (
                    (Some(90), Some(OnLimit::Stop)),
                    (Some(90), Some(OnLimit::Stop)),
                ),
            ] {
                let out = judged(&held, &change(1, sent)).unwrap();
                assert_eq!(limit_of(&out), kept, "{sent:?}");
                assert_eq!(out.model, "sonnet");
            }
            let unset = holding(&[sched(1, NONE)]);
            let out = judged(&unset, &change(1, NONE)).unwrap();
            assert_eq!(limit_of(&out), NONE);
            assert_eq!(
                (out.limit_minutes(), out.on_limit()),
                (Schedule::DEFAULT_LIMIT_MINUTES, OnLimit::Stop)
            );
        }

        #[test]
        fn a_limit_outside_1_to_1440_minutes_is_refused_and_the_ends_are_held() {
            let held = holding(&[sched(1, HELD)]);
            for minutes in [0, 1441, u32::MAX] {
                for edit in [
                    create(2, (Some(minutes), None)),
                    change(1, (Some(minutes), None)),
                ] {
                    assert_eq!(
                        judged(&held, &edit).unwrap_err(),
                        "a schedule's limit is 1 to 1440 minutes",
                        "{edit:?}"
                    );
                }
            }
            for minutes in [1, 1440] {
                for edit in [
                    create(2, (Some(minutes), None)),
                    change(1, (Some(minutes), None)),
                ] {
                    let out = judged(&held, &edit).unwrap();
                    assert_eq!(out.limit_minutes, Some(minutes), "{edit:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_change_made_here_stores_the_limit_it_carries_and_keeps_it_after_a_plain_one() {
            let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
            let stored = async || {
                let held = coordinator.held().await.unwrap();
                limit_of(&held.schedules[&sid(1)])
            };
            coordinator.edit(create(1, NONE)).await.unwrap();
            assert_eq!(stored().await, NONE);
            coordinator.edit(change(1, HELD)).await.unwrap();
            assert_eq!(stored().await, HELD);
            coordinator.edit(change(1, NONE)).await.unwrap();
            assert_eq!(stored().await, HELD);
        }

        #[test]
        fn only_a_change_or_a_create_that_carries_a_limit_field_changes_the_limit() {
            for limit in [HELD, (Some(45), None), (None, Some(OnLimit::Stop))] {
                assert!(changes_schedule_limit(&change(1, limit)), "{limit:?}");
                assert!(changes_schedule_limit(&create(1, limit)), "{limit:?}");
            }
            assert!(!changes_schedule_limit(&change(1, NONE)));
            assert!(!changes_schedule_limit(&create(1, NONE)));
            assert!(!changes_schedule_limit(&Edit::PauseSchedule {
                id: sid(1),
                paused: true,
            }));
        }

        #[test]
        fn only_a_machine_below_away_since_holds_back_an_edit_that_carries_a_limit() {
            let (_dir, coordinator) = alone();
            let held = holding(&[sched(1, NONE)]);
            for (edit, carries) in [
                (change(1, (Some(45), None)), true),
                (change(1, (None, Some(OnLimit::Notify))), true),
                (create(2, (Some(45), None)), true),
                (create(2, (None, Some(OnLimit::Notify))), true),
                (change(1, NONE), false),
                (create(2, NONE), false),
            ] {
                assert_eq!(
                    held_back_for_schedule_limit(&edit, BEFORE_AWAY),
                    carries,
                    "{edit:?}"
                );
                assert!(!held_back_for_schedule_limit(&edit, AWAY_SINCE), "{edit:?}");
                lock(&coordinator.speaks).insert(id(B), BEFORE_AWAY);
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                    carries.then_some(BEFORE_AWAY),
                    "{edit:?}"
                );
                lock(&coordinator.speaks).insert(id(B), AWAY_SINCE);
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
                    None,
                    "{edit:?}"
                );
            }
        }

        #[test]
        fn an_edit_held_back_for_its_limit_is_refused_naming_away_since_forwarded_or_own() {
            let (_dir, coordinator) = alone();
            let held = holding(&[sched(1, NONE)]);
            for edit in [change(1, HELD), create(2, HELD)] {
                let at = Held::of(&held, &edit);
                for forwarded in [true, false] {
                    let error = coordinator.held_back(&edit, id(B), BEFORE_AWAY, forwarded, at);
                    let CoordinatorError::Refused { reason, field } = error else {
                        panic!("{error:?}");
                    };
                    assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
                    assert!(
                        reason.ends_with(&refusal_text(id(B), BEFORE_AWAY)),
                        "{reason}"
                    );
                    assert_eq!(field, None);
                }
                assert_eq!(
                    passed_on_refusal_of(&edit, id(B), BEFORE_AWAY, at),
                    refusal_text(id(B), BEFORE_AWAY)
                );
            }
        }

        fn copy_changed(held: &SharedSettings, limit: Limit) -> SharedSettings {
            let mut copy = held.clone();
            let mut changed = sched(1, limit);
            changed.model = "sonnet".into();
            copy.schedules.insert(sid(1), changed);
            copy.seq = held.seq + 1;
            copy.stamps.insert(
                StampKey::Setting(SettingKey::Schedule(sid(1))),
                Stamp {
                    seq: copy.seq,
                    by: id(B),
                },
            );
            copy
        }

        fn with_item(mut settings: SharedSettings, by: u128, item: Overwritten) -> SharedSettings {
            settings
                .overwritten
                .insert(SettingKey::Schedule(sid(1)), item);
            settings.stamps.insert(
                StampKey::Overwritten(SettingKey::Schedule(sid(1))),
                Stamp {
                    seq: settings.seq,
                    by: id(by),
                },
            );
            settings
        }

        fn item(kept: Limit, lost: Limit) -> Overwritten {
            Overwritten {
                kept: Some(SettingValue::Schedule(sched(1, kept))),
                lost: Some(SettingValue::Schedule(sched(1, lost))),
                lost_stamp: Stamp { seq: 1, by: id(A) },
            }
        }

        #[test]
        fn a_copy_from_below_away_since_keeps_the_held_limit_and_takes_the_rest() {
            let held = holding(&[sched(1, HELD)]);
            let mut copy = copy_changed(&held, NONE);
            copy.schedules.insert(sid(2), sched(2, NONE));
            copy.stamps.insert(
                StampKey::Setting(SettingKey::Schedule(sid(2))),
                Stamp {
                    seq: copy.seq,
                    by: id(B),
                },
            );
            let out = with_copy(&held, BEFORE_AWAY, copy);
            assert_eq!(out.schedules[&sid(1)].model, "sonnet");
            assert_eq!(limit_of(&out.schedules[&sid(1)]), HELD);
            assert_eq!(limit_of(&out.schedules[&sid(2)]), NONE);
        }

        #[test]
        fn a_copy_from_away_since_sets_the_limit_it_holds() {
            let held = holding(&[sched(1, HELD)]);
            for limit in [NONE, (Some(90), Some(OnLimit::Stop))] {
                let out = with_copy(&held, AWAY_SINCE, copy_changed(&held, limit));
                assert_eq!(limit_of(&out.schedules[&sid(1)]), limit);
            }
        }

        #[test]
        fn a_copy_from_below_away_since_keeps_the_held_limit_in_what_it_overwrote() {
            let held = holding(&[sched(1, HELD)]);
            let copy = with_item(copy_changed(&held, NONE), B, item(NONE, NONE));
            let out = with_copy(&held, BEFORE_AWAY, copy);
            let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
            assert_eq!(limit_in(&merged.kept), HELD);
            assert_eq!(limit_in(&merged.lost), HELD);
        }

        #[test]
        fn a_copy_from_below_away_since_keeps_the_limits_of_the_overwritten_item_already_held() {
            let kept = (Some(60), None);
            let lost = (None, Some(OnLimit::Notify));
            let held = with_item(holding(&[sched(1, HELD)]), A, item(kept, lost));
            let copy = with_item(copy_changed(&held, NONE), B, item(NONE, NONE));
            let out = with_copy(&held, BEFORE_AWAY, copy);
            let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
            assert_eq!(limit_in(&merged.kept), kept);
            assert_eq!(limit_in(&merged.lost), lost);
            assert_eq!(limit_of(&out.schedules[&sid(1)]), HELD);
        }

        #[test]
        fn a_copy_from_below_away_since_with_another_overwritten_item_takes_the_schedules_held_limit()
         {
            let already = item((Some(60), None), (None, Some(OnLimit::Notify)));
            let held = with_item(holding(&[sched(1, HELD)]), A, already);
            let another = Overwritten {
                lost_stamp: Stamp { seq: 1, by: id(B) },
                ..item(NONE, NONE)
            };
            let mut copy = with_item(copy_changed(&held, NONE), B, another.clone());
            copy.schedule_seen
                .extend([(id(A), held.seq), (id(B), copy.seq)]);
            let out = with_copy(&held, BEFORE_AWAY, copy);
            let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
            assert_eq!(merged.lost_stamp, another.lost_stamp);
            assert_eq!(limit_in(&merged.kept), HELD);
            assert_eq!(limit_in(&merged.lost), HELD);
        }

        #[test]
        fn two_sides_that_differ_only_in_a_limit_field_raise_an_overwritten_item() {
            let start = holding(&[sched(1, NONE)]);
            for (one, other) in [
                ((Some(60), None), (Some(90), None)),
                ((None, Some(OnLimit::Notify)), (None, Some(OnLimit::Stop))),
            ] {
                let a = numbered(&start, &create(1, one), id(A));
                let b = numbered(&start, &create(1, other), id(B));
                let out = merged(&a, &b);
                let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
                assert_eq!(
                    [limit_in(&item.kept), limit_in(&item.lost)],
                    [one, other],
                    "{:?}",
                    out.overwritten
                );
            }
        }

        fn limits_of(settings: &SharedSettings) -> (Limit, Stamp) {
            let schedule = &settings.schedules[&sid(1)];
            (limit_of(schedule), schedule.limit_stamp)
        }

        fn schedule_stamp(settings: &SharedSettings) -> Stamp {
            settings.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))]
        }

        fn stored_by_an_older_build(settings: &SharedSettings) -> SharedSettings {
            let strip = |schedule: &mut Schedule| {
                schedule.limit_minutes = None;
                schedule.on_limit = None;
                schedule.limit_stamp = Stamp::NONE;
            };
            let mut out = settings.clone();
            out.schedules.values_mut().for_each(strip);
            for item in out.overwritten.values_mut() {
                for value in [&mut item.kept, &mut item.lost] {
                    if let Some(SettingValue::Schedule(schedule)) = value {
                        strip(schedule);
                    }
                }
            }
            out
        }

        fn paused(settings: &SharedSettings) -> Edit {
            let mut schedule = settings.schedules[&sid(1)].clone();
            schedule.paused = !schedule.paused;
            Edit::CreateSchedule { schedule }
        }

        #[test]
        fn only_an_edit_that_changes_the_limit_moves_its_stamp_whatever_stamp_it_carries() {
            let sent = Stamp { seq: 99, by: id(B) };
            let carrying = |limit| Edit::CreateSchedule {
                schedule: Schedule {
                    limit_stamp: sent,
                    ..sched(1, limit)
                },
            };
            let start = holding(&[]);
            let plain = numbered(&start, &carrying(NONE), id(A));
            assert_eq!(limits_of(&plain), (NONE, Stamp::NONE));
            let first = numbered(&start, &carrying(HELD), id(A));
            assert_eq!(limits_of(&first), (HELD, schedule_stamp(&first)));
            let same = numbered(&first, &carrying(HELD), id(B));
            assert_eq!(limits_of(&same), limits_of(&first));
            assert!(schedule_stamp(&same) > schedule_stamp(&first));
            let toggled = numbered(&first, &paused(&first), id(B));
            assert_eq!(limits_of(&toggled), limits_of(&first));
            for limit in [
                (Some(46), HELD.1),
                (HELD.0, Some(OnLimit::Stop)),
                (None, HELD.1),
                NONE,
            ] {
                let next = numbered(&first, &carrying(limit), id(B));
                assert_eq!(limits_of(&next), (limit, schedule_stamp(&next)));
            }
        }

        #[test]
        fn a_machine_updated_past_away_since_takes_the_limits_it_stored_without() {
            let acting = numbered(&holding(&[]), &create(1, HELD), id(A));
            let updated = stored_by_an_older_build(&acting);
            assert_eq!(schedule_stamp(&updated), schedule_stamp(&acting));
            let out = merged(&acting, &updated);
            assert_eq!(limits_of(&out), limits_of(&acting));
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

            let after = numbered(&updated, &paused(&updated), id(B));
            let out = merged(&acting, &after);
            assert_eq!(limits_of(&out), limits_of(&acting));
            assert!(out.schedules[&sid(1)].paused);
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
        }

        #[test]
        fn a_limit_relayed_by_an_older_machine_before_its_own_copy_arrives_is_the_one_kept() {
            for held in [
                holding(&[]),
                numbered(&holding(&[]), &create(1, NONE), id(A)),
                numbered(&holding(&[]), &create(1, (Some(30), None)), id(A)),
            ] {
                let chosen = numbered(&held, &create(1, HELD), id(C));
                let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&chosen));
                assert_eq!(schedule_stamp(&relayed), schedule_stamp(&chosen));
                let out = merged(&relayed, &chosen);
                assert_eq!(limits_of(&out), limits_of(&chosen));
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

                let after = numbered(&relayed, &paused(&relayed), id(A));
                let out = merged(&after, &chosen);
                assert_eq!(limits_of(&out), limits_of(&chosen));
                assert!(out.schedules[&sid(1)].paused);
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn a_relayed_limit_is_not_what_an_edit_on_the_other_side_of_a_split_overwrote() {
            let held = numbered(&holding(&[]), &create(1, (Some(30), None)), id(A));
            let chosen = numbered(&held, &create(1, HELD), id(C));
            let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&chosen));
            let same = |settings: &SharedSettings| Edit::CreateSchedule {
                schedule: settings.schedules[&sid(1)].clone(),
            };
            let here = numbered(&relayed, &same(&relayed), id(A));
            let there = numbered(&chosen, &same(&chosen), id(C));
            let out = merged(&here, &there);
            assert_eq!(limits_of(&out), limits_of(&chosen));
            assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

            let there = numbered(&chosen, &paused(&chosen), id(C));
            let out = merged(&here, &there);
            let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
            assert_eq!([limit_in(&item.kept), limit_in(&item.lost)], [HELD, HELD]);
        }

        #[test]
        fn a_limit_chosen_on_each_side_of_a_split_leaves_the_earlier_one_in_the_overwritten_item() {
            let start = numbered(&holding(&[]), &create(1, NONE), id(A));
            let early = numbered(&start, &create(1, (Some(60), None)), id(A));
            let late = numbered(
                &numbered(&start, &set_project(9, "nine"), id(B)),
                &create(1, (Some(90), None)),
                id(B),
            );
            let mut resaved = early.clone();
            for _ in 0..2 {
                resaved = numbered(&resaved, &create(1, (Some(60), None)), id(A));
            }
            assert!(schedule_stamp(&resaved) > schedule_stamp(&late));
            for early in [early, resaved] {
                let out = merged(&early, &late);
                assert_eq!(limits_of(&out), limits_of(&late));
                let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
                assert_eq!(
                    [limit_in(&item.kept), limit_in(&item.lost)],
                    [(Some(90), None), (Some(60), None)]
                );
            }
        }

        #[test]
        fn a_limit_chosen_on_one_side_of_a_split_shows_on_both_sides_of_the_overwritten_item() {
            let start = numbered(&holding(&[]), &create(1, (Some(30), None)), id(A));
            for (chooser, pauser) in [(A, B), (B, A)] {
                let chosen = numbered(&start, &create(1, HELD), id(chooser));
                let toggled = numbered(&start, &paused(&start), id(pauser));
                let out = merged(&chosen, &toggled);
                assert_eq!(limits_of(&out), limits_of(&chosen));
                let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
                assert_eq!([limit_in(&item.kept), limit_in(&item.lost)], [HELD, HELD]);
            }
        }

        #[test]
        fn an_overwritten_item_never_takes_a_limit_from_a_different_item() {
            let held = holding(&[sched(1, HELD)]);
            let losing_b = |item| Overwritten {
                lost_stamp: Stamp { seq: 1, by: id(B) },
                ..item
            };
            let mut other = losing_b(item((Some(60), None), (Some(90), None)));
            for value in [&mut other.kept, &mut other.lost] {
                if let Some(SettingValue::Schedule(schedule)) = value {
                    schedule.limit_stamp = Stamp { seq: 9, by: id(B) };
                }
            }
            for (by, wins) in [(A, losing_b(item(NONE, NONE))), (B, item(NONE, NONE))] {
                let out = merged(
                    &with_item(held.clone(), B, other.clone()),
                    &with_item(held.clone(), by, wins.clone()),
                );
                assert_eq!(out.overwritten[&SettingKey::Schedule(sid(1))], wins);
            }
        }

        #[test]
        fn an_overwritten_item_stored_without_its_limits_takes_them_back() {
            let start = numbered(&holding(&[]), &create(1, NONE), id(A));
            let split = merged(
                &numbered(&start, &create(1, (Some(60), None)), id(A)),
                &numbered(&start, &create(1, (Some(90), None)), id(B)),
            );
            let key = SettingKey::Schedule(sid(1));
            assert!(split.overwritten.contains_key(&key));
            let updated = stored_by_an_older_build(&split);
            assert_ne!(updated.overwritten, split.overwritten);
            let out = merged(&split, &updated);
            assert_eq!(out.overwritten, split.overwritten);
            assert_eq!(limits_of(&out), limits_of(&split));

            let relayed = with_copy(&start, BEFORE_AWAY, updated);
            let out = merged(&relayed, &split);
            assert_eq!(out.overwritten, split.overwritten);
        }

        #[test]
        fn a_relayed_item_guessed_from_the_held_limit_gives_way_to_the_real_one() {
            let start = numbered(&holding(&[]), &create(1, NONE), id(A));
            let split = merged(
                &numbered(&start, &create(1, (Some(60), None)), id(A)),
                &numbered(&start, &create(1, (Some(90), None)), id(B)),
            );
            let later = numbered(&split, &create(1, HELD), id(A));
            let mut held = later.clone();
            let key = SettingKey::Schedule(sid(1));
            held.overwritten.remove(&key);
            held.stamps.remove(&StampKey::Overwritten(key.clone()));
            let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&later));
            assert_eq!(limit_in(&relayed.overwritten[&key].lost), HELD);
            let out = merged(&relayed, &later);
            assert_eq!(out.overwritten, later.overwritten);
        }

        fn away(digest_at: &str) -> AwaySettings {
            AwaySettings {
                digest_at: digest_at.into(),
                zone: "Australia/Brisbane".into(),
                notify: [AwayKind::SessionStuck].into(),
            }
        }

        fn set(settings: AwaySettings) -> Edit {
            Edit::SetAway { settings }
        }

        fn saved() -> SharedSettings {
            numbered(&base(), &set(away("07:30")), id(A))
        }

        #[test]
        fn a_copy_from_before_away_leaves_the_away_settings_held_here_as_they_are() {
            let held = saved();
            assert_eq!(held.away, Some(away("07:30")));
            let mut copy = held.for_protocol(BEFORE_AWAY);
            assert_eq!(copy.away, None);
            keep_family(&held, &mut copy, Family::Away);
            assert_eq!(copy, held);

            let theirs = numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_AWAY);
            let out = with_copy(&held, BEFORE_AWAY, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.away, held.away);
            assert_eq!(out.away_seen, held.away_seen);
            let key = StampKey::Setting(SettingKey::Away);
            assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
        }

        #[test]
        fn put_carries_the_away_settings_and_none_puts_back_none() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let key = StampKey::Setting(SettingKey::Away);
            let mut settings = base();
            crate::coordinator::put(
                &mut settings,
                &key,
                Some(Value::Setting(SettingValue::Away(away("07:30")))),
                stamp,
            );
            assert_eq!(settings.away, Some(away("07:30")));
            crate::coordinator::put(&mut settings, &key, None, stamp);
            assert_eq!(settings.away, None);
        }

        #[test]
        fn away_settings_with_no_stamp_are_kept_by_a_merge_that_takes_a_new_seq() {
            for unseen_stamp in [false, true] {
                let mut other = base();
                other.seq = 7;
                if unseen_stamp {
                    other.stamps.insert(
                        StampKey::Setting(SettingKey::Director),
                        Stamp { seq: 3, by: id(A) },
                    );
                }
                let mut unstamped = other.clone();
                unstamped.away = Some(away("07:30"));
                let out = merged(&unstamped, &other);
                assert_eq!(out.away, Some(away("07:30")), "{unseen_stamp}");
                assert_eq!(out.seq, 8, "{unseen_stamp}");
                assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
            }
        }

        #[test]
        fn copies_that_differ_only_in_away_or_its_seen_are_not_the_same_settings() {
            let held = base();
            let mut other_away = held.clone();
            other_away.away = Some(away("07:30"));
            assert!(!same_settings(&held, &other_away));
            assert!(!same_settings(&other_away, &held));
            let mut other_seen = held.clone();
            other_seen.away_seen.insert(id(A), 3);
            assert!(!same_settings(&held, &other_seen));
            assert!(!same_settings(&other_seen, &held));
        }

        #[test]
        fn a_split_that_saves_away_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item() {
            let start = base();
            let a = numbered(&start, &set(away("07:30")), id(A));
            let b = numbered(
                &numbered(&start, &set_project(1, "one"), id(B)),
                &set(away("18:00")),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(out.away, Some(away("18:00")));
            assert_eq!(
                out.overwritten[&SettingKey::Away],
                Overwritten {
                    kept: Some(SettingValue::Away(away("18:00"))),
                    lost: Some(SettingValue::Away(away("07:30"))),
                    lost_stamp: Stamp { seq: 2, by: id(A) },
                }
            );
        }

        #[test]
        fn the_family_names_away_and_the_constant_when_the_acting_machine_is_older() {
            assert_eq!(
                older(BEFORE_AWAY),
                format!(
                    "which does not carry away, Codex account, merge queue, dismissed card or fleet limit \
                    settings, so the edit was not sent; a notification setting can be edited once \
                    the acting coordinator speaks protocol {AWAY_SINCE}, a Codex account setting \
                    once it speaks protocol {}, a merge queue setting once it speaks protocol {}, \
                    a dismissed card once it speaks protocol {} and a fleet limit once it speaks \
                    protocol {}",
                    foundry_proto::messages::AGENT_PROVIDERS_SINCE,
                    foundry_proto::messages::QUEUE_RECORD_SINCE,
                    foundry_proto::messages::DISMISSED_SINCE,
                    foundry_proto::messages::FLEET_LIMITS_SINCE
                )
            );
        }

        #[test]
        fn a_forwarded_away_edit_is_refused_with_its_name_and_protocol() {
            let acting = id(B);
            assert_eq!(
                passed_on_refusal(&SettingKey::Away, acting, BEFORE_AWAY),
                format!(
                    "cannot pass a away setting on to {acting}, the acting coordinator, which \
                     speaks protocol {BEFORE_AWAY}: away settings need protocol {AWAY_SINCE}"
                )
            );
        }
    }

    mod director {
        use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;
        use foundry_proto::settings::{
            AnswersPerIssue, DirectorSettings, Family, NeedsInfoMode, StuckRetryMode,
        };

        use super::*;

        const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;

        fn director(answers: u8, paused: bool) -> DirectorSettings {
            DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(answers).unwrap(),
                paused,
                foundry_proto::settings::DisputedFindingMode::Off,
            )
        }

        fn set(settings: DirectorSettings) -> Edit {
            Edit::SetDirector {
                settings,
                fields: Vec::new(),
            }
        }

        fn later() -> serde_json::Value {
            serde_json::json!({
                "needs_info": "ask",
                "stuck_retry": "draft",
                "answers_per_issue": 9,
                "paused": false,
                "budget": 4,
            })
        }

        fn read(json: &serde_json::Value) -> DirectorSettings {
            serde_json::from_value(json.clone()).unwrap()
        }

        fn written(settings: &SharedSettings) -> serde_json::Value {
            serde_json::to_value(&settings.director).unwrap()
        }

        fn held() -> SharedSettings {
            numbered(&base(), &set(director(3, true)), id(A))
        }

        #[test]
        fn a_copy_from_before_the_director_leaves_the_director_held_here_as_it_is() {
            let held = held();
            assert_eq!(held.director, director(3, true));
            let mut copy = held.for_protocol(BEFORE_DIRECTOR);
            assert_ne!(copy, held);
            assert!(copy.director.is_default());
            keep_family(&held, &mut copy, Family::Director);
            assert_eq!(copy, held);
            assert_eq!(
                with_copy(&held, BEFORE_DIRECTOR, held.for_protocol(BEFORE_DIRECTOR)),
                held
            );

            let theirs =
                numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_DIRECTOR);
            let out = with_copy(&held, BEFORE_DIRECTOR, theirs);
            assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
            assert_eq!(out.director, held.director);
            assert_eq!(out.director_seen, held.director_seen);
            let key = StampKey::Setting(SettingKey::Director);
            assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
        }

        #[test]
        fn put_carries_the_director_setting_and_none_puts_back_the_default() {
            let stamp = Stamp { seq: 1, by: id(A) };
            let key = StampKey::Setting(SettingKey::Director);
            let mut settings = base();
            crate::coordinator::put(
                &mut settings,
                &key,
                Some(Value::Setting(SettingValue::Director(director(4, true)))),
                stamp,
            );
            assert_eq!(settings.director, director(4, true));
            crate::coordinator::put(&mut settings, &key, None, stamp);
            assert!(settings.director.is_default(), "{:?}", settings.director);
        }

        #[test]
        fn a_split_that_sets_the_director_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item()
         {
            let start = base();
            let a = numbered(&start, &set(director(3, true)), id(A));
            let b = numbered(
                &numbered(&start, &set_project(1, "one"), id(B)),
                &set(director(5, false)),
                id(B),
            );
            let out = merged(&a, &b);
            assert_eq!(out.director, director(5, false));
            assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
            assert_eq!(
                out.overwritten[&SettingKey::Director],
                Overwritten {
                    kept: Some(SettingValue::Director(director(5, false))),
                    lost: Some(SettingValue::Director(director(3, true))),
                    lost_stamp: Stamp { seq: 2, by: id(A) },
                }
            );
        }

        #[test]
        fn a_split_whose_later_side_saved_back_to_the_defaults_reads_the_defaults() {
            let start = base();
            let a = numbered(&start, &set(director(3, true)), id(A));
            let b = numbered(
                &numbered(&start, &set_project(1, "one"), id(B)),
                &set(DirectorSettings::default()),
                id(B),
            );
            let out = merged(&a, &b);
            assert!(out.director.is_default(), "{:?}", out.director);
            assert_eq!(
                out.overwritten[&SettingKey::Director],
                Overwritten {
                    kept: None,
                    lost: Some(SettingValue::Director(director(3, true))),
                    lost_stamp: Stamp { seq: 2, by: id(A) },
                }
            );

            let paused_later = numbered(
                &numbered(&start, &set_project(1, "one"), id(A)),
                &set(director(1, true)),
                id(A),
            );
            let cleared = numbered(&start, &set(DirectorSettings::default()), id(B));
            let out = merged(&paused_later, &cleared);
            assert_eq!(out.director, director(1, true));
        }

        #[test]
        fn a_director_from_a_later_build_passes_through_every_merge_as_it_was_sent() {
            let sent = later();
            let held = numbered(&base(), &set(read(&sent)), id(A));
            assert!(held.director.has_unread());
            assert_eq!(written(&held), sent);

            for protocol in [DIRECTOR_SETTINGS_SINCE, BEFORE_DIRECTOR] {
                let mut copy = held.for_protocol(protocol);
                keep_family(&held, &mut copy, Family::Director);
                assert!(copy.director.has_unread(), "{protocol}");
                assert_eq!(written(&copy), sent, "{protocol}");
                let out = with_copy(&held, protocol, held.for_protocol(protocol));
                assert!(out.director.has_unread(), "{protocol}");
                assert_eq!(written(&out), sent, "{protocol}");
            }

            let peer = numbered(&held, &set_project(1, "one"), id(B));
            let out = merged(&held, &peer);
            assert_eq!(project_named(&out, 1).as_deref(), Some("one"));
            assert!(out.director.has_unread());
            assert_eq!(written(&out), sent);

            let stamp = Stamp { seq: 9, by: id(B) };
            let key = StampKey::Setting(SettingKey::Director);
            let mut put_here = base();
            crate::coordinator::put(
                &mut put_here,
                &key,
                Some(Value::Setting(SettingValue::Director(read(&sent)))),
                stamp,
            );
            assert_eq!(written(&put_here), sent);

            let start = base();
            let ours = numbered(
                &numbered(&start, &set_project(2, "two"), id(A)),
                &set(read(&sent)),
                id(A),
            );
            let theirs = numbered(&start, &set(director(2, false)), id(B));
            let out = merged(&ours, &theirs);
            assert!(out.director.has_unread());
            assert_eq!(written(&out), sent);
            match &out.overwritten[&SettingKey::Director].kept {
                Some(SettingValue::Director(kept)) => {
                    assert_eq!(serde_json::to_value(kept).unwrap(), sent);
                }
                other => panic!("{other:?}"),
            }
        }

        #[tokio::test]
        async fn the_acting_machine_puts_only_the_named_fields_on_the_director_it_holds() {
            let (_dir, coordinator) = alone();
            let sent = later();
            coordinator.edit(set(read(&sent))).await.unwrap();

            let stale = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(1).unwrap(),
                true,
                foundry_proto::settings::DisputedFindingMode::Off,
            );
            coordinator
                .edit(Edit::SetDirector {
                    settings: stale.clone(),
                    fields: vec!["paused".to_owned()],
                })
                .await
                .unwrap();
            let held = lock(&coordinator.store).settings().unwrap();
            let mut paused = sent.clone();
            paused["paused"] = true.into();
            assert!(held.director.has_unread());
            assert_eq!(written(&held), paused);

            coordinator
                .edit(Edit::SetDirector {
                    settings: stale,
                    fields: vec!["answers_per_issue".to_owned()],
                })
                .await
                .unwrap();
            let held = lock(&coordinator.store).settings().unwrap();
            paused["answers_per_issue"] = 1.into();
            assert_eq!(written(&held), paused);
        }
    }
}

#[cfg(test)]
mod grants {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;

    use foundry_proto::factory::HostRun;
    use serde_json::json;

    use crate::factory::vims::Vims;
    use crate::factory::vims::admission::{AskKind, RoomAsk};
    use crate::factory::vims::fake::{FakeVims, Reply, real};

    use super::tests::alone;

    const RUN: &str = "rawphp__softfac__8__1";
    const AT: Duration = Duration::from_secs(1_000);

    fn wake_key() -> String {
        format!("foundry:{RUN}:build:start:1:1")
    }

    fn wake() -> RoomAsk {
        RoomAsk {
            key: wake_key(),
            kind: AskKind::Wake,
            vcpu: 4,
        }
    }

    fn record(attempts: serde_json::Value) -> HostRun {
        serde_json::from_value(json!({
            "run": RUN,
            "generation": 1,
            "kind": "vims",
            "workspaces": [{
                "role": "build",
                "source": "s",
                "commit": "c",
                "attempts": attempts,
                "vims_id": "wsp_1",
                "vcpu": 4,
            }],
        }))
        .unwrap()
    }

    fn on_workspace(run: &str, id: &str, attempts: serde_json::Value) -> HostRun {
        let mut held = record(attempts);
        held.run = run.parse().unwrap();
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut held.body;
        body.workspaces[0].vims_id = Some(id.to_owned());
        held
    }

    fn listing(fake: &FakeVims, state: &str, reason: &str) {
        fake.on(
            "ls",
            Reply::ok(real::list(&[("wsp_1", "w", state, reason)])),
        );
    }

    fn lists(fake: &FakeVims) -> usize {
        fake.calls().iter().filter(|c| c.command() == "ls").count()
    }

    #[test]
    fn the_acting_coordinator_holds_an_ask_and_a_later_call_sees_the_grant_of_its_pass() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let first = coordinator.room(wake());
        assert!(!first.granted);
        listing(&fake, "paused", "AUTO_SLEEP");
        let vims: Arc<dyn Vims> = fake.clone();
        let given = coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 8, AT);
        assert_eq!(given.len(), 1);
        assert_eq!(lists(&fake), 1, "one listing a pass");
        assert!(coordinator.room(wake()).granted);
    }

    #[test]
    fn a_coordinator_with_nothing_asked_lists_nothing() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        assert!(coordinator.grant_room(&[], Some(&*vims), 8, AT).is_empty());
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    }

    #[test]
    fn a_sent_grant_is_settled_by_its_key_and_then_counts_by_the_workspaces_power() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(wake());
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
        assert!(coordinator.room(wake()).granted);
        let sent = [record(json!({ "create": 1, "start:1": 1 }))];
        let claim = || RoomAsk {
            key: "claim".into(),
            kind: AskKind::Claim,
            vcpu: 4,
        };
        let later = AT + Duration::from_secs(61);
        coordinator.room(claim());
        listing(&fake, "paused", "AUTO_SLEEP");
        fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"op_1","status":"running"}]"#),
        );
        assert!(
            coordinator
                .grant_room(&sent, Some(&*vims), 4, later)
                .is_empty(),
            "the start is under way while the listing shows the workspace asleep"
        );
        coordinator.room(claim());
        listing(&fake, "paused", "AUTO_SLEEP");
        fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
        );
        assert!(
            coordinator
                .grant_room(&sent, Some(&*vims), 4, later + Duration::from_secs(10))
                .is_empty(),
            "the listing was read before the start was seen done, so it still counts"
        );
        coordinator.room(claim());
        listing(&fake, "paused", "AUTO_SLEEP");
        let keys: HashSet<String> = coordinator
            .grant_room(&sent, Some(&*vims), 4, later + Duration::from_secs(20))
            .into_iter()
            .map(|g| g.key)
            .collect();
        assert_eq!(keys, ["claim".to_owned()].into());
    }

    #[test]
    fn a_start_settled_by_its_key_counts_as_running_until_a_listing_gives_its_power() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(wake());
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
        assert!(coordinator.room(wake()).granted);
        let sent = [record(json!({ "create": 1, "start:1": 1 }))];
        let later = AT + Duration::from_secs(61);
        coordinator.room(claim());
        listing(&fake, "paused", "AUTO_SLEEP");
        fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
        );
        assert!(
            coordinator
                .grant_room(&sent, Some(&*vims), 4, later)
                .is_empty()
        );
        for pass in 1..=3 {
            fake.on("ls", Reply::exit(1, "", "boom"));
            coordinator.room(claim());
            assert!(
                coordinator
                    .grant_room(
                        &sent,
                        Some(&*vims),
                        4,
                        later + Duration::from_secs(10 * pass)
                    )
                    .is_empty(),
                "pass {pass}: no listing has shown the woken workspace's power"
            );
        }
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.room(claim());
        assert_eq!(
            granted_keys(coordinator.grant_room(
                &sent,
                Some(&*vims),
                4,
                later + Duration::from_secs(40)
            )),
            ["claim"],
            "a listing shows it paused again"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ask_after_the_vcpu_limit_is_lowered_is_held_to_it_before_the_next_pass() {
        use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
        use foundry_proto::settings::SharedSettings;
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        listing(&fake, "paused", "AUTO_SLEEP");
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(claim());
        assert_eq!(
            granted_keys(coordinator.grant_room(&[], Some(&*vims), 8, AT)),
            ["claim"]
        );
        let mut settings = SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        };
        settings.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                vcpu_limit: 4,
                ..VimsSettings::default()
            }),
        );
        coordinator
            .store
            .lock()
            .unwrap()
            .apply_settings(settings)
            .unwrap();
        let second = RoomAsk {
            key: "claim:2".into(),
            kind: AskKind::Claim,
            vcpu: 4,
        };
        let reply = coordinator.room_now(second).await.unwrap();
        assert!(!reply.granted, "{reply:?}");
        assert!(
            reply
                .reason
                .as_deref()
                .is_some_and(|why| why.contains("4 of 4")),
            "{reply:?}"
        );
    }

    struct DropsWhileListing {
        fake: Arc<FakeVims>,
        coordinator: Arc<super::Coordinator>,
    }

    impl Vims for DropsWhileListing {
        fn call(
            &self,
            call: &crate::factory::vims::Call,
        ) -> Result<String, crate::factory::vims::VimsError> {
            if call.command() == "ls" {
                self.coordinator.drop_room();
            }
            self.fake.call(call)
        }
    }

    #[test]
    fn a_book_dropped_while_its_pass_lists_takes_nothing_that_pass_counted() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        listing(&fake, "paused", "AUTO_SLEEP");
        let vims = DropsWhileListing {
            fake,
            coordinator: coordinator.clone(),
        };
        coordinator.room(wake());
        assert!(
            coordinator
                .grant_room(&[record(json!({ "create": 1 }))], Some(&vims), 4, AT)
                .is_empty()
        );
        assert!(
            !coordinator.room(claim()).granted,
            "a dropped book holds no count to grant from at once"
        );
    }

    fn claim() -> RoomAsk {
        RoomAsk {
            key: "claim".into(),
            kind: AskKind::Claim,
            vcpu: 4,
        }
    }

    fn granted_keys(given: Vec<crate::factory::vims::admission::Grant>) -> Vec<String> {
        given.into_iter().map(|g| g.key).collect()
    }

    #[test]
    fn a_new_coordinator_counts_a_start_under_way_that_another_granted() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        let records = [record(json!({ "create": 1, "start:1": 1 }))];
        fake.when(
            "operation list",
            "start:1",
            Reply::ok(r#"[{"id":"op_s","status":"running"}]"#),
        );
        fake.when(
            "operation list",
            "create",
            Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
        );
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(&records, Some(&*vims), 4, AT)
                .is_empty(),
            "the start under way counts whatever the listing says"
        );
    }

    #[test]
    fn a_call_whose_lookup_fails_is_settled_by_a_listing_that_shows_it_running() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        let records = [record(json!({ "create": 1, "start:1": 1 }))];
        for _ in 0..10 {
            fake.on("operation list", Reply::exit(1, "", "boom"));
        }
        listing(&fake, "running", "");
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(&records, Some(&*vims), 4, AT)
                .is_empty()
        );
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.room(claim());
        assert_eq!(
            granted_keys(coordinator.grant_room(
                &records,
                Some(&*vims),
                4,
                AT + Duration::from_secs(10)
            )),
            ["claim"],
            "settled once seen running, it counts by its power"
        );
    }

    #[test]
    fn a_create_vims_never_took_counts_only_while_this_coordinator_granted_it() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        let mut unmade = record(json!({ "create": 1 }));
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
        body.workspaces[0].vims_id = None;
        let create = format!("foundry:{RUN}:build:create:1");
        for _ in 0..10 {
            fake.on("operation list", Reply::ok("[]"));
            fake.on("ls", Reply::ok(real::list(&[])));
        }
        coordinator.room(RoomAsk {
            key: create.clone(),
            kind: AskKind::Claim,
            vcpu: 4,
        });
        coordinator.grant_room(&[], Some(&*vims), 4, AT);
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(
                    std::slice::from_ref(&unmade),
                    Some(&*vims),
                    4,
                    AT + Duration::from_secs(10)
                )
                .is_empty(),
            "a create it granted, not yet taken, is under way"
        );
        let (_dir, fresh) = alone();
        fresh.room(claim());
        assert_eq!(
            granted_keys(fresh.grant_room(&[unmade], Some(&*vims), 4, AT)),
            ["claim"],
            "a create no grant here names and Vims never took counts nothing"
        );
    }

    #[test]
    fn a_grant_whose_call_the_record_has_moved_past_holds_no_room() {
        let (_dir, coordinator) = alone();
        let create = |attempt: u32| {
            let mut made = record(json!({ "create": attempt }));
            let foundry_proto::factory::HostRunBody::Vims(body) = &mut made.body;
            body.workspaces[0].vims_id = None;
            made
        };
        coordinator.room(RoomAsk {
            key: format!("foundry:{RUN}:build:create:1"),
            kind: AskKind::Claim,
            vcpu: 4,
        });
        coordinator.grant_room(&[], None, 4, AT);
        assert!(
            coordinator
                .room(RoomAsk {
                    key: format!("foundry:{RUN}:build:create:1"),
                    kind: AskKind::Claim,
                    vcpu: 4,
                })
                .granted
        );
        coordinator.grant_room(&[create(1)], None, 4, AT + Duration::from_secs(10));
        coordinator.room(claim());
        assert_eq!(
            granted_keys(coordinator.grant_room(
                &[create(2)],
                None,
                8,
                AT + Duration::from_secs(20)
            )),
            ["claim"],
            "the refused create/1 was moved on to create/2, so its grant holds nothing \
             and create/2, with no Vims id, holds 4 of 8"
        );
        let why = coordinator
            .room(RoomAsk {
                key: "another".into(),
                kind: AskKind::Claim,
                vcpu: 4,
            })
            .reason
            .unwrap_or_default();
        assert!(why.contains("8 of 8"), "{why}");
    }

    #[test]
    fn a_create_another_granted_counts_while_vims_makes_it_and_until_its_record_names_it() {
        let mut unmade = record(json!({ "create": 1 }));
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
        body.workspaces[0].vims_id = None;
        for (state, counts) in [("running", true), ("succeeded", true), ("failed", false)] {
            let (_dir, coordinator) = alone();
            let fake = Arc::new(FakeVims::new());
            let vims: Arc<dyn Vims> = fake.clone();
            fake.on(
                "operation list",
                Reply::ok(format!(r#"[{{"id":"op_c","status":"{state}"}}]"#)),
            );
            fake.on("ls", Reply::ok(real::list(&[])));
            coordinator.room(claim());
            let given = coordinator.grant_room(std::slice::from_ref(&unmade), Some(&*vims), 4, AT);
            assert_eq!(given.is_empty(), counts, "{state}");
        }
    }

    #[test]
    fn a_call_whose_lookup_fails_counts_and_its_own_step_is_answered_granted() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        let records = [record(json!({ "create": 1, "start:1": 1 }))];
        fake.when("operation list", "start:1", Reply::exit(1, "", "boom"));
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(&records, Some(&*vims), 4, AT)
                .is_empty(),
            "a start that cannot be looked up counts"
        );
        assert!(
            coordinator.room(wake()).granted,
            "the step whose call is counted is not held behind itself"
        );
    }

    #[test]
    fn an_idle_book_forgets_its_count_so_a_first_ask_after_it_waits_for_a_pass() {
        let (_dir, coordinator) = alone();
        coordinator.room(wake());
        coordinator.grant_room(&[], None, 8, AT);
        coordinator.drop_room();
        coordinator.grant_room(&[], None, 8, AT + Duration::from_secs(10));
        coordinator.room(wake());
        let (_dir, idle) = alone();
        idle.room(claim());
        idle.grant_room(&[], None, 8, AT);
        assert!(idle.room(claim()).granted);
        idle.grant_room(&[], None, 8, AT + Duration::from_secs(200));
        idle.grant_room(&[], None, 8, AT + Duration::from_secs(400));
        assert!(
            !idle.room(wake()).granted,
            "after an idle spell the old count grants nothing at once"
        );
    }

    #[test]
    fn a_start_whose_power_the_failing_listing_cannot_give_is_looked_up_and_counts() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        listing(&fake, "paused", "AUTO_SLEEP");
        fake.on("ls", Reply::exit(1, "", "boom"));
        fake.when(
            "operation list",
            "start:1",
            Reply::ok(r#"[{"id":"op_s","status":"running"}]"#),
        );
        coordinator.room(RoomAsk {
            key: "big".into(),
            kind: AskKind::Wake,
            vcpu: 16,
        });
        coordinator.grant_room(&[record(json!({ "create": 1 }))], Some(&*vims), 4, AT);
        coordinator.grant_room(
            &[record(json!({ "create": 1, "start:1": 1 }))],
            Some(&*vims),
            4,
            AT + Duration::from_secs(10),
        );
        assert!(
            !coordinator.room(claim()).granted,
            "the start under way counts though the listing failed and last showed it asleep"
        );
    }

    #[test]
    fn an_operation_in_a_state_not_known_is_not_settled() {
        let (_dir, coordinator) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        let records = [record(json!({ "create": 1, "start:1": 1 }))];
        fake.when(
            "operation list",
            "start:1",
            Reply::ok(r#"[{"id":"op_s","status":"provisioning"}]"#),
        );
        fake.when(
            "operation list",
            "create",
            Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
        );
        listing(&fake, "paused", "AUTO_SLEEP");
        coordinator.room(claim());
        assert!(
            coordinator
                .grant_room(&records, Some(&*vims), 4, AT)
                .is_empty()
        );
    }

    #[test]
    fn a_coordinator_with_no_vims_token_says_so_when_room_is_short() {
        let (_dir, coordinator) = alone();
        coordinator.room(claim());
        coordinator.grant_room(&[record(json!({ "create": 1 }))], None, 4, AT);
        let why = coordinator.room(claim()).reason.unwrap();
        assert!(why.contains("no Vims token"), "{why}");
    }

    #[test]
    fn a_record_with_no_vcpu_is_sized_by_its_projects_template_else_at_the_limit() {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{Project, SharedSettings};
        let (_dir, coordinator) = alone();
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let mut settings = SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        };
        settings.projects.push(Project {
            id: project,
            name: "softfac".into(),
            repo: "rawphp/softfac".into(),
        });
        settings.project_host.insert(
            project,
            ProjectHost {
                on: true,
                paused: false,
                login: "tom".into(),
                options: HostOptions::Vims(VimsOptions {
                    template: "widgets".into(),
                    gate_template: String::new(),
                }),
            },
        );
        coordinator
            .store
            .lock()
            .unwrap()
            .apply_settings(settings)
            .unwrap();
        let mut bare = record(json!({ "create": 1 }));
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut bare.body;
        body.workspaces[0].vcpu = None;
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        for _ in 0..10 {
            fake.on(
                "operation list",
                Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
            );
        }
        fake.on(
            "templates show",
            Reply::ok(real::template("widgets", Some("golden:abc"), &[], Some(8))),
        );
        listing(&fake, "running", "");
        coordinator.room(claim());
        assert_eq!(
            granted_keys(coordinator.grant_room(std::slice::from_ref(&bare), Some(&*vims), 12, AT)),
            ["claim"],
            "8 of the template, and 4 more fit in 12"
        );
        let (_dir, unread) = alone();
        let fake = Arc::new(FakeVims::new());
        let vims: Arc<dyn Vims> = fake.clone();
        for _ in 0..10 {
            fake.on(
                "operation list",
                Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
            );
        }
        listing(&fake, "running", "");
        unread.room(claim());
        assert!(
            unread.grant_room(&[bare], Some(&*vims), 12, AT).is_empty(),
            "a size no template gives counts at the limit"
        );
    }

    #[test]
    fn starts_written_before_their_asks_that_no_lookup_confirms_are_granted_only_while_the_count_fits()
     {
        let (running, first, second) = (
            "rawphp__softfac__1__1",
            "rawphp__softfac__2__1",
            "rawphp__softfac__3__1",
        );
        let records = [
            on_workspace(running, "wsp_r", json!({ "create": 1 })),
            on_workspace(first, "wsp_a", json!({ "create": 1, "start:1": 1 })),
            on_workspace(second, "wsp_b", json!({ "create": 1, "start:1": 1 })),
        ];
        let wake = |run: &str| RoomAsk {
            key: format!("foundry:{run}:build:start:1:1"),
            kind: AskKind::Wake,
            vcpu: 4,
        };
        for (limit, wakes, token) in [(8, 0, true), (12, 2, true), (8, 0, false), (12, 2, false)] {
            let (_dir, coordinator) = alone();
            let fake = Arc::new(FakeVims::new());
            let vims: Arc<dyn Vims> = fake.clone();
            for _ in 0..10 {
                fake.on("operation list", Reply::exit(1, "", "boom"));
            }
            fake.on(
                "ls",
                Reply::ok(real::list(&[
                    ("wsp_r", "r", "running", ""),
                    ("wsp_a", "a", "paused", "AUTO_SLEEP"),
                    ("wsp_b", "b", "paused", "AUTO_SLEEP"),
                ])),
            );
            coordinator.room(wake(first));
            coordinator.room(wake(second));
            coordinator.grant_room(&records, token.then_some(&*vims), limit, AT);
            let granted = [first, second]
                .into_iter()
                .filter(|run| coordinator.room(wake(run)).granted)
                .count();
            assert_eq!(
                granted, wakes,
                "4 run and both starts may be under way: 12 of {limit}, token {token}"
            );
        }
    }

    #[test]
    fn with_no_vims_token_every_workspace_counts_as_running_with_or_without_its_unconfirmed_start()
    {
        let (running, first, second) = (
            "rawphp__softfac__1__1",
            "rawphp__softfac__2__1",
            "rawphp__softfac__3__1",
        );
        let started = [
            on_workspace(running, "wsp_r", json!({ "create": 1 })),
            on_workspace(first, "wsp_a", json!({ "create": 1, "start:1": 1 })),
            on_workspace(second, "wsp_b", json!({ "create": 1, "start:1": 1 })),
        ];
        let unstarted = [
            on_workspace(running, "wsp_r", json!({ "create": 1 })),
            on_workspace(first, "wsp_a", json!({ "create": 1 })),
            on_workspace(second, "wsp_b", json!({ "create": 1 })),
        ];
        let wake = |run: &str| RoomAsk {
            key: format!("foundry:{run}:build:start:1:1"),
            kind: AskKind::Wake,
            vcpu: 4,
        };
        for records in [&started, &unstarted] {
            let (_dir, coordinator) = alone();
            coordinator.room(wake(first));
            coordinator.room(claim());
            for pass in 0..3 {
                let now = AT + Duration::from_secs(10 * pass);
                coordinator.grant_room(records, None, 8, now);
                let why = coordinator.room(wake(first)).reason.unwrap_or_default();
                assert!(why.contains("12 of 8"), "pass {pass}: {why}");
                assert!(why.contains("no Vims token"), "pass {pass}: {why}");
                assert!(!coordinator.room(claim()).granted, "pass {pass}");
            }
        }
    }

    #[test]
    fn with_no_vims_token_a_create_with_no_vims_id_counts_past_its_grant_until_the_record_holds_the_id()
     {
        let (_dir, coordinator) = alone();
        let create = || RoomAsk {
            key: format!("foundry:{RUN}:build:create:1"),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        };
        assert!(!coordinator.room(create()).granted);
        assert_eq!(
            granted_keys(coordinator.grant_room(&[], None, 4, AT)),
            [create().key]
        );
        assert!(coordinator.room(create()).granted);
        let mut unmade = record(json!({ "create": 1 }));
        let foundry_proto::factory::HostRunBody::Vims(body) = &mut unmade.body;
        body.workspaces[0].vims_id = None;
        let made = record(json!({ "create": 1 }));
        for (records, after) in [(&unmade, 61), (&unmade, 121), (&made, 181)] {
            coordinator.room(claim());
            assert!(
                coordinator
                    .grant_room(
                        std::slice::from_ref(records),
                        None,
                        4,
                        AT + Duration::from_secs(after)
                    )
                    .is_empty(),
                "{after} s after its grant"
            );
            let why = coordinator.room(claim()).reason.unwrap_or_default();
            assert!(why.contains("4 of 4"), "{after} s: {why}");
            assert!(why.contains("no Vims token"), "{after} s: {why}");
        }
    }

    #[test]
    fn an_unsized_gate_is_sized_by_its_projects_gate_template_else_its_template() {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{Project, SharedSettings};
        for (gate_template, claims) in [("gates", 0), ("", 1)] {
            let (_dir, coordinator) = alone();
            let project = ProjectId(uuid::Uuid::from_u128(7));
            let mut settings = SharedSettings {
                seq: 1,
                ..SharedSettings::default()
            };
            settings.projects.push(Project {
                id: project,
                name: "softfac".into(),
                repo: "rawphp/softfac".into(),
            });
            settings.project_host.insert(
                project,
                ProjectHost {
                    on: true,
                    paused: false,
                    login: "tom".into(),
                    options: HostOptions::Vims(VimsOptions {
                        template: "widgets".into(),
                        gate_template: gate_template.into(),
                    }),
                },
            );
            coordinator
                .store
                .lock()
                .unwrap()
                .apply_settings(settings)
                .unwrap();
            let mut gate: HostRun = serde_json::from_value(json!({
                "run": RUN,
                "generation": 1,
                "kind": "vims",
                "workspaces": [{
                    "role": "g1",
                    "source": "s",
                    "commit": "c",
                    "attempts": { "create": 1 },
                    "vims_id": "wsp_1",
                }],
            }))
            .unwrap();
            let foundry_proto::factory::HostRunBody::Vims(body) = &mut gate.body;
            assert_eq!(body.workspaces[0].vcpu, None);
            let fake = Arc::new(FakeVims::new());
            let vims: Arc<dyn Vims> = fake.clone();
            for _ in 0..10 {
                fake.on(
                    "operation list",
                    Reply::ok(r#"[{"id":"op_c","status":"succeeded"}]"#),
                );
            }
            fake.when(
                "templates show",
                "gates",
                Reply::ok(real::template("gates", Some("golden:g"), &[], Some(16))),
            );
            fake.when(
                "templates show",
                "widgets",
                Reply::ok(real::template("widgets", Some("golden:w"), &[], Some(4))),
            );
            listing(&fake, "running", "");
            coordinator.room(claim());
            assert_eq!(
                coordinator
                    .grant_room(std::slice::from_ref(&gate), Some(&*vims), 19, AT)
                    .len(),
                claims,
                "gate_template {gate_template:?}: 16 and 4 do not fit in 19, 4 and 4 do"
            );
        }
    }

    #[test]
    fn a_project_is_found_for_a_run_whatever_the_case_or_form_of_its_repo() {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions, WorkspaceRole};
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{Project, SharedSettings};
        for repo in ["https://github.com/RawPHP/Softfac.git", "RawPHP/Softfac"] {
            let project = ProjectId(uuid::Uuid::from_u128(7));
            let mut settings = SharedSettings::default();
            settings.projects.push(Project {
                id: project,
                name: "softfac".into(),
                repo: repo.into(),
            });
            settings.project_host.insert(
                project,
                ProjectHost {
                    on: true,
                    paused: false,
                    login: "tom".into(),
                    options: HostOptions::Vims(VimsOptions {
                        template: "widgets".into(),
                        gate_template: String::new(),
                    }),
                },
            );
            assert_eq!(
                super::template_of(&settings, "rawphp/softfac", WorkspaceRole::Build).as_deref(),
                Some("widgets"),
                "{repo}"
            );
        }
    }

    #[test]
    fn the_settled_keys_kept_are_only_those_the_records_still_hold() {
        let (_dir, coordinator) = alone();
        let create = format!("foundry:{RUN}:build:create:1");
        coordinator.room(claim());
        coordinator.grant_room(&[record(json!({ "create": 1 }))], None, 8, AT);
        assert!(
            coordinator
                .grants
                .lock()
                .unwrap()
                .known_settled()
                .contains(&create)
        );
        coordinator.grant_room(&[], None, 8, AT + Duration::from_secs(10));
        assert!(
            coordinator
                .grants
                .lock()
                .unwrap()
                .known_settled()
                .is_empty()
        );
    }

    #[test]
    fn a_coordinator_that_stops_acting_drops_its_asks_and_grants() {
        let (_dir, coordinator) = alone();
        coordinator.room(wake());
        coordinator.grant_room(&[], None, 8, AT);
        assert!(coordinator.room(wake()).granted);
        coordinator.drop_room();
        assert!(!coordinator.room(wake()).granted);
        assert!(
            coordinator
                .grant_room(&[], None, 8, AT + Duration::from_secs(10))
                .len()
                == 1,
            "asked again, it is granted once"
        );
        assert!(coordinator.room(wake()).granted);
    }

    mod idle_book {
        use std::sync::Arc;
        use std::time::Duration;

        use crate::factory::vims::Vims;
        use crate::factory::vims::admission::{ASK_KEPT, AskKind, RoomAsk};
        use crate::factory::vims::fake::FakeVims;

        use super::super::tests::alone;
        use super::{AT, claim, granted_keys, listing, lists};

        #[test]
        fn a_claim_asked_after_an_idle_pass_is_granted_in_the_next_pass_with_room() {
            let (_dir, coordinator) = alone();
            let fake = Arc::new(FakeVims::new());
            let vims: Arc<dyn Vims> = fake.clone();
            coordinator.room(claim());
            listing(&fake, "paused", "AUTO_SLEEP");
            assert_eq!(
                granted_keys(coordinator.grant_room(&[], Some(&*vims), 8, AT - ASK_KEPT)),
                ["claim"]
            );
            listing(&fake, "paused", "AUTO_SLEEP");
            assert!(coordinator.grant_room(&[], Some(&*vims), 8, AT).is_empty());
            assert!(
                crate::lock::lock(&coordinator.grants).idle(),
                "the pass at AT let the unread grant go"
            );
            let listed = lists(&fake);
            assert!(
                coordinator
                    .grant_room(&[], Some(&*vims), 8, AT + Duration::from_secs(200))
                    .is_empty()
            );
            assert_eq!(lists(&fake), listed, "an idle book lists nothing");
            let next = RoomAsk {
                key: "claim:2".into(),
                kind: AskKind::Claim,
                vcpu: 4,
            };
            assert!(!coordinator.room(next).granted);
            listing(&fake, "paused", "AUTO_SLEEP");
            assert_eq!(
                granted_keys(coordinator.grant_room(
                    &[],
                    Some(&*vims),
                    8,
                    AT + Duration::from_secs(210)
                )),
                ["claim:2"],
                "the ask is kept from the pass after the idle one"
            );
        }
    }
}

#[cfg(test)]
mod manual_workspaces_count {
    use std::sync::Arc;
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, FactoryRecord, ManualWorkspace, Power};
    use foundry_proto::ids::{ProjectId, WorkspaceId};

    use super::tests::alone;
    use super::*;
    use crate::factory::vims::admission::{AskKind, RoomAsk};
    use crate::factory::vims::fake::{FakeVims, Reply, real};
    use crate::factory::vims::relay::keys::{WorkspaceStep, workspace_key};

    const AT: Duration = Duration::from_secs(1_000);

    fn workspace(n: u128) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(n))
    }

    fn manual(n: u128, vims_id: Option<&str>) -> ManualWorkspace {
        ManualWorkspace {
            workspace: workspace(n),
            owner: MachineId(uuid::Uuid::nil()),
            vims_id: vims_id.map(str::to_owned),
            name: "fix".into(),
            project: ProjectId(uuid::Uuid::from_u128(5)),
            branch: "fix".into(),
            source: "golden:abc".into(),
            vcpu: Some(4),
            power: Power::Unknown,
            created: None,
            setup_failed: false,
            removal_asked: false,
            removed: false,
        }
    }

    fn write(coordinator: &Coordinator, held: ManualWorkspace) {
        let me = coordinator.me;
        let mut store = lock(&coordinator.store);
        let version = store.own_next_factory_version().unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: me,
                    version,
                    body: FactoryBody::ManualWorkspace(ManualWorkspace { owner: me, ..held }),
                },
                me,
            )
            .unwrap();
    }

    fn ask() -> RoomAsk {
        RoomAsk {
            key: workspace_key(workspace(9), &WorkspaceStep::Create, 1),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        }
    }

    fn granted(held: Option<ManualWorkspace>, state: &str, reason: &str) -> bool {
        let (_dir, coordinator) = alone();
        if let Some(held) = held {
            write(&coordinator, held);
        }
        let fake = Arc::new(FakeVims::new());
        fake.on(
            "ls",
            Reply::ok(real::list(&[("wsp_1", "w", state, reason)])),
        );
        let vims: Arc<dyn Vims> = fake;
        coordinator.room(ask());
        coordinator
            .grant_room(&[], Some(&*vims), 4, AT)
            .iter()
            .any(|grant| grant.key == ask().key)
    }

    #[test]
    fn a_running_manual_workspace_leaves_no_room_for_a_create_past_the_limit() {
        assert!(granted(None, "ready", "READY"));
        assert!(!granted(Some(manual(1, Some("wsp_1"))), "ready", "READY"));
    }

    #[test]
    fn an_asleep_manual_workspace_does_not_count() {
        assert!(granted(
            Some(manual(1, Some("wsp_1"))),
            "paused",
            "AUTO_SLEEP"
        ));
    }

    #[test]
    fn a_removed_manual_workspace_does_not_count() {
        let removed = ManualWorkspace {
            removed: true,
            ..manual(1, Some("wsp_1"))
        };
        assert!(granted(Some(removed), "ready", "READY"));
    }

    #[test]
    fn a_manual_workspace_missing_from_the_listing_counts_as_stopped() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, Some("wsp_gone")));
        let fake = Arc::new(FakeVims::new());
        fake.on(
            "ls",
            Reply::ok(real::list(&[("wsp_1", "w", "ready", "READY")])),
        );
        let vims: Arc<dyn Vims> = fake;
        coordinator.room(ask());
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 4, AT)
                .iter()
                .any(|grant| grant.key == ask().key)
        );
    }

    #[test]
    fn a_manual_create_vims_has_taken_but_the_record_has_no_id_for_counts_by_its_call() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = Arc::new(FakeVims::new());
        fake.on("ls", Reply::ok(real::list(&[])));
        for _ in 0..2 {
            fake.when(
                "operation list",
                &workspace_key(workspace(1), &WorkspaceStep::Create, 1),
                Reply::ok(r#"[{"id":"op_1","status":"running"}]"#),
            );
        }
        let vims: Arc<dyn Vims> = fake;
        coordinator.room(ask());
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(120))
                .is_empty()
        );
    }

    fn create_key(n: u128, attempt: u32) -> String {
        workspace_key(workspace(n), &WorkspaceStep::Create, attempt)
    }

    fn refused_op() -> Reply {
        Reply::ok(r#"[{"id":"op_r","status":"refused"}]"#)
    }

    fn running_op() -> Reply {
        Reply::ok(r#"[{"id":"op_2","status":"running"}]"#)
    }

    fn fake_with_listing() -> Arc<FakeVims> {
        let fake = Arc::new(FakeVims::new());
        fake.on("ls", Reply::ok(real::list(&[])));
        fake
    }

    fn passes(coordinator: &Coordinator, fake: &Arc<FakeVims>, at: Duration) -> bool {
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(ask());
        coordinator
            .grant_room(&[], Some(&*vims), 4, at)
            .iter()
            .any(|grant| grant.key == ask().key)
    }

    #[test]
    fn a_refused_first_attempt_and_a_running_second_still_block_an_ask_at_the_limit() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), refused_op());
        fake.when("operation list", &create_key(1, 2), running_op());
        fake.when("operation list", &create_key(1, 2), running_op());
        assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    }

    #[test]
    fn a_refused_attempt_with_nothing_after_it_pins_no_room() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), refused_op());
        assert!(passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    }

    #[test]
    fn a_running_manual_workspace_a_peer_owns_counts() {
        let (_dir, coordinator) = alone();
        let peer = MachineId(uuid::Uuid::from_u128(77));
        let held = ManualWorkspace {
            owner: peer,
            ..manual(1, Some("wsp_1"))
        };
        lock(&coordinator.store)
            .apply_factory(
                &FactoryRecord {
                    owner: peer,
                    version: 1,
                    body: FactoryBody::ManualWorkspace(held),
                },
                peer,
            )
            .unwrap();
        let fake = Arc::new(FakeVims::new());
        fake.on(
            "ls",
            Reply::ok(real::list(&[("wsp_1", "w", "ready", "READY")])),
        );
        assert!(!passes(&coordinator, &fake, AT));
    }

    #[test]
    fn a_record_with_no_id_whose_create_succeeded_still_counts() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when(
            "operation list",
            &create_key(1, 1),
            Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
        );
        fake.when(
            "operation list",
            &create_key(1, 1),
            Reply::ok(r#"[{"id":"op_1","status":"succeeded"}]"#),
        );
        assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    }

    #[test]
    fn a_granted_second_attempt_stays_counted_when_the_first_attempts_listing_is_empty() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(RoomAsk {
            key: create_key(1, 2),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        });
        coordinator.grant_room(&[], Some(&*vims), 4, AT);
        coordinator.room(ask());
        let later = AT + Duration::from_secs(120);
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 4, later)
                .iter()
                .all(|grant| grant.key != ask().key)
        );
    }

    #[test]
    fn a_refused_attempt_listed_beside_a_workspace_entry_with_nothing_after_it_pins_no_room() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when(
            "operation list",
            &create_key(1, 1),
            Reply::ok(r#"[{"id":"op_r","status":"refused"},{"id":"wsp_1","status":"ready"}]"#),
        );
        assert!(passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    }

    fn list_calls(fake: &FakeVims, key: &str) -> usize {
        fake.calls()
            .iter()
            .filter(|call| {
                call.command() == "operation list" && call.argv().contains(&key.to_owned())
            })
            .count()
    }

    #[test]
    fn a_read_grant_for_the_second_attempt_past_the_lapse_still_blocks_an_ask() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
        fake.when("operation list", &create_key(1, 2), running_op());
        let vims: Arc<dyn Vims> = fake.clone();
        let second = RoomAsk {
            key: create_key(1, 2),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        };
        coordinator.room(second.clone());
        assert!(!coordinator.grant_room(&[], Some(&*vims), 4, AT).is_empty());
        assert!(coordinator.room(second).granted);
        let later = AT + Duration::from_secs(120);
        fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
        fake.when("operation list", &create_key(1, 2), running_op());
        coordinator.room(ask());
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 4, later)
                .iter()
                .all(|grant| grant.key != ask().key)
        );
    }

    #[test]
    fn attempts_found_refused_are_not_listed_again_on_the_next_pass() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        for attempt in 1..=3 {
            fake.when("operation list", &create_key(1, attempt), refused_op());
        }
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(ask());
        coordinator.grant_room(&[], Some(&*vims), 4, AT);
        fake.on("ls", Reply::ok(real::list(&[])));
        coordinator.room(RoomAsk {
            key: create_key(9, 1),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        });
        coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(5));
        for attempt in 1..=3 {
            assert_eq!(list_calls(&fake, &create_key(1, attempt)), 1, "{attempt}");
        }
    }

    #[test]
    fn a_live_attempt_stops_the_probe() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), refused_op());
        fake.when("operation list", &create_key(1, 2), running_op());
        fake.when("operation list", &create_key(1, 2), running_op());
        assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
        assert_eq!(list_calls(&fake, &create_key(1, 3)), 0);
    }

    #[test]
    fn a_record_whose_create_lookup_errors_still_counts() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        for _ in 0..3 {
            fake.when(
                "operation list",
                &create_key(1, 1),
                Reply::exit(1, "", "boom"),
            );
        }
        assert!(!passes(&coordinator, &fake, AT + Duration::from_secs(120)));
    }

    fn listed_keys(fake: &FakeVims) -> std::collections::HashSet<String> {
        fake.calls()
            .iter()
            .filter(|call| call.command() == "operation list")
            .flat_map(|call| call.argv())
            .filter(|arg| arg.starts_with("foundry:"))
            .collect()
    }

    fn create_ask(n: u128, attempt: u32) -> RoomAsk {
        RoomAsk {
            key: create_key(n, attempt),
            kind: AskKind::ManualCreate,
            vcpu: 4,
        }
    }

    #[test]
    fn a_second_attempt_handed_over_from_a_standing_grant_stays_counted_past_the_lapse() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        for _ in 0..2 {
            fake.when("operation list", &create_key(1, 1), Reply::ok("[]"));
        }
        fake.when("operation list", &create_key(1, 2), running_op());
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(create_ask(1, 1));
        coordinator.grant_room(&[], Some(&*vims), 4, AT);
        assert!(coordinator.room(create_ask(1, 2)).granted);
        coordinator.room(ask());
        let later = AT + Duration::from_secs(120);
        assert!(
            coordinator
                .grant_room(&[], Some(&*vims), 4, later)
                .iter()
                .all(|grant| grant.key != ask().key)
        );
    }

    #[test]
    fn a_cold_coordinator_with_a_held_ask_at_a_high_attempt_probes_at_most_the_cap() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        for attempt in 1..200 {
            fake.when("operation list", &create_key(1, attempt), refused_op());
        }
        for _ in 0..2 {
            fake.when("operation list", &create_key(1, 200), running_op());
        }
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(create_ask(1, 200));
        coordinator.room(ask());
        let granted = coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(120));
        assert!(listed_keys(&fake).len() <= MOST_PROBES as usize);
        assert!(granted.iter().all(|grant| grant.key != ask().key));
    }

    #[test]
    fn forty_refused_attempts_are_probed_over_several_passes_within_the_cap_each() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        for attempt in 1..=40 {
            fake.when("operation list", &create_key(1, attempt), refused_op());
        }
        let vims: Arc<dyn Vims> = fake.clone();
        let mut seen = 0;
        for pass in 0..8 {
            fake.on("ls", Reply::ok(real::list(&[])));
            coordinator.room(ask());
            coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(pass * 5));
            let now = listed_keys(&fake).len();
            assert!(
                now - seen <= MOST_PROBES as usize,
                "pass {pass}: {}",
                now - seen
            );
            seen = now;
        }
        assert!(seen >= 40);
    }

    #[test]
    fn granted_attempts_below_the_probe_start_are_dropped() {
        let (_dir, coordinator) = alone();
        write(&coordinator, manual(1, None));
        let fake = fake_with_listing();
        fake.when("operation list", &create_key(1, 1), refused_op());
        fake.when("operation list", &create_key(1, 2), refused_op());
        fake.when("operation list", &create_key(1, 3), running_op());
        fake.when("operation list", &create_key(1, 3), running_op());
        let vims: Arc<dyn Vims> = fake.clone();
        coordinator.room(create_ask(1, 1));
        coordinator.room(create_ask(1, 2));
        coordinator.room(create_ask(1, 3));
        coordinator.grant_room(&[], Some(&*vims), 4, AT);
        coordinator.room(ask());
        coordinator.grant_room(&[], Some(&*vims), 4, AT + Duration::from_secs(5));
        let memory = lock(&coordinator.creates);
        let first = memory.first[&workspace(1)];
        assert!(first >= 3);
        assert!(
            memory
                .granted
                .get(&workspace(1))
                .into_iter()
                .flatten()
                .all(|a| *a >= first)
        );
    }
}

#[cfg(test)]
mod schedule_fires {
    use foundry_proto::ids::MachineId;

    use super::*;

    #[test]
    fn an_unanswered_edit_is_unanswered_and_keeps_its_text() {
        let error = CoordinatorError::NoAnswer {
            acting: MachineId::random(),
        };
        let text = error.to_string();
        let not_fired = NotFired::from(error);
        assert!(
            matches!(&not_fired, NotFired::Unanswered(_)),
            "{not_fired:?}"
        );
        assert_eq!(not_fired.to_string(), text);
    }

    #[test]
    fn every_other_error_is_refused_and_keeps_its_text() {
        let errors = [
            CoordinatorError::Conflict {
                reason: "no".into(),
                field: None,
                runs: Vec::new(),
            },
            CoordinatorError::NotLinked(MachineId::random()),
        ];
        for error in errors {
            let text = error.to_string();
            let not_fired = NotFired::from(error);
            assert!(matches!(&not_fired, NotFired::Refused(_)), "{not_fired:?}");
            assert_eq!(not_fired.to_string(), text);
        }
    }
}

#[cfg(test)]
mod accounts_orders {
    use foundry_proto::ids::MachineId;

    use super::*;

    fn every_error() -> Vec<(CoordinatorError, &'static str)> {
        let unwritable = serde_json::from_str::<u8>("x").unwrap_err();
        let store = StoreError::Json(serde_json::from_str::<u8>("y").unwrap_err());
        vec![
            (CoordinatorError::NotLinked(MachineId::random()), "passing"),
            (
                CoordinatorError::NoAnswer {
                    acting: MachineId::random(),
                },
                "passing",
            ),
            (
                CoordinatorError::Unsettled {
                    from: MachineId::random(),
                    acting: MachineId::random(),
                },
                "passing",
            ),
            (CoordinatorError::Store(store), "passing"),
            (
                CoordinatorError::Older {
                    acting: MachineId::random(),
                    speaks: 3,
                },
                "older",
            ),
            (
                CoordinatorError::Refused {
                    reason: "no".into(),
                    field: None,
                },
                "refused",
            ),
            (
                CoordinatorError::Conflict {
                    reason: "no".into(),
                    field: None,
                    runs: Vec::new(),
                },
                "refused",
            ),
            (CoordinatorError::Unwritable(unwritable), "refused"),
        ]
    }

    #[test]
    fn each_error_is_sorted_as_the_order_keeper_treats_it_and_keeps_its_text() {
        for (error, class) in every_error() {
            let text = error.to_string();
            let not_ordered = NotOrdered::from(error);
            let sorted = match &not_ordered {
                NotOrdered::Passing(_) => "passing",
                NotOrdered::Older(_) => "older",
                NotOrdered::Refused(_) => "refused",
            };
            assert_eq!(sorted, class, "{text}");
            assert_eq!(not_ordered.to_string(), text);
        }
    }
}

#[cfg(test)]
mod lessons_edits {
    use foundry_proto::ids::MachineId;

    use super::*;

    fn conflict(reason: String) -> CoordinatorError {
        CoordinatorError::Conflict {
            reason,
            field: None,
            runs: Vec::new(),
        }
    }

    fn every_error() -> Vec<(CoordinatorError, &'static str)> {
        let unwritable = serde_json::from_str::<u8>("x").unwrap_err();
        let store = StoreError::Json(serde_json::from_str::<u8>("y").unwrap_err());
        vec![
            (
                CoordinatorError::NoAnswer {
                    acting: MachineId::random(),
                },
                "again",
            ),
            (CoordinatorError::NotLinked(MachineId::random()), "again"),
            (
                CoordinatorError::Refused {
                    reason: "no".into(),
                    field: None,
                },
                "again",
            ),
            (conflict("the skill is not held".into()), "refused"),
            (
                CoordinatorError::Older {
                    acting: MachineId::random(),
                    speaks: 3,
                },
                "refused",
            ),
            (CoordinatorError::Unwritable(unwritable), "failed"),
            (
                CoordinatorError::Unsettled {
                    from: MachineId::random(),
                    acting: MachineId::random(),
                },
                "failed",
            ),
            (CoordinatorError::Store(store), "failed"),
        ]
    }

    #[test]
    fn each_error_is_sorted_as_the_lessons_queue_treats_it_and_keeps_its_text() {
        for (error, class) in every_error() {
            let text = error.to_string();
            let not_added = NotAdded::from(error);
            let sorted = match &not_added {
                NotAdded::Again(_) => "again",
                NotAdded::Refused(_) => "refused",
                NotAdded::Failed(_) => "failed",
            };
            assert_eq!(sorted, class, "{text}");
            assert_eq!(not_added.to_string(), text);
        }
    }

    #[test]
    fn the_rollout_refusal_in_the_words_an_older_build_sends_is_waited_out() {
        let (acting, machine) = (MachineId::random(), MachineId::random());
        let older = LESSONS_SINCE - 1;
        for reason in [
            format!(
                "{acting} cannot add a lesson while machine {machine} speaks protocol {older}, \
                 below {LESSONS_SINCE}"
            ),
            format!(
                "{acting} cannot add a lesson while the protocol of machine {machine} is not known"
            ),
        ] {
            let sorted = NotAdded::from(conflict(reason.clone()));
            assert!(matches!(sorted, NotAdded::Again(_)), "{reason}");
        }
    }

    mod lessons_for_any_skill {
        use super::*;

        #[test]
        fn an_older_acting_coordinators_no_skill_refusal_is_waited_out() {
            let reason = format!(
                "{} holds no skill with that name to add a lesson to",
                MachineId::random()
            );
            let sorted = NotAdded::from(conflict(reason.clone()));
            assert!(matches!(sorted, NotAdded::Again(_)), "{reason}");
        }
    }
}
