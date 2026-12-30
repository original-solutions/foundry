use foundry_proto::factory::RunId;

use crate::factory::github::QueueRefGone;
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::Step;
use crate::factory::runs::{RunContext, RunError};

const SAID_AT_MOST: usize = 300;
const NO_WORDS: &str = "it gave no words";

pub(super) fn branch(pull: u64, k: u32) -> String {
    format!("foundry-queue/{pull}-{k}")
}

pub(super) fn build_branch(pull: u64, k: u32) -> String {
    format!("foundry-queue-build/{pull}-{k}")
}

pub(super) fn landing_branch(pull: u64, k: u32) -> String {
    format!("foundry-queue-build/{pull}-{k}-tip")
}

pub(super) fn cause() -> Cause {
    Cause::new(CauseStep::Pass, "queue")
}

pub(super) fn said(ctx: &RunContext<'_>, words: &str) -> String {
    short(&ctx.hide(words))
}

pub(super) fn short(words: &str) -> String {
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.chars().take(SAID_AT_MOST).collect::<String>() {
        line if line.is_empty() => NO_WORDS.to_owned(),
        line => line,
    }
}

pub(super) fn write(ctx: &RunContext<'_>, run: &RunId, step: &Step) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, step, &cause())
}

pub(super) fn delete(ctx: &RunContext<'_>, branch: &str) -> Result<(), RunError> {
    if branch.starts_with("foundry-queue/")
        && let Err(error) = ctx.tracker()?.cancel_queue_runs(ctx.repo(), branch)
    {
        tracing::warn!(
            project = %ctx.project.id,
            queue = branch,
            "factory: the push runs of a queue branch were not all cancelled: {}",
            said(ctx, &error.to_string())
        );
    }
    match ctx.tracker()?.delete_queue_ref(ctx.repo(), branch)? {
        QueueRefGone::Deleted | QueueRefGone::Missing => Ok(()),
        QueueRefGone::Refused { message } => Err(RunError::Invalid(format!(
            "GitHub refused to delete {branch}: {}",
            said(ctx, &message)
        ))),
    }
}
