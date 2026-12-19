//! A machine's CPU and memory utilisation over a range, from the history it keeps.
//!
//! - `POST /api/machines/{id}/usage` `{"days": N}`, N one of 1, 7, 30 or 90: the rows
//!   [`crate::usage`] recorded on machine `{id}` over the last N days, in buckets sized to the
//!   range ([`usage::from_rollup`] over `Store::usage_rollup`):
//!   `{bucket_seconds, from, to, points: [{at, minutes, cpu_mean, cpu_max, memory_mean,
//!   memory_max}]}`.
//!
//! Each machine keeps only its own history, so a call naming another machine is carried there
//! ([`carry`](super::carry)) and answered from its store. On the machine itself, an id that is
//! not this machine's, which only a carried call reaches, is `404`; a body with no `days` of
//! 1, 7, 30 or 90 is `400`. A machine on a build from before this route answers a call carried
//! to it `400` too, saying the route is not carried.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use foundry_proto::ids::MachineId;
use serde::Deserialize;

use super::{Api, ApiError, on_store, parse_id};
use crate::usage;

/// The body the route takes.
#[derive(Deserialize)]
struct Asked {
    days: u32,
}

pub(super) async fn usage(
    State(api): State<Api>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let machine = parse_id(&id, "machine", MachineId)?;
    if machine != api.peers.me() {
        return Err(ApiError::NotFound(format!(
            "machine {machine} keeps its own usage, not this one"
        )));
    }
    let refused = || {
        Ok((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "the body must be {\"days\": N}, N one of 1, 7, 30 or 90",
                "reason": "bad_days",
            })),
        )
            .into_response())
    };
    let Ok(Asked { days }) = serde_json::from_slice(&body) else {
        return refused();
    };
    let now = usage::unix_now();
    let Some(from) = usage::range_from(days, now) else {
        return refused();
    };
    let rollup = on_store(&api.store, move |store| store.usage_rollup(from, now)).await?;
    match usage::from_rollup(days, rollup, now) {
        Some(usage) => Ok(Json(usage).into_response()),
        None => refused(),
    }
}
