//! The Factory view's routes ([`view_router`]) are the UI's, on every machine, and each answer
//! is drawn from this machine's store, so it is the same wherever it is asked:
//!
//! - `GET /api/factory`: `{settings, projects: [{id, name, factory, writer, status}]}`, the
//!   fleet's factory settings (their defaults while unset), and for each project its factory
//!   setting (off while unset) and the status believed of it ([`status::believed`]) with the
//!   machine that wrote it, `null` when none is believed.
//! - `GET /api/factory/runs/{id}`: `{run, events}`, the run's events in order, by lease
//!   generation then the writer's factory version. A run with none is `404`.
//! - `POST /api/factory/runs/{id}/stop`: asks the lease holder to stop a building run. A machine
//!   whose [`Leases`] holds the run's project under a lease it still holds
//!   ([`Leased::holding`]) records it with [`stop::request`] at that lease's generation, `200
//!   {stopped, already, message}`, and the run goes stuck on the holder's next pass; a run that
//!   is not building is `409` with the runner's words, and one with no ledger `404`. Any other
//!   machine carries it to the machine whose believed status holds the lease, and answers as it
//!   answers. A stop carried here that finds no lease held, or asked where no holder is
//!   believed, is `409` with the reason, and nothing is written.
//! - `POST /api/factory/settings` with every field of the fleet's factory settings: sent
//!   through the coordinator as every shared setting is, `200 {settings}`. `project_defaults`, `pool` and `codex` left out keep the held ones. Any other field left out or
//!   one it does not have, a value out of range (`poll_seconds` from 10 to 60), or one Claude
//!   Code would not take as one word (`model`, `effort`), is `422`.
//! - `POST /api/projects/{id}/factory` `{on, paused, logins, priority, director, machines, merge_queue, release_manager, model, effort, follows}`: the factory
//!   setting, sent through the coordinator, `200 {factory}`. `priority` is `high`, `normal` or `low`, and any other value is `422`. It, `model` and `effort` keep the stored one when left out or `null`; an empty `model` or `effort` follows the fleet's, and a refusal can name either in `field`.
//!   `follows` is any of `{login, on, priority}`: true follows the fleet's default, false keeps the project's own, and a flag left out is kept unless the edit changes that value, which turns it off. `logins`
//!   is the logins in order (duplicates, compared without case, drop all but the first; `login`,
//!   one login, is still read from older clients, and sending both is `422`); it may be left out,
//!   `null` or empty, which names none. A project that follows the default login and is turned off keeps it when `logins` is left out or `null`; an empty list clears it and stops following. Turning a project on is `422` unless
//!   its repo URL starts `https://github.com/` and names a repo: SSH and other hosts are out of
//!   scope. A login is letters, digits, `-` and `_`. Turning a project on with no login named takes the
//!   default login it follows (`docs/specs/project-defaults.md`), or else the acting coordinator's own (`foundryd github default`), and is `422`
//!   when neither names one, `503` when its secret store cannot be read. Only that machine's secret
//!   store holds it, so such a request is carried there and decided there, against its copy as the
//!   request reads it; one carried to a machine that no longer acts is `503`, never carried on. A
//!   project that is on acts as its login, so an edit that keeps it on and names none is `422` unless it sends `follows.login` true while the default login is not blank, and
//!   changes nothing: a turn-on sent again after its answer was lost gets that `422` when the first
//!   was made, which `GET /api/factory` then shows. A turn-on that took the coordinator's own default login answers
//!   it as `default_login`, hidden like any other string while the store reads and given in the clear
//!   only when the answer is `unreadable`; an edit that named logins answers none.
//!   A refusal's answer is `{error, field}`, `field` the key of the field it names: `logins` for
//!   `login` and `logins` sent together, a login that is not one (`secrets::LOGIN_RULE`), a project that is on with none
//!   named, and a turn-on with no default login to take; `on` for a turn-on of a repo
//!   that is not on GitHub over HTTPS, and for the coordinator's `409` of the factory turned off while a host run has not ended;
//!   its `409` of an edit that keeps the project on beside the host switch with logins not `host:vims.login` alone names `logins`. A body of another shape, a project not held and a `503` name none. Any other edit goes through
//!   [`Coordinator::edit`], which sends it to whichever machine acts.
//!
//!   These rules are checked when the request is read, not when the edit is numbered, which
//!   [`Coordinator::edit`] may do a little later, once the coordinator has caught up: an edit
//!   numbered in between, such as a turn-on naming a login, is not seen. Checking them as the
//!   edit is numbered is the coordinator's to do.
//!
//! - `POST /api/factory/hosts/vims` `{login, vcpu_limit}` and an optional `relay`: the
//!   fleet's `host:vims` setting, sent through the coordinator, `200 {settings}` with the
//!   settings as written, `{kind: "vims", login, vcpu_limit}`. A field left out or one
//!   it does not have, a login that is not one (`login` is [`secrets::LOGIN_RULE`]; a blank one is
//!   stored as no login) or a `vcpu_limit` under 1 is `422`. A refusal's answer, `422` or the `409`
//!   of a rule the coordinator holds, is `{error, field}`, `field` the key of the field it names
//!   (`login`, `vcpu_limit`, `relay`) when it names one; a body of another shape names none.
//! - `POST /api/projects/{id}/host` `{kind, on, paused, template, gate_template}` and an
//!   optional `login`: the project's host setting for the host `kind` (`vims`; any other is
//!   `422`), `200 {host}` with the setting as the coordinator wrote it, login included. The
//!   coordinator writes the login, so the request is carried to the acting coordinator and
//!   made there, as a turn-on of `POST /api/projects/{id}/factory` with no login is; one carried
//!   to a machine that no longer acts is `503`, never carried on. The templates are
//!   trimmed. A field left out or one it does not have is `422`, a
//!   project not held is `404`, and an edit that breaks a project rule (a blank template while
//!   on, a repo not on GitHub, logins not `host:vims.login` alone, and so on) is `409`
//!   with that rule's reason in the coordinator's words. A refusal's answer, that `409` or the
//!   `422` of a kind not known, is `{error, field}`, `field` the key of the field it names
//!   (`kind`, `on`, `paused`, `template`, `gate_template`, `login`, `factory`) when it
//!   names one, also when carried; a turn-on refused for fleet runs not ended, which only a coordinator
//!   below `OVERFLOW_SINCE` makes, adds `runs`, each `{run, step}` in issue order; no other does.
//!
//! All the edits above are values sent whole, as P1's edits are, so an edit never merges a field with a
//! copy that may be older: the last one numbered wins, as with any shared setting.
//!
//! Every answer is `503` when the secret store cannot be read, since its strings must have the
//! known secrets hidden. A write is refused so before it is made; one made before the store
//! stopped being readable is still `200`, with every string of it given as unreadable. The
//! answer to every write (the run stop, the fleet's settings, a project's factory, `host:vims`
//! and a project's host) carries `unreadable`, a boolean: `true` when its strings were given as
//! unreadable, `false` when they were hidden as the store read them.
//!
//! Every string these answers hold is passed through [`secrets::hide_known`] first, so a token
//! a writer left unhidden in a status or a run event is not shown.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundry_proto::factory::{
    AgentModel, CouncilSettleRecord, FactorySettings, FactoryStatus, HostKind, HostOptions,
    HostSettings, MergeQueue, POLL_SECONDS_MAX, POLL_SECONDS_MIN, PoolMode, Priority,
    ProjectFactory, ProjectHost, RunId, VimsOptions, VimsSettings,
};
use foundry_proto::factory::{Follows, GivenAnswer, ProjectDefaults, ResumeAsker, RunEvent};
use foundry_proto::ids::{MachineId, ProjectId, SessionId};
use foundry_proto::messages::{COUNCIL_SETTLE_SINCE, MERGE_QUEUE_SINCE};
use foundry_proto::settings::{
    EFFORTS, Edit, KeptFactory, SettingKey, SharedSettings, Stamp, StampKey, is_effort,
};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::actions::conflict;
use super::carry;
use super::hidden::{self, all_unreadable};
use super::{
    ApiError, blocking, edit_status, no_route, on_store, parse_id, unprocessable,
    unprocessable_field, unread_body,
};
use crate::coordinator::{Coordinator, CoordinatorError, fill_unnamed};
use crate::factory::config::{self, DirectorRefusal, director_refusal};
use crate::factory::council;
use crate::factory::github::write::create_label_if_missing;
use crate::factory::github::{FactoryIdentity, Hiding, PullSummary, Tracker, TrackerError};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::steps::CouncilKind;
use crate::factory::lifecycle::State as LifecycleState;
use crate::factory::messages::BODY_LIMIT;
use crate::factory::pass::{BOARD_LABELS, POSTPONED, PRIORITY_HIGH};
use crate::factory::queue::entry;
use crate::factory::queue_records::{self, QueueError, QueueRecords};
use crate::factory::runs::answering;
use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
use crate::factory::runs::merging;
use crate::factory::runs::progress::{Seen, read_progress};
use crate::factory::runs::resumed::{self, Asking, NotAsked};
use crate::factory::runs::stop::{self, StopAnswer};
use crate::factory::runs::{RunError, council_stopped};
use crate::factory::vims::admission::{self, Asker, ROOM_PATH, RoomAsk};
use crate::factory::vims::relay::Relay;
use crate::factory::vims::relay::keyboard::{self, TakeOver};
use crate::factory::vims::rules;
use crate::factory::worker::{CouncilFindingHeld, CouncilFindingState, Guard, LeaseLost};
use crate::factory::{ActingCoordinator, Leased, Leases, UnmetToBeOn, github_repo, status};
use crate::git_auth::GITHUB_WEB;
use crate::lock::lock;
use crate::secrets::{self, Secrets, redact};
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::{Answer, CARRIED, CallError};

mod worker;

#[cfg(test)]
#[cfg(not(macos_check))]
pub(super) use worker::review_session;
pub(super) use worker::{Sent, start_refused};
pub use worker::{call, reach, router};

/// `body` as the JSON a route takes: `422` when it is JSON of another shape, `400` when it is
/// no JSON.
fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| unread_body("this route", &e))
}

/// [`read`] for a route whose answer must not quote the body: serde's text may hold a string
/// sent in a field of another type or an unknown key, which may be a token pasted in its place.
/// The status is [`read`]'s; the sentence is fixed and names the `fields` the route takes.
pub(super) fn read_fields<T: DeserializeOwned>(body: &Bytes, fields: &str) -> Result<T, ApiError> {
    read(body).map_err(|error| match error {
        ApiError::Rejected(status, _) => ApiError::Rejected(
            status,
            format!("the body must be exactly a JSON object of {fields}, each of the type it has"),
        ),
        other => other,
    })
}

fn from_peer(headers: &HeaderMap) -> bool {
    let from_browser = headers.contains_key(header::ORIGIN)
        || headers
            .keys()
            .any(|name| name.as_str().starts_with("sec-fetch-"));
    headers.contains_key(CARRIED) && !from_browser
}

struct CarriedRoom {
    peers: Peers,
    coordinator: Arc<dyn ActingCoordinator>,
    runtime: tokio::runtime::Handle,
}

impl admission::Carry for CarriedRoom {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
        self.runtime
            .block_on(ask_room(&self.peers, &*self.coordinator, body))
    }
}

pub fn room_asker(
    peers: Peers,
    coordinator: Arc<dyn ActingCoordinator>,
    runtime: tokio::runtime::Handle,
) -> Asker {
    Asker::new(Arc::new(CarriedRoom {
        peers,
        coordinator,
        runtime,
    }))
}

async fn ask_room(
    peers: &Peers,
    coordinator: &dyn ActingCoordinator,
    body: &[u8],
) -> Result<Answer, CallError> {
    let acting = coordinator.acting().await.map_err(|error| {
        CallError::Refused(format!(
            "the acting coordinator could not be read: {}",
            redact(&error.to_string())
        ))
    })?;
    if acting != peers.me() {
        return peers
            .call(acting, ROOM_PATH, Some("application/json"), body)
            .await;
    }
    let answered = room_reply(coordinator, peers.me(), body)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    let status = answered.status().as_u16();
    let body = axum::body::to_bytes(answered.into_body(), usize::MAX)
        .await
        .map_err(|error| CallError::Refused(format!("the room reply was not read: {error}")))?;
    Ok(Answer { status, body })
}

async fn room_reply(
    coordinator: &dyn ActingCoordinator,
    me: MachineId,
    body: &[u8],
) -> Result<Response, ApiError> {
    if coordinator.acting().await? != me {
        return Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            "this machine no longer acts as coordinator, so it grants no room on Vims; ask again"
                .to_owned(),
        ));
    }
    let ask: RoomAsk = read_fields(&Bytes::copy_from_slice(body), "key, kind and vcpu")?;
    Ok(Json(coordinator.room_now(ask).await?).into_response())
}

async fn room(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !from_peer(&headers) {
        return Ok(no_route().await);
    }
    room_reply(&*view.coordinator, view.peers.me(), &body).await
}

fn body_fits(body: Option<&str>) -> Result<(), ApiError> {
    if body.is_some_and(|body| body.len() > BODY_LIMIT || body.contains('\0')) {
        return Err(unprocessable(format!(
            "a message's body is at most {BODY_LIMIT} bytes, with no NUL"
        )));
    }
    Ok(())
}

/// A word Claude Code takes as an option's value: not blank, no white space or control
/// character, and not starting with `-`, so it is never read as an option of its own.
pub(super) fn one_word(what: &str, text: &str) -> Result<(), ApiError> {
    if text.is_empty()
        || text.starts_with('-')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(unprocessable(one_word_rule(what)));
    }
    Ok(())
}

pub(super) fn one_word_rule(what: &str) -> String {
    format!("{what} is one word that does not start with \"-\"")
}

/// What the Factory view's routes act on: this machine's store and peers, the coordinator that
/// sends each settings edit, the secret store that holds the default login and the secrets to
/// hide, and the leases of the projects this machine runs.
#[derive(Clone)]
pub struct View {
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
    pub coordinator: Arc<Coordinator>,
    pub secrets: Arc<dyn Secrets>,
    pub leases: Arc<Leases>,
    pub relay: Option<Arc<Relay>>,
    pub github: Option<Github>,
    pub bot: Option<BotOf>,
    pub answering: Option<Arc<answering::Answering>>,
}

pub type BotOf = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub type Github = Arc<dyn Fn(&str, &[String]) -> Option<Arc<dyn Tracker>> + Send + Sync>;

/// The Factory view's routes. The caller guards them as it guards the rest of the API.
pub fn view_router(view: View) -> Router {
    Router::new()
        .route("/api/factory", get(overview))
        .route("/api/factory/runs/{id}", get(run_events))
        .route("/api/factory/runs/{id}/stop", post(stop_run))
        .route("/api/factory/runs/{id}/resume", post(resume_run))
        .route("/api/factory/runs/{id}/findings", get(run_findings))
        .route("/api/factory/runs/{id}/settle", post(settle_run))
        .route("/api/factory/runs/{id}/decision", post(open_decision))
        .route("/api/factory/runs/{id}/answer", post(answer_run))
        .route("/api/factory/runs/{id}/merge", post(merge_run))
        .route("/api/factory/runs/{id}/pull", post(pull_run))
        .route(
            "/api/factory/runs/{id}/resolve-conflicts",
            post(resolve_conflicts_run),
        )
        .route("/api/factory/runs/{id}/queue", post(queue_run))
        .route("/api/sessions/{id}/take-over", post(take_over_session))
        .route("/api/sessions/{id}/hand-back", post(hand_back_session))
        .route("/api/factory/settings", post(fleet_settings))
        .route("/api/projects/{id}/factory", post(project_factory))
        .route("/api/projects/{id}/merge-queue", get(merge_queue))
        .route(
            "/api/projects/{id}/issues/{issue}/labels",
            post(issue_labels),
        )
        .route(
            "/api/projects/{id}/merge-queue/try-again",
            post(queue_try_again),
        )
        .route("/api/factory/hosts/vims", post(vims_settings))
        .route("/api/projects/{id}/host", post(project_host))
        .route(ROOM_PATH, post(room))
        .with_state(Arc::new(view))
}

/// The status believed of each project of `settings`, with the machine that wrote it, read from
/// `store`, with `online` the machines heard from: see [`status::believed`]. A project none is
/// believed of is left out.
pub(crate) fn believed_statuses(
    store: &Store,
    settings: &SharedSettings,
    online: &BTreeSet<MachineId>,
) -> Result<BTreeMap<ProjectId, (MachineId, FactoryStatus)>, StoreError> {
    let acting = crate::coordinator::acting(&settings.priority, online);
    let mut believed = BTreeMap::new();
    for project in &settings.projects {
        let statuses = store.statuses(project.id)?;
        if let Some((writer, status)) = status::believed(&statuses, online, acting) {
            believed.insert(project.id, (writer, status.clone()));
        }
    }
    Ok(believed)
}

impl View {
    /// `value` with every string in it hidden as [`secrets::hide_known`] hides it, or `503`
    /// when the secret store cannot be read, so nothing of it is shown.
    async fn hidden(&self, value: Value) -> Result<Value, ApiError> {
        hidden::shown(self.secrets.clone(), value).await
    }

    /// `value` hidden, as a `200` JSON answer.
    async fn answer(&self, value: Value) -> Result<Response, ApiError> {
        Ok(Json(self.hidden(value).await?).into_response())
    }

    /// `503`, before anything is written, when the secret store cannot be read: the answer to
    /// a write must have the known secrets hidden, and a `503` on a write route then always
    /// means nothing was done.
    async fn readable(&self) -> Result<(), ApiError> {
        let probe = "the secret store is read";
        self.hidden_text(probe.to_owned()).await.map(|_| ())
    }

    async fn hidden_text(&self, text: String) -> Result<String, ApiError> {
        let hidden = self.hide(text.clone()).await;
        secrets::if_read(&text, hidden).ok_or_else(|| {
            ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "the secret store could not be read, so nothing was done: the answer must have \
                 the known secrets hidden"
                    .to_owned(),
            )
        })
    }

    /// The answer to a write that was made, as a value: `value` hidden with `"unreadable":
    /// false`, or, should the secret store stop being readable since [`View::readable`], with
    /// every string of it given as [`HIDDEN_UNREADABLE`](secrets::HIDDEN_UNREADABLE) and
    /// `"unreadable": true`, so it is never answered as not made.
    async fn made(&self, value: Value) -> Value {
        let (answer, unreadable) = self.shown(value).await;
        if !answer.is_object() {
            return answer;
        }
        serde_json::json!(Written {
            value: answer,
            unreadable,
        })
    }

    async fn shown(&self, value: Value) -> (Value, bool) {
        let unread = value.clone();
        match self.hidden(value).await {
            Ok(hidden) => (hidden, false),
            Err(_) => (all_unreadable(unread), true),
        }
    }

    /// The `200` answer to a write that was made, as [`View::made`] gives it.
    async fn answer_made(&self, value: Value) -> Result<Response, ApiError> {
        Ok(Json(self.made(value).await).into_response())
    }

    /// `text` with the known secrets hidden.
    async fn hide(&self, text: String) -> String {
        let secrets = self.secrets.clone();
        blocking(move || secrets::hide_known(&text, &*secrets))
            .await
            .unwrap_or_else(|_| secrets::HIDDEN_UNREADABLE.to_owned())
    }

    fn ledger_hide(&self) -> crate::factory::ledger::Hide {
        secrets::hiding(self.secrets.clone())
    }

    /// Where an edit that needs the acting coordinator's own secret store is made: on that
    /// machine. `None` there. On any other, the acting coordinator's answer to the request,
    /// `path` with `body`, carried there; a request carried here is `503`, never carried on.
    async fn at_coordinator(
        &self,
        headers: &HeaderMap,
        path: &str,
        body: &Bytes,
    ) -> Result<Option<Response>, ApiError> {
        let not_done = "this machine no longer acts as coordinator, so the edit was not made here; \
                        send it again";
        let elsewhere =
            carry::acting_elsewhere(&self.coordinator, &self.peers, headers, not_done).await?;
        let Some(acting) = elsewhere else {
            return Ok(None);
        };
        Ok(Some(
            self.carry_to(acting, path, Some("application/json"), body)
                .await,
        ))
    }

    /// `machine`'s answer to `path` with `body`, carried there, or why it could not be carried.
    async fn carry_to(
        &self,
        machine: MachineId,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Response {
        match self.peers.call(machine, path, content_type, body).await {
            Ok(answer) => carry::answered(answer),
            Err(refused) => carry::not_carried(&refused),
        }
    }

    /// Sends `edit` through the coordinator, answering a failure as every shared-settings route
    /// does, and a refusal with the key of the field it names, when it names one.
    async fn edit(&self, edit: Edit) -> Result<Stamp, ApiError> {
        match self.coordinator.edit(edit).await {
            Ok(stamp) => Ok(stamp),
            Err(e) => {
                let (field, runs) = match &e {
                    CoordinatorError::Refused { field, .. } => (field.clone(), Vec::new()),
                    CoordinatorError::Conflict { field, runs, .. } => (field.clone(), runs.clone()),
                    _ => return Err(e.into()),
                };
                Err(ApiError::Refused {
                    status: edit_status(&e),
                    message: e.to_string(),
                    field,
                    runs,
                })
            }
        }
    }

    async fn held_since(&self, keys: &[SettingKey], stamp: Stamp) -> Option<SharedSettings> {
        copy_since(&self.store, keys, stamp, COPY_WAIT).await
    }

    async fn held_after_save(&self) -> Option<SharedSettings> {
        settings_after_save(&self.store).await
    }
}

async fn copy_since(
    store: &Arc<Mutex<Store>>,
    keys: &[SettingKey],
    stamp: Stamp,
    within: std::time::Duration,
) -> Option<SharedSettings> {
    let mut changes = lock(store).changes();
    let look = async {
        loop {
            let held = settings_after_save(store).await?;
            let stamps = keys
                .iter()
                .filter_map(|key| held.stamps.get(&StampKey::Setting(key.clone())));
            if stamps.max().is_some_and(|at| *at >= stamp) {
                return Some(held);
            }
            changes.changed().await.ok()?;
        }
    };
    tokio::time::timeout(within, look).await.ok().flatten()
}

async fn settings_after_save(store: &Arc<Mutex<Store>>) -> Option<SharedSettings> {
    on_store(store, |store| store.settings())
        .await
        .inspect_err(|error| {
            tracing::warn!("a setting was saved, but not read back: {error}");
        })
        .ok()
}

/// `value` as JSON, or the server error that says it could not be.
fn to_json(value: &impl serde::Serialize) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the answer could not be written: {e}"),
        )
    })
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FactoryOverview {
    settings: FactorySettings,
    projects: Vec<FactoryProject>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FactoryProject {
    id: ProjectId,
    name: String,
    factory: ProjectFactory,
    writer: Option<MachineId>,
    status: Option<FactoryStatus>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Written<T> {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    value: T,
    unreadable: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ProjectFactorySaved {
    #[cfg_attr(test, ts(as = "ProjectFactory"))]
    factory: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    default_login: Option<String>,
}

async fn overview(State(view): State<Arc<View>>) -> Result<Response, ApiError> {
    let online = view.peers.online();
    let (settings, believed) = on_store(&view.store, move |store| {
        let settings = store.settings()?;
        let believed = believed_statuses(store, &settings, &online)?;
        Ok((settings, believed))
    })
    .await?;
    let mut projects = Vec::new();
    for project in &settings.projects {
        let factory = settings
            .project_factory
            .get(&project.id)
            .cloned()
            .unwrap_or_default();
        let (writer, status) = match believed.get(&project.id) {
            Some((writer, status)) => (Some(*writer), Some(status)),
            None => (None, None),
        };
        projects.push(FactoryProject {
            id: project.id,
            name: project.name.clone(),
            factory: factory.with_legacy_login(),
            writer,
            status: status.cloned(),
        });
    }
    let settings = settings.factory.clone().unwrap_or_default();
    view.answer(to_json(&FactoryOverview { settings, projects })?)
        .await
}

/// The run a path names, or `404` for one that is no run id.
fn run_named(id: &str) -> Result<RunId, ApiError> {
    id.parse()
        .map_err(|_| ApiError::NotFound(format!("no run {id:?} here")))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct RunEvents {
    run: RunId,
    events: Vec<RunEvent>,
}

async fn run_events(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let read = run.clone();
    let events = on_store(&view.store, move |store| store.run_events(&read)).await?;
    if events.is_empty() {
        return Err(ApiError::NotFound(format!("no run {run} here")));
    }
    view.answer(to_json(&RunEvents { run, events })?).await
}

const TAKE_OVER_TRIES: u32 = 240;
const TAKE_OVER_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);
const COPY_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
const TAKE_OVER_UNSETTLED: &str =
    "a message to the session has not settled yet; try Take over again";

fn keyboard_relay(view: &View, id: SessionId) -> Result<Arc<Relay>, ApiError> {
    view.relay
        .clone()
        .ok_or_else(|| ApiError::NotFound(format!("no Vims session {id} on this machine")))
}

fn keyboard_refusal(refusal: keyboard::Refusal) -> ApiError {
    match refusal {
        keyboard::Refusal::Unknown(message) => ApiError::NotFound(message),
        keyboard::Refusal::Refused(message) => conflict(message),
    }
}

async fn take_over_session(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let relay = keyboard_relay(&view, id)?;
    for _ in 0..TAKE_OVER_TRIES {
        let relay = relay.clone();
        let step = tokio::task::spawn_blocking(move || relay.take_over(id))
            .await
            .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        match step.map_err(keyboard_refusal)? {
            TakeOver::Taken => return Ok(StatusCode::NO_CONTENT.into_response()),
            TakeOver::Waiting => tokio::time::sleep(TAKE_OVER_PAUSE).await,
        }
    }
    Err(conflict(TAKE_OVER_UNSETTLED.to_owned()))
}

async fn hand_back_session(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let relay = keyboard_relay(&view, id)?;
    tokio::task::spawn_blocking(move || relay.hand_back(id))
        .await
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(keyboard_refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn stop_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased): (ProjectId, Leased)| leased.holding());
    if let Some((guard, generation)) = held {
        view.readable().await?;
        return stop_here(&view, run, guard, generation).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/stop"),
            content_type: None,
            body: &[],
            not_done: "the stop was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct RunFindings {
    findings: Vec<RunFinding>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    council_stop: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct RunFinding {
    id: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    line: Option<u32>,
    state: CouncilFindingState,
}

impl From<CouncilFindingHeld> for RunFinding {
    fn from(held: CouncilFindingHeld) -> RunFinding {
        let (path, line) = held.site.map(|site| (site.path, site.line)).unzip();
        RunFinding {
            id: held.id,
            text: held.text,
            path,
            line,
            state: held.state,
        }
    }
}

struct Reviewed {
    pr: Option<u64>,
    findings: Vec<CouncilFindingHeld>,
    settled_here: Vec<String>,
    council_stop: bool,
}

impl Reviewed {
    fn answer(self) -> Result<Value, ApiError> {
        to_json(&RunFindings {
            findings: self.findings.into_iter().map(RunFinding::from).collect(),
            council_stop: self.council_stop,
        })
    }

    fn refused(&self, ids: &[String]) -> Vec<String> {
        ids.iter()
            .filter(|id| {
                let open = self
                    .findings
                    .iter()
                    .any(|held| held.id == **id && held.state == CouncilFindingState::Open);
                !open && !self.settled_here.contains(id)
            })
            .cloned()
            .collect()
    }
}

async fn reviewed(view: &View, run: &RunId) -> Result<Reviewed, ApiError> {
    let read = run.clone();
    let found = on_store(&view.store, move |store| {
        let events = crate::factory::ledger::read::events(store, &read)?;
        if events.is_empty() {
            return Ok(None);
        }
        let seen = read_progress(&events);
        let Some(pull) = &seen.last_pr else {
            return Ok(Some(Reviewed {
                pr: None,
                findings: Vec::new(),
                settled_here: Vec::new(),
                council_stop: false,
            }));
        };
        let history =
            crate::factory::ledger::read::council_history(store, read.repo(), read.issue())?;
        let record = council::Record::of(&history, pull.pr, CouncilKind::Review);
        let open_at_stop = council::open_at_stop(&history, &read, pull.pr);
        Ok(Some(Reviewed {
            pr: Some(pull.pr),
            council_stop: council_stopped(&seen, &open_at_stop),
            findings: record.standing(),
            settled_here: history
                .1
                .into_iter()
                .filter(|settle| settle.pr == pull.pr)
                .map(|settle| settle.finding)
                .collect(),
        }))
    })
    .await?;
    found.ok_or_else(|| ApiError::NotFound(format!("no run {run} here")))
}

async fn run_findings(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let findings = reviewed(&view, &run).await?.answer()?;
    view.answer(findings).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleAsk {
    ids: Vec<String>,
    reason: String,
}

async fn settle_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held =
        view.leases
            .of_repo(run.repo())
            .and_then(|(project, leased): (ProjectId, Leased)| {
                leased
                    .holding()
                    .map(|(guard, generation)| (project, guard, generation))
            });
    if let Some((project, guard, generation)) = held {
        view.readable().await?;
        let ask = read_fields(&body, "`ids` and `reason`")?;
        return settle_here(&view, run, project, guard, generation, ask).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/settle"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the settle was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

async fn open_decision(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some(desk) = answer_desk(&view, &run)? {
        let shown = blocking(move || desk.show(&run)).await?;
        return view.answer(json_of(shown.map_err(not_answered)?)?).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/decision"),
            content_type: None,
            body: &body,
            not_done: "the question could not be read",
            holder_does: "reads it",
            project: None,
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerAsk {
    #[serde(default)]
    answers: Option<Vec<GivenAnswer>>,
}

async fn answer_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some(desk) = answer_desk(&view, &run)? {
        view.readable().await?;
        let ask: AnswerAsk = read_fields(&body, "`answers`, or of nothing to try again")?;
        let done = blocking(move || match ask.answers {
            Some(answers) => desk.answer(&run, &answers),
            None => desk.retry(&run),
        })
        .await?;
        return view
            .answer_made(json_of(done.map_err(not_answered)?)?)
            .await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/answer"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the answer was not stored",
            holder_does: "stores it",
            project: None,
        },
    )
    .await
}

fn answer_desk(view: &View, run: &RunId) -> Result<Option<answering::Desk>, ApiError> {
    if view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased)| leased.holding())
        .is_none()
    {
        return Ok(None);
    }
    let Some(answering) = view.answering.clone() else {
        return Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            "this machine cannot answer a run".to_owned(),
        ));
    };
    Ok(Some(answering::Desk {
        me: view.peers.me(),
        store: view.store.clone(),
        online: view.peers.online(),
        leases: view.leases.clone(),
        hide: view.ledger_hide(),
        answering,
    }))
}

fn json_of(shown: answering::OpenDecision) -> Result<Value, ApiError> {
    serde_json::to_value(shown)
        .map_err(|error| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

fn not_answered(refused: answering::Refused) -> ApiError {
    match refused {
        answering::Refused::Invalid(why) => unprocessable_field(why, "answers"),
        answering::Refused::Conflict(why) => conflict(why),
        answering::Refused::Unavailable(why) => {
            ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why)
        }
        answering::Refused::Failed(why) => {
            ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, why)
        }
    }
}

async fn council_configured(view: &View, project: ProjectId, repo: &str) -> Result<(), ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let config = on_tracker(
        view,
        &settings,
        project,
        repo,
        "the settle was not written",
        |tracker, repo| {
            let branch = tracker.default_branch(repo)?;
            let head = tracker.branch_tip(repo, &branch)?;
            Ok(config::read_at(tracker, repo, &branch, &head)?)
        },
    )
    .await?;
    let why = match config {
        Ok(config) if config.review == config::Review::Council => return Ok(()),
        Ok(_) => "this project's `review` is not `council`, so there is no finding to settle here"
            .to_owned(),
        Err(why) => view.hide(why).await,
    };
    Err(unprocessable_field(why, "review"))
}

async fn fleet_settles(view: &View, run: &RunId) -> Result<(), ApiError> {
    let me = view.peers.me();
    let behind = on_store(&view.store, move |store| {
        let Some((machine, speaks)) = store.fleet_behind(me, COUNCIL_SETTLE_SINCE)? else {
            return Ok(None);
        };
        Ok(Some((store.settings()?.machine_name(machine), speaks)))
    })
    .await?;
    let Some((name, speaks)) = behind else {
        return Ok(());
    };
    let why = match speaks {
        Some(speaks) => format!(
            "machine {name} speaks protocol {speaks}, below {COUNCIL_SETTLE_SINCE}, so no \
             finding of run {run} is settled: update that machine"
        ),
        None => format!(
            "the protocol of machine {name} is not known, so no finding of run {run} is settled"
        ),
    };
    Err(conflict(view.hide(why).await))
}

async fn settle_here(
    view: &View,
    run: RunId,
    project: ProjectId,
    guard: Arc<dyn Guard>,
    generation: u64,
    ask: SettleAsk,
) -> Result<Response, ApiError> {
    reviewed(view, &run).await?;
    if ask.ids.is_empty() {
        return Err(unprocessable_field(
            "pick at least one finding to settle".to_owned(),
            "ids",
        ));
    }
    if ask.reason.trim().is_empty() {
        return Err(unprocessable_field(
            "give a reason for the settle".to_owned(),
            "reason",
        ));
    }
    council_configured(view, project, run.repo()).await?;
    let seen = reviewed(view, &run).await?;
    let refused = seen.refused(&ask.ids);
    let pr = match seen.pr {
        Some(pr) if refused.is_empty() => pr,
        _ => {
            let named = view.hide(refused.join(", ")).await;
            return Err(unprocessable_field(
                format!("not an open finding of this run's pull request: {named}"),
                "ids",
            ));
        }
    };
    fleet_settles(view, &run).await?;
    let reason = council::settle_reason(&view.hidden_text(ask.reason.trim().to_owned()).await?);
    let ledger = ledger_here(view, generation);
    let ms = ledger.now_ms();
    let asked: Vec<CouncilSettleRecord> = ask
        .ids
        .into_iter()
        .map(|finding| CouncilSettleRecord {
            run: run.clone(),
            repo: run.repo().to_owned(),
            pr,
            finding,
            reason: reason.clone(),
            ms,
        })
        .collect();
    let written = blocking(move || guard.check().map(|_| ledger.settle_council(&asked))).await?;
    match written {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            return Err(ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                view.hide(format!("the settle could not be recorded: {e}"))
                    .await,
            ));
        }
        Err(lost) => {
            return Err(conflict(
                view.hide(format!(
                    "the lease was lost before the settle was written, so it was not: {lost}"
                ))
                .await,
            ));
        }
    }
    let findings = reviewed(view, &run).await?.answer()?;
    view.answer_made(findings).await
}

struct Carry<'a> {
    path: &'a str,
    content_type: Option<&'a str>,
    body: &'a [u8],
    not_done: &'a str,
    holder_does: &'a str,
    project: Option<ProjectId>,
}

async fn to_lease_holder(
    view: &View,
    headers: &HeaderMap,
    repo: &str,
    carry: Carry<'_>,
) -> Result<Response, ApiError> {
    let Carry {
        path,
        content_type,
        body,
        not_done,
        holder_does,
        project: target,
    } = carry;
    let repo = repo.to_owned();
    // A carried call is answered where it landed, and never carried on.
    if headers.contains_key(CARRIED) {
        return Err(conflict(format!(
            "this machine does not hold the lease of {repo}, so {not_done}: only the lease \
             holder {holder_does}"
        )));
    }
    let (me, online) = (view.peers.me(), view.peers.online());
    let wanted = repo.clone();
    let holder = on_store(&view.store, move |store| {
        let settings = store.settings()?;
        let believed = believed_statuses(store, &settings, &online)?;
        Ok(settings
            .projects
            .iter()
            // A run id folds its repo, as GitHub does; a project's URL need not.
            .filter(|project| {
                github_repo(&project.repo).is_some_and(|repo| repo.eq_ignore_ascii_case(&wanted))
            })
            .filter(|project| target.is_none_or(|target| project.id == target))
            .filter_map(|project| believed.get(&project.id))
            .find(|(_, status)| status.holds)
            .map(|(writer, _)| *writer))
    })
    .await?;
    match holder {
        Some(holder) if holder != me => Ok(view.carry_to(holder, path, content_type, body).await),
        Some(_) => Err(conflict(format!(
            "this machine's status says it holds the lease of {repo}, but it no longer does, \
             so {not_done}; try again once the lease is held"
        ))),
        None => Err(conflict(format!(
            "no machine is known to hold the lease of {repo}, so {not_done}; try again once \
             its factory holds its lease"
        ))),
    }
}

#[derive(Default, Deserialize)]
struct ResumeBody {
    #[serde(default)]
    message: Option<String>,
}

fn lease_of(leases: &Leases, repo: &str) -> Option<(ProjectId, u64)> {
    let (project, leased) = leases.of_repo(repo)?;
    leased
        .holding()
        .map(|(_, generation)| (project, generation))
}

async fn resume_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some((project, generation)) = lease_of(&view.leases, run.repo()) {
        view.readable().await?;
        let asked: ResumeBody = if body.is_empty() {
            ResumeBody::default()
        } else {
            read(&body)?
        };
        body_fits(asked.message.as_deref())?;
        return resume_here(&view, run, project, generation, asked.message).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/resume"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the resume was not asked",
            holder_does: "asks it",
            project: None,
        },
    )
    .await
}

async fn resume_here(
    view: &View,
    run: RunId,
    project: ProjectId,
    generation: u64,
    message: Option<String>,
) -> Result<Response, ApiError> {
    let hide = view.ledger_hide();
    let me = view.peers.me();
    let hider = hide.clone();
    let ledger = Ledger::new(view.store.clone(), me, generation, hide);
    let (peers, leases) = (view.peers.clone(), view.leases.clone());
    let (github, bot) = (view.github.clone(), view.bot.clone());
    let of = run.clone();
    let asked = blocking(move || {
        let book = leases.book();
        let holds = || lease_of(&leases, of.repo()) == Some((project, generation));
        let asking = Asking {
            ledger: &ledger,
            project,
            book: &book,
            online: &|| peers.online(),
            holds: &holds,
            asked_by: ResumeAsker::Card { machine: me },
            message,
        };
        resumed::ask(asking, &of, |settings| {
            let logins = logins_of(settings, project);
            let tracker = github?(of.repo(), &logins)?;
            let bots = bot
                .and_then(|bot| bot(of.parts().owner))
                .into_iter()
                .collect();
            let identity = FactoryIdentity { logins, bots };
            Some((Box::new(Hiding::new(tracker, hider)), identity))
        })
    })
    .await?;
    let refused = match asked {
        Ok(()) => {
            return view.answer_made(serde_json::json!({ "asked": true })).await;
        }
        Err(refused) => refused,
    };
    let (status, said) = match refused {
        NotAsked::NoRun => return Err(ApiError::NotFound(format!("no run {run} here"))),
        NotAsked::Store(error) => return Err(error.into()),
        NotAsked::Refused(said)
        | NotAsked::LeaseLost(said)
        | NotAsked::NoRoom(said)
        | NotAsked::Held(said) => (StatusCode::CONFLICT, said),
        NotAsked::NoTracker => (
            StatusCode::CONFLICT,
            format!(
                "this machine holds no GitHub credential for {}, so the resume was not asked",
                run.repo()
            ),
        ),
        NotAsked::Tracker(error) => (super::projects::status_of(&error), error.to_string()),
        NotAsked::Unrecorded(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the resume could not be recorded: {error}"),
        ),
    };
    Err(ApiError::Rejected(status, view.hide(said).await))
}

fn merges_through_its_queue(
    settings: &SharedSettings,
    repo: &str,
    held: Option<ProjectId>,
) -> bool {
    if let Some(project) = held {
        return merging::queued(settings, project);
    }
    let on_repo: Vec<ProjectId> = settings
        .projects
        .iter()
        .filter(|project| {
            github_repo(&project.repo).is_some_and(|of| of.eq_ignore_ascii_case(repo))
        })
        .map(|project| project.id)
        .collect();
    let watched: Vec<ProjectId> = crate::factory::watched(settings)
        .into_iter()
        .map(|watched| watched.project)
        .filter(|project| on_repo.contains(project))
        .collect();
    let deciding = if watched.is_empty() {
        &on_repo
    } else {
        &watched
    };
    deciding
        .iter()
        .any(|project| merging::queued(settings, *project))
}

async fn merge_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| leased.holding().map(|_| project));
    if merges_through_its_queue(&settings, run.repo(), held) {
        return Err(conflict(MERGES_THROUGH_ITS_QUEUE.to_owned()));
    }
    if let Some(project) = held {
        view.readable().await?;
        return merge_here(&view, run, project).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/merge"),
            content_type: None,
            body: &[],
            not_done: "the merge was not made",
            holder_does: "makes it",
            project: None,
        },
    )
    .await
}

async fn pull_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| leased.holding().map(|_| project));
    if let Some(project) = held {
        view.readable().await?;
        return pull_here(&view, run, project).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/pull"),
            content_type: None,
            body: &[],
            not_done: "the pull request was not read",
            holder_does: "reads it",
            project: None,
        },
    )
    .await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LabelPriority {
    High,
    Normal,
}

impl LabelPriority {
    fn name(self) -> &'static str {
        match self {
            LabelPriority::High => "high",
            LabelPriority::Normal => "normal",
        }
    }
}

#[derive(Deserialize)]
struct LabelChange {
    #[serde(default)]
    priority: Option<LabelPriority>,
    #[serde(default)]
    postponed: Option<bool>,
}

async fn issue_labels(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let issue: u64 = issue
        .parse()
        .map_err(|_| ApiError::NotFound(format!("no issue {issue} here")))?;
    let change = match serde_json::from_slice::<LabelChange>(&body) {
        Ok(change) if change.priority.is_some() || change.postponed.is_some() => change,
        _ => {
            return Err(ApiError::Rejected(
                StatusCode::BAD_REQUEST,
                "send priority as \"high\" or \"normal\", postponed as true or false, or both"
                    .to_owned(),
            ));
        }
    };
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so the labels were not set",
            known.name
        )));
    };
    let held =
        view.leases
            .of_repo(&repo)
            .is_some_and(|(leased_project, leased): (ProjectId, Leased)| {
                leased_project == project && leased.holding().is_some()
            });
    if !held {
        return to_lease_holder(
            &view,
            &headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/issues/{issue}/labels"),
                content_type: Some("application/json"),
                body: &body,
                not_done: "the labels were not set",
                holder_does: "sets them",
                project: Some(project),
            },
        )
        .await;
    }
    view.readable().await?;
    issue_labels_here(&view, &settings, project, &repo, issue, change).await
}

async fn issue_labels_here(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    issue: u64,
    change: LabelChange,
) -> Result<Response, ApiError> {
    let LabelChange {
        priority,
        postponed,
    } = change;
    on_tracker(
        view,
        settings,
        project,
        repo,
        "the labels were not set",
        move |tracker, repo| {
            let adds = |label: &str| match label {
                PRIORITY_HIGH => matches!(priority, Some(LabelPriority::High)),
                POSTPONED => postponed == Some(true),
                _ => false,
            };
            if BOARD_LABELS.iter().any(|(label, ..)| adds(label)) {
                let known = tracker.label_names(repo)?;
                for (label, color, description) in BOARD_LABELS {
                    if adds(label) {
                        create_label_if_missing(
                            tracker,
                            repo,
                            &known,
                            label,
                            color,
                            description,
                            str::eq_ignore_ascii_case,
                        )?;
                    }
                }
            }
            let mut made = String::new();
            if let Some(priority) = priority {
                let on = matches!(priority, LabelPriority::High);
                tracker.set_issue_label(repo, issue, PRIORITY_HIGH, on)?;
                made = format!(
                    "; the issue {} {PRIORITY_HIGH}, as asked",
                    if on { "has" } else { "does not have" }
                );
            }
            if let Some(postponed) = postponed {
                tracker
                    .set_issue_label(repo, issue, POSTPONED, postponed)
                    .map_err(|error| Refused {
                        error,
                        after: if made.is_empty() {
                            made
                        } else {
                            format!(
                                ", so postponed was not {}{made}",
                                if postponed { "added" } else { "removed" }
                            )
                        },
                    })?;
            }
            Ok(())
        },
    )
    .await?;
    let mut done = Map::new();
    if let Some(priority) = priority {
        done.insert("priority".to_owned(), Value::from(priority.name()));
    }
    if let Some(postponed) = postponed {
        done.insert("postponed".to_owned(), Value::from(postponed));
    }
    view.answer_made(Value::Object(done)).await
}

struct Refused {
    error: TrackerError,
    after: String,
}

impl From<TrackerError> for Refused {
    fn from(error: TrackerError) -> Self {
        Refused {
            error,
            after: String::new(),
        }
    }
}

fn logins_of(settings: &SharedSettings, project: ProjectId) -> Vec<String> {
    crate::factory::watched(settings)
        .into_iter()
        .find(|watched| watched.project == project)
        .map(|watched| watched.logins)
        .unwrap_or_default()
}

async fn on_tracker<T: Send + 'static>(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    not_done: &str,
    work: impl FnOnce(&dyn Tracker, &str) -> Result<T, Refused> + Send + 'static,
) -> Result<T, ApiError> {
    let logins = logins_of(settings, project);
    let github = view.github.clone();
    let looked = repo.to_owned();
    let worked = blocking(move || {
        github
            .as_ref()
            .and_then(|github| github(&looked, &logins))
            .map(|tracker| work(&*tracker, &looked))
    })
    .await?;
    match worked {
        None => Err(conflict(format!(
            "this machine holds no GitHub credential for {repo}, so {not_done}"
        ))),
        Some(Ok(value)) => Ok(value),
        Some(Err(Refused { error, after })) => Err(ApiError::Rejected(
            super::projects::status_of(&error),
            view.hide(format!("{error}{after}")).await,
        )),
    }
}

async fn ready_pull(view: &View, run: &RunId) -> Result<(SharedSettings, u64, Seen), ApiError> {
    let read = run.clone();
    let (events, settings) = on_store(&view.store, move |store| {
        Ok((
            crate::factory::ledger::read::events(store, &read)?,
            store.settings()?,
        ))
    })
    .await?;
    let seen = read_progress(&events);
    match &seen.last_pr {
        Some(pull) if !seen.finished && seen.state == Some(LifecycleState::PrOpen) => {
            Ok((settings, pull.pr, seen))
        }
        _ => Err(conflict("this run is not ready for merge".to_owned())),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ReadyPull {
    gated: bool,
    #[serde(flatten)]
    pull: PullSummary,
}

async fn pull_here(view: &View, run: RunId, project: ProjectId) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    let pull = on_tracker(
        view,
        &settings,
        project,
        run.repo(),
        "the pull request was not read",
        move |tracker, repo| Ok(tracker.pull_request_summary(repo, pr)?),
    )
    .await?;
    let gated = seen.pass.is_some_and(|pass| pass.sha == pull.pr.head);
    view.answer(to_json(&ReadyPull { gated, pull })?).await
}

async fn merge_here(view: &View, run: RunId, project: ProjectId) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    let Some(pass) = seen.pass else {
        return Err(conflict(
            "the gate has not passed on this pull request's head".to_owned(),
        ));
    };
    let store = Arc::clone(&view.store);
    let sent = on_tracker(
        view,
        &settings,
        project,
        run.repo(),
        "the merge was not made",
        move |tracker, repo| {
            let mut unqueued = Ok(true);
            let sent = tracker.merge_pull_request(repo, pr, &pass.sha, &mut || {
                unqueued = lock(&store)
                    .settings()
                    .map(|settings| !merging::queued(&settings, project));
                matches!(unqueued, Ok(true))
            })?;
            Ok(unqueued.map(|_| sent))
        },
    )
    .await??;
    if !sent {
        return Err(conflict(MERGES_THROUGH_ITS_QUEUE.to_owned()));
    }
    view.answer_made(serde_json::json!({ "merged": true }))
        .await
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
enum QueueAsk {
    Add {
        head: String,
        #[serde(default)]
        waives: Vec<String>,
    },
    Next,
    TakeOut,
}

const NOT_ADDED: &str = "the pull request was not added to the merge queue";
const NOT_MARKED: &str = "the pull request was not marked to merge next";
const NOT_TAKEN_OUT: &str = "the pull request was not taken out of the merge queue";
const STILL_STORED: &str = "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them";
const NOT_ASKED_AGAIN: &str = "the merge queue was not asked to try again";

impl QueueAsk {
    fn not_done(&self) -> &'static str {
        match self {
            QueueAsk::Add { .. } => NOT_ADDED,
            QueueAsk::Next => NOT_MARKED,
            QueueAsk::TakeOut => NOT_TAKEN_OUT,
        }
    }

    fn holder_does(&self) -> &'static str {
        match self {
            QueueAsk::Add { .. } => "adds it",
            QueueAsk::Next => "marks it",
            QueueAsk::TakeOut => "takes it out",
        }
    }
}

struct QueueHere {
    project: ProjectId,
    guard: Arc<dyn Guard>,
    records: QueueRecords,
}

fn ledger_here(view: &View, generation: u64) -> Ledger {
    Ledger::new(
        view.store.clone(),
        view.peers.me(),
        generation,
        view.ledger_hide(),
    )
}

fn queue_here(
    view: &View,
    project: ProjectId,
    (guard, generation): (Arc<dyn Guard>, u64),
) -> QueueHere {
    QueueHere {
        project,
        guard,
        records: ledger_here(view, generation).queue_records(),
    }
}

async fn queue_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let ask = serde_json::from_slice::<QueueAsk>(&body).map_err(|_| {
        ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "send do as \"add\" with the head and the hold keys it waives, \"next\" or \"take-out\""
                .to_owned(),
        )
    })?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| Some((project, leased.holding()?)));
    let Some((project, holding)) = held else {
        return to_lease_holder(
            &view,
            &headers,
            run.repo(),
            Carry {
                path: &format!("/api/factory/runs/{run}/queue"),
                content_type: Some("application/json"),
                body: &body,
                not_done: ask.not_done(),
                holder_does: ask.holder_does(),
                project: None,
            },
        )
        .await;
    };
    view.readable().await?;
    queue_is_on(&view, project, ask.not_done()).await?;
    let here = queue_here(&view, project, holding);
    match ask {
        QueueAsk::Add { head, waives } => queue_add(&view, here, run, head, waives).await,
        QueueAsk::Next => queue_next(&view, here, run).await,
        QueueAsk::TakeOut => queue_take_out(&view, here, run).await,
    }
}

async fn queue_try_again(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so {NOT_ASKED_AGAIN}",
            known.name
        )));
    };
    let held = view
        .leases
        .of_repo(&repo)
        .filter(|(leased_project, _): &(ProjectId, Leased)| *leased_project == project)
        .and_then(|(_, leased)| leased.holding());
    let Some(holding) = held else {
        return to_lease_holder(
            &view,
            &headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/merge-queue/try-again"),
                content_type: None,
                body: &[],
                not_done: NOT_ASKED_AGAIN,
                holder_does: "asks it",
                project: Some(project),
            },
        )
        .await;
    };
    view.readable().await?;
    queue_is_on(&view, project, NOT_ASKED_AGAIN).await?;
    let here = queue_here(&view, project, holding);
    queue_stored(&view, here, NOT_ASKED_AGAIN, QueueRecords::ask_try_again).await?;
    view.answer_made(serde_json::json!({ "asked": true })).await
}

async fn queue_is_on(view: &View, project: ProjectId, not_done: &str) -> Result<(), ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let on = settings
        .project_factory
        .get(&project)
        .is_some_and(|factory| !factory.merge_queue.is_off());
    if on {
        return Ok(());
    }
    Err(conflict(format!(
        "the merge queue of this project is off, so {not_done}"
    )))
}

async fn queue_stored<T: Send + 'static>(
    view: &View,
    here: QueueHere,
    not_done: &str,
    write: impl FnOnce(&QueueRecords, ProjectId) -> Result<T, QueueError> + Send + 'static,
) -> Result<T, ApiError> {
    let QueueHere {
        project,
        guard,
        records,
    } = here;
    let written =
        blocking(move || guard.check().map(|_generation| write(&records, project))).await?;
    match written {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(queue_refusal(view, error, not_done).await),
        Err(lost) => Err(lease_lost(view, &lost, not_done).await),
    }
}

async fn lease_lost(view: &View, lost: &LeaseLost, not_done: &str) -> ApiError {
    conflict(view.hide(format!("{lost}, so {not_done}")).await)
}

async fn queue_refusal(view: &View, error: QueueError, not_done: &str) -> ApiError {
    let status = match &error {
        QueueError::Superseded { .. } => StatusCode::CONFLICT,
        QueueError::SecretInKey => StatusCode::BAD_REQUEST,
        QueueError::SecretsUnreadable | QueueError::ReasonUnreadable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        QueueError::NotStored { .. } | QueueError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::Rejected(status, view.hide(format!("{error}, so {not_done}")).await)
}

enum LabelOff {
    Done,
    Moved,
    NotOpen,
    Lost(LeaseLost),
}

async fn queue_add(
    view: &View,
    here: QueueHere,
    run: RunId,
    head: String,
    waives: Vec<String>,
) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    if seen.pass.is_none_or(|pass| pass.sha != head) {
        return Err(conflict(format!(
            "the head sent is not the one the gate passed, so {NOT_ADDED}"
        )));
    }
    let (records, pressed, at) = (here.records.clone(), run.clone(), head.clone());
    let press = match blocking(move || records.press(pressed, at, waives)).await? {
        Ok(press) => press,
        Err(error) => return Err(queue_refusal(view, error, NOT_ADDED).await),
    };
    let guard = here.guard.clone();
    let off = on_tracker(
        view,
        &settings,
        here.project,
        run.repo(),
        NOT_ADDED,
        move |tracker, repo| {
            let not_added = |error| Refused {
                error,
                after: format!(", so {NOT_ADDED}"),
            };
            match tracker.pull_request(repo, pr).map_err(not_added)? {
                Some(pull) if pull.open && pull.head_sha == head => {}
                Some(pull) if pull.open => return Ok(LabelOff::Moved),
                _ => return Ok(LabelOff::NotOpen),
            }
            if let Err(lost) = guard.check() {
                return Ok(LabelOff::Lost(lost));
            }
            tracker
                .set_issue_label(repo, pr, queue_records::OUT_LABEL, false)
                .map_err(not_added)?;
            Ok(LabelOff::Done)
        },
    )
    .await?;
    match off {
        LabelOff::Done => {}
        LabelOff::Moved => {
            return Err(conflict(format!(
                "the pull request has moved past the head the gate passed, so {NOT_ADDED}"
            )));
        }
        LabelOff::NotOpen => {
            return Err(conflict(format!(
                "the pull request is not open, so {NOT_ADDED}"
            )));
        }
        LabelOff::Lost(lost) => return Err(lease_lost(view, &lost, NOT_ADDED).await),
    }
    let not_stored = format!(
        "the press was not stored and {NOT_ADDED}; its label {} is off",
        queue_records::OUT_LABEL
    );
    queue_stored(view, here, &not_stored, move |records, project| {
        records.add(project, press)
    })
    .await?;
    view.answer_made(serde_json::json!({ "added": true })).await
}

async fn queue_next(view: &View, here: QueueHere, run: RunId) -> Result<Response, ApiError> {
    let read = run.clone();
    let events = on_store(&view.store, move |store| {
        crate::factory::ledger::read::events(store, &read)
    })
    .await?;
    if read_progress(&events).finished || !queue_records::waiting(&events) {
        return Err(conflict(format!(
            "the pull request is not waiting in the merge queue, so {NOT_MARKED}"
        )));
    }
    let marked = queue_stored(view, here, NOT_MARKED, move |records, project| {
        records.next(project, &run)
    })
    .await?;
    view.answer_made(serde_json::json!({ "next": true, "already": !marked }))
        .await
}

async fn queue_take_out(view: &View, here: QueueHere, run: RunId) -> Result<Response, ApiError> {
    let (settings, pr, _) = ready_pull(view, &run).await?;
    let guard = here.guard.clone();
    let labelled = on_tracker(
        view,
        &settings,
        here.project,
        run.repo(),
        NOT_TAKEN_OUT,
        move |tracker, repo| {
            let not_taken_out = |error| Refused {
                error,
                after: format!(", so {NOT_TAKEN_OUT}"),
            };
            let known = tracker.label_names(repo).map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            create_label_if_missing(
                tracker,
                repo,
                &known,
                queue_records::OUT_LABEL,
                queue_records::OUT_LABEL_COLOR,
                queue_records::OUT_LABEL_DESCRIPTION,
                str::eq_ignore_ascii_case,
            )
            .map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            tracker
                .set_issue_label(repo, pr, queue_records::OUT_LABEL, true)
                .map_err(not_taken_out)?;
            Ok(Ok(()))
        },
    )
    .await?;
    if let Err(lost) = labelled {
        return Err(lease_lost(view, &lost, NOT_TAKEN_OUT).await);
    }
    queue_stored(view, here, STILL_STORED, move |records, project| {
        records.take_out(project, &run)
    })
    .await?;
    view.answer_made(serde_json::json!({ "out": true })).await
}

async fn resolve_conflicts_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased): (ProjectId, Leased)| leased.holding());
    if let Some((guard, generation)) = held {
        view.readable().await?;
        return resolve_conflicts_here(&view, run, guard, generation).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/resolve-conflicts"),
            content_type: None,
            body: &[],
            not_done: "the request to resolve the conflicts was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

async fn resolve_conflicts_here(
    view: &View,
    run: RunId,
    guard: Arc<dyn Guard>,
    generation: u64,
) -> Result<Response, ApiError> {
    let ledger = ledger_here(view, generation);
    let asked =
        blocking(move || ask_to_resolve_conflicts(&ledger, &*guard, &run, CauseStep::Operator))
            .await?;
    match asked {
        Ok(ConflictsAsk::Recorded | ConflictsAsk::Already) => {
            view.answer_made(serde_json::json!({ "asked": true })).await
        }
        Ok(ConflictsAsk::NotWaiting) => {
            Err(conflict("this run is not waiting for merge".to_owned()))
        }
        Err(RunError::LeaseLost(lost)) => Err(conflict(
            view.hide(format!(
                "the lease was lost before the request to resolve the conflicts was written, \
                 so it was not: {lost}"
            ))
            .await,
        )),
        Err(e) => Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            view.hide(format!(
                "the request to resolve the conflicts could not be recorded: {e}"
            ))
            .await,
        )),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct StopRecorded {
    stopped: bool,
    already: bool,
    message: String,
}

/// Records a stop of `run` on this machine, which holds its project's lease under `guard` at
/// `generation`.
async fn stop_here(
    view: &View,
    run: RunId,
    guard: Arc<dyn Guard>,
    generation: u64,
) -> Result<Response, ApiError> {
    let ledger = ledger_here(view, generation);
    let id = run.to_string();
    let asked = blocking(move || stop::request(&ledger, &*guard, &run)).await?;
    match asked {
        Ok(request) => match request.answer(&id) {
            StopAnswer::Stopped { already, message } => {
                view.answer_made(to_json(&StopRecorded {
                    stopped: true,
                    already,
                    message,
                })?)
                .await
            }
            StopAnswer::Refused { message } => Err(conflict(view.hide(message).await)),
        },
        Err(RunError::Invalid(said)) => Err(ApiError::NotFound(view.hide(said).await)),
        Err(RunError::LeaseLost(lost)) => Err(conflict(
            view.hide(format!(
                "the lease was lost before the stop was written, so it was not: {lost}"
            ))
            .await,
        )),
        Err(e) => Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            view.hide(format!("the stop could not be recorded: {e}"))
                .await,
        )),
    }
}

fn fleet_field_takes(key: &str) -> Option<String> {
    match key {
        "paused" => Some("paused is true or false".to_owned()),
        "poll_seconds" => Some(format!(
            "the poll interval is a whole number of seconds from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}"
        )),
        "feedback_seconds" => Some(format!(
            "the feedback interval is a whole number of seconds from 0 to {}",
            u64::MAX
        )),
        "max_runs" => Some(format!(
            "the number of runs at once is a whole number from 0 to {}",
            u32::MAX
        )),
        "max_gates" => Some(format!(
            "the number of gates at once is a whole number from 0 to {}",
            u32::MAX
        )),
        "model" => Some(one_word_rule("a model")),
        "effort" => Some(known_efforts()),
        "pool" => Some(format!(
            "the pool setting is {}",
            PoolMode::ALL
                .map(|mode| format!("{:?}", mode.name()))
                .join(" or ")
        )),
        "codex" => Some(CODEX_FOR_BUILDS.to_owned()),
        "project_defaults" => Some(format!(
            "the project defaults are a login, which is blank or {}, whether the factory is on, \
             and a priority",
            secrets::LOGIN_RULE
        )),
        _ => None,
    }
}

const MERGES_THROUGH_ITS_QUEUE: &str = "This project merges through its queue.";
const CODEX_FOR_BUILDS: &str = "Choose a Codex model and an effort for builds.";

pub(super) fn codex_sent(
    sent: Option<&Value>,
    stored: Option<&AgentModel>,
    needs: &str,
    field: &str,
) -> Result<Option<AgentModel>, ApiError> {
    let sent = match sent {
        None => return Ok(stored.cloned()),
        Some(Value::Null) => return Ok(None),
        Some(sent) => sent,
    };
    let word = |key: &str| {
        sent[key]
            .as_str()
            .filter(|word| !word.trim().is_empty())
            .map(str::to_owned)
    };
    let (Some(model), Some(effort)) = (word("model"), word("effort")) else {
        return Err(unprocessable_field(needs.to_owned(), field));
    };
    let codex = AgentModel { model, effort };
    if stored == Some(&codex) {
        return Ok(Some(codex));
    }
    if one_word("model", &codex.model).is_err() {
        return Err(unprocessable_field(one_word_rule("a model"), field));
    }
    if !is_effort(&codex.effort) {
        return Err(unprocessable_field(known_efforts(), field));
    }
    Ok(Some(codex))
}

pub(super) fn known_efforts() -> String {
    let (last, rest) = EFFORTS.split_last().unwrap_or((&"", &[]));
    format!("an effort is one of {} or {last}", rest.join(", "))
}

fn fleet_field_refused(key: &str) -> ApiError {
    unprocessable_field(
        fleet_field_takes(key).unwrap_or_else(|| format!("{key} is not taken")),
        key,
    )
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FleetSettingsSaved {
    settings: FactorySettings,
}

async fn fleet_settings(State(view): State<Arc<View>>, body: Bytes) -> Result<Response, ApiError> {
    let mut sent: Map<String, Value> = read(&body)?;
    let Value::Object(mut fields) = to_json(&FactorySettings::default())? else {
        return Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the factory settings are not an object".to_owned(),
        ));
    };
    fields.insert("pool".to_owned(), to_json(&PoolMode::default())?);
    if let Some(pool) = sent.get("pool")
        && pool.as_str().and_then(PoolMode::parse).is_none()
    {
        return Err(fleet_field_refused("pool"));
    }
    let held = on_store(&view.store, |store| {
        Ok(store.settings()?.factory.unwrap_or_default())
    })
    .await?;
    let held_pool = held.pool;
    fields.insert("codex".to_owned(), Value::Null);
    let codex = codex_sent(
        sent.get("codex"),
        held.codex.as_ref(),
        CODEX_FOR_BUILDS,
        "codex",
    )?;
    sent.insert("codex".to_owned(), to_json(&codex)?);
    fields.insert("project_defaults".to_owned(), Value::Null);
    if sent.get("project_defaults").is_none_or(Value::is_null) {
        sent.insert("project_defaults".to_owned(), Value::Null);
    } else if let Some(defaults) = sent.get("project_defaults").and_then(Value::as_object) {
        let Value::Object(whole) = to_json(&ProjectDefaults::default())? else {
            return Err(fleet_field_refused("project_defaults"));
        };
        if defaults.len() != whole.len() || whole.keys().any(|key| !defaults.contains_key(key)) {
            return Err(fleet_field_refused("project_defaults"));
        }
    }
    sent.entry("pool")
        .or_insert_with(|| to_json(&held_pool).unwrap_or(Value::Null));
    if let Some(name) = sent.keys().find(|name| !fields.contains_key(*name)) {
        return Err(unprocessable(format!(
            "the factory settings have no field {name:?}"
        )));
    }
    let missing: Vec<&str> = fields
        .keys()
        .filter(|name| !sent.contains_key(*name))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(unprocessable(format!(
            "the factory settings are sent whole; this edit leaves out {}",
            missing.join(", ")
        )));
    }
    for key in fields.keys() {
        let alone = Value::Object(Map::from_iter([(key.clone(), sent[key].clone())]));
        if serde_json::from_value::<FactorySettings>(alone).is_err() {
            return Err(fleet_field_refused(key));
        }
    }
    let settings: FactorySettings = serde_json::from_value(Value::Object(sent))
        .map_err(|e| unprocessable(format!("the factory settings are not taken: {e}")))?;
    if one_word("model", &settings.model).is_err() {
        return Err(fleet_field_refused("model"));
    }
    if settings.effort != held.effort && !is_effort(&settings.effort) {
        return Err(fleet_field_refused("effort"));
    }
    if let Some(defaults) = &settings.project_defaults
        && !defaults.login.is_empty()
        && !secrets::is_login(&defaults.login)
    {
        return Err(fleet_field_refused("project_defaults"));
    }
    view.readable().await?;
    view.edit(Edit::SetFactory {
        settings: settings.clone(),
    })
    .await?;
    let settings = FactorySettings {
        project_defaults: settings.project_defaults.or(held.project_defaults),
        ..settings
    };
    view.answer_made(to_json(&FleetSettingsSaved { settings })?)
        .await
}

/// A project's factory setting as an edit sends it: whole, but for a login it may leave out.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectFactoryAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectEdit {
    on: bool,
    paused: bool,
    /// Absent, `null` or blank names none. Older clients send this one.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
    /// The logins in order. Absent, `null` or an empty list names none.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    logins: Option<Vec<String>>,
    /// Absent or `null` keeps the stored priority, so a client that does not know the field
    /// never resets it.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    priority: Option<Priority>,
    #[serde(default, rename = "arbiter")]
    #[cfg_attr(test, ts(optional))]
    _arbiter: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    director: Option<String>,
    #[serde(default, deserialize_with = "known_mode")]
    #[cfg_attr(test, ts(optional))]
    merge_queue: Option<MergeQueue>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    release_manager: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    machines: Option<Vec<MachineId>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    model: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    follows: Option<FollowsEdit>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "FollowsAsk"))]
#[serde(deny_unknown_fields)]
struct FollowsEdit {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    on: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    priority: Option<bool>,
}

fn known_mode<'de, D: Deserializer<'de>>(d: D) -> Result<Option<MergeQueue>, D::Error> {
    let Some(word) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    match word.as_str() {
        "off" => Ok(Some(MergeQueue::Off)),
        "press" => Ok(Some(MergeQueue::Press)),
        "auto" => Ok(Some(MergeQueue::Auto)),
        _ => Err(D::Error::unknown_variant(&word, &["off", "press", "auto"])),
    }
}

impl ProjectEdit {
    fn follows(&self) -> Follows {
        let sent = self.follows.unwrap_or_default();
        Follows {
            login: sent.login.unwrap_or_default(),
            on: sent.on.unwrap_or_default(),
            priority: sent.priority.unwrap_or_default(),
        }
    }

    fn keeps(&self) -> KeptFactory {
        let sent = self.follows.unwrap_or_default();
        KeptFactory {
            machines: self.machines.is_none(),
            director: self.director.is_none(),
            priority: self.priority.is_none(),
            logins: self
                .login
                .as_deref()
                .is_some_and(|login| !login.trim().is_empty()),
            model: self.model.is_none(),
            effort: self.effort.is_none(),
            follows: Follows {
                login: sent.login.is_none(),
                on: sent.on.is_none(),
                priority: sent.priority.is_none(),
            },
        }
    }

    fn queue_fields(&self) -> Vec<String> {
        let named = [
            (self.merge_queue.is_some(), ProjectFactory::MERGE_QUEUE),
            (
                self.release_manager.is_some(),
                ProjectFactory::RELEASE_MANAGER,
            ),
        ];
        let named = named.into_iter().filter(|(named, _)| *named);
        named.map(|(_, field)| field.to_owned()).collect()
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MergeQueueGate {
    open: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<String>>"))]
    waits_for: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    refused: Option<String>,
}

async fn merge_queue(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(held_project) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let held = settings.project_factory.get(&project);
    let logins = held.map(|held| held.logins.clone()).unwrap_or_default();
    let why_not = match queue_cannot_run(&view, &held_project.repo, logins).await? {
        QueueRuns::Unread if view.coordinator.acting().await? != view.peers.me() => None,
        QueueRuns::Unread => Some(entry::PROJECT_UNREAD.to_owned()),
        QueueRuns::No(why) => Some(why),
        QueueRuns::Yes => None,
    };
    let gate = MergeQueueGate {
        open: true,
        waits_for: queue_waits_for(&view).await?,
        refused: why_not.as_deref().map(entry::refused),
    };
    view.answer(to_json(&gate)?).await
}

enum QueueRuns {
    Yes,
    No(String),
    Unread,
}

async fn queue_waits_for(view: &View) -> Result<Vec<String>, ApiError> {
    let me = view.peers.me();
    let behind = on_store(&view.store, move |store| {
        store.names_behind(me, MERGE_QUEUE_SINCE)
    });
    Ok(behind.await?)
}

async fn queue_cannot_run(
    view: &View,
    repo: &str,
    logins: Vec<String>,
) -> Result<QueueRuns, ApiError> {
    let github = view.github.clone();
    let repo = github_repo(repo);
    let read = blocking(move || {
        let repo = repo?;
        let tracker = github.as_ref().and_then(|github| github(&repo, &logins))?;
        Some(entry::project(&*tracker, &repo).map(drop))
    });
    Ok(match read.await? {
        None => QueueRuns::Unread,
        Some(Ok(())) => QueueRuns::Yes,
        Some(Err(stopped)) => QueueRuns::No(stopped.why),
    })
}

async fn project_factory(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let edit: ProjectEdit = read(&body)?;
    let keeps = edit.keeps();
    let follows = edit.follows();
    let fields = edit.queue_fields();
    if edit.login.is_some() && edit.logins.is_some() {
        return Err(unprocessable_field(
            "send either login or logins, not both: name the logins in logins".to_owned(),
            rules::field::LOGINS,
        ));
    }
    let given_director = edit.director.as_deref().map(str::trim);
    if given_director.is_some_and(|director| !director.is_empty() && !secrets::is_login(director)) {
        return Err(unprocessable_field(
            format!("a director login is {}", secrets::LOGIN_RULE),
            rules::field::DIRECTOR,
        ));
    }
    let names_logins = edit.logins.is_some() || edit.login.is_some();
    let mut named: Vec<String> = Vec::new();
    for login in edit.logins.into_iter().flatten().chain(edit.login) {
        let login = login.trim();
        if login.is_empty() {
            continue;
        }
        if !secrets::is_login(login) {
            return Err(unprocessable_field(
                format!("a login is {}", secrets::LOGIN_RULE),
                rules::field::LOGINS,
            ));
        }
        if !secrets::lists_login(&named, login) {
            named.push(login.to_owned());
        }
    }
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(held_project) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let refused_url = || {
        unprocessable_field(
            format!(
                "the factory of {:?} cannot be turned on: its repo URL does not start \
                 {GITHUB_WEB} and name a repo there, and a factory reaches GitHub only over HTTPS",
                held_project.name
            ),
            rules::field::ON,
        )
    };
    let held = settings.project_factory.get(&project).cloned();
    let held = held.unwrap_or_default();
    if let Some(model) = edit.model.as_deref()
        && !model.is_empty()
        && one_word("model", model).is_err()
    {
        return Err(fleet_field_refused("model"));
    }
    if let Some(effort) = edit.effort.as_deref()
        && !effort.is_empty()
        && effort != held.effort
        && !is_effort(effort)
    {
        return Err(fleet_field_refused("effort"));
    }
    let defaults = settings
        .factory
        .as_ref()
        .and_then(|fleet| fleet.project_defaults.as_ref());
    let follows_login = follows.login || (keeps.follows.login && held.follows.login);
    let followed_login = defaults
        .filter(|defaults| follows_login && !defaults.login.is_empty())
        .map(|defaults| defaults.login.clone());
    let mut default_login = None;
    let logins = match named {
        named if !named.is_empty() => named,
        _ if !edit.on => followed_login
            .filter(|_| !names_logins)
            .into_iter()
            .collect(),
        _ if let Some(login) = followed_login.filter(|_| follows.login || !held.on) => vec![login],
        _ => {
            // On with no login: only a turn-on takes one, the acting coordinator's default at
            // that moment (F4), which only that machine's secret store holds. So the edit is
            // decided there, against its copy as read now.
            let path = format!("/api/projects/{project}/factory");
            if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
                return Ok(answer);
            }
            if held.on {
                return Err(unprocessable_field(
                    format!(
                        "the factory of {:?} is on, and acts as its login: an edit of it names \
                         the login, as GET /api/factory gives it (a turn-on sent again after a \
                         lost answer finds the first one made)",
                        held_project.name
                    ),
                    rules::field::LOGINS,
                ));
            }
            if UnmetToBeOn::to_be_on(&held_project.repo, &[], held.on).repo {
                return Err(refused_url());
            }
            // Read through `secrets::try_github_default` and not `secrets::github_default`: it
            // tells a store that cannot be read (503) apart from one with no default (422),
            // which `github_default` takes for the same thing.
            let secrets = view.secrets.clone();
            match blocking(move || secrets::try_github_default(&*secrets)).await? {
                Ok(Some(login)) => {
                    default_login = Some(login.clone());
                    vec![login]
                }
                Ok(None) => {
                    // #376 names the settings page here; its control to store a token is #377.
                    return Err(unprocessable_field(
                        "no login was named and the coordinator names no default login: name \
                         the project's login, or set the coordinator's default with `foundryd \
                         github default <login>` or in Settings → Machines → the coordinator"
                            .to_owned(),
                        rules::field::LOGINS,
                    ));
                }
                Err(_) => {
                    return Err(ApiError::Rejected(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "the coordinator's secret store could not be read, so its default login \
                         is not known and nothing was done"
                            .to_owned(),
                    ));
                }
            }
        }
    };
    let mut factory = ProjectFactory {
        on: edit.on,
        logins,
        paused: edit.paused,
        arbiter: held.arbiter.clone(),
        director: given_director.unwrap_or_default().to_owned(),
        priority: edit.priority.unwrap_or_default(),
        merge_queue: edit.merge_queue.unwrap_or_default(),
        release_manager: edit.release_manager.unwrap_or_default(),
        machines: edit.machines.into_iter().flatten().collect(),
        model: edit.model.unwrap_or_default(),
        effort: edit.effort.unwrap_or_default(),
        follows,
        ..ProjectFactory::default()
    };
    if default_login.is_some() && defaults.is_some_and(|defaults| defaults.login.is_empty()) {
        factory.follows.login = false;
    }
    fill_unnamed(&settings, &project, &mut factory, &keeps);
    let missing = UnmetToBeOn::to_be_on(&held_project.repo, &factory.logins, held.on);
    if factory.on && missing.repo {
        return Err(refused_url());
    }
    if factory.on && missing.login {
        return Err(unprocessable_field(
            format!(
                "the factory of {:?} cannot be on with no login: the project follows a default \
                 login that is blank",
                held_project.name
            ),
            rules::field::LOGINS,
        ));
    }
    let queue = held.queue_with(&factory, &fields);
    let mut factory = factory.with_queue(queue);
    if !factory.merge_queue.is_off() && factory.merge_queue != held.merge_queue {
        let refused = |why: String| unprocessable_field(why, rules::field::MERGE_QUEUE);
        if let Some(why) = entry::waits_for(&queue_waits_for(&view).await?) {
            return Err(refused(why));
        }
        let path = format!("/api/projects/{project}/factory");
        if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
            return Ok(answer);
        }
        let logins = match factory.logins.is_empty() {
            true => held.logins.clone(),
            false => factory.logins.clone(),
        };
        match queue_cannot_run(&view, &held_project.repo, logins).await? {
            QueueRuns::Yes => {}
            QueueRuns::No(why) => return Err(refused(entry::refused(&why))),
            QueueRuns::Unread => return Err(refused(entry::refused(entry::PROJECT_UNREAD))),
        }
    }
    let (director, logins) = (&factory.director, &factory.logins);
    let director_changed = *director != held.director;
    let logins_changed = !secrets::same_logins(&held.logins, logins);
    if !director.is_empty() {
        let refused = |reason: DirectorRefusal| {
            unprocessable_field(
                format!(
                    "the factory setting of {:?} was not saved: {reason}",
                    held_project.name
                ),
                rules::field::DIRECTOR,
            )
        };
        if director_changed {
            if let Some(reason) = director_refusal(director, logins, &[]) {
                return Err(refused(reason));
            }
        } else if logins_changed
            && let Some(login) = logins
                .iter()
                .find(|login| login.eq_ignore_ascii_case(director))
        {
            return Err(refused(DirectorRefusal::FactoryLogin(login.clone())));
        }
        if director_changed {
            let github = view.github.clone();
            let repo = github_repo(&held_project.repo);
            let readers = logins.clone();
            let read = blocking(move || {
                let repo = repo?;
                let tracker = github.as_ref().and_then(|github| github(&repo, &readers))?;
                config::instructors(&*tracker, &repo).ok()?.ok()
            })
            .await?;
            let Some(instructors) = read else {
                return Err(unprocessable_field(
                    "The instructors in .dw/config.yml could not be read, so the Director login \
                     was not saved."
                        .to_owned(),
                    rules::field::DIRECTOR,
                ));
            };
            if let Some(reason) = director_refusal(director, logins, &instructors) {
                return Err(refused(reason));
            }
        }
    }
    if let Some(unknown) = factory
        .machines
        .iter()
        .find(|machine| !held.machines.contains(machine) && settings.machine(**machine).is_none())
    {
        return Err(unprocessable_field(
            format!(
                "the factory setting of {:?} was not saved: {unknown} is not a machine of this \
                 fleet",
                held_project.name
            ),
            rules::field::MACHINES,
        ));
    }
    view.readable().await?;
    let stamp = view
        .edit(Edit::SetProjectFactory {
            project,
            factory: factory.clone(),
            fields: fields.clone(),
            keeps,
        })
        .await?;
    let keys = [
        SettingKey::ProjectFactory(project),
        SettingKey::ProjectQueue(project),
    ];
    if let Some(mut held) = view.held_since(&keys, stamp).await {
        if let Some(stored) = held.project_factory.remove(&project) {
            let queue_key = StampKey::Setting(SettingKey::ProjectQueue(project));
            let brought_the_queue = held.stamps.get(&queue_key).is_some_and(|at| *at >= stamp);
            factory = if brought_the_queue {
                stored
            } else {
                let queue = stored.queue_with(&factory, &fields);
                stored.with_queue(queue)
            };
        }
    } else if let Some(held) = view.held_after_save().await {
        fill_unnamed(&held, &project, &mut factory, &keeps);
        let ours = held.project_factory.get(&project).cloned();
        let queue = ours.unwrap_or_default().queue_with(&factory, &fields);
        factory = factory.with_queue(queue);
    }
    // A login is no secret, but it is hidden like any string while the store reads, and is given in
    // the clear when the rest of the answer is unreadable.
    let default_login = default_login.filter(|login| secrets::is_login(login));
    let saved = ProjectFactorySaved {
        factory: to_json(&factory.with_legacy_login())?,
        default_login,
    };
    let (value, unreadable) = view.shown(to_json(&saved)?).await;
    let value = if unreadable {
        to_json(&ProjectFactorySaved {
            factory: all_unreadable(saved.factory),
            default_login: saved.default_login,
        })?
    } else {
        value
    };
    Ok(Json(to_json(&Written { value, unreadable })?).into_response())
}

/// `host:vims` as an edit sends it: every field, whole.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VimsEdit {
    login: String,
    vcpu_limit: u32,
    #[serde(default)]
    relay: Option<bool>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct HostSettingsSaved {
    settings: HostSettings,
}

async fn vims_settings(State(view): State<Arc<View>>, body: Bytes) -> Result<Response, ApiError> {
    let sent: VimsEdit = read_fields(&body, "login, vcpu_limit and an optional relay")?;
    // The login is never echoed: it may be a token pasted in its place.
    let login = sent.login.trim();
    if !login.is_empty() && !secrets::is_login(login) {
        return Err(unprocessable_field(
            format!(
                "the Vims login is a GitHub login, which is {}; leave it blank for none",
                secrets::LOGIN_RULE
            ),
            rules::field::LOGIN,
        ));
    }
    if sent.vcpu_limit < 1 {
        return Err(unprocessable_field(
            "the Vims vCPU limit is at least 1".to_owned(),
            rules::field::VCPU_LIMIT,
        ));
    }
    let relay = match sent.relay {
        Some(relay) => relay,
        None => on_store(&view.store, |store| store.settings())
            .await
            .map(|held| rules::relay(&held))?,
    };
    let settings = VimsSettings {
        login: login.to_owned(),
        vcpu_limit: sent.vcpu_limit,
        relay,
    };
    view.readable().await?;
    view.edit(Edit::SetHost {
        settings: HostSettings::Vims(settings.clone()),
    })
    .await?;
    view.answer_made(to_json(&HostSettingsSaved {
        settings: HostSettings::Vims(settings),
    })?)
    .await
}

/// A project's host setting as an edit sends it: whole, but for a login it may leave out.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectHostAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectHostEdit {
    kind: String,
    on: bool,
    paused: bool,
    template: String,
    gate_template: String,
    /// Absent names none; the coordinator writes the login, and refuses one it would not write.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ProjectHostSaved {
    host: ProjectHost,
}

async fn project_host(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let sent: ProjectHostEdit = read_fields(
        &body,
        "kind, on, paused, template, gate_template and an optional login",
    )?;
    let Ok(kind) = sent.kind.parse::<HostKind>() else {
        return Err(unprocessable_field(
            "the kind is not a host kind this build knows".to_owned(),
            rules::field::KIND,
        ));
    };
    let settings = on_store(&view.store, |store| store.settings()).await?;
    if settings.project(project).is_none() {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    }
    // The coordinator writes the login, so the edit is made there and answered with the setting
    // as it stored it.
    let path = format!("/api/projects/{project}/host");
    if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
        return Ok(answer);
    }
    let template = sent.template.trim().to_owned();
    let gate_template = sent.gate_template.trim().to_owned();
    let options = match kind {
        HostKind::Vims => HostOptions::Vims(VimsOptions {
            template,
            gate_template,
        }),
    };
    let mut host = ProjectHost {
        on: sent.on,
        paused: sent.paused,
        login: sent
            .login
            .map(|login| login.trim().to_owned())
            .unwrap_or_default(),
        options,
    };
    view.readable().await?;
    let stamp = view
        .edit(Edit::SetProjectHost {
            project,
            host: host.clone(),
        })
        .await?;
    let held = view
        .held_since(&[SettingKey::ProjectHost(project)], stamp)
        .await;
    if let Some(mut held) = held
        && let Some(stored) = held.project_host.remove(&project)
    {
        host = stored;
    }
    view.answer_made(to_json(&ProjectHostSaved { host })?).await
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

/// The Factory view's routes, served for one or more machines on loopback ports over peers
/// linked in memory, and called the way the UI calls them.
#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "factory/tests/view_tests.rs"]
mod view_tests;
