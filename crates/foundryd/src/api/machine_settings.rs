//! A machine's secrets and default GitHub login, stored through any machine's API. Write-only:
//! no route reads a value back.
//!
//! - `POST /api/machines/{id}/secrets` `{"name": "...", "value": "..."}`: stores a secret in
//!   machine `{id}`'s secret store ([`store_value`]), `204` with no body. The names are
//!   `gateway`, `gateway-management`, a host's token (`vims`) and `github:<login>`. A `gateway`
//!   key is read by the next session start there, and the Vims token by the next call to `vims`
//!   there, with no restart. A `gateway-management` key that cleared what the gateway reader held
//!   ([`Reader::stored`]) is `200` `{"health_check": "next"}`, saying the next health check
//!   reads it.
//! - `POST /api/machines/{id}/github/default` `{"login": "..."}`: names the machine's default
//!   GitHub login, `204`.
//!
//! A call naming another machine is carried there ([`carry`](super::carry)), its body limited to
//! [`BODY_LIMIT`] bytes: a machine not in the machine list, offline, whose link is down, or for a
//! host's token whose own held record does not report that host's token flag (a build that
//! refuses the name never writes it), is `503` and names the cause, and one whose link went down after it was sent is `504`. On the machine itself:
//!
//! - an id that is not this machine's, which only a carried call reaches, is `421`;
//! - a body over [`BODY_LIMIT`] bytes is `413`;
//! - a body that is not exactly the fields above, a name [`store_value`] does not take, a value
//!   it refuses (blank, with a line break or with a control character), a login that is not
//!   one, is `400`;
//! - a default login with no `github:<login>` token held here is `409`;
//! - a secret store that cannot make the change is `500`.
//!
//! Every refusal is a fixed sentence: none holds the name, the value or the login as sent,
//! which may be a token pasted in the wrong place. Nothing logged holds a value either.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::ids::MachineId;
use serde::Deserialize;

use super::carry::SETTINGS_BODY_LIMIT as BODY_LIMIT;
use super::{Api, carry, error, parse_id};
use crate::gateway;
use crate::secrets::{
    GATEWAY_MANAGEMENT, GATEWAY_URL, GITHUB_DEFAULT, GITHUB_PREFIX, LOGIN_RULE, Secrets,
    StoreError, clear_value, is_cleared_gateway_secret, is_login, store_value,
};

/// What the routes act on: this machine's id, its secret store and its gateway reader.
struct Held {
    me: MachineId,
    secrets: Option<Arc<dyn Secrets>>,
    reader: Arc<gateway::Reader>,
}

/// The machine settings routes of the machine `api` serves, behind the layer that carries a
/// call naming another machine there. Their secrets go to `api.secrets`, and `reader` is told
/// of a management key stored. The caller guards them as it guards the rest of the API.
pub fn router(api: Api, reader: Arc<gateway::Reader>) -> Router {
    bare(&api, reader).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(api: &Api, reader: Arc<gateway::Reader>) -> Router {
    let held = Held {
        me: api.peers.me(),
        secrets: api.secrets.clone(),
        reader,
    };
    Router::new()
        .route("/api/machines/{id}/secrets", post(store))
        .route("/api/machines/{id}/secrets/clear", post(clear))
        .route("/api/machines/{id}/github/default", post(default_login))
        .with_state(Arc::new(held))
}

/// The body of a secret route.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Secret {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clear {
    name: String,
}

/// The body of the default login route.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    login: String,
}

/// The answer to a body that does not read: never what serde says of it, which may quote it.
fn unreadable(want: &str) -> Response {
    error(
        StatusCode::BAD_REQUEST,
        format!("the body must be exactly {want}"),
    )
}

/// The answer when this machine has no secret store to change or the store failed.
fn failed(what: &str) -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("the secret store could not {what}"),
    )
}

/// The checks every route makes before it reads its body: the id is this machine's and the
/// body is not over the limit. `Some` is the answer that refuses it.
fn refused(held: &Held, id: &str, body: &Bytes) -> Option<Response> {
    let id = match parse_id(id, "machine", MachineId) {
        Ok(id) => id,
        Err(not_found) => return Some(not_found.into_response()),
    };
    if id != held.me {
        // A call naming another machine is carried there before this runs, so one that
        // reaches here was carried in, and is never carried on.
        return Some(carry::misdirected(id));
    }
    if body.len() > BODY_LIMIT {
        return Some(carry::too_large(BODY_LIMIT));
    }
    None
}

async fn store(State(held): State<Arc<Held>>, Path(id): Path<String>, body: Bytes) -> Response {
    if let Some(answer) = refused(&held, &id, &body) {
        return answer;
    }
    let Ok(Secret { name, value }) = serde_json::from_slice(&body) else {
        return unreadable(r#"{"name": "<the secret's name>", "value": "<the value>"}"#);
    };
    let Some(secrets) = held.secrets.clone() else {
        return failed("be reached");
    };
    // The reader's cache is told on the blocking pool as well: a read holds its lock across the
    // secret store and the gateway.
    let reader = held.reader.clone();
    let stored = tokio::task::spawn_blocking(move || {
        // Any machine's UI may replace a value, as spec P3-settings S7 (Access) allows.
        store_value(&*secrets, &name, &value)?;
        Ok::<_, StoreError>(name == GATEWAY_MANAGEMENT && reader.stored(&value))
    })
    .await;
    match stored {
        Ok(Ok(true)) => Json(serde_json::json!({ "health_check": "next" })).into_response(),
        Ok(Ok(false)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(why)) => match &why {
            StoreError::Store(cause) => {
                tracing::warn!("api: a secret could not be stored: {cause}");
                error(StatusCode::INTERNAL_SERVER_ERROR, why.to_string())
            }
            _ => error(StatusCode::BAD_REQUEST, why.to_string()),
        },
        Err(_) => failed("store it"),
    }
}

fn clear_body(given: &[u8]) -> &'static str {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    let for_the_gateway = serde_json::from_slice::<Named>(given)
        .is_ok_and(|given| is_cleared_gateway_secret(&given.name));
    if for_the_gateway {
        r#"{"name": "<gateway, gateway-management or gateway-url>"}"#
    } else {
        r#"{"name": "<gateway, gateway-management, gateway-url, gitlab:<login>, bitbucket:<account> or service:<hostname>>"}"#
    }
}

async fn clear(State(held): State<Arc<Held>>, Path(id): Path<String>, body: Bytes) -> Response {
    if let Some(answer) = refused(&held, &id, &body) {
        return answer;
    }
    let Ok(Clear { name }) = serde_json::from_slice(&body) else {
        return unreadable(clear_body(&body));
    };
    if name == GATEWAY_URL && held.reader.install_set() {
        return error(
            StatusCode::CONFLICT,
            "the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here".to_owned(),
        );
    }
    let Some(secrets) = held.secrets.clone() else {
        return failed("be reached");
    };
    let reader = held.reader.clone();
    let named = name.clone();
    let cleared = tokio::task::spawn_blocking(move || {
        clear_value(&*secrets, &name)?;
        if name == GATEWAY_MANAGEMENT {
            reader.stored("");
        }
        Ok::<_, StoreError>(())
    });
    match cleared.await {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(StoreError::Store(why))) => {
            tracing::warn!("api: the stored {named} could not be cleared: {why}");
            failed("clear it")
        }
        Ok(Err(why)) => error(StatusCode::BAD_REQUEST, why.to_string()),
        Err(_) => failed("clear it"),
    }
}

async fn default_login(
    State(held): State<Arc<Held>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Some(answer) = refused(&held, &id, &body) {
        return answer;
    }
    let Ok(Login { login }) = serde_json::from_slice(&body) else {
        return unreadable(r#"{"login": "<a GitHub login>"}"#);
    };
    if !is_login(&login) {
        return error(StatusCode::BAD_REQUEST, format!("a login is {LOGIN_RULE}"));
    }
    let Some(secrets) = held.secrets.clone() else {
        return failed("be reached");
    };
    let named = tokio::task::spawn_blocking(move || {
        match secrets.get(&format!("{GITHUB_PREFIX}{login}")) {
            Ok(Some(token)) if !token.is_empty() => {
                secrets.set(GITHUB_DEFAULT, &login).map(|()| true)
            }
            Ok(_) => Ok(false),
            Err(why) => Err(why),
        }
    })
    .await;
    match named {
        Ok(Ok(true)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ok(false)) => error(
            StatusCode::CONFLICT,
            "no token is held on this machine for that login; store one first".to_owned(),
        ),
        Ok(Err(why)) => {
            tracing::warn!("api: the default login could not be stored: {why}");
            failed("store it")
        }
        Err(_) => failed("store it"),
    }
}
