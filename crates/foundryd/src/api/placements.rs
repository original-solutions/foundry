use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use futures::FutureExt;
use futures::future::BoxFuture;

use super::{Api, make_on, start_on};
use crate::placement::{self, Created, Makes, Refused, Scheduling, Started};
use crate::store::Store;
use crate::sync::call::CallError;

impl Api {
    pub fn place_waiting(&self) -> impl Future<Output = ()> + Send + 'static {
        placement::run(Arc::new(self.clone()), Arc::clone(&self.placements))
    }
}

impl Makes for Api {
    fn store(&self) -> &Arc<Mutex<Store>> {
        &self.store
    }

    fn online(&self) -> BTreeSet<MachineId> {
        self.peers.online()
    }

    fn create_on<'a>(
        &'a self,
        machine: MachineId,
        project: ProjectId,
        base: &'a str,
        name: &'a str,
        scheduled: bool,
    ) -> BoxFuture<'a, Result<Created, CallError>> {
        make_on(self, machine, project, base, name, scheduled).boxed()
    }

    fn start_on<'a>(
        &'a self,
        machine: MachineId,
        workspace: WorkspaceId,
        model: &'a str,
        prompt: Option<&'a str>,
        effort: Option<&'a str>,
        scheduling: Scheduling,
    ) -> BoxFuture<'a, Result<Started, CallError>> {
        start_on(self, machine, workspace, model, prompt, effort, scheduling).boxed()
    }

    fn protocols(&self) -> BTreeMap<MachineId, u16> {
        self.peers.protocols()
    }
}

pub(super) async fn list(State(api): State<Api>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "requests": api.placements.list() }))
}

pub(super) async fn preview_now(State(api): State<Api>) -> Response {
    match api.placements.preview_now(&api).await {
        Ok(preview) => Json(preview).into_response(),
        Err(error) => {
            tracing::warn!("placement: no preview: {error}");
            let message = "the machines' samples could not be read";
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": message })),
            )
                .into_response()
        }
    }
}

pub(super) async fn cancel(State(api): State<Api>, Path(id): Path<String>) -> Response {
    let refused = match id.parse() {
        Ok(id) => match api.placements.cancel(id) {
            Ok(()) => return StatusCode::NO_CONTENT.into_response(),
            Err(refused) => refused,
        },
        Err(_) => Refused::Unknown,
    };
    let (status, message) = match refused {
        Refused::Unknown => (
            StatusCode::NOT_FOUND,
            format!("this machine holds no request {id:?}"),
        ),
        Refused::Placing => (
            StatusCode::CONFLICT,
            format!("request {id} is being placed now, so it can no longer be cancelled"),
        ),
    };
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}
