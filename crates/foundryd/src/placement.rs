//! Picks a machine for a workspace, or gives the reasons none fits, and holds the requests that
//! wait for one.
//!
//! [`place`] is pure. Among the online machines under every limit they have, it picks the one
//! with the lowest load per core, fewer sessions breaking a tie. A machine with no limits in
//! the shared settings has none to be over. When none qualifies it gives one [`Reason`] per
//! machine, such as `trilogy-mac: load 1.8 over limit 1.0` or `old-mini: offline`.
//!
//! A create with `"machine": "choose"` that finds no machine waits in this
//! machine's [`Queue`]. The queue is in memory and not synced, so only this machine's UI lists
//! it, and a daemon that stops drops and logs each request. [`run`] tries the waiting requests
//! again every [`RETRY_EVERY`], so a request is placed within a second of a sample that shows a
//! machine qualifies. A placed request is made the way the UI makes one: the create on the
//! picked machine, carried there when it is another, then one session with the request's model
//! and first prompt. Machines are picked for the waiting requests one at a time, in the order
//! they came, against one read of the samples per try, so a sample that lands mid-try never
//! places a later request ahead of one that still waits; each create and session start then runs
//! as a task of its own, so a machine slow to answer one request holds back no other.
//!
//! A create sent to a machine counts as one more session on it, in every pick, until the
//! second sample newer than the version held once the create was kept (the first may have been
//! written before its session started), so its limits hold before its samples catch up. A
//! create that failed, or whose request went away mid-create, counts for nothing. A machine
//! that cannot take the call (offline, older, its link down) is passed over until its next
//! sample, with that reason, and the next roomiest is tried; a call that may have run there is
//! never sent anywhere else.
//!
//! A placement whose create or session start fails stays listed with its error and is not tried
//! again; cancelling it dismisses it. A request held longer than [`WAITING_ALERT_AFTER`], waiting
//! or failed, raises a "placement waiting" attention item, through this queue's [`Source`]. The
//! item clears once the request is placed or cancelled.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::away::{ScheduleEvent, TrailEvent};
use foundry_proto::factory::MachineHeld;
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::SCHEDULED_STARTS_SINCE;
use foundry_proto::record::{AnyRecord, MachineSample, Origin, Record};
use foundry_proto::settings::{Limits, OnLimit, SharedSettings};
use foundry_proto::units::EpochMs;
use futures::future::BoxFuture;
use serde::Serialize;
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior};
use uuid::Uuid;

use crate::lock::lock;
use crate::machine::{self, Over, over_limits};
use crate::raise::{Fleet, Item, Kind, Source};
use crate::store::{Store, StoreError};
use crate::sync::call::CallError;
use crate::sync::on_store;

/// How often the waiting requests are tried again. A machine samples every 5 seconds, so a
/// request is placed within 6 seconds of a machine qualifying.
pub const RETRY_EVERY: Duration = Duration::from_secs(1);

/// How long a request waits before it raises a "placement waiting" item.
pub const WAITING_ALERT_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Refusal {
    pub error: Option<String>,
    pub reason: Option<String>,
    pub field: Option<String>,
}

pub(crate) enum Created {
    Made(WorkspaceId),
    Unread,
    Refused(Refusal),
}

pub(crate) type Started = Result<(), Refusal>;

pub(crate) trait Makes: Send + Sync {
    fn store(&self) -> &Arc<Mutex<Store>>;
    fn online(&self) -> BTreeSet<MachineId>;
    fn create_on<'a>(
        &'a self,
        machine: MachineId,
        project: ProjectId,
        base: &'a str,
        name: &'a str,
        scheduled: bool,
    ) -> BoxFuture<'a, Result<Created, CallError>>;
    fn start_on<'a>(
        &'a self,
        machine: MachineId,
        workspace: WorkspaceId,
        model: &'a str,
        prompt: Option<&'a str>,
        effort: Option<&'a str>,
        scheduling: Scheduling,
    ) -> BoxFuture<'a, Result<Started, CallError>>;
    fn protocols(&self) -> BTreeMap<MachineId, u16>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Scheduling {
    pub origin: Option<Origin>,
    pub limit_minutes: Option<u32>,
    pub on_limit: Option<OnLimit>,
}

/// Why one machine was not picked.
#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub machine: MachineId,
    pub why: Why,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    Offline,
    Paused,
    /// Every limit its newest sample is at or over, in the order sessions, load, disk.
    Over(Vec<Over>),
    NoSkill(String),
    Compiles(u32),
}

pub const COMPILE_WAIT_SKIPS_AFTER_SECS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Fresh,
    Other,
}

impl Reason {
    /// The reason as the UI shows it, such as `vps: sessions 4 at limit 4, load 1.5 over limit
    /// 1.0`.
    pub fn text(&self, name: &str) -> String {
        format!("{name}: {}", self.what(name))
    }

    /// The reason without the machine's name in front.
    fn what(&self, name: &str) -> String {
        match &self.why {
            Why::Offline => "offline".to_owned(),
            Why::Paused => "paused".to_owned(),
            Why::Over(_) => self.over(name).join(", "),
            Why::NoSkill(skill) => format!("no {skill} skill"),
            Why::Compiles(1) => "1 compile waits for memory".to_owned(),
            Why::Compiles(compiles) => format!("{compiles} compiles wait for memory"),
        }
    }

    fn over(&self, name: &str) -> Vec<String> {
        let Why::Over(over) = &self.why else {
            return Vec::new();
        };
        let named = format!("{name}: ");
        over.iter()
            .map(|over| {
                let reason = machine::Reason {
                    machine: self.machine,
                    over: over.clone(),
                };
                let text = reason.text(name);
                text.strip_prefix(&named)
                    .map_or(text.clone(), str::to_owned)
            })
            .collect()
    }
}

pub fn named_skill<'a>(
    prompt: &'a str,
    helds: &BTreeMap<MachineId, MachineHeld>,
) -> Option<&'a str> {
    let rest = prompt.strip_prefix('/')?;
    let end = rest
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    let (name, after) = rest.split_at(end);
    let ends = after.chars().next().is_none_or(char::is_whitespace);
    (!name.is_empty() && ends && helds.values().any(|held| holds(held, name))).then_some(name)
}

fn holds(held: &MachineHeld, skill: &str) -> bool {
    held.hub
        .iter()
        .flatten()
        .any(|hub_skill| hub_skill.name == skill)
}

#[derive(Clone, Copy, Debug)]
pub struct Skill<'a> {
    pub name: &'a str,
    pub hubs: &'a BTreeMap<MachineId, MachineHeld>,
}

fn passed_over(
    sample: &Record<MachineSample>,
    limits: &BTreeMap<MachineId, Limits>,
    online: &BTreeSet<MachineId>,
    paused: &BTreeSet<MachineId>,
    skill: Option<Skill<'_>>,
    work: Work,
) -> Option<Why> {
    if !online.contains(&sample.owner) {
        return Some(Why::Offline);
    }
    if paused.contains(&sample.owner) {
        return Some(Why::Paused);
    }
    if let Some(skill) = skill
        && !skill
            .hubs
            .get(&sample.owner)
            .is_some_and(|held| holds(held, skill.name))
    {
        return Some(Why::NoSkill(skill.name.to_owned()));
    }
    let over: Vec<Over> = limits
        .get(&sample.owner)
        .map(|limits| over_limits(sample, limits))
        .unwrap_or_default()
        .into_iter()
        .map(|reason| reason.over)
        .collect();
    if !over.is_empty() {
        return Some(Why::Over(over));
    }
    let waits = sample.body.longest_wait_secs >= COMPILE_WAIT_SKIPS_AFTER_SECS;
    (work == Work::Fresh && waits).then_some(Why::Compiles(sample.body.compiles_waiting))
}

pub(crate) fn why_not(
    store: &Store,
    settings: &SharedSettings,
    online: &BTreeSet<MachineId>,
    machine: MachineId,
) -> Result<Option<String>, StoreError> {
    let newest = store
        .machine_sample(machine)?
        .filter(|sample| !sample.deleted);
    let why = match newest {
        Some(sample) => passed_over(
            &sample,
            &settings.limits_in_effect(),
            online,
            &settings.paused,
            None,
            Work::Other,
        ),
        None if !online.contains(&machine) => Some(Why::Offline),
        None if settings.paused.contains(&machine) => Some(Why::Paused),
        None => None,
    };
    Ok(why.map(|why| Reason { machine, why }.text(&settings.machine_name(machine))))
}

/// The machine a new workspace goes to: among the machines `samples` come from that are
/// `online` and under every limit `limits` gives them, the one with the lowest load per core,
/// then the fewest sessions. When none qualifies, one [`Reason`] per machine, in the order of
/// `samples`.
pub fn place(
    samples: &[Record<MachineSample>],
    limits: &BTreeMap<MachineId, Limits>,
    online: &BTreeSet<MachineId>,
    paused: &BTreeSet<MachineId>,
    skill: Option<Skill<'_>>,
    work: Work,
) -> Result<MachineId, Vec<Reason>> {
    let mut reasons = Vec::new();
    let mut best: Option<&Record<MachineSample>> = None;
    for sample in samples {
        match passed_over(sample, limits, online, paused, skill, work) {
            Some(why) => reasons.push(Reason {
                machine: sample.owner,
                why,
            }),
            None if best.is_none_or(|best| roomier(sample, best)) => best = Some(sample),
            None => {}
        }
    }
    best.map(|best| best.owner).ok_or(reasons)
}

/// Whether `a` has more headroom than `b`: less load per core, then fewer sessions, then the
/// lower id, so the pick never depends on the order of the samples.
fn roomier(a: &Record<MachineSample>, b: &Record<MachineSample>) -> bool {
    a.body
        .load_per_core
        .total_cmp(&b.body.load_per_core)
        .then(a.body.sessions.cmp(&b.body.sessions))
        .then(a.owner.cmp(&b.owner))
        .is_lt()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Room {
    Pick,
    Room,
    Full { over: Vec<String> },
    Offline,
    Paused,
    Unknown,
}

#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "PlacementPreview"))]
pub struct Preview {
    pub pick: Option<MachineId>,
    pub room: BTreeMap<MachineId, Room>,
    pub reasons: Vec<String>,
}

fn preview(me: MachineId, view: &View) -> Preview {
    let limits = &view.settings.limits_in_effect();
    let paused = &view.settings.paused;
    let pick = place(
        &view.samples,
        limits,
        &view.online,
        paused,
        None,
        Work::Other,
    )
    .ok();
    let mut room: BTreeMap<MachineId, Room> = view
        .settings
        .machines
        .iter()
        .map(|m| (m.id, Room::Unknown))
        .chain([(me, Room::Unknown)])
        .collect();
    let mut reasons = Vec::new();
    for sample in &view.samples {
        let machine = sample.owner;
        let shown = match passed_over(sample, limits, &view.online, paused, None, Work::Other) {
            _ if pick == Some(machine) => Room::Pick,
            None => Room::Room,
            Some(why) => {
                let reason = Reason { machine, why };
                let name = view.settings.machine_name(machine);
                reasons.push(reason.text(&name));
                match reason.why {
                    Why::Offline => Room::Offline,
                    Why::Paused => Room::Paused,
                    Why::Over(_) => Room::Full {
                        over: reason.over(&name),
                    },
                    Why::NoSkill(_) | Why::Compiles(_) => Room::Full {
                        over: vec![reason.what(&name)],
                    },
                }
            }
        };
        room.insert(machine, shown);
    }
    Preview {
        pick,
        room,
        reasons,
    }
}

/// What a waiting request makes once it is placed.
#[derive(Clone, Debug)]
pub struct Want {
    pub project: ProjectId,
    pub base: String,
    pub name: String,
    /// The model of the one session started in it.
    pub model: String,
    /// That session's first prompt.
    pub prompt: Option<String>,
    pub effort: Option<String>,
    pub origin: Option<Origin>,
    pub limit_minutes: Option<u32>,
    pub on_limit: Option<OnLimit>,
}

impl Want {
    pub(crate) fn scheduling(&self) -> Scheduling {
        Scheduling {
            origin: self.origin,
            limit_minutes: self.limit_minutes,
            on_limit: self.on_limit,
        }
    }
}

/// How a placement went.
#[derive(Debug)]
pub enum Outcome {
    /// The workspace was made and its session started.
    Placed,
    /// No machine took it: the request waits again, with new reasons when there are any.
    Wait(Option<Vec<String>>),
    /// The create or the session start failed, saying why. The request stays listed with it,
    /// and is not tried again.
    Failed(String),
}

pub fn vims_reason(text: &str) -> String {
    format!("Vims: {text}")
}

/// Why a request cannot be cancelled.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// This machine holds no request with the id.
    Unknown,
    /// It is being placed now.
    Placing,
}

/// A request as `GET /api/placements` lists it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "Placement"))]
pub struct Listed {
    #[cfg_attr(test, ts(type = "string"))]
    pub id: Uuid,
    pub project: ProjectId,
    pub name: String,
    pub state: Phase,
    /// When it started waiting, in milliseconds since the epoch, for display only.
    pub waiting_since: u64,
    /// Why no machine took it, as of the last try.
    pub reasons: Vec<String>,
    /// Why its placement failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Waiting,
    Placing,
    Failed,
}

struct Request {
    id: Uuid,
    want: Want,
    started: Instant,
    since: u64,
    reasons: Vec<String>,
    phase: Phase,
    error: Option<String>,
    vims: bool,
}

/// The newest sample held from each machine, loaded a little at a time: each read takes in only
/// the records written since the read before it.
#[derive(Default)]
struct Samples {
    seen: BTreeMap<MachineId, u64>,
    newest: BTreeMap<MachineId, Record<MachineSample>>,
}

impl Samples {
    fn load(&mut self, store: &Store) -> Result<(), StoreError> {
        for (owner, version) in store.versions()? {
            let from = self.seen.get(&owner).copied().unwrap_or(0);
            if version <= from {
                continue;
            }
            match store.since(owner, from) {
                Ok(records) => {
                    for record in records {
                        if let AnyRecord::MachineSample(sample) = record {
                            if sample.deleted {
                                self.newest.remove(&owner);
                            } else {
                                self.newest.insert(owner, sample);
                            }
                        }
                    }
                }
                // A record this build cannot read, one a newer build wrote before a rollback,
                // is passed over with that owner's other records up to the newest held; the
                // owner's next sample is read as usual.
                Err(error @ StoreError::Json(_)) => {
                    tracing::warn!("placement: records of {owner} not read: {error}");
                }
                Err(error) => return Err(error),
            }
            self.seen.insert(owner, version);
        }
        Ok(())
    }
}

/// A machine passed over until a sample newer than `version` arrives, as it refused a call
/// before it was sent, for the reason `why`.
struct Bench {
    version: u64,
    why: String,
}

/// A create sent to `machine` whose session its samples do not count yet. Each pick counts it
/// as one more session on that machine, until the second sample newer than the version held
/// once it was kept: the first may have been written before its session started.
struct Pending {
    id: Uuid,
    machine: MachineId,
    /// The newest version of `machine` known not to count the session; `None` while the create
    /// is in flight.
    counted_after: Option<u64>,
    /// Whether one newer sample has been seen since it was kept.
    rearmed: bool,
}

type Pendings = Arc<Mutex<Vec<Pending>>>;

/// A create's claim on a session of the machine picked for it. Dropped without being kept (its
/// create failed, or the request that made it went away mid-create), it counts no more.
pub(crate) struct Reservation {
    pendings: Pendings,
    id: Uuid,
    kept: bool,
}

impl Reservation {
    /// Keeps counting the session until the second sample of its machine newer than `held`,
    /// the version held once it was made.
    pub(crate) fn keep_until(mut self, held: u64) {
        if let Some(p) = lock(&self.pendings).iter_mut().find(|p| p.id == self.id) {
            p.counted_after = Some(held);
        }
        self.kept = true;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.kept {
            lock(&self.pendings).retain(|p| p.id != self.id);
        }
    }
}

/// What a pick reads: each machine's newest sample, the settings and who is online.
struct View {
    samples: Vec<Record<MachineSample>>,
    settings: SharedSettings,
    online: BTreeSet<MachineId>,
    helds: BTreeMap<MachineId, MachineHeld>,
    protocols: BTreeMap<MachineId, u16>,
}

impl View {
    fn newest(&self, machine: MachineId) -> Option<&Record<MachineSample>> {
        self.samples.iter().find(|s| s.owner == machine)
    }
}

/// A machine picked for a create, before anything is sent to it.
pub(crate) struct Picked {
    machine: MachineId,
    /// The machine's name, for messages.
    name: String,
    /// The version of its newest sample at the pick, which a bench of it lasts past.
    version: u64,
    /// The session the create brings, counted against the machine from the pick on.
    pending: Reservation,
    prompt: Option<String>,
    scheduled: bool,
}

/// A create sent to the machine picked for it, and what that machine answered.
pub(crate) struct Sent<A> {
    pub machine: MachineId,
    /// The machine's name, for messages.
    pub name: String,
    pub answer: Result<A, CallError>,
    /// The session it brings, counted against the machine until
    /// [`settle`](Queue::settle) says whether it was made.
    pub pending: Reservation,
}

/// What a reason says of a machine that refused a call before it was sent, or `None` when the
/// call may have run there.
fn unreachable(refused: &CallError) -> Option<String> {
    match refused {
        CallError::Lost(_) | CallError::Unread(_) | CallError::Refused(_) => None,
        CallError::NotListed(_) => Some("not in the machine list".to_owned()),
        CallError::Offline(_) => Some("offline".to_owned()),
        CallError::Older(_) => Some("runs an older Foundry, which cannot take a create".to_owned()),
        CallError::Down(_) => Some("its link is down".to_owned()),
    }
}

/// This machine's requests waiting for a machine, in the order they came.
pub struct Queue {
    me: MachineId,
    requests: Mutex<Vec<Request>>,
    samples: Arc<Mutex<Samples>>,
    benched: Mutex<BTreeMap<MachineId, Bench>>,
    pending: Pendings,
}

impl Queue {
    pub fn new(me: MachineId) -> Self {
        Self {
            me,
            requests: Mutex::default(),
            samples: Arc::default(),
            benched: Mutex::default(),
            pending: Arc::default(),
        }
    }

    pub(crate) async fn create<'a, A: Send>(
        &self,
        api: &dyn Makes,
        prompt: Option<&str>,
        call: impl Fn(MachineId) -> BoxFuture<'a, Result<A, CallError>> + Send,
    ) -> Result<Result<Sent<A>, Vec<String>>, StoreError> {
        match self.choose(api, &BTreeSet::new(), prompt, false).await? {
            Ok(picked) => self.send(api, picked, call).await,
            Err(reasons) => Ok(Err(reasons)),
        }
    }

    /// The roomiest machine not in `tried`, with the create about to be sent there counted as
    /// a session on it, or the reasons no machine qualifies, as the UI shows them.
    async fn choose(
        &self,
        api: &dyn Makes,
        tried: &BTreeSet<MachineId>,
        prompt: Option<&str>,
        scheduled: bool,
    ) -> Result<Result<Picked, Vec<String>>, StoreError> {
        let view = self.view(api).await?;
        Ok(self.picked(&view, tried, prompt, scheduled))
    }

    /// The roomiest machine in `view` not in `tried`, as [`choose`](Self::choose) gives it.
    fn picked(
        &self,
        view: &View,
        tried: &BTreeSet<MachineId>,
        prompt: Option<&str>,
        scheduled: bool,
    ) -> Result<Picked, Vec<String>> {
        self.pick(view, tried, prompt, scheduled)
            .map(|(machine, pending)| Picked {
                machine,
                name: view.settings.machine_name(machine),
                version: view.newest(machine).map_or(0, |s| s.version),
                pending,
                prompt: prompt.map(str::to_owned),
                scheduled,
            })
    }

    async fn send<'a, A: Send>(
        &self,
        api: &dyn Makes,
        mut picked: Picked,
        call: impl Fn(MachineId) -> BoxFuture<'a, Result<A, CallError>> + Send,
    ) -> Result<Result<Sent<A>, Vec<String>>, StoreError> {
        // Each machine is tried once per create, even when a new sample takes it off the bench.
        let mut tried = BTreeSet::new();
        loop {
            let Picked {
                machine,
                name: called,
                version,
                pending,
                prompt,
                scheduled,
            } = picked;
            tried.insert(machine);
            let answer = call(machine).await;
            let Some(why) = answer.as_ref().err().and_then(unreachable) else {
                return Ok(Ok(Sent {
                    machine,
                    name: called,
                    answer,
                    pending,
                }));
            };
            drop(pending);
            lock(&self.benched).insert(machine, Bench { version, why });
            picked = match self
                .choose(api, &tried, prompt.as_deref(), scheduled)
                .await?
            {
                Ok(picked) => picked,
                Err(reasons) => return Ok(Err(reasons)),
            };
        }
    }

    /// Picks the roomiest machine not in `tried`, counting each create still pending on it as
    /// a session, and records the create about to be sent there as pending, under one lock so
    /// two picks at once never both take a machine's last session. Or gives the reasons none
    /// qualifies, each benched machine's last.
    fn pick(
        &self,
        view: &View,
        tried: &BTreeSet<MachineId>,
        prompt: Option<&str>,
        scheduled: bool,
    ) -> Result<(MachineId, Reservation), Vec<String>> {
        let mut benched = lock(&self.benched);
        benched.retain(|machine, bench| {
            view.newest(*machine)
                .is_some_and(|s| s.version <= bench.version)
        });
        let mut pending = lock(&self.pending);
        age(&mut pending, view);
        let older: Vec<MachineId> = view
            .samples
            .iter()
            .filter(|s| !benched.contains_key(&s.owner) && !tried.contains(&s.owner))
            .filter(|s| {
                scheduled
                    && view.online.contains(&s.owner)
                    && !takes_scheduled_starts(view, s.owner)
            })
            .map(|s| s.owner)
            .collect();
        let candidates: Vec<Record<MachineSample>> = view
            .samples
            .iter()
            .filter(|s| !benched.contains_key(&s.owner) && !tried.contains(&s.owner))
            .filter(|s| !older.contains(&s.owner))
            .map(|s| {
                let brought = pending.iter().filter(|p| p.machine == s.owner).count();
                let mut s = s.clone();
                s.body.sessions = s
                    .body
                    .sessions
                    .saturating_add(u32::try_from(brought).unwrap_or(u32::MAX));
                s
            })
            .collect();
        let skill = prompt
            .and_then(|prompt| named_skill(prompt, &view.helds))
            .map(|name| Skill {
                name,
                hubs: &view.helds,
            });
        let work = if scheduled { Work::Fresh } else { Work::Other };
        match place(
            &candidates,
            &view.settings.limits_in_effect(),
            &view.online,
            &view.settings.paused,
            skill,
            work,
        ) {
            Ok(machine) => {
                let id = Uuid::new_v4();
                pending.push(Pending {
                    id,
                    machine,
                    counted_after: None,
                    rearmed: false,
                });
                let reservation = Reservation {
                    pendings: Arc::clone(&self.pending),
                    id,
                    kept: false,
                };
                Ok((machine, reservation))
            }
            Err(reasons) => {
                let benched = benched.iter().map(|(machine, bench)| {
                    format!("{}: {}", view.settings.machine_name(*machine), bench.why)
                });
                let older = older.iter().map(|machine| {
                    format!(
                        "{}: runs an older Foundry, which cannot take a scheduled session",
                        view.settings.machine_name(*machine)
                    )
                });
                Err(reasons
                    .iter()
                    .map(|reason| reason.text(&view.settings.machine_name(reason.machine)))
                    .chain(older)
                    .chain(benched)
                    .collect())
            }
        }
    }

    /// Whether any create still counts as a session on its machine.
    fn counting(&self) -> bool {
        !lock(&self.pending).is_empty()
    }

    /// Reads the samples and lets each kept create see the newest of its machine's, so every
    /// sample is seen while creates count, not only those a pick happens to read.
    async fn watch(&self, api: &dyn Makes) -> Result<(), StoreError> {
        let view = self.view(api).await?;
        age(&mut lock(&self.pending), &view);
        Ok(())
    }

    /// Ends the create `pending` reserved on `machine`: when it `made` a session, or one is
    /// about to be started in it, the session counts until samples count it; otherwise it
    /// counts no more.
    pub(crate) async fn settle(
        &self,
        api: &dyn Makes,
        machine: MachineId,
        pending: Reservation,
        made: bool,
    ) {
        if !made {
            return;
        }
        let held = on_store(api.store(), |store| store.versions())
            .await
            .ok()
            .and_then(|versions| versions.get(&machine).copied())
            .unwrap_or(0);
        pending.keep_until(held);
    }

    /// What to warn of when a person names `machine` for a workspace: each limit its newest
    /// sample is at or over, or `None` when it is under every one.
    pub(crate) async fn warning(
        &self,
        api: &dyn Makes,
        machine: MachineId,
    ) -> Result<Option<String>, StoreError> {
        let view = self.view(api).await?;
        let over: Vec<Over> = match (
            view.samples.iter().find(|s| s.owner == machine),
            view.settings.limits_in_effect().get(&machine),
        ) {
            (Some(sample), Some(limits)) => over_limits(sample, limits)
                .into_iter()
                .map(|r| r.over)
                .collect(),
            _ => Vec::new(),
        };
        if over.is_empty() {
            return Ok(None);
        }
        let name = view.settings.machine_name(machine);
        let reason = Reason {
            machine,
            why: Why::Over(over),
        };
        Ok(Some(format!(
            "{name} is over its limits: {}",
            reason.what(&name)
        )))
    }

    /// Each listed machine's newest sample, in the list's order, and this machine's when it is
    /// not listed; only the records written since the last read are loaded.
    async fn view(&self, api: &dyn Makes) -> Result<View, StoreError> {
        let online = api.online();
        let samples = Arc::clone(&self.samples);
        let (mut newest, settings, mut helds) = on_store(api.store(), move |store| {
            let mut samples = lock(&samples);
            samples.load(store)?;
            Ok::<_, StoreError>((samples.newest.clone(), store.settings()?, store.helds()?))
        })
        .await?;
        let mut order: Vec<MachineId> = settings.machines.iter().map(|m| m.id).collect();
        if !order.contains(&self.me) {
            order.push(self.me);
        }
        let samples = order.iter().filter_map(|id| newest.remove(id)).collect();
        helds.retain(|id, _| order.contains(id));
        Ok(View {
            samples,
            settings,
            online,
            helds,
            protocols: api.protocols(),
        })
    }

    pub(crate) async fn preview_now(&self, api: &dyn Makes) -> Result<Preview, StoreError> {
        let view = self.view(api).await?;
        Ok(preview(self.me, &view))
    }

    /// Adds a request that no machine takes now, for the `reasons` given, and returns its id.
    pub fn wait(&self, want: Want, reasons: Vec<String>) -> Uuid {
        tracing::info!(
            "placement: {} waits for a machine: {}",
            want.name,
            reasons.join("; ")
        );
        self.push(want, reasons, false)
    }

    pub fn wait_on_vims(&self, want: Want, reason: &str) -> Uuid {
        tracing::info!("placement: {} waits on Vims: {reason}", want.name);
        self.push(want, vec![vims_reason(reason)], true)
    }

    pub fn fail_on_vims(&self, want: Want, error: String) -> Uuid {
        let id = self.push(want, Vec::new(), true);
        self.finish(id, Outcome::Failed(error));
        id
    }

    fn push(&self, want: Want, reasons: Vec<String>, vims: bool) -> Uuid {
        let id = Uuid::new_v4();
        let since = crate::wall::system_ms();
        lock(&self.requests).push(Request {
            id,
            want,
            started: Instant::now(),
            since,
            reasons,
            phase: Phase::Waiting,
            error: None,
            vims,
        });
        id
    }

    pub fn reword_vims(&self, id: Uuid, reason: &str) {
        if let Some(request) = lock(&self.requests)
            .iter_mut()
            .find(|r| r.id == id && r.vims)
        {
            request.reasons = vec![vims_reason(reason)];
        }
    }

    pub fn holds(&self, id: Uuid) -> bool {
        lock(&self.requests).iter().any(|r| r.id == id)
    }

    /// Every request held, in the order they came.
    pub fn list(&self) -> Vec<Listed> {
        lock(&self.requests)
            .iter()
            .map(|r| Listed {
                id: r.id,
                project: r.want.project,
                name: r.want.name.clone(),
                state: r.phase,
                waiting_since: r.since,
                reasons: r.reasons.clone(),
                error: r.error.clone(),
            })
            .collect()
    }

    /// Removes request `id` so it is never placed: one waiting, or one whose placement failed.
    pub fn cancel(&self, id: Uuid) -> Result<(), Refused> {
        let mut requests = lock(&self.requests);
        let Some(at) = requests.iter().position(|r| r.id == id) else {
            return Err(Refused::Unknown);
        };
        if requests[at].phase == Phase::Placing {
            return Err(Refused::Placing);
        }
        let request = requests.remove(at);
        tracing::info!(
            "placement: the request for {} is cancelled",
            request.want.name
        );
        Ok(())
    }

    /// Drops every request, logging each, as the daemon stops. Returns how many it dropped.
    pub fn drop_all(&self) -> usize {
        let dropped = std::mem::take(&mut *lock(&self.requests));
        for request in &dropped {
            let name = &request.want.name;
            if request.phase == Phase::Placing {
                tracing::warn!(
                    "placement: the daemon stops while {name} is being placed; its workspace \
                     may exist without its session"
                );
            } else {
                tracing::warn!("placement: the daemon stops, so the request for {name} is dropped");
            }
        }
        dropped.len()
    }

    /// The ids of the requests waiting, in the order they came.
    fn waiting(&self) -> Vec<Uuid> {
        lock(&self.requests)
            .iter()
            .filter(|r| r.phase == Phase::Waiting && !r.vims)
            .map(|r| r.id)
            .collect()
    }

    fn prompt(&self, id: Uuid) -> (Option<String>, bool) {
        lock(&self.requests)
            .iter()
            .find(|r| r.id == id)
            .map_or((None, false), |r| {
                (r.want.prompt.clone(), r.want.origin.is_some())
            })
    }

    /// Marks waiting request `id` as being placed and gives what it makes, or `None` when it is
    /// not waiting: cancelled, failed or being placed already.
    pub(crate) fn begin(&self, id: Uuid) -> Option<Want> {
        let mut requests = lock(&self.requests);
        let request = requests
            .iter_mut()
            .find(|r| r.id == id && r.phase == Phase::Waiting)?;
        request.phase = Phase::Placing;
        Some(request.want.clone())
    }

    /// Ends the placement [`begin`](Self::begin) started.
    pub(crate) fn finish(&self, id: Uuid, outcome: Outcome) {
        let mut requests = lock(&self.requests);
        let Some(at) = requests.iter().position(|r| r.id == id) else {
            return;
        };
        match outcome {
            Outcome::Placed => {
                requests.remove(at);
            }
            Outcome::Wait(reasons) => {
                let request = &mut requests[at];
                request.phase = Phase::Waiting;
                if let Some(reasons) = reasons {
                    request.reasons = reasons;
                }
            }
            Outcome::Failed(error) => {
                tracing::warn!("placement: {error}");
                let request = &mut requests[at];
                request.phase = Phase::Failed;
                request.error = Some(error);
            }
        }
    }

    /// Tries each waiting request once, in the order they came: picks its machine here, against
    /// one read of the samples for every request, so the picks keep that order, then sends its
    /// create and starts its session as a task of `placing`, so a machine slow to answer one
    /// request holds back no other.
    async fn retry(
        self: &Arc<Self>,
        api: &Arc<dyn Makes>,
        placing: &mut JoinSet<()>,
    ) -> Result<(), StoreError> {
        // One read of the samples for the whole round: a sample that lands while the round runs
        // can free a machine for a later request after an earlier one found none, and would
        // place it ahead.
        let view = self.view(&**api).await?;
        for id in self.waiting() {
            let (prompt, scheduled) = self.prompt(id);
            let picked = match self.picked(&view, &BTreeSet::new(), prompt.as_deref(), scheduled) {
                Ok(picked) => picked,
                Err(reasons) => {
                    self.finish(id, Outcome::Wait(Some(reasons)));
                    continue;
                }
            };
            // Marked as being placed only once a machine is picked, so a cancel while no machine
            // qualifies is never refused. One cancelled since is not placed, and the pick,
            // dropped here, counts for nothing.
            let Some(want) = self.begin(id) else {
                continue;
            };
            let (queue, api) = (Arc::clone(self), Arc::clone(api));
            placing.spawn(async move { queue.place_picked(&*api, id, want, picked).await });
        }
        Ok(())
    }

    /// Places request `id`, already marked as being placed, on the machine `picked` for it:
    /// the create, then its session.
    async fn place_picked(&self, api: &dyn Makes, id: Uuid, want: Want, picked: Picked) {
        let sent = self
            .send(api, picked, |machine| {
                let scheduled = want.origin.is_some();
                api.create_on(machine, want.project, &want.base, &want.name, scheduled)
            })
            .await;
        let outcome = match sent {
            Err(error) => {
                tracing::warn!("placement: {} was not tried: {error}", want.name);
                Outcome::Wait(None)
            }
            Ok(Err(reasons)) => Outcome::Wait(Some(reasons)),
            Ok(Ok(sent)) => {
                let Sent {
                    machine,
                    name,
                    answer,
                    pending,
                } = sent;
                let started = start(api, &want, machine, &name, answer).await;
                self.settle(api, machine, pending, started.is_ok()).await;
                match started {
                    Ok(workspace) => {
                        tracing::info!("placement: {} is placed", want.name);
                        self.trail(api, &want, TrailEvent::Placed { machine, workspace })
                            .await;
                        Outcome::Placed
                    }
                    Err(error) => {
                        let reason = error.clone();
                        self.trail(api, &want, TrailEvent::PlaceFailed { reason })
                            .await;
                        Outcome::Failed(error)
                    }
                }
            }
        };
        self.finish(id, outcome);
    }

    async fn trail(&self, api: &dyn Makes, want: &Want, event: TrailEvent) {
        let Some(Origin::Scheduled { schedule, slot }) = want.origin else {
            return;
        };
        let me = self.me;
        let event = ScheduleEvent {
            schedule,
            slot,
            at: EpochMs(crate::wall::system_ms()),
            event,
        };
        let _ = on_store(api.store(), move |store| {
            store.note_trail(me, event);
            Ok::<_, StoreError>(())
        })
        .await;
    }
}

fn takes_scheduled_starts(view: &View, machine: MachineId) -> bool {
    view.protocols
        .get(&machine)
        .is_some_and(|protocol| *protocol >= SCHEDULED_STARTS_SINCE)
}

/// Stops counting each kept create whose machine has sent a second sample since it was kept;
/// on the first, notes it.
fn age(pending: &mut Vec<Pending>, view: &View) {
    pending.retain_mut(|p| {
        let Some(after) = p.counted_after else {
            return true;
        };
        match view.newest(p.machine) {
            Some(newest) if newest.version > after => {
                if p.rearmed {
                    return false;
                }
                p.counted_after = Some(newest.version);
                p.rearmed = true;
                true
            }
            _ => true,
        }
    });
}

/// Starts `want`'s session in the workspace the create sent to `machine`, named `name`, made,
/// as `answer` says, or says why it was not placed.
async fn start(
    api: &dyn Makes,
    want: &Want,
    machine: MachineId,
    name: &str,
    answer: Result<Created, CallError>,
) -> Result<WorkspaceId, String> {
    let workspace = match answer {
        Ok(Created::Made(workspace)) => workspace,
        Ok(Created::Unread) => {
            return Err(format!(
                "{} was made on {name}, but its id could not be read",
                want.name
            ));
        }
        Ok(Created::Refused(refused)) => {
            return Err(format!(
                "{} could not be made on {name}: {}",
                want.name,
                said(&refused)
            ));
        }
        Err(lost) => {
            return Err(format!(
                "{} may have been made on {name}, but no answer came: {lost}",
                want.name
            ));
        }
    };
    let why = match api
        .start_on(
            machine,
            workspace,
            &want.model,
            want.prompt.as_deref(),
            want.effort.as_deref(),
            want.scheduling(),
        )
        .await
    {
        Ok(Ok(())) => return Ok(workspace),
        Ok(Err(refused)) => said(&refused),
        Err(refused) => refused.to_string(),
    };
    Err(format!(
        "{} was made on {name}, but its session did not start: {why}",
        want.name
    ))
}

fn said(refused: &Refusal) -> String {
    refused
        .error
        .clone()
        .unwrap_or_else(|| "no reason was given".to_owned())
}

impl Source for Queue {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        lock(&self.requests)
            .iter()
            .filter(|r| r.started.elapsed() >= WAITING_ALERT_AFTER)
            .map(|r| {
                let name = &r.want.name;
                let (title, detail, todo) = match &r.error {
                    Some(error) => (
                        format!("{name} was not placed"),
                        error.clone(),
                        "See to it, then dismiss the request from the waiting list",
                    ),
                    None => {
                        let minutes = r.started.elapsed().as_secs() / 60;
                        let why = if r.reasons.is_empty() {
                            "no machine has sent a sample".to_owned()
                        } else {
                            r.reasons.join("; ")
                        };
                        (
                            format!("{name} has waited {minutes} minutes for a machine"),
                            why,
                            "Free a machine or raise its limits, or cancel the request",
                        )
                    }
                };
                fleet.item_detailed(
                    Kind::PlacementWaiting,
                    r.id,
                    self.me,
                    title,
                    detail,
                    todo.to_owned(),
                )
            })
            .collect()
    }
}

/// Tries the waiting requests every [`RETRY_EVERY`] for as long as the daemon runs, and while
/// none waits but creates still count, reads the samples that age them. The placements under
/// way are its tasks: they end with it, and one that panics takes it down as well.
pub(crate) async fn run(api: Arc<dyn Makes>, queue: Arc<Queue>) {
    let mut placing = JoinSet::new();
    let mut every = tokio::time::interval(RETRY_EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        while let Some(ended) = placing.try_join_next() {
            if let Err(error) = ended
                && error.is_panic()
            {
                std::panic::resume_unwind(error.into_panic());
            }
        }
        let tried = if !queue.waiting().is_empty() {
            queue.retry(&api, &mut placing).await
        } else if queue.counting() {
            queue.watch(&*api).await
        } else {
            continue;
        };
        if let Err(error) = tried {
            tracing::warn!("placement: the waiting requests were not tried: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::record::{MachineSample, Record};
    use foundry_proto::settings::{Limits, SharedSettings};

    use super::*;
    use crate::api::Api;
    use crate::raise::{Fleet, Kind};
    use foundry_proto::hex::Hex;
    use foundry_proto::units::Bytes;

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

    fn limits() -> Limits {
        Limits {
            max_sessions: 4,
            max_load_per_core: 1.0,
            min_free_disk: Bytes(10_000_000_000),
        }
    }

    fn limited(machines: &[MachineId]) -> BTreeMap<MachineId, Limits> {
        machines.iter().map(|m| (*m, limits())).collect()
    }

    fn all(machines: &[MachineId]) -> BTreeSet<MachineId> {
        machines.iter().copied().collect()
    }

    fn texts(reasons: &[Reason], names: &BTreeMap<MachineId, &str>) -> Vec<String> {
        reasons.iter().map(|r| r.text(names[&r.machine])).collect()
    }

    #[derive(serde::Deserialize)]
    struct CaseMachine {
        id: MachineId,
        name: String,
        online: bool,
        sample: Option<MachineSample>,
        limits: Option<Limits>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        about: String,
        machines: Vec<CaseMachine>,
        pick: Option<MachineId>,
        #[serde(default)]
        reasons: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }

    #[test]
    fn every_placement_case_is_placed_as_it_says() {
        let Cases { cases } =
            serde_json::from_str(include_str!("fixtures/placement_cases.json")).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let samples: Vec<Record<MachineSample>> = case
                .machines
                .iter()
                .filter_map(|m| {
                    m.sample.clone().map(|body| Record {
                        owner: m.id,
                        version: 1,
                        deleted: false,
                        body,
                    })
                })
                .collect();
            let limits = case
                .machines
                .iter()
                .filter_map(|m| m.limits.clone().map(|l| (m.id, l)))
                .collect();
            let online = case
                .machines
                .iter()
                .filter(|m| m.online)
                .map(|m| m.id)
                .collect();
            let names: BTreeMap<MachineId, &str> = case
                .machines
                .iter()
                .map(|m| (m.id, m.name.as_str()))
                .collect();
            match (
                place(
                    &samples,
                    &limits,
                    &online,
                    &BTreeSet::new(),
                    None,
                    Work::Other,
                ),
                case.pick,
            ) {
                (Ok(picked), Some(wanted)) => assert_eq!(picked, wanted, "{}", case.about),
                (Err(reasons), None) => {
                    assert_eq!(texts(&reasons, &names), case.reasons, "{}", case.about)
                }
                (got, wanted) => panic!("{}: placed {got:?}, wanted {wanted:?}", case.about),
            }
        }
    }

    fn listed(machines: &[(MachineId, &str)]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.machines = machines
            .iter()
            .map(|(id, name)| foundry_proto::settings::Machine {
                id: *id,
                name: (*name).to_owned(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect();
        settings.limits = limited(&machines.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        settings
    }

    #[test]
    fn a_preview_names_the_pick_each_machines_room_and_why_each_other_was_passed_over() {
        let [pick, roomy, full, off, quiet] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let view = View {
            samples: vec![
                sample(roomy, 2, 0.5),
                sample(pick, 1, 0.2),
                sample(full, 4, 1.8),
                sample(off, 0, 0.1),
            ],
            settings: listed(&[
                (pick, "pick"),
                (roomy, "roomy"),
                (full, "full"),
                (off, "off"),
                (quiet, "quiet"),
            ]),
            online: all(&[pick, roomy, full, quiet]),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        let shown = preview(pick, &view);
        assert_eq!(shown.pick, Some(pick));
        assert_eq!(
            shown.room,
            BTreeMap::from([
                (pick, Room::Pick),
                (roomy, Room::Room),
                (
                    full,
                    Room::Full {
                        over: vec![
                            "sessions 4 at limit 4".to_owned(),
                            "load 1.8 over limit 1.0".to_owned()
                        ]
                    }
                ),
                (off, Room::Offline),
                (quiet, Room::Unknown),
            ])
        );
        assert_eq!(
            shown.reasons,
            [
                "full: sessions 4 at limit 4, load 1.8 over limit 1.0",
                "off: offline"
            ]
        );
        assert_eq!(
            serde_json::to_value(&shown).unwrap()["room"][full.to_string()],
            serde_json::json!({"kind": "full", "over": ["sessions 4 at limit 4", "load 1.8 over limit 1.0"]})
        );
    }

    #[test]
    fn a_preview_with_no_machine_under_its_limits_picks_none() {
        let a = MachineId::random();
        let view = View {
            samples: vec![sample(a, 5, 0.1)],
            settings: listed(&[(a, "a")]),
            online: all(&[a]),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        let shown = preview(a, &view);
        assert_eq!(shown.pick, None);
        assert_eq!(shown.reasons, ["a: sessions 5 over limit 4"]);
    }

    #[test]
    fn the_lowest_load_per_core_wins_among_machines_under_their_limits() {
        let [a, b, c] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let samples = [sample(a, 1, 0.6), sample(b, 3, 0.2), sample(c, 0, 1.4)];
        // c has the fewest sessions but is over its load limit.
        assert_eq!(
            place(
                &samples,
                &limited(&[a, b, c]),
                &all(&[a, b, c]),
                &BTreeSet::new(),
                None,
                Work::Other
            ),
            Ok(b)
        );
    }

    #[test]
    fn fewer_sessions_break_a_tie_on_load() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        for samples in [
            [sample(a, 3, 0.5), sample(b, 1, 0.5)],
            [sample(b, 1, 0.5), sample(a, 3, 0.5)],
        ] {
            assert_eq!(
                place(
                    &samples,
                    &limited(&[a, b]),
                    &all(&[a, b]),
                    &BTreeSet::new(),
                    None,
                    Work::Other
                ),
                Ok(b)
            );
        }
    }

    #[test]
    fn an_offline_machine_is_never_picked() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        let samples = [sample(a, 0, 0.0), sample(b, 2, 0.9)];
        assert_eq!(
            place(
                &samples,
                &limited(&[a, b]),
                &all(&[b]),
                &BTreeSet::new(),
                None,
                Work::Other
            ),
            Ok(b)
        );
        let names = BTreeMap::from([(a, "old-mini"), (b, "vps")]);
        let refused = place(
            &samples[..1],
            &limited(&[a, b]),
            &all(&[b]),
            &BTreeSet::new(),
            None,
            Work::Other,
        )
        .unwrap_err();
        assert_eq!(texts(&refused, &names), ["old-mini: offline"]);
    }

    #[test]
    fn a_machine_with_no_limits_has_none_to_be_over() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        // a has no limits in the settings, so even 40 sessions at load 9 are not over any.
        let samples = [sample(a, 40, 9.0), sample(b, 5, 2.0)];
        assert_eq!(
            place(
                &samples,
                &limited(&[b]),
                &all(&[a, b]),
                &BTreeSet::new(),
                None,
                Work::Other
            ),
            Ok(a)
        );
    }

    #[test]
    fn with_none_qualifying_each_machine_gives_one_reason_naming_every_limit_it_is_over() {
        let [mac, vps, mini] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let names = BTreeMap::from([(mac, "trilogy-mac"), (vps, "vps"), (mini, "old-mini")]);
        let samples = [
            sample(mac, 1, 1.8),
            sample(vps, 4, 1.5),
            sample(mini, 0, 0.1),
        ];
        let refused = place(
            &samples,
            &limited(&[mac, vps, mini]),
            &all(&[mac, vps]),
            &BTreeSet::new(),
            None,
            Work::Other,
        )
        .unwrap_err();
        assert_eq!(
            texts(&refused, &names),
            [
                "trilogy-mac: load 1.8 over limit 1.0",
                "vps: sessions 4 at limit 4, load 1.5 over limit 1.0",
                "old-mini: offline",
            ]
        );
    }

    #[test]
    fn no_machine_at_all_gives_no_machine_and_no_reason() {
        assert_eq!(
            place(
                &[],
                &BTreeMap::new(),
                &BTreeSet::new(),
                &BTreeSet::new(),
                None,
                Work::Other
            ),
            Err(Vec::new())
        );
    }

    fn want(name: &str) -> Want {
        Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: name.into(),
            model: "opus".into(),
            prompt: None,
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        }
    }

    fn fleet(me: MachineId) -> Fleet {
        Fleet {
            me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: SharedSettings::default(),
            online: BTreeSet::from([me]),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_waiting_over_5_minutes_raises_placement_waiting() {
        let me = MachineId::random();
        let queue = Queue::new(me);
        let id = queue.wait(
            want("fix login"),
            vec!["studio: load 1.8 over limit 1.0".into()],
        );
        assert!(queue.items(&fleet(me)).is_empty());
        tokio::time::advance(Duration::from_secs(4 * 60 + 59)).await;
        assert!(
            queue.items(&fleet(me)).is_empty(),
            "raised before 5 minutes"
        );
        tokio::time::advance(Duration::from_secs(2)).await;
        let items = queue.items(&fleet(me));
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.kind, Kind::PlacementWaiting);
        assert_eq!(item.id, format!("placement_waiting:{id}"));
        assert_eq!(item.machine, me);
        assert!(item.what.contains("fix login"), "{}", item.what);
        assert!(
            item.what.contains("studio: load 1.8 over limit 1.0"),
            "{}",
            item.what
        );
    }

    #[tokio::test(start_paused = true)]
    async fn placing_or_cancelling_a_request_clears_placement_waiting() {
        let me = MachineId::random();
        let queue = Queue::new(me);
        let placed = queue.wait(want("placed"), Vec::new());
        let cancelled = queue.wait(want("cancelled"), Vec::new());
        tokio::time::advance(WAITING_ALERT_AFTER).await;
        assert_eq!(queue.items(&fleet(me)).len(), 2);

        assert!(queue.begin(placed).is_some());
        queue.finish(placed, Outcome::Placed);
        queue.cancel(cancelled).unwrap();
        assert!(queue.items(&fleet(me)).is_empty());
        assert!(queue.list().is_empty());
    }

    #[test]
    fn a_cancelled_request_cannot_begin_and_one_being_placed_cannot_be_cancelled() {
        let queue = Queue::new(MachineId::random());
        let cancelled = queue.wait(want("a"), Vec::new());
        queue.cancel(cancelled).unwrap();
        assert!(queue.begin(cancelled).is_none());
        assert_eq!(queue.cancel(cancelled), Err(Refused::Unknown));

        let placing = queue.wait(want("b"), Vec::new());
        assert!(queue.begin(placing).is_some());
        assert_eq!(queue.cancel(placing), Err(Refused::Placing));
        // A placement that found no machine to take it waits again, and can be cancelled.
        queue.finish(placing, Outcome::Wait(None));
        queue.cancel(placing).unwrap();
    }

    #[test]
    fn a_failed_placement_is_listed_with_its_error_until_cancelled() {
        let queue = Queue::new(MachineId::random());
        let id = queue.wait(want("a"), Vec::new());
        assert!(queue.begin(id).is_some());
        queue.finish(id, Outcome::Failed("the branch a already exists".into()));
        let listed = queue.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].error.as_deref(),
            Some("the branch a already exists")
        );
        assert!(queue.begin(id).is_none(), "a failed request is tried again");
        queue.cancel(id).unwrap();
        assert!(queue.list().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_request_keeps_its_placement_waiting_item_until_it_is_dismissed() {
        let me = MachineId::random();
        let queue = Queue::new(me);
        let id = queue.wait(want("docs"), Vec::new());
        assert!(queue.begin(id).is_some());
        queue.finish(
            id,
            Outcome::Failed("docs could not be made on vps: taken".into()),
        );
        tokio::time::advance(WAITING_ALERT_AFTER).await;
        let items = queue.items(&fleet(me));
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0]
                .what
                .contains("docs could not be made on vps: taken"),
            "{}",
            items[0].what
        );
        queue.cancel(id).unwrap();
        assert!(queue.items(&fleet(me)).is_empty());
    }

    /// A view of `samples`, each machine limited to one session.
    fn one_session_each(samples: Vec<Record<MachineSample>>) -> View {
        let owners: Vec<MachineId> = samples.iter().map(|s| s.owner).collect();
        let mut settings = SharedSettings::default();
        for owner in &owners {
            settings.limits.insert(
                *owner,
                Limits {
                    max_sessions: 1,
                    ..limits()
                },
            );
        }
        View {
            samples,
            settings,
            online: all(&owners),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        }
    }

    fn sampled(owner: MachineId, version: u64) -> Record<MachineSample> {
        Record {
            version,
            ..sample(owner, 0, 0.1)
        }
    }

    #[test]
    fn a_create_counts_as_a_session_on_its_machine_until_it_is_dropped_unsettled() {
        let m = MachineId::random();
        let queue = Queue::new(m);
        let view = one_session_each(vec![sampled(m, 3)]);
        let (picked, reservation) = queue.pick(&view, &BTreeSet::new(), None, false).unwrap();
        assert_eq!(picked, m);
        assert!(
            queue.pick(&view, &BTreeSet::new(), None, false).is_err(),
            "its last session taken twice"
        );
        // The request went away mid-create: nothing settles it.
        drop(reservation);
        assert!(queue.pick(&view, &BTreeSet::new(), None, false).is_ok());
    }

    #[test]
    fn a_kept_create_counts_until_the_second_sample_newer_than_it() {
        let m = MachineId::random();
        let queue = Queue::new(m);
        let (_, reservation) = queue
            .pick(
                &one_session_each(vec![sampled(m, 3)]),
                &BTreeSet::new(),
                None,
                false,
            )
            .unwrap();
        reservation.keep_until(5);
        for version in [5, 6] {
            // Not newer, then newer but maybe written before the session started.
            let view = one_session_each(vec![sampled(m, version)]);
            assert!(
                queue.pick(&view, &BTreeSet::new(), None, false).is_err(),
                "at {version}"
            );
        }
        let view = one_session_each(vec![sampled(m, 7)]);
        assert!(queue.pick(&view, &BTreeSet::new(), None, false).is_ok());
    }

    struct NoDial;

    impl crate::sync::Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> futures::future::BoxFuture<'static, std::io::Result<crate::sync::Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    /// An API over a store in `data` that holds this machine, `me`, limited to one session,
    /// and dials no peer.
    fn one_session_here(me: MachineId, data: &std::path::Path) -> Api {
        let mut store = Store::open(data.join("foundry.db")).unwrap();
        let mut settings = SharedSettings {
            seq: 1,
            ..SharedSettings::default()
        };
        settings.limits.insert(
            me,
            Limits {
                max_sessions: 1,
                ..limits()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
        let store = Arc::new(Mutex::new(store));
        let terminals = Arc::new(crate::terminals::Terminals::new(
            me,
            store.clone(),
            data,
            "foundry-holder".into(),
        ));
        let workspaces = Arc::new(crate::workspaces::Workspaces::new(
            me,
            store.clone(),
            data,
            terminals.clone(),
        ));
        let sessions = Arc::new(crate::sessions::Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            data,
            crate::sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: data.join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let peers = crate::sync::Peers::new(me, store.clone(), Arc::new(NoDial));
        Api::new(store, peers, terminals, workspaces, sessions, Vec::new())
    }

    /// Writes a sample of `me`'s own with `sessions`, under its next version.
    fn write_sample(api: &Api, me: MachineId, sessions: u32) {
        let mut store = lock(&api.store);
        let version = store.own_next_version().unwrap();
        let record = AnyRecord::MachineSample(Record {
            version,
            ..sample(me, sessions, 0.1)
        });
        assert_eq!(
            store.apply(&record, me).unwrap(),
            crate::store::Applied::Stored
        );
    }

    /// The name and phase of each request held, in the order they came.
    fn phases(queue: &Queue) -> Vec<(String, Phase)> {
        queue
            .list()
            .into_iter()
            .map(|r| (r.name, r.state))
            .collect()
    }

    /// A sample that frees a machine while a round is under way: written once the round has
    /// read the samples for its first request, which no machine took, and before it picks for
    /// the second. The round places neither, so the second never takes the session the first
    /// came for, and the next round places the first.
    #[tokio::test]
    async fn a_sample_that_lands_mid_round_never_places_a_later_request_ahead_of_one_waiting() {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let api = one_session_here(me, data.path());
        write_sample(&api, me, 1);
        let queue = Arc::clone(&api.placements);
        queue.wait(want("first"), Vec::new());
        queue.wait(want("second"), Vec::new());

        let round = {
            let (queue, api): (_, Arc<dyn Makes>) = (Arc::clone(&queue), Arc::new(api.clone()));
            tokio::spawn(async move {
                let mut placing = JoinSet::new();
                queue.retry(&api, &mut placing).await.unwrap();
                placing
            })
        };
        // The runtime has one thread: one yield runs the round up to its first read of the
        // store, on the blocking pool, and the round goes no further while this test blocks the
        // thread. The sample is written once that read is done.
        tokio::task::yield_now().await;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !lock(&queue.samples).seen.contains_key(&me) {
            assert!(
                std::time::Instant::now() < deadline,
                "the round never read the samples"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        write_sample(&api, me, 0);
        let placing = round.await.unwrap();
        assert_eq!(
            phases(&queue),
            [
                ("first".to_owned(), Phase::Waiting),
                ("second".to_owned(), Phase::Waiting)
            ],
            "a request was placed ahead of one that came before it"
        );
        drop(placing);

        let mut placing = JoinSet::new();
        let makes: Arc<dyn Makes> = Arc::new(api.clone());
        queue.retry(&makes, &mut placing).await.unwrap();
        assert_eq!(
            phases(&queue),
            [
                ("first".to_owned(), Phase::Placing),
                ("second".to_owned(), Phase::Waiting)
            ]
        );
        placing.abort_all();
    }

    #[test]
    fn stopping_drops_every_request() {
        let queue = Queue::new(MachineId::random());
        queue.wait(want("a"), Vec::new());
        queue.wait(want("b"), Vec::new());
        assert_eq!(queue.drop_all(), 2);
        assert!(queue.list().is_empty());
    }
}

#[cfg(test)]
mod vims_waits {
    use super::*;

    fn want(name: &str) -> Want {
        Want {
            project: ProjectId::random(),
            base: String::new(),
            name: name.into(),
            model: "opus".into(),
            prompt: None,
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        }
    }

    #[test]
    fn a_request_waiting_on_vims_is_listed_with_vimss_reason() {
        let queue = Queue::new(MachineId::random());
        let id = queue.wait_on_vims(want("fix"), "Vims is full: 8 of 8 vCPU in use");
        let listed = queue.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].state, Phase::Waiting);
        assert_eq!(
            listed[0].reasons,
            ["Vims: Vims is full: 8 of 8 vCPU in use"]
        );
        assert_eq!(vims_reason("no credit"), "Vims: no credit");
        assert!(queue.holds(id));
    }

    #[test]
    fn a_retry_never_places_a_request_waiting_on_vims_on_a_machine() {
        let queue = Queue::new(MachineId::random());
        let vims = queue.wait_on_vims(want("on vims"), "full");
        let machine = queue.wait(want("on a machine"), Vec::new());
        assert_eq!(queue.waiting(), [machine]);
        assert!(!queue.waiting().contains(&vims));
    }

    #[test]
    fn a_request_waiting_on_vims_is_cancelled_like_any_other_and_is_no_longer_held() {
        let queue = Queue::new(MachineId::random());
        let id = queue.wait_on_vims(want("fix"), "full");
        assert_eq!(queue.cancel(id), Ok(()));
        assert!(queue.list().is_empty());
        assert!(!queue.holds(id));
        assert_eq!(queue.cancel(id), Err(Refused::Unknown));
    }

    #[test]
    fn its_reason_is_reworded_while_it_waits_and_it_is_dropped_with_the_rest() {
        let queue = Queue::new(MachineId::random());
        let id = queue.wait_on_vims(want("fix"), "full");
        queue.reword_vims(id, "out of credit");
        assert_eq!(queue.list()[0].reasons, ["Vims: out of credit"]);
        assert_eq!(queue.drop_all(), 1);
        assert!(!queue.holds(id));
    }

    #[test]
    fn a_request_begun_for_its_create_is_placing_and_leaves_the_queue_when_placed() {
        let queue = Queue::new(MachineId::random());
        let id = queue.wait_on_vims(want("fix"), "full");
        assert!(queue.begin(id).is_some());
        assert_eq!(queue.list()[0].state, Phase::Placing);
        assert_eq!(queue.cancel(id), Err(Refused::Placing));
        queue.finish(id, Outcome::Wait(Some(vec![vims_reason("out of credit")])));
        assert_eq!(queue.list()[0].state, Phase::Waiting);
        assert_eq!(queue.list()[0].reasons, ["Vims: out of credit"]);
        assert!(queue.begin(id).is_some());
        queue.finish(id, Outcome::Placed);
        assert!(queue.list().is_empty());
    }
}

#[cfg(test)]
mod typed_answers {
    use super::*;

    struct Refuses {
        store: Arc<Mutex<Store>>,
        text: &'static str,
        code: &'static str,
    }

    impl Makes for Refuses {
        fn store(&self) -> &Arc<Mutex<Store>> {
            &self.store
        }

        fn online(&self) -> BTreeSet<MachineId> {
            BTreeSet::new()
        }

        fn create_on<'a>(
            &'a self,
            _: MachineId,
            _: ProjectId,
            _: &'a str,
            _: &'a str,
            _: bool,
        ) -> BoxFuture<'a, Result<Created, CallError>> {
            Box::pin(async { panic!("start never sends a create") })
        }

        fn start_on<'a>(
            &'a self,
            _: MachineId,
            _: WorkspaceId,
            _: &'a str,
            _: Option<&'a str>,
            _: Option<&'a str>,
            _: Scheduling,
        ) -> BoxFuture<'a, Result<Started, CallError>> {
            let refusal = Refusal {
                error: Some(self.text.to_owned()),
                reason: Some(self.code.to_owned()),
                field: None,
            };
            Box::pin(async move { Ok(Err(refusal)) })
        }

        fn protocols(&self) -> BTreeMap<MachineId, u16> {
            BTreeMap::new()
        }
    }

    #[tokio::test]
    async fn a_refused_start_fails_with_the_routes_sentence_and_not_its_reason_code() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let api = Refuses {
            store: Arc::new(Mutex::new(store)),
            text: "the account is signed out",
            code: "account_signed_out",
        };
        let want = Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: "fix".into(),
            model: "opus".into(),
            prompt: None,
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        };
        let made = Ok(Created::Made(WorkspaceId::random()));
        let outcome = start(&api, &want, MachineId::random(), "vps", made).await;
        let Err(said) = outcome else {
            panic!("a refused start was not a failure: {outcome:?}");
        };
        assert_eq!(
            said,
            "fix was made on vps, but its session did not start: the account is signed out"
        );
    }

    #[tokio::test]
    async fn a_create_whose_id_cannot_be_read_fails_without_a_start() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let api = Refuses {
            store: Arc::new(Mutex::new(store)),
            text: "unused",
            code: "unused",
        };
        let want = Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: "fix".into(),
            model: "opus".into(),
            prompt: None,
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        };
        let outcome = start(&api, &want, MachineId::random(), "vps", Ok(Created::Unread)).await;
        let Err(said) = outcome else {
            panic!("an unread create was not a failure: {outcome:?}");
        };
        assert_eq!(said, "fix was made on vps, but its id could not be read");
    }
}

#[cfg(test)]
mod title_and_detail {
    use super::*;

    fn items(queue: &Queue, me: MachineId) -> Vec<Item> {
        queue.items(&Fleet {
            me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: SharedSettings::default(),
            online: BTreeSet::from([me]),
        })
    }

    fn want(name: &str) -> Want {
        Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: name.into(),
            model: "opus".into(),
            prompt: None,
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_waiting_for_a_machine_splits_its_title_from_why() {
        let me = MachineId::random();
        let queue = Queue::new(me);
        queue.wait(
            want("fix login"),
            vec!["studio: load 1.8 over limit 1.0".into()],
        );
        tokio::time::advance(Duration::from_secs(6 * 60)).await;
        let items = items(&queue, me);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            items[0].title.as_deref(),
            Some("fix login has waited 6 minutes for a machine")
        );
        assert_eq!(
            items[0].detail.as_deref(),
            Some("studio: load 1.8 over limit 1.0")
        );
        assert_eq!(
            items[0].what,
            "fix login has waited 6 minutes for a machine: studio: load 1.8 over limit 1.0"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_was_not_placed_splits_its_title_from_its_error() {
        let me = MachineId::random();
        let queue = Queue::new(me);
        queue.fail_on_vims(want("fix login"), "Vims said no".into());
        tokio::time::advance(Duration::from_secs(6 * 60)).await;
        let items = items(&queue, me);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].title.as_deref(), Some("fix login was not placed"));
        assert_eq!(items[0].detail.as_deref(), Some("Vims said no"));
    }
}

#[cfg(test)]
mod machine_pause {
    use super::*;
    use foundry_proto::hex::Hex;
    use foundry_proto::units::Bytes;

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

    fn limited(machines: &[MachineId]) -> BTreeMap<MachineId, Limits> {
        machines
            .iter()
            .map(|m| {
                (
                    *m,
                    Limits {
                        max_sessions: 4,
                        max_load_per_core: 1.0,
                        min_free_disk: Bytes(10_000_000_000),
                    },
                )
            })
            .collect()
    }

    fn settings(machines: &[(MachineId, &str)], paused: &[MachineId]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.machines = machines
            .iter()
            .map(|(id, name)| foundry_proto::settings::Machine {
                id: *id,
                name: (*name).to_owned(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect();
        settings.limits = limited(&machines.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        settings.paused = paused.iter().copied().collect();
        settings
    }

    #[test]
    fn place_refuses_a_paused_machine_as_paused_and_picks_one_that_is_not() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        let samples = [sample(a, 0, 0.0), sample(b, 2, 0.9)];
        let online = BTreeSet::from([a, b]);
        assert_eq!(
            place(
                &samples,
                &limited(&[a, b]),
                &online,
                &BTreeSet::from([a]),
                None,
                Work::Other
            ),
            Ok(b)
        );
        let refused = place(
            &samples,
            &limited(&[a, b]),
            &online,
            &BTreeSet::from([a, b]),
            None,
            Work::Other,
        )
        .unwrap_err();
        assert_eq!(
            refused,
            [
                Reason {
                    machine: a,
                    why: Why::Paused
                },
                Reason {
                    machine: b,
                    why: Why::Paused
                }
            ]
        );
        assert_eq!(refused[0].text("studio"), "studio: paused");
    }

    #[test]
    fn a_paused_machine_with_no_limits_and_no_load_is_still_passed_over() {
        let a = MachineId::random();
        let refused = place(
            &[sample(a, 0, 0.0)],
            &BTreeMap::new(),
            &BTreeSet::from([a]),
            &BTreeSet::from([a]),
            None,
            Work::Other,
        )
        .unwrap_err();
        assert_eq!(refused[0].why, Why::Paused);
    }

    #[test]
    fn a_preview_shows_a_paused_machine_as_paused() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        let view = View {
            samples: vec![sample(a, 0, 0.0), sample(b, 1, 0.5)],
            settings: settings(&[(a, "studio"), (b, "laptop")], &[a]),
            online: BTreeSet::from([a, b]),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        let shown = preview(a, &view);
        assert_eq!(shown.pick, Some(b));
        assert_eq!(shown.room[&a], Room::Paused);
        assert_eq!(shown.reasons, ["studio: paused"]);
        assert_eq!(
            serde_json::to_value(&shown).unwrap()["room"][a.to_string()],
            serde_json::json!({"kind": "paused"})
        );
    }

    #[test]
    fn a_task_is_never_placed_on_a_paused_machine() {
        let [a, b] = [MachineId::random(), MachineId::random()];
        let queue = Queue::new(a);
        let paused_a = View {
            samples: vec![sample(a, 0, 0.0), sample(b, 3, 0.9)],
            settings: settings(&[(a, "studio"), (b, "laptop")], &[a]),
            online: BTreeSet::from([a, b]),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        let (picked, _kept) = queue
            .pick(&paused_a, &BTreeSet::new(), None, false)
            .unwrap();
        assert_eq!(picked, b);
        let both = View {
            samples: vec![sample(a, 0, 0.0), sample(b, 0, 0.0)],
            settings: settings(&[(a, "studio"), (b, "laptop")], &[a, b]),
            online: BTreeSet::from([a, b]),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        let Err(reasons) = queue.pick(&both, &BTreeSet::new(), None, false) else {
            panic!("placed on a paused machine");
        };
        assert_eq!(reasons, ["studio: paused", "laptop: paused"]);
    }
}

#[cfg(test)]
mod schedule_effort {
    use super::*;

    struct Records {
        store: Arc<Mutex<Store>>,
        efforts: Mutex<Vec<Option<String>>>,
    }

    impl Makes for Records {
        fn store(&self) -> &Arc<Mutex<Store>> {
            &self.store
        }

        fn online(&self) -> BTreeSet<MachineId> {
            BTreeSet::new()
        }

        fn create_on<'a>(
            &'a self,
            _: MachineId,
            _: ProjectId,
            _: &'a str,
            _: &'a str,
            _: bool,
        ) -> BoxFuture<'a, Result<Created, CallError>> {
            Box::pin(async { panic!("start never sends a create") })
        }

        fn start_on<'a>(
            &'a self,
            _: MachineId,
            _: WorkspaceId,
            _: &'a str,
            _: Option<&'a str>,
            effort: Option<&'a str>,
            _: Scheduling,
        ) -> BoxFuture<'a, Result<Started, CallError>> {
            self.efforts.lock().unwrap().push(effort.map(str::to_owned));
            Box::pin(async { Ok(Ok(())) })
        }

        fn protocols(&self) -> BTreeMap<MachineId, u16> {
            BTreeMap::new()
        }
    }

    fn want(effort: Option<&str>) -> Want {
        Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: "fix".into(),
            model: "opus".into(),
            prompt: Some("Fix the login page.".into()),
            effort: effort.map(str::to_owned),
            origin: None,
            limit_minutes: None,
            on_limit: None,
        }
    }

    #[tokio::test]
    async fn a_placed_start_carries_the_wants_effort_and_none_when_it_has_none() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let api = Records {
            store: Arc::new(Mutex::new(store)),
            efforts: Mutex::new(Vec::new()),
        };
        for effort in [Some("high"), None] {
            let made = Ok(Created::Made(WorkspaceId::random()));
            let outcome = start(&api, &want(effort), MachineId::random(), "vps", made).await;
            assert!(outcome.is_ok(), "{outcome:?}");
        }
        assert_eq!(
            *api.efforts.lock().unwrap(),
            [Some("high".to_owned()), None]
        );
    }
}

#[cfg(test)]
mod skill_placement {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, HubSkill, MachineHeld};
    use foundry_proto::hex::Hex;
    use foundry_proto::units::Bytes;

    use super::*;

    const SKILL: &str = "bold-ux-loop";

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

    fn limits() -> Limits {
        Limits {
            max_sessions: 4,
            max_load_per_core: 1.0,
            min_free_disk: Bytes(10_000_000_000),
        }
    }

    fn settings(machines: &[(MachineId, &str)]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.machines = machines
            .iter()
            .map(|(id, name)| foundry_proto::settings::Machine {
                id: *id,
                name: (*name).to_owned(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect();
        settings.limits = machines.iter().map(|(id, _)| (*id, limits())).collect();
        settings
    }

    fn held(skills: &[&str]) -> MachineHeld {
        MachineHeld {
            hub: Some(
                skills
                    .iter()
                    .map(|name| HubSkill {
                        name: (*name).to_owned(),
                        description: String::new(),
                        alias: None,
                    })
                    .collect(),
            ),
            ..MachineHeld::default()
        }
    }

    fn hubs(machines: &[(MachineId, MachineHeld)]) -> BTreeMap<MachineId, MachineHeld> {
        machines.iter().cloned().collect()
    }

    fn texts(reasons: &[Reason], names: &BTreeMap<MachineId, &str>) -> Vec<String> {
        reasons.iter().map(|r| r.text(names[&r.machine])).collect()
    }

    #[test]
    fn a_prompt_names_a_skill_only_when_its_first_word_is_a_slash_and_a_hub_skill() {
        let helds = hubs(&[
            (MachineId::random(), held(&[])),
            (MachineId::random(), held(&[SKILL, "x"])),
            (MachineId::random(), MachineHeld::default()),
        ]);
        assert_eq!(
            named_skill("/bold-ux-loop --rounds 25", &helds),
            Some(SKILL)
        );
        assert_eq!(named_skill("/bold-ux-loop", &helds), Some(SKILL));
        assert_eq!(
            named_skill("/bold-ux-loop\n--rounds 25", &helds),
            Some(SKILL)
        );
        for prompt in [
            "/code-review",
            "/Users/x",
            "/foundry:x",
            " /bold-ux-loop",
            "do /bold-ux-loop",
            "/bold-ux-loopy",
            "/Bold-ux-loop",
            "/bold-ux-loop/x",
            "/",
            "",
        ] {
            assert_eq!(named_skill(prompt, &helds), None, "{prompt:?}");
        }
        assert_eq!(named_skill("/x", &helds), Some("x"));
    }

    #[test]
    fn a_skill_prompt_passes_over_the_roomier_machine_whose_hub_lacks_the_skill() {
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let samples = [sample(mac, 2, 0.8), sample(w3, 0, 0.1)];
        let limits = BTreeMap::from([(mac, limits()), (w3, limits())]);
        let online = BTreeSet::from([mac, w3]);
        let helds = hubs(&[(mac, held(&[SKILL])), (w3, held(&["other"]))]);
        let skill = Skill {
            name: SKILL,
            hubs: &helds,
        };
        assert_eq!(
            place(
                &samples,
                &limits,
                &online,
                &BTreeSet::new(),
                Some(skill),
                Work::Other
            ),
            Ok(mac)
        );
        assert_eq!(
            place(
                &samples,
                &limits,
                &online,
                &BTreeSet::new(),
                None,
                Work::Other
            ),
            Ok(w3)
        );
    }

    #[test]
    fn the_only_machine_with_the_skill_over_its_limits_gives_a_wait_naming_the_other() {
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let samples = [sample(mac, 4, 0.2), sample(w3, 0, 0.1)];
        let limits = BTreeMap::from([(mac, limits()), (w3, limits())]);
        let online = BTreeSet::from([mac, w3]);
        let helds = hubs(&[(mac, held(&[SKILL])), (w3, held(&[]))]);
        let skill = Skill {
            name: SKILL,
            hubs: &helds,
        };
        let refused = place(
            &samples,
            &limits,
            &online,
            &BTreeSet::new(),
            Some(skill),
            Work::Other,
        )
        .unwrap_err();
        let names = BTreeMap::from([(mac, "mac"), (w3, "foundry-w3")]);
        assert_eq!(
            texts(&refused, &names),
            [
                "mac: sessions 4 at limit 4",
                "foundry-w3: no bold-ux-loop skill"
            ]
        );
        assert_eq!(refused[1].why, Why::NoSkill(SKILL.to_owned()));
    }

    #[test]
    fn a_machine_that_reported_no_hub_is_passed_over_for_a_skill_prompt() {
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let samples = [sample(mac, 3, 0.9), sample(w3, 0, 0.0)];
        let limits = BTreeMap::from([(mac, limits()), (w3, limits())]);
        let online = BTreeSet::from([mac, w3]);
        let helds = hubs(&[(mac, held(&[SKILL])), (w3, MachineHeld::default())]);
        let skill = Skill {
            name: SKILL,
            hubs: &helds,
        };
        assert_eq!(
            place(
                &samples,
                &limits,
                &online,
                &BTreeSet::new(),
                Some(skill),
                Work::Other
            ),
            Ok(mac)
        );
        let none_held = BTreeMap::new();
        let refused = place(
            &samples[1..],
            &limits,
            &online,
            &BTreeSet::new(),
            Some(Skill {
                name: SKILL,
                hubs: &none_held,
            }),
            Work::Other,
        )
        .unwrap_err();
        assert_eq!(
            refused[0].text("foundry-w3"),
            "foundry-w3: no bold-ux-loop skill"
        );
    }

    fn view(machines: &[(MachineId, &str, Record<MachineSample>, MachineHeld)]) -> View {
        View {
            samples: machines.iter().map(|m| m.2.clone()).collect(),
            settings: settings(&machines.iter().map(|m| (m.0, m.1)).collect::<Vec<_>>()),
            online: machines.iter().map(|m| m.0).collect(),
            helds: machines.iter().map(|m| (m.0, m.3.clone())).collect(),
            protocols: BTreeMap::new(),
        }
    }

    #[test]
    fn a_pick_reads_the_skill_from_the_prompt_and_a_prompt_naming_none_ignores_the_hubs() {
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let queue = Queue::new(mac);
        let shown = view(&[
            (mac, "mac", sample(mac, 2, 0.8), held(&[SKILL])),
            (w3, "foundry-w3", sample(w3, 0, 0.1), MachineHeld::default()),
        ]);
        let (picked, _kept) = queue
            .pick(
                &shown,
                &BTreeSet::new(),
                Some("/bold-ux-loop --rounds 25"),
                false,
            )
            .unwrap();
        assert_eq!(picked, mac);
        for prompt in [
            None,
            Some("/code-review"),
            Some("Fix the login page."),
            Some("/Users/x"),
        ] {
            let (picked, _kept) = queue.pick(&shown, &BTreeSet::new(), prompt, false).unwrap();
            assert_eq!(picked, w3, "{prompt:?}");
        }
    }

    #[test]
    fn a_pick_for_a_skill_no_machine_with_room_holds_says_which_lack_it() {
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let queue = Queue::new(mac);
        let shown = view(&[
            (mac, "mac", sample(mac, 4, 0.2), held(&[SKILL])),
            (w3, "foundry-w3", sample(w3, 0, 0.1), held(&["other"])),
        ]);
        let Err(reasons) = queue.pick(&shown, &BTreeSet::new(), Some("/bold-ux-loop"), false)
        else {
            panic!("placed on a machine without the skill");
        };
        assert_eq!(
            reasons,
            [
                "mac: sessions 4 at limit 4",
                "foundry-w3: no bold-ux-loop skill"
            ]
        );
    }

    struct Places {
        store: Arc<Mutex<Store>>,
        online: BTreeSet<MachineId>,
        created: Mutex<Vec<(String, MachineId)>>,
    }

    impl Makes for Places {
        fn store(&self) -> &Arc<Mutex<Store>> {
            &self.store
        }

        fn online(&self) -> BTreeSet<MachineId> {
            self.online.clone()
        }

        fn create_on<'a>(
            &'a self,
            machine: MachineId,
            _: ProjectId,
            _: &'a str,
            name: &'a str,
            _: bool,
        ) -> BoxFuture<'a, Result<Created, CallError>> {
            lock(&self.created).push((name.to_owned(), machine));
            Box::pin(async { Ok(Created::Made(WorkspaceId::random())) })
        }

        fn start_on<'a>(
            &'a self,
            _: MachineId,
            _: WorkspaceId,
            _: &'a str,
            _: Option<&'a str>,
            _: Option<&'a str>,
            _: Scheduling,
        ) -> BoxFuture<'a, Result<Started, CallError>> {
            Box::pin(async { Ok(Ok(())) })
        }

        fn protocols(&self) -> BTreeMap<MachineId, u16> {
            BTreeMap::new()
        }
    }

    fn fleet(data: &std::path::Path, mac: MachineId, w3: MachineId) -> Places {
        let mut store = Store::open(data.join("foundry.db")).unwrap();
        let mut shared = settings(&[(mac, "mac"), (w3, "foundry-w3")]);
        shared.seq = 1;
        assert!(store.apply_settings(shared).unwrap());
        for (owner, sessions, load, skills) in [(mac, 2, 0.8, vec![SKILL]), (w3, 0, 0.1, vec![])] {
            let record = AnyRecord::MachineSample(Record {
                version: 1,
                ..sample(owner, sessions, load)
            });
            assert_eq!(
                store.apply(&record, owner).unwrap(),
                crate::store::Applied::Stored
            );
            let held = FactoryRecord {
                owner,
                version: 2,
                body: FactoryBody::Held(held(&skills)),
            };
            assert_eq!(
                store.apply_factory(&held, owner).unwrap(),
                crate::store::Applied::Stored
            );
        }
        Places {
            store: Arc::new(Mutex::new(store)),
            online: BTreeSet::from([mac, w3]),
            created: Mutex::new(Vec::new()),
        }
    }

    fn want(name: &str, prompt: &str) -> Want {
        Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: name.into(),
            model: "opus".into(),
            prompt: Some(prompt.to_owned()),
            effort: None,
            origin: None,
            limit_minutes: None,
            on_limit: None,
        }
    }

    #[tokio::test]
    async fn a_waiting_run_with_a_skill_prompt_is_never_given_to_a_machine_without_the_skill() {
        let data = tempfile::tempdir().unwrap();
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let places = Arc::new(fleet(data.path(), mac, w3));
        let api: Arc<dyn Makes> = places.clone();
        let queue = Arc::new(Queue::new(mac));
        queue.wait(want("loop", "/bold-ux-loop --rounds 25"), Vec::new());
        queue.wait(want("review", "/code-review"), Vec::new());
        let mut placing = JoinSet::new();
        queue.retry(&api, &mut placing).await.unwrap();
        while let Some(ended) = placing.join_next().await {
            ended.unwrap();
        }
        let mut created = lock(&places.created).clone();
        created.sort();
        assert_eq!(
            created,
            [("loop".to_owned(), mac), ("review".to_owned(), w3)]
        );
        assert!(queue.list().is_empty());
    }

    #[tokio::test]
    async fn a_create_with_a_skill_prompt_goes_to_a_machine_whose_hub_holds_it() {
        let data = tempfile::tempdir().unwrap();
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let api = fleet(data.path(), mac, w3);
        let queue = Queue::new(mac);
        for (prompt, to) in [(Some("/bold-ux-loop --rounds 25"), mac), (None, w3)] {
            let sent = queue
                .create(&api, prompt, |machine| {
                    Box::pin(async move { Ok::<_, CallError>(machine) })
                })
                .await
                .unwrap()
                .unwrap();
            assert_eq!(sent.machine, to, "{prompt:?}");
        }
    }

    #[tokio::test]
    async fn a_skill_only_a_retired_machine_held_is_not_a_skill_and_the_task_is_placed() {
        let data = tempfile::tempdir().unwrap();
        let [mac, w3, retired] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let api = fleet(data.path(), mac, w3);
        let left = FactoryRecord {
            owner: retired,
            version: 1,
            body: FactoryBody::Held(held(&["gone-skill"])),
        };
        assert_eq!(
            lock(&api.store).apply_factory(&left, retired).unwrap(),
            crate::store::Applied::Stored
        );
        let queue = Queue::new(mac);
        let sent = queue
            .create(&api, Some("/gone-skill --now"), |machine| {
                Box::pin(async move { Ok::<_, CallError>(machine) })
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sent.machine, w3);
    }

    #[tokio::test]
    async fn a_create_whose_skill_machine_cannot_be_reached_never_falls_back_to_one_without_it() {
        let data = tempfile::tempdir().unwrap();
        let [mac, w3] = [MachineId::random(), MachineId::random()];
        let api = fleet(data.path(), mac, w3);
        let queue = Queue::new(mac);
        let called = Mutex::new(Vec::new());
        let Err(reasons) = queue
            .create(&api, Some("/bold-ux-loop --rounds 25"), |machine| {
                lock(&called).push(machine);
                Box::pin(async move {
                    if machine == mac {
                        Err(CallError::Down("link down".into()))
                    } else {
                        Ok(machine)
                    }
                })
            })
            .await
            .unwrap()
        else {
            panic!("given to a machine without the skill");
        };
        assert_eq!(*lock(&called), [mac]);
        assert_eq!(
            reasons,
            ["foundry-w3: no bold-ux-loop skill", "mac: its link is down"]
        );
    }
}

#[cfg(test)]
mod scheduled {
    use foundry_proto::away::ScheduleEvent;
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::units::{Bytes, EpochMs};

    use super::*;

    const OLDER: &str = "runs an older Foundry, which cannot take a scheduled session";

    fn sample(owner: MachineId, load_per_core: f64) -> Record<MachineSample> {
        Record {
            owner,
            version: 1,
            deleted: false,
            body: MachineSample {
                load_per_core,
                free_memory: Bytes(8_000_000_000),
                free_data_volume: Bytes(100_000_000_000),
                sessions: 0,
                ..MachineSample::fixture()
            },
        }
    }

    fn settings(machines: &[(MachineId, &str)]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.machines = machines
            .iter()
            .map(|(id, name)| foundry_proto::settings::Machine {
                id: *id,
                name: (*name).to_owned(),
                address: String::new(),
                key: Hex::default(),
            })
            .collect();
        settings.limits = machines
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
            .collect();
        settings.seq = 1;
        settings
    }

    enum Answer {
        Starts,
        Refuses(&'static str),
        Down,
    }

    struct Fleet {
        store: Arc<Mutex<Store>>,
        online: BTreeSet<MachineId>,
        protocols: BTreeMap<MachineId, u16>,
        answer: Answer,
        created: Mutex<Vec<(String, MachineId, WorkspaceId)>>,
        asked: Mutex<Vec<MachineId>>,
        scheduled: Mutex<Vec<bool>>,
        started: Mutex<Vec<Scheduling>>,
    }

    impl Makes for Fleet {
        fn store(&self) -> &Arc<Mutex<Store>> {
            &self.store
        }

        fn online(&self) -> BTreeSet<MachineId> {
            self.online.clone()
        }

        fn create_on<'a>(
            &'a self,
            machine: MachineId,
            _: ProjectId,
            _: &'a str,
            name: &'a str,
            scheduled: bool,
        ) -> BoxFuture<'a, Result<Created, CallError>> {
            lock(&self.asked).push(machine);
            lock(&self.scheduled).push(scheduled);
            if matches!(self.answer, Answer::Down) {
                return Box::pin(async { Err(CallError::Down("link down".into())) });
            }
            let workspace = WorkspaceId::random();
            lock(&self.created).push((name.to_owned(), machine, workspace));
            Box::pin(async move { Ok(Created::Made(workspace)) })
        }

        fn start_on<'a>(
            &'a self,
            _: MachineId,
            _: WorkspaceId,
            _: &'a str,
            _: Option<&'a str>,
            _: Option<&'a str>,
            scheduling: Scheduling,
        ) -> BoxFuture<'a, Result<Started, CallError>> {
            lock(&self.started).push(scheduling);
            let answer = match self.answer {
                Answer::Refuses(error) => Err(Refusal {
                    error: Some(error.to_owned()),
                    ..Refusal::default()
                }),
                _ => Ok(()),
            };
            Box::pin(async move { Ok(answer) })
        }

        fn protocols(&self) -> BTreeMap<MachineId, u16> {
            self.protocols.clone()
        }
    }

    fn fleet(
        data: &std::path::Path,
        machines: &[(MachineId, &str, f64, Option<u16>)],
        answer: Answer,
    ) -> Fleet {
        let mut store = Store::open(data.join("foundry.db")).unwrap();
        let named: Vec<(MachineId, &str)> = machines.iter().map(|m| (m.0, m.1)).collect();
        assert!(store.apply_settings(settings(&named)).unwrap());
        for (owner, _, load, _) in machines {
            let record = AnyRecord::MachineSample(sample(*owner, *load));
            assert_eq!(
                store.apply(&record, *owner).unwrap(),
                crate::store::Applied::Stored
            );
        }
        Fleet {
            store: Arc::new(Mutex::new(store)),
            online: machines.iter().map(|m| m.0).collect(),
            protocols: machines
                .iter()
                .filter_map(|m| m.3.map(|protocol| (m.0, protocol)))
                .collect(),
            answer,
            created: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            scheduled: Mutex::new(Vec::new()),
            started: Mutex::new(Vec::new()),
        }
    }

    fn origin() -> Origin {
        Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(7)),
            slot: EpochMs(1_766_400_000_000),
        }
    }

    fn want(name: &str, origin: Option<Origin>) -> Want {
        Want {
            project: ProjectId::random(),
            base: "main".into(),
            name: name.into(),
            model: "opus".into(),
            prompt: Some("Tidy the backlog.".into()),
            effort: None,
            origin,
            limit_minutes: origin.map(|_| 45),
            on_limit: origin.map(|_| OnLimit::Notify),
        }
    }

    fn events(api: &Fleet) -> Vec<(MachineId, ScheduleEvent)> {
        let Origin::Scheduled { schedule, .. } = origin() else {
            unreachable!()
        };
        lock(&api.store)
            .schedule_events(schedule)
            .unwrap()
            .into_iter()
            .map(|e| (e.owner, e.body))
            .collect()
    }

    async fn round(queue: &Arc<Queue>, api: &Arc<Fleet>) {
        let makes: Arc<dyn Makes> = api.clone();
        let mut placing = JoinSet::new();
        queue.retry(&makes, &mut placing).await.unwrap();
        while let Some(ended) = placing.join_next().await {
            ended.unwrap();
        }
    }

    #[tokio::test]
    async fn a_scheduled_request_waits_with_the_older_foundry_reason_while_only_old_machines_have_room()
     {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac, w3] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let api = Arc::new(fleet(
            data.path(),
            &[
                (mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE - 1)),
                (w3, "foundry-w3", 0.2, None),
            ],
            Answer::Starts,
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        assert!(lock(&api.created).is_empty());
        let listed = queue.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].state, Phase::Waiting);
        assert_eq!(
            listed[0].reasons,
            [format!("mac: {OLDER}"), format!("foundry-w3: {OLDER}")]
        );
        assert!(events(&api).is_empty(), "a wait writes no trail event");
    }

    #[tokio::test]
    async fn an_unscheduled_request_still_goes_to_an_old_machine() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac] = [MachineId::random(), MachineId::random()];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE - 1))],
            Answer::Starts,
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("fix", None), Vec::new());
        round(&queue, &api).await;
        let created: Vec<(String, MachineId)> = lock(&api.created)
            .iter()
            .map(|c| (c.0.clone(), c.1))
            .collect();
        assert_eq!(created, [("fix".to_owned(), mac)]);
        assert!(queue.list().is_empty());
        assert_eq!(*lock(&api.started), [Scheduling::default()]);
        assert!(events(&api).is_empty());
    }

    mod compiles_waiting {
        use super::*;

        fn waiting(owner: MachineId, compiles: u32, secs: u64) -> Record<MachineSample> {
            let mut sample = sample(owner, 0.1);
            sample.version = 2;
            sample.body.compiles_waiting = compiles;
            sample.body.longest_wait_secs = secs;
            sample
        }

        fn queue_on(api: &Fleet, sample: Record<MachineSample>) {
            let owner = sample.owner;
            let record = AnyRecord::MachineSample(sample);
            assert_eq!(
                lock(&api.store).apply(&record, owner).unwrap(),
                crate::store::Applied::Stored
            );
        }

        fn placed(sample: &Record<MachineSample>, work: Work) -> Result<MachineId, Vec<String>> {
            place(
                std::slice::from_ref(sample),
                &BTreeMap::new(),
                &BTreeSet::from([sample.owner]),
                &BTreeSet::new(),
                None,
                work,
            )
            .map_err(|reasons| reasons.iter().map(|reason| reason.text("vps")).collect())
        }

        #[test]
        fn a_minute_of_waiting_skips_a_machine_with_no_limits_for_fresh_work_only() {
            let vps = MachineId::random();
            assert_eq!(placed(&waiting(vps, 2, 59), Work::Fresh), Ok(vps));
            assert_eq!(
                placed(&waiting(vps, 2, 60), Work::Fresh),
                Err(vec!["vps: 2 compiles wait for memory".to_owned()])
            );
            assert_eq!(
                placed(&waiting(vps, 1, 61), Work::Fresh),
                Err(vec!["vps: 1 compile waits for memory".to_owned()])
            );
            assert_eq!(placed(&waiting(vps, 2, 600), Work::Other), Ok(vps));
        }

        #[test]
        fn a_machine_over_a_limit_keeps_that_reason() {
            let vps = MachineId::random();
            let mut sample = waiting(vps, 2, 60);
            sample.body.load_per_core = 1.5;
            let refused = place(
                &[sample],
                &settings(&[(vps, "vps")]).limits,
                &BTreeSet::from([vps]),
                &BTreeSet::new(),
                None,
                Work::Fresh,
            )
            .unwrap_err();
            assert_eq!(refused[0].text("vps"), "vps: load 1.5 over limit 1.0");
        }

        #[tokio::test]
        async fn a_scheduled_request_waits_for_the_compiles_and_then_is_placed() {
            let data = tempfile::tempdir().unwrap();
            let [hub, vps] = [MachineId::random(), MachineId::random()];
            let api = Arc::new(fleet(
                data.path(),
                &[(vps, "vps", 0.1, Some(SCHEDULED_STARTS_SINCE))],
                Answer::Starts,
            ));
            queue_on(&api, waiting(vps, 2, 60));
            let queue = Arc::new(Queue::new(hub));
            queue.wait(want("nightly", Some(origin())), Vec::new());
            round(&queue, &api).await;
            assert!(lock(&api.created).is_empty());
            assert_eq!(queue.list()[0].reasons, ["vps: 2 compiles wait for memory"]);
            let mut free = waiting(vps, 2, 59);
            free.version = 3;
            queue_on(&api, free);
            round(&queue, &api).await;
            assert_eq!(*lock(&api.asked), [vps]);
            assert!(queue.list().is_empty());
            assert_eq!(*lock(&api.scheduled), [true]);
        }

        #[tokio::test]
        async fn a_request_a_person_made_is_placed_whatever_waits() {
            let data = tempfile::tempdir().unwrap();
            let [hub, vps] = [MachineId::random(), MachineId::random()];
            let api = Arc::new(fleet(
                data.path(),
                &[(vps, "vps", 0.1, Some(SCHEDULED_STARTS_SINCE))],
                Answer::Starts,
            ));
            queue_on(&api, waiting(vps, 2, 600));
            let queue = Arc::new(Queue::new(hub));
            queue.wait(want("fix", None), Vec::new());
            round(&queue, &api).await;
            assert_eq!(*lock(&api.asked), [vps]);
            assert_eq!(*lock(&api.scheduled), [false]);
        }

        #[test]
        fn a_runs_own_machine_is_free_to_resume_on_whatever_waits() {
            let data = tempfile::tempdir().unwrap();
            let vps = MachineId::random();
            let api = fleet(
                data.path(),
                &[(vps, "vps", 0.1, Some(SCHEDULED_STARTS_SINCE))],
                Answer::Starts,
            );
            queue_on(&api, waiting(vps, 2, 600));
            let why = why_not(
                &lock(&api.store),
                &settings(&[(vps, "vps")]),
                &BTreeSet::from([vps]),
                vps,
            );
            assert_eq!(why.unwrap(), None);
        }

        #[test]
        fn a_preview_picks_and_gives_room_to_a_machine_whatever_waits() {
            let [pick, busier] = [MachineId::random(), MachineId::random()];
            let mut second = waiting(busier, 2, 600);
            second.body.load_per_core = 0.5;
            let view = View {
                samples: vec![waiting(pick, 2, 600), second],
                settings: settings(&[(pick, "pick"), (busier, "busier")]),
                online: BTreeSet::from([pick, busier]),
                helds: BTreeMap::new(),
                protocols: BTreeMap::new(),
            };
            let shown = preview(pick, &view);
            assert_eq!(shown.pick, Some(pick));
            assert_eq!(
                shown.room,
                BTreeMap::from([(pick, Room::Pick), (busier, Room::Room)])
            );
            assert!(shown.reasons.is_empty(), "{:?}", shown.reasons);
        }
    }

    #[tokio::test]
    async fn a_placed_scheduled_request_goes_to_a_machine_that_takes_scheduled_starts_and_writes_placed()
     {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac, w3] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let api = Arc::new(fleet(
            data.path(),
            &[
                (mac, "mac", 0.8, Some(SCHEDULED_STARTS_SINCE)),
                (w3, "foundry-w3", 0.1, Some(SCHEDULED_STARTS_SINCE - 1)),
            ],
            Answer::Starts,
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        let created = lock(&api.created).clone();
        assert_eq!(created.len(), 1);
        let (_, machine, workspace) = created[0].clone();
        assert_eq!(machine, mac);
        assert!(queue.list().is_empty());
        assert_eq!(
            *lock(&api.started),
            [Scheduling {
                origin: Some(origin()),
                limit_minutes: Some(45),
                on_limit: Some(OnLimit::Notify),
            }]
        );
        let Origin::Scheduled { schedule, slot } = origin() else {
            unreachable!()
        };
        let written = events(&api);
        assert_eq!(written.len(), 1, "{written:?}");
        let (owner, event) = &written[0];
        assert_eq!(*owner, hub, "only the machine whose queue held it writes");
        assert_eq!((event.schedule, event.slot), (schedule, slot));
        assert!(event.at.0 > 0);
        assert_eq!(
            event.event,
            TrailEvent::Placed {
                machine: mac,
                workspace
            }
        );
    }

    #[tokio::test]
    async fn a_failed_scheduled_placement_writes_place_failed_with_its_sentence() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac] = [MachineId::random(), MachineId::random()];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE))],
            Answer::Refuses("the gateway is down"),
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        let sentence =
            "nightly was made on mac, but its session did not start: the gateway is down";
        let listed = queue.list();
        assert_eq!(listed[0].state, Phase::Failed);
        assert_eq!(listed[0].error.as_deref(), Some(sentence));
        let written = events(&api);
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, hub);
        assert_eq!(
            written[0].1.event,
            TrailEvent::PlaceFailed {
                reason: sentence.to_owned()
            }
        );
    }

    #[tokio::test]
    async fn a_scheduled_request_that_waits_again_writes_neither_event() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac] = [MachineId::random(), MachineId::random()];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE))],
            Answer::Down,
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        let listed = queue.list();
        assert_eq!(listed[0].state, Phase::Waiting);
        assert_eq!(listed[0].reasons, ["mac: its link is down"]);
        assert!(events(&api).is_empty());
    }

    #[tokio::test]
    async fn an_offline_machine_is_named_offline_not_older_for_a_scheduled_request() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac, w3] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let mut fleet = fleet(
            data.path(),
            &[
                (mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE - 1)),
                (w3, "foundry-w3", 0.2, None),
            ],
            Answer::Starts,
        );
        fleet.online = BTreeSet::from([w3]);
        let api = Arc::new(fleet);
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        assert!(lock(&api.asked).is_empty());
        let listed = queue.list();
        assert_eq!(listed[0].state, Phase::Waiting);
        assert_eq!(
            listed[0].reasons,
            ["mac: offline".to_owned(), format!("foundry-w3: {OLDER}")]
        );
    }

    #[tokio::test]
    async fn a_scheduled_request_whose_machine_is_unreachable_is_not_sent_on_to_an_older_one() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac, w3] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let api = Arc::new(fleet(
            data.path(),
            &[
                (mac, "mac", 0.8, Some(SCHEDULED_STARTS_SINCE)),
                (w3, "foundry-w3", 0.1, Some(SCHEDULED_STARTS_SINCE - 1)),
            ],
            Answer::Down,
        ));
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        assert_eq!(*lock(&api.asked), [mac]);
        assert!(lock(&api.started).is_empty());
        let listed = queue.list();
        assert_eq!(listed[0].state, Phase::Waiting);
        assert_eq!(
            listed[0].reasons,
            [
                format!("foundry-w3: {OLDER}"),
                "mac: its link is down".to_owned()
            ]
        );
        assert!(events(&api).is_empty());
    }

    #[tokio::test]
    async fn an_unscheduled_placement_writes_no_event_and_a_machine_holding_no_request_writes_none()
    {
        let data = tempfile::tempdir().unwrap();
        let [hub, other, mac] = [
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        ];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE))],
            Answer::Refuses("the gateway is down"),
        ));
        let idle = Arc::new(Queue::new(other));
        round(&idle, &api).await;
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("fix", None), Vec::new());
        round(&queue, &api).await;
        assert_eq!(queue.list()[0].state, Phase::Failed);
        let everything = lock(&api.store).schedule_events_since(EpochMs(0)).unwrap();
        assert!(everything.is_empty(), "{everything:?}");
    }

    #[tokio::test]
    async fn a_placed_that_cannot_be_written_still_ends_the_request_placed() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac] = [MachineId::random(), MachineId::random()];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE))],
            Answer::Starts,
        ));
        lock(&api.store).fail(crate::store::Op::ApplyFactory, 1);
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        assert_eq!(lock(&api.store).failing(crate::store::Op::ApplyFactory), 0);
        assert_eq!(lock(&api.created).len(), 1);
        assert!(queue.list().is_empty());
        assert!(events(&api).is_empty());
    }

    #[tokio::test]
    async fn a_place_failed_that_cannot_be_written_still_ends_the_request_failed() {
        let data = tempfile::tempdir().unwrap();
        let [hub, mac] = [MachineId::random(), MachineId::random()];
        let api = Arc::new(fleet(
            data.path(),
            &[(mac, "mac", 0.1, Some(SCHEDULED_STARTS_SINCE))],
            Answer::Refuses("the gateway is down"),
        ));
        lock(&api.store).fail(crate::store::Op::ApplyFactory, 1);
        let queue = Arc::new(Queue::new(hub));
        queue.wait(want("nightly", Some(origin())), Vec::new());
        round(&queue, &api).await;
        assert_eq!(lock(&api.store).failing(crate::store::Op::ApplyFactory), 0);
        let listed = queue.list();
        assert_eq!(listed[0].state, Phase::Failed);
        assert_eq!(
            listed[0].error.as_deref(),
            Some("nightly was made on mac, but its session did not start: the gateway is down")
        );
        assert!(events(&api).is_empty());
    }
}

#[cfg(test)]
mod fleet_limits {
    use foundry_proto::settings::{Limits, Machine};
    use foundry_proto::units::Bytes;

    use super::*;

    struct Held {
        store: Arc<Mutex<Store>>,
        online: BTreeSet<MachineId>,
    }

    impl Makes for Held {
        fn store(&self) -> &Arc<Mutex<Store>> {
            &self.store
        }

        fn online(&self) -> BTreeSet<MachineId> {
            self.online.clone()
        }

        fn create_on<'a>(
            &'a self,
            _: MachineId,
            _: ProjectId,
            _: &'a str,
            _: &'a str,
            _: bool,
        ) -> BoxFuture<'a, Result<Created, CallError>> {
            Box::pin(async { panic!("reading the limits creates nothing") })
        }

        fn start_on<'a>(
            &'a self,
            _: MachineId,
            _: WorkspaceId,
            _: &'a str,
            _: Option<&'a str>,
            _: Option<&'a str>,
            _: Scheduling,
        ) -> BoxFuture<'a, Result<Started, CallError>> {
            Box::pin(async { panic!("reading the limits starts nothing") })
        }

        fn protocols(&self) -> BTreeMap<MachineId, u16> {
            BTreeMap::new()
        }
    }

    fn sample(owner: MachineId, sessions: u32, free_disk: u64) -> Record<MachineSample> {
        Record {
            owner,
            version: 1,
            deleted: false,
            body: MachineSample {
                load_per_core: 0.1,
                free_data_volume: Bytes(free_disk),
                sessions,
                ..MachineSample::fixture()
            },
        }
    }

    fn view() -> (MachineId, MachineId, View) {
        let [full, roomy] = [MachineId::random(), MachineId::random()];
        let settings = SharedSettings {
            machines: [(full, "full"), (roomy, "roomy")]
                .map(|(id, name)| Machine {
                    id,
                    name: name.into(),
                    address: String::new(),
                    key: Default::default(),
                })
                .into(),
            fleet_limits: Some(Limits {
                max_sessions: 2,
                max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                min_free_disk: Bytes(50_000_000_000),
            }),
            ..SharedSettings::default()
        };
        let view = View {
            samples: vec![
                sample(full, 2, 10_000_000_000),
                sample(roomy, 1, 60_000_000_000),
            ],
            settings,
            online: [full, roomy].into(),
            helds: BTreeMap::new(),
            protocols: BTreeMap::new(),
        };
        (full, roomy, view)
    }

    const OVER: [&str; 2] = [
        "sessions 2 at limit 2",
        "free disk 10.0 GB under limit 50.0 GB",
    ];

    #[test]
    fn a_task_and_the_preview_pass_over_a_machine_at_the_fleets_limits() {
        let (full, roomy, view) = view();
        let (picked, _kept) = Queue::new(roomy)
            .pick(&view, &BTreeSet::new(), None, false)
            .unwrap();
        assert_eq!(picked, roomy);
        let shown = preview(roomy, &view);
        assert_eq!(shown.pick, Some(roomy));
        assert_eq!(
            shown.room[&full],
            Room::Full {
                over: OVER.map(str::to_owned).into()
            }
        );
    }

    #[tokio::test]
    async fn the_warning_and_the_reason_name_the_fleets_limits() {
        let (full, roomy, view) = view();
        let data = tempfile::tempdir().unwrap();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        for sample in &view.samples {
            store
                .apply(&AnyRecord::MachineSample(sample.clone()), sample.owner)
                .unwrap();
        }
        let why = |machine| why_not(&store, &view.settings, &view.online, machine).unwrap();
        assert_eq!(why(full), Some(format!("full: {}", OVER.join(", "))));
        assert_eq!(why(roomy), None);

        let settings = SharedSettings {
            seq: store.settings().unwrap().seq + 1,
            ..view.settings.clone()
        };
        assert!(store.apply_settings(settings).unwrap());
        let api = Held {
            store: Arc::new(Mutex::new(store)),
            online: view.online.clone(),
        };
        let queue = Queue::new(roomy);
        let warning = queue.warning(&api, full).await.unwrap().unwrap();
        for over in OVER {
            assert!(warning.contains(over), "{warning}");
        }
        assert_eq!(queue.warning(&api, roomy).await.unwrap(), None);
    }
}
