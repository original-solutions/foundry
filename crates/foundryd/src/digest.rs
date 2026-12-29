pub mod shape;
pub mod webhook;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Display;

use foundry_proto::away::{TrailEvent, TrailState};
use foundry_proto::factory::{FactoryStatus, PrEnd, RunEvent, RunId};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId};
use foundry_proto::record::Origin;
use foundry_proto::settings::{OnLimit, Project, SharedSettings};
use foundry_proto::units::EpochMs;

use self::shape::{
    Digest, DigestHeld, DigestNeed, DigestRun, DigestSlot, DigestWedgedSlot, SlotEnd, SlotLimit,
    SlotWedged,
};
use crate::factory::ledger::events::{Event, names};
use crate::factory::lifecycle::State;
use crate::factory::runs::{progress, recorded_code};
use crate::factory::{github_repo, issue_url};
use crate::raise::{Item, Kind, item_id, occurrence};
use crate::secrets::redact;
use crate::store::factory::StoredScheduleEvent;
use crate::store::{SharedStore, Store, StoreError};

const HELD: &str = "held: ";
const MERGE_RECORDED: &str = "merge-recorded ";
const ISSUE_CLOSED: &str = "issue-closed";
const TRAIL_PAGE: u32 = 500;
const LISTS_A_RUN: [&str; 3] = [names::STUCK, names::STATE_CHANGED, names::FINISHED];

pub(crate) trait Reads {
    fn read<T>(&self, work: impl FnOnce(&Store) -> Result<T, StoreError>) -> Result<T, StoreError>;
}

impl Reads for Store {
    fn read<T>(&self, work: impl FnOnce(&Store) -> Result<T, StoreError>) -> Result<T, StoreError> {
        work(self)
    }
}

impl Reads for SharedStore {
    fn read<T>(&self, work: impl FnOnce(&Store) -> Result<T, StoreError>) -> Result<T, StoreError> {
        work(&self.lock())
    }
}

pub(crate) fn since(
    store: &impl Reads,
    attention: &[Item],
    status: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
    from: EpochMs,
) -> Result<Digest, StoreError> {
    let settings = store.read(Store::settings)?;
    let mut digest = Digest {
        from,
        needs_you: store.read(|store| needs_you(store, &settings, attention))?,
        wedged_runs: Vec::new(),
        wedged_slots: Vec::new(),
        ready: Vec::new(),
        merged: Vec::new(),
        merged_by_factory: Vec::new(),
        held: held(&settings, status),
        ended: Vec::new(),
        scheduled: Vec::new(),
    };
    add_runs(store, &settings, &mut digest)?;
    add_slots(store, &settings, &mut digest)?;
    Ok(digest)
}

pub(crate) fn unreadable(error: &StoreError) -> bool {
    use rusqlite::Error::{FromSqlConversionFailure, InvalidColumnType};
    matches!(
        error,
        StoreError::Json(_)
            | StoreError::Sqlite(FromSqlConversionFailure(..) | InvalidColumnType(..))
    )
}

pub(crate) fn readable<T>(
    read: Result<T, StoreError>,
    what: impl Display,
) -> Result<Option<T>, StoreError> {
    match read {
        Err(error) if unreadable(&error) => {
            tracing::warn!(%what, %error, "a record could not be read, so this is left out");
            Ok(None)
        }
        read => read.map(Some),
    }
}

fn project_name(settings: &SharedSettings, id: ProjectId) -> Option<String> {
    let project = settings.project(id)?;
    Some(project.name.clone())
}

fn none_last(name: Option<&String>) -> (bool, Option<&String>) {
    (name.is_none(), name)
}

fn needs_you(
    store: &Store,
    settings: &SharedSettings,
    attention: &[Item],
) -> Result<Vec<DigestNeed>, StoreError> {
    let mut needs = Vec::with_capacity(attention.len());
    for item in attention {
        needs.push(DigestNeed {
            item: item.clone(),
            waiting_for: waiting_for(store, item)?,
        });
    }
    needs.sort_by_cached_key(|need| {
        let name = need.item.project.and_then(|id| project_name(settings, id));
        (name.is_none(), name)
    });
    Ok(needs)
}

fn waiting_for(store: &Store, item: &Item) -> Result<Option<String>, StoreError> {
    let (Kind::SessionWaiting, Some(terminal)) = (item.kind, item.terminal) else {
        return Ok(None);
    };
    let Some(session) = store.session_on(terminal)? else {
        return Ok(None);
    };
    let Some(Origin::Scheduled { schedule, slot }) = session.body.origin else {
        return Ok(None);
    };
    let what = format_args!("what slot {} of schedule {schedule} waits for", slot.0);
    let Some(trail) = readable(store.slot_events(schedule, slot), what)? else {
        return Ok(None);
    };
    let asked = newest(&trail, |event| match event {
        TrailEvent::State {
            to: TrailState::WaitingForYou,
            waiting_for,
        } => Some(waiting_for.as_deref().map(redact)),
        _ => None,
    });
    Ok(asked.and_then(|(_, asked)| asked))
}

fn held(
    settings: &SharedSettings,
    status: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
) -> Vec<DigestHeld> {
    let mut held = Vec::new();
    for project in &settings.projects {
        let Some((_, status)) = status.get(&project.id) else {
            continue;
        };
        let waiting = status.ready.iter().filter(|w| w.reason.starts_with(HELD));
        held.extend(waiting.map(|w| DigestHeld {
            project: project.id,
            project_name: project.name.clone(),
            issue: w.issue,
            title: redact(&w.title),
            reason: redact(&w.reason),
        }));
    }
    held.sort_by(|a, b| (&a.project_name, a.issue).cmp(&(&b.project_name, b.issue)));
    held
}

fn add_runs(
    store: &impl Reads,
    settings: &SharedSettings,
    digest: &mut Digest,
) -> Result<(), StoreError> {
    let changed = store.read(|store| store.runs_changed(&LISTS_A_RUN, digest.from))?;
    for project in &settings.projects {
        let Some(repo) = github_repo(&project.repo) else {
            continue;
        };
        let runs = || {
            changed
                .iter()
                .filter(|run| run.repo().eq_ignore_ascii_case(&repo))
        };
        let newest: HashMap<_, _> = runs().map(|run| (run.issue(), run.attempt())).collect();
        for run in runs() {
            let events = store.read(|store| store.run_events_unquoted(run));
            if let Some(events) = readable(events, format_args!("run {run}"))? {
                let replaced = run.attempt() < newest[&run.issue()];
                add_run(project, run, &events, replaced, &settings.dismissed, digest);
            }
        }
    }
    for runs in [
        &mut digest.wedged_runs,
        &mut digest.ready,
        &mut digest.merged,
        &mut digest.merged_by_factory,
        &mut digest.ended,
    ] {
        runs.sort_by(|a, b| {
            let key = |r: &DigestRun| (r.issue, r.run.attempt());
            (&a.project_name, key(a)).cmp(&(&b.project_name, key(b)))
        });
    }
    Ok(())
}

fn add_run(
    project: &Project,
    run: &RunId,
    events: &[RunEvent],
    replaced: bool,
    dismissed: &BTreeSet<String>,
    digest: &mut Digest,
) {
    let told: Vec<(&RunEvent, Event)> = events
        .iter()
        .filter_map(|e| Some((e, decoded(e)?)))
        .collect();
    let after = || {
        let new = told.iter().rev().filter(|(e, _)| e.ms > digest.from.0);
        new.map(|(e, event)| (*e, event))
    };
    let listed = || DigestRun {
        project: project.id,
        project_name: project.name.clone(),
        run: run.clone(),
        issue: run.issue(),
        title: title(events),
        issue_url: issue_url(run.repo(), run.issue()),
        pr_url: pr_url(events),
        code: None,
        reason: None,
        squash: None,
    };
    let stands = |e: &RunEvent| {
        !dismissed.contains(&occurrence(&item_id(Kind::RunStuck, run), EpochMs(e.ms)))
    };
    let wedged = after()
        .find_map(|(e, event)| match event {
            Event::Stuck { reason, .. } => Some(stands(e).then(|| DigestRun {
                code: recorded_code(&progress::read_progress(events)),
                reason: reason.lines().next().map(redact),
                ..listed()
            })),
            _ => None,
        })
        .flatten();
    let finished = after().find_map(|(e, event)| match event {
        Event::Finished { pr_end, .. } => Some((e, *pr_end)),
        _ => None,
    });
    let mut ended = None;
    let mut merged = None;
    let mut merged_by_factory = None;
    match finished {
        Some((_, Some(PrEnd::Merged))) => match recorded_merge(&told) {
            Some(squash) => {
                merged_by_factory = Some(DigestRun { squash, ..listed() });
            }
            None => merged = Some(listed()),
        },
        Some((_, Some(PrEnd::Closed))) => ended = Some(listed()),
        Some((e, _)) if caused_by(e, ISSUE_CLOSED) => ended = Some(listed()),
        _ => {}
    }
    let over = merged.is_some() || merged_by_factory.is_some() || ended.is_some();
    let state = after().find_map(|(_, event)| match event {
        Event::StateChanged { to, .. } => Some(*to),
        _ => None,
    });
    let ready = !replaced && !over && state == Some(State::PrOpen);
    digest.wedged_runs.extend(wedged);
    digest.ready.extend(ready.then(listed));
    digest.merged.extend(merged);
    digest.merged_by_factory.extend(merged_by_factory);
    digest.ended.extend(ended);
}

fn caused_by(event: &RunEvent, reason: &str) -> bool {
    let cause = event.cause.as_ref();
    cause.and_then(|c| c["reason"].as_str()) == Some(reason)
}

fn recorded_merge(told: &[(&RunEvent, Event)]) -> Option<Option<String>> {
    told.iter().rev().find_map(|(_, event)| match event {
        Event::StepChanged { step } => {
            let rest = step.strip_prefix(MERGE_RECORDED)?;
            Some(rest.split_whitespace().nth(1).map(Into::into))
        }
        _ => None,
    })
}

fn decoded(event: &RunEvent) -> Option<Event> {
    Event::from_parts(&event.event, &event.data)
}

fn title(events: &[RunEvent]) -> Option<String> {
    let first = events.iter().find(|e| e.event == names::SESSION_LAUNCHED)?;
    match decoded(first)? {
        Event::SessionLaunched { title, .. } => title.as_deref().map(redact),
        _ => None,
    }
}

fn pr_url(events: &[RunEvent]) -> Option<String> {
    let newest = |name: &'static str| events.iter().rev().filter(move |e| e.event == name);
    let finished = newest(names::FINISHED).next().and_then(decoded);
    if let Some(Event::Finished {
        pr_url: Some(url), ..
    }) = finished
    {
        return Some(url);
    }
    newest(names::PR_OPENED).find_map(|e| match decoded(e) {
        Some(Event::PrOpened { url, .. }) => Some(url),
        _ => None,
    })
}

fn newest<'a, T>(
    trail: impl IntoIterator<Item = &'a StoredScheduleEvent>,
    pick: impl Fn(&'a TrailEvent) -> Option<T>,
) -> Option<(EpochMs, T)> {
    newest_event(trail, pick).map(|(e, picked)| (e.body.at, picked))
}

fn newest_event<'a, T>(
    trail: impl IntoIterator<Item = &'a StoredScheduleEvent>,
    pick: impl Fn(&'a TrailEvent) -> Option<T>,
) -> Option<(&'a StoredScheduleEvent, T)> {
    trail
        .into_iter()
        .filter_map(|e| Some((e, pick(&e.body.event)?)))
        .max_by_key(|(e, _)| (e.version, e.owner))
}

fn standing_wedge<'a>(
    trail: impl Iterator<Item = &'a StoredScheduleEvent> + Clone,
    session: Option<SessionId>,
    dismissed: &BTreeSet<String>,
) -> Option<SlotWedged> {
    let state = |e| wedged(e).filter(|why| *why != SlotWedged::OverLimit);
    let limit = |e| wedged(e).filter(|why| *why == SlotWedged::OverLimit);
    [
        newest_event(trail.clone(), state),
        newest_event(trail, limit),
    ]
    .into_iter()
    .flatten()
    .filter(|(e, why)| {
        let kind = match why {
            SlotWedged::Stuck => Kind::SessionStuck,
            SlotWedged::Failed => Kind::SessionFailed,
            SlotWedged::OverLimit => Kind::ScheduledOverLimit,
        };
        !session.is_some_and(|s| dismissed.contains(&occurrence(&item_id(kind, s), e.body.at)))
    })
    .max_by_key(|(e, _)| (e.version, e.owner))
    .map(|(_, why)| why)
}

fn add_slots(
    store: &impl Reads,
    settings: &SharedSettings,
    digest: &mut Digest,
) -> Result<(), StoreError> {
    for (schedule, slot) in slots_changed(store, digest.from)? {
        let read = store.read(|store| {
            let trail = store.slot_events(schedule, slot)?;
            let read = read_slot(store, settings, (schedule, slot), &trail)?;
            Ok((trail, read))
        });
        let what = format_args!("slot {} of schedule {schedule}", slot.0);
        let Some((trail, read)) = readable(read, what)? else {
            continue;
        };
        let after = || trail.iter().filter(|e| e.body.at > digest.from);
        if after().next().is_none() {
            continue;
        }
        if let Some(why) = standing_wedge(after(), read.session, &settings.dismissed) {
            digest.wedged_slots.push(DigestWedgedSlot {
                slot: read.clone(),
                why,
            });
        }
        digest.scheduled.push(read);
    }
    digest
        .scheduled
        .sort_by(|a, b| slot_order(a).cmp(&slot_order(b)));
    digest
        .wedged_slots
        .sort_by(|a, b| slot_order(&a.slot).cmp(&slot_order(&b.slot)));
    Ok(())
}

fn slots_changed(
    store: &impl Reads,
    from: EpochMs,
) -> Result<BTreeSet<(ScheduleId, EpochMs)>, StoreError> {
    let mut changed = BTreeSet::new();
    let mut after = Some(String::new());
    while let Some(last) = after {
        let page = store.read(|store| store.slots_changed(&last, from, TRAIL_PAGE))?;
        changed.extend(page.slots);
        after = page.next;
    }
    Ok(changed)
}

fn slot_order(slot: &DigestSlot) -> impl Ord + '_ {
    (
        none_last(slot.project_name.as_ref()),
        &slot.name,
        Reverse(slot.slot),
        slot.schedule,
    )
}

fn wedged(event: &TrailEvent) -> Option<SlotWedged> {
    match event {
        TrailEvent::State {
            to: TrailState::Stuck,
            ..
        } => Some(SlotWedged::Stuck),
        TrailEvent::State {
            to: TrailState::Failed,
            ..
        } => Some(SlotWedged::Failed),
        TrailEvent::OverLimit { .. } => Some(SlotWedged::OverLimit),
        _ => None,
    }
}

pub(crate) fn slot_end(trail: &[StoredScheduleEvent]) -> SlotEnd {
    let has = |of: fn(&TrailEvent) -> bool| trail.iter().any(|e| of(&e.body.event));
    if has(|e| matches!(e, TrailEvent::Archived)) {
        SlotEnd::Archived
    } else if has(|e| matches!(e, TrailEvent::Ended { .. })) {
        SlotEnd::Ended
    } else if has(|e| matches!(e, TrailEvent::PlaceFailed { .. })) {
        SlotEnd::PlaceFailed
    } else if has(|e| matches!(e, TrailEvent::Fired { .. }))
        && !has(|e| matches!(e, TrailEvent::Placed { .. }))
    {
        SlotEnd::NotStarted
    } else {
        SlotEnd::Running
    }
}

fn read_slot(
    store: &Store,
    settings: &SharedSettings,
    (schedule, slot): (ScheduleId, EpochMs),
    trail: &[StoredScheduleEvent],
) -> Result<DigestSlot, StoreError> {
    let fired = newest(trail, |event| match event {
        TrailEvent::Fired { name } => Some(name.clone()),
        _ => None,
    });
    let placed = newest(trail, |event| match event {
        TrailEvent::Placed { machine, .. } => Some(*machine),
        _ => None,
    });
    let place_failed = newest(trail, |event| match event {
        TrailEvent::PlaceFailed { reason } => Some(redact(reason)),
        _ => None,
    });
    let started = newest(trail, |event| match event {
        TrailEvent::Started { session, .. } => Some(*session),
        _ => None,
    });
    let state = newest(trail, |event| match event {
        TrailEvent::State { to, waiting_for } => Some((*to, waiting_for.as_deref().map(redact))),
        _ => None,
    });
    let ended = newest(trail, |event| match event {
        TrailEvent::Ended { code } => Some(*code),
        _ => None,
    });
    let has = |event: &TrailEvent| trail.iter().any(|e| e.body.event == *event);
    let limit = if has(&TrailEvent::StopFailed) {
        Some(SlotLimit::StopFailed)
    } else if has(&TrailEvent::LimitDone {
        action: OnLimit::Stop,
    }) {
        Some(SlotLimit::Stopped)
    } else {
        let over = trail.iter().any(|e| {
            matches!(
                e.body.event,
                TrailEvent::OverLimit {
                    action: OnLimit::Notify,
                    ..
                }
            )
        });
        over.then_some(SlotLimit::Over)
    };
    let terminal = match started {
        Some((_, session)) => store.session(session)?.map(|s| s.body.terminal),
        None => None,
    };
    let held = settings.schedules.get(&schedule);
    let name = match (held, &fired) {
        (Some(held), _) => held.name.clone(),
        (None, Some((_, name))) => name.clone(),
        (None, None) => schedule.to_string(),
    };
    let project = held.map(|s| s.project);
    let machine = placed.map(|(_, machine)| machine);
    let (last_state, waiting_for) = match state {
        Some((_, (to, waiting_for))) => (Some(to), waiting_for),
        None => (None, None),
    };
    Ok(DigestSlot {
        schedule,
        name,
        project,
        project_name: project.and_then(|id| project_name(settings, id)),
        slot,
        machine,
        machine_name: machine.map(|id| settings.machine_name(id)),
        session: started.map(|(_, session)| session),
        terminal,
        end: slot_end(trail),
        last_state,
        waiting_for,
        code: ended.and_then(|(_, code)| code),
        place_failed: place_failed.map(|(_, reason)| reason),
        limit,
        fired_at: fired.map(|(at, _)| at),
        started_at: started.map(|(at, _)| at),
        ended_at: ended.map(|(at, _)| at),
    })
}

#[cfg(test)]
#[allow(clippy::module_inception)]
mod digest {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, FactoryStatus, RunEvent, RunId, StuckCode,
    };
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{
        MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId,
    };
    use foundry_proto::record::{AnyRecord, Origin, Record, Session};
    use foundry_proto::settings::{
        Hour, Machine, Minute, OnLimit, Project, Schedule, SharedSettings, Stamp, When,
    };
    use foundry_proto::state::SessionState;
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::shape::{self, Digest, DigestRun, DigestSlot, SlotEnd, SlotLimit, SlotWedged};
    use super::{Reads, TRAIL_PAGE, add_slots, since};
    use crate::factory::ledger::list::summaries;
    use crate::factory::ledger::testing::{T0, open_store, put};
    use crate::raise::{Item, Kind};
    use crate::store::{SharedStore, Store, StoreError};
    use crate::test_log::Logged;

    const FROM: EpochMs = EpochMs(T0);
    const BEFORE: u64 = T0 - 60_000;
    const AFTER: u64 = T0 + 60_000;

    struct Night {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        me: MachineId,
        version: Cell<u64>,
        status: BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
    }

    impl Night {
        fn new() -> Self {
            let (data, store) = open_store();
            Self {
                _data: data,
                store,
                me: MachineId::random(),
                version: Cell::new(0),
                status: BTreeMap::new(),
            }
        }

        fn settings(&self, change: impl FnOnce(&mut SharedSettings)) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(&mut held);
            store.apply_settings(held).unwrap();
        }

        fn project(&self, name: &str) -> ProjectId {
            let id = ProjectId::random();
            self.settings(|s| {
                s.projects.push(Project {
                    id,
                    name: name.into(),
                    repo: format!("https://github.com/o/{name}.git"),
                });
            });
            id
        }

        fn schedule(&self, project: ProjectId, name: &str) -> ScheduleId {
            let id = ScheduleId::random();
            self.settings(|s| {
                s.schedules.insert(
                    id,
                    Schedule {
                        id,
                        project,
                        base: None,
                        name: name.into(),
                        model: "sonnet".into(),
                        prompt: "update the dependencies".into(),
                        when: When::Day {
                            hour: Hour::new(9).unwrap(),
                            minute: Minute::new(0).unwrap(),
                        },
                        zone: "Australia/Brisbane".into(),
                        paused: false,
                        armed: EpochMs(1),
                        fired: None,
                        effort: None,
                        limit_minutes: None,
                        on_limit: None,
                        limit_stamp: Stamp::NONE,
                    },
                );
            });
            id
        }

        fn next_version(&self) -> u64 {
            self.version.set(self.version.get() + 1);
            self.version.get()
        }

        fn run(&self, run: &RunId, ms: u64, event: &str, data: Value) {
            self.caused(run, ms, event, data, None);
        }

        fn caused(&self, run: &RunId, ms: u64, event: &str, data: Value, cause: Option<Value>) {
            let version = self.next_version();
            put(
                &self.store,
                self.me,
                version,
                run,
                1,
                ms,
                event,
                data,
                cause,
            );
        }

        fn damage(&self, key: &str, record: &str) {
            self.damage_cell(key, "record", record);
        }

        fn damage_cell(&self, key: &str, column: &str, cell: impl rusqlite::ToSql) {
            let db = rusqlite::Connection::open(self._data.path().join("foundry.db")).unwrap();
            let changed = db
                .execute(
                    &format!("UPDATE factory_records SET {column} = ?1 WHERE id LIKE ?2"),
                    (cell, format!("{key}/%")),
                )
                .unwrap();
            assert_eq!(changed, 1);
        }

        fn trail(&self, schedule: ScheduleId, slot: u64, at: u64, event: TrailEvent) {
            self.trail_at(self.next_version(), schedule, slot, at, event);
        }

        fn trail_at(
            &self,
            version: u64,
            schedule: ScheduleId,
            slot: u64,
            at: u64,
            event: TrailEvent,
        ) {
            let record = FactoryRecord {
                owner: self.me,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot: EpochMs(slot),
                    at: EpochMs(at),
                    event,
                }),
            };
            let mut store = self.store.lock().unwrap();
            store.apply_factory(&record, self.me).unwrap();
        }

        fn session(&self, origin: Option<Origin>) -> (SessionId, TerminalId) {
            let (id, terminal) = (SessionId::random(), TerminalId::random());
            let owner = self.me;
            let mut store = self.store.lock().unwrap();
            store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner,
                        version,
                        deleted: false,
                        body: Session {
                            id,
                            workspace: WorkspaceId::random(),
                            terminal,
                            provider: foundry_proto::factory::Provider::Claude,
                            model: "sonnet".into(),
                            ran_model: None,
                            state: SessionState::WaitingForYou,
                            name: None,
                            since: None,
                            folder: None,
                            conversation: None,
                            transcript: None,
                            resumed_from: None,
                            account: None,
                            run: None,
                            origin,
                            director_thread: false,
                            cut_off: false,
                        },
                    })
                })
                .unwrap();
            (id, terminal)
        }

        fn item(&self, id: &str, kind: Kind, project: Option<ProjectId>) -> Item {
            Item {
                id: id.into(),
                kind,
                project,
                machine: self.me,
                machine_name: "studio".into(),
                what: "something".into(),
                title: None,
                detail: None,
                todo: "look".into(),
                terminal: None,
                issue_url: None,
                pr_url: None,
                retryable: false,
                card: None,
                no_account: false,
                approved_at: None,
                raised_at: None,
                sentence: None,
            }
        }

        fn holds(&mut self, project: ProjectId, ready: Value) {
            let status = serde_json::from_value(json!({
                "project": project, "pass": 41, "holds": true, "generation": 3,
                "not_holding": null, "idle": null, "owner_ignored": false,
                "ready": ready, "feedback_waiting": [], "runs": [], "held_up": [],
                "gate_infra": [], "finished": [], "foreign": [], "credential": null,
            }))
            .unwrap();
            self.status.insert(project, (self.me, status));
        }

        fn digest(&self, attention: &[Item]) -> Digest {
            self.digest_from(attention, FROM)
        }

        fn digest_from(&self, attention: &[Item], from: EpochMs) -> Digest {
            since(&*self.store.lock().unwrap(), attention, &self.status, from).unwrap()
        }

        fn slot(&self, schedule: ScheduleId, slot: u64) -> DigestSlot {
            let digest = self.digest(&[]);
            let mut held = digest.scheduled.into_iter();
            held.find(|s| s.schedule == schedule && s.slot == EpochMs(slot))
                .expect("the slot is listed")
        }
    }

    fn run_of(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(&format!("o/{repo}"), issue, attempt).unwrap()
    }

    fn pr_open() -> Value {
        json!({ "from": "building", "to": "pr-open" })
    }

    fn finished(pr_end: &str, pr_url: Option<&str>) -> Value {
        json!({
            "outcome": "pr-open", "total_ms": 1, "gate_attempts": 1, "review_cycles": 0,
            "pr_url": pr_url, "pr_end": pr_end,
        })
    }

    fn issues(runs: &[DigestRun]) -> Vec<(&str, u64, u32)> {
        runs.iter()
            .map(|r| (r.project_name.as_str(), r.issue, r.run.attempt()))
            .collect()
    }

    fn fired(name: &str) -> TrailEvent {
        TrailEvent::Fired { name: name.into() }
    }

    fn state(to: TrailState, waiting_for: Option<&str>) -> TrailEvent {
        TrailEvent::State {
            to,
            waiting_for: waiting_for.map(Into::into),
        }
    }

    #[test]
    fn since_is_the_function_the_daily_post_takes() {
        let _: shape::Since = since;
    }

    #[test]
    fn a_night_with_no_records_is_empty_and_echoes_from() {
        let night = Night::new();
        night.project("alpha");
        let digest = night.digest(&[]);
        assert_eq!(digest.from, FROM);
        assert_eq!(
            serde_json::to_value(&digest).unwrap(),
            json!({
                "from": T0, "needs_you": [], "wedged_runs": [], "wedged_slots": [], "ready": [],
                "merged": [], "merged_by_factory": [], "held": [], "ended": [], "scheduled": [],
            })
        );
    }

    #[test]
    fn needs_you_is_every_item_by_project_name_then_as_the_list_has_them() {
        let night = Night::new();
        let (zeta, alpha) = (night.project("zeta"), night.project("alpha"));
        let items = [
            night.item("a", Kind::SessionWaiting, None),
            night.item("b", Kind::SessionWaiting, Some(zeta)),
            night.item("c", Kind::RunStuck, Some(alpha)),
            night.item("d", Kind::RunStuck, Some(zeta)),
            night.item("e", Kind::GatewayUnhealthy, Some(alpha)),
            night.item("f", Kind::GatewayUnhealthy, Some(ProjectId::random())),
        ];
        let digest = night.digest(&items);
        let ids: Vec<&str> = digest
            .needs_you
            .iter()
            .map(|n| n.item.id.as_str())
            .collect();
        assert_eq!(ids, ["c", "e", "b", "d", "a", "f"]);
        assert_eq!(digest.needs_you[0].item, items[2]);
    }

    #[test]
    fn a_waiting_scheduled_session_says_what_it_waits_for() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let (_, scheduled) = night.session(Some(Origin::Scheduled {
            schedule,
            slot: EpochMs(BEFORE),
        }));
        let (_, by_hand) = night.session(None);
        night.trail_at(
            9,
            schedule,
            BEFORE,
            BEFORE,
            state(TrailState::WaitingForYou, Some("the newest question")),
        );
        night.trail_at(
            4,
            schedule,
            BEFORE,
            AFTER,
            state(TrailState::WaitingForYou, Some("an older question")),
        );
        night.trail_at(
            11,
            schedule,
            BEFORE,
            AFTER,
            state(TrailState::Working, None),
        );
        night.trail_at(
            12,
            schedule,
            AFTER,
            AFTER,
            state(TrailState::WaitingForYou, Some("another slot's question")),
        );
        let waiting = |id: &str, kind, terminal| Item {
            terminal: Some(terminal),
            ..night.item(id, kind, None)
        };
        let digest = night.digest(&[
            waiting("a", Kind::SessionWaiting, scheduled),
            waiting("b", Kind::SessionWaiting, by_hand),
            waiting("c", Kind::SessionWaiting, TerminalId::random()),
            waiting("d", Kind::SessionStuck, scheduled),
        ]);
        let said: Vec<Option<&str>> = digest
            .needs_you
            .iter()
            .map(|n| n.waiting_for.as_deref())
            .collect();
        assert_eq!(said, [Some("the newest question"), None, None, None]);
    }

    #[test]
    fn a_run_stuck_after_from_is_wedged_with_its_code_and_the_first_line_of_its_newest_reason() {
        let night = Night::new();
        let project = night.project("alpha");
        let run = run_of("alpha", 7, 2);
        night.run(
            &run,
            BEFORE,
            "session_launched",
            json!({ "thread_id": "s1", "title": "Fix the parser" }),
        );
        night.run(
            &run,
            BEFORE,
            "step_changed",
            json!({ "step": "stuck-stop {\"code\":\"session-gone\",\"stop\":{\"reason\":\"x\"}}" }),
        );
        night.run(
            &run,
            AFTER + 5,
            "stuck",
            json!({ "reason": "the first stop" }),
        );
        night.run(
            &run,
            AFTER,
            "stuck",
            json!({ "reason": "the session is gone\nand its terminal" }),
        );
        let digest = night.digest(&[]);
        assert_eq!(
            digest.wedged_runs,
            [DigestRun {
                project,
                project_name: "alpha".into(),
                run,
                issue: 7,
                title: Some("Fix the parser".into()),
                issue_url: "https://github.com/o/alpha/issues/7".into(),
                pr_url: None,
                code: Some(StuckCode::SessionGone),
                reason: Some("the session is gone".into()),
                squash: None,
            }]
        );
        assert!(digest.ready.is_empty() && digest.ended.is_empty() && digest.merged.is_empty());
    }

    #[test]
    fn a_run_stuck_before_from_and_still_stuck_is_only_what_needs_you() {
        let night = Night::new();
        let project = night.project("alpha");
        for (issue, ms) in [(7, BEFORE), (8, T0)] {
            let run = run_of("alpha", issue, 1);
            night.run(&run, ms, "stuck", json!({ "reason": "old" }));
        }
        let digest = night.digest(&[night.item("run_stuck:7", Kind::RunStuck, Some(project))]);
        assert_eq!(digest.wedged_runs, []);
        assert_eq!(digest.needs_you.len(), 1);
        assert_eq!(digest.needs_you[0].item.kind, Kind::RunStuck);
    }

    #[test]
    fn a_run_that_reached_pr_open_twice_after_from_is_ready_once_with_its_newest_pr() {
        let night = Night::new();
        night.project("alpha");
        let run = run_of("alpha", 7, 1);
        let opened = |pr: u64| json!({ "pr": pr, "url": format!("https://pr/{pr}") });
        night.run(&run, AFTER, "pr_opened", opened(1));
        night.run(&run, AFTER, "state_changed", pr_open());
        night.run(
            &run,
            AFTER,
            "state_changed",
            json!({ "from": "pr-open", "to": "building" }),
        );
        night.run(&run, AFTER, "pr_opened", opened(2));
        night.run(&run, AFTER, "state_changed", pr_open());
        let building = run_of("alpha", 8, 1);
        night.run(
            &building,
            AFTER,
            "state_changed",
            json!({ "from": "triage", "to": "building" }),
        );
        let digest = night.digest(&[]);
        assert_eq!(issues(&digest.ready), [("alpha", 7, 1)]);
        assert_eq!(digest.ready[0].pr_url.as_deref(), Some("https://pr/2"));
        assert_eq!(digest.ready[0].code, None);
        assert_eq!(digest.ready[0].reason, None);
    }

    #[test]
    fn a_run_ready_before_from_and_merged_after_is_merged_and_not_ready() {
        let night = Night::new();
        night.project("alpha");
        let by_person = run_of("alpha", 7, 1);
        let by_factory = run_of("alpha", 8, 1);
        let long_merged = run_of("alpha", 9, 1);
        for run in [&by_person, &by_factory, &long_merged] {
            night.run(run, BEFORE, "state_changed", pr_open());
            night.run(
                run,
                BEFORE,
                "pr_opened",
                json!({ "pr": 1, "url": "https://pr/opened" }),
            );
        }
        night.run(
            &by_factory,
            BEFORE,
            "step_changed",
            json!({ "step": "merge-recorded aaaa111 bbbb222" }),
        );
        night.run(
            &by_person,
            BEFORE,
            "step_changed",
            json!({ "step": "merge-recorded-not aaaa111 bbbb222" }),
        );
        let merged = finished("merged", Some("https://pr/finished"));
        night.run(&by_person, AFTER, "finished", merged.clone());
        night.run(&by_factory, AFTER, "finished", merged.clone());
        night.run(&long_merged, BEFORE, "finished", merged);
        let digest = night.digest(&[]);
        assert_eq!(digest.ready, []);
        assert_eq!(digest.ended, []);
        assert_eq!(issues(&digest.merged), [("alpha", 7, 1)]);
        assert_eq!(
            digest.merged[0].pr_url.as_deref(),
            Some("https://pr/finished")
        );
        assert_eq!(digest.merged[0].squash, None);
        assert_eq!(issues(&digest.merged_by_factory), [("alpha", 8, 1)]);
        assert_eq!(
            digest.merged_by_factory[0].squash.as_deref(),
            Some("bbbb222")
        );
    }

    #[test]
    fn a_closed_pull_request_and_a_closed_issue_each_end_without_a_merge() {
        let night = Night::new();
        night.project("alpha");
        let url = "https://github.com/o/alpha/pull/3";
        let closed = run_of("alpha", 7, 1);
        night.run(&closed, BEFORE, "pr_opened", json!({ "pr": 3, "url": url }));
        night.run(&closed, AFTER, "finished", finished("closed", None));
        let abandoned = json!({
            "outcome": "stuck", "total_ms": 1, "gate_attempts": 0, "review_cycles": 0,
        });
        for (issue, ms, reason) in [
            (8, AFTER, "issue-closed"),
            (9, AFTER, "stuck"),
            (10, BEFORE, "issue-closed"),
        ] {
            night.caused(
                &run_of("alpha", issue, 1),
                ms,
                "finished",
                abandoned.clone(),
                Some(json!({ "step": "pass", "reason": reason })),
            );
        }
        let digest = night.digest(&[]);
        assert_eq!(issues(&digest.ended), [("alpha", 7, 1), ("alpha", 8, 1)]);
        assert_eq!(digest.ended[0].pr_url.as_deref(), Some(url));
        assert_eq!(digest.ended[1].pr_url, None);
        assert_eq!(digest.merged, []);
        assert_eq!(digest.wedged_runs, []);
    }

    #[test]
    fn a_held_issue_is_listed_whatever_from_is() {
        let mut night = Night::new();
        let (zeta, alpha) = (night.project("zeta"), night.project("alpha"));
        let held = "held: 3 stuck rounds; eligible from 2026-12-23T09:00:00Z";
        night.holds(
            zeta,
            json!([{ "issue": 4, "title": "Four", "reason": held }]),
        );
        night.holds(
            alpha,
            json!([
                { "issue": 9, "title": "Nine", "reason": held },
                { "issue": 2, "title": "Two", "reason": "waiting for a slot" },
                { "issue": 3, "title": "Three", "reason": held },
                { "issue": 5, "title": "Five", "reason": "was held: once" },
            ]),
        );
        for from in [EpochMs(0), FROM, EpochMs(u64::MAX)] {
            let digest = night.digest_from(&[], from);
            let listed: Vec<(&str, u64, &str)> = digest
                .held
                .iter()
                .map(|h| (h.project_name.as_str(), h.issue, h.title.as_str()))
                .collect();
            assert_eq!(
                listed,
                [
                    ("alpha", 3, "Three"),
                    ("alpha", 9, "Nine"),
                    ("zeta", 4, "Four")
                ]
            );
            assert_eq!(digest.held[0].reason, held);
            assert_eq!(digest.held[0].project, alpha);
        }
    }

    #[test]
    fn runs_are_ordered_by_project_issue_and_attempt_and_never_by_time() {
        let night = Night::new();
        night.project("zeta");
        night.project("alpha");
        let order = [
            ("zeta", 1, 1),
            ("alpha", 20, 1),
            ("alpha", 3, 2),
            ("alpha", 3, 1),
        ];
        for (nth, (repo, issue, attempt)) in order.into_iter().enumerate() {
            let run = run_of(repo, issue, attempt);
            let ms = AFTER + nth as u64;
            let ready = run_of(repo, issue + 30, attempt);
            night.run(&ready, ms, "state_changed", pr_open());
            night.run(&run, ms, "stuck", json!({ "reason": "x" }));
            night.run(&run, ms, "finished", finished("closed", None));
        }
        let expected = [
            ("alpha", 3, 1),
            ("alpha", 3, 2),
            ("alpha", 20, 1),
            ("zeta", 1, 1),
        ];
        let digest = night.digest(&[]);
        assert_eq!(
            issues(&digest.ready),
            [("alpha", 33, 2), ("alpha", 50, 1), ("zeta", 31, 1)]
        );
        assert_eq!(issues(&digest.wedged_runs), expected);
        assert_eq!(issues(&digest.ended), expected);
    }

    #[test]
    fn a_dismissed_stop_is_left_out_and_a_later_stop_of_the_run_is_listed() {
        let night = Night::new();
        night.project("alpha");
        let run = run_of("alpha", 7, 1);
        let stuck = |at| night.run(&run, at, "stuck", json!({ "reason": "x" }));
        let dismiss = |at: u64| {
            night.settings(|s| {
                s.dismissed.insert(format!("run_stuck:{run}@{at}"));
            });
        };
        stuck(AFTER);
        dismiss(AFTER + 1);
        assert_eq!(issues(&night.digest(&[]).wedged_runs), [("alpha", 7, 1)]);
        dismiss(AFTER);
        assert_eq!(night.digest(&[]).wedged_runs, []);
        stuck(AFTER + 2);
        assert_eq!(issues(&night.digest(&[]).wedged_runs), [("alpha", 7, 1)]);
    }

    #[test]
    fn a_project_that_is_not_on_github_and_a_run_of_no_project_are_left_out() {
        let night = Night::new();
        night.settings(|s| {
            s.projects.push(Project {
                id: ProjectId::random(),
                name: "elsewhere".into(),
                repo: "https://git.example/o/elsewhere".into(),
            });
        });
        for repo in ["elsewhere", "unknown"] {
            let run = run_of(repo, 1, 1);
            night.run(&run, AFTER, "stuck", json!({ "reason": "x" }));
        }
        assert_eq!(night.digest(&[]).wedged_runs, []);
    }

    #[test]
    fn a_slot_with_only_fired_is_not_started() {
        let night = Night::new();
        let project = night.project("alpha");
        let schedule = night.schedule(project, "nightly");
        night.trail(schedule, BEFORE, AFTER, fired("an old name"));
        assert_eq!(
            night.slot(schedule, BEFORE),
            DigestSlot {
                schedule,
                name: "nightly".into(),
                project: Some(project),
                project_name: Some("alpha".into()),
                slot: EpochMs(BEFORE),
                machine: None,
                machine_name: None,
                session: None,
                terminal: None,
                end: SlotEnd::NotStarted,
                last_state: None,
                waiting_for: None,
                code: None,
                place_failed: None,
                limit: None,
                fired_at: Some(EpochMs(AFTER)),
                started_at: None,
                ended_at: None,
            }
        );
    }

    #[test]
    fn a_slot_is_read_whole_with_its_machine_session_terminal_state_and_code() {
        let night = Night::new();
        let me = night.me;
        night.settings(|s| {
            s.machines.push(Machine {
                id: me,
                name: "studio".into(),
                address: "100.64.0.1:7433".into(),
                key: Hex::default(),
            });
        });
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let (session, terminal) = night.session(None);
        night.trail(schedule, BEFORE, BEFORE, fired("nightly"));
        let placed = TrailEvent::Placed {
            machine: me,
            workspace: WorkspaceId::random(),
        };
        night.trail(schedule, BEFORE, BEFORE + 1, placed);
        assert_eq!(night.digest(&[]).scheduled, []);
        let started = TrailEvent::Started {
            session,
            limit_minutes: 60,
            on_limit: OnLimit::Stop,
        };
        night.trail(schedule, BEFORE, BEFORE + 2, started);
        night.trail(
            schedule,
            BEFORE,
            AFTER + 9,
            state(TrailState::Working, None),
        );
        let asks = state(TrailState::WaitingForYou, Some("a permission"));
        night.trail(schedule, BEFORE, AFTER, asks);
        let running = night.slot(schedule, BEFORE);
        assert_eq!(running.end, SlotEnd::Running);
        assert_eq!(running.machine, Some(me));
        assert_eq!(running.machine_name.as_deref(), Some("studio"));
        assert_eq!(running.session, Some(session));
        assert_eq!(running.terminal, Some(terminal));
        assert_eq!(running.last_state, Some(TrailState::WaitingForYou));
        assert_eq!(running.waiting_for.as_deref(), Some("a permission"));
        assert_eq!(running.fired_at, Some(EpochMs(BEFORE)));
        assert_eq!(running.started_at, Some(EpochMs(BEFORE + 2)));
        assert_eq!((running.ended_at, running.code), (None, None));

        let ended = TrailEvent::Ended { code: Some(3) };
        night.trail(schedule, BEFORE, AFTER + 10, ended);
        let ended = night.slot(schedule, BEFORE);
        assert_eq!((ended.end, ended.code), (SlotEnd::Ended, Some(3)));
        assert_eq!(ended.ended_at, Some(EpochMs(AFTER + 10)));
        assert_eq!(ended.limit, None);

        night.trail(schedule, BEFORE, AFTER + 11, TrailEvent::Archived);
        let archived = night.slot(schedule, BEFORE);
        assert_eq!((archived.end, archived.code), (SlotEnd::Archived, Some(3)));
    }

    #[test]
    fn a_slot_that_was_not_placed_says_why() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        night.trail(schedule, BEFORE, AFTER, fired("nightly"));
        let failed = TrailEvent::PlaceFailed {
            reason: "no machine had room".into(),
        };
        night.trail(schedule, BEFORE, AFTER, failed);
        let slot = night.slot(schedule, BEFORE);
        assert_eq!(slot.end, SlotEnd::PlaceFailed);
        assert_eq!(slot.place_failed.as_deref(), Some("no machine had room"));
    }

    #[test]
    fn a_failed_stop_wins_over_a_stop_and_a_stop_over_a_notice() {
        let over = |action| TrailEvent::OverLimit {
            action,
            limit_minutes: 60,
        };
        let done = |action| TrailEvent::LimitDone { action };
        for (events, limit) in [
            (vec![over(OnLimit::Notify)], Some(SlotLimit::Over)),
            (vec![over(OnLimit::Stop)], None),
            (
                vec![over(OnLimit::Notify), done(OnLimit::Notify)],
                Some(SlotLimit::Over),
            ),
            (
                vec![done(OnLimit::Stop), over(OnLimit::Notify)],
                Some(SlotLimit::Stopped),
            ),
            (
                vec![over(OnLimit::Stop), done(OnLimit::Stop)],
                Some(SlotLimit::Stopped),
            ),
            (
                vec![TrailEvent::StopFailed, done(OnLimit::Stop)],
                Some(SlotLimit::StopFailed),
            ),
        ] {
            let night = Night::new();
            let schedule = night.schedule(night.project("alpha"), "nightly");
            for event in events.clone() {
                night.trail(schedule, BEFORE, AFTER, event);
            }
            assert_eq!(night.slot(schedule, BEFORE).limit, limit, "{events:?}");
        }
    }

    #[test]
    fn a_removed_schedules_slot_is_listed_under_the_name_it_last_fired_with() {
        let night = Night::new();
        let schedule = ScheduleId::random();
        night.trail_at(5, schedule, BEFORE, BEFORE, fired("the newest name"));
        night.trail_at(2, schedule, BEFORE, AFTER, fired("an older name"));
        let slot = night.slot(schedule, BEFORE);
        assert_eq!(slot.name, "the newest name");
        assert_eq!((slot.project, slot.project_name), (None, None));
    }

    #[test]
    fn slots_are_ordered_by_project_then_schedule_name_then_newest_slot_first() {
        let night = Night::new();
        let removed = ScheduleId::random();
        let alpha = night.project("alpha");
        let late = night.schedule(alpha, "weekly");
        let early = night.schedule(alpha, "nightly");
        let zeta = night.schedule(night.project("zeta"), "a first name");
        let fired_in_turn = [(removed, 1), (zeta, 1), (late, 1), (early, 9), (early, 2)];
        for (at, (schedule, slot)) in (AFTER..).zip(fired_in_turn) {
            night.trail(schedule, slot, at, fired("a name"));
            night.trail(schedule, slot, at, state(TrailState::Stuck, None));
        }
        let digest = night.digest(&[]);
        let expected = [(early, 9), (early, 2), (late, 1), (zeta, 1), (removed, 1)];
        let listed: Vec<(ScheduleId, u64)> = digest
            .scheduled
            .iter()
            .map(|s| (s.schedule, s.slot.0))
            .collect();
        assert_eq!(listed, expected);
        let wedged: Vec<(ScheduleId, u64)> = digest
            .wedged_slots
            .iter()
            .map(|w| (w.slot.schedule, w.slot.slot.0))
            .collect();
        assert_eq!(wedged, expected);
    }

    #[test]
    fn a_wedged_slot_is_listed_once_with_the_newest_of_what_went_wrong_after_from() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let over = || TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 60,
        };
        let stuck = || state(TrailState::Stuck, None);
        let failed = || state(TrailState::Failed, None);
        let mut version = 0;
        for (slot, events) in [
            (1, vec![(AFTER, stuck())]),
            (2, vec![(AFTER + 5, stuck()), (AFTER, failed())]),
            (3, vec![(AFTER + 5, failed()), (AFTER, over())]),
            (4, vec![(AFTER, stuck()), (BEFORE, failed())]),
            (
                5,
                vec![(BEFORE, stuck()), (AFTER, state(TrailState::Idle, None))],
            ),
            (6, vec![(T0, over())]),
            (
                7,
                vec![(FROM.0, stuck()), (AFTER, state(TrailState::Idle, None))],
            ),
        ] {
            for (at, event) in events {
                version += 1;
                night.trail_at(version, schedule, slot, at, event);
            }
        }
        let digest = night.digest(&[]);
        let wedged: Vec<(u64, SlotWedged)> = digest
            .wedged_slots
            .iter()
            .map(|w| (w.slot.slot.0, w.why))
            .collect();
        assert_eq!(
            wedged,
            [
                (4, SlotWedged::Stuck),
                (3, SlotWedged::OverLimit),
                (2, SlotWedged::Failed),
                (1, SlotWedged::Stuck),
            ]
        );
        assert_eq!(digest.wedged_slots[0].slot, night.slot(schedule, 4));
    }

    #[test]
    fn a_dismissed_wedge_of_a_slot_is_left_out_and_what_else_went_wrong_is_listed() {
        let session = SessionId::random();
        let over = || TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 60,
        };
        let stuck = || state(TrailState::Stuck, None);
        let failed = || state(TrailState::Failed, None);
        let why = |events: Vec<TrailEvent>, dismissed: &[(&str, u64)]| {
            let night = Night::new();
            let schedule = night.schedule(night.project("alpha"), "nightly");
            let started = TrailEvent::Started {
                session,
                limit_minutes: 60,
                on_limit: OnLimit::Notify,
            };
            night.trail_at(1, schedule, 1, AFTER, started);
            for (n, event) in (1..).zip(events) {
                night.trail_at(n + 1, schedule, 1, AFTER + n, event);
            }
            night.settings(|s| {
                s.dismissed = dismissed
                    .iter()
                    .map(|(kind, n)| format!("{kind}:{session}@{}", AFTER + n))
                    .collect();
            });
            let digest = night.digest(&[]);
            assert_eq!(digest.scheduled.len(), 1, "the slot itself is still listed");
            digest
                .wedged_slots
                .iter()
                .map(|w| w.why)
                .collect::<Vec<_>>()
        };
        let (is_stuck, is_failed) = ("session_stuck", "session_failed");
        let is_over = "scheduled_over_limit";
        assert_eq!(why(vec![stuck()], &[(is_stuck, 1)]), []);
        assert_eq!(why(vec![failed()], &[(is_failed, 1)]), []);
        assert_eq!(why(vec![over()], &[(is_over, 1)]), []);
        assert_eq!(why(vec![stuck()], &[(is_failed, 1)]), [SlotWedged::Stuck]);
        assert_eq!(why(vec![stuck()], &[(is_stuck, 2)]), [SlotWedged::Stuck]);
        assert_eq!(
            why(vec![stuck(), over()], &[(is_over, 2)]),
            [SlotWedged::Stuck]
        );
        assert_eq!(
            why(vec![stuck(), over()], &[(is_stuck, 1)]),
            [SlotWedged::OverLimit]
        );
        assert_eq!(
            why(vec![stuck(), failed()], &[(is_failed, 2)]),
            [],
            "the failure took the place of the stop before it"
        );
        assert_eq!(
            why(
                vec![stuck(), state(TrailState::Working, None), stuck()],
                &[(is_stuck, 1)]
            ),
            [SlotWedged::Stuck]
        );
    }

    #[test]
    fn a_password_in_a_url_is_never_in_the_digest() {
        let mut night = Night::new();
        let project = night.project("alpha");
        let told = "fetch https://bot:hunter2@example.com/r failed";
        let run = run_of("alpha", 7, 1);
        night.run(
            &run,
            AFTER,
            "session_launched",
            json!({ "thread_id": "s1", "title": told }),
        );
        night.run(&run, AFTER, "stuck", json!({ "reason": told }));
        night.holds(
            project,
            json!([{ "issue": 1, "title": told, "reason": format!("held: {told}") }]),
        );
        let schedule = night.schedule(project, "nightly");
        let failed = TrailEvent::PlaceFailed {
            reason: told.into(),
        };
        night.trail(schedule, 1, AFTER, failed);
        let asks = state(TrailState::WaitingForYou, Some(told));
        night.trail(schedule, 1, AFTER, asks);
        let origin = Origin::Scheduled {
            schedule,
            slot: EpochMs(1),
        };
        let (_, terminal) = night.session(Some(origin));
        let waiting = Item {
            terminal: Some(terminal),
            ..night.item("a", Kind::SessionWaiting, Some(project))
        };
        let digest = night.digest(&[waiting]);
        let asked = digest.needs_you[0].waiting_for.as_deref().unwrap();
        assert!(asked.contains("example.com"), "{asked}");
        assert!(!asked.contains("hunter2"), "{asked}");
        let shown = serde_json::to_string(&digest).unwrap();
        assert_eq!(shown.matches("example.com").count(), 7, "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    struct Holds<'a> {
        store: &'a Store,
        count: Cell<usize>,
    }

    impl<'a> Holds<'a> {
        fn new(store: &'a Store) -> Self {
            Self {
                store,
                count: Cell::new(0),
            }
        }
    }

    impl Reads for Holds<'_> {
        fn read<T>(
            &self,
            work: impl FnOnce(&Store) -> Result<T, StoreError>,
        ) -> Result<T, StoreError> {
            self.count.set(self.count.get() + 1);
            work(self.store)
        }
    }

    #[test]
    fn each_run_and_each_slot_is_read_in_a_hold_of_its_own() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let holds = |night: &Night| {
            let store = night.store.lock().unwrap();
            let holds = Holds::new(&store);
            since(&holds, &[], &night.status, FROM).unwrap();
            holds.count.get()
        };
        let quiet = holds(&night);
        for issue in 1..=3 {
            let run = run_of("alpha", issue, 1);
            night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
        }
        assert_eq!(holds(&night), quiet + 3);
        for slot in 1..=2 {
            night.trail(schedule, slot, AFTER, fired("nightly"));
        }
        assert_eq!(holds(&night), quiet + 5);
    }

    struct Forgets<'a>(&'a Night);

    impl Reads for Forgets<'_> {
        fn read<T>(
            &self,
            work: impl FnOnce(&Store) -> Result<T, StoreError>,
        ) -> Result<T, StoreError> {
            let mut store = self.0.store.lock().unwrap();
            let read = work(&store);
            store.forget_away_records_before(EpochMs(u64::MAX)).unwrap();
            read
        }
    }

    #[test]
    fn a_slot_whose_trail_is_dropped_between_two_holds_is_not_listed() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        for slot in 1..=2 {
            night.trail(schedule, slot, AFTER, fired("nightly"));
        }
        let settings = night.store.lock().unwrap().settings().unwrap();
        let mut digest = night.digest(&[]);
        assert_eq!(std::mem::take(&mut digest.scheduled).len(), 2);
        add_slots(&Forgets(&night), &settings, &mut digest).unwrap();
        let slots: Vec<u64> = digest.scheduled.iter().map(|s| s.slot.0).collect();
        assert_eq!(slots, [2]);
    }

    #[test]
    fn a_shared_store_is_free_between_its_reads_and_answers_the_same() {
        let night = Night::new();
        night.project("alpha");
        let run = run_of("alpha", 7, 1);
        night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
        let shared = SharedStore::from(night.store.clone());
        let digest = since(&shared, &[], &night.status, FROM).unwrap();
        assert_eq!(digest, night.digest(&[]));
        assert_eq!(issues(&digest.wedged_runs), [("alpha", 7, 1)]);
        shared.read(|_| Ok(())).unwrap();
        assert!(night.store.try_lock().is_ok());
    }

    #[test]
    fn a_run_and_a_slot_with_nothing_newer_are_never_decoded() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        for issue in 1..=4 {
            let run = run_of("alpha", issue, 1);
            night.run(&run, BEFORE, "stuck", json!({ "reason": "old" }));
            night.run(&run, BEFORE, "finished", finished("merged", None));
            night.run(&run, AFTER, "gate_started", json!({}));
        }
        for slot in 1..=4 {
            night.trail(schedule, slot, BEFORE, fired("nightly"));
        }
        let decoded = || {
            let before = Store::run_rows_read();
            let digest = night.digest(&[]);
            (digest, Store::run_rows_read() - before)
        };
        let (digest, old) = decoded();
        assert_eq!(digest.wedged_runs, []);
        assert_eq!(digest.scheduled, []);
        let run = run_of("alpha", 9, 1);
        night.run(&run, BEFORE, "gate_started", json!({}));
        night.run(&run, AFTER, "stuck", json!({ "reason": "new" }));
        let (digest, with_new) = decoded();
        assert_eq!(issues(&digest.wedged_runs), [("alpha", 9, 1)]);
        assert_eq!(with_new - old, 3);
        assert_eq!(old, 0);
    }

    #[test]
    fn a_run_whose_record_cannot_be_read_is_left_out_and_every_other_is_listed() {
        for record in [
            "{}",
            "not json",
            r#"{"kind":"schedule_event","body":{}}"#,
            r#"{"kind":"run_event","body":{"event":"stuck","ms":"soon"}}"#,
        ] {
            let night = Night::new();
            night.project("alpha");
            for issue in [7, 8] {
                let run = run_of("alpha", issue, 1);
                night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
            }
            night.damage(&run_of("alpha", 7, 1).to_string(), record);
            let digest = night.digest(&[]);
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 8, 1)], "{record}");
        }
    }

    #[test]
    fn a_slot_whose_trail_cannot_be_read_is_left_out_with_a_warning_and_all_else_is_listed() {
        use rusqlite::types::Value as Cell;
        let text = |text: &str| Cell::Text(text.into());
        let another_kind = FactoryBody::RunEvent(RunEvent {
            run: run_of("alpha", 9, 1),
            generation: 1,
            ts: "hunter2".into(),
            ms: AFTER,
            event: "stuck".into(),
            data: json!({ "reason": "hunter2" }),
            cause: None,
        });
        for (column, cell) in [
            ("record", text("not json hunter2")),
            ("record", text("{}")),
            ("record", text(r#"{"kind":"schedule_event","body":{}}"#)),
            (
                "record",
                text(r#"{"kind":"schedule_event","body":{"at":"hunter2"}}"#),
            ),
            (
                "record",
                Cell::Text(serde_json::to_string(&another_kind).unwrap()),
            ),
            ("record", Cell::Blob(b"hunter2".to_vec())),
            ("owner", text("hunter2")),
        ] {
            let told = format!("{column} {cell:?}");
            let night = Night::new();
            let project = night.project("alpha");
            let schedule = night.schedule(project, "nightly");
            let run = run_of("alpha", 7, 1);
            night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
            let failed = || state(TrailState::Failed, None);
            night.trail(schedule, 1, BEFORE, failed());
            night.damage_cell(&format!("{schedule}/1"), column, cell);
            night.trail(schedule, 1, AFTER, failed());
            night.trail(schedule, 2, AFTER, failed());
            let origin = Origin::Scheduled {
                schedule,
                slot: EpochMs(1),
            };
            let (_, terminal) = night.session(Some(origin));
            let waiting = Item {
                terminal: Some(terminal),
                ..night.item("a", Kind::SessionWaiting, Some(project))
            };
            let logged = Logged::default();
            let digest = {
                let _capture = logged.capture();
                night.digest(&[waiting])
            };
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 7, 1)], "{told}");
            let slots: Vec<u64> = digest.scheduled.iter().map(|s| s.slot.0).collect();
            assert_eq!(slots, [2], "{told}");
            let wedged: Vec<u64> = digest.wedged_slots.iter().map(|s| s.slot.slot.0).collect();
            assert_eq!(wedged, [2], "{told}");
            assert_eq!(digest.needs_you.len(), 1);
            assert_eq!(digest.needs_you[0].waiting_for, None);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 2, "{told} {warnings:?}");
            for warning in warnings {
                assert!(warning.contains(&schedule.to_string()), "{warning}");
                assert!(!warning.contains("hunter2"), "{warning}");
            }
        }
    }

    #[test]
    fn a_runs_title_and_pull_request_are_the_ones_its_run_summary_shows() {
        let launched = |title: Value| {
            (
                "session_launched",
                json!({ "thread_id": "s", "title": title }),
            )
        };
        let opened = |url: &str| ("pr_opened", json!({ "pr": 1, "url": url }));
        let finished = |url: Value| {
            let data = json!({
                "outcome": "stuck", "total_ms": 1, "gate_attempts": 0, "review_cycles": 0,
                "pr_url": url, "pr_end": "closed",
            });
            ("finished", data)
        };
        let undecodable = ("session_launched", json!({ "title": "Undecodable" }));
        let later = || launched(json!("Later title"));
        for (events, title, pr_url) in [
            (vec![undecodable, later()], None, None),
            (vec![launched(Value::Null), later()], None, None),
            (
                vec![launched(json!("First title")), later()],
                Some("First title"),
                None,
            ),
            (vec![], None, None),
            (
                vec![later(), opened("https://pr/1"), opened("https://pr/2")],
                Some("Later title"),
                Some("https://pr/2"),
            ),
            (
                vec![
                    opened("https://pr/1"),
                    ("pr_opened", json!({ "url": "https://pr/2" })),
                ],
                None,
                Some("https://pr/1"),
            ),
            (
                vec![opened("https://pr/1"), finished(Value::Null)],
                None,
                Some("https://pr/1"),
            ),
            (
                vec![opened("https://pr/1"), finished(json!("https://pr/3"))],
                None,
                Some("https://pr/3"),
            ),
            (
                vec![
                    opened("https://pr/1"),
                    finished(json!("https://pr/3")),
                    ("finished", json!({ "pr_url": 5 })),
                ],
                None,
                Some("https://pr/1"),
            ),
        ] {
            let night = Night::new();
            night.project("alpha");
            let run = run_of("alpha", 7, 1);
            let told = format!("{events:?}");
            for (event, data) in events {
                night.run(&run, BEFORE, event, data);
            }
            night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
            let digest = night.digest(&[]);
            let listed = &digest.wedged_runs[0];
            let shown = &summaries(&night.store, "o/alpha").unwrap()[0];
            assert_eq!(listed.title.as_deref(), title, "{told}");
            assert_eq!(listed.pr_url.as_deref(), pr_url, "{told}");
            assert_eq!(listed.title, shown.title, "{told}");
            assert_eq!(listed.pr_url, shown.pr_url, "{told}");
        }
    }

    #[test]
    fn a_trail_longer_than_a_page_is_read_a_page_a_hold_and_listed_whole() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let slots = u64::from(TRAIL_PAGE) + 1;
        for slot in 1..=slots {
            night.trail(schedule, slot, AFTER, fired("nightly"));
        }
        let store = night.store.lock().unwrap();
        let holds = |from| {
            let holds = Holds::new(&store);
            let digest = since(&holds, &[], &night.status, from).unwrap();
            (digest.scheduled.len() as u64, holds.count.get() as u64)
        };
        let (listed, quiet) = holds(EpochMs(AFTER));
        assert_eq!(listed, 0);
        assert_eq!(holds(FROM), (slots, quiet + slots));
        let one = Night::new();
        one.project("alpha");
        let empty = one.store.lock().unwrap();
        let of_empty = Holds::new(&empty);
        since(&of_empty, &[], &one.status, FROM).unwrap();
        assert_eq!(quiet, of_empty.count.get() as u64 + 1);
    }

    #[test]
    fn a_read_the_database_refuses_fails_the_digest() {
        struct Refuses<'a>(&'a Store, usize, Cell<usize>);
        impl Reads for Refuses<'_> {
            fn read<T>(
                &self,
                work: impl FnOnce(&Store) -> Result<T, StoreError>,
            ) -> Result<T, StoreError> {
                self.2.set(self.2.get() + 1);
                if self.2.get() == self.1 {
                    return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
                }
                work(self.0)
            }
        }
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let run = run_of("alpha", 7, 1);
        night.run(&run, AFTER, "stuck", json!({ "reason": "why" }));
        night.trail(schedule, 1, AFTER, fired("nightly"));
        let store = night.store.lock().unwrap();
        let whole = Refuses(&store, usize::MAX, Cell::new(0));
        since(&whole, &[], &night.status, FROM).unwrap();
        for refused in 1..=whole.2.get() {
            let store = Refuses(&store, refused, Cell::new(0));
            let answered = since(&store, &[], &night.status, FROM);
            assert!(
                matches!(answered, Err(StoreError::Sqlite(_))),
                "read {refused} of {}",
                whole.2.get()
            );
        }
    }

    mod away {
        use super::*;

        fn ready(night: &Night, runs: &[RunId]) {
            for run in runs {
                night.run(run, AFTER, "state_changed", pr_open());
            }
        }

        #[test]
        fn a_run_that_was_ready_and_then_finished_is_listed_only_where_it_finished() {
            let night = Night::new();
            night.project("alpha");
            let runs = [1, 2, 3, 4, 5].map(|issue| run_of("alpha", issue, 1));
            ready(&night, &runs);
            let [merged, by_factory, closed, abandoned, _] = &runs;
            let recorded = json!({ "step": "merge-recorded aaaa111 bbbb222" });
            night.run(by_factory, AFTER, "step_changed", recorded);
            for (run, end) in [
                (merged, "merged"),
                (by_factory, "merged"),
                (closed, "closed"),
            ] {
                night.run(run, AFTER, "finished", finished(end, None));
            }
            night.caused(
                abandoned,
                AFTER,
                "finished",
                json!({
                    "outcome": "stuck", "total_ms": 1, "gate_attempts": 0, "review_cycles": 0,
                }),
                Some(json!({ "step": "pass", "reason": "issue-closed" })),
            );
            let digest = night.digest(&[]);
            assert_eq!(issues(&digest.ready), [("alpha", 5, 1)]);
            assert_eq!(issues(&digest.merged), [("alpha", 1, 1)]);
            assert_eq!(issues(&digest.merged_by_factory), [("alpha", 2, 1)]);
            assert_eq!(issues(&digest.ended), [("alpha", 3, 1), ("alpha", 4, 1)]);
        }

        #[test]
        fn a_run_that_left_pr_open_is_ready_only_once_it_is_back() {
            let night = Night::new();
            night.project("alpha");
            let runs = [1, 2, 3].map(|issue| run_of("alpha", issue, 1));
            ready(&night, &runs);
            let [building, back, stuck] = &runs;
            let moved = |run: &RunId, to: &str| {
                let change = json!({ "from": "pr-open", "to": to });
                night.run(run, AFTER, "state_changed", change);
            };
            moved(building, "building");
            moved(back, "building");
            night.run(back, AFTER, "state_changed", pr_open());
            night.run(stuck, AFTER, "stuck", json!({ "reason": "why" }));
            moved(stuck, "stuck");
            let digest = night.digest(&[]);
            assert_eq!(issues(&digest.ready), [("alpha", 2, 1)]);
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 3, 1)]);
        }

        #[test]
        fn a_ready_run_that_a_newer_attempt_of_its_issue_replaced_is_not_ready() {
            let night = Night::new();
            night.project("alpha");
            night.project("beta");
            ready(
                &night,
                &[
                    run_of("alpha", 7, 1),
                    run_of("alpha", 8, 1),
                    run_of("alpha", 8, 2),
                    run_of("alpha", 9, 1),
                    run_of("beta", 7, 1),
                ],
            );
            night.run(
                &run_of("alpha", 7, 2),
                AFTER,
                "state_changed",
                json!({ "from": "ready", "to": "triage" }),
            );
            assert_eq!(
                issues(&night.digest(&[]).ready),
                [("alpha", 8, 2), ("alpha", 9, 1), ("beta", 7, 1)]
            );
        }
    }

    mod changed_runs {
        use super::*;

        fn holds(night: &Night) -> usize {
            let store = night.store.lock().unwrap();
            let holds = Holds::new(&store);
            since(&holds, &[], &night.status, FROM).unwrap();
            holds.count.get()
        }

        fn stuck(night: &Night, repo: &str, issues: impl IntoIterator<Item = u64>, ms: u64) {
            for issue in issues {
                let run = run_of(repo, issue, 1);
                night.run(&run, ms, "stuck", json!({ "reason": "why" }));
            }
        }

        fn insert(night: &Night, id: &str, record: &str) {
            let db = rusqlite::Connection::open(night._data.path().join("foundry.db")).unwrap();
            db.execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', ?1, 'someone', 1, ?2)",
                [id, record],
            )
            .unwrap();
        }

        #[test]
        fn a_run_with_nothing_after_from_takes_no_hold() {
            let night = Night::new();
            for repo in ["alpha", "beta"] {
                night.project(repo);
            }
            let empty = holds(&night);
            stuck(&night, "alpha", 1..=2, AFTER);
            assert_eq!(holds(&night), empty + 2);
            stuck(&night, "alpha", 3..=9, BEFORE);
            stuck(&night, "beta", 1..=9, BEFORE);
            stuck(&night, "alpha", 10..=12, FROM.0);
            assert_eq!(holds(&night), empty + 2);
            let digest = night.digest(&[]);
            assert_eq!(
                issues(&digest.wedged_runs),
                [("alpha", 1, 1), ("alpha", 2, 1)]
            );
        }

        #[test]
        fn a_run_with_a_row_that_cannot_be_read_is_left_out_with_a_warning_whatever_from_is() {
            for record in [
                "not json hunter2",
                r#"{"kind":"run_event","body":{"event":"stuck","reason":"hunter2"}}"#,
                r#"{"kind":"run_event","body":{"event":"finished","ms":"hunter2"}}"#,
            ] {
                let night = Night::new();
                night.project("alpha");
                stuck(&night, "alpha", [7, 8], AFTER);
                let seven = run_of("alpha", 7, 1);
                insert(&night, &format!("{seven}/someone/1"), record);
                for (from, listed) in [(0, 1), (T0, 1), (AFTER, 0), (u64::MAX, 0)] {
                    let logged = Logged::default();
                    let digest = {
                        let _capture = logged.capture();
                        night.digest_from(&[], EpochMs(from))
                    };
                    let eight = [("alpha", 8, 1)];
                    assert_eq!(issues(&digest.wedged_runs), eight[..listed], "{from}");
                    let warnings = logged.warnings();
                    assert_eq!(warnings.len(), 1, "{record} {from} {warnings:?}");
                    assert!(warnings[0].contains(&seven.to_string()), "{warnings:?}");
                    assert!(!warnings[0].contains("hunter2"), "{warnings:?}");
                }
            }
        }

        #[test]
        fn a_run_of_no_project_on_github_stays_out_and_is_never_read() {
            let night = Night::new();
            night.project("alpha");
            night.project("removed");
            let moved = night.project("moved");
            let empty = holds(&night);
            stuck(&night, "alpha", [1], AFTER);
            stuck(&night, "removed", [2, 3], AFTER);
            stuck(&night, "moved", [4], AFTER);
            let damaged = run_of("removed", 5, 1);
            insert(&night, &format!("{damaged}/someone/1"), "not json");
            night.settings(|s| {
                s.projects.retain(|p| p.name != "removed");
                let project = s.projects.iter_mut().find(|p| p.id == moved).unwrap();
                project.repo = "https://gitlab.com/o/moved.git".into();
            });
            assert_eq!(holds(&night), empty + 1);
            let logged = Logged::default();
            let digest = {
                let _capture = logged.capture();
                night.digest(&[])
            };
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 1, 1)]);
            assert_eq!(logged.warnings(), Vec::<String>::new());
        }

        #[test]
        fn a_project_whose_repo_is_spelled_in_another_case_keeps_its_runs() {
            let night = Night::new();
            let project = night.project("alpha");
            night.settings(|s| {
                let held = s.projects.iter_mut().find(|p| p.id == project).unwrap();
                held.repo = "https://github.com/O/Alpha.git".into();
            });
            stuck(&night, "alpha", [7], AFTER);
            let digest = night.digest(&[]);
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 7, 1)]);
        }

        #[test]
        fn a_row_whose_key_names_no_run_is_left_out_with_a_warning_and_all_else_is_listed() {
            let night = Night::new();
            night.project("alpha");
            stuck(&night, "alpha", [7], AFTER);
            insert(&night, "o__alpha__soon__1/someone/1", "not json");
            let logged = Logged::default();
            let digest = {
                let _capture = logged.capture();
                night.digest(&[])
            };
            assert_eq!(issues(&digest.wedged_runs), [("alpha", 7, 1)]);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("o__alpha__soon__1/someone/1"),
                "{warnings:?}"
            );
        }
    }
}
