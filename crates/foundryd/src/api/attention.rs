use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::ids::MachineId;
use serde::{Deserialize, Serialize};

use super::actions::unprocessable_field;
use super::{answered, edit_status, not_carried};
use crate::attention::{Act, Acted, Attention, Refusal, Retry};
use crate::factory::runs::directing;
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
        .route("/api/attention/{id}/restore", post(restore))
        .route("/api/attention/{id}/retry", post(retry))
        .route("/api/attention/{id}/send", post(send))
        .route("/api/attention/{id}/leave", post(leave))
        .with_state(Served { attention, peers })
}

async fn list(State(served): State<Served>) -> Response {
    match served.attention.listed().await {
        Ok(listed) => Json(listed).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn dismiss(State(served): State<Served>, Path(id): Path<String>) -> Response {
    match served.attention.dismiss(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refused(&refusal),
    }
}

async fn restore(State(served): State<Served>, Path(id): Path<String>) -> Response {
    match served.attention.restore(&id).await {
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

async fn send(
    State(served): State<Served>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let carried = match carried(&headers, &body) {
        Ok(carried) => carried,
        Err(no_machine) => return no_machine.into_response(),
    };
    let typed = match &carried {
        Some(carried) => Ok(carried.text.clone()),
        None => typed(&body),
    };
    let asked = match typed.and_then(|text| text.map(|text| edited(&text)).transpose()) {
        Ok(Some(text)) => Act::Edited(text),
        Ok(None) => Act::Send,
        Err(Unsent::Unreadable) => {
            return error(
                StatusCode::BAD_REQUEST,
                "the send body is not a JSON object, so nothing was sent".to_owned(),
            );
        }
        Err(Unsent::Length) => {
            return unprocessable_field(directing::edit_length(), "text").into_response();
        }
    };
    act(served, &id, asked, carried.map(|carried| carried.machine)).await
}

enum Unsent {
    Unreadable,
    Length,
}

fn typed(body: &[u8]) -> Result<Option<String>, Unsent> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_slice(body) else {
        return Err(Unsent::Unreadable);
    };
    match fields.remove("text") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(Unsent::Length),
    }
}

fn edited(text: &str) -> Result<String, Unsent> {
    directing::trimmed_edit(text)
        .map(str::to_owned)
        .ok_or(Unsent::Length)
}

struct NoMachine;

impl IntoResponse for NoMachine {
    fn into_response(self) -> Response {
        error(
            StatusCode::BAD_REQUEST,
            "a carried call names no machine it was made on, so nothing was changed".to_owned(),
        )
    }
}

fn carried(headers: &HeaderMap, body: &[u8]) -> Result<Option<Carried>, NoMachine> {
    if !headers.contains_key(CARRIED) {
        return Ok(None);
    }
    serde_json::from_slice::<Carried>(body)
        .map(Some)
        .map_err(|_| NoMachine)
}

async fn leave(
    State(served): State<Served>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    match carried(&headers, &body) {
        Ok(carried) => {
            act(
                served,
                &id,
                Act::Leave,
                carried.map(|carried| carried.machine),
            )
            .await
        }
        Err(no_machine) => no_machine.into_response(),
    }
}

async fn act(served: Served, id: &str, act: Act, carried: Option<MachineId>) -> Response {
    let machine = carried.unwrap_or_else(|| served.peers.me());
    let (route, text) = match &act {
        Act::Send => ("send", None),
        Act::Edited(text) => ("send", Some(text.clone())),
        Act::Leave => ("leave", None),
    };
    match served
        .attention
        .act(id, act, carried.is_some(), machine)
        .await
    {
        Ok(Acted::Done) => StatusCode::NO_CONTENT.into_response(),
        Ok(Acted::Carry(acting)) => {
            let path = format!("/api/attention/{id}/{route}");
            let body = serde_json::to_vec(&Carried { machine, text }).unwrap_or_default();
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
        Refusal::Unprocessable { message, field } => {
            return unprocessable_field(message.clone(), field).into_response();
        }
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
