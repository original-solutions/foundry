//! Adds, renames and removes projects through the acting coordinator, as every shared-settings
//! change goes, so each shows on every machine, and reads and proposes a project's factory config.
//!
//! - `POST /api/projects` `{name, repo, id?, login?, check?}`: adds a project with its name and repo trimmed,
//!   `201 {id}`, under the id the caller sent, else a new one, so a late retry sends the same edit
//!   and cannot make a second project; one that finds it held, same name, repo and login, answers `201`
//!   and sends nothing. A name blank or over [`NAME_AT_MOST`] characters, or a repo blank or
//!   holding whitespace or a NUL, or with `check` unreadable here as the added project would read it, is `422`, as is a `login` that is no GitHub login or whose repo is not on github.com. A name another project has in any case, or an id held
//!   under another name or repo, is `409`.
//! - `POST /api/projects/{id}/rename` `{name}`: gives it the trimmed name under the same id and
//!   repo, `204`, also for its own name in any case. A name add refuses is `422` as add answers it;
//!   another project's name is `409` naming it. An unknown id is `404` as remove answers it.
//! - `POST /api/projects/{id}/remove`: removes a project, `204`. An unknown id is `404`. A project
//!   a live workspace this machine knows of, from any machine, was made from is `409`, naming each
//!   such workspace.
//! - [`config_router`]: `GET /api/projects/{id}/factory-config` reads `.dw/config.yml` at the
//!   default branch's tip; `POST` `{text, head}` proposes it as a pull request from a new
//!   `foundry/config-<unix seconds>` branch, never writing the default branch, both on the acting
//!   coordinator as the project's first factory login (`POST .../read` carries a read).
//!
//! Each checks this machine's store first and sends nothing when it refuses; the acting coordinator
//! checks the name, live workspaces and a removed project again as it numbers the edit
//! ([`crate::coordinator`]), `409` too. Only this machine checks an id another project holds. A
//! remove lands when no machine holds the record of a workspace being made, and a split fleet holds
//! neither rule; the rest answer through [`ApiError`]. No project answer names a repo
//! ([`redact`](crate::secrets::redact)), except a failed download's reason; a factory config answer can, in the opened pull request's
//! url and in GitHub's failure text, every stored secret hidden.

use std::sync::{Arc, Mutex};

use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{CouncilGate, Edit, Project, SharedSettings};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use super::actions::{conflict, unprocessable_field};
use super::{
    ApiError, Body, acting_elsewhere, answered, created, not_carried, on_store, parse_id,
    unprocessable,
};
use crate::attention::{Retrier, no_answer};
use crate::coordinator::{Coordinator, holding, numbered};
use crate::factory::config::{self, ConfigErrors};
use crate::factory::github::read::MAX_FILE_BYTES;
use crate::factory::github::{CodeHost, TrackerError};
use crate::factory::{github_path, github_repo};
use crate::git_auth::REPO_URL_SHAPE;
use crate::secrets::{LOGIN_RULE, is_login, redact};
use crate::store::Store;
use crate::sync::Peers;
use crate::sync::call::CallError;
use crate::workspaces::{RepoRead, WorkspaceError, Workspaces};

/// The most characters a project's name holds.
pub const NAME_AT_MOST: usize = 100;

/// What the project routes act on: the coordinator that sends each edit and the store whose
/// settings and workspaces say whether to send it.
struct Projects {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    reader: RepoReader,
}

pub type RepoReader =
    Arc<dyn Fn(ProjectId, SharedSettings) -> BoxFuture<'static, RepoRead> + Send + Sync>;

const UNREAD: &str = "Foundry could not read that repo from this machine. Check the address for a typo. If the repo is private, git on this machine needs a login that can read it, such as the one `gh auth login` makes.";

fn unread_with(name: &str) -> String {
    format!(
        "Foundry could not read that repo from this machine. Check the address for a typo, and \
         that the token can read the repo. {}",
        crate::workspaces::used_stored_token(name)
    )
}

fn unchecked_for(host: &str) -> String {
    format!(
        "Foundry could not read the tokens this machine stores for {host}, so it did not check \
         that repo. The foundryd log on this machine says why."
    )
}

fn unread_by(login: &str) -> String {
    format!(
        "Foundry could not read that repo from this machine. A new project on GitHub uses the \
         login `{login}`: check the address for a typo, and that this machine holds a token for \
         `{login}` that can read the repo."
    )
}

/// `POST /api/projects`, `POST /api/projects/{id}/remove` and `.../rename`. The caller guards
/// them as it guards the rest of the API.
pub fn router(
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    reader: RepoReader,
) -> Router {
    Router::new()
        .route("/api/projects", post(add))
        .route("/api/projects/{id}/remove", post(remove))
        .route("/api/projects/{id}/rename", post(rename))
        .with_state(Arc::new(Projects {
            coordinator,
            store,
            reader,
        }))
}

pub fn download_router(workspaces: Arc<Workspaces>) -> Router {
    Router::new()
        .route("/api/projects/{id}/download", post(download))
        .with_state(workspaces)
}

async fn download(
    State(workspaces): State<Arc<Workspaces>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    workspaces
        .download(project)
        .await
        .map(|()| StatusCode::OK)
        .map_err(|error| match *error {
            WorkspaceError::UnknownProject(_) => ApiError::NotFound(error.to_string()),
            _ => ApiError::Rejected(StatusCode::BAD_GATEWAY, error.to_string()),
        })
}

#[derive(Deserialize)]
struct Add {
    name: String,
    repo: String,
    id: Option<ProjectId>,
    login: Option<String>,
    #[serde(default)]
    check: bool,
}

async fn add(
    State(projects): State<Arc<Projects>>,
    Body(add): Body<Add>,
) -> Result<Response, ApiError> {
    let (name, repo) = (project_name(&add.name)?, add.repo.trim());
    if repo.is_empty() {
        return Err(unprocessable("a project needs a repo URL".to_owned()));
    }
    if repo.contains(|c: char| c.is_whitespace() || c == '\0') {
        return Err(unprocessable(
            "a repo URL holds no spaces, tabs, line breaks or NULs".to_owned(),
        ));
    }
    let login = add.login.as_deref().map(str::trim);
    if let Some(login) = login {
        login_fits(login, repo)?;
    }
    let settings = on_store(&projects.store, |store| store.settings()).await?;
    let id = add.id.unwrap_or_else(ProjectId::random);
    // The caller's own add, sent again after it landed: the same answer, and nothing sent.
    if let Some(held) = settings.project(id) {
        let same_login = match (held.login.as_deref(), login) {
            (Some(held), Some(login)) => held.eq_ignore_ascii_case(login),
            (held, login) => held == login,
        };
        if held.name == name && held.repo == repo && same_login {
            return Ok(created(id));
        }
        return Err(conflict(format!(
            "a project with the id {id} already exists"
        )));
    }
    if let Some(held) = settings.project_named(name) {
        return Err(conflict(format!(
            "a project named {:?} already exists",
            held.name
        )));
    }
    let project = Project {
        id,
        name: name.to_owned(),
        repo: repo.to_owned(),
        login: login.map(str::to_owned),
    };
    let adds = Edit::SetProject { project };
    if add.check {
        let added = numbered(&settings, &adds, MachineId::random());
        match (projects.reader)(id, added).await {
            RepoRead::Read => {}
            RepoRead::NotByGit => return Err(unprocessable_field(UNREAD.to_owned(), "repo")),
            RepoRead::NotByLogin(login) => {
                return Err(unprocessable_field(unread_by(&login), "repo"));
            }
            RepoRead::NotByStoredToken(name) => {
                return Err(unprocessable_field(unread_with(&name), "repo"));
            }
            RepoRead::StoredTokensUnread(host) => {
                return Err(unprocessable_field(unchecked_for(&host), "repo"));
            }
        }
    }
    edit(&projects, adds).await?;
    Ok(created(id))
}

async fn remove(
    State(projects): State<Arc<Projects>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "project", ProjectId)?;
    let (settings, live) = on_store(&projects.store, move |store| {
        Ok((store.settings()?, holding(store, id)?))
    })
    .await?;
    let Some(project) = settings.project(id) else {
        return Err(ApiError::NotFound(format!("no project {id} here")));
    };
    let names: Vec<String> = live
        .iter()
        .map(|w| {
            let machine = settings.machine_name(w.owner);
            format!("{:?} on {machine}", w.body.name)
        })
        .collect();
    if !names.is_empty() {
        return Err(conflict(format!(
            "{} still has live workspaces: {}; archive them first: type each name in Jump to anything and choose Archive",
            project.name,
            names.join(", ")
        )));
    }
    edit(&projects, Edit::RemoveProject { id }).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
struct Rename {
    name: String,
}

async fn rename(
    State(projects): State<Arc<Projects>>,
    Path(id): Path<String>,
    Body(rename): Body<Rename>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "project", ProjectId)?;
    let settings = on_store(&projects.store, |store| store.settings()).await?;
    let Some(held) = settings.project(id) else {
        return Err(ApiError::NotFound(format!("no project {id} here")));
    };
    let name = project_name(&rename.name)?;
    if let Some(other) = settings.project_named(name).filter(|p| p.id != id) {
        return Err(conflict(format!(
            "a project named {:?} already exists",
            other.name
        )));
    }
    if held.name != name {
        let project = Project {
            id,
            name: name.to_owned(),
            repo: held.repo.clone(),
            login: held.login.clone(),
        };
        edit(&projects, Edit::SetProject { project }).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn login_fits(login: &str, repo: &str) -> Result<(), ApiError> {
    if !is_login(login) {
        return Err(unprocessable(format!("a GitHub login is {LOGIN_RULE}")));
    }
    if github_path(repo).and_then(|_| github_repo(repo)).is_none() {
        return Err(unprocessable(format!(
            "a project with a GitHub login needs a repo URL like {REPO_URL_SHAPE}"
        )));
    }
    Ok(())
}

fn project_name(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(unprocessable("a project needs a name".to_owned()));
    }
    if name.chars().count() > NAME_AT_MOST {
        return Err(unprocessable(format!(
            "a project's name is at most {NAME_AT_MOST} characters"
        )));
    }
    Ok(name)
}

/// Sends `edit` through the coordinator, answering a failure as a dismissal's is answered.
async fn edit(projects: &Projects, edit: Edit) -> Result<(), ApiError> {
    match projects.coordinator.edit(edit).await {
        Ok(_) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[derive(Clone)]
struct Configs {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    retrier: Arc<dyn Retrier>,
}

pub fn config_router(
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    retrier: Arc<dyn Retrier>,
) -> Router {
    Router::new()
        .route(
            "/api/projects/{id}/factory-config",
            get(read_config).post(propose_config),
        )
        .route("/api/projects/{id}/factory-config/read", post(read_config))
        .with_state(Configs {
            coordinator,
            store,
            peers,
            retrier,
        })
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FactoryConfig {
    text: String,
    head: String,
    branch: String,
    errors: Vec<ConfigProblem>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    arbiter_set: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    review_set: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<ConfigLimit>>"))]
    limits: Vec<ConfigLimit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<String>>"))]
    merge_notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    gate: Option<ConfigGate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    review: Option<config::Review>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ConfigGate {
    commands: usize,
    in_ci: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ConfigLimit {
    key: String,
    value: u64,
    default: bool,
}

fn limits_in_effect(limits: &config::Limits, set: &config::SetLimits) -> Vec<ConfigLimit> {
    limits
        .each()
        .into_iter()
        .map(|(key, value)| ConfigLimit {
            key: key.to_owned(),
            value,
            default: !set.contains(key),
        })
        .collect()
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ConfigProblem {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    field: Option<String>,
    message: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ConfigProposed {
    url: String,
    number: u64,
}

#[derive(Deserialize, Serialize)]
struct Proposal {
    text: String,
    head: String,
}

const CONFIG_MESSAGE: &str = "chore: update the factory config";

struct Target {
    gate: CouncilGate,
    repo: String,
    login: String,
}

enum Reached {
    Here(Arc<dyn CodeHost>),
    Carried(Response),
}

async fn read_config(
    State(configs): State<Configs>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let target = config_target(&configs, &id).await?;
    let path = format!("/api/projects/{id}/factory-config/read");
    let tracker = match reach(&configs, &headers, &target, &path, None).await? {
        Reached::Here(tracker) => tracker,
        Reached::Carried(answer) => return Ok(answer),
    };
    let Target { gate, repo, .. } = target;
    let read = tokio::task::spawn_blocking(move || read_at_tip(tracker.as_ref(), &repo, gate))
        .await
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match read {
        Ok(config) => Ok(Json(config).into_response()),
        Err(e) => Err(tracker_refused(configs.retrier.as_ref(), &e)),
    }
}

async fn propose_config(
    State(configs): State<Configs>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Body(proposal): Body<Proposal>,
) -> Result<Response, ApiError> {
    let target = config_target(&configs, &id).await?;
    let size = proposal.text.len();
    if u64::try_from(size).map_or(true, |size| size > MAX_FILE_BYTES) {
        return Err(unprocessable(format!(
            "the {} is {size} bytes, more than the {MAX_FILE_BYTES} a factory config may be",
            config::PATH
        )));
    }
    if let Err(refused) = config::parse(&proposal.text) {
        return Ok(does_not_load(&refused));
    }
    let path = format!("/api/projects/{id}/factory-config");
    let body = serde_json::to_vec(&proposal)
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let tracker = match reach(&configs, &headers, &target, &path, Some(&body)).await? {
        Reached::Here(tracker) => tracker,
        Reached::Carried(answer) => return Ok(answer),
    };
    let repo = target.repo;
    let proposed =
        tokio::task::spawn_blocking(move || propose_at(tracker.as_ref(), &repo, &proposal))
            .await
            .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let retrier = configs.retrier.as_ref();
    match proposed {
        Ok(proposed) => Ok(Json(proposed).into_response()),
        Err(Proposing::Refused(refused)) => Err(refused),
        Err(Proposing::Failed(e)) => Err(tracker_refused(retrier, &e)),
        Err(Proposing::Unopened { branch, failed }) => Err(ApiError::MayHaveRun(
            status_of(&failed),
            retrier.hide(&format!(
                "{failed}: no pull request was opened, and branch {branch} may have been made: \
                 look for it on GitHub before proposing again"
            )),
        )),
        Err(Proposing::Left { branch, failed }) => Err(ApiError::MayHaveRun(
            status_of(&failed),
            retrier.hide(&format!(
                "{failed}: branch {branch} may hold the change, and a pull request from it may \
                 be open: look for both on GitHub before proposing again"
            )),
        )),
    }
}

async fn config_target(configs: &Configs, id: &str) -> Result<Target, ApiError> {
    let id = parse_id(id, "project", ProjectId)?;
    let settings = on_store(&configs.store, |store| store.settings()).await?;
    let Some(project) = settings.project(id) else {
        return Err(ApiError::NotFound(format!("no project {id} here")));
    };
    let Some(repo) = github_repo(&project.repo) else {
        return Err(unprocessable(format!(
            "{} is not a GitHub repo, so it has no factory config to read or change",
            project.name
        )));
    };
    let login = settings
        .project_factory
        .get(&id)
        .and_then(|factory| factory.logins.first())
        .cloned();
    let Some(login) = login else {
        return Err(conflict(format!(
            "{} has no factory login, so its factory config cannot be read or changed: add one \
             in its factory settings",
            project.name
        )));
    };
    Ok(Target {
        gate: settings.council_gate(id),
        repo,
        login,
    })
}

async fn reach(
    configs: &Configs,
    headers: &HeaderMap,
    target: &Target,
    path: &str,
    body: Option<&[u8]>,
) -> Result<Reached, ApiError> {
    let me = configs.peers.me();
    let not_done = "this machine no longer acts as coordinator, so nothing was read or \
                    changed; send it again";
    if let Some(acting) =
        acting_elsewhere(&configs.coordinator, &configs.peers, headers, not_done).await?
    {
        let content_type = body.map(|_| "application/json");
        let answer = match configs
            .peers
            .call(acting, path, content_type, body.unwrap_or_default())
            .await
        {
            Ok(answer) => answered(answer),
            Err(CallError::Lost(name)) if body.is_some() => ApiError::MayHaveRun(
                StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "the link to {name} went down before it answered, so the proposal may have \
                 run there: a foundry/config-* branch and a pull request from it may be open; \
                 look for both on GitHub before proposing again"
                ),
            )
            .into_response(),
            Err(refused) => not_carried(&refused),
        };
        return Ok(Reached::Carried(answer));
    }
    match configs.retrier.tracker(&target.login) {
        Some(hosts) => Ok(Reached::Here(hosts.code)),
        None => Err(conflict(format!(
            "machine {me} holds no usable GitHub token for {login}, so nothing was read or \
             changed; run `foundryd secret set github:{login}` there",
            login = target.login
        ))),
    }
}

fn read_at_tip(
    tracker: &dyn CodeHost,
    repo: &str,
    gate: CouncilGate,
) -> Result<FactoryConfig, TrackerError> {
    let branch = tracker.default_branch(repo)?;
    let head = tracker.branch_tip(repo, &branch)?;
    let text = match tracker.file_at(repo, config::PATH, &head) {
        Ok(text) => text,
        Err(TrackerError::NotFound { .. }) => {
            return Ok(FactoryConfig {
                text: String::new(),
                errors: vec![ConfigProblem {
                    field: None,
                    message: format!("the {} on {branch} is missing", config::PATH),
                }],
                head,
                branch,
                arbiter_set: false,
                review_set: false,
                limits: Vec::new(),
                merge_notes: Vec::new(),
                gate: None,
                review: None,
            });
        }
        Err(e) => return Err(e),
    };
    let read = FactoryConfig {
        text: String::new(),
        head,
        branch,
        errors: Vec::new(),
        arbiter_set: false,
        review_set: false,
        limits: Vec::new(),
        merge_notes: Vec::new(),
        gate: None,
        review: None,
    };
    Ok(match config::parse_with_set_limits(&text) {
        Ok((config, set)) => FactoryConfig {
            arbiter_set: config.arbiter_set,
            review_set: config.review_set,
            limits: limits_in_effect(&config.limits, &set),
            merge_notes: config.merge_notes.iter().map(ToString::to_string).collect(),
            gate: Some(ConfigGate {
                commands: config.gate.len(),
                in_ci: config.gate_in_ci,
            }),
            review: Some(config.with_gate(gate).review),
            text,
            ..read
        },
        Err(refused) => FactoryConfig {
            errors: problems(&refused),
            text,
            ..read
        },
    })
}

enum Proposing {
    Refused(ApiError),
    Failed(TrackerError),
    Unopened {
        branch: String,
        failed: TrackerError,
    },
    Left {
        branch: String,
        failed: TrackerError,
    },
}

impl From<TrackerError> for Proposing {
    fn from(failed: TrackerError) -> Self {
        Self::Failed(failed)
    }
}

fn propose_at(
    tracker: &dyn CodeHost,
    repo: &str,
    proposal: &Proposal,
) -> Result<ConfigProposed, Proposing> {
    let base = tracker.default_branch(repo)?;
    let tip = tracker.branch_tip(repo, &base)?;
    if tip != proposal.head {
        return Err(Proposing::Refused(conflict(
            "the default branch moved since you read the config: look again".to_owned(),
        )));
    }
    match tracker.file_at(repo, config::PATH, &tip) {
        Ok(held) if held == proposal.text => {
            return Err(Proposing::Refused(unprocessable(
                "nothing changed".to_owned(),
            )));
        }
        Ok(_) | Err(TrackerError::NotFound { .. }) => {}
        Err(e) => return Err(e.into()),
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    let branch = format!("foundry/config-{seconds}");
    let body = format!(
        "Proposed from Foundry's settings: changes `{}` on `{base}`.",
        config::PATH
    );
    if let Err(failed) = tracker.put_file(
        repo,
        &tip,
        &branch,
        config::PATH,
        &proposal.text,
        CONFIG_MESSAGE,
    ) {
        return Err(Proposing::Unopened { branch, failed });
    }
    tracker
        .open_pull_request(repo, &branch, &base, CONFIG_MESSAGE, &body)
        .map(|(number, url)| ConfigProposed { url, number })
        .map_err(|failed| Proposing::Left { branch, failed })
}

fn problems(refused: &ConfigErrors) -> Vec<ConfigProblem> {
    refused
        .errors
        .iter()
        .map(|e| ConfigProblem {
            field: e.field.clone(),
            message: e.message.clone(),
        })
        .collect()
}

fn does_not_load(refused: &ConfigErrors) -> Response {
    let message = redact(&format!(
        "the {} does not load: {}",
        config::PATH,
        refused
            .errors
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    ));
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(serde_json::json!({ "error": message, "errors": problems(refused) })),
    )
        .into_response()
}

pub(super) fn status_of(e: &TrackerError) -> StatusCode {
    match e {
        TrackerError::Auth { .. } => StatusCode::CONFLICT,
        e if no_answer(e) => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::BAD_GATEWAY,
    }
}

fn tracker_refused(retrier: &dyn Retrier, e: &TrackerError) -> ApiError {
    ApiError::Rejected(status_of(e), retrier.hide(&e.to_string()))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::record::{AnyRecord, Record, Workspace};
    use foundry_proto::settings::{Machine, Outcome, Project, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::sync::{Conn, Dialer, Peers};
    use foundry_proto::hex::Hex;

    const SLOW_READ: Duration = Duration::from_secs(1);

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    /// The project routes of one machine, served on a loopback port.
    struct Served {
        data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        /// A machine that acts alone, holding the settings `settings` makes.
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
            let secrets = crate::secrets::MemorySecrets::default();
            crate::secrets::Secrets::set(&secrets, "github:alice", TOKEN).unwrap();
            let terminals = Arc::new(crate::terminals::Terminals::new(
                me,
                store.clone(),
                data.path(),
                "foundry-holder".into(),
            ));
            let workspaces =
                crate::workspaces::Workspaces::new(me, store.clone(), data.path(), terminals)
                    .with_secrets(Arc::new(secrets));
            let app = router(
                coordinator,
                store.clone(),
                Arc::new(|id: ProjectId, added: SharedSettings| {
                    Box::pin(async move {
                        let repo = &added.project(id).unwrap().repo;
                        if repo.contains("slow") {
                            tokio::time::sleep(SLOW_READ).await;
                        }
                        match added.project_factory.get(&id).filter(|factory| factory.on) {
                            Some(factory) => RepoRead::NotByLogin(factory.logins.join(", ")),
                            None if repo.contains("typo") => RepoRead::NotByGit,
                            None if repo.contains("sealed") => {
                                RepoRead::StoredTokensUnread("gitlab.com".into())
                            }
                            None if repo.contains("stored") => {
                                RepoRead::NotByStoredToken("gitlab:alice".into())
                            }
                            None => RepoRead::Read,
                        }
                    })
                }),
            )
            .merge(download_router(Arc::new(workspaces)));
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                data,
                store,
                peers,
                addr,
                _server: server,
            }
        }

        /// `(status, body)` of `POST path`, with `body` as JSON when there is one.
        async fn post(&self, path: &str, body: Option<Value>) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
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

        async fn add(&self, name: &str, repo: &str) -> (u16, String) {
            self.post("/api/projects", Some(json!({ "name": name, "repo": repo })))
                .await
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        /// Stores a workspace `owner` made from `project`, live or archived.
        fn workspace(&self, owner: MachineId, project: ProjectId, name: &str, archived: bool) {
            let mut store = self.store.lock().unwrap();
            let version = store.versions().unwrap().get(&owner).copied().unwrap_or(0) + 1;
            let record = AnyRecord::Workspace(Record {
                owner,
                version,
                deleted: archived,
                body: Workspace {
                    id: WorkspaceId::random(),
                    project,
                    name: name.into(),
                    branch: name.replace(' ', "-"),
                    base: "main".into(),
                    setup: None,
                },
            });
            store.apply(&record, owner).unwrap();
        }

        /// `peer` says hello and sends nothing, so it is heard from, then its link drops: it
        /// acts, and an edit has nowhere to go.
        async fn hear(&self, peer: MachineId) {
            crate::test_peer::hear(&self.peers, peer).await;
        }

        /// `peer`, which acts by the settings, links and stays linked, answering every edit
        /// sent to it with a refusal, a rule refusal when `conflict`. The link holds while the
        /// returned task runs.
        async fn refused_by(&self, peer: MachineId, conflict: bool) -> tokio::task::JoinHandle<()> {
            let (ours, mut theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                theirs
                    .send
                    .send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::spawn(async move {
                while let Some(text) = theirs.recv.recv().await {
                    let Ok(PeerMessage::Edit { id: Some(id), .. }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    let answer = PeerMessage::Answer {
                        protocol: PROTOCOL,
                        id,
                        outcome: Outcome::Refused {
                            reason: format!("{peer} refused it"),
                            conflict,
                            field: None,
                            runs: Vec::new(),
                        },
                    };
                    let text = serde_json::to_string(&answer).unwrap();
                    if theirs.send.send(text).await.is_err() {
                        return;
                    }
                }
            })
        }
    }

    /// A machine that does not act: `peer` acts by the order, and is the only other listed.
    async fn behind(peer: MachineId, projects: Vec<Project>) -> Served {
        Served::new(move |me, settings| {
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
            settings.projects = projects;
        })
        .await
    }

    fn project(name: &str, repo: &str) -> Project {
        Project {
            id: ProjectId::random(),
            name: name.into(),
            repo: repo.into(),
            login: None,
        }
    }

    fn id_of(body: &str) -> ProjectId {
        let json: Value = serde_json::from_str(body).unwrap();
        ProjectId(json["id"].as_str().unwrap().parse().unwrap())
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    fn reason_of(body: &str) -> Option<String> {
        let json: Value = serde_json::from_str(body).unwrap();
        json["reason"].as_str().map(str::to_owned)
    }

    // --- adding ---

    #[tokio::test]
    async fn a_project_added_on_the_acting_machine_is_in_the_settings_trimmed() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .add("  foundry ", " https://github.com/o/foundry.git\n")
            .await;
        assert_eq!(status, 201, "{body}");
        let json: Value = serde_json::from_str(&body).unwrap();
        let id: ProjectId = ProjectId(json["id"].as_str().unwrap().parse().unwrap());
        assert_eq!(
            served.settings().projects,
            [Project {
                id,
                name: "foundry".into(),
                repo: "https://github.com/o/foundry.git".into(),
                login: None,
            }]
        );
    }

    #[tokio::test]
    async fn a_checked_add_of_a_repo_git_cannot_read_is_422_on_the_repo_field_and_adds_nothing() {
        let served = Served::new(|_, _| {}).await;
        let repo = "https://github.com/o/typo";
        let (status, body) = served
            .post(
                "/api/projects",
                Some(json!({ "name": "typo", "repo": repo, "check": true })),
            )
            .await;
        assert_eq!(status, 422, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["field"], "repo");
        assert_eq!(answer["error"], UNREAD);
        assert!(served.settings().projects.is_empty());

        assert_eq!(served.add("typo", repo).await.0, 201);
        assert_eq!(served.settings().projects[0].repo, repo);
    }

    #[tokio::test]
    async fn a_checked_add_a_stored_token_cannot_read_names_the_token() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .post(
                "/api/projects",
                Some(json!({
                    "name": "private", "repo": "https://gitlab.com/o/stored", "check": true,
                })),
            )
            .await;
        assert_eq!(status, 422, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["field"], "repo");
        assert_eq!(
            answer["error"],
            "Foundry could not read that repo from this machine. Check the address for a typo, \
             and that the token can read the repo. Foundry used the stored token gitlab:alice."
        );
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn a_checked_add_does_not_blame_the_repo_when_the_stored_tokens_cannot_be_read() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .post(
                "/api/projects",
                Some(json!({
                    "name": "public", "repo": "https://gitlab.com/o/sealed", "check": true,
                })),
            )
            .await;
        assert_eq!(status, 422, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["field"], "repo");
        assert_eq!(
            answer["error"],
            "Foundry could not read the tokens this machine stores for gitlab.com, so it did \
             not check that repo. The foundryd log on this machine says why."
        );
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn a_checked_add_of_a_held_project_or_a_taken_name_is_answered_without_the_check() {
        let held = project("shop", "https://github.com/o/typo");
        let id = held.id;
        let served = Served::new({
            let held = held.clone();
            move |_, settings| settings.projects.push(held)
        })
        .await;
        let seq = served.settings().seq;
        let add = |id: ProjectId| {
            Some(json!({ "name": held.name, "repo": held.repo, "id": id, "check": true }))
        };
        let (status, body) = served.post("/api/projects", add(id)).await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(id_of(&body), id);
        let (status, body) = served.post("/api/projects", add(ProjectId::random())).await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(served.settings().seq, seq);
    }

    #[tokio::test]
    async fn a_checked_add_whose_caller_goes_away_during_the_check_adds_nothing() {
        let served = Served::new(|_, _| {}).await;
        let checked = |name: &str| {
            let repo = format!("https://github.com/o/slow-{name}");
            Some(json!({ "name": name, "repo": repo, "check": true }))
        };
        let left = tokio::time::timeout(
            SLOW_READ / 4,
            served.post("/api/projects", checked("cancelled")),
        )
        .await;
        assert!(left.is_err(), "answered before the caller left");
        let (status, body) = served.post("/api/projects", checked("kept")).await;
        assert_eq!(status, 201, "{body}");
        let names: Vec<String> = served
            .settings()
            .projects
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["kept"]);
    }

    #[tokio::test]
    async fn a_checked_add_reads_as_the_added_project_will_and_names_the_login_that_could_not() {
        use foundry_proto::factory::{Priority, ProjectDefaults};
        for (on, repo, status) in [
            (true, "https://github.com/o/shop", 422),
            (false, "https://github.com/o/shop", 201),
            (true, "/srv/shop.git", 201),
        ] {
            let served = Served::new(|_, settings| {
                settings.factory.get_or_insert_default().project_defaults = Some(ProjectDefaults {
                    login: "bot".into(),
                    on,
                    priority: Priority::Normal,
                });
            })
            .await;
            let add = json!({ "name": "shop", "repo": repo, "check": true });
            let (answered, body) = served.post("/api/projects", Some(add)).await;
            assert_eq!(answered, status, "{on} {repo}: {body}");
            if status == 422 {
                assert_eq!(error_of(&body), unread_by("bot"));
                assert!(served.settings().projects.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn a_checked_add_of_a_repo_git_can_read_is_added() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .post(
                "/api/projects",
                Some(json!({ "name": "shop", "repo": "https://github.com/o/shop", "check": true })),
            )
            .await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(served.settings().projects.len(), 1);
    }

    #[tokio::test]
    async fn each_project_added_gets_an_id_of_its_own() {
        let served = Served::new(|_, _| {}).await;
        let (first, _) = served.add("one", "git@github.com:o/one.git").await;
        let (second, _) = served.add("two", "git@github.com:o/two.git").await;
        assert_eq!((first, second), (201, 201));
        let projects = served.settings().projects;
        assert_eq!(projects.len(), 2);
        assert_ne!(projects[0].id, projects[1].id);
    }

    #[tokio::test]
    async fn an_add_under_the_callers_id_keeps_that_id() {
        let served = Served::new(|_, _| {}).await;
        let id = ProjectId::random();
        let (status, body) = served
            .post(
                "/api/projects",
                Some(json!({ "name": "api", "repo": "/srv/api.git", "id": id })),
            )
            .await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(id_of(&body), id);
        assert_eq!(
            served.settings().projects,
            [Project {
                id,
                name: "api".into(),
                repo: "/srv/api.git".into(),
                login: None,
            }]
        );
    }

    #[tokio::test]
    async fn an_add_sent_again_after_it_landed_answers_201_with_its_id_and_sends_nothing() {
        let served = Served::new(|_, _| {}).await;
        let id = ProjectId::random();
        let add = json!({ "name": " api ", "repo": "/srv/api.git", "id": id });
        let (status, body) = served.post("/api/projects", Some(add.clone())).await;
        assert_eq!(status, 201, "{body}");
        let seq = served.settings().seq;

        let (status, body) = served.post("/api/projects", Some(add)).await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(id_of(&body), id);
        assert_eq!(served.settings().seq, seq);
        assert_eq!(served.settings().projects.len(), 1);
    }

    #[tokio::test]
    async fn an_add_under_an_id_another_project_has_is_409_and_sends_nothing() {
        let held = project("foundry", "/srv/foundry.git");
        let id = held.id;
        let served = Served::new({
            let held = held.clone();
            move |_, settings| settings.projects.push(held)
        })
        .await;
        let seq = served.settings().seq;
        for (name, repo) in [
            ("other", "/srv/other.git"),
            ("foundry", "/srv/other.git"),
            ("other", "/srv/foundry.git"),
        ] {
            let (status, body) = served
                .post(
                    "/api/projects",
                    Some(json!({ "name": name, "repo": repo, "id": id })),
                )
                .await;
            assert_eq!(status, 409, "{name} {repo}: {body}");
            assert!(error_of(&body).contains(&id.to_string()), "{body}");
        }
        assert_eq!(served.settings().seq, seq);
        assert_eq!(served.settings().projects, [held]);
    }

    #[tokio::test]
    async fn a_name_of_100_characters_is_taken_and_one_of_101_is_not() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served.add(&"é".repeat(100), "/srv/a.git").await;
        assert_eq!(status, 201, "{body}");
        let (status, body) = served.add(&"x".repeat(101), "/srv/b.git").await;
        assert_eq!(status, 422, "{body}");
    }

    #[tokio::test]
    async fn a_blank_or_long_name_or_a_blank_or_spaced_repo_is_422_and_sends_nothing() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        let long = "n".repeat(NAME_AT_MOST + 1);
        let cases = [
            ("", "/srv/a.git"),
            ("   ", "/srv/a.git"),
            (long.as_str(), "/srv/a.git"),
            ("a", ""),
            ("a", " \t "),
            ("a", "https://github.com/o/my repo.git"),
            ("a", "/srv/a\tb.git"),
            ("a", "/srv/a\u{0}b.git"),
        ];
        for (name, repo) in cases {
            let (status, body) = served.add(name, repo).await;
            assert_eq!(status, 422, "{name:?} {repo:?}: {body}");
            assert!(!error_of(&body).is_empty(), "{body}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn a_name_another_project_has_in_any_case_or_spacing_is_409_and_sends_nothing() {
        let held = project("Foundry", "/srv/foundry.git");
        let served = Served::new({
            let held = held.clone();
            move |_, settings| settings.projects.push(held)
        })
        .await;
        let seq = served.settings().seq;
        let (status, body) = served.add("  fOUNDRY ", "/srv/other.git").await;
        assert_eq!(status, 409, "{body}");
        assert!(error_of(&body).contains("Foundry"), "{body}");
        assert_eq!(served.settings().seq, seq);
        assert_eq!(served.settings().projects, [held]);
    }

    #[tokio::test]
    async fn a_repo_password_never_appears_in_an_answer() {
        let served = Served::new(|_, settings| {
            settings
                .projects
                .push(project("taken", "https://tom:hunter2@github.com/o/t.git"));
        })
        .await;
        let refused = [
            ("taken", "https://tom:hunter2@github.com/o/new.git"),
            ("", "https://tom:hunter2@github.com/o/new.git"),
            ("new", "https://tom:hunter2@github.com/o/my repo.git"),
        ];
        for (name, repo) in refused {
            let (status, body) = served.add(name, repo).await;
            assert!(status >= 400, "{name:?}: {status} {body}");
            assert!(!body.contains("hunter2"), "{body}");
        }
        let (status, body) = served
            .add("new", "https://tom:hunter2@github.com/o/new.git")
            .await;
        assert_eq!(status, 201, "{body}");
        assert!(!body.contains("hunter2"), "{body}");
    }

    #[tokio::test]
    async fn an_add_the_coordinator_cannot_send_answers_503_without_the_repo() {
        let peer = MachineId::random();
        let served = Served::new(|me, settings| {
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        })
        .await;
        // The peer is heard from, so it acts, then its link drops: the edit has nowhere to go.
        served.hear(peer).await;
        let (status, body) = served
            .add("foundry", "https://tom:hunter2@github.com/o/foundry.git")
            .await;
        assert_eq!(status, 503, "{body}");
        assert!(error_of(&body).contains(&peer.to_string()), "{body}");
        for value in ["hunter2", "github.com"] {
            assert!(!body.contains(value), "{value} in {body}");
        }
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn an_add_the_acting_machine_refuses_by_the_project_rules_is_409_without_the_repo() {
        let peer = MachineId::random();
        let served = behind(peer, Vec::new()).await;
        let _peer = served.refused_by(peer, true).await;
        let (status, body) = served
            .add("foundry", "https://tom:hunter2@github.com/o/foundry.git")
            .await;
        assert_eq!(status, 409, "{body}");
        assert!(error_of(&body).contains(&peer.to_string()), "{body}");
        for value in ["hunter2", "github.com"] {
            assert!(!body.contains(value), "{value} in {body}");
        }
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn an_add_the_acting_machine_refuses_for_any_other_reason_is_still_502() {
        let peer = MachineId::random();
        let served = behind(peer, Vec::new()).await;
        let _peer = served.refused_by(peer, false).await;
        let (status, body) = served.add("foundry", "/srv/foundry.git").await;
        assert_eq!(status, 502, "{body}");
    }

    // --- removing ---

    #[tokio::test]
    async fn removing_a_project_takes_it_out_of_the_settings() {
        let held = project("foundry", "/srv/foundry.git");
        let id = held.id;
        let served = Served::new(move |_, settings| settings.projects.push(held)).await;
        let (status, body) = served
            .post(&format!("/api/projects/{id}/remove"), None)
            .await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn removing_a_project_the_settings_do_not_hold_is_404_and_sends_nothing() {
        let served = Served::new(|_, settings| {
            settings
                .projects
                .push(project("foundry", "/srv/foundry.git"));
        })
        .await;
        let seq = served.settings().seq;
        for id in [ProjectId::random().to_string(), "nonsense".to_owned()] {
            let (status, body) = served
                .post(&format!("/api/projects/{id}/remove"), None)
                .await;
            assert_eq!(status, 404, "{id}: {body}");
            assert!(!error_of(&body).is_empty(), "{body}");
        }
        assert_eq!(served.settings().seq, seq);
        assert_eq!(served.settings().projects.len(), 1);
    }

    #[tokio::test]
    async fn removing_a_project_with_live_workspaces_is_409_naming_each_and_keeps_it() {
        let held = project("foundry", "/srv/foundry.git");
        let id = held.id;
        let peer = MachineId::random();
        let served = Served::new(move |_, settings| {
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.projects.push(held);
        })
        .await;
        let gone = MachineId::random();
        served.workspace(peer, id, "fix login", false);
        served.workspace(peer, id, "tidy readme", false);
        served.workspace(gone, id, "left behind", false);
        served.workspace(peer, id, "old work", true);
        served.workspace(peer, ProjectId::random(), "elsewhere", false);
        let seq = served.settings().seq;

        let (status, body) = served
            .post(&format!("/api/projects/{id}/remove"), None)
            .await;
        assert_eq!(status, 409, "{body}");
        let error = error_of(&body);
        for named in ["fix login", "tidy readme", "left behind"] {
            assert!(error.contains(named), "{named} not in {error}");
        }
        assert!(error.contains("on trilogy-mac"), "{error}");
        // A machine the settings no longer list is named by its id.
        assert!(
            error.contains(&format!("\"left behind\" on {gone}")),
            "{error}"
        );
        for unnamed in ["old work", "elsewhere"] {
            assert!(!error.contains(unnamed), "{unnamed} in {error}");
        }
        assert_eq!(served.settings().seq, seq);
        assert_eq!(served.settings().projects.len(), 1);
    }

    #[tokio::test]
    async fn a_project_whose_workspaces_are_all_archived_can_be_removed() {
        let held = project("foundry", "/srv/foundry.git");
        let id = held.id;
        let served = Served::new(move |_, settings| settings.projects.push(held)).await;
        served.workspace(MachineId::random(), id, "old work", true);
        let (status, body) = served
            .post(&format!("/api/projects/{id}/remove"), None)
            .await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().projects.is_empty());
    }

    #[tokio::test]
    async fn a_remove_the_acting_machine_refuses_by_the_project_rules_is_409() {
        let held = project("foundry", "https://tom:hunter2@github.com/o/foundry.git");
        let id = held.id;
        let peer = MachineId::random();
        let served = behind(peer, vec![held]).await;
        let _peer = served.refused_by(peer, true).await;
        let (status, body) = served
            .post(&format!("/api/projects/{id}/remove"), None)
            .await;
        assert_eq!(status, 409, "{body}");
        assert!(!error_of(&body).is_empty(), "{body}");
        assert!(!body.contains("hunter2"), "{body}");
        assert_eq!(served.settings().projects.len(), 1);
    }

    #[tokio::test]
    async fn a_remove_the_coordinator_cannot_send_answers_503_and_keeps_the_project() {
        let held = project("foundry", "https://tom:hunter2@github.com/o/foundry.git");
        let id = held.id;
        let peer = MachineId::random();
        let served = Served::new(move |me, settings| {
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
            settings.projects.push(held);
        })
        .await;
        served.hear(peer).await;
        let (status, body) = served
            .post(&format!("/api/projects/{id}/remove"), None)
            .await;
        assert_eq!(status, 503, "{body}");
        assert!(!body.contains("hunter2"), "{body}");
        assert_eq!(served.settings().projects.len(), 1);
    }

    mod archive_from_jump {
        use super::*;

        #[tokio::test]
        async fn a_remove_refused_for_live_workspaces_says_to_archive_each_from_jump_to_anything() {
            let held = project("foundry", "/srv/foundry.git");
            let id = held.id;
            let served = Served::new(move |_, settings| settings.projects.push(held)).await;
            served.workspace(MachineId::random(), id, "fix login", false);
            let (status, body) = served
                .post(&format!("/api/projects/{id}/remove"), None)
                .await;
            assert_eq!(status, 409, "{body}");
            let error = error_of(&body);
            assert!(
                error.ends_with(
                    "; archive them first: type each name in Jump to anything and choose Archive"
                ),
                "{error}"
            );
        }
    }

    mod rename {
        use foundry_proto::factory::{HostOptions, ProjectFactory, ProjectHost, VimsOptions};
        use foundry_proto::ids::{LessonId, SessionId};
        use foundry_proto::settings::Lesson;

        use super::*;

        async fn rename(served: &Served, id: impl std::fmt::Display, name: &str) -> (u16, String) {
            served
                .post(
                    &format!("/api/projects/{id}/rename"),
                    Some(json!({ "name": name })),
                )
                .await
        }

        #[tokio::test]
        async fn a_rename_keeps_the_id_and_repo_and_takes_the_name_trimmed() {
            let held = project("TC Supplier Portal v2", "/srv/portal.git");
            let id = held.id;
            let served = Served::new(move |_, settings| settings.projects.push(held)).await;
            let (status, body) = rename(&served, id, "  supplier-portal \n").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(
                served.settings().projects,
                [Project {
                    id,
                    name: "supplier-portal".into(),
                    repo: "/srv/portal.git".into(),
                    login: None,
                }]
            );
        }

        #[tokio::test]
        async fn a_blank_or_long_name_is_422_with_the_add_routes_message_and_sends_nothing() {
            let held = project("foundry", "/srv/foundry.git");
            let id = held.id;
            let served = Served::new({
                let held = held.clone();
                move |_, settings| settings.projects.push(held)
            })
            .await;
            let seq = served.settings().seq;
            let long = "n".repeat(NAME_AT_MOST + 1);
            let at_most = format!("a project's name is at most {NAME_AT_MOST} characters");
            for (name, message) in [
                ("", "a project needs a name"),
                (" \t ", "a project needs a name"),
                (long.as_str(), at_most.as_str()),
            ] {
                let (status, body) = rename(&served, id, name).await;
                assert_eq!(status, 422, "{name:?}: {body}");
                assert_eq!(error_of(&body), message);
                let (status, body) = served.add(name, "/srv/other.git").await;
                assert_eq!(status, 422, "{name:?}: {body}");
                assert_eq!(error_of(&body), message);
            }
            assert_eq!(served.settings().seq, seq);
            assert_eq!(served.settings().projects, [held]);
        }

        #[tokio::test]
        async fn a_name_of_100_characters_is_taken() {
            let held = project("foundry", "/srv/foundry.git");
            let id = held.id;
            let served = Served::new(move |_, settings| settings.projects.push(held)).await;
            let (status, body) = rename(&served, id, &"é".repeat(NAME_AT_MOST)).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(served.settings().projects[0].name, "é".repeat(NAME_AT_MOST));
        }

        #[tokio::test]
        async fn a_name_another_project_has_in_any_case_or_spacing_is_409_naming_it_and_sends_nothing()
         {
            let mine = project("foundry", "/srv/foundry.git");
            let theirs = project("Supplier-Portal", "/srv/portal.git");
            let id = mine.id;
            let served = Served::new({
                let both = vec![mine.clone(), theirs.clone()];
                move |_, settings| settings.projects = both
            })
            .await;
            let seq = served.settings().seq;
            let (status, body) = rename(&served, id, "  supplier-PORTAL ").await;
            assert_eq!(status, 409, "{body}");
            assert!(error_of(&body).contains("\"Supplier-Portal\""), "{body}");
            assert_eq!(served.settings().seq, seq);
            assert_eq!(served.settings().projects, [mine, theirs]);
        }

        #[tokio::test]
        async fn a_rename_to_its_own_name_in_any_case_is_204() {
            let held = project("foundry", "/srv/foundry.git");
            let id = held.id;
            let served = Served::new({
                let held = held.clone();
                move |_, settings| settings.projects.push(held)
            })
            .await;
            let (status, body) = rename(&served, id, " foundry ").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(served.settings().projects, std::slice::from_ref(&held));
            let (status, body) = rename(&served, id, "Foundry").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(
                served.settings().projects,
                [Project {
                    name: "Foundry".into(),
                    ..held
                }]
            );
        }

        #[tokio::test]
        async fn an_unknown_or_malformed_id_is_answered_as_a_remove_answers_it_and_sends_nothing() {
            let served = Served::new(|_, settings| {
                settings
                    .projects
                    .push(project("foundry", "/srv/foundry.git"));
            })
            .await;
            let seq = served.settings().seq;
            for id in [ProjectId::random().to_string(), "nonsense".to_owned()] {
                let renamed = rename(&served, &id, "forge").await;
                let removed = served
                    .post(&format!("/api/projects/{id}/remove"), None)
                    .await;
                assert_eq!(renamed.0, 404, "{id}: {}", renamed.1);
                assert_eq!(renamed, removed, "{id}");
            }
            assert_eq!(served.settings().seq, seq);
            assert_eq!(served.settings().projects[0].name, "foundry");
        }

        #[tokio::test]
        async fn a_rename_leaves_the_projects_factory_host_and_lessons_under_its_id() {
            let held = project("TC Supplier Portal v2", "/srv/portal.git");
            let id = held.id;
            let factory = ProjectFactory {
                on: true,
                logins: vec!["os-factory".into()],
                ..ProjectFactory::default()
            };
            let host = ProjectHost {
                on: false,
                paused: false,
                login: "tomkaczocha".into(),
                options: HostOptions::Vims(VimsOptions {
                    template: "tpl".into(),
                    gate_template: String::new(),
                }),
            };
            let lesson = Lesson {
                id: LessonId([7; 16]),
                skill: "factory-build".into(),
                text: "run the gate once at Isolate".into(),
                session: SessionId::random(),
                project: Some(id),
                at: 1,
                exported: false,
            };
            let served = Served::new({
                let (factory, host, lesson) = (factory.clone(), host.clone(), lesson.clone());
                move |_, settings| {
                    settings.projects.push(held);
                    settings.project_factory.insert(id, factory);
                    settings.project_host.insert(id, host);
                    settings.lessons.insert(lesson.id, lesson);
                }
            })
            .await;
            let (status, body) = rename(&served, id, "supplier-portal").await;
            assert_eq!(status, 204, "{body}");
            let after = served.settings();
            assert_eq!(
                after.projects,
                [Project {
                    id,
                    name: "supplier-portal".into(),
                    repo: "/srv/portal.git".into(),
                    login: None,
                }]
            );
            assert_eq!(after.project_factory.get(&id), Some(&factory));
            assert_eq!(after.project_host.get(&id), Some(&host));
            assert_eq!(after.lessons.get(&lesson.id), Some(&lesson));
        }

        #[tokio::test]
        async fn a_rename_is_sent_to_the_acting_machine_and_its_refusal_is_409() {
            let held = project("foundry", "https://tom:hunter2@github.com/o/foundry.git");
            let id = held.id;
            let peer = MachineId::random();
            let served = behind(peer, vec![held.clone()]).await;
            let _peer = served.refused_by(peer, true).await;
            let (status, body) = rename(&served, id, "forge").await;
            assert_eq!(status, 409, "{body}");
            assert!(error_of(&body).contains(&peer.to_string()), "{body}");
            assert!(!body.contains("hunter2"), "{body}");
            assert_eq!(served.settings().projects, [held]);
        }

        #[tokio::test]
        async fn a_rename_the_coordinator_cannot_send_answers_503_and_keeps_the_name() {
            let held = project("foundry", "/srv/foundry.git");
            let id = held.id;
            let peer = MachineId::random();
            let served = Served::new({
                let held = held.clone();
                move |me, settings| {
                    settings.machines = vec![Machine {
                        id: peer,
                        name: "trilogy-mac".into(),
                        address: "100.64.0.2".into(),
                        key: Hex::default(),
                    }];
                    settings.priority = vec![peer, me];
                    settings.projects.push(held);
                }
            })
            .await;
            served.hear(peer).await;
            let (status, body) = rename(&served, id, "forge").await;
            assert_eq!(status, 503, "{body}");
            assert_eq!(served.settings().projects, [held]);
        }
    }

    mod download {
        use super::*;

        fn git(args: &[&str]) {
            let out = std::process::Command::new("git")
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        async fn held(repo: &str, login: Option<&str>) -> (Served, ProjectId) {
            let id = ProjectId::random();
            let served = Served::new(|_, settings| {
                settings.projects.push(Project {
                    id,
                    name: "shop".into(),
                    repo: repo.into(),
                    login: login.map(str::to_owned),
                });
            })
            .await;
            (served, id)
        }

        #[tokio::test]
        async fn a_download_answers_200_when_the_clone_is_there() {
            let remote = tempfile::tempdir().unwrap();
            let path = remote.path().to_str().unwrap();
            git(&["init", "--quiet", "--initial-branch=main", path]);
            git(&[
                "-C",
                path,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "one",
            ]);
            let (served, id) = held(path, None).await;
            for _ in 0..2 {
                let (status, body) = served
                    .post(&format!("/api/projects/{id}/download"), None)
                    .await;
                assert_eq!((status, body.as_str()), (200, ""));
            }
            let clone = crate::workspaces::clone_path(served.data.path(), id);
            assert!(clone.join("refs/remotes/origin/main").exists());
        }

        #[tokio::test]
        async fn a_failed_download_is_502_with_the_reason_and_no_secret() {
            let (served, id) = held("https://tom:hunter2@127.0.0.1:1/shop", Some("alice")).await;
            let (status, body) = served
                .post(&format!("/api/projects/{id}/download"), None)
                .await;
            assert_eq!(status, 502, "{body}");
            assert!(!error_of(&body).is_empty());
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body.as_object().unwrap().len(), 1, "{body}");
            let body = body.to_string();
            assert!(!body.contains("hunter2") && !body.contains(TOKEN), "{body}");
        }

        #[tokio::test]
        async fn a_project_nobody_added_is_404() {
            let (served, _) = held("https://github.com/acme/shop", None).await;
            for id in [ProjectId::random().to_string(), "nonsense".to_owned()] {
                let (status, body) = served
                    .post(&format!("/api/projects/{id}/download"), None)
                    .await;
                assert_eq!(status, 404, "{body}");
                assert!(error_of(&body).contains(&id), "{body}");
            }
        }
    }

    mod project_login {
        use super::*;

        async fn add_as(served: &Served, repo: &str, login: &str) -> (u16, String) {
            served
                .post(
                    "/api/projects",
                    Some(json!({ "name": "shop", "repo": repo, "login": login })),
                )
                .await
        }

        #[tokio::test]
        async fn an_add_keeps_the_login_it_names_trimmed_and_an_add_without_one_has_none() {
            for (sent, held) in [
                (json!("alice"), Some("alice")),
                (json!(" alice "), Some("alice")),
                (json!(null), None),
            ] {
                let served = Served::new(|_, _| {}).await;
                let (status, body) = served
                    .post(
                        "/api/projects",
                        Some(json!({
                            "name": "shop",
                            "repo": "https://github.com/acme/shop",
                            "login": sent,
                        })),
                    )
                    .await;
                assert_eq!(status, 201, "{body}");
                assert_eq!(served.settings().projects[0].login.as_deref(), held);
            }
        }

        #[tokio::test]
        async fn a_login_with_a_repo_not_on_github_over_https_is_422_naming_the_repo() {
            for repo in [
                "https://example.com/acme/shop",
                "git@github.com:acme/shop.git",
                "ssh://git@github.com/acme/shop",
                "https://github.com/acme",
                "https://github.com/acme/shop/tree",
                "https://tom:hunter2@github.com/acme/shop",
                "http://github.com/acme/shop",
                "/srv/shop.git",
            ] {
                let served = Served::new(|_, _| {}).await;
                let (status, body) = add_as(&served, repo, "alice").await;
                assert_eq!(status, 422, "{repo}: {body}");
                assert_eq!(
                    error_of(&body),
                    "a project with a GitHub login needs a repo URL like \
                     https://github.com/<owner>/<repo>"
                );
                assert!(served.settings().projects.is_empty());
            }
        }

        #[tokio::test]
        async fn a_login_that_is_not_a_github_login_is_422_naming_the_login() {
            for login in ["", "  ", "two words", "a/b", &"a".repeat(40)] {
                let served = Served::new(|_, _| {}).await;
                let (status, body) = add_as(&served, "https://github.com/acme/shop", login).await;
                assert_eq!(status, 422, "{login}: {body}");
                assert_eq!(
                    error_of(&body),
                    "a GitHub login is letters, digits, - and _, at most 39 characters"
                );
                assert!(served.settings().projects.is_empty());
            }
        }

        #[tokio::test]
        async fn an_add_sent_again_is_201_only_under_the_login_it_was_held_with() {
            let served = Served::new(|_, _| {}).await;
            let id = ProjectId::random();
            let add = |login: Option<&str>| {
                json!({
                    "id": id,
                    "name": "shop",
                    "repo": "https://github.com/acme/shop",
                    "login": login,
                })
            };
            for (login, expected) in [
                (Some("alice"), 201),
                (Some("alice"), 201),
                (Some("Alice"), 201),
                (Some("bob"), 409),
                (None, 409),
            ] {
                let (status, body) = served.post("/api/projects", Some(add(login))).await;
                assert_eq!(status, expected, "{login:?}: {body}");
            }
            assert_eq!(
                served.settings().projects[0].login.as_deref(),
                Some("alice")
            );
        }

        #[tokio::test]
        async fn a_rename_keeps_the_login() {
            let served = Served::new(|_, _| {}).await;
            let (_, body) = add_as(&served, "https://github.com/acme/shop", "alice").await;
            let id = id_of(&body);
            let (status, body) = served
                .post(
                    &format!("/api/projects/{id}/rename"),
                    Some(json!({ "name": "store" })),
                )
                .await;
            assert_eq!(status, 204, "{body}");
            let held = &served.settings().projects[0];
            assert_eq!(
                (held.name.as_str(), held.login.as_deref()),
                ("store", Some("alice"))
            );
        }
    }

    mod factory_config {
        use std::time::{SystemTime, UNIX_EPOCH};

        use foundry_proto::factory::ProjectFactory;

        use super::*;
        use crate::attention::Retrier;
        use crate::factory::config;
        use crate::factory::github::{Answer, FakeTracker, Hosts};
        use crate::sync::call::CARRIED;

        const URL: &str = "https://github.com/rawphp/softfac";
        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
        const MOVED: &str = "fedcba9876543210fedcba9876543210fedcba98";
        const BLOB: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const LOGIN: &str = "tomkaczocha";
        const TOKEN: &str = "hunter2hunter2hunter2";
        const TITLE: &str = "chore: update the factory config";
        const CONFIG: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  provision: []\n  gate:\n    - cargo test\n  limits: { minutes: 60, gate_retries: 1 }\n  autonomy: pr\n";
        const CHANGED: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  provision: []\n  gate:\n    - cargo fmt --check\n    - cargo test\n  limits: { minutes: 60, gate_retries: 1 }\n  autonomy: pr\n";
        const BROKEN: &str =
            "factory:\n  instructors: [tomkaczocha]\n  gate: []\n  autonomy: merge\n";

        struct Tokens {
            trackers: BTreeMap<String, Arc<FakeTracker>>,
            asked: Mutex<Vec<String>>,
        }

        impl Retrier for Tokens {
            fn tracker(&self, login: &str) -> Option<Hosts> {
                self.asked.lock().unwrap().push(login.to_owned());
                self.trackers.get(login).map(|fake| fake.clone().into())
            }

            fn hide(&self, text: &str) -> String {
                text.replace(TOKEN, "[hidden]")
            }
        }

        struct Answers {
            status: u16,
            body: &'static str,
            paths: Arc<Mutex<Vec<String>>>,
            sent: Arc<Mutex<Vec<Vec<u8>>>>,
            typed: Arc<Mutex<Vec<Option<String>>>>,
        }

        impl Dialer for Answers {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                let (near, far) = Conn::pair();
                let (status, body, paths, sent, typed) = (
                    self.status,
                    self.body,
                    self.paths.clone(),
                    self.sent.clone(),
                    self.typed.clone(),
                );
                tokio::spawn(async move {
                    let Conn { send, mut recv } = far;
                    let Some(text) = recv.recv().await else {
                        return;
                    };
                    if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                        sent.lock().unwrap().push(call.body.bytes());
                        typed.lock().unwrap().push(call.content_type);
                        paths.lock().unwrap().push(call.path);
                    }
                    let hex: String = body.bytes().map(|b| format!("{b:02x}")).collect();
                    let answer = json!({
                        "type": "answer",
                        "status": status,
                        "body": hex,
                        "version": 0,
                    });
                    let _ = send.send(answer.to_string()).await;
                });
                Box::pin(async { Ok(near) })
            }
        }

        struct HangsUp;

        impl Dialer for HangsUp {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                let (near, far) = Conn::pair();
                tokio::spawn(async move {
                    let Conn { send, mut recv } = far;
                    let _ = recv.recv().await;
                    drop(send);
                });
                Box::pin(async { Ok(near) })
            }
        }

        struct Config {
            _data: tempfile::TempDir,
            peers: Peers,
            addr: std::net::SocketAddr,
            id: ProjectId,
            fake: Arc<FakeTracker>,
            tokens: Arc<Tokens>,
            _server: tokio::task::JoinHandle<()>,
        }

        struct Setup {
            repo: &'static str,
            logins: Option<Vec<&'static str>>,
            token_for: Option<&'static str>,
            acting_peer: Option<MachineId>,
            dialer: Arc<dyn Dialer>,
            gate: Option<CouncilGate>,
        }

        impl Default for Setup {
            fn default() -> Self {
                Self {
                    repo: URL,
                    logins: Some(vec![LOGIN, "rawphp"]),
                    token_for: Some(LOGIN),
                    acting_peer: None,
                    dialer: Arc::new(NoDial),
                    gate: None,
                }
            }
        }

        impl Config {
            async fn new(setup: Setup) -> Self {
                let data = tempfile::tempdir().unwrap();
                let me = MachineId::random();
                let id = ProjectId::random();
                let mut store = Store::open(data.path().join("foundry.db")).unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.projects.push(Project {
                    id,
                    name: "softfac".into(),
                    repo: setup.repo.into(),
                    login: None,
                });
                if let Some(logins) = &setup.logins {
                    held.project_factory.insert(
                        id,
                        ProjectFactory {
                            on: true,
                            logins: logins.iter().map(|l| l.to_string()).collect(),
                            council_gate: setup.gate,
                            ..Default::default()
                        },
                    );
                }
                if let Some(peer) = setup.acting_peer {
                    held.machines = vec![Machine {
                        id: peer,
                        name: "trilogy-mac".into(),
                        address: "100.64.0.2".into(),
                        key: Hex::default(),
                    }];
                    held.priority = vec![peer, me];
                }
                store.apply_settings(held).unwrap();
                let store = Arc::new(Mutex::new(store));
                let peers = Peers::new(me, store.clone(), setup.dialer);
                let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
                peers.coordinate(coordinator.clone());
                let fake = Arc::new(FakeTracker::new());
                let mut trackers = BTreeMap::new();
                if let Some(login) = setup.token_for {
                    trackers.insert(login.to_owned(), fake.clone());
                }
                let tokens = Arc::new(Tokens {
                    trackers,
                    asked: Mutex::new(Vec::new()),
                });
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let app = config_router(coordinator, store, peers.clone(), tokens.clone());
                let server = tokio::spawn(async move {
                    axum::serve(listener, app).await.unwrap();
                });
                Self {
                    _data: data,
                    peers,
                    addr,
                    id,
                    fake,
                    tokens,
                    _server: server,
                }
            }

            fn path(&self) -> String {
                format!("/api/projects/{}/factory-config", self.id)
            }

            async fn call(
                &self,
                method: &str,
                path: &str,
                body: Option<Value>,
                carried: bool,
            ) -> (u16, String) {
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let body = body.map(|b| b.to_string()).unwrap_or_default();
                let marked = if carried {
                    format!("{CARRIED}: 1\r\n")
                } else {
                    String::new()
                };
                let request = format!(
                    "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{marked}\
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
                let body = if head
                    .to_ascii_lowercase()
                    .contains("transfer-encoding: chunked")
                {
                    unchunked(body)
                } else {
                    body.to_owned()
                };
                (head.split(' ').nth(1).unwrap().parse().unwrap(), body)
            }

            async fn read(&self) -> (u16, String) {
                self.call("GET", &self.path(), None, false).await
            }

            async fn propose(&self, text: &str, head: &str) -> (u16, String) {
                self.call(
                    "POST",
                    &self.path(),
                    Some(json!({ "text": text, "head": head })),
                    false,
                )
                .await
            }

            async fn link(&self, peer: MachineId) {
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
                    newer_kinds: None,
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
                    let _send = send;
                    while recv.recv().await.is_some() {}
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

            fn on_github(&self, tip: &str) -> &Self {
                self.fake
                    .on(
                        ["api", "repos/rawphp/softfac"],
                        Answer::ok(r#"{"default_branch":"main"}"#),
                    )
                    .on(
                        ["api", "repos/rawphp/softfac/git/ref/heads/main"],
                        Answer::ok(
                            json!({ "object": { "type": "commit", "sha": tip } }).to_string(),
                        ),
                    );
                self
            }

            fn holding(&self, text: Option<&str>) -> &Self {
                let answer = match text {
                    Some(text) => Answer::ok(
                        json!({
                            "type": "file",
                            "sha": BLOB,
                            "size": text.len(),
                            "encoding": "base64",
                            "content": standard_base64(text),
                        })
                        .to_string(),
                    ),
                    None => Answer::fail(1, "gh: Not Found (HTTP 404)\n"),
                };
                self.fake
                    .on([String::from("api"), contents_at(HEAD)], answer);
                self
            }

            fn writes(&self) -> Vec<Vec<String>> {
                self.fake
                    .calls()
                    .into_iter()
                    .filter(|call| call.iter().any(|arg| arg == "-X"))
                    .collect()
            }
        }

        fn unchunked(body: &str) -> String {
            let mut out = String::new();
            let mut rest = body;
            while let Some((size, after)) = rest.split_once("\r\n") {
                let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
                if size == 0 {
                    break;
                }
                out.push_str(&after[..size]);
                rest = after[size..].trim_start_matches("\r\n");
            }
            out
        }

        fn contents_at(sha: &str) -> String {
            format!("repos/rawphp/softfac/contents/.dw/config.yml?ref={sha}")
        }

        fn standard_base64(text: &str) -> String {
            crate::base64::encode(text.as_bytes())
        }

        fn problems(text: &str) -> Value {
            let errors = config::parse(text).unwrap_err().errors;
            assert!(errors.len() > 1, "{errors:?}");
            Value::Array(
                errors
                    .iter()
                    .map(|e| match &e.field {
                        Some(field) => json!({ "field": field, "message": e.message }),
                        None => json!({ "message": e.message }),
                    })
                    .collect(),
            )
        }

        fn now() -> u64 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
        }

        fn arg<'a>(call: &'a [String], key: &str) -> &'a str {
            let prefix = format!("{key}=");
            call.iter()
                .find_map(|arg| arg.strip_prefix(prefix.as_str()))
                .unwrap_or_else(|| panic!("no {key} in {call:?}"))
        }

        mod the_ignored_arbiter_key {
            use super::*;

            async fn answer(text: &str) -> Value {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD).holding(Some(text));
                let (status, body) = served.read().await;
                assert_eq!(status, 200, "{body}");
                serde_json::from_str(&body).unwrap()
            }

            #[tokio::test]
            async fn a_config_setting_the_key_to_any_value_answers_arbiter_set_and_no_error() {
                for value in ["true", "false", "foundry-arbiter", "5", "{ login: x }"] {
                    let text = format!("{CONFIG}  arbiter: {value}\n");
                    let json = answer(&text).await;
                    assert_eq!(json["arbiter_set"], true, "{value}: {json}");
                    assert_eq!(json["errors"], json!([]), "{value}: {json}");
                }
            }

            #[tokio::test]
            async fn a_config_without_the_key_answers_no_arbiter_set() {
                let json = answer(CONFIG).await;
                assert!(json.get("arbiter_set").is_none(), "{json}");
            }

            #[tokio::test]
            async fn a_config_that_does_not_load_answers_no_arbiter_set_though_it_sets_the_key() {
                let text = format!("{BROKEN}  arbiter: true\n");
                let json = answer(&text).await;
                assert!(json.get("arbiter_set").is_none(), "{json}");
                assert_ne!(json["errors"], json!([]), "{json}");
            }
        }

        mod the_gate_and_the_review {
            use super::*;

            async fn answer(text: Option<&str>) -> Value {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD).holding(text);
                let (status, body) = served.read().await;
                assert_eq!(status, 200, "{body}");
                serde_json::from_str(&body).unwrap()
            }

            #[tokio::test]
            async fn a_config_that_loads_answers_how_many_gate_commands_it_runs() {
                let one = answer(Some(CONFIG)).await;
                assert_eq!(
                    one["gate"],
                    json!({ "commands": 1, "in_ci": false }),
                    "{one}"
                );
                let two = answer(Some(CHANGED)).await;
                assert_eq!(
                    two["gate"],
                    json!({ "commands": 2, "in_ci": false }),
                    "{two}"
                );
            }

            #[tokio::test]
            async fn a_config_whose_gate_is_ci_says_so() {
                let text = format!("{CONFIG}  gate_in_ci: true\n  required_checks: [check]\n");
                let json = answer(Some(&text)).await;
                assert_eq!(json["errors"], json!([]), "{json}");
                assert_eq!(json["gate"]["in_ci"], true, "{json}");
            }

            #[tokio::test]
            async fn a_config_that_loads_answers_the_review_it_resolves_to() {
                for (line, review) in [
                    ("", "off"),
                    ("  review: off\n", "off"),
                    ("  review_gate: true\n", "review-gate"),
                    ("  review: review-gate\n", "review-gate"),
                    ("  review: council\n", "council"),
                    ("  review: shadow\n", "shadow"),
                ] {
                    let json = answer(Some(&format!("{CONFIG}{line}"))).await;
                    assert_eq!(json["errors"], json!([]), "{line}: {json}");
                    assert_eq!(json["review"], review, "{line}: {json}");
                }
            }

            #[tokio::test]
            async fn a_config_that_is_missing_or_does_not_load_answers_neither() {
                let asks = format!("{BROKEN}  review: council\n");
                for text in [None, Some(asks.as_str())] {
                    let json = answer(text).await;
                    assert_ne!(json["errors"], json!([]), "{json}");
                    assert!(json.get("gate").is_none(), "{json}");
                    assert!(json.get("review").is_none(), "{json}");
                }
            }
        }

        mod the_council_gate {
            use super::*;

            #[tokio::test]
            async fn a_config_with_no_review_key_answers_the_review_the_projects_gate_asks_for() {
                for (gate, followed) in [
                    (None, "review-gate"),
                    (Some(CouncilGate::Off), "review-gate"),
                    (Some(CouncilGate::Advises), "shadow"),
                    (Some(CouncilGate::Decides), "council"),
                ] {
                    for (line, review) in [
                        ("", "off"),
                        ("  review_gate: true\n", followed),
                        (
                            "  review_gate: true\n  review: review-gate\n",
                            "review-gate",
                        ),
                        ("  review: council\n", "council"),
                    ] {
                        let served = Config::new(Setup {
                            gate,
                            ..Setup::default()
                        })
                        .await;
                        let text = format!("{CONFIG}{line}");
                        served.on_github(HEAD).holding(Some(&text));
                        let (status, body) = served.read().await;
                        assert_eq!(status, 200, "{body}");
                        let json: Value = serde_json::from_str(&body).unwrap();
                        assert_eq!(json["errors"], json!([]), "{gate:?} {line}: {json}");
                        assert_eq!(json["review"], review, "{gate:?} {line}: {json}");
                    }
                }
            }

            #[tokio::test]
            async fn the_answer_says_whether_the_file_has_a_review_key_of_its_own() {
                for (line, set) in [
                    ("", None),
                    ("  review_gate: true\n", None),
                    ("  review_gate: true\n  review: review-gate\n", Some(true)),
                    ("  review: council\n", Some(true)),
                    ("  review: \"off\"\n", Some(true)),
                ] {
                    let served = Config::new(Setup::default()).await;
                    served
                        .on_github(HEAD)
                        .holding(Some(&format!("{CONFIG}{line}")));
                    let (status, body) = served.read().await;
                    assert_eq!(status, 200, "{body}");
                    let json: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(json["errors"], json!([]), "{line}: {json}");
                    assert_eq!(
                        json.get("review_set"),
                        set.map(Value::from).as_ref(),
                        "{line}: {json}"
                    );
                }
            }
        }

        mod the_merge_notes {
            use super::*;

            async fn answer(text: &str) -> Value {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD).holding(Some(text));
                let (status, body) = served.read().await;
                assert_eq!(status, 200, "{body}");
                serde_json::from_str(&body).unwrap()
            }

            #[tokio::test]
            async fn a_config_that_loads_with_one_note_answers_its_text() {
                let text = CONFIG.replace("autonomy: pr", "autonomy: merge");
                let json = answer(&text).await;
                assert_eq!(
                    json["merge_notes"],
                    json!([
                        "factory.autonomy: merge needs factory.review: council; the factory will not merge."
                    ]),
                    "{json}"
                );
                assert_eq!(json["errors"], json!([]), "{json}");
            }

            #[tokio::test]
            async fn a_config_with_nothing_to_say_leaves_the_key_out() {
                let json = answer(CONFIG).await;
                assert!(json.get("merge_notes").is_none(), "{json}");
            }

            #[tokio::test]
            async fn a_config_that_does_not_load_leaves_the_key_out_though_it_asks_for_merge() {
                let json = answer(BROKEN).await;
                assert!(json.get("merge_notes").is_none(), "{json}");
                assert_ne!(json["errors"], json!([]), "{json}");
            }
        }

        mod the_limits_in_effect {
            use super::*;

            async fn answer(text: Option<&str>) -> Value {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD).holding(text);
                let (status, body) = served.read().await;
                assert_eq!(status, 200, "{body}");
                serde_json::from_str(&body).unwrap()
            }

            fn limit(key: &str, value: u64, default: bool) -> Value {
                json!({ "key": key, "value": value, "default": default })
            }

            #[tokio::test]
            async fn a_config_that_loads_answers_every_limit_in_loader_order_marking_the_defaults()
            {
                let json = answer(Some(CONFIG)).await;
                assert_eq!(
                    json["limits"],
                    json!([
                        limit("minutes", 60, false),
                        limit("gate_retries", 1, false),
                        limit("checks_minutes", 30, true),
                        limit("interruption_resumes", 2, true),
                        limit("review_rounds", 10, true),
                        limit("stuck_rounds", 0, true),
                        limit("stuck_window_hours", 24, true),
                    ]),
                    "{json}"
                );
            }

            #[tokio::test]
            async fn a_limit_the_file_sets_reads_as_set_even_at_its_default_value() {
                let text = CONFIG.replace(
                    "limits: { minutes: 60, gate_retries: 1 }",
                    "limits: { minutes: 180, gate_retries: 0, stuck_rounds: 0 }",
                );
                let json = answer(Some(&text)).await;
                let limits = json["limits"].as_array().unwrap();
                let set: Vec<&str> = limits
                    .iter()
                    .filter(|l| l["default"] == false)
                    .map(|l| l["key"].as_str().unwrap())
                    .collect();
                assert_eq!(set, ["minutes", "gate_retries", "stuck_rounds"], "{json}");
                assert_eq!(limits[0]["value"], 180);
            }

            #[tokio::test]
            async fn a_config_that_does_not_load_answers_no_limits() {
                let json = answer(Some(BROKEN)).await;
                assert_ne!(json["errors"], json!([]), "{json}");
                assert!(json.get("limits").is_none(), "{json}");
            }

            #[tokio::test]
            async fn a_missing_config_answers_no_limits() {
                let json = answer(None).await;
                assert!(json.get("limits").is_none(), "{json}");
            }
        }

        #[tokio::test]
        async fn a_read_answers_the_config_at_the_tip_of_the_default_branch_as_the_first_login() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(Some(CONFIG));
            let (status, body) = served.read().await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                json,
                json!({
                    "text": CONFIG,
                    "head": HEAD,
                    "branch": "main",
                    "errors": [],
                    "limits": [
                        { "key": "minutes", "value": 60, "default": false },
                        { "key": "gate_retries", "value": 1, "default": false },
                        { "key": "checks_minutes", "value": 30, "default": true },
                        { "key": "interruption_resumes", "value": 2, "default": true },
                        { "key": "review_rounds", "value": 10, "default": true },
                        { "key": "stuck_rounds", "value": 0, "default": true },
                        { "key": "stuck_window_hours", "value": 24, "default": true },
                    ],
                    "gate": { "commands": 1, "in_ci": false },
                    "review": "off",
                })
            );
            assert_eq!(*served.tokens.asked.lock().unwrap(), [LOGIN]);
            assert!(served.writes().is_empty());
        }

        #[tokio::test]
        async fn a_read_of_a_config_that_does_not_load_lists_every_error_parse_gives() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(Some(BROKEN));
            let (status, body) = served.read().await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["text"], BROKEN);
            assert_eq!(json["errors"], problems(BROKEN));
        }

        #[tokio::test]
        async fn a_read_of_an_error_with_no_field_names_no_field() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(Some("factory: [\n"));
            let (status, body) = served.read().await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            let errors = json["errors"].as_array().unwrap();
            assert_eq!(errors.len(), 1, "{body}");
            assert!(errors[0].get("field").is_none(), "{body}");
            assert!(
                errors[0]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("not valid YAML"),
                "{body}"
            );
        }

        #[tokio::test]
        async fn a_read_of_a_missing_config_answers_no_text_and_says_it_is_missing() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(None);
            let (status, body) = served.read().await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                json,
                json!({
                    "text": "",
                    "head": HEAD,
                    "branch": "main",
                    "errors": [{ "message": "the .dw/config.yml on main is missing" }],
                })
            );
        }

        #[tokio::test]
        async fn an_unknown_project_is_404_and_reads_nothing() {
            let served = Config::new(Setup::default()).await;
            let path = format!("/api/projects/{}/factory-config", ProjectId::random());
            let (status, body) = served.call("GET", &path, None, false).await;
            assert_eq!(status, 404, "{body}");
            let (status, body) = served
                .call(
                    "POST",
                    &path,
                    Some(json!({ "text": CHANGED, "head": HEAD })),
                    false,
                )
                .await;
            assert_eq!(status, 404, "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_project_whose_repo_is_not_on_github_is_422_and_reads_nothing() {
            let served = Config::new(Setup {
                repo: "https://gitlab.com/rawphp/softfac",
                ..Setup::default()
            })
            .await;
            let (status, body) = served.read().await;
            assert_eq!(status, 422, "{body}");
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 422, "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_project_with_no_factory_login_is_409_and_reads_nothing() {
            for logins in [None, Some(Vec::new())] {
                let served = Config::new(Setup {
                    logins,
                    ..Setup::default()
                })
                .await;
                let (status, body) = served.read().await;
                assert_eq!(status, 409, "{body}");
                let (status, body) = served.propose(CHANGED, HEAD).await;
                assert_eq!(status, 409, "{body}");
                assert_eq!(reason_of(&body), None, "{body}");
                assert!(served.fake.calls().is_empty());
            }
        }

        #[tokio::test]
        async fn a_first_login_this_machine_holds_no_token_for_is_409_naming_it() {
            let served = Config::new(Setup {
                token_for: Some("rawphp"),
                ..Setup::default()
            })
            .await;
            let (status, body) = served.read().await;
            assert_eq!(status, 409, "{body}");
            assert!(error_of(&body).contains(LOGIN), "{body}");
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 409, "{body}");
            assert!(error_of(&body).contains(LOGIN), "{body}");
            assert_eq!(reason_of(&body), None, "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_proposal_parse_refuses_is_422_with_every_error_and_reads_and_writes_nothing() {
            let served = Config::new(Setup::default()).await;
            let (status, body) = served.propose(BROKEN, HEAD).await;
            assert_eq!(status, 422, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["errors"], problems(BROKEN));
            assert!(json["error"].as_str().is_some(), "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_proposal_against_a_head_the_branch_moved_from_is_409_and_writes_nothing() {
            let served = Config::new(Setup::default()).await;
            served.on_github(MOVED).holding(Some(CONFIG));
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 409, "{body}");
            assert_eq!(
                error_of(&body),
                "the default branch moved since you read the config: look again"
            );
            assert_eq!(reason_of(&body), None, "{body}");
            assert!(served.writes().is_empty(), "{:?}", served.fake.calls());
        }

        #[tokio::test]
        async fn a_proposal_of_the_text_already_at_head_is_422_nothing_changed() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(Some(CONFIG));
            let (status, body) = served.propose(CONFIG, HEAD).await;
            assert_eq!(status, 422, "{body}");
            assert_eq!(error_of(&body), "nothing changed");
            assert!(served.writes().is_empty(), "{:?}", served.fake.calls());
        }

        #[tokio::test]
        async fn a_proposal_commits_to_a_new_branch_at_head_and_opens_a_pull_request_into_the_default_branch()
         {
            let served = Config::new(Setup::default()).await;
            served
                .on_github(HEAD)
                .holding(Some(CONFIG))
                .holding(Some(CONFIG));
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::ok("{}"))
                .then(Answer::ok(
                    r#"{"number":51,"html_url":"https://github.com/rawphp/softfac/pull/51"}"#,
                ));
            let before = now();
            let (status, body) = served.propose(CHANGED, HEAD).await;
            let after = now();
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                json,
                json!({ "url": "https://github.com/rawphp/softfac/pull/51", "number": 51 })
            );
            let writes = served.writes();
            assert_eq!(writes.len(), 3, "{writes:?}");
            let made = arg(&writes[0], "ref");
            let branch = made.strip_prefix("refs/heads/").unwrap();
            let seconds: u64 = branch
                .strip_prefix("foundry/config-")
                .unwrap_or_else(|| panic!("{branch}"))
                .parse()
                .unwrap();
            assert!((before..=after).contains(&seconds), "{seconds}");
            assert_eq!(arg(&writes[0], "sha"), HEAD);
            assert_eq!(writes[1][3], "repos/rawphp/softfac/contents/.dw/config.yml");
            assert_eq!(arg(&writes[1], "message"), TITLE);
            assert_eq!(arg(&writes[1], "content"), standard_base64(CHANGED));
            assert_eq!(arg(&writes[1], "branch"), branch);
            assert_eq!(arg(&writes[1], "sha"), BLOB);
            assert_eq!(writes[2][3], "repos/rawphp/softfac/pulls");
            assert_eq!(arg(&writes[2], "title"), TITLE);
            assert_eq!(arg(&writes[2], "head"), branch);
            assert_eq!(arg(&writes[2], "base"), "main");
            assert_eq!(*served.tokens.asked.lock().unwrap(), [LOGIN]);
        }

        #[tokio::test]
        async fn a_proposal_for_a_branch_with_no_config_creates_the_file() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(None).holding(None);
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::ok("{}"))
                .then(Answer::ok(
                    r#"{"number":52,"html_url":"https://github.com/rawphp/softfac/pull/52"}"#,
                ));
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 200, "{body}");
            let writes = served.writes();
            assert_eq!(writes.len(), 3, "{writes:?}");
            assert!(
                !writes[1].iter().any(|arg| arg.starts_with("sha=")),
                "{writes:?}"
            );
        }

        #[tokio::test]
        async fn a_token_in_a_github_failure_reaches_neither_the_answer_nor_a_log_line() {
            let logged = crate::test_log::Logged::everywhere();
            let served = Config::new(Setup::default()).await;
            served
                .on_github(HEAD)
                .holding(Some(CONFIG))
                .holding(Some(CONFIG));
            let refusal = format!("gh: token {TOKEN} was refused (HTTP 422)\n");
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::fail(1, &refusal));
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 502, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(body.contains("[hidden]"), "{body}");
            let unanswered = Config::new(Setup::default()).await;
            ready_to_write(&unanswered);
            unanswered
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::ok("{}"))
                .then(Answer::fail(
                    1,
                    format!("gh: token {TOKEN} met a Server Error (HTTP 502)\n"),
                ));
            let (status, body) = unanswered.propose(CHANGED, HEAD).await;
            assert_eq!(status, 502, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(body.contains("[hidden]"), "{body}");
            let read = Config::new(Setup::default()).await;
            read.fake
                .on(["api", "repos/rawphp/softfac"], Answer::fail(1, &refusal));
            let (status, body) = read.read().await;
            assert_eq!(status, 502, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(body.contains("[hidden]"), "{body}");
            assert!(!logged.text().contains(TOKEN));
        }

        #[tokio::test]
        async fn a_machine_that_does_not_act_carries_a_read_and_a_proposal_to_the_one_that_does() {
            let peer = MachineId::random();
            let paths = Arc::new(Mutex::new(Vec::new()));
            let sent = Arc::new(Mutex::new(Vec::new()));
            let typed = Arc::new(Mutex::new(Vec::new()));
            let answered = r#"{"url":"https://github.com/rawphp/softfac/pull/9","number":9}"#;
            let served = Config::new(Setup {
                acting_peer: Some(peer),
                dialer: Arc::new(Answers {
                    status: 200,
                    body: answered,
                    paths: paths.clone(),
                    sent: sent.clone(),
                    typed: typed.clone(),
                }),
                ..Setup::default()
            })
            .await;
            served.link(peer).await;
            let (status, body) = served.read().await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(body, answered);
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(body, answered);
            assert_eq!(
                *paths.lock().unwrap(),
                [format!("{}/read", served.path()), served.path()]
            );
            let carried: Value = serde_json::from_slice(&sent.lock().unwrap()[1]).unwrap();
            assert_eq!(carried, json!({ "text": CHANGED, "head": HEAD }));
            assert_eq!(
                *typed.lock().unwrap(),
                [None, Some("application/json".to_owned())]
            );
            assert!(served.fake.calls().is_empty());
            assert!(served.tokens.asked.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn a_carried_proposal_whose_answer_is_lost_is_504_saying_a_branch_and_pull_request_may_be_open()
         {
            let peer = MachineId::random();
            let served = Config::new(Setup {
                acting_peer: Some(peer),
                dialer: Arc::new(HangsUp),
                ..Setup::default()
            })
            .await;
            served.link(peer).await;
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 504, "{body}");
            let said = error_of(&body);
            assert!(said.contains("trilogy-mac"), "{said}");
            assert!(said.contains("foundry/config-"), "{said}");
            assert!(said.contains("pull request"), "{said}");
            assert!(said.contains("before proposing again"), "{said}");
            assert_eq!(reason_of(&body).as_deref(), Some("may_have_run"), "{body}");
            let (status, body) = served.read().await;
            assert_eq!(status, 504, "{body}");
            assert!(!error_of(&body).contains("pull request"), "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_carried_request_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
            let peer = MachineId::random();
            let paths = Arc::new(Mutex::new(Vec::new()));
            let sent = Arc::new(Mutex::new(Vec::new()));
            let served = Config::new(Setup {
                acting_peer: Some(peer),
                dialer: Arc::new(Answers {
                    status: 200,
                    body: "{}",
                    paths: paths.clone(),
                    sent: sent.clone(),
                    typed: Arc::new(Mutex::new(Vec::new())),
                }),
                ..Setup::default()
            })
            .await;
            served.link(peer).await;
            let read = format!("{}/read", served.path());
            let (status, body) = served.call("POST", &read, None, true).await;
            assert_eq!(status, 503, "{body}");
            assert!(error_of(&body).contains("no longer acts"), "{body}");
            let (status, body) = served
                .call(
                    "POST",
                    &served.path(),
                    Some(json!({ "text": CHANGED, "head": HEAD })),
                    true,
                )
                .await;
            assert_eq!(status, 503, "{body}");
            assert!(error_of(&body).contains("no longer acts"), "{body}");
            assert!(paths.lock().unwrap().is_empty());
            assert!(served.fake.calls().is_empty());
        }

        fn ready_to_write(served: &Config) {
            served
                .on_github(HEAD)
                .holding(Some(CONFIG))
                .holding(Some(CONFIG));
        }

        fn branch_made(served: &Config) -> String {
            let writes = served.writes();
            arg(&writes[0], "ref")
                .strip_prefix("refs/heads/")
                .unwrap_or_else(|| panic!("{writes:?}"))
                .to_owned()
        }

        fn no_deletes_or_pulls_after(served: &Config, writes: usize) {
            let made = served.writes();
            assert_eq!(made.len(), writes, "{made:?}");
            assert!(
                !made
                    .iter()
                    .any(|call| call.iter().any(|arg| arg == "DELETE")),
                "{made:?}"
            );
        }

        #[tokio::test]
        async fn a_proposal_larger_than_a_config_may_be_is_422_and_reads_nothing() {
            let served = Config::new(Setup::default()).await;
            let size = usize::try_from(crate::factory::github::read::MAX_FILE_BYTES).unwrap() + 1;
            let text = format!("{CHANGED}#{}\n", "x".repeat(size));
            let (status, body) = served.propose(&text, HEAD).await;
            assert_eq!(status, 422, "{body}");
            assert!(error_of(&body).contains("bytes"), "{body}");
            assert!(served.fake.calls().is_empty());
        }

        #[tokio::test]
        async fn a_proposal_of_exactly_the_most_a_config_may_be_passes_the_size_check() {
            let served = Config::new(Setup::default()).await;
            served.on_github(MOVED);
            let most = usize::try_from(crate::factory::github::read::MAX_FILE_BYTES).unwrap();
            let text = format!("{CHANGED}#{}\n", "x".repeat(most - CHANGED.len() - 2));
            assert_eq!(text.len(), most);
            let (status, body) = served.propose(&text, HEAD).await;
            assert_eq!(status, 409, "{body}");
        }

        #[tokio::test]
        async fn a_branch_github_gives_no_answer_to_is_504_naming_it() {
            let served = Config::new(Setup::default()).await;
            ready_to_write(&served);
            served.fake.then(Answer::TimedOut);
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 504, "{body}");
            assert!(error_of(&body).contains(&branch_made(&served)), "{body}");
            assert_eq!(reason_of(&body).as_deref(), Some("may_have_run"), "{body}");
            no_deletes_or_pulls_after(&served, 1);
        }

        #[tokio::test]
        async fn a_commit_github_refuses_is_502_naming_the_branch_and_opens_no_pull_request() {
            let served = Config::new(Setup::default()).await;
            ready_to_write(&served);
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::fail(1, "gh: sha does not match (HTTP 409)\n"));
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 502, "{body}");
            assert!(error_of(&body).contains(&branch_made(&served)), "{body}");
            assert_eq!(reason_of(&body).as_deref(), Some("may_have_run"), "{body}");
            assert!(
                error_of(&body).contains("no pull request was opened"),
                "{body}"
            );
            assert!(!error_of(&body).contains("may be open"), "{body}");
            no_deletes_or_pulls_after(&served, 2);
        }

        #[tokio::test]
        async fn a_pull_request_github_refuses_is_502_naming_the_branch_and_deletes_nothing() {
            let served = Config::new(Setup::default()).await;
            ready_to_write(&served);
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::ok("{}"))
                .then(Answer::fail(1, "gh: Validation Failed (HTTP 422)\n"));
            let (status, body) = served.propose(CHANGED, HEAD).await;
            assert_eq!(status, 502, "{body}");
            assert!(error_of(&body).contains(&branch_made(&served)), "{body}");
            assert_eq!(reason_of(&body).as_deref(), Some("may_have_run"), "{body}");
            assert!(error_of(&body).contains("may be open"), "{body}");
            no_deletes_or_pulls_after(&served, 3);
        }

        #[tokio::test]
        async fn a_pull_request_github_gives_no_answer_to_is_504_and_a_5xx_is_502_naming_the_branch_it_keeps()
         {
            for (unanswered, expected) in [
                (Answer::fail(1, "gh: HTTP 502\n"), 502),
                (Answer::fail(1, "gh: Server Error (HTTP 500)\n"), 502),
                (Answer::TimedOut, 504),
            ] {
                let served = Config::new(Setup::default()).await;
                ready_to_write(&served);
                served
                    .fake
                    .then(Answer::ok("{}"))
                    .then(Answer::ok("{}"))
                    .then(unanswered);
                let (status, body) = served.propose(CHANGED, HEAD).await;
                assert_eq!(status, expected, "{body}");
                assert!(error_of(&body).contains(&branch_made(&served)), "{body}");
                assert_eq!(reason_of(&body).as_deref(), Some("may_have_run"), "{body}");
                no_deletes_or_pulls_after(&served, 3);
            }
        }

        #[tokio::test]
        async fn a_token_github_refuses_at_the_branch_the_commit_or_the_pull_request_is_409_naming_the_branch()
         {
            for refused_at in 0..3 {
                let served = Config::new(Setup::default()).await;
                ready_to_write(&served);
                for _ in 0..refused_at {
                    served.fake.then(Answer::ok("{}"));
                }
                served
                    .fake
                    .then(Answer::fail(1, "gh: Bad credentials (HTTP 401)\n"));
                let (status, body) = served.propose(CHANGED, HEAD).await;
                assert_eq!(status, 409, "step {refused_at}: {body}");
                assert!(
                    error_of(&body).contains(&branch_made(&served)),
                    "step {refused_at}: {body}"
                );
                assert_eq!(
                    reason_of(&body).as_deref(),
                    Some("may_have_run"),
                    "step {refused_at}: {body}"
                );
                no_deletes_or_pulls_after(&served, refused_at + 1);
            }
        }

        #[tokio::test]
        async fn a_token_github_refuses_is_409_and_one_it_gives_no_answer_with_is_504() {
            let served = Config::new(Setup::default()).await;
            served.fake.on(
                ["api", "repos/rawphp/softfac"],
                Answer::fail(1, "gh: Bad credentials (HTTP 401)\n"),
            );
            let (status, body) = served.read().await;
            assert_eq!(status, 409, "{body}");
            let served = Config::new(Setup::default()).await;
            served
                .fake
                .on(["api", "repos/rawphp/softfac"], Answer::TimedOut);
            let (status, body) = served.read().await;
            assert_eq!(status, 504, "{body}");
            for refused in [
                "gh: Validation Failed (HTTP 422)\n",
                "gh: HTTP 503\n",
                "gh: Server Error (HTTP 500)\n",
                "gh: HTTP 5021\n",
                "gh: HTTP 50\n",
            ] {
                let served = Config::new(Setup::default()).await;
                served
                    .fake
                    .on(["api", "repos/rawphp/softfac"], Answer::fail(1, refused));
                let (status, body) = served.read().await;
                assert_eq!(status, 502, "{body}");
            }
        }

        #[tokio::test]
        async fn a_config_github_gives_no_answer_or_a_5xx_for_is_never_read_as_missing() {
            for (unanswered, expected) in [
                (Answer::fail(1, "gh: Server Error (HTTP 500)\n"), 502),
                (Answer::TimedOut, 504),
            ] {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD);
                served
                    .fake
                    .on([String::from("api"), contents_at(HEAD)], unanswered);
                let (status, body) = served.read().await;
                assert_eq!(status, expected, "{body}");
                assert!(!body.contains("missing"), "{body}");
                assert!(!body.contains("\"text\""), "{body}");
            }
        }

        #[tokio::test]
        async fn a_proposal_whose_config_github_gives_no_answer_or_a_5xx_for_writes_nothing() {
            for (unanswered, expected) in [
                (Answer::fail(1, "gh: Server Error (HTTP 500)\n"), 502),
                (Answer::TimedOut, 504),
            ] {
                let served = Config::new(Setup::default()).await;
                served.on_github(HEAD);
                served
                    .fake
                    .on([String::from("api"), contents_at(HEAD)], unanswered);
                let (status, body) = served.propose(CHANGED, HEAD).await;
                assert_eq!(status, expected, "{body}");
                assert!(served.writes().is_empty(), "{:?}", served.writes());
            }
        }

        #[tokio::test]
        async fn a_carried_request_on_the_machine_that_acts_is_served_there() {
            let served = Config::new(Setup::default()).await;
            served.on_github(HEAD).holding(Some(CONFIG));
            let read = format!("{}/read", served.path());
            let (status, body) = served.call("POST", &read, None, true).await;
            assert_eq!(status, 200, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["text"], CONFIG);
            ready_to_write(&served);
            served
                .fake
                .then(Answer::ok("{}"))
                .then(Answer::ok("{}"))
                .then(Answer::ok(
                    r#"{"number":53,"html_url":"https://github.com/rawphp/softfac/pull/53"}"#,
                ));
            let (status, body) = served
                .call(
                    "POST",
                    &served.path(),
                    Some(json!({ "text": CHANGED, "head": HEAD })),
                    true,
                )
                .await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["number"], 53);
        }
    }
}
