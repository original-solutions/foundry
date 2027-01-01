use axum::Router;
use axum::middleware;

use std::sync::Arc;

use foundry_proto::ids::MachineId;

use super::{Api, carry};
use crate::github_http::Http;
use crate::secrets::Secrets;

pub fn router(api: Api, me: MachineId, secrets: Arc<dyn Secrets>, http: Arc<dyn Http>) -> Router {
    bare(me, secrets, http).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(_me: MachineId, _secrets: Arc<dyn Secrets>, _http: Arc<dyn Http>) -> Router {
    Router::new()
}
