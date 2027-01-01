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
    CouncilSettleRecord, FactorySettings, FactoryStatus, ProjectFactory, RunId,
};
use foundry_proto::factory::{GivenAnswer, ResumeAsker, RunEvent};
use foundry_proto::ids::{MachineId, ProjectId, SessionId};
use foundry_proto::messages::COUNCIL_SETTLE_SINCE;
use foundry_proto::settings::{Edit, SettingKey, SharedSettings, Stamp, StampKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::actions::conflict;
use super::carry;
use super::hidden::{self, all_unreadable};
use super::{
    ApiError, blocking, edit_status, no_route, on_store, parse_id, unprocessable,
    unprocessable_field, unread_body,
};
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::factory::config;
use crate::factory::council;
use crate::factory::github::{FactoryIdentity, Hiding, Hosts, TrackerError};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::steps::CouncilKind;
use crate::factory::messages::BODY_LIMIT;
use crate::factory::runs::answering;
use crate::factory::runs::progress::read_progress;
use crate::factory::runs::resumed::{self, Asking, NotAsked};
use crate::factory::runs::stop::{self, StopAnswer};
use crate::factory::runs::{RunError, council_stopped};
use crate::factory::vims::admission::{self, Asker, ROOM_PATH, RoomAsk};
use crate::factory::vims::relay::Relay;
use crate::factory::vims::relay::keyboard::{self, TakeOver};
use crate::factory::worker::{CouncilFindingHeld, CouncilFindingState, Guard};
use crate::factory::{ActingCoordinator, Leased, Leases, github_repo, status};
use crate::lock::lock;
use crate::secrets::{self, Secrets, redact};
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::{Answer, CARRIED, CallError};

mod queue;
mod settings;
mod worker;

use queue::{
    issue_director_close, issue_director_comment, issue_labels, issue_state_label, merge_run,
    pull_run, queue_note, queue_run, queue_try_again, resolve_conflicts_run,
};
pub(super) use settings::{codex_sent, known_efforts};
use settings::{fleet_settings, merge_queue, project_factory, project_host, vims_settings};

#[cfg(test)]
pub(crate) use queue::ReadyPull;
#[cfg(test)]
#[cfg(not(macos_check))]
use settings::{CODEX_FOR_BUILDS, fleet_field_takes};
#[cfg(test)]
pub(crate) use settings::{
    FleetSettingsSaved, HostSettingsSaved, MergeQueueGate, ProjectEdit, ProjectHostEdit,
    ProjectHostSaved,
};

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

pub type Github = Arc<dyn Fn(&str, &[String]) -> Option<Hosts> + Send + Sync>;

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
            "/api/projects/{id}/issues/{issue}/state-label",
            post(issue_state_label),
        )
        .route("/api/projects/{id}/merge-queue/note", post(queue_note))
        .route(
            "/api/projects/{id}/issues/{issue}/director-comment",
            post(issue_director_comment),
        )
        .route(
            "/api/projects/{id}/issues/{issue}/director-close",
            post(issue_director_close),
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

pub(super) async fn copy_since(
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

pub(super) async fn settings_after_save(store: &Arc<Mutex<Store>>) -> Option<SharedSettings> {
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
pub(super) const COPY_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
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
    #[serde(default, rename = "director")]
    _director: bool,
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
        |hosts, repo| {
            let tracker = hosts.code.as_ref();
            let branch = tracker.default_branch(repo)?;
            let head = tracker.branch_tip(repo, &branch)?;
            Ok(config::read_at(tracker, repo, &branch, &head)?)
        },
    )
    .await?;
    let why = match config {
        Ok(config) if config.review == config::Review::Council || config.follows_the_gate() => {
            return Ok(());
        }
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
        return Err(ApiError::NoLease(format!(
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
        Some(_) => Err(ApiError::NoLease(format!(
            "this machine's status says it holds the lease of {repo}, but it no longer does, \
             so {not_done}; try again once the lease is held"
        ))),
        None => Err(ApiError::NoLease(format!(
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
            let hosts = github?(of.repo(), &logins)?;
            let bots = bot
                .and_then(|bot| bot(of.parts().owner))
                .into_iter()
                .collect();
            let identity = FactoryIdentity { logins, bots };
            Some((Box::new(Hiding::new(hosts, hider)), identity))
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
    work: impl FnOnce(&Hosts, &str) -> Result<T, Refused> + Send + 'static,
) -> Result<T, ApiError> {
    let logins = logins_of(settings, project);
    let github = view.github.clone();
    let looked = repo.to_owned();
    let worked = blocking(move || {
        github
            .as_ref()
            .and_then(|github| github(&looked, &logins))
            .map(|hosts| work(&hosts, &looked))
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

fn ledger_here(view: &View, generation: u64) -> Ledger {
    Ledger::new(
        view.store.clone(),
        view.peers.me(),
        generation,
        view.ledger_hide(),
    )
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

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

/// The Factory view's routes, served for one or more machines on loopback ports over peers
/// linked in memory, and called the way the UI calls them.
#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "factory/tests/view_tests.rs"]
mod view_tests;
