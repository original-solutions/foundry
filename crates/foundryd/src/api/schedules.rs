//! Creates, lists, changes, pauses and removes scheduled tasks, through the acting coordinator as every
//! shared-settings change goes, so a schedule made on one machine shows on every machine. Nothing
//! here fires a schedule; the timing is [`crate::schedule`].
//!
//! - `GET /api/schedules`: `200 {"schedules": [...]}` from this machine's copy of the settings.
//!   Each entry has the schedule's fields and `next`, in milliseconds, or `null` when the
//!   schedule is paused, its project is gone or its zone does not load. Entries are sorted by
//!   name, then id.
//! - `POST /api/schedules` `{project, base, name, model, prompt, when, zone, effort?}`:
//!   `201 {id, next}`. `422` for a project this machine does not hold, a prompt that is blank,
//!   holds a NUL or is too long, a model that is not one word, a base that is not blank once
//!   trimmed and that [`branch_refused`] refuses, a name that is blank or whose [`safe_branch`]
//!   is over [`NAME_AT_MOST`] bytes, a zone the bundled database does not have, an hour over 23
//!   or a minute over 59, and an effort that is not blank and not one of
//!   [`foundry_proto::settings::EFFORTS`]; the message names the field. A name that folds to another schedule's
//!   in the same project is `409`. `base` is trimmed and the name stored is
//!   `safe_branch(name.trim())`. `next` comes from the schedule in this machine's copy when it
//!   has arrived, and otherwise from the request, armed at this machine's clock: on a machine
//!   that is not acting, the stamp can arrive before the copy.
//! - `POST /api/schedules/{id}/change` `{model, prompt, when, effort?}`: `204`. A missing
//!   `effort` keeps the one the acting coordinator holds, `""` clears it, and an effort that is
//!   not one of `EFFORTS` is `422` only when it differs from this machine's stored one.
//! - `POST /api/schedules/{id}/pause` `{"paused": bool}`: `204`.
//! - `POST /api/schedules/{id}/remove`: `204`.
//!
//! A change, pause or remove of an id not in this machine's copy is `404`. Any other edit the
//! coordinator could not make answers as an attention dismissal does, through the shared [`edit_status`]; the
//! coordinator checks the name again as it numbers the edit, so two machines racing still make
//! one schedule.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::away::TrailEvent;
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
use foundry_proto::settings::{Day, Edit, Hour, Minute, Schedule, SharedSettings, When};
use foundry_proto::units::EpochMs;
use serde::{Deserialize, Serialize};

use super::actions::{check_effort, check_limit, read_on_limit};
use super::digest::{blocking, hidden};
use super::{ApiError, Body, check_prompt, edit_status, on_store, parse_id, unprocessable};
use crate::coordinator::{Coordinator, fold};
use crate::digest::shape::SlotEnd;
use crate::digest::{readable, slot_end, unreadable};
use crate::schedule;
use crate::secrets::{Secrets, redact};
use crate::store::factory::StoredScheduleEvent;
use crate::store::{Store, StoreError};
use crate::wall::{SystemWall, WallClock as _};
use crate::workspaces::{branch_refused, safe_branch};

/// The most bytes a schedule's stored name holds. A run's name adds `-YYMMDD-HHMM`, 12 bytes,
/// and a branch is at most 100.
pub const NAME_AT_MOST: usize = 40;

/// What the schedule routes act on: the coordinator that sends each edit and the store whose
/// settings say whether to send it.
struct Schedules {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
}

/// The schedule routes. The caller guards them as it guards the rest of the API.
pub fn router(
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
) -> Router {
    Router::new()
        .route("/api/schedules", get(list).post(create))
        .route("/api/schedules/{id}/pause", post(pause))
        .route("/api/schedules/{id}/change", post(change))
        .route("/api/schedules/{id}/remove", post(remove))
        .route("/api/schedules/{id}/runs", get(runs))
        .with_state(Arc::new(Schedules {
            coordinator,
            store,
            me,
            secrets,
        }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ScheduleRuns {
    pub slots: Vec<ScheduleSlot>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ScheduleSlot {
    pub slot: EpochMs,
    pub end: SlotEnd,
    pub events: Vec<SlotEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub transcript: Option<TranscriptKept>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SlotEvent {
    pub writer: MachineId,
    pub writer_name: String,
    pub at: EpochMs,
    pub event: TrailEvent,
}

#[derive(Clone, Copy, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TranscriptKept {
    Kept,
    Gone,
    Elsewhere,
}

async fn runs(
    State(schedules): State<Arc<Schedules>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let id = id.parse().map(ScheduleId).map_err(|_| {
        ApiError::Rejected(StatusCode::BAD_REQUEST, format!("no schedule {id:?} here"))
    })?;
    let me = schedules.me;
    let (settings, held) = on_store(&schedules.store, move |store| {
        Ok((store.settings()?, trail_of(store, id)?))
    })
    .await?;
    let slots = blocking(move || {
        let slots = held.chunk_by(|a, b| a.body.slot == b.body.slot);
        slots.map(|trail| run_of(&settings, me, trail)).collect()
    })
    .await?;
    hidden(schedules.secrets.clone(), &ScheduleRuns { slots }).await
}

fn trail_of(store: &Store, id: ScheduleId) -> Result<Vec<StoredScheduleEvent>, StoreError> {
    match store.schedule_events(id) {
        Err(error) if unreadable(&error) => {}
        read => return read,
    }
    let mut held = Vec::new();
    for slot in store.slots_of(id)?.into_iter().rev() {
        let what = format_args!("slot {} of schedule {id}", slot.0);
        held.extend(readable(store.slot_events(id, slot), what)?.unwrap_or_default());
    }
    Ok(held)
}

fn run_of(settings: &SharedSettings, me: MachineId, trail: &[StoredScheduleEvent]) -> ScheduleSlot {
    let mut events: Vec<&StoredScheduleEvent> = trail.iter().collect();
    events.sort_by_key(|e| (by_coordinator(&e.body.event), e.owner, e.version));
    ScheduleSlot {
        slot: trail[0].body.slot,
        end: slot_end(trail),
        transcript: transcript(me, trail),
        events: events
            .into_iter()
            .map(|e| SlotEvent {
                writer: e.owner,
                writer_name: settings.machine_name(e.owner),
                at: e.body.at,
                event: shown(&e.body.event),
            })
            .collect(),
    }
}

fn by_coordinator(event: &TrailEvent) -> std::cmp::Reverse<bool> {
    std::cmp::Reverse(matches!(
        event,
        TrailEvent::Fired { .. } | TrailEvent::Placed { .. } | TrailEvent::PlaceFailed { .. }
    ))
}

fn shown(event: &TrailEvent) -> TrailEvent {
    match event {
        TrailEvent::PlaceFailed { reason } => TrailEvent::PlaceFailed {
            reason: redact(reason),
        },
        TrailEvent::State { to, waiting_for } => TrailEvent::State {
            to: *to,
            waiting_for: waiting_for.as_deref().map(redact),
        },
        other => other.clone(),
    }
}

fn transcript(me: MachineId, trail: &[StoredScheduleEvent]) -> Option<TranscriptKept> {
    let named = trail.iter().filter_map(|e| match &e.body.event {
        TrailEvent::FirstPrompt {
            transcript: Some(path),
        } => Some((e.version, e.owner, path)),
        _ => None,
    });
    let (_, writer, path) = named.max()?;
    Some(if writer != me {
        TranscriptKept::Elsewhere
    } else if std::path::Path::new(path).is_file() {
        TranscriptKept::Kept
    } else {
        TranscriptKept::Gone
    })
}

#[derive(Serialize)]
struct Entry {
    #[serde(flatten)]
    schedule: Schedule,
    next: Option<u64>,
}

async fn list(State(schedules): State<Arc<Schedules>>) -> Result<Response, ApiError> {
    let settings = on_store(&schedules.store, |store| store.settings()).await?;
    // The system clock, which the daemon's coordinator reads too: the router takes no clock (#585).
    let now = SystemWall.now();
    let mut all: Vec<&Schedule> = settings.schedules.values().collect();
    all.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
    let entries: Vec<Entry> = all
        .into_iter()
        .map(|s| Entry {
            next: settings
                .projects
                .iter()
                .any(|p| p.id == s.project)
                .then(|| schedule::next(s, now))
                .flatten(),
            schedule: s.clone(),
        })
        .collect();
    Ok(Json(serde_json::json!({ "schedules": entries })).into_response())
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ScheduleAsk"))]
pub(crate) struct Create {
    project: ProjectId,
    #[serde(default)]
    #[cfg_attr(test, ts(optional, as = "Option<String>"))]
    base: String,
    name: String,
    model: String,
    prompt: String,
    when: AskedWhen,
    zone: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    limit_minutes: Option<u32>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    on_limit: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "every", rename_all = "lowercase")]
pub(crate) enum AskedWhen {
    Day { hour: u8, minute: u8 },
    Weekday { hour: u8, minute: u8 },
    Week { day: Day, hour: u8, minute: u8 },
}

async fn create(
    State(schedules): State<Arc<Schedules>>,
    Body(create): Body<Create>,
) -> Result<Response, ApiError> {
    let name = create.name.trim();
    if name.is_empty() {
        return Err(unprocessable("a schedule needs a name".to_owned()));
    }
    let name = safe_branch(name);
    if name.len() > NAME_AT_MOST {
        return Err(unprocessable(format!(
            "a schedule's name is at most {NAME_AT_MOST} bytes once made safe for a branch"
        )));
    }
    task(&create.model, &create.prompt)?;
    let effort = create.effort.filter(|e| !e.is_empty());
    check_effort(effort.as_deref())?;
    let base = create.base.trim();
    if !base.is_empty() && branch_refused(base) {
        return Err(unprocessable(format!(
            "base {base:?} is not a branch name a run can start from"
        )));
    }
    if schedule::zone(&create.zone).is_none() {
        return Err(unprocessable(format!(
            "zone {:?} is not a time zone this build knows",
            create.zone
        )));
    }
    check_limit(create.limit_minutes)?;
    let on_limit = read_on_limit(create.on_limit.as_deref())?;
    let when = checked_when(create.when)?;
    let settings = on_store(&schedules.store, |store| store.settings()).await?;
    if !settings.projects.iter().any(|p| p.id == create.project) {
        return Err(unprocessable(format!(
            "project: no project {} here",
            create.project
        )));
    }
    let folded = fold(&name);
    if let Some(held) = settings
        .schedules
        .values()
        .find(|s| s.project == create.project && fold(&s.name) == folded)
    {
        return Err(conflict(format!(
            "a schedule named {:?} already exists in this project",
            held.name
        )));
    }
    let asked = Schedule {
        id: ScheduleId::random(),
        project: create.project,
        base: (!base.is_empty()).then(|| base.to_owned()),
        name,
        model: create.model,
        prompt: create.prompt,
        when,
        zone: create.zone,
        paused: false,
        armed: EpochMs(SystemWall.now()),
        fired: None,
        effort,
        limit_minutes: create.limit_minutes,
        on_limit,
        limit_stamp: foundry_proto::settings::Stamp::NONE,
    };
    let id = asked.id;
    edit(
        &schedules,
        Edit::CreateSchedule {
            schedule: asked.clone(),
        },
    )
    .await?;
    // The schedule is made, so a failed read is not an error: it falls back as an unarrived
    // copy does.
    let held = on_store(&schedules.store, |store| store.settings())
        .await
        .ok();
    // The copy the coordinator armed, when it has arrived; else the request as it was sent.
    let made = held
        .as_ref()
        .and_then(|h| h.schedules.get(&id))
        .unwrap_or(&asked);
    let next = schedule::next(made, made.armed.0);
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "id": id.to_string(), "next": next })),
    )
        .into_response())
}

#[derive(Deserialize)]
struct Pause {
    paused: bool,
}

async fn pause(
    State(schedules): State<Arc<Schedules>>,
    Path(id): Path<String>,
    Body(pause): Body<Pause>,
) -> Result<Response, ApiError> {
    let id = known(&schedules, &id).await?;
    edit(
        &schedules,
        Edit::PauseSchedule {
            id,
            paused: pause.paused,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ScheduleChange"))]
pub(crate) struct Change {
    model: String,
    prompt: String,
    when: AskedWhen,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    limit_minutes: Option<u32>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    on_limit: Option<String>,
}

async fn change(
    State(schedules): State<Arc<Schedules>>,
    Path(id): Path<String>,
    Body(change): Body<Change>,
) -> Result<Response, ApiError> {
    let id = known(&schedules, &id).await?;
    task(&change.model, &change.prompt)?;
    check_limit(change.limit_minutes)?;
    let on_limit = read_on_limit(change.on_limit.as_deref())?;
    if let Some(asked) = change.effort.as_deref().filter(|asked| !asked.is_empty()) {
        let settings = on_store(&schedules.store, |store| store.settings()).await?;
        let stored = settings
            .schedules
            .get(&id)
            .and_then(|s| s.effort.as_deref());
        if stored != Some(asked) {
            check_effort(Some(asked))?;
        }
    }
    let when = checked_when(change.when)?;
    edit(
        &schedules,
        Edit::ChangeSchedule {
            id,
            model: change.model,
            prompt: change.prompt,
            when,
            effort: change.effort,
            limit_minutes: change.limit_minutes,
            on_limit,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn task(model: &str, prompt: &str) -> Result<(), ApiError> {
    if prompt.trim().is_empty() {
        return Err(unprocessable("a schedule needs a prompt".to_owned()));
    }
    check_prompt(Some(prompt))?;
    one_word("model", model)
}

fn checked_when(asked: AskedWhen) -> Result<When, ApiError> {
    let (hour, minute) = match asked {
        AskedWhen::Day { hour, minute }
        | AskedWhen::Weekday { hour, minute }
        | AskedWhen::Week { hour, minute, .. } => (hour, minute),
    };
    let Some(hour) = Hour::new(hour) else {
        return Err(unprocessable("hour is 0 to 23".to_owned()));
    };
    let Some(minute) = Minute::new(minute) else {
        return Err(unprocessable("minute is 0 to 59".to_owned()));
    };
    Ok(match asked {
        AskedWhen::Day { .. } => When::Day { hour, minute },
        AskedWhen::Weekday { .. } => When::Weekday { hour, minute },
        AskedWhen::Week { day, .. } => When::Week { day, hour, minute },
    })
}

async fn remove(
    State(schedules): State<Arc<Schedules>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = known(&schedules, &id).await?;
    edit(&schedules, Edit::RemoveSchedule { id }).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The schedule `text` names, `404` when this machine's copy does not hold it.
async fn known(schedules: &Schedules, text: &str) -> Result<ScheduleId, ApiError> {
    let id = parse_id(text, "schedule", ScheduleId)?;
    let settings = on_store(&schedules.store, |store| store.settings()).await?;
    if settings.schedules.contains_key(&id) {
        Ok(id)
    } else {
        Err(ApiError::NotFound(format!("no schedule {id} here")))
    }
}

/// Sends `edit` through the coordinator, answering a failure as a dismissal's is answered.
async fn edit(schedules: &Schedules, edit: Edit) -> Result<(), ApiError> {
    match schedules.coordinator.edit(edit).await {
        Ok(_) => Ok(()),
        Err(e) => Err(ApiError::Rejected(edit_status(&e), e.to_string())),
    }
}

fn conflict(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::CONFLICT, message)
}

/// A copy of `api::factory`'s `one_word`, which is private there. A word Claude Code takes as an
/// option's value: not blank, no white space or control character, and not starting with `-`, so
/// it is never read as an option of its own.
fn one_word(what: &str, text: &str) -> Result<(), ApiError> {
    if text.is_empty()
        || text.starts_with('-')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(unprocessable(format!(
            "{what} is one word that does not start with \"-\""
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::settings::{
        Machine, Outcome, Project, Schedule, SharedSettings, Stamp, When,
    };
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::test_secrets::Switch;
    use super::*;
    use crate::coordinator::Coordinator;
    use crate::schedule;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::wall::SystemWall;
    use foundry_proto::hex::Hex;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
        secrets: Arc<Switch>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let secrets = Arc::new(Switch::default());
            let app = router(coordinator.clone(), store.clone(), me, secrets.clone());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                me,
                store,
                peers,
                coordinator,
                secrets,
                addr,
                _server: server,
            }
        }

        async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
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

        async fn get(&self, path: &str) -> (u16, String) {
            self.send("GET", path, None).await
        }

        async fn post(&self, path: &str, body: Option<Value>) -> (u16, String) {
            self.send("POST", path, body).await
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        /// `peer` links, stays linked, and answers every edit sent to it as numbered, as an
        /// acting coordinator would, without this machine's copy changing.
        async fn numbering(&self, peer: MachineId) {
            self.answering(
                peer,
                Outcome::Numbered {
                    stamp: Stamp { seq: 1, by: peer },
                },
            )
            .await;
        }

        async fn answering(&self, peer: MachineId, outcome: Outcome) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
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
                        protocol: PROTOCOL,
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
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::random(),
            name: name.into(),
            repo: "https://github.com/o/foundry.git".into(),
        }
    }

    fn held(project: ProjectId, name: &str, paused: bool) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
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
            paused,
            armed: EpochMs(1),
            fired: None,
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: foundry_proto::settings::Stamp::NONE,
        }
    }

    fn request(project: ProjectId) -> Value {
        json!({
            "project": project,
            "base": " main ",
            "name": "  Nightly deps ",
            "model": "sonnet",
            "prompt": "update the dependencies",
            "when": { "every": "weekday", "hour": 9, "minute": 30 },
            "zone": "Australia/Brisbane",
        })
    }

    fn id_of(body: &str) -> ScheduleId {
        let json: Value = serde_json::from_str(body).unwrap();
        ScheduleId(json["id"].as_str().unwrap().parse().unwrap())
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn create_answers_201_with_the_id_and_the_next_slot_and_stores_the_schedule() {
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |_, s| s.projects = vec![p]).await;
        // The edges the route accepts: a name of the most bytes, and the last minute of the day.
        let mut asked_body = request(id);
        // 41 bytes trimmed, which safe_branch maps to 40: the bound is on the stored name.
        asked_body["name"] = json!(format!("  {}  {}  ", "n".repeat(20), "n".repeat(19)));
        asked_body["when"] = json!({ "every": "weekday", "hour": 23, "minute": 59 });
        let (status, body) = served.post("/api/schedules", Some(asked_body)).await;
        assert_eq!(status, 201, "{body}");
        let stored = served.settings().schedules[&id_of(&body)].clone();
        assert_eq!(
            stored.name,
            format!("{}-{}", "n".repeat(20), "n".repeat(19))
        );
        assert_eq!(stored.base.as_deref(), Some("main"));
        assert_eq!(stored.project, id);
        assert_eq!(stored.prompt, "update the dependencies");
        assert_eq!(stored.model, "sonnet");
        assert_eq!(
            stored.when,
            When::Weekday {
                hour: Hour::new(23).unwrap(),
                minute: Minute::new(59).unwrap()
            }
        );
        assert_eq!(stored.zone, "Australia/Brisbane");
        assert!(!stored.paused);
        let mut asked = held(id, &format!("{}-{}", "n".repeat(20), "n".repeat(19)), false);
        asked.when = When::Weekday {
            hour: Hour::new(23).unwrap(),
            minute: Minute::new(59).unwrap(),
        };
        asked.armed = stored.armed;
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            json["next"].as_u64(),
            schedule::next(&asked, asked.armed.0),
            "{body}"
        );
        assert!(json["next"].as_u64().is_some());
    }

    #[tokio::test]
    async fn a_week_a_day_and_a_blank_base_are_stored_as_asked() {
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |_, s| s.projects = vec![p]).await;
        let mut week = request(id);
        week["name"] = json!("weekly");
        week["base"] = json!("   ");
        week["when"] = json!({ "every": "week", "day": "fri", "hour": 0, "minute": 0 });
        let (status, body) = served.post("/api/schedules", Some(week)).await;
        assert_eq!(status, 201, "{body}");
        let stored = served.settings().schedules[&id_of(&body)].clone();
        assert_eq!(
            stored.when,
            When::Week {
                day: Day::Fri,
                hour: Hour::new(0).unwrap(),
                minute: Minute::new(0).unwrap()
            }
        );
        assert_eq!(stored.base, None);
        let mut day = request(id);
        day["name"] = json!("daily");
        day["when"] = json!({ "every": "day", "hour": 23, "minute": 59 });
        let (status, body) = served.post("/api/schedules", Some(day)).await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(
            served.settings().schedules[&id_of(&body)].when,
            When::Day {
                hour: Hour::new(23).unwrap(),
                minute: Minute::new(59).unwrap()
            }
        );
    }

    #[test]
    fn a_model_that_could_be_read_as_an_option_is_refused() {
        for good in ["sonnet", "claude-opus-5-5"] {
            assert!(one_word("model", good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-x",
            "--dangerously",
            "two words",
            "tab\there",
            "nl\n",
            "a\u{7}b",
        ] {
            assert!(one_word("model", bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn list_answers_every_schedule_with_its_next_sorted_by_name_then_id() {
        let p = project("foundry");
        let gone = ProjectId::random();
        let mut schedules = vec![
            held(p.id, "b", false),
            held(p.id, "a", false),
            held(p.id, "a", true),
            held(gone, "c", false),
        ];
        schedules[1].id = ScheduleId(uuid::Uuid::from_u128(2));
        schedules[2].id = ScheduleId(uuid::Uuid::from_u128(1));
        let all = schedules.clone();
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            for schedule in all {
                s.schedules.insert(schedule.id, schedule);
            }
        })
        .await;
        let before = SystemWall.now();
        let (status, body) = served.get("/api/schedules").await;
        let after = SystemWall.now();
        assert_eq!(status, 200, "{body}");
        let json: Value = serde_json::from_str(&body).unwrap();
        let rows = json["schedules"].as_array().unwrap();
        let order: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r["name"].as_str().unwrap(), r["id"].as_str().unwrap()))
            .collect();
        let (first, second) = (schedules[2].id.to_string(), schedules[1].id.to_string());
        assert_eq!(
            order,
            [
                ("a", first.as_str()),
                ("a", second.as_str()),
                ("b", schedules[0].id.to_string().as_str()),
                ("c", schedules[3].id.to_string().as_str()),
            ]
        );
        assert_eq!(rows[0]["paused"], true);
        assert!(rows[0]["next"].is_null(), "paused: {body}");
        for (row, fixture) in [(&rows[1], &schedules[1]), (&rows[2], &schedules[0])] {
            let next = row["next"].as_u64();
            assert!(
                next >= schedule::next(fixture, before) && next <= schedule::next(fixture, after),
                "{body}"
            );
        }
        assert!(rows[3]["next"].is_null(), "project gone: {body}");
        assert_eq!(rows[3]["project"], gone.to_string());
        assert_eq!(
            rows[1]["when"],
            json!({ "every": "day", "hour": 9, "minute": 0 })
        );
    }

    #[tokio::test]
    async fn pause_and_resume_answer_204_and_an_unknown_id_is_404() {
        let p = project("foundry");
        let mine = held(p.id, "nightly", false);
        let id = mine.id;
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let path = format!("/api/schedules/{id}/pause");
        let (status, body) = served.post(&path, Some(json!({ "paused": true }))).await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().schedules[&id].paused);
        let (status, body) = served.post(&path, Some(json!({ "paused": false }))).await;
        assert_eq!(status, 204, "{body}");
        assert!(!served.settings().schedules[&id].paused);
        let unknown = format!("/api/schedules/{}/pause", ScheduleId::random());
        let (status, _) = served.post(&unknown, Some(json!({ "paused": true }))).await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn remove_answers_204_and_the_schedule_is_gone_and_an_unknown_id_is_404() {
        let p = project("foundry");
        let mine = held(p.id, "nightly", false);
        let id = mine.id;
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let path = format!("/api/schedules/{id}/remove");
        let (status, body) = served.post(&path, None).await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().schedules.is_empty());
        let (status, _) = served.post(&path, None).await;
        assert_eq!(status, 404);
        let (status, _) = served.post("/api/schedules/nonsense/remove", None).await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn a_request_the_schedule_cannot_hold_is_422_naming_the_field() {
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |_, s| s.projects = vec![p]).await;
        let with = |field: &str, value: Value| {
            let mut body = request(id);
            body[field] = value;
            body
        };
        let cases = [
            ("zone", with("zone", json!("Mars/Olympus_Mons"))),
            (
                "hour",
                with("when", json!({ "every": "day", "hour": 24, "minute": 0 })),
            ),
            (
                "minute",
                with("when", json!({ "every": "day", "hour": 9, "minute": 60 })),
            ),
            ("prompt", with("prompt", json!("  \n"))),
            ("prompt", with("prompt", json!("a\0b"))),
            ("model", with("model", json!("two words"))),
            ("base", with("base", json!("--upload-pack=x"))),
            ("base", with("base", json!("a..b"))),
            ("name", with("name", json!("   "))),
            ("name", with("name", json!("n".repeat(41)))),
            ("project", with("project", json!(ProjectId::random()))),
        ];
        for (field, body) in cases {
            let (status, text) = served.post("/api/schedules", Some(body)).await;
            assert_eq!(status, 422, "{field}: {text}");
            assert!(error_of(&text).contains(field), "{field}: {text}");
        }
        assert!(served.settings().schedules.is_empty());
    }

    #[tokio::test]
    async fn a_name_that_folds_to_another_schedules_in_the_project_is_409() {
        let p = project("foundry");
        let other = project("other");
        let (id, other_id) = (p.id, other.id);
        let mine = held(id, "NIGHTLY-DEPS", false);
        let served = Served::new(move |_, s| {
            s.projects = vec![p, other];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(served.settings().schedules.len(), 1);
        // Another project may use the same stem.
        let (status, body) = served.post("/api/schedules", Some(request(other_id))).await;
        assert_eq!(status, 201, "{body}");
    }

    #[tokio::test]
    async fn a_create_the_coordinator_refuses_is_409_with_its_reason_and_stores_nothing() {
        let peer = MachineId::random();
        let p = project("foundry");
        let id = p.id;
        // This machine acts, and the one other machine it lists speaks protocol 8, as its last
        // copy said, so the create is refused.
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![me, peer];
            s.projects = vec![p];
        })
        .await;
        let copy = served.settings();
        served
            .coordinator
            .take_settings(peer, 8, copy)
            .await
            .unwrap();
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        assert_eq!(status, 409, "{body}");
        assert!(error_of(&body).contains("protocol 8"), "{body}");
        assert!(served.settings().schedules.is_empty());
    }

    #[tokio::test]
    async fn a_create_before_its_copy_arrives_takes_next_from_the_request_and_this_clock() {
        let peer = MachineId::random();
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![peer, me];
            s.projects = vec![p];
        })
        .await;
        served.numbering(peer).await;
        let before = SystemWall.now();
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        let after = SystemWall.now();
        assert_eq!(status, 201, "{body}");
        assert!(
            !served.settings().schedules.contains_key(&id_of(&body)),
            "the copy has not arrived"
        );
        let mut asked = held(id, "nightly-deps", false);
        asked.when = When::Weekday {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(30).unwrap(),
        };
        let (low, high) = {
            asked.armed = EpochMs(before);
            let low = schedule::next(&asked, before);
            asked.armed = EpochMs(after);
            (low, schedule::next(&asked, after))
        };
        let json: Value = serde_json::from_str(&body).unwrap();
        let next = json["next"].as_u64();
        assert!(next.is_some() && next >= low && next <= high, "{body}");
    }

    mod change {
        use super::*;

        fn changed() -> Value {
            json!({
                "model": "claude-opus-5-5",
                "prompt": "bump the lockfile",
                "when": { "every": "week", "day": "tue", "hour": 7, "minute": 45 },
            })
        }

        #[tokio::test]
        async fn a_change_answers_204_and_the_list_shows_the_new_task_model_and_time() {
            let p = project("foundry");
            let mut mine = held(p.id, "nightly", true);
            mine.base = Some("release".into());
            mine.fired = Some(EpochMs(5));
            let id = mine.id;
            let before = mine.clone();
            let served = Served::new(move |_, s| {
                s.projects = vec![p];
                s.schedules.insert(mine.id, mine);
            })
            .await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(changed())).await;
            assert_eq!(status, 204, "{body}");
            assert!(body.is_empty(), "{body}");
            let (status, body) = served.get("/api/schedules").await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            let rows = json["schedules"].as_array().unwrap();
            assert_eq!(rows.len(), 1, "{body}");
            let row = &rows[0];
            assert_eq!(row["model"], "claude-opus-5-5");
            assert_eq!(row["prompt"], "bump the lockfile");
            assert_eq!(
                row["when"],
                json!({ "every": "week", "day": "tue", "hour": 7, "minute": 45 })
            );
            assert_eq!(row["id"], id.to_string());
            assert_eq!(row["project"], before.project.to_string());
            assert_eq!(row["name"], "nightly");
            assert_eq!(row["base"], "release");
            assert_eq!(row["zone"], "Australia/Brisbane");
            assert_eq!(row["paused"], true);
            assert_eq!(row["fired"], json!(before.fired));
        }

        #[tokio::test]
        async fn a_change_the_schedule_cannot_hold_is_422_as_a_create_would_answer() {
            let p = project("foundry");
            let mine = held(p.id, "nightly", false);
            let id = mine.id;
            let served = Served::new(move |_, s| {
                s.projects = vec![p];
                s.schedules.insert(mine.id, mine);
            })
            .await;
            let path = format!("/api/schedules/{id}/change");
            let mut blank = changed();
            blank["prompt"] = json!("  \n");
            let (status, text) = served.post(&path, Some(blank)).await;
            assert_eq!(status, 422, "{text}");
            assert_eq!(error_of(&text), "a schedule needs a prompt");
            let with = |field: &str, value: Value| {
                let mut body = changed();
                body[field] = value;
                body
            };
            let cases = [
                ("prompt", with("prompt", json!("a\0b"))),
                ("model", with("model", json!("two words"))),
                ("model", with("model", json!("-x"))),
                (
                    "hour",
                    with("when", json!({ "every": "day", "hour": 24, "minute": 0 })),
                ),
                (
                    "minute",
                    with(
                        "when",
                        json!({ "every": "weekday", "hour": 9, "minute": 60 }),
                    ),
                ),
            ];
            for (field, body) in cases {
                let (status, text) = served.post(&path, Some(body)).await;
                assert_eq!(status, 422, "{field}: {text}");
                assert!(error_of(&text).contains(field), "{field}: {text}");
            }
            let stored = &served.settings().schedules[&id];
            assert_eq!(stored.prompt, "update the dependencies");
            assert_eq!(stored.model, "sonnet");
        }

        #[tokio::test]
        async fn a_change_of_an_unknown_id_is_404() {
            let p = project("foundry");
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let path = format!("/api/schedules/{}/change", ScheduleId::random());
            let (status, body) = served.post(&path, Some(changed())).await;
            assert_eq!(status, 404, "{body}");
            let (status, body) = served
                .post("/api/schedules/nonsense/change", Some(changed()))
                .await;
            assert_eq!(status, 404, "{body}");
        }

        #[tokio::test]
        async fn a_change_the_coordinator_refuses_is_409_and_keeps_the_schedule() {
            let peer = MachineId::random();
            let p = project("foundry");
            let mine = held(p.id, "nightly", false);
            let id = mine.id;
            let served = Served::new(move |me, s| {
                s.machines = vec![Machine {
                    id: peer,
                    name: "trilogy-mac".into(),
                    address: "100.64.0.2".into(),
                    key: Hex::default(),
                }];
                s.priority = vec![peer, me];
                s.projects = vec![p];
                s.schedules.insert(mine.id, mine);
            })
            .await;
            served
                .answering(
                    peer,
                    Outcome::Refused {
                        reason: format!("{peer} holds no schedule with that id"),
                        conflict: true,
                        field: None,
                        runs: Vec::new(),
                    },
                )
                .await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(changed())).await;
            assert_eq!(status, 409, "{body}");
            assert!(
                error_of(&body).contains("holds no schedule with that id"),
                "{body}"
            );
            assert_eq!(
                served.settings().schedules[&id].prompt,
                "update the dependencies"
            );
        }
    }

    mod schedule_effort {
        use super::*;

        fn field_of(body: &str) -> Value {
            let json: Value = serde_json::from_str(body).unwrap();
            json["field"].clone()
        }

        async fn holding(effort: Option<&str>) -> (Served, ScheduleId) {
            let p = project("foundry");
            let mut mine = held(p.id, "nightly", false);
            mine.effort = effort.map(str::to_owned);
            let id = mine.id;
            let served = Served::new(move |_, s| {
                s.projects = vec![p];
                s.schedules.insert(mine.id, mine);
            })
            .await;
            (served, id)
        }

        fn change_to(effort: Option<&str>) -> Value {
            let mut body = json!({
                "model": "sonnet",
                "prompt": "bump the lockfile",
                "when": { "every": "day", "hour": 9, "minute": 0 },
            });
            if let Some(effort) = effort {
                body["effort"] = json!(effort);
            }
            body
        }

        async fn behind(acting: &str, local: &str) -> (Served, Served, ScheduleId) {
            let p = project("foundry");
            let mut theirs = held(p.id, "nightly", false);
            theirs.effort = Some(acting.to_owned());
            let id = theirs.id;
            let mut ours = theirs.clone();
            ours.effort = Some(local.to_owned());
            let acting = Served::new({
                let p = p.clone();
                move |_, s| {
                    s.projects = vec![p];
                    s.schedules.insert(theirs.id, theirs);
                }
            })
            .await;
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut copy = store.settings().unwrap();
            copy.seq += 1;
            copy.projects = vec![p];
            copy.schedules.insert(ours.id, ours);
            store.apply_settings(copy).unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let store = Arc::new(Mutex::new(store));
            let secrets = Arc::new(Switch::default());
            let app = router(
                acting.coordinator.clone(),
                Arc::clone(&store),
                acting.me,
                secrets.clone(),
            );
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let local = Served {
                _data: data,
                me: acting.me,
                store,
                peers: acting.peers.clone(),
                coordinator: acting.coordinator.clone(),
                secrets,
                addr,
                _server: server,
            };
            (acting, local, id)
        }

        #[tokio::test]
        async fn a_change_with_no_effort_on_a_machine_whose_copy_is_behind_keeps_the_acting_coordinators_effort()
         {
            let (acting, behind, id) = behind("max", "high").await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = behind.post(&path, Some(change_to(None))).await;
            assert_eq!(status, 204, "{body}");
            let stored = acting.settings().schedules[&id].clone();
            assert_eq!(stored.prompt, "bump the lockfile");
            assert_eq!(stored.effort.as_deref(), Some("max"));
        }

        #[tokio::test]
        async fn the_machine_whose_copy_is_behind_reads_its_own_copy() {
            let (acting, behind, id) = behind("max", "high").await;
            assert_eq!(
                behind.settings().schedules[&id].effort.as_deref(),
                Some("high")
            );
            assert_eq!(
                acting.settings().schedules[&id].effort.as_deref(),
                Some("max")
            );
        }

        #[tokio::test]
        async fn a_change_with_a_blank_effort_on_a_machine_whose_copy_is_behind_clears_it() {
            let (acting, behind, id) = behind("max", "high").await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = behind.post(&path, Some(change_to(Some("")))).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(acting.settings().schedules[&id].effort, None);
        }

        #[tokio::test]
        async fn a_create_with_an_effort_stores_it_and_one_without_stores_none() {
            let p = project("foundry");
            let id = p.id;
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let mut asked = request(id);
            asked["effort"] = json!("high");
            let (status, body) = served.post("/api/schedules", Some(asked)).await;
            assert_eq!(status, 201, "{body}");
            let stored = served.settings().schedules[&id_of(&body)].clone();
            assert_eq!(stored.effort.as_deref(), Some("high"));

            let mut plain = request(id);
            plain["name"] = json!("plain");
            let (status, body) = served.post("/api/schedules", Some(plain)).await;
            assert_eq!(status, 201, "{body}");
            assert_eq!(served.settings().schedules[&id_of(&body)].effort, None);
        }

        #[tokio::test]
        async fn a_create_with_an_unknown_effort_is_422_naming_the_field_and_stores_nothing() {
            let p = project("foundry");
            let id = p.id;
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let mut asked = request(id);
            asked["effort"] = json!("hihg");
            let (status, body) = served.post("/api/schedules", Some(asked)).await;
            assert_eq!(status, 422, "{body}");
            assert_eq!(field_of(&body), "effort", "{body}");
            assert!(served.settings().schedules.is_empty());
        }

        #[tokio::test]
        async fn a_change_without_an_effort_keeps_the_stored_one() {
            let (served, id) = holding(Some("high")).await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(change_to(None))).await;
            assert_eq!(status, 204, "{body}");
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.prompt, "bump the lockfile");
            assert_eq!(stored.effort.as_deref(), Some("high"));
        }

        #[tokio::test]
        async fn a_change_with_a_blank_effort_clears_it() {
            let (served, id) = holding(Some("high")).await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(change_to(Some("")))).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(served.settings().schedules[&id].effort, None);
        }

        #[tokio::test]
        async fn a_change_to_each_known_effort_sets_it() {
            let (served, id) = holding(None).await;
            let path = format!("/api/schedules/{id}/change");
            for effort in foundry_proto::settings::EFFORTS {
                let (status, body) = served.post(&path, Some(change_to(Some(effort)))).await;
                assert_eq!(status, 204, "{effort}: {body}");
                assert_eq!(
                    served.settings().schedules[&id].effort.as_deref(),
                    Some(effort)
                );
            }
        }

        #[tokio::test]
        async fn a_change_to_an_unknown_effort_is_422_naming_the_field_and_keeps_the_stored_one() {
            let (served, id) = holding(Some("low")).await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(change_to(Some("hihg")))).await;
            assert_eq!(status, 422, "{body}");
            assert_eq!(field_of(&body), "effort", "{body}");
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.effort.as_deref(), Some("low"));
            assert_eq!(stored.prompt, "update the dependencies");
        }

        #[tokio::test]
        async fn a_stored_legacy_effort_blocks_no_change_that_leaves_it_alone() {
            let (served, id) = holding(Some("hihg")).await;
            let path = format!("/api/schedules/{id}/change");
            let (status, body) = served.post(&path, Some(change_to(None))).await;
            assert_eq!(status, 204, "{body}");
            let (status, body) = served.post(&path, Some(change_to(Some("hihg")))).await;
            assert_eq!(status, 204, "{body}");
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.effort.as_deref(), Some("hihg"));
            assert_eq!(stored.prompt, "bump the lockfile");
        }
    }

    mod scheduled {
        use foundry_proto::settings::OnLimit;

        use super::*;

        fn field_of(body: &str) -> Value {
            let json: Value = serde_json::from_str(body).unwrap();
            json["field"].clone()
        }

        async fn holding(
            limit_minutes: Option<u32>,
            on_limit: Option<OnLimit>,
        ) -> (Served, ScheduleId) {
            let p = project("foundry");
            let mut mine = held(p.id, "nightly", false);
            mine.limit_minutes = limit_minutes;
            mine.on_limit = on_limit;
            let id = mine.id;
            let served = Served::new(move |_, s| {
                s.projects = vec![p];
                s.schedules.insert(mine.id, mine);
            })
            .await;
            (served, id)
        }

        fn change_with(limit_minutes: Option<Value>, on_limit: Option<Value>) -> Value {
            let mut body = json!({
                "model": "sonnet",
                "prompt": "bump the lockfile",
                "when": { "every": "day", "hour": 9, "minute": 0 },
            });
            if let Some(limit_minutes) = limit_minutes {
                body["limit_minutes"] = limit_minutes;
            }
            if let Some(on_limit) = on_limit {
                body["on_limit"] = on_limit;
            }
            body
        }

        #[tokio::test]
        async fn a_create_with_a_limit_and_an_action_stores_both() {
            let p = project("foundry");
            let id = p.id;
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let mut body = request(id);
            body["limit_minutes"] = json!(45);
            body["on_limit"] = json!("notify");
            let (status, text) = served.post("/api/schedules", Some(body)).await;
            assert_eq!(status, 201, "{text}");
            let stored = served.settings().schedules[&id_of(&text)].clone();
            assert_eq!(stored.limit_minutes, Some(45));
            assert_eq!(stored.on_limit, Some(OnLimit::Notify));
        }

        #[tokio::test]
        async fn a_create_with_neither_stores_none_and_reads_120_minutes_and_stop() {
            let p = project("foundry");
            let id = p.id;
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let (status, text) = served.post("/api/schedules", Some(request(id))).await;
            assert_eq!(status, 201, "{text}");
            let stored = served.settings().schedules[&id_of(&text)].clone();
            assert_eq!((stored.limit_minutes, stored.on_limit), (None, None));
            assert_eq!(stored.limit_minutes(), 120);
            assert_eq!(stored.on_limit(), OnLimit::Stop);
        }

        #[tokio::test]
        async fn a_create_with_a_limit_or_an_action_it_cannot_hold_is_422_naming_the_field() {
            let p = project("foundry");
            let id = p.id;
            let served = Served::new(move |_, s| s.projects = vec![p]).await;
            let cases = [
                ("limit_minutes", "limit_minutes", json!(0)),
                ("limit_minutes", "limit_minutes", json!(1441)),
                ("on_limit", "on_limit", json!("bogus")),
                ("on_limit", "on_limit", json!("Stop")),
            ];
            for (key, field, value) in cases {
                let mut body = request(id);
                body[key] = value.clone();
                let (status, text) = served.post("/api/schedules", Some(body)).await;
                assert_eq!(status, 422, "{value}: {text}");
                assert_eq!(field_of(&text), field, "{value}: {text}");
                if field == "limit_minutes" {
                    assert_eq!(error_of(&text), "a schedule's limit is 1 to 1440 minutes");
                }
            }
            assert!(served.settings().schedules.is_empty());
            for minutes in [1, 1440] {
                let mut body = request(id);
                body["name"] = json!(format!("edge {minutes}"));
                body["limit_minutes"] = json!(minutes);
                body["on_limit"] = json!("stop");
                let (status, text) = served.post("/api/schedules", Some(body)).await;
                assert_eq!(status, 201, "{minutes}: {text}");
                let stored = served.settings().schedules[&id_of(&text)].clone();
                assert_eq!(stored.limit_minutes, Some(minutes));
                assert_eq!(stored.on_limit, Some(OnLimit::Stop));
            }
        }

        #[tokio::test]
        async fn a_change_passes_the_limit_and_the_action() {
            let (served, id) = holding(None, None).await;
            let path = format!("/api/schedules/{id}/change");
            let body = change_with(Some(json!(30)), Some(json!("notify")));
            let (status, text) = served.post(&path, Some(body)).await;
            assert_eq!(status, 204, "{text}");
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.limit_minutes, Some(30));
            assert_eq!(stored.on_limit, Some(OnLimit::Notify));
            assert_eq!(stored.prompt, "bump the lockfile");
        }

        #[tokio::test]
        async fn a_change_with_neither_keeps_the_stored_ones() {
            let (served, id) = holding(Some(90), Some(OnLimit::Notify)).await;
            let path = format!("/api/schedules/{id}/change");
            let (status, text) = served.post(&path, Some(change_with(None, None))).await;
            assert_eq!(status, 204, "{text}");
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.prompt, "bump the lockfile");
            assert_eq!(stored.limit_minutes, Some(90));
            assert_eq!(stored.on_limit, Some(OnLimit::Notify));
        }

        #[tokio::test]
        async fn a_change_with_a_limit_or_an_action_it_cannot_hold_is_422_and_keeps_the_stored_ones()
         {
            let (served, id) = holding(Some(90), Some(OnLimit::Notify)).await;
            let path = format!("/api/schedules/{id}/change");
            let cases = [
                ("limit_minutes", change_with(Some(json!(0)), None)),
                (
                    "limit_minutes",
                    change_with(Some(json!(1441)), Some(json!("stop"))),
                ),
                ("on_limit", change_with(None, Some(json!("bogus")))),
            ];
            for (field, body) in cases {
                let (status, text) = served.post(&path, Some(body)).await;
                assert_eq!(status, 422, "{field}: {text}");
                assert_eq!(field_of(&text), field, "{field}: {text}");
            }
            let stored = served.settings().schedules[&id].clone();
            assert_eq!(stored.prompt, "update the dependencies");
            assert_eq!(stored.limit_minutes, Some(90));
            assert_eq!(stored.on_limit, Some(OnLimit::Notify));
        }
    }

    mod runs {
        use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
        use foundry_proto::factory::{FactoryBody, FactoryRecord};
        use foundry_proto::ids::{SessionId, WorkspaceId};
        use foundry_proto::settings::OnLimit;

        use super::*;
        use crate::test_log::Logged;

        fn put(
            served: &Served,
            owner: MachineId,
            version: u64,
            (schedule, slot, at): (ScheduleId, u64, u64),
            event: TrailEvent,
        ) {
            let record = FactoryRecord {
                owner,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot: EpochMs(slot),
                    at: EpochMs(at),
                    event,
                }),
            };
            let mut store = served.store.lock().unwrap();
            store.apply_factory(&record, owner).unwrap();
        }

        fn fired() -> TrailEvent {
            TrailEvent::Fired {
                name: "nightly".into(),
            }
        }

        fn machine(last: u8) -> MachineId {
            let id = format!("00000000-0000-4000-8000-00000000000{last}");
            serde_json::from_value(json!(id)).unwrap()
        }

        async fn slots(served: &Served, id: ScheduleId) -> Value {
            let (status, body) = served.get(&format!("/api/schedules/{id}/runs")).await;
            assert_eq!(status, 200, "{body}");
            serde_json::from_str(&body).unwrap()
        }

        fn events(slot: &Value) -> Vec<&str> {
            let held = slot["events"].as_array().unwrap().iter();
            held.map(|e| e["event"]["event"].as_str().unwrap())
                .collect()
        }

        #[tokio::test]
        async fn a_schedule_with_no_records_answers_no_slots() {
            let served = Served::new(|_, _| {}).await;
            let answered = slots(&served, ScheduleId::random()).await;
            assert_eq!(answered, json!({ "slots": [] }));
        }

        #[tokio::test]
        async fn an_id_that_is_not_an_id_is_400() {
            let served = Served::new(|_, _| {}).await;
            let (status, body) = served.get("/api/schedules/nonsense/runs").await;
            assert_eq!(status, 400, "{body}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body, json!({ "error": "no schedule \"nonsense\" here" }));
        }

        #[tokio::test]
        async fn a_removed_schedules_slots_are_newest_first_with_the_coordinators_events_first() {
            let studio = machine(1);
            let served = Served::new(|_, s| {
                s.machines.push(Machine {
                    id: studio,
                    name: "studio".into(),
                    address: "100.64.0.1:7433".into(),
                    key: Hex::default(),
                });
            })
            .await;
            let unnamed = machine(2);
            let id = ScheduleId::random();
            let started = TrailEvent::Started {
                session: SessionId::random(),
                limit_minutes: 60,
                on_limit: OnLimit::Stop,
            };
            let working = TrailEvent::State {
                to: TrailState::Working,
                waiting_for: None,
            };
            put(&served, studio, 7, (id, 100, 5), working);
            put(&served, studio, 3, (id, 100, 900), started);
            put(&served, unnamed, 1, (id, 100, 9), TrailEvent::Archived);
            let placed = TrailEvent::Placed {
                machine: studio,
                workspace: WorkspaceId::random(),
            };
            put(&served, unnamed, 5, (id, 100, 2), placed);
            put(&served, unnamed, 4, (id, 100, 3), fired());
            put(&served, unnamed, 8, (id, 300, 1), fired());
            let failed = TrailEvent::PlaceFailed {
                reason: "no machine had room".into(),
            };
            put(&served, unnamed, 9, (id, 300, 1), failed);
            put(&served, unnamed, 6, (id, 200, 999), fired());
            put(
                &served,
                unnamed,
                10,
                (ScheduleId::random(), 400, 1),
                fired(),
            );

            let answered = slots(&served, id).await;
            let held = answered["slots"].as_array().unwrap();
            let order: Vec<u64> = held.iter().map(|s| s["slot"].as_u64().unwrap()).collect();
            assert_eq!(order, [300, 200, 100]);
            assert_eq!(events(&held[0]), ["fired", "place_failed"]);
            assert_eq!(
                events(&held[2]),
                ["fired", "placed", "started", "state", "archived"]
            );
            let last = &held[2]["events"];
            assert_eq!(last[0]["at"], 3);
            assert_eq!(last[0]["writer"], json!(unnamed));
            assert_eq!(last[0]["writer_name"], unnamed.to_string());
            assert_eq!(last[2]["writer"], json!(studio));
            assert_eq!(last[2]["writer_name"], "studio");
            assert!(held[2].get("transcript").is_none(), "{answered}");
        }

        #[tokio::test]
        async fn a_row_that_cannot_be_read_costs_only_its_own_slot_with_a_warning() {
            use rusqlite::types::Value as Cell;
            let logged = Logged::everywhere();
            for (column, cell) in [
                ("record", Cell::Text("{}".into())),
                ("record", Cell::Text("not json hunter2".into())),
                ("record", Cell::Blob(b"hunter2".to_vec())),
                ("owner", Cell::Text("hunter2".into())),
            ] {
                let told = format!("{column} {cell:?}");
                let served = Served::new(|_, _| {}).await;
                let id = ScheduleId::random();
                let other = ScheduleId::random();
                for (version, slot) in [(1, 100), (2, 200), (3, 300)] {
                    put(&served, served.me, version, (id, slot, 1), fired());
                }
                put(&served, machine(1), 1, (id, 200, 2), TrailEvent::Archived);
                put(&served, machine(1), 2, (id, 300, 2), TrailEvent::Archived);
                put(&served, served.me, 4, (other, 200, 1), fired());
                let whole = slots(&served, id).await;
                let db = rusqlite::Connection::open(served._data.path().join("foundry.db"));
                let changed = db.unwrap().execute(
                    &format!(
                        "UPDATE factory_records SET {column} = ?1
                         WHERE id LIKE ?2 AND version = 2 AND owner = ?3"
                    ),
                    (cell, format!("{id}/200/%"), served.me.to_string()),
                );
                assert_eq!(changed.unwrap(), 1);

                let answered = slots(&served, id).await;
                assert_eq!(whole["slots"].as_array().unwrap().len(), 3);
                let left = json!([whole["slots"][0], whole["slots"][2]]);
                assert_eq!(answered["slots"], left, "{told}");
                let mut warnings = logged.warnings();
                warnings.retain(|line| line.contains(&id.to_string()));
                assert_eq!(warnings.len(), 1, "{told} {warnings:?}");
                assert!(warnings[0].contains(&format!("slot 200 of schedule {id}")));
                assert!(!warnings[0].contains("hunter2"), "{warnings:?}");
                assert_eq!(
                    slots(&served, other).await["slots"]
                        .as_array()
                        .unwrap()
                        .len(),
                    1
                );
            }
        }

        #[tokio::test]
        async fn a_known_secret_is_hidden_and_an_unreadable_secret_store_is_503() {
            const HELD: &str = "correct-horse-battery";
            let served = Served::new(|_, _| {}).await;
            served.secrets.set("github:softfac-bot", HELD).unwrap();
            let id = ScheduleId::random();
            let failed = TrailEvent::PlaceFailed {
                reason: format!("the clone with {HELD} was refused"),
            };
            put(&served, served.me, 1, (id, 5, 1), failed);
            let answered = slots(&served, id).await;
            assert_eq!(
                answered["slots"][0]["events"][0]["event"]["reason"],
                "the clone with *** was refused"
            );
            assert_eq!(answered["slots"][0]["slot"], 5);
            assert!(!answered.to_string().contains(HELD), "{answered}");
            served.secrets.readable(false);
            let (status, body) = served.get(&format!("/api/schedules/{id}/runs")).await;
            assert_eq!(status, 503, "{body}");
            assert!(!body.contains("was refused"), "{body}");
        }

        #[tokio::test]
        async fn a_transcript_is_kept_gone_or_elsewhere_and_its_contents_are_never_sent() {
            let served = Served::new(|_, _| {}).await;
            let (me, other) = (served.me, MachineId::random());
            let folder = tempfile::tempdir().unwrap();
            let kept = folder.path().join("kept.jsonl");
            std::fs::write(&kept, "what the session said").unwrap();
            let kept = kept.to_str().unwrap().to_owned();
            let gone = folder.path().join("gone.jsonl");
            let gone = gone.to_str().unwrap().to_owned();
            let id = ScheduleId::random();
            let mut version = 0;
            for (slot, owner, path) in [
                (5, me, Some(kept.clone())),
                (4, me, Some(gone.clone())),
                (3, other, Some(kept.clone())),
                (2, other, Some(gone)),
                (1, me, None),
                (0, me, Some(folder.path().to_str().unwrap().to_owned())),
            ] {
                version += 1;
                let event = TrailEvent::FirstPrompt { transcript: path };
                put(&served, owner, version, (id, slot, 1), event);
            }
            let (_, body) = served.get(&format!("/api/schedules/{id}/runs")).await;
            assert!(!body.contains("what the session said"), "{body}");
            let answered: Value = serde_json::from_str(&body).unwrap();
            let held = answered["slots"].as_array().unwrap();
            let said: Vec<Option<&str>> = held.iter().map(|s| s["transcript"].as_str()).collect();
            assert_eq!(
                said,
                [
                    Some("kept"),
                    Some("gone"),
                    Some("elsewhere"),
                    Some("elsewhere"),
                    None,
                    Some("gone"),
                ]
            );
        }

        #[tokio::test]
        async fn a_password_in_a_url_is_never_in_a_trail() {
            let served = Served::new(|_, _| {}).await;
            let id = ScheduleId::random();
            let told = "fetch https://bot:hunter2@example.com/r failed";
            let failed = TrailEvent::PlaceFailed {
                reason: told.into(),
            };
            put(&served, served.me, 1, (id, 1, 1), failed);
            let asks = TrailEvent::State {
                to: TrailState::WaitingForYou,
                waiting_for: Some(told.into()),
            };
            put(&served, served.me, 2, (id, 1, 1), asks);
            let shown = slots(&served, id).await.to_string();
            assert!(shown.contains("example.com"), "{shown}");
            assert!(!shown.contains("hunter2"), "{shown}");
        }

        mod away {
            use super::*;

            #[tokio::test]
            async fn each_slot_says_how_its_run_ended() {
                let served = Served::new(|_, _| {}).await;
                let (id, writer) = (ScheduleId::random(), machine(1));
                let placed = || TrailEvent::Placed {
                    machine: writer,
                    workspace: WorkspaceId::random(),
                };
                let failed = || TrailEvent::PlaceFailed {
                    reason: "no machine had room".into(),
                };
                let ended = || TrailEvent::Ended { code: Some(0) };
                let trails = [
                    (vec![fired()], "not_started"),
                    (vec![fired(), failed()], "place_failed"),
                    (vec![fired(), placed()], "running"),
                    (vec![fired(), placed(), ended()], "ended"),
                    (
                        vec![fired(), placed(), ended(), TrailEvent::Archived],
                        "archived",
                    ),
                ];
                let mut version = 0;
                for (slot, (trail, _)) in (1..).zip(&trails) {
                    for event in trail {
                        version += 1;
                        put(&served, writer, version, (id, slot, slot), event.clone());
                    }
                }

                let answered = slots(&served, id).await;
                let held = answered["slots"].as_array().unwrap().iter().rev();
                let ends: Vec<&str> = held.filter_map(|slot| slot["end"].as_str()).collect();
                assert_eq!(ends, trails.map(|(_, end)| end));
            }
        }
    }
}
