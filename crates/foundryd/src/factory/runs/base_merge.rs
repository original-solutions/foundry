use foundry_proto::ids::WorkspaceId;

use super::{RunContext, RunError, Stop};
use crate::factory::messages;
use crate::factory::worker::WorkerError;
use crate::workspaces::BaseMerge;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Needed {
    pub(super) base: String,
}

pub(super) fn merge(
    ctx: &RunContext<'_>,
    workspace: WorkspaceId,
    needed: Option<&Needed>,
) -> Result<Result<Option<String>, Stop>, RunError> {
    let Some(Needed { base }) = needed else {
        return Ok(Ok(None));
    };
    let answer = match ctx.worker()?.merge_base(workspace, base) {
        Ok(answer) => answer,
        Err(error @ (WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
            return Err(error.into());
        }
        Err(error) => {
            tracing::warn!(%workspace, "the base was not merged for the session: {error}");
            return Ok(Ok(None));
        }
    };
    Ok(match answer {
        BaseMerge::NotNeeded | BaseMerge::LeftAlone | BaseMerge::Unknown => Ok(None),
        BaseMerge::Merged { .. } => Ok(Some(messages::base_merged(base))),
        BaseMerge::InProgress { paths } => Ok(Some(messages::base_merge_in_progress(base, &paths))),
        BaseMerge::Closed { paths } => Err(Stop::new(messages::base_merge_stuck(base, &paths))),
        BaseMerge::HalfMerged { worktree, reason } => Err(Stop {
            detail: Some(messages::base_merge_half_done_detail(
                base, &worktree, &reason,
            )),
            ..Stop::new(messages::base_merge_half_done(base))
        }),
    })
}
