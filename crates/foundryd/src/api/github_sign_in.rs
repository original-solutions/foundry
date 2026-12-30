use std::convert::identity;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router, middleware};

use super::accounts::{refused, still_open};
use super::{Api, carry, error, parse_id};
use crate::accounts::Cancelled;
use crate::github_sign_in::{SignInError, SignIns};

pub fn router(api: Api, sign_ins: SignIns) -> Router {
    bare(sign_ins).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(sign_ins: SignIns) -> Router {
    Router::new()
        .route("/api/machines/{id}/github/sign-in", post(start))
        .route(
            "/api/machines/{id}/github/sign-in/{sign_in}",
            post(outcome).get(outcome),
        )
        .route(
            "/api/machines/{id}/github/sign-in/{sign_in}/cancel",
            post(cancel),
        )
        .with_state(Arc::new(sign_ins))
}

fn unknown(sign_in: uuid::Uuid) -> Response {
    error(
        StatusCode::NOT_FOUND,
        format!("no GitHub sign-in {sign_in} was started on this machine"),
    )
}

async fn start(State(sign_ins): State<Arc<SignIns>>, Path(id): Path<String>) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    match sign_ins.start().await {
        Ok((sign_in, terminal)) => Json(serde_json::json!({
            "sign_in": sign_in,
            "terminal": terminal,
        }))
        .into_response(),
        Err(cause @ SignInError::NoGh) => error(StatusCode::SERVICE_UNAVAILABLE, cause.to_string()),
        Err(cause) => {
            tracing::warn!(error = %cause, "a GitHub sign-in could not start");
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
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    let sign_in = match parse_id(&sign_in, "sign-in", identity) {
        Ok(sign_in) => sign_in,
        Err(not_found) => return not_found.into_response(),
    };
    sign_ins
        .outcome(sign_in)
        .map_or_else(|| unknown(sign_in), |outcome| Json(outcome).into_response())
}

async fn cancel(
    State(sign_ins): State<Arc<SignIns>>,
    Path((id, sign_in)): Path<(String, String)>,
) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    let sign_in = match parse_id(&sign_in, "sign-in", identity) {
        Ok(sign_in) => sign_in,
        Err(not_found) => return not_found.into_response(),
    };
    match sign_ins.cancel(sign_in).await {
        Cancelled::Unknown => unknown(sign_in),
        Cancelled::Ended => StatusCode::OK.into_response(),
        Cancelled::StillOpen => still_open(),
        Cancelled::TooLate => error(
            StatusCode::CONFLICT,
            "it is too late to cancel this sign-in: its account signed in, and this machine is storing its token or has stored it".into(),
        ),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod cancel_route {
    use foundry_proto::ids::MachineId;

    use super::*;
    use crate::github_sign_in::a_terminal_that_sticks::Rig;
    use crate::github_sign_in::{NOT_FINISHED, Outcome};

    async fn cancelled(
        rig: &Rig,
        machine: MachineId,
        sign_in: uuid::Uuid,
    ) -> (StatusCode, axum::body::Bytes) {
        let path = Path((machine.to_string(), sign_in.to_string()));
        let response = cancel(State(Arc::new(rig.sign_ins.clone())), path).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, body)
    }

    #[tokio::test]
    async fn a_terminal_that_stays_open_is_a_500_and_the_next_cancel_ends_it() {
        let rig = Rig::new();
        let me = rig.sign_ins.me();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        rig.terminal.sticks(true);

        let (status, body) = cancelled(&rig, me, id).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body["error"],
            "the sign-in's terminal could not be closed; cancel it again"
        );
        assert!(rig.terminal.is_open());
        rig.terminal.sticks(false);

        let (status, body) = cancelled(&rig, me, id).await;
        assert_eq!((status, body.len()), (StatusCode::OK, 0));
        assert!(!rig.terminal.is_open());
        assert_eq!(
            rig.ended(id).await,
            Outcome::Failed {
                reason: NOT_FINISHED.into()
            }
        );
    }
}
