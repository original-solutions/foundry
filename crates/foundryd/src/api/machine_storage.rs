use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use serde::{Deserialize, Serialize};

use super::{Api, ApiError, on_store, parse_id};
use crate::store::cleanups::{Cleanup, CleanupState};
use crate::store::{Measurement, NamedSize, WorkspaceSize};
use crate::usage::unix_now;
use crate::workspaces::tidy::Here;

const LARGE_BUILD_FILES: u64 = 20_000_000_000;

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "StorageAnswer"))]
pub struct Storage {
    pub measured: Option<Measured>,
    pub workspaces: Vec<StoredWorkspace>,
    pub unclaimed: Vec<NamedSize>,
    pub outside: Vec<NamedSize>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Measured {
    pub at: i64,
    pub size: u64,
    pub free: u64,
    pub worktrees: u64,
    pub build_files: u64,
    pub clones: u64,
    pub foundry: u64,
    pub other: Option<u64>,
    pub unread: u64,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct StoredWorkspace {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub name: String,
    pub worktree: Option<u64>,
    pub build_files: Option<u64>,
    pub reason: String,
    pub large: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "CleanupsAnswer"))]
pub struct Cleanups {
    pub rows: Vec<CleanupRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub freed: Option<u64>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct CleanupRow {
    pub id: i64,
    pub at: i64,
    pub ended: Option<i64>,
    pub project: Option<ProjectId>,
    pub workspace: Option<WorkspaceId>,
    pub name: Option<String>,
    pub kind: String,
    pub reason: String,
    pub state: CleanupState,
    pub bytes: Option<u64>,
    pub tries: u32,
    pub error: Option<String>,
}

impl From<Cleanup> for CleanupRow {
    fn from(row: Cleanup) -> Self {
        CleanupRow {
            id: row.id,
            at: row.at,
            ended: row.ended,
            project: row.project,
            workspace: row.workspace,
            name: row.name,
            kind: row.kind,
            reason: row.reason,
            state: row.state,
            bytes: row.bytes,
            tries: row.tries,
            error: row.error,
        }
    }
}

#[derive(Default, Deserialize)]
struct Asked {
    #[serde(default)]
    before: Option<i64>,
}

pub(super) async fn storage(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    this_machine(&api, &id, "storage")?;
    let here = api.workspaces.why_here(api.sessions.clone()).await?;
    let measurement = on_store(&api.store, |store| store.measurement()).await?;
    Ok(Json(answer(here, measurement)).into_response())
}

pub(super) async fn cleanups(
    State(api): State<Api>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    this_machine(&api, &id, "cleanup log")?;
    let asked = if body.is_empty() {
        Ok(Asked::default())
    } else {
        serde_json::from_slice(&body)
    };
    let Ok(Asked { before }) = asked else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "the body must be empty or {\"before\": N}, N a row number",
                "reason": "bad_before",
            })),
        )
            .into_response());
    };
    let (rows, freed) = on_store(&api.store, move |store| {
        let done = store.done_cleanups(before)?;
        if before.is_some() {
            return Ok((done, None));
        }
        let mut rows = store.open_cleanups()?;
        rows.extend(done);
        Ok((rows, Some(store.cleanup_bytes_freed(unix_now())?)))
    })
    .await?;
    Ok(Json(Cleanups {
        rows: rows.into_iter().map(CleanupRow::from).collect(),
        freed,
    })
    .into_response())
}

fn this_machine(api: &Api, id: &str, keeps: &str) -> Result<(), ApiError> {
    let machine = parse_id(id, "machine", MachineId)?;
    if machine == api.peers.me() {
        return Ok(());
    }
    Err(ApiError::NotFound(format!(
        "machine {machine} keeps its own {keeps}, not this one"
    )))
}

fn answer(here: Vec<Here>, measurement: Option<Measurement>) -> Storage {
    let mut sizes = HashMap::new();
    let (mut unclaimed, mut outside) = (Vec::new(), Vec::new());
    let measured = measurement.map(|m| {
        sizes.extend(m.workspaces.into_iter().map(|size| (size.id, size)));
        unclaimed = m.unclaimed;
        outside = m.outside;
        Measured {
            at: m.at,
            size: m.size,
            free: m.free,
            worktrees: m.worktrees,
            build_files: m.build_files,
            clones: m.clones,
            foundry: m.foundry,
            other: m.other,
            unread: m.unread,
        }
    });
    let workspaces = here
        .into_iter()
        .map(|here| {
            let size: Option<WorkspaceSize> = sizes.remove(&here.id);
            let build_files = size.as_ref().map(|size| size.build_files);
            StoredWorkspace {
                id: here.id,
                project: here.project,
                name: here.name,
                worktree: size.map(|size| size.worktree),
                build_files,
                reason: here.reason,
                large: here.in_use && build_files.is_some_and(|bytes| bytes >= LARGE_BUILD_FILES),
            }
        })
        .collect();
    Storage {
        measured,
        workspaces,
        unclaimed,
        outside,
    }
}
