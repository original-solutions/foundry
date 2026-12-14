use axum::Router;
use axum::http::StatusCode;
use axum::middleware;
use axum::routing::post;

use super::{Api, carry};
use crate::accounts::SignIns;

pub fn router(api: Api, sign_ins: SignIns) -> Router {
    bare(&api, sign_ins).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(_api: &Api, _sign_ins: SignIns) -> Router {
    Router::new()
        .route(
            "/api/machines/{id}/accounts/sign-in",
            post(|| async { StatusCode::NOT_IMPLEMENTED }),
        )
        .route(
            "/api/machines/{id}/accounts/sign-in/{sign_in}",
            post(|| async { StatusCode::NOT_IMPLEMENTED }),
        )
}
