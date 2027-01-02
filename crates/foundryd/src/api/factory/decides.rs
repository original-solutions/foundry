use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use foundry_proto::factory::{Follows, ProjectFactory};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{CouncilGate, Edit, KeptFactory, Project, SharedSettings};
use futures::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};

use super::{View, ledger_here, read, to_json};
use crate::api::council_settings::refuse_until_ready;
use crate::api::{ApiError, blocking, carry, on_store, parse_id, unprocessable_field};
use crate::factory::config;
use crate::factory::github::CodeHost;
use crate::factory::github_repo;
use crate::factory::ledger::list::standing_events;
use crate::factory::runs::gating::{KeptBecause, KeptPull, kept_by_review_gate};
use crate::factory::runs::question::History;
use crate::factory::vims::rules;
use crate::sessions::account_choice::listed_name;
use crate::sync::call::{Answer, CallError};

const PATH: &str = "/api/council/decides";

const READ: &str = "/api/council/decides/read";

const NOT_HERE: &str = "this machine no longer acts as coordinator, so nothing was read; send it \
                        again";

const NOT_SAVED: &str = "this machine no longer acts as coordinator, so nothing was saved; send \
                         it again";

#[derive(Deserialize)]
pub(super) struct Of {
    project: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Asked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<ProjectId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Chosen {
    projects: Vec<ProjectId>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilDecides {
    projects: Vec<DecidesFor>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<DecidesNotFor>>"))]
    left: Vec<DecidesNotFor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    refused: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DecidesFor {
    id: ProjectId,
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<u32>>"))]
    passed: Vec<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<u32>>"))]
    open_finding: Vec<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<u32>>"))]
    in_review: Vec<u64>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DecidesNotFor {
    id: ProjectId,
    name: String,
    why: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilDecidesSaved {
    saved: bool,
}

fn refused(why: String) -> ApiError {
    unprocessable_field(why, rules::field::COUNCIL_GATE)
}

pub(super) fn not_advising(settings: &SharedSettings, project: &Project) -> Option<String> {
    (settings.council_gate(project.id) != CouncilGate::Advises).then(|| {
        format!(
            "The council can decide only for a project it advises on. Choose Advises for {} first.",
            project.name
        )
    })
}

pub(super) async fn council_ready(view: &View, settings: &SharedSettings) -> Result<(), ApiError> {
    refuse_until_ready(
        &view.store,
        view.peers.me(),
        &settings.council,
        settings,
        rules::field::COUNCIL_GATE,
    )
    .await
}

pub(super) async fn out_of_reach(
    view: &View,
    project: &Project,
    logins: Vec<String>,
) -> Result<Option<String>, ApiError> {
    let github = view.github.clone();
    let repo = github_repo(&project.repo);
    let read = blocking(move || {
        let repo = repo?;
        let hosts = github.as_ref().and_then(|github| github(&repo, &logins))?;
        config::read_default(&*hosts.code, &repo).ok()?.ok()
    })
    .await?;
    let name = &project.name;
    Ok(match read {
        None => Some(format!(
            "The council cannot decide for {name}: its .dw/config.yml could not be read."
        )),
        Some(file) if file.review_set => Some(format!(
            "The council cannot decide for {name}: its .dw/config.yml sets review."
        )),
        Some(file) if !file.review_gate => Some(format!(
            "The council cannot decide for {name}: it has no review."
        )),
        Some(_) => None,
    })
}

fn logins_of(settings: &SharedSettings, project: ProjectId) -> Vec<String> {
    let held = settings.project_factory.get(&project);
    held.map(|held| held.logins.clone()).unwrap_or_default()
}

fn still_open<G: CodeHost + ?Sized>(code: &G, repo: &str, pr: u64) -> Result<bool, String> {
    let read = code.pull_request(repo, pr);
    let read = read.map_err(|fault| fault.to_string())?;
    Ok(read.is_some_and(|pull| pull.open))
}

async fn kept(
    view: &View,
    settings: &SharedSettings,
    project: &Project,
) -> Result<DecidesFor, ApiError> {
    let ledger = ledger_here(view, 0);
    let store = view.store.clone();
    let github = view.github.clone();
    let logins = logins_of(settings, project.id);
    let repo = github_repo(&project.repo).unwrap_or_default();
    let director = settings
        .project_factory
        .get(&project.id)
        .map(|held| held.director.clone())
        .unwrap_or_default();
    let read = blocking(move || {
        let history = History {
            ledger: &ledger,
            repo: &repo,
            director: &director,
        };
        let mut pulls: Vec<KeptPull> = Vec::new();
        for (run, events) in standing_events(&store, &repo).map_err(|fault| fault.to_string())? {
            let kept = kept_by_review_gate(&history, &run, &events);
            pulls.extend(kept.map_err(|fault| fault.to_string())?);
        }
        if !pulls.iter().any(|kept| kept.left) {
            return Ok(pulls);
        }
        let Some(hosts) = github.as_ref().and_then(|github| github(&repo, &logins)) else {
            return Err("GitHub cannot be read from here".to_owned());
        };
        let mut open = Vec::new();
        for kept in pulls {
            if !kept.left || still_open(&*hosts.code, &repo, kept.pr)? {
                open.push(kept);
            }
        }
        Ok(open)
    })
    .await?;
    let pulls = match read {
        Ok(pulls) => pulls,
        Err(fault) => {
            return Err(ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                view.hide(format!(
                    "the pull requests of {:?} could not be read: {fault}",
                    project.name
                ))
                .await,
            ));
        }
    };
    let of = |because: KeptBecause| {
        let held = pulls.iter().filter(|kept| kept.because == because);
        let mut held: Vec<u64> = held.map(|kept| kept.pr).collect();
        held.sort_unstable();
        held.dedup();
        held
    };
    Ok(DecidesFor {
        id: project.id,
        name: project.name.clone(),
        passed: of(KeptBecause::Passed),
        open_finding: of(KeptBecause::OpenFinding),
        in_review: of(KeptBecause::InReview),
    })
}

pub(super) async fn what_would_change(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Query(of): Query<Of>,
) -> Result<Response, ApiError> {
    let project = of
        .project
        .as_deref()
        .map(|id| parse_id(id, "project", ProjectId))
        .transpose()?;
    answer_for(&view, &headers, Asked { project }).await
}

pub(super) async fn what_a_peer_would_change(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let asked: Asked = read(&body)?;
    answer_for(&view, &headers, asked).await
}

async fn answer_for(view: &View, headers: &HeaderMap, asked: Asked) -> Result<Response, ApiError> {
    let elsewhere =
        carry::acting_elsewhere(&view.coordinator, &view.peers, headers, NOT_HERE).await?;
    if let Some(acting) = elsewhere {
        let body = to_json(&asked)?.to_string();
        return carried(view, acting, READ, body.as_bytes()).await;
    }
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let (projects, left): (Vec<&Project>, Vec<DecidesNotFor>) = match asked.project {
        Some(id) => {
            let Some(project) = settings.project(id) else {
                return Err(ApiError::NotFound(format!("no project {id} here")));
            };
            match not_advising(&settings, project) {
                Some(why) => (Vec::new(), vec![left_out(project, why)]),
                None => (vec![project], Vec::new()),
            }
        }
        None => {
            let advised = settings
                .projects
                .iter()
                .filter(|project| not_advising(&settings, project).is_none());
            (advised.collect(), Vec::new())
        }
    };
    let mut answer = CouncilDecides {
        projects: Vec::new(),
        left,
        refused: None,
    };
    match council_ready(view, &settings).await {
        Ok(()) => {}
        Err(ApiError::Refused { message, .. }) => {
            answer.refused = Some(message);
            return view.answer(to_json(&answer)?).await;
        }
        Err(fault) => return Err(fault),
    }
    let reached = join_all(
        projects
            .iter()
            .map(|project| out_of_reach(view, project, logins_of(&settings, project.id))),
    )
    .await;
    for (project, why) in projects.into_iter().zip(reached) {
        match why? {
            Some(why) => answer.left.push(left_out(project, why)),
            None => answer.projects.push(kept(view, &settings, project).await?),
        }
    }
    view.answer(to_json(&answer)?).await
}

fn left_out(project: &Project, why: String) -> DecidesNotFor {
    DecidesNotFor {
        id: project.id,
        name: project.name.clone(),
        why,
    }
}

pub(super) async fn decide_for(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let chosen: Chosen = read(&body)?;
    let elsewhere =
        carry::acting_elsewhere(&view.coordinator, &view.peers, &headers, NOT_SAVED).await?;
    if let Some(acting) = elsewhere {
        return carried(&view, acting, PATH, &body).await;
    }
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let mut projects: Vec<&Project> = Vec::new();
    let mut named = HashSet::new();
    for id in chosen.projects {
        let Some(project) = settings.project(id) else {
            return Err(ApiError::NotFound(format!("no project {id} here")));
        };
        if named.insert(id) {
            projects.push(project);
        }
    }
    if projects.is_empty() {
        return Err(refused(
            "Name at least one project for the council to decide for.".to_owned(),
        ));
    }
    projects.retain(|project| !already_decides(&settings, project.id));
    if projects.is_empty() {
        return answer_saved(&view).await;
    }
    if let Some(why) = projects
        .iter()
        .find_map(|project| not_advising(&settings, project))
    {
        return Err(refused(why));
    }
    council_ready(&view, &settings).await?;
    let reached = try_join_all(
        projects
            .iter()
            .map(|project| out_of_reach(&view, project, logins_of(&settings, project.id))),
    )
    .await?;
    if let Some(why) = reached.into_iter().flatten().next() {
        return Err(refused(why));
    }
    view.readable().await?;
    let mut saved: Vec<&str> = Vec::new();
    for project in projects {
        if let Err(fault) = save_for(&view, project.id).await {
            return Err(after(fault, &saved, &project.name));
        }
        saved.push(&project.name);
    }
    answer_saved(&view).await
}

async fn answer_saved(view: &View) -> Result<Response, ApiError> {
    view.answer_made(to_json(&CouncilDecidesSaved { saved: true })?)
        .await
}

pub(super) fn already_decides(settings: &SharedSettings, project: ProjectId) -> bool {
    let held = settings.project_factory.get(&project);
    held.is_some_and(|held| held.council_gate == Some(CouncilGate::Decides))
}

pub(super) async fn still_advises(
    view: &View,
    id: ProjectId,
) -> Result<Option<SharedSettings>, ApiError> {
    let now = on_store(&view.store, |store| store.settings()).await?;
    if already_decides(&now, id) {
        return Ok(None);
    }
    let Some(project) = now.project(id) else {
        return Err(ApiError::NotFound(format!("no project {id} here")));
    };
    match not_advising(&now, project) {
        Some(why) => Err(refused(why)),
        None => Ok(Some(now)),
    }
}

async fn save_for(view: &View, project: ProjectId) -> Result<(), ApiError> {
    let Some(now) = still_advises(view, project).await? else {
        return Ok(());
    };
    let held = now.project_factory.get(&project).cloned();
    view.edit(Edit::SetProjectFactory {
        project,
        factory: ProjectFactory {
            council_gate: Some(CouncilGate::Decides),
            ..held.unwrap_or_default()
        },
        fields: Vec::new(),
        keeps: ALL_BUT_THE_GATE,
    })
    .await
    .map(drop)
}

async fn carried(
    view: &View,
    acting: MachineId,
    path: &str,
    body: &[u8],
) -> Result<Response, ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let name = listed_name(&settings, acting).unwrap_or_else(|| acting.to_string());
    let sent = view
        .peers
        .call(acting, path, Some("application/json"), body)
        .await;
    answer_of(sent, &name)
}

fn answer_of(sent: Result<Answer, CallError>, name: &str) -> Result<Response, ApiError> {
    match sent {
        Ok(answer) if carry::untaken(&answer) => Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "{name} runs an older Foundry, which cannot make the council the only gate: \
                 update {name}"
            ),
        )),
        Ok(answer) => Ok(carry::answered(answer)),
        Err(refused) => Ok(carry::not_carried(&refused)),
    }
}

const ALL_BUT_THE_GATE: KeptFactory = KeptFactory {
    machines: true,
    director: true,
    priority: true,
    logins: true,
    model: true,
    effort: true,
    builder: true,
    follows: Follows {
        login: true,
        on: true,
        priority: true,
    },
    council_gate: false,
};

fn after(fault: ApiError, saved: &[&str], stopped_at: &str) -> ApiError {
    if saved.is_empty() {
        return fault;
    }
    let done = format!(
        "The council now decides for {}, and the save stopped at {stopped_at}",
        saved.join(", ")
    );
    match fault {
        ApiError::Refused {
            status,
            message,
            field,
            runs,
        } => ApiError::Refused {
            status,
            message: format!("{done}: {message}"),
            field,
            runs,
        },
        ApiError::Rejected(status, message) => {
            ApiError::Rejected(status, format!("{done}: {message}"))
        }
        ApiError::NotFound(message) => ApiError::NotFound(format!("{done}: {message}")),
        ApiError::MayHaveRun(status, message) => {
            ApiError::MayHaveRun(status, format!("{done}: {message}"))
        }
        ApiError::NoLease(message) => ApiError::NoLease(format!("{done}: {message}")),
        ApiError::Store(error) => ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{done}: {error}"),
        ),
        other => other,
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use axum::response::IntoResponse;
    use serde_json::{Value, json};

    use super::*;

    async fn told(status: u16, body: &Value) -> (u16, Value) {
        let sent = Answer {
            status,
            body: Bytes::from(body.to_string()),
        };
        let answer = answer_of(Ok(sent), "foundry-w1").unwrap_or_else(IntoResponse::into_response);
        let status = answer.status().as_u16();
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
        (status, serde_json::from_slice(&body.unwrap()).unwrap())
    }

    #[tokio::test]
    async fn a_coordinator_too_old_to_serve_the_question_is_named_with_what_to_do() {
        let older = json!({ "error": "not taken", "reason": "not_carried" });
        let (status, body) = told(400, &older).await;
        assert_eq!(status, 503);
        let why = "foundry-w1 runs an older Foundry, which cannot make the council the only \
                   gate: update foundry-w1";
        assert_eq!(body["error"], json!(why));
        let refused = json!({ "error": "no", "field": "council_gate" });
        assert_eq!(told(422, &refused).await, (422, refused));
    }
}
