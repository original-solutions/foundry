use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::script::{FleetScript, HeldScript, ScriptChange, ScriptCopy, ScriptValues};
use foundry_proto::settings::{Edit, SharedSettings};
use foundry_proto::units::EpochMs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actions::conflict;
use super::carry::acting_elsewhere;
use super::{ApiError, Body, blocking, on_store, parse_id};
use crate::coordinator::Coordinator;
use crate::script_runs::shown::{self, Seen, Shown, Starts, Waiting, copies, starts_here};
use crate::scripts::listed::{carried, changed};
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::wall::system_ms;

const STARTS: &str = "/api/scripts/starts";

pub struct Parts {
    pub me: MachineId,
    pub home: PathBuf,
    pub coordinator: Arc<Coordinator>,
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
}

pub fn router(parts: Parts) -> Router {
    Router::new()
        .route("/api/scripts", get(list))
        .route(STARTS, post(starts))
        .route("/api/scripts/{name}", delete(take_off))
        .route("/api/scripts/{name}/on", post(turn_on))
        .route("/api/scripts/{name}/off", post(turn_off))
        .route("/api/scripts/{name}/values", put(set_values))
        .route("/api/scripts/{name}/version", post(use_version))
        .route(
            "/api/scripts/{name}/projects/{project}",
            put(add_project).delete(remove_project),
        )
        .with_state(Arc::new(parts))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnOn {
    #[serde(default)]
    projects: Option<Vec<ProjectId>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetValues {
    #[serde(default)]
    project: Option<ProjectId>,
    values: ScriptValues,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UseVersion {
    digest: String,
}

#[derive(Serialize)]
struct FellBack {
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<ProjectId>,
    setting: String,
}

#[derive(Default, Serialize)]
struct Saved {
    given_up: usize,
    fell_back: Vec<FellBack>,
}

struct Before {
    settings: SharedSettings,
    waiting: Waiting,
    copies: Vec<(MachineId, HeldScript)>,
}

fn no_script(name: &str) -> ApiError {
    ApiError::NotFound(format!("the fleet's settings hold no script called {name}"))
}

fn known(settings: &SharedSettings, projects: &[ProjectId]) -> Result<(), ApiError> {
    match projects.iter().find(|id| settings.project(**id).is_none()) {
        Some(id) => Err(ApiError::NotFound(format!("no project {id} here"))),
        None => Ok(()),
    }
}

impl Before {
    fn script(&self, name: &str) -> Option<&FleetScript> {
        self.settings.scripts.get(name)
    }

    fn copy(&self, name: &str, wanted: impl Fn(MachineId, &str) -> bool) -> Option<ScriptCopy> {
        self.copies
            .iter()
            .find(|(machine, copy)| {
                copy.manifest.name == name
                    && self.settings.machine(*machine).is_some()
                    && wanted(*machine, &copy.digest)
            })
            .map(|(_, copy)| ScriptCopy {
                digest: copy.digest.clone(),
                manifest: copy.manifest.clone(),
            })
    }

    fn given_up(&self, gone: impl Fn(&ProjectId) -> bool) -> usize {
        self.waiting
            .iter()
            .filter(|(project, _)| gone(project))
            .map(|(_, event)| event)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

impl Parts {
    async fn before(&self, name: &str) -> Result<Before, ApiError> {
        let name = name.to_owned();
        Ok(on_store(&self.store, move |store| {
            let settings = store.settings()?;
            let waiting = match settings.scripts.get(&name) {
                Some(script) => {
                    shown::waiting(store, &settings, &name, script, EpochMs(system_ms()))?
                }
                None => Waiting::new(),
            };
            Ok(Before {
                waiting,
                copies: copies(store)?,
                settings,
            })
        })
        .await?)
    }

    async fn save(
        &self,
        name: String,
        before: &Before,
        change: ScriptChange,
        saved: Saved,
    ) -> Result<Json<Saved>, ApiError> {
        changed(&name, before.script(&name), &change)
            .map_err(|why| ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, why.0))?;
        self.coordinator
            .edit(Edit::ChangeScript { name, change })
            .await?;
        Ok(Json(saved))
    }

    async fn who_acts(&self, headers: &HeaderMap) -> Result<MachineId, ApiError> {
        let not_done = "this machine no longer coordinates, so nothing was read";
        let elsewhere = acting_elsewhere(&self.coordinator, &self.peers, headers, not_done).await?;
        Ok(elsewhere.unwrap_or(self.me))
    }

    async fn starts_of(&self, acting: MachineId, names: Vec<String>) -> Starts {
        if acting == self.me {
            let home = self.home.clone();
            return blocking(move || starts_here(&home, &names))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
        }
        match self.peers.call(acting, STARTS, None, &[]).await {
            Ok(answer) if answer.status == 200 => {
                serde_json::from_slice(&answer.body).unwrap_or_default()
            }
            _ => Starts::new(),
        }
    }
}

async fn list(
    State(parts): State<Arc<Parts>>,
    headers: HeaderMap,
) -> Result<Json<Shown>, ApiError> {
    let acting = parts.who_acts(&headers).await?;
    let me = parts.me;
    let home = parts.home.clone();
    let shown = on_store(&parts.store, move |store| {
        let settings = store.settings()?;
        let seen = Seen {
            me,
            acting,
            stopped: shown::stopped(&home, &settings),
            now: EpochMs(system_ms()),
        };
        shown::shown(store, &settings, seen)
    })
    .await?;
    let names: Vec<String> = shown
        .scripts
        .iter()
        .map(|script| script.name.clone())
        .collect();
    let starts = if names.is_empty() {
        Starts::new()
    } else {
        parts.starts_of(acting, names).await
    };
    Ok(Json(shown.with_starts(starts)))
}

async fn starts(State(parts): State<Arc<Parts>>) -> Result<Json<Starts>, ApiError> {
    let names = on_store(&parts.store, |store| {
        Ok::<_, StoreError>(store.settings()?.scripts.into_keys().collect::<Vec<_>>())
    })
    .await?;
    let home = parts.home.clone();
    let held = blocking(move || starts_here(&home, &names)).await?;
    held.map(Json).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the scripts' last starts could not be read: {e}"),
        )
    })
}

async fn turn_on(
    State(parts): State<Arc<Parts>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Body(asked): Body<TurnOn>,
) -> Result<Json<Saved>, ApiError> {
    let before = parts.before(&name).await?;
    known(&before.settings, asked.projects.as_deref().unwrap_or(&[]))?;
    let copy = match before.script(&name) {
        Some(script) => ScriptCopy {
            digest: script.digest.clone(),
            manifest: script.manifest.clone(),
        },
        None => {
            let acting = parts.who_acts(&headers).await?;
            before
                .copy(&name, |machine, _| machine == acting)
                .or_else(|| before.copy(&name, |_, _| true))
                .ok_or_else(|| {
                    conflict(format!(
                        "no machine of the fleet holds a script called {name}"
                    ))
                })?
        }
    };
    let saved = Saved {
        given_up: before.given_up(|project| {
            asked
                .projects
                .as_ref()
                .is_some_and(|kept| !kept.contains(project))
        }),
        fell_back: Vec::new(),
    };
    let change = ScriptChange::TurnOn {
        id: Uuid::new_v4(),
        at: system_ms(),
        copy,
        projects: asked.projects,
    };
    parts.save(name, &before, change, saved).await
}

async fn turn_off(
    State(parts): State<Arc<Parts>>,
    Path(name): Path<String>,
) -> Result<Json<Saved>, ApiError> {
    let before = parts.before(&name).await?;
    before.script(&name).ok_or_else(|| no_script(&name))?;
    let saved = Saved {
        given_up: before.given_up(|_| true),
        fell_back: Vec::new(),
    };
    parts
        .save(name, &before, ScriptChange::TurnOff, saved)
        .await
}

async fn add_project(
    State(parts): State<Arc<Parts>>,
    Path((name, project)): Path<(String, String)>,
) -> Result<Json<Saved>, ApiError> {
    let project = parse_id(&project, "project", ProjectId)?;
    let before = parts.before(&name).await?;
    before.script(&name).ok_or_else(|| no_script(&name))?;
    known(&before.settings, &[project])?;
    let change = ScriptChange::AddProject {
        project,
        id: Uuid::new_v4(),
        at: system_ms(),
    };
    parts.save(name, &before, change, Saved::default()).await
}

async fn remove_project(
    State(parts): State<Arc<Parts>>,
    Path((name, project)): Path<(String, String)>,
) -> Result<Json<Saved>, ApiError> {
    let project = parse_id(&project, "project", ProjectId)?;
    let before = parts.before(&name).await?;
    before.script(&name).ok_or_else(|| no_script(&name))?;
    let saved = Saved {
        given_up: before.given_up(|of| *of == project),
        fell_back: Vec::new(),
    };
    let change = ScriptChange::RemoveProject { project };
    parts.save(name, &before, change, saved).await
}

async fn set_values(
    State(parts): State<Arc<Parts>>,
    Path(name): Path<String>,
    Body(asked): Body<SetValues>,
) -> Result<Json<Saved>, ApiError> {
    let before = parts.before(&name).await?;
    before.script(&name).ok_or_else(|| no_script(&name))?;
    known(&before.settings, asked.project.as_slice())?;
    let change = ScriptChange::SetValues {
        project: asked.project,
        values: asked.values,
    };
    parts.save(name, &before, change, Saved::default()).await
}

async fn use_version(
    State(parts): State<Arc<Parts>>,
    Path(name): Path<String>,
    Body(asked): Body<UseVersion>,
) -> Result<Json<Saved>, ApiError> {
    let before = parts.before(&name).await?;
    let script = before.script(&name).ok_or_else(|| no_script(&name))?;
    let copy = before
        .copy(&name, |_, digest| digest == asked.digest)
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "no machine of the fleet holds that version of {name}"
            ))
        })?;
    let (_, _, fell_back) = carried(script, &copy.manifest);
    let saved = Saved {
        given_up: 0,
        fell_back: fell_back
            .into_iter()
            .map(|(project, setting)| FellBack { project, setting })
            .collect(),
    };
    let change = ScriptChange::UseVersion {
        id: Uuid::new_v4(),
        at: system_ms(),
        copy,
    };
    parts.save(name, &before, change, saved).await
}

async fn take_off(
    State(parts): State<Arc<Parts>>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let before = parts.before(&name).await?;
    before.script(&name).ok_or_else(|| no_script(&name))?;
    let given_up = before.given_up(|_| true);
    parts.coordinator.edit(Edit::RemoveScript { name }).await?;
    Ok(Json(Saved {
        given_up,
        fell_back: Vec::new(),
    })
    .into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
