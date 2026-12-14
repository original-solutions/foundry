use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::ids::{AccountId, MachineId};
use serde::Deserialize;

use super::{Api, carry, error, parse_id};
use crate::accounts::SignIns;

const CLAUDE: &str = "claude";

pub fn router(api: Api, sign_ins: SignIns) -> Router {
    bare(&api, sign_ins).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(_api: &Api, sign_ins: SignIns) -> Router {
    Router::new()
        .route("/api/machines/{id}/accounts/sign-in", post(start))
        .route(
            "/api/machines/{id}/accounts/sign-in/{sign_in}",
            post(outcome),
        )
        .with_state(Arc::new(sign_ins))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    provider: String,
}

fn refused(sign_ins: &SignIns, id: &str) -> Option<Response> {
    let id = match parse_id(id, "machine", MachineId) {
        Ok(id) => id,
        Err(not_found) => return Some(not_found.into_response()),
    };
    if id != sign_ins.me() {
        return Some(error(
            StatusCode::MISDIRECTED_REQUEST,
            format!("this call names machine {id}, not this one, and is not carried on"),
        ));
    }
    None
}

async fn start(
    State(sign_ins): State<Arc<SignIns>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Some(answer) = refused(&sign_ins, &id) {
        return answer;
    }
    let claude = serde_json::from_slice::<Start>(&body).is_ok_and(|start| start.provider == CLAUDE);
    if !claude {
        return error(
            StatusCode::BAD_REQUEST,
            format!(r#"the body must be exactly {{"provider": "{CLAUDE}"}}"#),
        );
    }
    match sign_ins.start().await {
        Ok((sign_in, terminal)) => Json(serde_json::json!({
            "sign_in": sign_in,
            "terminal": terminal,
        }))
        .into_response(),
        Err(cause) => {
            tracing::warn!(error = %cause, "a sign-in could not start");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the sign-in could not start; see the daemon log".to_owned(),
            )
        }
    }
}

async fn outcome(
    State(sign_ins): State<Arc<SignIns>>,
    Path((id, sign_in)): Path<(String, String)>,
) -> Response {
    if let Some(answer) = refused(&sign_ins, &id) {
        return answer;
    }
    let sign_in = match parse_id(&sign_in, "sign-in", AccountId) {
        Ok(sign_in) => sign_in,
        Err(not_found) => return not_found.into_response(),
    };
    match sign_ins.outcome(sign_in) {
        Some(outcome) => Json(outcome).into_response(),
        None => error(
            StatusCode::NOT_FOUND,
            format!("no sign-in {sign_in} was started on this machine"),
        ),
    }
}
