use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use super::{answered, edit_status, not_carried};
use crate::attention::{Attention, Refusal, Retry};
use crate::raise::Item;
use crate::secrets::redact;
use crate::sync::Peers;
use crate::sync::call::CARRIED;

#[derive(Clone)]
struct Served {
    attention: Arc<Attention>,
    peers: Peers,
}

pub fn router(attention: Arc<Attention>, peers: Peers) -> Router {
    Router::new()
        .route("/api/attention", get(list))
        .route("/api/attention/{id}/dismiss", post(dismiss))
        .route("/api/attention/{id}/retry", post(retry))
        .with_state(Served { attention, peers })
}

#[derive(Serialize)]
struct ItemsResponse {
    items: Vec<Item>,
}

async fn list(State(served): State<Served>) -> Response {
    match served.attention.items().await {
        Ok(items) => Json(ItemsResponse { items }).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn dismiss(State(served): State<Served>, Path(id): Path<String>) -> Response {
    match served.attention.dismiss(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refused(&refusal),
    }
}

async fn retry(
    State(served): State<Served>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match served
        .attention
        .retry(&id, headers.contains_key(CARRIED))
        .await
    {
        Ok(Retry::Done) => StatusCode::NO_CONTENT.into_response(),
        Ok(Retry::Carry(acting)) => {
            let path = format!("/api/attention/{id}/retry");
            match served.peers.call(acting, &path, None, &[]).await {
                Ok(answer) => answered(answer),
                Err(refused) => not_carried(&refused),
            }
        }
        Err(refusal) => refused(&refusal),
    }
}

fn refused(refusal: &Refusal) -> Response {
    let status = match refusal {
        Refusal::Missing(_) => StatusCode::NOT_FOUND,
        Refusal::Conflict(_) => StatusCode::CONFLICT,
        Refusal::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        Refusal::NoAnswer(_) => StatusCode::GATEWAY_TIMEOUT,
        Refusal::Upstream(_) => StatusCode::BAD_GATEWAY,
        Refusal::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        Refusal::Edit(e) => edit_status(e),
    };
    error(status, refusal.to_string())
}

fn error(status: StatusCode, message: String) -> Response {
    let message = redact(&message);
    if status.is_server_error() {
        tracing::warn!("attention: {message}");
    }
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}
