use std::collections::BTreeSet;

use foundry_proto::factory::{RunEvent, RunId};

use super::feedback::{ISSUE_COMMENT_ID, issue_comment_feedback_id};
use super::progress::{Seen, read_progress};
use super::{RunContext, RunError};
use crate::factory::director_records::{SAID_ID, Said};
use crate::factory::ledger::events::{Cause, CauseStep, Event, names};
use crate::factory::messages::{self, INSTRUCTION_LIMIT};

const AT_LAUNCH: &str = "comment-forwarded";

fn had(seen: &Seen, said: &Said) -> bool {
    seen.forwarded.contains(&said.id)
        || seen
            .feedback_sent
            .contains(&issue_comment_feedback_id(&said.id))
}

fn at_launch() -> Cause {
    Cause::new(CauseStep::Start, AT_LAUNCH)
}

fn given_to_no_session(events: &[RunEvent]) -> BTreeSet<String> {
    let at_launch = serde_json::to_value(at_launch()).ok();
    events
        .iter()
        .rev()
        .take_while(|event| event.event != names::SESSION_LAUNCHED)
        .filter(|event| event.cause == at_launch)
        .filter_map(|event| match Event::from_parts(&event.event, &event.data) {
            Some(Event::CommentForwarded { comment_id }) => Some(comment_id),
            _ => None,
        })
        .collect()
}

pub(super) fn had_by(seen: &Seen, events: &[RunEvent]) -> BTreeSet<String> {
    let unheard = given_to_no_session(events);
    let undelivered = seen
        .feedback_undelivered
        .iter()
        .flat_map(|round| &round.items)
        .collect::<BTreeSet<_>>();
    let in_rounds = seen
        .feedback_sent
        .iter()
        .filter(|id| !undelivered.contains(id))
        .filter_map(|id| id.strip_prefix(ISSUE_COMMENT_ID));
    seen.forwarded
        .iter()
        .filter(|id| !unheard.contains(*id))
        .map(String::as_str)
        .chain(in_rounds)
        .filter(|id| id.starts_with(SAID_ID))
        .map(str::to_owned)
        .collect()
}

pub(super) fn unsent(
    ctx: &RunContext<'_>,
    run: &RunId,
    seen: &Seen,
) -> Result<Vec<Said>, RunError> {
    let mut comments = ctx.director.comments_on(ctx.repo(), run.issue())?;
    comments.retain(|said| !had(seen, said) && !seen.dropped.contains(&said.id));
    Ok(comments)
}

pub(super) fn give_at_launch(ctx: &RunContext<'_>, run: &RunId) -> Result<(), RunError> {
    let seen = read_progress(&ctx.ledger.read(run)?);
    let mut room = INSTRUCTION_LIMIT;
    for (at, said) in unsent(ctx, run, &seen)?.into_iter().enumerate() {
        if at > 0 && said.text.len() > room {
            break;
        }
        room = room.saturating_sub(said.text.len());
        ctx.record(
            run,
            Event::CommentForwarded {
                comment_id: said.id,
            },
            &at_launch(),
        )?;
    }
    Ok(())
}

pub(super) fn paragraph(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Option<String>, RunError> {
    let seen = read_progress(events);
    let comments = ctx.director.comments_on(ctx.repo(), run.issue())?;
    let texts: Vec<&str> = comments
        .iter()
        .filter(|said| had(&seen, said))
        .map(|said| said.text.as_str())
        .collect();
    Ok((!texts.is_empty()).then(|| messages::directors_comments_paragraph(&texts)))
}
