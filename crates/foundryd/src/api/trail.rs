use axum::Json;
use axum::extract::{Path, State};
use foundry_proto::ids::SessionId;
use serde_json::{Value, json};

use super::{Api, ApiError, hidden, parse_id};

pub(super) async fn trail(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let session = parse_id(&id, "session", SessionId)?;
    let steps = api
        .sessions
        .trail(session)
        .ok_or_else(|| ApiError::NotFound(format!("no session {id:?} here")))?;
    let answer = json!({ "steps": steps });
    match api.sessions.secrets() {
        Some(secrets) => hidden::answer(secrets, &answer).await,
        None => Ok(Json(answer)),
    }
}
