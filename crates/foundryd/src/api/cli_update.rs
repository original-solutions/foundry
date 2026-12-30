use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::factory::Provider;
use foundry_proto::ids::MachineId;
use serde::Deserialize;

use super::{Api, ApiError, carry, error, parse_id};
use crate::cli_update::CliUpdates;

struct Held {
    me: MachineId,
    updates: CliUpdates,
}

pub(crate) fn bare(api: &Api, updates: CliUpdates) -> Router {
    routes(Held {
        me: api.peers.me(),
        updates,
    })
}

fn routes(held: Held) -> Router {
    Router::new()
        .route("/api/machines/{id}/cli-update", post(update))
        .with_state(Arc::new(held))
}

#[derive(Deserialize)]
struct Asked {
    provider: Provider,
}

async fn update(
    State(held): State<Arc<Held>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "machine", MachineId)?;
    if id != held.me {
        return Ok(carry::misdirected(id));
    }
    let asked = serde_json::from_slice(&body).ok();
    let Some(Asked { provider }) =
        asked.filter(|asked: &Asked| asked.provider != Provider::Unknown)
    else {
        return Ok(error(
            StatusCode::BAD_REQUEST,
            "the body must be {\"provider\": \"claude\" | \"codex\" | \"antigravity\" | \"grok\"}"
                .to_owned(),
        ));
    };
    Ok(match held.updates.start(provider).await {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(why) => error(StatusCode::CONFLICT, why),
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::time::Duration;

    use super::*;

    async fn asked(of: MachineId, id: MachineId, body: &str) -> (u16, String) {
        let app = routes(Held {
            me: of,
            updates: CliUpdates::none(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let url = format!("http://{addr}/api/machines/{id}/cli-update");
        let body = body.to_owned();
        let answer = tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(20)))
                .build()
                .into();
            let mut answer = agent.post(url).send(body.as_bytes()).unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (answer.status().as_u16(), text)
        })
        .await
        .unwrap();
        server.abort();
        answer
    }

    #[tokio::test]
    async fn an_update_of_a_cli_with_nothing_to_install_is_409_in_words() {
        let me = MachineId::random();
        for (provider, name) in [
            ("claude", "Claude Code"),
            ("codex", "Codex"),
            ("antigravity", "Antigravity"),
            ("grok", "Grok"),
        ] {
            let (status, body) = asked(me, me, &format!(r#"{{"provider":"{provider}"}}"#)).await;
            assert_eq!(status, 409, "{body}");
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let why = body["error"].as_str().unwrap();
            assert!(
                why.starts_with(&format!("{name} has no update to install on ")),
                "{why}"
            );
        }
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_is_400() {
        let me = MachineId::random();
        for body in [
            "",
            "{}",
            "codex",
            r#"{"provider":7}"#,
            r#"{"provider":"gemini"}"#,
        ] {
            let (status, answer) = asked(me, me, body).await;
            assert_eq!(status, 400, "{body}: {answer}");
            assert!(answer.contains("error"), "{answer}");
        }
    }

    #[tokio::test]
    async fn a_call_for_another_machine_is_not_run_here() {
        let (status, _) = asked(
            MachineId::random(),
            MachineId::random(),
            r#"{"provider":"codex"}"#,
        )
        .await;
        assert_eq!(status, 421);
    }
}
