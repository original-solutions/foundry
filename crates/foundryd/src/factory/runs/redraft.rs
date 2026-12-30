use foundry_proto::factory::RunId;

use super::binding::{self, Unbound};
use super::{RunContext, RunError};
use crate::factory::github::{OtherKind, PullRequest, TrackerError};
use crate::factory::ledger::events::{Cause, Event};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Redrafted {
    Kept,
    Closed(PullRequest),
    Refused(Unbound),
}

pub(super) fn redraft(
    ctx: &RunContext<'_>,
    run: &RunId,
    pr: u64,
    pull: &PullRequest,
    cause: &Cause,
) -> Result<Redrafted, RunError> {
    if !pull.open || pull.is_draft {
        return Ok(Redrafted::Kept);
    }
    let failed = match ctx.mark_pr_draft(pr) {
        Ok(()) => None,
        Err(
            error @ RunError::Tracker(
                TrackerError::NotFound { .. }
                | TrackerError::Other {
                    kind: OtherKind::Failed | OtherKind::NoAnswer,
                    ..
                },
            ),
        ) => Some(error),
        Err(error) => return Err(error),
    };
    match ctx.tracker()?.pull_request(ctx.repo(), pr) {
        Err(read) => Err(failed.unwrap_or_else(|| read.into())),
        Ok(Some(now)) if !now.open => Ok(Redrafted::Closed(now)),
        Ok(Some(now)) if failed.is_none() || now.is_draft => {
            ctx.record(run, Event::PrSetDraft { pr }, cause)?;
            Ok(Redrafted::Kept)
        }
        Ok(found) => match failed {
            Some(error) if got_no_answer(&error) => Err(error),
            _ if found.is_some() => Ok(Redrafted::Refused(binding::not_a_draft(pr))),
            _ => Ok(Redrafted::Refused(binding::does_not_exist(pr))),
        },
    }
}

fn got_no_answer(error: &RunError) -> bool {
    matches!(
        error,
        RunError::Tracker(TrackerError::Other {
            kind: OtherKind::NoAnswer,
            ..
        })
    )
}
