use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::ids::MachineId;
use serde::{Deserialize, Serialize};

use super::{answered, edit_status, not_carried};
use crate::attention::{Act, Acted, Attention, Refusal, Retry};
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
        .route("/api/attention/{id}/send", post(send))
        .route("/api/attention/{id}/leave", post(leave))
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

#[derive(Serialize, Deserialize)]
struct Carried {
    machine: MachineId,
}

async fn send(
    State(served): State<Served>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    act(served, &headers, &id, Act::Send, &body).await
}

async fn leave(
    State(served): State<Served>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    act(served, &headers, &id, Act::Leave, &body).await
}

async fn act(served: Served, headers: &HeaderMap, id: &str, act: Act, body: &[u8]) -> Response {
    let carried = headers.contains_key(CARRIED);
    let machine = if carried {
        match serde_json::from_slice::<Carried>(body) {
            Ok(Carried { machine }) => machine,
            Err(_) => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "a carried call names no machine it was made on, so nothing was changed"
                        .to_owned(),
                );
            }
        }
    } else {
        served.peers.me()
    };
    match served.attention.act(id, act, carried, machine).await {
        Ok(Acted::Done) => StatusCode::NO_CONTENT.into_response(),
        Ok(Acted::Carry(acting)) => {
            let route = match act {
                Act::Send => "send",
                Act::Leave => "leave",
            };
            let path = format!("/api/attention/{id}/{route}");
            let body = serde_json::to_vec(&Carried { machine }).unwrap_or_default();
            match served
                .peers
                .call(acting, &path, Some("application/json"), &body)
                .await
            {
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
