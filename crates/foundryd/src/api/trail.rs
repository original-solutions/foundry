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
    let secrets = api
        .secrets
        .clone()
        .ok_or_else(|| hidden::not_shown("answer"))?;
    hidden::answer(secrets, &json!({ "steps": steps })).await
}
