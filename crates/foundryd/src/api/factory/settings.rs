use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use foundry_proto::factory::{
    AgentModel, FactorySettings, Follows, HostKind, HostOptions, HostSettings, MergeQueue,
    POLL_SECONDS_MAX, POLL_SECONDS_MIN, PoolMode, Priority, ProjectDefaults, ProjectFactory,
    ProjectHost, VimsOptions, VimsSettings,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::messages::{BUILDER_SINCE, DIRECTOR_RESPONSES_SINCE, MERGE_QUEUE_SINCE};
use foundry_proto::settings::{
    CouncilGate, DirectorResponses, EFFORTS, Edit, KeptFactory, SettingKey, StampKey, is_effort,
};
use foundry_proto::tracker::{Tickets, TrackerConnection};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::{
    ProjectFactorySaved, View, Written, one_word, one_word_rule, read, read_fields, to_json,
};
use crate::api::council_settings::refuse_until_ready;
use crate::api::hidden::all_unreadable;
use crate::api::{ApiError, blocking, on_store, parse_id, unprocessable, unprocessable_field};
use crate::coordinator::{fill_unnamed, responses_wait};
use crate::factory::config::{self, DirectorRefusal, director_refusal};
use crate::factory::queue::entry;
use crate::factory::vims::rules;
use crate::factory::{UnmetToBeOn, github_repo};
use crate::git_auth::GITHUB_WEB;
use crate::secrets;

pub(super) fn fleet_field_takes(key: &str) -> Option<String> {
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

pub(super) const CODEX_FOR_BUILDS: &str = "Choose a Codex model and an effort for builds.";

const GATE_NOT_YET: &str = "The council's gate cannot be turned on in this version yet.";

fn council_gate(sent: Option<&str>) -> Result<Option<CouncilGate>, ApiError> {
    let refused = match sent {
        None | Some("") => return Ok(None),
        Some("off") => return Ok(Some(CouncilGate::Off)),
        Some("advises") => return Ok(Some(CouncilGate::Advises)),
        Some("decides") => GATE_NOT_YET,
        Some(_) => "The council's gate is off, advises or decides, or blank to follow the default.",
    };
    Err(unprocessable_field(
        refused.to_owned(),
        rules::field::COUNCIL_GATE,
    ))
}

pub(in crate::api) fn codex_sent(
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

pub(in crate::api) fn known_efforts() -> String {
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

pub(super) async fn fleet_settings(
    State(view): State<Arc<View>>,
    body: Bytes,
) -> Result<Response, ApiError> {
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

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectFactoryAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectEdit {
    on: bool,
    paused: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    logins: Option<Vec<String>>,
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
    builder: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    follows: Option<FollowsEdit>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    tracker: Option<TrackerConnection>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    council_gate: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    director_responses: Option<ResponsesEdit>,
}

#[derive(Clone, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "DirectorResponsesAsk"))]
#[serde(deny_unknown_fields)]
struct ResponsesEdit {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    needs_info: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    stuck_retry: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    disputed_finding: Option<String>,
}

impl ResponsesEdit {
    fn read(&self) -> Result<(DirectorResponses, Vec<String>), ApiError> {
        let responses = DirectorResponses {
            needs_info: response("needs_info", self.needs_info.as_deref(), &["off", "draft"])?,
            stuck_retry: response(
                "stuck_retry",
                self.stuck_retry.as_deref(),
                &["off", "draft", "send"],
            )?,
            disputed_finding: response(
                "disputed_finding",
                self.disputed_finding.as_deref(),
                &["off", "rule"],
            )?,
        };
        let sent = [
            (&self.needs_info, ProjectFactory::RESPONSE_NEEDS_INFO),
            (&self.stuck_retry, ProjectFactory::RESPONSE_STUCK_RETRY),
            (
                &self.disputed_finding,
                ProjectFactory::RESPONSE_DISPUTED_FINDING,
            ),
        ];
        let sent = sent.into_iter().filter(|(word, _)| word.is_some());
        Ok((responses, sent.map(|(_, name)| name.to_owned()).collect()))
    }
}

fn response<T: DeserializeOwned>(
    kind: &str,
    sent: Option<&str>,
    words: &[&str],
) -> Result<Option<T>, ApiError> {
    let Some(word) = sent.filter(|word| !word.is_empty()) else {
        return Ok(None);
    };
    let known = words.contains(&word);
    let read = known.then(|| serde_json::from_value(Value::from(word)).ok());
    read.flatten().map(Some).ok_or_else(|| {
        let (last, rest) = words.split_last().unwrap_or((&"", &[]));
        unprocessable_field(
            format!(
                "A project's {kind} is {} or {last}, or blank to follow the default.",
                rest.join(", ")
            ),
            rules::field::DIRECTOR_RESPONSES,
        )
    })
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

    pub(super) fn keeps(&self) -> KeptFactory {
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
            builder: self.builder.is_none(),
            follows: Follows {
                login: sent.login.is_none(),
                on: sent.on.is_none(),
                priority: sent.priority.is_none(),
            },
            council_gate: self.council_gate.is_none(),
        }
    }

    pub(super) fn queue_fields(&self) -> Vec<String> {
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

pub(super) async fn merge_queue(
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
        waits_for: waits_for(&view, MERGE_QUEUE_SINCE).await?,
        refused: why_not.as_deref().map(entry::refused),
    };
    view.answer(to_json(&gate)?).await
}

enum QueueRuns {
    Yes,
    No(String),
    Unread,
}

async fn waits_for(view: &View, since: u16) -> Result<Vec<String>, ApiError> {
    let me = view.peers.me();
    let behind = on_store(&view.store, move |store| store.names_behind(me, since));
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
        let hosts = github.as_ref().and_then(|github| github(&repo, &logins))?;
        Some(entry::project(&*hosts.code, &repo).map(drop))
    });
    Ok(match read.await? {
        None => QueueRuns::Unread,
        Some(Ok(())) => QueueRuns::Yes,
        Some(Err(stopped)) => QueueRuns::No(stopped.why),
    })
}

fn whose_tickets_only(
    held: Option<&TrackerConnection>,
    sent: &TrackerConnection,
) -> Result<(), ApiError> {
    let refused = |why: &str| unprocessable_field(why.to_owned(), rules::field::TRACKER);
    if sent.tickets == Tickets::Unknown {
        return Err(refused(
            "whose tickets a project takes is me, people or everyone",
        ));
    }
    let same = held.is_some_and(|held| {
        let sent = sent.clone().with_tickets(held.tickets.clone());
        sent == *held
    });
    if same {
        return Ok(());
    }
    Err(refused(
        "a tracker cannot be connected yet: only whose tickets a connected project takes can be \
         changed here",
    ))
}

pub(super) async fn project_factory(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let edit: ProjectEdit = read(&body)?;
    let keeps = edit.keeps();
    let follows = edit.follows();
    let mut fields = edit.queue_fields();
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
    let council_gate = council_gate(edit.council_gate.as_deref())?;
    let (director_responses, sent) = edit.director_responses.unwrap_or_default().read()?;
    fields.extend(sent);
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
    if council_gate == Some(CouncilGate::Advises) && held.council_gate != council_gate {
        refuse_until_ready(
            &view.store,
            view.peers.me(),
            &settings.council,
            &settings,
            rules::field::COUNCIL_GATE,
        )
        .await?;
    }
    if let Some(sent) = &edit.tracker {
        whose_tickets_only(held.tracker.as_ref(), sent)?;
        fields.push(ProjectFactory::TRACKER_TICKETS.to_owned());
    }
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
            let secrets = view.secrets.clone();
            match blocking(move || secrets::try_github_default(&*secrets)).await? {
                Ok(Some(login)) => {
                    default_login = Some(login.clone());
                    vec![login]
                }
                Ok(None) => {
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
        builder: edit.builder.unwrap_or_default(),
        follows,
        tracker: edit.tracker,
        council_gate,
        director_responses,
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
    factory.tracker = held.tracker_with(&factory, &fields);
    factory.director_responses = held.responses_with(&factory, &fields);
    if held.sets_response(factory.director_responses) {
        let behind = waits_for(&view, DIRECTOR_RESPONSES_SINCE).await?;
        if let Some(why) = responses_wait(&behind, &held_project.name) {
            return Err(unprocessable_field(why, rules::field::DIRECTOR_RESPONSES));
        }
    }
    if !factory.merge_queue.is_off() && factory.merge_queue != held.merge_queue {
        let refused = |why: String| unprocessable_field(why, rules::field::MERGE_QUEUE);
        if let Some(why) = entry::waits_for(&waits_for(&view, MERGE_QUEUE_SINCE).await?) {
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
    if !factory.builder.is_empty()
        && factory.builder != held.builder
        && let Some(why) = entry::waits_for(&waits_for(&view, BUILDER_SINCE).await?)
    {
        return Err(unprocessable_field(why, rules::field::BUILDER));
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
                let hosts = github.as_ref().and_then(|github| github(&repo, &readers))?;
                config::instructors(&*hosts.code, &repo).ok()?.ok()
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
        let ours = ours.unwrap_or_default();
        let queue = ours.queue_with(&factory, &fields);
        factory.tracker = ours.tracker_with(&factory, &fields);
        factory.director_responses = ours.responses_with(&factory, &fields);
        factory = factory.with_queue(queue);
    }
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

pub(super) async fn vims_settings(
    State(view): State<Arc<View>>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: VimsEdit = read_fields(&body, "login, vcpu_limit and an optional relay")?;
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

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectHostAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectHostEdit {
    kind: String,
    on: bool,
    paused: bool,
    template: String,
    gate_template: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ProjectHostSaved {
    host: ProjectHost,
}

pub(super) async fn project_host(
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
