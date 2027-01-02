use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use foundry_proto::factory::{Follows, ProjectFactory};
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::{CouncilGate, Edit, KeptFactory, Project, SharedSettings};
use futures::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};

use super::{View, ledger_here, read, to_json};
use crate::api::council_settings::refuse_until_ready;
use crate::api::{ApiError, blocking, carry, on_store, parse_id, unprocessable_field};
use crate::factory::config;
use crate::factory::github_repo;
use crate::factory::ledger::list::unfinished_events;
use crate::factory::runs::RunError;
use crate::factory::runs::gating::{KeptBecause, KeptPull, kept_by_review_gate};
use crate::factory::runs::question::History;
use crate::factory::vims::rules;

const PATH: &str = "/api/council/decides";

const READ: &str = "/api/council/decides/read";

const NOT_HERE: &str = "this machine no longer acts as coordinator, so nothing was read; send it \
                        again";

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
        let branch = hosts.code.default_branch(&repo).ok()?;
        let tip = hosts.code.branch_tip(&repo, &branch).ok()?;
        config::read_at(&*hosts.code, &repo, &branch, &tip)
            .ok()?
            .ok()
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

async fn kept(
    view: &View,
    settings: &SharedSettings,
    project: &Project,
) -> Result<DecidesFor, ApiError> {
    let ledger = ledger_here(view, 0);
    let store = view.store.clone();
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
        unfinished_events(&store, &repo)
            .map_err(|fault| fault.to_string())?
            .iter()
            .filter_map(|(run, events)| kept_by_review_gate(&history, run, events).transpose())
            .collect::<Result<Vec<KeptPull>, RunError>>()
            .map_err(|fault| fault.to_string())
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
        let sent = view
            .carry_to(acting, READ, Some("application/json"), body.as_bytes())
            .await;
        return Ok(sent);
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
    if let Some(answer) = view.at_coordinator(&headers, PATH, &body).await? {
        return Ok(answer);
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
        let held = settings.project_factory.get(&project.id).cloned();
        let edit = Edit::SetProjectFactory {
            project: project.id,
            factory: ProjectFactory {
                council_gate: Some(CouncilGate::Decides),
                ..held.unwrap_or_default()
            },
            fields: Vec::new(),
            keeps: ALL_BUT_THE_GATE,
        };
        if let Err(fault) = view.edit(edit).await {
            return Err(after(fault, &saved, &project.name));
        }
        saved.push(&project.name);
    }
    view.answer(to_json(&CouncilDecidesSaved { saved: true })?)
        .await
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
        other => other,
    }
}
