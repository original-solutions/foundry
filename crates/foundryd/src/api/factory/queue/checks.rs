use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use foundry_proto::factory::RunId;
use foundry_proto::ids::ProjectId;

use super::super::{Carry, Refused, View, ledger_here, on_tracker, run_named, to_lease_holder};
use super::lease_lost;
use crate::api::actions::conflict;
use crate::api::{ApiError, on_store};
use crate::factory::queue::pressed::{Pressed, Pressing};
use crate::factory::runs::{RunError, merging};
use crate::factory::worker::Guard;

const NOT_RERUN: &str = "the checks were not run again";
const NOT_SENT_BACK: &str = "the pull request was not sent back to a session";

#[derive(Clone, Copy)]
enum Ask {
    Rerun,
    Fix,
}

impl Ask {
    fn route(self) -> &'static str {
        match self {
            Ask::Rerun => "rerun-checks",
            Ask::Fix => "fix-checks",
        }
    }

    fn not_done(self) -> &'static str {
        match self {
            Ask::Rerun => NOT_RERUN,
            Ask::Fix => NOT_SENT_BACK,
        }
    }
}

pub(in crate::api::factory) async fn rerun_checks_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    checks_run(&view, &headers, &id, Ask::Rerun).await
}

pub(in crate::api::factory) async fn fix_checks_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    checks_run(&view, &headers, &id, Ask::Fix).await
}

async fn checks_run(
    view: &View,
    headers: &HeaderMap,
    id: &str,
    ask: Ask,
) -> Result<Response, ApiError> {
    let run = run_named(id)?;
    if let Some((project, (guard, generation))) = view.leases.held_on(run.repo()) {
        view.readable().await?;
        return checks_here(view, run, project, guard, generation, ask).await;
    }
    to_lease_holder(
        view,
        headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/{}", ask.route()),
            content_type: None,
            body: &[],
            not_done: ask.not_done(),
            holder_does: "does it",
            project: None,
        },
    )
    .await
}

async fn checks_here(
    view: &View,
    run: RunId,
    project: ProjectId,
    guard: Arc<dyn Guard>,
    generation: u64,
    ask: Ask,
) -> Result<Response, ApiError> {
    let not_done = ask.not_done();
    let settings = on_store(&view.store, |store| store.settings()).await?;
    if !merging::queued(&settings, project) {
        return Err(conflict(format!(
            "the project's merge queue is off, so {not_done}"
        )));
    }
    let ledger = ledger_here(view, generation);
    let repo = run.repo().to_owned();
    let pressed = on_tracker(
        view,
        &settings,
        project,
        &repo,
        not_done,
        move |hosts, _| {
            let pressing = Pressing {
                code: &*hosts.code,
                ledger: &ledger,
                guard: &*guard,
                run: &run,
            };
            let pressed = match ask {
                Ask::Rerun => pressing.rerun(),
                Ask::Fix => pressing.fix(),
            };
            match pressed {
                Err(RunError::Tracker(error)) => Err(Refused {
                    error,
                    after: format!(", so {not_done}"),
                }),
                other => Ok(other),
            }
        },
    )
    .await?;
    let why = match pressed {
        Ok(Pressed::Done) => {
            return view.answer_made(serde_json::json!({ "asked": true })).await;
        }
        Ok(Pressed::NotWaiting) => "this run is not waiting for merge".to_owned(),
        Ok(Pressed::Moved) => "the pull request has moved past the head the gate passed".to_owned(),
        Ok(Pressed::NoneFailed) => "no required check has failed on this head".to_owned(),
        Ok(Pressed::StillRunning) => {
            "the workflow run of a failed check has not ended yet".to_owned()
        }
        Ok(Pressed::NotByActions) => {
            "GitHub Actions has no failed workflow run on this head".to_owned()
        }
        Ok(Pressed::Unreadable(why)) => why.trim_end_matches('.').to_owned(),
        Err(RunError::LeaseLost(lost)) => return Err(lease_lost(view, &lost, not_done).await),
        Err(error) => {
            return Err(ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                view.hide(format!("{error}, so {not_done}")).await,
            ));
        }
    };
    Err(conflict(view.hide(format!("{why}, so {not_done}")).await))
}
