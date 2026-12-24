use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::away::{ScheduleEvent, TrailEvent};
use foundry_proto::ids::{ScheduleId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{Origin, Session};
use foundry_proto::settings::{OnLimit, SharedSettings};
use foundry_proto::state::SessionState;
use foundry_proto::units::EpochMs;
use tokio::task::AbortHandle;

use super::{Inner, Live, is_busy};
use crate::lock::lock;

const LIMIT_EVERY: Duration = Duration::from_secs(30);
const STOP_TRIES: u32 = 3;
const MINUTE_MS: u64 = 60_000;

#[derive(Default)]
pub(super) struct LimitState {
    pub(super) task: Mutex<Option<AbortHandle>>,
    tries: Mutex<HashMap<SessionId, u32>>,
    given_up: Mutex<HashSet<SessionId>>,
    seen_standing: Mutex<HashSet<WorkspaceId>>,
    settled: Mutex<HashSet<SessionId>>,
    unreadable: Mutex<HashSet<SessionId>>,
    pass: tokio::sync::Mutex<()>,
    #[cfg(test)]
    pub(super) fail_stop: AtomicBool,
    #[cfg(test)]
    pub(super) tried: AtomicU32,
    #[cfg(test)]
    pub(super) workspace_reads: Arc<AtomicU32>,
    #[cfg(test)]
    pub(super) after_read: Mutex<Option<futures::future::BoxFuture<'static, ()>>>,
    #[cfg(test)]
    pub(super) every: Mutex<Option<Duration>>,
}

struct Owned {
    body: Session,
    deleted: bool,
    schedule: ScheduleId,
    slot: EpochMs,
    trail: Vec<ScheduleEvent>,
    workspace_gone: bool,
}

struct Started {
    at: EpochMs,
    limit_minutes: u32,
    on_limit: OnLimit,
}

fn scheduled(body: &Session) -> Option<(ScheduleId, EpochMs)> {
    match &body.origin {
        Some(Origin::Scheduled { schedule, slot }) => Some((*schedule, *slot)),
        _ => None,
    }
}

fn holds(trail: &[ScheduleEvent], want: impl Fn(&TrailEvent) -> bool) -> bool {
    trail.iter().any(|event| want(&event.event))
}

fn prompted(trail: &[ScheduleEvent]) -> bool {
    holds(trail, |event| matches!(event, TrailEvent::Prompted))
}

fn over_limit(trail: &[ScheduleEvent]) -> Option<OnLimit> {
    trail.iter().find_map(|event| match &event.event {
        TrailEvent::OverLimit { action, .. } => Some(*action),
        _ => None,
    })
}

fn limit_done(trail: &[ScheduleEvent]) -> bool {
    holds(trail, |event| matches!(event, TrailEvent::LimitDone { .. }))
}

fn owed(trail: &[ScheduleEvent], ended: bool) -> Option<OnLimit> {
    if limit_done(trail) {
        return None;
    }
    match over_limit(trail)? {
        OnLimit::Notify => Some(OnLimit::Notify),
        OnLimit::Stop => ended.then_some(OnLimit::Stop),
    }
}

fn started(trail: &[ScheduleEvent], session: SessionId) -> Option<Started> {
    trail.iter().rev().find_map(|event| match &event.event {
        TrailEvent::Started {
            session: of,
            limit_minutes,
            on_limit,
        } if *of == session => Some(Started {
            at: event.at,
            limit_minutes: *limit_minutes,
            on_limit: *on_limit,
        }),
        _ => None,
    })
}

fn checked(state: SessionState) -> bool {
    matches!(
        state,
        SessionState::Working | SessionState::WaitingForYou | SessionState::Stuck
    )
}

fn limit_of(
    settings: &SharedSettings,
    one: &Owned,
    trail: &[ScheduleEvent],
) -> Option<(u32, OnLimit)> {
    match settings.schedules.get(&one.schedule) {
        Some(schedule) => Some((schedule.limit_minutes(), schedule.on_limit())),
        None => started(trail, one.body.id).map(|s| (s.limit_minutes, s.on_limit)),
    }
}

async fn limits(inner: Arc<Inner>) {
    loop {
        tokio::time::sleep(inner.limit_every()).await;
        inner.limit_pass().await;
    }
}

impl Inner {
    fn limit_every(&self) -> Duration {
        #[cfg(test)]
        {
            if let Some(every) = *lock(&self.limit.every) {
                return every;
            }
        }
        LIMIT_EVERY
    }

    pub(super) fn clock_now(&self) -> Duration {
        match self.clock.get() {
            Some(clock) => clock.now(),
            None => crate::clock::system().now(),
        }
    }

    pub(super) fn ensure_limits(self: &Arc<Self>) {
        let mut task = lock(&self.limit.task);
        if task.is_none() {
            *task = Some(tokio::spawn(limits(self.clone())).abort_handle());
        }
    }

    pub(super) async fn limit_pass(&self) {
        let _one_pass = self.limit.pass.lock().await;
        let live: HashMap<SessionId, Arc<Live>> = lock(&self.live).clone();
        let me = self.me;
        let settled = lock(&self.limit.settled).clone();
        #[cfg(test)]
        let workspace_reads = self.limit.workspace_reads.clone();
        let read = self
            .on_store(move |store| {
                let settings = store.settings_shared()?;
                let mut owned = Vec::new();
                let mut standing = Vec::new();
                let mut unreadable = Vec::new();
                let mut gone: HashMap<WorkspaceId, bool> = HashMap::new();
                for record in store.sessions_and_deleted_of(me)? {
                    let Some((schedule, slot)) = scheduled(&record.body) else {
                        continue;
                    };
                    if record.deleted && settled.contains(&record.body.id) {
                        continue;
                    }
                    let workspace_gone = match gone.get(&record.body.workspace) {
                        Some(known) => *known,
                        None => {
                            #[cfg(test)]
                            workspace_reads.fetch_add(1, Ordering::SeqCst);
                            let workspace = match store.workspace(record.body.workspace) {
                                Err(error) if record.deleted && !is_busy(&error) => {
                                    unreadable.push((record.body.id, error));
                                    continue;
                                }
                                read => read?,
                            };
                            let deleted = workspace.is_some_and(|workspace| workspace.deleted);
                            gone.insert(record.body.workspace, deleted);
                            deleted
                        }
                    };
                    if !workspace_gone {
                        standing.push(record.body.workspace);
                        if record.deleted {
                            continue;
                        }
                    }
                    let trail = store
                        .readable_slot_events(schedule, slot)?
                        .into_iter()
                        .map(|stored| stored.body)
                        .collect();
                    owned.push(Owned {
                        body: record.body,
                        deleted: record.deleted,
                        schedule,
                        slot,
                        trail,
                        workspace_gone,
                    });
                }
                owned.sort_by_key(|one| one.deleted);
                Ok((settings, owned, standing, unreadable))
            })
            .await;
        let (settings, owned, standing, unreadable) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(%error, "the time limit pass could not read the store");
                return;
            }
        };
        #[cfg(test)]
        {
            let after_read = lock(&self.limit.after_read).take();
            if let Some(after_read) = after_read {
                after_read.await;
            }
        }
        for (session, error) in unreadable {
            if lock(&self.limit.unreadable).insert(session) {
                tracing::warn!(%session, %error, "the workspace of a deleted scheduled session cannot be read, so its slot is not marked archived");
            }
        }
        lock(&self.limit.seen_standing).extend(standing);
        let mut archived = HashSet::new();
        for one in owned {
            let begun = started(&one.trail, one.body.id).is_some();
            let marked = holds(&one.trail, |e| matches!(e, TrailEvent::Archived));
            if one.workspace_gone && begun && !marked && archived.insert((one.schedule, one.slot)) {
                let at = self.archived_at(&one);
                self.note(one.body.origin, at, TrailEvent::Archived).await;
            }
            if one.deleted {
                if marked || !begun {
                    lock(&self.limit.settled).insert(one.body.id);
                }
                continue;
            }
            match live.get(&one.body.id) {
                Some(live) => self.limit_live(live, &one, &settings).await,
                None => {
                    if let Some(action) = owed(&one.trail, one.body.state.is_ended()) {
                        self.note_limit(one.schedule, one.slot, TrailEvent::LimitDone { action })
                            .await;
                    }
                }
            }
        }
    }

    fn archived_at(&self, one: &Owned) -> EpochMs {
        let now = EpochMs(self.wall_now());
        if !one.deleted || lock(&self.limit.seen_standing).contains(&one.body.workspace) {
            return now;
        }
        let newest = one.trail.iter().map(|event| event.at.0).max();
        newest.map_or(now, EpochMs)
    }

    async fn limit_live(&self, live: &Live, one: &Owned, settings: &SharedSettings) {
        let trail = &one.trail;
        match over_limit(trail) {
            Some(OnLimit::Notify) => {
                if !limit_done(trail) {
                    self.note_limit(
                        one.schedule,
                        one.slot,
                        TrailEvent::LimitDone {
                            action: OnLimit::Notify,
                        },
                    )
                    .await;
                }
            }
            Some(OnLimit::Stop) => {
                if !limit_done(trail) && !prompted(trail) && !one.body.state.is_ended() {
                    self.stop_again(live, one).await;
                }
            }
            None => {
                if prompted(trail)
                    || !checked(one.body.state)
                    || self.past_limit(live, settings, one, trail).is_none()
                {
                    return;
                }
                let body = live.body.lock().await;
                let Some((settings, trail)) = self.read_again(one).await else {
                    return;
                };
                if prompted(&trail) || over_limit(&trail).is_some() || !checked(body.state) {
                    return;
                }
                let Some((limit_minutes, action)) = self.past_limit(live, &settings, one, &trail)
                else {
                    return;
                };
                let over = TrailEvent::OverLimit {
                    action,
                    limit_minutes,
                };
                let noted = self.note_limit(one.schedule, one.slot, over).await;
                drop(body);
                if !noted {
                    return;
                }
                match action {
                    OnLimit::Notify => {
                        self.note_limit(
                            one.schedule,
                            one.slot,
                            TrailEvent::LimitDone {
                                action: OnLimit::Notify,
                            },
                        )
                        .await;
                    }
                    OnLimit::Stop => {
                        lock(&self.limit.tries).insert(one.body.id, 1);
                        self.limit_stop(live, one.body.terminal).await;
                    }
                }
            }
        }
    }

    fn past_limit(
        &self,
        live: &Live,
        settings: &SharedSettings,
        one: &Owned,
        trail: &[ScheduleEvent],
    ) -> Option<(u32, OnLimit)> {
        let (limit_minutes, action) = limit_of(settings, one, trail)?;
        let age = self.age(live, one, trail)?;
        (age >= u64::from(limit_minutes) * MINUTE_MS).then_some((limit_minutes, action))
    }

    fn age(&self, live: &Live, one: &Owned, trail: &[ScheduleEvent]) -> Option<u64> {
        let started = started(trail, one.body.id)?;
        Some(match live.begun {
            Some(begun) => u64::try_from(self.clock_now().saturating_sub(begun).as_millis())
                .unwrap_or(u64::MAX),
            None => self.wall_now().saturating_sub(started.at.0),
        })
    }

    async fn stop_again(&self, live: &Live, one: &Owned) {
        let id = one.body.id;
        if lock(&self.limit.given_up).contains(&id) {
            return;
        }
        let body = live.body.lock().await;
        let Some((_, trail)) = self.read_again(one).await else {
            return;
        };
        if prompted(&trail) || limit_done(&trail) || body.state.is_ended() {
            return;
        }
        let tries = lock(&self.limit.tries).get(&id).copied().unwrap_or(0);
        if tries >= STOP_TRIES {
            let failed = holds(&trail, |e| matches!(e, TrailEvent::StopFailed))
                || self
                    .note_limit(one.schedule, one.slot, TrailEvent::StopFailed)
                    .await;
            if failed {
                lock(&self.limit.given_up).insert(id);
            }
            return;
        }
        lock(&self.limit.tries).insert(id, tries + 1);
        drop(body);
        self.limit_stop(live, one.body.terminal).await;
    }

    async fn read_again(&self, one: &Owned) -> Option<(Arc<SharedSettings>, Vec<ScheduleEvent>)> {
        let (schedule, slot) = (one.schedule, one.slot);
        match self
            .on_store(move |store| {
                Ok((
                    store.settings_shared()?,
                    store.readable_slot_events(schedule, slot)?,
                ))
            })
            .await
        {
            Ok((settings, trail)) => Some((
                settings,
                trail.into_iter().map(|stored| stored.body).collect(),
            )),
            Err(error) => {
                tracing::warn!(session = %one.body.id, %error, "the time limit pass could not read the settings and the trail again");
                None
            }
        }
    }

    async fn limit_stop(&self, live: &Live, terminal: TerminalId) {
        #[cfg(test)]
        {
            self.limit.tried.fetch_add(1, Ordering::SeqCst);
            if self.limit.fail_stop.load(Ordering::SeqCst) {
                return;
            }
        }
        if let Err(error) = self.close_on_purpose(live, terminal).await {
            tracing::warn!(session = %live.id, %error, "a scheduled session past its time limit was not stopped");
        }
    }

    pub(super) async fn limit_ended(&self, body: &Session) {
        let Some((schedule, slot)) = scheduled(body) else {
            return;
        };
        lock(&self.limit.tries).remove(&body.id);
        lock(&self.limit.given_up).remove(&body.id);
        let trail: Vec<ScheduleEvent> = match self
            .on_store(move |store| store.readable_slot_events(schedule, slot))
            .await
        {
            Ok(trail) => trail.into_iter().map(|stored| stored.body).collect(),
            Err(error) => {
                tracing::warn!(session = %body.id, %error, "the trail of an ended scheduled session could not be read");
                return;
            }
        };
        if let Some(action) = owed(&trail, true) {
            self.note_limit(schedule, slot, TrailEvent::LimitDone { action })
                .await;
        }
    }

    async fn note_limit(&self, schedule: ScheduleId, slot: EpochMs, event: TrailEvent) -> bool {
        let origin = Some(Origin::Scheduled { schedule, slot });
        self.note(origin, EpochMs(self.wall_now()), event).await
    }
}
