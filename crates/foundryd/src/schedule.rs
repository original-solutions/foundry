//! When a schedule runs, and the loop that starts it. A slot is an instant, in milliseconds since
//! the epoch, that a schedule's [`When`] gives on one civil date of its own zone. Three pure
//! functions over a [`Schedule`] and a time say which slots there are:
//!
//! - [`latest_due`] gives the latest slot at or before `now` that is later than both `armed` and
//!   `fired`, or `None`. Several missed slots give one run: only the latest is returned, and
//!   recording it moves `fired` past the rest.
//! - [`next`] gives the first slot strictly after `now`, `armed` and `fired`, or `None` when the
//!   schedule is paused. A wall clock stepped back never shows a spent slot.
//! - [`workspace_name`] gives `<name>-<YYMMDD>-<HHMM>`, the slot's date and time in the zone.
//!
//! A civil date gives at most one slot. A time that does not exist that day, in the
//! spring-forward gap, resolves with [`Disambiguation::Compatible`]: 02:30 becomes 03:30. A time
//! that happens twice resolves to its first instant.
//!
//! Every zone lookup goes through [`jiff::tz::TimeZoneDatabase::bundled`], never jiff's global
//! database, which prefers the system's zoneinfo, so every machine agrees on each slot. [`zone`]
//! is the one lookup, and the schedule routes validate a zone with it. A zone that does not load
//! makes a schedule never due. These three functions read no clock and do no I/O; [`run`] does.
//!
//! [`run`] is the firing loop, on every machine; only the acting coordinator fires. Every
//! [`EVERY`] of tokio time, starting one tick after it starts, it looks at each schedule that is
//! not paused and whose project is held, and for each with a slot due ([`latest_due`] on the wall
//! clock it shares with the coordinator) it records the slot with
//! [`Edit::ScheduleFired`](foundry_proto::settings::Edit::ScheduleFired), and only once that is
//! numbered puts the run in this machine's placement queue
//! ([`Queue::wait`](crate::placement::Queue::wait)), which makes the workspace and starts its
//! session on whichever machine has room. A refused edit, or one with no answer, places nothing,
//! and the next tick looks at the slot again. An edit with no answer may have been numbered all the
//! same, forwarded to a machine that took the role, say: once the copy that holds it lands, a later
//! tick finds the slot spent and skips it, so that run is lost, and its log line says it may be.
//! The slot is recorded before the run is placed, and the queue lives in memory, so a coordinator
//! that stops between the two, or while the run waits in the queue for a machine with room, loses
//! that run. A daemon that stops on its own terms logs each request it drops by its workspace name,
//! which carries the slot ([`Queue::drop_all`](crate::placement::Queue::drop_all)); a crash drops
//! them with no line. That is a trade made on purpose; the slot stays recorded and the next one
//! runs as normal. A slot runs at most once except in the two cases the spec's Risks accept: two
//! sides of a split that cannot reach each other each act and each fire it, and a handoff repeats
//! it when the new acting machine has not merged the other's `fired` by the end of its hold (the
//! old coordinator died after placing the run, or the copy took longer than the hold). When the
//! sides meet, `fired` merges to the later slot, so no slot runs a third time.
//!
//! **The hold.** The loop fires only once this machine has acted on every tick for the last
//! [`HOLD`] of tokio time, and no two ticks were more than [`GAP`] apart by [`crate::clock`],
//! which counts through sleep while tokio time does not. A start, a wake or a role change
//! restarts the hold, and a tick whose acting state cannot be read fires nothing. A pass that
//! finds, before a schedule or after its fired edit, that the clock moved more than [`GAP`] past
//! tokio time since its tick slept on the way: it stops there and places nothing more, so a slot
//! recorded in that edit is not run. A pass that is only slow is not a sleep, and places every
//! run it records. When it took more than [`GAP`], though, the tick after it comes more than
//! [`GAP`] after the last by [`crate::clock`], so that tick restarts the hold, as the tick rule
//! above says.
//!
//! A Mac first in priority wakes believing it acts, on a copy from before it slept, because
//! [`Peers::online`](crate::sync::Peers::online) ages peers on tokio time; the hold gives the
//! other machine's copy, holding the slot it fired, time to land first.
//!
//! [`Disambiguation::Compatible`]: jiff::tz::Disambiguation::Compatible

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use foundry_proto::away::{ScheduleEvent, TrailEvent};
use foundry_proto::factory::{FactoryBody, HubSkill, MachineHeld};
use foundry_proto::ids::{MachineId, ScheduleId};
use foundry_proto::record::Origin;
use foundry_proto::settings::{Day, Edit, Schedule, SharedSettings, Stamp, When};
use foundry_proto::units::EpochMs;
use futures::future::BoxFuture;
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{TimeZone, TimeZoneDatabase};
use tokio::time::{Instant, MissedTickBehavior};

use crate::clock::Clock;
use crate::placement::{Queue, Want};
use crate::store::{Store, StoreError};
use crate::sync::on_store;
use crate::wall::WallClock;

/// The bundled zone database, built once.
static ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

/// How many civil dates back [`latest_due`] looks: a weekly slot is at most seven dates old, and
/// the rest is slack for a zone that skips or repeats a date.
const LOOK_BACK: usize = 10;

/// How many civil dates ahead [`next`] looks, from the date before its floor.
const LOOK_AHEAD: usize = 16;

/// The zone `name` in the bundled database, `None` when it has no such zone.
pub fn zone(name: &str) -> Option<TimeZone> {
    ZONES.get(name).ok()
}

/// The latest slot of `s` at or before `now` that is later than both `s.armed` and `s.fired`,
/// or `None`. A paused schedule is not looked at here: the caller skips it.
pub fn latest_due(s: &Schedule, now: u64) -> Option<u64> {
    let tz = zone(&s.zone)?;
    let now_ts = timestamp(now)?;
    let mut date = tz.to_datetime(now_ts).date();
    for _ in 0..LOOK_BACK {
        if let Some(slot) = slot_on(&tz, s.when, date).filter(|slot| *slot <= now_ts) {
            // Older dates give slots no later than this one, so none of them can be due.
            let slot = millis(slot)?;
            let spent = slot <= s.armed.0 || s.fired.is_some_and(|fired| slot <= fired.0);
            return (!spent).then_some(slot);
        }
        date = date.yesterday().ok()?;
    }
    None
}

/// The first slot of `s` strictly after `now`, `s.armed` and `s.fired`, or `None` when `s` is
/// paused. A clock stepped back to before `fired` still gives the slot after `fired`.
pub fn next(s: &Schedule, now: u64) -> Option<u64> {
    if s.paused {
        return None;
    }
    let tz = zone(&s.zone)?;
    let floor = now.max(s.armed.0).max(s.fired.map_or(0, |fired| fired.0));
    let floor_ts = timestamp(floor)?;
    // A day early, so a slot an offset away from the floor's date is not missed.
    let mut date = tz.to_datetime(floor_ts).date().yesterday().ok()?;
    for _ in 0..LOOK_AHEAD {
        if let Some(slot) = slot_on(&tz, s.when, date).filter(|slot| *slot > floor_ts) {
            return millis(slot);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// `<name>-<YYMMDD>-<HHMM>`: `s`'s name and `slot` as a date and time in `s`'s zone. `None` when
/// the zone does not load.
pub fn workspace_name(s: &Schedule, slot: u64) -> Option<String> {
    let tz = zone(&s.zone)?;
    let at = tz.to_datetime(timestamp(slot)?);
    Some(format!(
        "{}-{:02}{:02}{:02}-{:02}{:02}",
        s.name,
        at.year().rem_euclid(100),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    ))
}

/// How often the firing loop looks at the schedules, on tokio time.
pub const EVERY: Duration = Duration::from_secs(15);

/// How long this machine must have acted, on every tick, before it fires: twice
/// [`OFFLINE_AFTER`](crate::sync::OFFLINE_AFTER), so a peer's copy lands first.
pub const HOLD: Duration = Duration::from_secs(30);

/// Two ticks further apart than this by [`crate::clock`] mean the machine slept between them.
pub const GAP: Duration = Duration::from_secs(30);

const REWRITE_TRIES: u32 = 24 * 60 * 60 / EVERY.as_secs() as u32;

/// Fires each due schedule while this machine acts, for as long as the daemon runs ([`self`]).
/// `wall` is the wall clock the coordinator judges schedule edits by.
pub async fn run(
    coordinator: Arc<dyn Fires>,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    placements: Arc<Queue>,
    wall: Arc<dyn WallClock>,
) {
    let live = Live {
        coordinator,
        me,
        store,
        placements,
    };
    run_with(live, wall, crate::clock::system()).await;
}

/// What the loop asks of this machine: the role, the settings it holds, the fired edit and the
/// placement queue. [`Live`] in the daemon.
pub(crate) trait Here: Send + Sync + 'static {
    /// This machine.
    fn me(&self) -> MachineId;
    /// The machine that acts, as this one sees it now.
    fn acting(&self) -> impl Future<Output = Result<MachineId, StoreError>> + Send;
    /// The shared settings this machine holds.
    fn settings(&self) -> impl Future<Output = Result<SharedSettings, StoreError>> + Send;
    /// Records `slot` as fired for schedule `id`, through the coordinator.
    fn fired(
        &self,
        id: ScheduleId,
        slot: u64,
    ) -> impl Future<Output = Result<Stamp, NotFired>> + Send;
    fn helds(
        &self,
    ) -> impl Future<Output = Result<BTreeMap<MachineId, MachineHeld>, StoreError>> + Send;
    fn change(&self, edit: Edit) -> impl Future<Output = Result<(), NotFired>> + Send;
    /// Puts a run in this machine's placement queue.
    fn place(&self, want: Want);
    fn trail(&self, event: ScheduleEvent) -> impl Future<Output = ()> + Send;
}

pub trait Fires: Send + Sync {
    fn acting(&self) -> BoxFuture<'_, Result<MachineId, StoreError>>;
    fn fired(&self, id: ScheduleId, slot: EpochMs) -> BoxFuture<'_, Result<Stamp, NotFired>>;
    fn change(&self, edit: Edit) -> BoxFuture<'_, Result<Stamp, NotFired>>;
}

#[derive(Debug, thiserror::Error)]
pub enum NotFired {
    #[error("{0}")]
    Unanswered(String),
    #[error("{0}")]
    Refused(String),
}

/// This machine's coordinator and its placement queue.
pub(crate) struct Live {
    pub(crate) coordinator: Arc<dyn Fires>,
    pub(crate) me: MachineId,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) placements: Arc<Queue>,
}

impl Here for Live {
    fn me(&self) -> MachineId {
        self.me
    }

    async fn acting(&self) -> Result<MachineId, StoreError> {
        self.coordinator.acting().await
    }

    async fn settings(&self) -> Result<SharedSettings, StoreError> {
        on_store(&self.store, |store| store.settings()).await
    }

    async fn helds(&self) -> Result<BTreeMap<MachineId, MachineHeld>, StoreError> {
        on_store(&self.store, |store| store.helds()).await
    }

    async fn change(&self, edit: Edit) -> Result<(), NotFired> {
        self.coordinator.change(edit).await.map(|_| ())
    }

    async fn fired(&self, id: ScheduleId, slot: u64) -> Result<Stamp, NotFired> {
        self.coordinator.fired(id, EpochMs(slot)).await
    }

    fn place(&self, want: Want) {
        self.placements.wait(want, Vec::new());
    }

    async fn trail(&self, event: ScheduleEvent) {
        let me = self.me;
        let (schedule, slot) = (event.schedule, event.slot);
        let body = FactoryBody::ScheduleEvent(event);
        if let Err(error) =
            on_store(&self.store, move |store| store.write_own_factory(me, body)).await
        {
            tracing::warn!(
                "schedule {schedule}: the trail of slot {} was not written: {error}",
                slot.0
            );
        }
    }
}

/// The hold ([`self`]): how long this machine has acted on every tick, and when the last tick
/// was by the clock that counts through sleep.
#[derive(Default)]
struct Hold {
    /// The first tick of the run of acting ticks the last one belongs to, on tokio time.
    since: Option<Instant>,
    /// The last tick, by the clock that counts through sleep.
    last: Option<Duration>,
}

impl Hold {
    /// Notes a tick at `at` on tokio time and `read` on the clock that counts through sleep,
    /// with `acting` whether this machine acted on it, and says whether it may fire.
    fn tick(&mut self, at: Instant, read: Duration, acting: bool) -> bool {
        let woke = self
            .last
            .is_some_and(|last| read.saturating_sub(last) > GAP);
        self.last = Some(read);
        if !acting || woke {
            self.since = None;
        }
        if !acting {
            return false;
        }
        let since = *self.since.get_or_insert(at);
        at.duration_since(since) >= HOLD
    }
}

/// The loop of [`run`], on `here`, `wall` and `clock`, the clock that counts through sleep.
pub(crate) async fn run_with(here: impl Here, wall: Arc<dyn WallClock>, clock: Arc<dyn Clock>) {
    let mut every = tokio::time::interval_at(Instant::now() + EVERY, EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut hold = Hold::default();
    // The schedules whose zone did not load, each logged once.
    let mut lost = BTreeSet::new();
    let mut rewrote = false;
    let mut tries = 0;
    loop {
        every.tick().await;
        let (at, read) = (Instant::now(), clock.now());
        let acting = match here.acting().await {
            Ok(acting) => acting == here.me(),
            Err(error) => {
                tracing::warn!("schedules: who acts cannot be read, so nothing fires: {error}");
                false
            }
        };
        if !hold.tick(at, read, acting) {
            continue;
        }
        let mut settings = match here.settings().await {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!("schedules: the settings cannot be read, so nothing fires: {error}");
                continue;
            }
        };
        if !rewrote {
            tries += 1;
            rewrote = drop_plugin_prefix(&here, &mut settings).await;
            if !rewrote && tries >= REWRITE_TRIES {
                rewrote = true;
                tracing::warn!(
                    "schedules: a day of passes did not map every /foundry: prompt, so the rest \
                     are left as they are until the next start"
                );
            }
        }
        // A sleep moves the clock that counts through it and not tokio time; a slow edit moves
        // both.
        let slept = || {
            let counted = clock.now().saturating_sub(read);
            counted.saturating_sub(at.elapsed()) > GAP
        };
        fire_due(&here, &settings, wall.now(), slept, &mut lost).await;
    }
}

pub(crate) fn rewritten(prompt: &str, hubs: &[&HubSkill]) -> Option<String> {
    let rest = prompt.strip_prefix("/foundry:")?;
    let end = rest
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    let (name, tail) = rest.split_at(end);
    if name.is_empty() {
        return None;
    }
    let folder = if hubs.iter().any(|s| s.name == name) {
        name
    } else {
        hubs.iter()
            .find(|s| s.alias.as_deref() == Some(name))?
            .name
            .as_str()
    };
    Some(format!("/{folder}{tail}"))
}

async fn drop_plugin_prefix(here: &impl Here, settings: &mut SharedSettings) -> bool {
    let held = match here.helds().await {
        Ok(held) => held,
        Err(error) => {
            tracing::warn!(
                "schedules: what machines hold cannot be read, so no prompt is rewritten this \
                 pass: {error}"
            );
            return false;
        }
    };
    let hubs: Vec<&HubSkill> = held
        .values()
        .filter_map(|h| h.hub.as_ref())
        .flatten()
        .collect();
    let reported = !held.is_empty() && held.values().all(|h| h.hub.is_some());
    let mut refused = false;
    for s in settings.schedules.values_mut() {
        let Some(prompt) = rewritten(&s.prompt, &hubs) else {
            continue;
        };
        let edit = Edit::ChangeSchedule {
            id: s.id,
            model: s.model.clone(),
            prompt: prompt.clone(),
            when: s.when,
            effort: None,
            limit_minutes: None,
            on_limit: None,
        };
        match here.change(edit).await {
            Ok(()) => s.prompt = prompt,
            Err(error) => {
                refused = true;
                tracing::warn!(
                    "schedule {}: its prompt could not be rewritten: {error}",
                    s.id
                );
            }
        }
    }
    let open = settings
        .schedules
        .values()
        .any(|s| s.prompt.starts_with("/foundry:"));
    !refused && (reported || !open)
}

/// Fires each schedule in `settings` with a slot due at `now`: not paused, its project held,
/// and its zone loaded. A zone that does not load is logged once for each schedule, in `lost`.
/// Once `slept` says the machine slept since the tick, before a schedule or after its fired edit,
/// it fires and places no more: the copy it holds may be from before the sleep. The next tick sees
/// the gap and restarts the hold.
async fn fire_due(
    here: &impl Here,
    settings: &SharedSettings,
    now: u64,
    slept: impl Fn() -> bool,
    lost: &mut BTreeSet<ScheduleId>,
) {
    for s in settings.schedules.values() {
        if slept() {
            tracing::info!(
                "schedules: this machine slept during a pass, so it fires nothing more and holds \
                 again"
            );
            return;
        }
        if s.paused || !settings.projects.iter().any(|p| p.id == s.project) {
            continue;
        }
        let Some(tz) = zone(&s.zone) else {
            if lost.insert(s.id) {
                tracing::warn!(
                    "schedule {}: its zone {:?} is not in the bundled database, so it never runs",
                    s.id,
                    s.zone
                );
            }
            continue;
        };
        let Some(slot) = latest_due(s, now) else {
            continue;
        };
        let (Some(name), Some(at)) = (workspace_name(s, slot), timestamp(slot)) else {
            continue;
        };
        match here.fired(s.id, slot).await {
            Ok(_) => {
                here.trail(ScheduleEvent {
                    schedule: s.id,
                    slot: EpochMs(slot),
                    at: EpochMs(now),
                    event: TrailEvent::Fired {
                        name: s.name.clone(),
                    },
                })
                .await;
            }
            // The edit may have been numbered all the same: the next tick then finds the slot
            // spent, and the run is lost, the at-most-once side of the trade.
            Err(error @ NotFired::Unanswered(_)) => {
                tracing::warn!(
                    "schedule {}: no run is placed, and its slot may have been recorded all the \
                     same, so its run may be lost: {error}",
                    s.id
                );
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    "schedule {}: its slot was not recorded, so no run is placed: {error}",
                    s.id
                );
                continue;
            }
        }
        if slept() {
            tracing::warn!(
                "schedule {}: its slot was recorded, but this machine slept during the edit, so \
                 no run is placed for it",
                s.id
            );
            return;
        }
        tracing::info!(
            "schedule {} fired for {}, workspace {name}",
            s.id,
            at.display_with_offset(tz.to_offset(at))
        );
        here.place(Want {
            project: s.project,
            base: s.base.clone().unwrap_or_default(),
            name,
            model: s.model.clone(),
            prompt: Some(s.prompt.clone()),
            effort: s.effort.clone(),
            origin: Some(Origin::Scheduled {
                schedule: s.id,
                slot: EpochMs(slot),
            }),
            limit_minutes: Some(s.limit_minutes()),
            on_limit: Some(s.on_limit()),
        });
    }
}

pub(crate) fn timestamp(ms: u64) -> Option<Timestamp> {
    Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()
}

fn millis(ts: Timestamp) -> Option<u64> {
    u64::try_from(ts.as_millisecond()).ok()
}

/// Whether `when` has a slot on `date`, and the clock time of it.
fn clock(when: When, date: Date) -> Option<(u8, u8)> {
    let weekday = date.weekday();
    match when {
        When::Day { hour, minute } => Some((hour.get(), minute.get())),
        When::Weekday { hour, minute } => (!matches!(weekday, Weekday::Saturday | Weekday::Sunday))
            .then_some((hour.get(), minute.get())),
        When::Week { day, hour, minute } => {
            (weekday == weekday_of(day)).then_some((hour.get(), minute.get()))
        }
    }
}

fn weekday_of(day: Day) -> Weekday {
    match day {
        Day::Mon => Weekday::Monday,
        Day::Tue => Weekday::Tuesday,
        Day::Wed => Weekday::Wednesday,
        Day::Thu => Weekday::Thursday,
        Day::Fri => Weekday::Friday,
        Day::Sat => Weekday::Saturday,
        Day::Sun => Weekday::Sunday,
    }
}

/// The slot `when` gives on `date` in `tz`: the gap's shifted time, or a repeated time's first
/// instant. `None` when `when` skips the date.
fn slot_on(tz: &TimeZone, when: When, date: Date) -> Option<Timestamp> {
    let (hour, minute) = clock(when, date)?;
    let time = Time::new(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0).ok()?;
    let at: DateTime = date.to_datetime(time);
    tz.to_ambiguous_timestamp(at).compatible().ok()
}

#[cfg(test)]
mod tests {
    use foundry_proto::ids::{ProjectId, ScheduleId};
    use foundry_proto::settings::{Day, Hour, Minute, Schedule, When};

    use super::*;

    /// Milliseconds since the epoch of an RFC 3339 instant.
    fn ms(text: &str) -> u64 {
        text.parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    fn schedule(when: When, zone: &str, armed: u64, fired: Option<u64>) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
            project: ProjectId::random(),
            base: None,
            name: "nightly-deps".into(),
            model: "sonnet".into(),
            prompt: "update the dependencies".into(),
            when,
            zone: zone.into(),
            paused: false,
            armed: EpochMs(armed),
            fired: fired.map(EpochMs),
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: foundry_proto::settings::Stamp::NONE,
        }
    }

    const NINE: When = When::Day {
        hour: Hour::new(9).unwrap(),
        minute: Minute::new(0).unwrap(),
    };
    const BRISBANE: &str = "Australia/Brisbane";
    const NEW_YORK: &str = "America/New_York";

    #[test]
    fn a_slot_inside_the_window_is_due_once_armed_before_it() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), None);
        assert_eq!(
            latest_due(&s, ms("2026-12-01T09:00:30+10:00")),
            Some(ms("2026-12-01T09:00:00+10:00"))
        );
    }

    #[test]
    fn three_missed_mornings_give_one_catch_up_run() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), Some(slot));
        assert_eq!(
            latest_due(&s, ms("2026-12-04T10:00:00+10:00")),
            Some(ms("2026-12-04T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_schedule_armed_after_todays_slot_is_not_due() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T10:00:00+10:00"), None);
        assert_eq!(latest_due(&s, ms("2026-12-01T10:01:00+10:00")), None);
        assert_eq!(
            next(&s, ms("2026-12-01T10:01:00+10:00")),
            Some(ms("2026-12-02T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_slot_at_or_before_fired_is_not_due_again() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, 0, Some(slot));
        assert_eq!(latest_due(&s, slot), None);
        assert_eq!(latest_due(&s, slot + 60_000), None);
    }

    #[test]
    fn weekdays_skip_the_weekend_and_next_is_monday() {
        let friday = ms("2026-12-04T09:00:00+10:00");
        let s = schedule(
            When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            BRISBANE,
            ms("2026-12-01T08:00:00+10:00"),
            Some(friday),
        );
        let saturday = ms("2026-12-05T12:00:00+10:00");
        assert_eq!(latest_due(&s, saturday), None);
        assert_eq!(next(&s, saturday), Some(ms("2026-12-07T09:00:00+10:00")));
    }

    #[test]
    fn a_weekly_schedule_runs_on_its_day_only() {
        let s = schedule(
            When::Week {
                day: Day::Wed,
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(30).unwrap(),
            },
            BRISBANE,
            ms("2026-12-01T08:00:00+10:00"),
            None,
        );
        assert_eq!(
            next(&s, ms("2026-12-01T12:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        assert_eq!(
            latest_due(&s, ms("2026-12-08T12:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        assert_eq!(
            next(&s, ms("2026-12-02T09:30:00+10:00")),
            Some(ms("2026-12-09T09:30:00+10:00"))
        );
    }

    #[test]
    fn a_weekly_slot_seven_dates_back_is_still_due() {
        let wednesday = When::Week {
            day: Day::Wed,
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(30).unwrap(),
        };
        // Down from before Wednesday's slot until the next Wednesday, before that day's slot.
        let s = schedule(wednesday, BRISBANE, ms("2026-12-01T08:00:00+10:00"), None);
        assert_eq!(
            latest_due(&s, ms("2026-12-09T08:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        // The same seven dates back across New York's spring-forward change on 2027-03-14.
        let s = schedule(wednesday, NEW_YORK, ms("2027-03-09T08:00:00-05:00"), None);
        assert_eq!(
            latest_due(&s, ms("2027-03-17T08:00:00-04:00")),
            Some(ms("2027-03-10T09:30:00-05:00"))
        );
    }

    #[test]
    fn next_is_strictly_after_now() {
        let s = schedule(NINE, BRISBANE, 0, None);
        let slot = ms("2026-12-01T09:00:00+10:00");
        assert_eq!(next(&s, slot - 1), Some(slot));
        assert_eq!(next(&s, slot), Some(ms("2026-12-02T09:00:00+10:00")));
    }

    #[test]
    fn a_clock_stepped_back_never_shows_a_spent_slot() {
        let fired = ms("2026-12-04T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), Some(fired));
        // The clock now reads two days before the slot that was fired.
        assert_eq!(
            next(&s, ms("2026-12-02T12:00:00+10:00")),
            Some(ms("2026-12-05T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_clock_stepped_back_before_armed_shows_the_slot_after_armed() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-10T10:00:00+10:00"), None);
        assert_eq!(
            next(&s, ms("2026-12-01T12:00:00+10:00")),
            Some(ms("2026-12-11T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_paused_schedule_has_no_next() {
        let mut s = schedule(NINE, BRISBANE, 0, None);
        s.paused = true;
        assert_eq!(next(&s, ms("2026-12-01T12:00:00+10:00")), None);
    }

    #[test]
    fn an_unknown_zone_is_never_due() {
        let s = schedule(NINE, "Mars/Olympus_Mons", 0, None);
        let now = ms("2026-12-01T12:00:00+10:00");
        assert_eq!(latest_due(&s, now), None);
        assert_eq!(next(&s, now), None);
        assert_eq!(workspace_name(&s, now), None);
        assert!(zone("Mars/Olympus_Mons").is_none());
        assert!(zone(BRISBANE).is_some());
    }

    #[test]
    fn a_time_in_the_spring_forward_gap_runs_at_the_shifted_time() {
        let s = schedule(
            When::Day {
                hour: Hour::new(2).unwrap(),
                minute: Minute::new(30).unwrap(),
            },
            NEW_YORK,
            ms("2027-03-13T00:00:00-05:00"),
            None,
        );
        let slot = ms("2027-03-14T03:30:00-04:00");
        assert_eq!(next(&s, ms("2027-03-13T12:00:00-05:00")), Some(slot));
        assert_eq!(latest_due(&s, ms("2027-03-14T12:00:00-04:00")), Some(slot));
        // The day before has its ordinary 02:30, and the day after is ordinary again.
        assert_eq!(
            next(&s, ms("2027-03-12T12:00:00-05:00")),
            Some(ms("2027-03-13T02:30:00-05:00"))
        );
        assert_eq!(next(&s, slot), Some(ms("2027-03-15T02:30:00-04:00")));
    }

    #[test]
    fn a_time_that_happens_twice_runs_once_at_the_first() {
        let s = schedule(
            When::Day {
                hour: Hour::new(1).unwrap(),
                minute: Minute::new(30).unwrap(),
            },
            NEW_YORK,
            ms("2027-11-06T12:00:00-04:00"),
            None,
        );
        let first = ms("2027-11-07T01:30:00-04:00");
        assert_eq!(next(&s, ms("2027-11-06T12:00:00-04:00")), Some(first));
        // After the first, the repeat 01:30 EST is not a slot: the next one is the next day.
        assert_eq!(next(&s, first), Some(ms("2027-11-08T01:30:00-05:00")));
        assert_eq!(latest_due(&s, ms("2027-11-07T01:45:00-05:00")), Some(first));
    }

    #[test]
    fn the_workspace_name_is_the_stem_and_the_slot_in_the_zone() {
        let s = schedule(NINE, BRISBANE, 0, None);
        assert_eq!(
            workspace_name(&s, ms("2026-12-01T09:00:00+10:00")).as_deref(),
            Some("nightly-deps-261201-0900")
        );
        // 23:05 UTC is already tomorrow morning in Brisbane.
        assert_eq!(
            workspace_name(&s, ms("2026-12-01T23:05:00Z")).as_deref(),
            Some("nightly-deps-261202-0905")
        );
    }

    #[test]
    fn a_slot_is_due_at_its_instant_unless_armed_at_it() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, slot - 1, None);
        assert_eq!(latest_due(&s, slot), Some(slot));
        let s = schedule(NINE, BRISBANE, slot, None);
        assert_eq!(latest_due(&s, slot), None);
    }

    #[test]
    fn each_weekday_lands_on_its_own_date() {
        // Monday 2026-11-30 at noon.
        let monday = ms("2026-11-30T12:00:00+10:00");
        let days = [
            Day::Mon,
            Day::Tue,
            Day::Wed,
            Day::Thu,
            Day::Fri,
            Day::Sat,
            Day::Sun,
        ];
        for (offset, day) in days.into_iter().enumerate() {
            let when = When::Week {
                day,
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            };
            let s = schedule(when, BRISBANE, 0, None);
            // Monday 09:00 is already past at noon, so Monday's next is a week on.
            let date = if offset == 0 { 7 } else { offset };
            let expected = ms("2026-11-30T09:00:00+10:00") + date as u64 * 86_400_000;
            assert_eq!(next(&s, monday), Some(expected), "{day:?}");
        }
    }
}

#[cfg(test)]
mod firing {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::settings::{Hour, Minute, Project, Schedule, SharedSettings, Stamp, When};

    use super::*;
    use crate::api::Api;
    use crate::clock::Clock;
    use crate::coordinator::{Coordinator, CoordinatorError};
    use crate::placement::Want;
    use crate::store::{Store, StoreError};
    use crate::test_log::Logged;
    use crate::wall::WallClock;

    /// Milliseconds since the epoch of an RFC 3339 instant.
    fn ms(text: &str) -> u64 {
        text.parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    const SLOT: &str = "2026-12-01T09:00:00+10:00";
    const PROMPT: &str = "Sweep the dependencies; the secret word is marmalade.";

    struct FakeWall(AtomicU64);

    impl FakeWall {
        fn set(&self, now: u64) {
            self.0.store(now, Ordering::SeqCst);
        }
    }

    impl WallClock for FakeWall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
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

    fn project(n: u128) -> Project {
        Project {
            id: ProjectId(uuid::Uuid::from_u128(n)),
            name: format!("p{n}"),
            repo: format!("https://example.invalid/p{n}.git"),
        }
    }

    /// Schedule `n` of project `p`, daily at 09:00 in Brisbane, armed the evening before
    /// [`SLOT`] and never fired.
    fn daily(n: u128, p: u128, name: &str) -> Schedule {
        Schedule {
            id: ScheduleId(uuid::Uuid::from_u128(n)),
            project: project(p).id,
            base: Some("main".into()),
            name: name.into(),
            model: "opus".into(),
            prompt: PROMPT.into(),
            when: When::Day {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: EpochMs(ms("2026-11-30T20:00:00+10:00")),
            fired: None,
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: foundry_proto::settings::Stamp::NONE,
        }
    }

    /// This machine as the loop sees it, with the live coordinator and queue behind it, and
    /// switches a test turns: the machine it reads as acting (`None` for this one, `Err` for a
    /// read that fails) and whether the fired edit is refused.
    /// The clock that counts through sleep, as the rig sees it: the tokio time since it started,
    /// as the system clock moves while awake, plus the time the test says the machine slept.
    struct SleepClock {
        start: Instant,
        slept: Mutex<Duration>,
    }

    impl SleepClock {
        fn new() -> Self {
            Self {
                start: Instant::now(),
                slept: Mutex::new(Duration::ZERO),
            }
        }

        /// The machine sleeps for `by`: this clock moves and tokio time does not.
        fn advance(&self, by: Duration) {
            *self.slept.lock().unwrap() += by;
        }
    }

    impl Clock for SleepClock {
        fn now(&self) -> Duration {
            self.start.elapsed() + *self.slept.lock().unwrap()
        }
    }

    struct Switched {
        live: Live,
        acting: Mutex<Option<Result<MachineId, ()>>>,
        refuse: AtomicBool,
        /// The schedules whose fired edit is refused, beside `refuse`, which refuses every one.
        refused: Mutex<BTreeSet<ScheduleId>>,
        /// When set, the next settings read sleeps the machine for ten minutes mid-pass.
        doze: AtomicBool,
        /// When set, the next settings read fails.
        unreadable: AtomicBool,
        /// When set, the next fired edit is numbered but its answer never comes.
        unanswered: AtomicBool,
        /// When set, the next fired edit sleeps the machine for ten minutes before it answers.
        doze_in_edit: AtomicBool,
        /// The schedule of each fired edit sent, in order.
        sent: Mutex<Vec<ScheduleId>>,
        /// When set, the next fired edit takes 40 s, awake: tokio time moves, and the
        /// sleep-counting clock with it.
        slow_edit: AtomicBool,
        sleep: Arc<SleepClock>,
        hubs: Mutex<BTreeMap<MachineId, foundry_proto::factory::MachineHeld>>,
        changes: Mutex<Vec<foundry_proto::settings::Edit>>,
        order: Mutex<Vec<&'static str>>,
        prompts: Mutex<Vec<Option<String>>>,
        unheld: AtomicBool,
        unchanged: AtomicBool,
        refusing: AtomicBool,
        held_reads: AtomicU64,
    }

    impl Here for Arc<Switched> {
        fn me(&self) -> MachineId {
            self.live.me()
        }

        async fn acting(&self) -> Result<MachineId, StoreError> {
            let switched = *self.acting.lock().unwrap();
            match switched {
                None => self.live.acting().await,
                Some(Ok(other)) => Ok(other),
                Some(Err(())) => Err(StoreError::TooLarge {
                    what: "a test's acting read",
                    value: 0,
                }),
            }
        }

        async fn settings(&self) -> Result<SharedSettings, StoreError> {
            if self.unreadable.swap(false, Ordering::SeqCst) {
                return Err(StoreError::TooLarge {
                    what: "a test's settings read",
                    value: 0,
                });
            }
            let settings = self.live.settings().await;
            if self.doze.swap(false, Ordering::SeqCst) {
                self.sleep.advance(Duration::from_secs(600));
            }
            settings
        }

        async fn helds(
            &self,
        ) -> Result<BTreeMap<MachineId, foundry_proto::factory::MachineHeld>, StoreError> {
            self.held_reads.fetch_add(1, Ordering::SeqCst);
            if self.unheld.swap(false, Ordering::SeqCst) {
                return Err(StoreError::TooLarge {
                    what: "a test's held read",
                    value: 0,
                });
            }
            Ok(self.hubs.lock().unwrap().clone())
        }

        async fn change(&self, edit: foundry_proto::settings::Edit) -> Result<(), NotFired> {
            self.order.lock().unwrap().push("change");
            if self.unchanged.swap(false, Ordering::SeqCst) || self.refusing.load(Ordering::SeqCst)
            {
                return Err(NotFired::from(CoordinatorError::NoAnswer {
                    acting: self.live.me(),
                }));
            }
            self.changes.lock().unwrap().push(edit);
            Ok(())
        }

        async fn fired(&self, id: ScheduleId, slot: u64) -> Result<Stamp, NotFired> {
            self.order.lock().unwrap().push("fired");
            self.sent.lock().unwrap().push(id);
            if self.slow_edit.swap(false, Ordering::SeqCst) {
                let slow = Duration::from_secs(40);
                tokio::time::sleep(slow).await;
            }
            let fired = if self.refuse.load(Ordering::SeqCst)
                || self.refused.lock().unwrap().contains(&id)
            {
                Err(NotFired::from(CoordinatorError::Conflict {
                    reason: "refused by the test".into(),
                    field: None,
                    runs: Vec::new(),
                }))
            } else {
                self.live.fired(id, slot).await
            };
            if self.doze_in_edit.swap(false, Ordering::SeqCst) {
                self.sleep.advance(Duration::from_secs(600));
            }
            if self.unanswered.swap(false, Ordering::SeqCst) {
                return Err(NotFired::from(CoordinatorError::NoAnswer {
                    acting: self.live.me(),
                }));
            }
            fired
        }

        fn place(&self, want: Want) {
            self.prompts.lock().unwrap().push(want.prompt.clone());
            self.live.place(want);
        }

        async fn trail(&self, event: ScheduleEvent) {
            self.live.trail(event).await;
        }
    }

    /// One machine alone, holding projects 1 and 2 and `schedules`, with its loop running on a
    /// fake wall clock at `now` and a fake sleep-counting clock.
    struct Rig {
        _dir: tempfile::TempDir,
        here: Arc<Switched>,
        wall: Arc<FakeWall>,
        sleep: Arc<SleepClock>,
        api: Api,
        looping: tokio::task::JoinHandle<()>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.looping.abort();
        }
    }

    impl Rig {
        fn start(schedules: &[Schedule], now: u64) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
            let settings = SharedSettings {
                seq: 1,
                projects: vec![project(1), project(2)],
                schedules: schedules
                    .iter()
                    .map(|s| (s.id, s.clone()))
                    .collect::<BTreeMap<_, _>>(),
                ..SharedSettings::default()
            };
            assert!(store.apply_settings(settings).unwrap());
            let store = Arc::new(Mutex::new(store));
            let api = api_over(me, store.clone(), dir.path());
            let wall = Arc::new(FakeWall(AtomicU64::new(now)));
            let coordinator = Arc::new(
                Coordinator::new(me, store, api.peers.clone())
                    .with_wall_clock(Arc::clone(&wall) as _),
            );
            let sleep = Arc::new(SleepClock::new());
            let here = Arc::new(Switched {
                live: Live {
                    coordinator,
                    me,
                    store: api.store.clone(),
                    placements: api.placements.clone(),
                },
                acting: Mutex::new(None),
                refuse: AtomicBool::new(false),
                refused: Mutex::new(BTreeSet::new()),
                doze: AtomicBool::new(false),
                unreadable: AtomicBool::new(false),
                unanswered: AtomicBool::new(false),
                doze_in_edit: AtomicBool::new(false),
                sent: Mutex::new(Vec::new()),
                slow_edit: AtomicBool::new(false),
                sleep: Arc::clone(&sleep),
                hubs: Mutex::new(BTreeMap::new()),
                changes: Mutex::new(Vec::new()),
                order: Mutex::new(Vec::new()),
                prompts: Mutex::new(Vec::new()),
                unheld: AtomicBool::new(false),
                unchanged: AtomicBool::new(false),
                refusing: AtomicBool::new(false),
                held_reads: AtomicU64::new(0),
            });
            let looping = tokio::spawn(run_with(
                Arc::clone(&here),
                Arc::clone(&wall) as Arc<dyn WallClock>,
                Arc::clone(&sleep) as Arc<dyn crate::clock::Clock>,
            ));
            Self {
                _dir: dir,
                here,
                wall,
                sleep,
                api,
                looping,
            }
        }

        /// The names of the requests placed, in the order they came.
        fn placed(&self) -> Vec<String> {
            self.api
                .placements
                .list()
                .into_iter()
                .map(|r| r.name)
                .collect()
        }

        fn held(&self) -> SharedSettings {
            self.api.store.lock().unwrap().settings().unwrap()
        }

        fn fired(&self, n: u128) -> Option<u64> {
            self.held().schedules[&ScheduleId(uuid::Uuid::from_u128(n))]
                .fired
                .map(|fired| fired.0)
        }
    }

    fn api_over(me: MachineId, store: Arc<Mutex<Store>>, data: &Path) -> Api {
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

    /// Lets the loop run for `by` of tokio time.
    async fn pass(by: Duration) {
        tokio::time::sleep(by).await;
    }

    const TICK: Duration = Duration::from_secs(15);

    /// Just past the tick the hold ends on after a start: the first tick at 15 s begins the
    /// hold, and the tick at 45 s is 30 s into it.
    const PAST_THE_HOLD: Duration = Duration::from_secs(46);

    #[test]
    fn the_loop_ticks_every_15_seconds_and_holds_for_30() {
        assert_eq!(EVERY, Duration::from_secs(15));
        assert_eq!(HOLD, Duration::from_secs(30));
        assert_eq!(HOLD, crate::sync::OFFLINE_AFTER * 2);
        assert_eq!(GAP, Duration::from_secs(30));
    }

    mod skills_hub {
        use foundry_proto::factory::{HubSkill, MachineHeld};
        use foundry_proto::settings::Edit;

        use super::*;

        fn hub(name: &str, alias: Option<&str>) -> HubSkill {
            HubSkill {
                name: name.into(),
                description: String::new(),
                alias: alias.map(Into::into),
            }
        }

        fn mapped(prompt: &str, skills: &[HubSkill]) -> Option<String> {
            let all: Vec<&HubSkill> = skills.iter().collect();
            rewritten(prompt, &all)
        }

        #[test]
        fn a_prompt_naming_a_hub_folder_loses_the_plugin_prefix() {
            let skills = [hub("weekly-deps", None)];
            assert_eq!(
                mapped("/foundry:weekly-deps now", &skills).as_deref(),
                Some("/weekly-deps now")
            );
            assert_eq!(
                mapped("/foundry:weekly-deps", &skills).as_deref(),
                Some("/weekly-deps")
            );
            assert_eq!(
                mapped("/foundry:weekly-deps\nline two  ", &skills).as_deref(),
                Some("/weekly-deps\nline two  ")
            );
        }

        #[test]
        fn a_prompt_naming_an_alias_gets_the_folder_that_says_it() {
            let skills = [hub("factory-build", Some("build"))];
            assert_eq!(
                mapped("/foundry:build go", &skills).as_deref(),
                Some("/factory-build go")
            );
        }

        #[test]
        fn a_folder_name_wins_over_an_alias_of_another_skill() {
            let skills = [hub("other", Some("build")), hub("build", None)];
            assert_eq!(
                mapped("/foundry:build go", &skills).as_deref(),
                Some("/build go")
            );
        }

        #[test]
        fn a_prompt_that_is_not_the_plugin_form_or_matches_nothing_stays() {
            let skills = [
                hub("weekly-deps", None),
                hub("factory-build", Some("build")),
            ];
            assert_eq!(mapped("/weekly-deps now", &skills), None);
            assert_eq!(mapped("/Users/x", &skills), None);
            assert_eq!(mapped("run /foundry:weekly-deps", &skills), None);
            assert_eq!(mapped("/foundry:nothing x", &skills), None);
            assert_eq!(mapped("/foundry:weekly-depsx", &skills), None);
            assert_eq!(mapped("/foundry:", &skills), None);
        }

        fn held(skills: Vec<HubSkill>) -> MachineHeld {
            MachineHeld {
                hub: Some(skills),
                ..MachineHeld::default()
            }
        }

        fn with_prompt(n: u128, prompt: &str) -> Schedule {
            let mut s = daily(n, 1, &format!("job-{n}"));
            s.prompt = prompt.into();
            s
        }

        fn changed(edit: &Edit) -> (ScheduleId, &str, &str) {
            let Edit::ChangeSchedule {
                id, model, prompt, ..
            } = edit
            else {
                panic!("not a schedule change: {edit:?}");
            };
            (*id, model, prompt)
        }

        #[tokio::test(start_paused = true)]
        async fn the_first_pass_past_the_hold_rewrites_each_plugin_schedule_before_anything_fires()
        {
            let mut mapped = with_prompt(1, "/foundry:weekly-deps now");
            mapped.model = "sonnet".into();
            let rig = Rig::start(
                &[
                    mapped.clone(),
                    with_prompt(2, "/foundry:nothing at all"),
                    with_prompt(3, "/weekly-deps now"),
                ],
                ms(SLOT) + 30_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            pass(PAST_THE_HOLD).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(
                changed(&changes[0]),
                (mapped.id, "sonnet", "/weekly-deps now")
            );
            let Edit::ChangeSchedule { when, .. } = &changes[0] else {
                unreachable!()
            };
            assert_eq!(*when, mapped.when);
            let order = rig.here.order.lock().unwrap();
            assert_eq!(order[0], "change");
            assert!(order.contains(&"fired"));
        }

        #[tokio::test(start_paused = true)]
        async fn a_schedule_due_on_the_first_pass_runs_its_rewritten_prompt() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) + 30_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            pass(PAST_THE_HOLD).await;
            assert_eq!(
                *rig.here.prompts.lock().unwrap(),
                [Some("/weekly-deps now".to_owned())]
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_later_pass_sends_nothing_more() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            pass(PAST_THE_HOLD + TICK * 6).await;
            assert_eq!(rig.here.changes.lock().unwrap().len(), 1);
        }

        #[tokio::test(start_paused = true)]
        async fn a_hub_seen_only_after_the_first_pass_is_mapped_on_a_later_pass() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            pass(PAST_THE_HOLD).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            pass(TICK * 6).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changed(&changes[0]).2, "/weekly-deps now");
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_reporting_no_hub_keeps_an_unmapped_prompt_open_until_it_does() {
            let late = MachineId::random();
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            rig.here.hubs.lock().unwrap().extend([
                (MachineId::random(), held(Vec::new())),
                (late, MachineHeld::default()),
            ]);
            pass(PAST_THE_HOLD + TICK * 2).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(late, held(vec![hub("weekly-deps", None)]));
            pass(TICK).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changed(&changes[0]).2, "/weekly-deps now");
        }

        #[tokio::test(start_paused = true)]
        async fn once_every_machine_reports_a_hub_an_unmatched_prompt_is_left_for_a_later_start() {
            let only = MachineId::random();
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(only, held(vec![hub("other", None)]));
            pass(PAST_THE_HOLD).await;
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(only, held(vec![hub("weekly-deps", None)]));
            pass(TICK * 6).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
        }

        #[tokio::test(start_paused = true)]
        async fn a_rewrite_the_coordinator_does_not_take_is_tried_again_next_pass() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) + 30_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            rig.here.unchanged.store(true, Ordering::SeqCst);
            pass(PAST_THE_HOLD).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
            assert_eq!(
                *rig.here.prompts.lock().unwrap(),
                [Some("/foundry:weekly-deps now".to_owned())]
            );
            pass(TICK).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changed(&changes[0]).2, "/weekly-deps now");
        }

        mod bounded_retry {
            use super::*;

            fn unreported(rig: &Rig) -> MachineId {
                let late = MachineId::random();
                rig.here
                    .hubs
                    .lock()
                    .unwrap()
                    .insert(late, MachineHeld::default());
                late
            }

            fn reads(rig: &Rig) -> u64 {
                rig.here.held_reads.load(Ordering::SeqCst)
            }

            #[test]
            fn the_rewrite_is_tried_for_a_day_of_passes() {
                assert_eq!(u64::from(REWRITE_TRIES) * EVERY.as_secs(), 24 * 60 * 60);
            }

            #[tokio::test(start_paused = true)]
            async fn a_hub_reported_by_the_last_try_is_still_mapped() {
                let rig = Rig::start(
                    &[with_prompt(1, "/foundry:weekly-deps now")],
                    ms(SLOT) - 60 * 60_000,
                );
                let late = unreported(&rig);
                pass(PAST_THE_HOLD + TICK * (REWRITE_TRIES - 2)).await;
                assert_eq!(reads(&rig), u64::from(REWRITE_TRIES - 1));
                assert!(rig.here.changes.lock().unwrap().is_empty());
                rig.here
                    .hubs
                    .lock()
                    .unwrap()
                    .insert(late, held(vec![hub("weekly-deps", None)]));
                pass(TICK).await;
                let changes = rig.here.changes.lock().unwrap();
                assert_eq!(changes.len(), 1);
                assert_eq!(changed(&changes[0]).2, "/weekly-deps now");
            }

            #[tokio::test(start_paused = true)]
            async fn after_a_day_of_tries_an_unmatched_prompt_is_left_for_a_later_start() {
                let rig = Rig::start(
                    &[with_prompt(1, "/foundry:weekly-deps now")],
                    ms(SLOT) - 60 * 60_000,
                );
                let late = unreported(&rig);
                pass(PAST_THE_HOLD + TICK * (REWRITE_TRIES - 1)).await;
                assert_eq!(reads(&rig), u64::from(REWRITE_TRIES));
                rig.here
                    .hubs
                    .lock()
                    .unwrap()
                    .insert(late, held(vec![hub("weekly-deps", None)]));
                pass(TICK * 6).await;
                assert!(rig.here.changes.lock().unwrap().is_empty());
                assert_eq!(reads(&rig), u64::from(REWRITE_TRIES));
            }

            #[tokio::test(start_paused = true)]
            async fn after_a_day_of_refused_rewrites_the_rewrite_stops() {
                let rig = Rig::start(
                    &[with_prompt(1, "/foundry:weekly-deps now")],
                    ms(SLOT) - 60 * 60_000,
                );
                rig.here
                    .hubs
                    .lock()
                    .unwrap()
                    .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
                rig.here.refusing.store(true, Ordering::SeqCst);
                pass(PAST_THE_HOLD + TICK * (REWRITE_TRIES - 1)).await;
                assert_eq!(reads(&rig), u64::from(REWRITE_TRIES));
                rig.here.refusing.store(false, Ordering::SeqCst);
                pass(TICK * 6).await;
                assert!(rig.here.changes.lock().unwrap().is_empty());
                assert_eq!(reads(&rig), u64::from(REWRITE_TRIES));
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_failed_read_of_what_machines_hold_fires_as_held_and_tries_again_next_pass() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) + 30_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            rig.here.unheld.store(true, Ordering::SeqCst);
            pass(PAST_THE_HOLD).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
            assert_eq!(
                *rig.here.prompts.lock().unwrap(),
                [Some("/foundry:weekly-deps now".to_owned())]
            );
            pass(TICK).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            assert_eq!(changed(&changes[0]).2, "/weekly-deps now");
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_is_not_acting_sends_nothing() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            rig.here
                .hubs
                .lock()
                .unwrap()
                .insert(MachineId::random(), held(vec![hub("weekly-deps", None)]));
            *rig.here.acting.lock().unwrap() = Some(Ok(MachineId::random()));
            pass(PAST_THE_HOLD + TICK * 6).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
        }

        #[tokio::test(start_paused = true)]
        async fn a_schedule_matching_no_hub_skill_gets_no_edit() {
            let rig = Rig::start(
                &[with_prompt(1, "/foundry:weekly-deps now")],
                ms(SLOT) - 60 * 60_000,
            );
            pass(PAST_THE_HOLD + TICK * 6).await;
            assert!(rig.here.changes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_due_schedule_is_placed_once_and_a_later_tick_in_its_slot_places_nothing() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        pass(PAST_THE_HOLD).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
        assert_eq!(rig.fired(1), Some(ms(SLOT)));
        let listed = rig.api.placements.list();
        assert_eq!(listed[0].project, project(1).id);
        // Later ticks in the same slot place nothing more.
        rig.wall.set(ms(SLOT) + 10 * 60_000);
        pass(TICK * 8).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_request_carries_the_schedules_project_base_model_and_prompt() {
        let placed = Arc::new(Mutex::new(Vec::<Want>::new()));
        struct Recording {
            inner: Arc<Switched>,
            placed: Arc<Mutex<Vec<Want>>>,
        }
        impl Here for Recording {
            fn me(&self) -> MachineId {
                self.inner.me()
            }
            async fn acting(&self) -> Result<MachineId, StoreError> {
                self.inner.acting().await
            }
            async fn settings(&self) -> Result<SharedSettings, StoreError> {
                self.inner.settings().await
            }
            async fn helds(
                &self,
            ) -> Result<BTreeMap<MachineId, foundry_proto::factory::MachineHeld>, StoreError>
            {
                self.inner.helds().await
            }
            async fn change(&self, edit: foundry_proto::settings::Edit) -> Result<(), NotFired> {
                self.inner.change(edit).await
            }
            async fn fired(&self, id: ScheduleId, slot: u64) -> Result<Stamp, NotFired> {
                self.inner.fired(id, slot).await
            }
            fn place(&self, want: Want) {
                self.placed.lock().unwrap().push(want);
            }
            async fn trail(&self, event: ScheduleEvent) {
                self.inner.trail(event).await;
            }
        }
        let mut s = daily(1, 2, "nightly-deps");
        s.base = Some("develop".into());
        s.model = "sonnet".into();
        let rig = Rig::start(&[s], ms(SLOT) + 30_000);
        rig.looping.abort();
        let recording = Recording {
            inner: Arc::clone(&rig.here),
            placed: placed.clone(),
        };
        let looping = tokio::spawn(run_with(
            recording,
            Arc::clone(&rig.wall) as Arc<dyn WallClock>,
            Arc::clone(&rig.sleep) as Arc<dyn crate::clock::Clock>,
        ));
        pass(PAST_THE_HOLD).await;
        looping.abort();
        let placed = placed.lock().unwrap();
        assert_eq!(placed.len(), 1);
        let want = &placed[0];
        assert_eq!(want.project, project(2).id);
        assert_eq!(want.base, "develop");
        assert_eq!(want.name, "nightly-deps-261201-0900");
        assert_eq!(want.model, "sonnet");
        assert_eq!(want.prompt.as_deref(), Some(PROMPT));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_placed_for_a_paused_schedule_or_one_whose_project_is_gone() {
        let mut paused = daily(1, 1, "paused");
        paused.paused = true;
        let orphan = daily(2, 9, "orphan");
        let due = daily(3, 1, "due");
        let rig = Rig::start(&[paused, orphan, due], ms(SLOT) + 30_000);
        pass(PAST_THE_HOLD + TICK * 4).await;
        // The loop ran: the one due schedule went.
        assert_eq!(rig.placed(), ["due-261201-0900"]);
        assert_eq!(rig.fired(1), None);
        assert_eq!(rig.fired(2), None);
        // No fired edit was sent for the other two, so none was left to the coordinator to refuse.
        assert_eq!(
            *rig.here.sent.lock().unwrap(),
            [ScheduleId(uuid::Uuid::from_u128(3))]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_is_not_acting_or_cannot_read_the_role_places_nothing() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        *rig.here.acting.lock().unwrap() = Some(Ok(MachineId::random()));
        pass(PAST_THE_HOLD + TICK * 4).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        *rig.here.acting.lock().unwrap() = Some(Err(()));
        pass(PAST_THE_HOLD + TICK * 4).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        // The role comes to this machine: it holds 30 s from its first acting tick, then fires.
        *rig.here.acting.lock().unwrap() = None;
        pass(TICK * 2 + Duration::from_secs(1)).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_role_change_restarts_the_hold() {
        // Nothing is due until the wall clock reaches the slot.
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // One tick another machine acts, then this one acts again, as the slot comes.
        *rig.here.acting.lock().unwrap() = Some(Ok(MachineId::random()));
        pass(TICK).await;
        *rig.here.acting.lock().unwrap() = None;
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_edit_places_nothing_and_the_next_tick_looks_at_the_slot_again() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        rig.here.refuse.store(true, Ordering::SeqCst);
        pass(PAST_THE_HOLD + TICK * 4).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        rig.here.refuse.store(false, Ordering::SeqCst);
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_edit_with_no_answer_places_nothing_and_says_its_slot_may_be_spent() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        rig.here.unanswered.store(true, Ordering::SeqCst);
        pass(PAST_THE_HOLD).await;
        // The slot was numbered, but no answer came: nothing is placed, and the log says the
        // slot may have been recorded and its run lost, not that it was not recorded.
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), Some(ms(SLOT)));
        let text = logged.text();
        assert!(
            text.contains("may have been recorded all the same"),
            "{text}"
        );
        assert!(!text.contains("was not recorded"), "{text}");
        // The next tick finds the slot spent: that run is lost, the at-most-once side.
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.here.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_edit_holds_back_only_its_own_schedule() {
        let rig = Rig::start(
            &[daily(1, 1, "first"), daily(2, 1, "second")],
            ms(SLOT) + 30_000,
        );
        rig.here
            .refused
            .lock()
            .unwrap()
            .insert(ScheduleId(uuid::Uuid::from_u128(1)));
        pass(PAST_THE_HOLD + TICK * 2).await;
        assert_eq!(rig.placed(), ["second-261201-0900"]);
        assert_eq!(rig.fired(1), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tick_whose_acting_state_cannot_be_read_restarts_the_hold() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // One tick the role cannot be read; the slot comes as it can be read again.
        *rig.here.acting.lock().unwrap() = Some(Err(()));
        pass(TICK).await;
        *rig.here.acting.lock().unwrap() = None;
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tick_whose_settings_cannot_be_read_fires_nothing_and_the_next_places_the_slot() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // The slot is due, and the next tick cannot read the settings.
        rig.here.unreadable.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK).await;
        assert!(rig.here.sent.lock().unwrap().is_empty());
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        // The tick after it reads them and fires: a failed read does not restart the hold.
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_sleeps_during_a_pass_fires_nothing_until_the_hold_passes_again() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // The next pass reads its settings, then the machine sleeps ten minutes and wakes after
        // the slot, on the copy it read before it slept.
        rig.here.doze.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        // The tick after it sees the gap and holds again.
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_sleeps_during_a_fired_edit_places_nothing_and_holds_again() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(
            &[daily(1, 1, "first"), daily(2, 1, "second")],
            ms(SLOT) - 60 * 60_000,
        );
        pass(PAST_THE_HOLD + TICK).await;
        // The first schedule's edit is numbered, then the machine sleeps before it answers.
        rig.here.doze_in_edit.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK).await;
        // Its slot is recorded and not placed, and the pass goes no further.
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), Some(ms(SLOT)));
        assert_eq!(rig.fired(2), None);
        // The next tick sees the gap and holds again; the first slot is spent.
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["second-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pass_slowed_by_its_edits_while_awake_still_places_every_run() {
        let rig = Rig::start(
            &[daily(1, 1, "first"), daily(2, 1, "second")],
            ms(SLOT) - 60 * 60_000,
        );
        pass(PAST_THE_HOLD + TICK).await;
        // The first edit takes 40 s, more than the gap, but the machine is awake throughout.
        rig.here.slow_edit.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK + Duration::from_secs(40)).await;
        assert_eq!(rig.placed(), ["first-261201-0900", "second-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_tick_after_a_pass_slowed_past_the_gap_restarts_the_hold() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // The pass at the slot takes 40 s awake and places its run.
        rig.here.slow_edit.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK + Duration::from_secs(40)).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
        // The next tick is 40 s after the last by the sleep-counting clock, more than the gap,
        // so it restarts the hold, as the issue's tick rule says: the next day's slot waits 30 s.
        rig.wall.set(ms("2026-12-02T09:00:00+10:00") + 30_000);
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
        pass(TICK * 2).await;
        assert_eq!(
            rig.placed(),
            ["nightly-deps-261201-0900", "nightly-deps-261202-0900"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_sleeps_during_a_refused_edit_fires_no_later_schedule_in_that_pass() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(
            &[daily(1, 1, "first"), daily(2, 1, "second")],
            ms(SLOT) - 60 * 60_000,
        );
        pass(PAST_THE_HOLD + TICK).await;
        rig.here
            .refused
            .lock()
            .unwrap()
            .insert(ScheduleId(uuid::Uuid::from_u128(1)));
        rig.here.doze_in_edit.store(true, Ordering::SeqCst);
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(2), None);
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["second-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn three_missed_daily_slots_place_one_request_named_for_the_latest() {
        let mut s = daily(1, 1, "nightly-deps");
        s.fired = Some(EpochMs(ms("2026-11-30T09:00:00+10:00")));
        // Down over the mornings of 1, 2 and 3 December; back at 10:00 on the 3rd.
        let rig = Rig::start(&[s], ms("2026-12-03T10:00:00+10:00"));
        pass(PAST_THE_HOLD + TICK * 4).await;
        assert_eq!(rig.placed(), ["nightly-deps-261203-0900"]);
        assert_eq!(rig.fired(1), Some(ms("2026-12-03T09:00:00+10:00")));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_fires_during_the_hold_after_a_start() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        // The ticks at 15 s and 30 s.
        pass(TICK * 2 + Duration::from_secs(1)).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        // The tick at 45 s, 30 s after the first.
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_fires_during_the_hold_after_a_ten_minute_gap_between_ticks() {
        // Past the hold, with nothing due yet.
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        assert!(rig.placed().is_empty());
        // The machine sleeps for ten minutes between two ticks: tokio time stands still, the
        // sleep-counting clock does not, and it wakes after the slot.
        rig.sleep.advance(Duration::from_secs(600));
        rig.wall.set(ms(SLOT) + 30_000);
        // The waking tick and the one after it are inside the new hold.
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        assert_eq!(rig.fired(1), None);
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn ticks_30_seconds_apart_by_the_sleep_clock_are_not_a_gap() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // A 15 s sleep across a 15 s tick.
        rig.sleep.advance(Duration::from_secs(15));
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn ticks_31_seconds_apart_by_the_sleep_clock_restart_the_hold() {
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) - 60 * 60_000);
        pass(PAST_THE_HOLD + TICK).await;
        // A 16 s sleep across a 15 s tick: the waking tick and the one after it hold.
        rig.sleep.advance(Duration::from_secs(16));
        rig.wall.set(ms(SLOT) + 30_000);
        pass(TICK * 2).await;
        assert!(rig.placed().is_empty());
        pass(TICK).await;
        assert_eq!(rig.placed(), ["nightly-deps-261201-0900"]);
    }

    #[tokio::test(start_paused = true)]
    async fn each_firing_logs_one_line_with_the_slot_in_its_zone_and_never_the_prompt() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
        pass(PAST_THE_HOLD + TICK * 2).await;
        assert_eq!(rig.placed().len(), 1);
        let text = logged.text();
        let id = ScheduleId(uuid::Uuid::from_u128(1));
        let line = format!(
            "schedule {id} fired for 2026-12-01T09:00:00+10:00, workspace nightly-deps-261201-0900"
        );
        assert_eq!(text.matches(&line).count(), 1, "{text}");
        assert!(!text.contains("marmalade"), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_schedule_whose_zone_does_not_load_is_never_due_and_is_logged_once() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut lost = daily(1, 1, "lost");
        lost.zone = "Mars/Olympus_Mons".into();
        let rig = Rig::start(&[lost, daily(2, 1, "found")], ms(SLOT) + 30_000);
        pass(PAST_THE_HOLD + TICK * 6).await;
        assert_eq!(rig.placed(), ["found-261201-0900"]);
        assert_eq!(rig.fired(1), None);
        let text = logged.text();
        assert_eq!(text.matches("Mars/Olympus_Mons").count(), 1, "{text}");
        assert!(!text.contains("marmalade"), "{text}");
    }

    mod schedule_effort {
        use foundry_proto::factory::{HubSkill, MachineHeld};
        use foundry_proto::settings::Edit;

        use super::*;

        struct Recording {
            inner: Arc<Switched>,
            placed: Arc<Mutex<Vec<Want>>>,
        }

        impl Here for Recording {
            fn me(&self) -> MachineId {
                self.inner.me()
            }
            async fn acting(&self) -> Result<MachineId, StoreError> {
                self.inner.acting().await
            }
            async fn settings(&self) -> Result<SharedSettings, StoreError> {
                self.inner.settings().await
            }
            async fn helds(&self) -> Result<BTreeMap<MachineId, MachineHeld>, StoreError> {
                self.inner.helds().await
            }
            async fn change(&self, edit: Edit) -> Result<(), NotFired> {
                self.inner.change(edit).await
            }
            async fn fired(&self, id: ScheduleId, slot: u64) -> Result<Stamp, NotFired> {
                self.inner.fired(id, slot).await
            }
            fn place(&self, want: Want) {
                self.placed.lock().unwrap().push(want);
            }
            async fn trail(&self, event: ScheduleEvent) {
                self.inner.trail(event).await;
            }
        }

        async fn placed_effort(effort: Option<&str>) -> Option<String> {
            let placed = Arc::new(Mutex::new(Vec::<Want>::new()));
            let mut s = daily(1, 1, "nightly-deps");
            s.effort = effort.map(str::to_owned);
            let rig = Rig::start(&[s], ms(SLOT) + 30_000);
            rig.looping.abort();
            let recording = Recording {
                inner: Arc::clone(&rig.here),
                placed: placed.clone(),
            };
            let looping = tokio::spawn(run_with(
                recording,
                Arc::clone(&rig.wall) as Arc<dyn WallClock>,
                Arc::clone(&rig.sleep) as Arc<dyn crate::clock::Clock>,
            ));
            pass(PAST_THE_HOLD).await;
            looping.abort();
            let placed = placed.lock().unwrap();
            assert_eq!(placed.len(), 1);
            placed[0].effort.clone()
        }

        #[tokio::test(start_paused = true)]
        async fn a_fired_schedule_places_its_start_with_its_effort() {
            assert_eq!(placed_effort(Some("high")).await.as_deref(), Some("high"));
        }

        #[tokio::test(start_paused = true)]
        async fn a_fired_schedule_with_no_effort_places_its_start_with_none() {
            assert_eq!(placed_effort(None).await, None);
        }

        #[tokio::test(start_paused = true)]
        async fn a_hub_rewrite_of_the_prompt_leaves_the_schedules_effort_to_the_coordinator() {
            let mut s = daily(1, 1, "job-1");
            s.prompt = "/foundry:weekly-deps now".into();
            s.effort = Some("max".into());
            let rig = Rig::start(&[s], ms(SLOT) + 30_000);
            rig.here.hubs.lock().unwrap().insert(
                MachineId::random(),
                MachineHeld {
                    hub: Some(vec![HubSkill {
                        name: "weekly-deps".into(),
                        description: String::new(),
                        alias: None,
                    }]),
                    ..MachineHeld::default()
                },
            );
            pass(PAST_THE_HOLD).await;
            let changes = rig.here.changes.lock().unwrap();
            assert_eq!(changes.len(), 1);
            let Edit::ChangeSchedule { prompt, effort, .. } = &changes[0] else {
                panic!("not a schedule change: {:?}", changes[0]);
            };
            assert_eq!(prompt, "/weekly-deps now");
            assert_eq!(*effort, None);
        }
    }

    mod scheduled {
        use foundry_proto::away::{ScheduleEvent, TrailEvent};
        use foundry_proto::factory::MachineHeld;
        use foundry_proto::record::Origin;
        use foundry_proto::settings::{Edit, OnLimit};

        use super::*;

        struct Recording {
            inner: Arc<Switched>,
            placed: Arc<Mutex<Vec<Want>>>,
        }

        impl Here for Recording {
            fn me(&self) -> MachineId {
                self.inner.me()
            }
            async fn acting(&self) -> Result<MachineId, StoreError> {
                self.inner.acting().await
            }
            async fn settings(&self) -> Result<SharedSettings, StoreError> {
                self.inner.settings().await
            }
            async fn helds(&self) -> Result<BTreeMap<MachineId, MachineHeld>, StoreError> {
                self.inner.helds().await
            }
            async fn change(&self, edit: Edit) -> Result<(), NotFired> {
                self.inner.change(edit).await
            }
            async fn fired(&self, id: ScheduleId, slot: u64) -> Result<Stamp, NotFired> {
                self.inner.fired(id, slot).await
            }
            fn place(&self, want: Want) {
                self.placed.lock().unwrap().push(want);
            }
            async fn trail(&self, event: ScheduleEvent) {
                self.inner.trail(event).await;
            }
        }

        async fn placed_want(s: Schedule) -> Want {
            let placed = Arc::new(Mutex::new(Vec::<Want>::new()));
            let rig = Rig::start(&[s], ms(SLOT) + 30_000);
            rig.looping.abort();
            let recording = Recording {
                inner: Arc::clone(&rig.here),
                placed: placed.clone(),
            };
            let looping = tokio::spawn(run_with(
                recording,
                Arc::clone(&rig.wall) as Arc<dyn WallClock>,
                Arc::clone(&rig.sleep) as Arc<dyn crate::clock::Clock>,
            ));
            pass(PAST_THE_HOLD).await;
            looping.abort();
            let mut placed = placed.lock().unwrap();
            assert_eq!(placed.len(), 1);
            placed.remove(0)
        }

        fn fired_events(rig: &Rig, n: u128) -> Vec<(MachineId, ScheduleEvent)> {
            rig.api
                .store
                .lock()
                .unwrap()
                .schedule_events(ScheduleId(uuid::Uuid::from_u128(n)))
                .unwrap()
                .into_iter()
                .filter(|e| matches!(e.body.event, TrailEvent::Fired { .. }))
                .map(|e| (e.owner, e.body))
                .collect()
        }

        #[tokio::test(start_paused = true)]
        async fn a_fired_schedules_want_carries_its_origin_and_its_limit_and_action() {
            let mut s = daily(1, 1, "nightly-deps");
            s.limit_minutes = Some(45);
            s.on_limit = Some(OnLimit::Notify);
            let want = placed_want(s).await;
            assert_eq!(
                want.origin,
                Some(Origin::Scheduled {
                    schedule: ScheduleId(uuid::Uuid::from_u128(1)),
                    slot: EpochMs(ms(SLOT)),
                })
            );
            assert_eq!(want.limit_minutes, Some(45));
            assert_eq!(want.on_limit, Some(OnLimit::Notify));
        }

        #[tokio::test(start_paused = true)]
        async fn a_schedule_with_neither_limit_field_places_120_minutes_and_stop() {
            let want = placed_want(daily(1, 1, "nightly-deps")).await;
            assert!(want.origin.is_some());
            assert_eq!(want.limit_minutes, Some(120));
            assert_eq!(want.on_limit, Some(OnLimit::Stop));
        }

        #[tokio::test(start_paused = true)]
        async fn fired_is_written_once_with_the_schedules_name_by_the_machine_that_fired() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            pass(PAST_THE_HOLD).await;
            rig.wall.set(ms(SLOT) + 10 * 60_000);
            pass(TICK * 8).await;
            assert_eq!(
                fired_events(&rig, 1),
                [(
                    rig.here.me(),
                    ScheduleEvent {
                        schedule: ScheduleId(uuid::Uuid::from_u128(1)),
                        slot: EpochMs(ms(SLOT)),
                        at: EpochMs(ms(SLOT) + 30_000),
                        event: TrailEvent::Fired {
                            name: "nightly-deps".into(),
                        },
                    }
                )]
            );
        }

        #[tokio::test(start_paused = true)]
        async fn fired_holds_the_name_and_never_the_prompt() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            pass(PAST_THE_HOLD).await;
            let held = rig
                .api
                .store
                .lock()
                .unwrap()
                .schedule_events(ScheduleId(uuid::Uuid::from_u128(1)))
                .unwrap();
            assert!(!held.is_empty());
            for event in held {
                let json = serde_json::to_string(&event.body).unwrap();
                assert!(!json.contains("marmalade"), "{json}");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_slot_the_coordinator_refused_writes_no_event_and_places_nothing() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            rig.here.refuse.store(true, Ordering::SeqCst);
            pass(PAST_THE_HOLD).await;
            assert!(rig.placed().is_empty());
            assert_eq!(fired_events(&rig, 1), []);
        }

        #[tokio::test(start_paused = true)]
        async fn a_fired_edit_with_no_answer_writes_no_event_and_places_nothing() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            rig.here.unanswered.store(true, Ordering::SeqCst);
            pass(PAST_THE_HOLD).await;
            assert!(rig.placed().is_empty());
            assert_eq!(fired_events(&rig, 1), []);
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_is_not_acting_writes_no_fired() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            *rig.here.acting.lock().unwrap() = Some(Ok(MachineId::random()));
            pass(PAST_THE_HOLD).await;
            assert!(rig.placed().is_empty());
            assert_eq!(fired_events(&rig, 1), []);
        }

        #[tokio::test(start_paused = true)]
        async fn a_fired_that_cannot_be_written_still_places_the_run() {
            let rig = Rig::start(&[daily(1, 1, "nightly-deps")], ms(SLOT) + 30_000);
            rig.api
                .store
                .lock()
                .unwrap()
                .fail(crate::store::Op::ApplyFactory, 1);
            pass(PAST_THE_HOLD).await;
            assert_eq!(
                rig.api
                    .store
                    .lock()
                    .unwrap()
                    .failing(crate::store::Op::ApplyFactory),
                0
            );
            assert_eq!(rig.placed().len(), 1);
            assert_eq!(fired_events(&rig, 1), []);
        }
    }
}

#[cfg(test)]
mod schedule_changes {
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::settings::{Edit, Hour, Minute, Project, Schedule, SharedSettings, When};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::Peers;
    use crate::wall::WallClock;

    fn ms(text: &str) -> u64 {
        text.parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    fn at(hour: u8) -> When {
        When::Day {
            hour: Hour::new(hour).unwrap(),
            minute: Minute::new(0).unwrap(),
        }
    }

    struct StillWall(u64);

    impl WallClock for StillWall {
        fn now(&self) -> u64 {
            self.0
        }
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

    fn nine_in_brisbane(fired: &str) -> Schedule {
        Schedule {
            id: ScheduleId(uuid::Uuid::from_u128(1)),
            project: ProjectId(uuid::Uuid::from_u128(1)),
            base: Some("main".into()),
            name: "morning".into(),
            model: "opus".into(),
            prompt: "Triage the new issues.".into(),
            when: at(9),
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: EpochMs(ms("2026-11-20T20:00:00+10:00")),
            fired: Some(EpochMs(ms(fired))),
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: foundry_proto::settings::Stamp::NONE,
        }
    }

    async fn changed(held: Schedule, prompt: &str, when: When, now: &str) -> Schedule {
        let dir = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let settings = SharedSettings {
            seq: 1,
            projects: vec![Project {
                id: held.project,
                name: "portal".into(),
                repo: "https://example.invalid/portal.git".into(),
            }],
            schedules: [(held.id, held.clone())].into(),
            ..SharedSettings::default()
        };
        assert!(store.apply_settings(settings).unwrap());
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Coordinator::new(me, store.clone(), peers)
            .with_wall_clock(Arc::new(StillWall(ms(now))));
        coordinator
            .edit(Edit::ChangeSchedule {
                id: held.id,
                model: held.model.clone(),
                prompt: prompt.into(),
                when,
                effort: held.effort.clone(),
                limit_minutes: None,
                on_limit: None,
            })
            .await
            .unwrap();
        store.lock().unwrap().settings().unwrap().schedules[&held.id].clone()
    }

    #[tokio::test]
    async fn a_time_moved_to_a_slot_already_past_today_is_not_due_until_tomorrow() {
        let held = nine_in_brisbane("2026-12-01T09:00:00+10:00");
        let prompt = held.prompt.clone();
        let s = changed(held, &prompt, at(15), "2026-12-01T16:00:00+10:00").await;
        assert_eq!(latest_due(&s, ms("2026-12-01T16:01:00+10:00")), None);
        assert_eq!(
            next(&s, ms("2026-12-01T16:01:00+10:00")),
            Some(ms("2026-12-02T15:00:00+10:00"))
        );
    }

    #[tokio::test]
    async fn a_time_moved_to_a_slot_later_today_is_due_at_it() {
        let held = nine_in_brisbane("2026-12-01T09:00:00+10:00");
        let prompt = held.prompt.clone();
        let s = changed(held, &prompt, at(15), "2026-12-01T10:00:00+10:00").await;
        assert_eq!(
            latest_due(&s, ms("2026-12-01T15:00:30+10:00")),
            Some(ms("2026-12-01T15:00:00+10:00"))
        );
    }

    #[tokio::test]
    async fn a_prompt_change_a_minute_before_the_slot_leaves_the_slot_due() {
        let held = nine_in_brisbane("2026-11-30T09:00:00+10:00");
        let s = changed(
            held,
            "Sweep the dependencies.",
            at(9),
            "2026-12-01T08:59:00+10:00",
        )
        .await;
        assert_eq!(s.prompt, "Sweep the dependencies.");
        assert_eq!(
            latest_due(&s, ms("2026-12-01T09:00:30+10:00")),
            Some(ms("2026-12-01T09:00:00+10:00"))
        );
    }
}
