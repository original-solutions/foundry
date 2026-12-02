//! Why a machine is offline, and a check that dials it now.
//!
//! - `GET /api/machines/{id}/link`: `{online, why, ago_secs}`. `why` is the last trouble this
//!   machine had reaching it ([`Peers::trouble`]) and `ago_secs` how long ago, both `null` when
//!   it has had none since it started. This machine is always online and has no trouble.
//! - `POST /api/machines/{id}/check`: dials the machine at once ([`Peers::check`]), and answers
//!   `{reached, why}`: `why` is the dial's error when it was not reached, else `null`. A failed
//!   check is noted as the latest trouble, so the next `link` read shows it.
//!
//! Both answer `404` for an id the machine list does not hold. Neither is carried: each runs on
//! the machine the UI is served from and speaks of that machine's own links. A reason passes
//! through [`redact`] before it leaves.

use axum::Json;
use axum::extract::{Path, State};
use foundry_proto::ids::MachineId;
use serde::Serialize;

use super::{Api, ApiError, on_store, parse_id};
use crate::secrets::redact;
use crate::sync::Check;

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "MachineLink"))]
pub(crate) struct Link {
    online: bool,
    why: Option<String>,
    ago_secs: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Checked {
    reached: bool,
    why: Option<String>,
}

pub(super) async fn link(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Json<Link>, ApiError> {
    let machine = listed(&api, &id).await?;
    let trouble = api
        .peers
        .trouble(machine)
        .filter(|_| machine != api.peers.me());
    Ok(Json(Link {
        online: api.peers.online().contains(&machine),
        why: trouble.as_ref().map(|t| redact(&t.why)),
        ago_secs: trouble.map(|t| t.ago.as_secs()),
    }))
}

pub(super) async fn check(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Json<Checked>, ApiError> {
    let machine = listed(&api, &id).await?;
    if machine == api.peers.me() {
        return Ok(Json(Checked {
            reached: true,
            why: None,
        }));
    }
    match api.peers.check(machine).await {
        Check::Reached => Ok(Json(Checked {
            reached: true,
            why: None,
        })),
        Check::Unreached(why) => Ok(Json(Checked {
            reached: false,
            why: Some(redact(&why)),
        })),
        Check::NotListed => Err(not_listed(&id)),
    }
}

/// The machine `id` names, when the machine list holds it.
async fn listed(api: &Api, id: &str) -> Result<MachineId, ApiError> {
    let machine = parse_id(id, "machine", MachineId)?;
    let settings = on_store(&api.store, |store| store.settings()).await?;
    if settings.machines.iter().any(|m| m.id == machine) {
        Ok(machine)
    } else {
        Err(not_listed(id))
    }
}

fn not_listed(id: &str) -> ApiError {
    ApiError::NotFound(format!("no machine {id:?} in the machine list"))
}
