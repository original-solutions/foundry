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
//! [`breaks`] judges the five edits of a scheduled task, reads the [`WallClock`] for a
//! create, a resume and a change of time, and rewrites each accepted create, pause, fired or
//! change edit to a [`Edit::CreateSchedule`] with the whole value, and [`merge()`] keeps the
//! later `fired` of two copies and never brings a removed schedule back.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{HostRun, IdentityKey, Power, Provider, UnendedRun};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, WorkspaceId};
use foundry_proto::messages::{
    ALLOWED_MACHINES_SINCE, AWAY_SINCE, BUILDER_SINCE, COUNCIL_FIRST_SINCE, COUNCIL_GATE_SINCE,
    COUNCIL_MEMBERS_SINCE, DIRECTOR_RESPONSES_SINCE, DIRECTOR_SETTINGS_SINCE, POOL_SINCE,
    PROJECT_DEFAULTS_SINCE, PROJECT_LOGIN_SINCE, PROJECT_MODEL_SINCE, QUEUE_RECORD_SINCE,
    RE_ADDS_SINCE, RELAY_TURNS_SINCE, SCHEDULE_CHANGES_SINCE, SCHEDULE_EFFORT_SINCE,
};
#[cfg(test)]
use foundry_proto::messages::{LESSONS_SINCE, MIN_PROTOCOL, OVERFLOW_SINCE};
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
    ANTIGRAVITY_ACCOUNT_IS_ONE_MACHINES, ANTIGRAVITY_HAS_NO_ACCOUNTS, GROK_ACCOUNT_IS_ONE_MACHINES,
    agent_name, codex_behind, council_first_wait, fill_unnamed, responses_wait,
};
use futures::future::BoxFuture;

mod edit_rules;
mod merge;

use edit_rules::{
    Held, LESSON_ROLLOUT, breaks, changes_builder, changes_council_extras, changes_defaults,
    changes_director, changes_machines, changes_merge_queue, changes_model, changes_pool,
    changes_project_gate, changes_project_login, changes_responses, changes_schedule,
    changes_schedule_effort, changes_schedule_limit, codex_listing_refusal, held_back_for_builder,
    held_back_for_codex, held_back_for_council_first, held_back_for_council_gate,
    held_back_for_council_members, held_back_for_defaults, held_back_for_director,
    held_back_for_machines, held_back_for_merge_queue, held_back_for_model, held_back_for_pool,
    held_back_for_project_login, held_back_for_relay, held_back_for_responses,
    held_back_for_schedule_change, held_back_for_schedule_effort, held_back_for_schedule_limit,
    held_pool, keep_defaults, keep_schedule_effort, keep_unnamed, passed_on_refusal_of,
    relay_refusal, template_of, turns_council_first, turns_relay_on, turns_the_council_on,
    unseeded_refusal,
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
        Family::ReviewGate => "a review gate setting",
        Family::DetailedSessions => "a detailed sessions setting",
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
        | Family::FleetLimits
        | Family::ReviewGate
        | Family::DetailedSessions => "a",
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
    pub(crate) fn me(&self) -> MachineId {
        self.me
    }

    pub(crate) fn built_in_review_refused(&self, held: &SharedSettings) -> Option<String> {
        if held.review_gate.built_in {
            return None;
        }
        let mut protocols = lock(&self.speaks).clone();
        protocols.extend(self.peers.protocols());
        edit_rules::built_in_review_behind(held, self.me, &protocols)
    }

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
            || held_back_for_builder(edit, speaks, held)
            || held_back_for_council_gate(edit, speaks, held)
            || held_back_for_council_members(edit, speaks, held)
            || held_back_for_defaults(edit, speaks, held)
            || held_back_for_merge_queue(edit, speaks, held)
            || held_back_for_responses(edit, speaks, held)
            || held_back_for_council_first(edit, speaks, held)
            || held_back_for_schedule_change(edit, speaks)
            || held_back_for_schedule_effort(edit, speaks, held)
            || held_back_for_schedule_limit(edit, speaks)
            || held_back_for_project_login(edit, speaks, held)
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
        let needs = if changes_builder(edit, held) {
            needs.max(BUILDER_SINCE)
        } else {
            needs
        };
        let needs = if changes_council_extras(edit, held) || changes_project_gate(edit, held) {
            needs.max(COUNCIL_MEMBERS_SINCE)
        } else {
            needs
        };
        let needs = if turns_the_council_on(edit, held) {
            needs.max(COUNCIL_GATE_SINCE)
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
        let needs = if changes_responses(edit, held) {
            needs.max(DIRECTOR_RESPONSES_SINCE)
        } else {
            needs
        };
        let needs = if turns_council_first(edit, held) {
            needs.max(COUNCIL_FIRST_SINCE)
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
        let needs = if changes_project_login(edit, held) {
            needs.max(PROJECT_LOGIN_SINCE)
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
    /// This machine, which [`SharedSettings::behind`] skips: a turn-on does not wait on its
    /// protocol.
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
mod tests;

#[cfg(test)]
#[path = "coordinator/tests/grants.rs"]
mod grants;

#[cfg(test)]
#[path = "coordinator/tests/manual_workspaces_count.rs"]
mod manual_workspaces_count;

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
