use std::sync::Arc;

use super::progress::{read_progress, step_text};
use super::resumed::{StuckAt, copied, stuck_at};
use super::start::{ClaimOutcome, stopped_run};
use super::stuck::StuckCode;
use super::{RunContext, RunError, own_comments, recorded_code};
use crate::factory::arbiter::{self, Ruling, Verdict};
use crate::factory::decision::{self, Answer, Asked, ChoiceKind};
use crate::factory::github::read::FeedbackKind;
use crate::factory::github::{DirectorPoster, NoPoster};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::messages;
use foundry_proto::factory::{RunEvent, RunId};
use serde::{Deserialize, Serialize};

const BEFORE_ANY_COMMENT: &str = "1970-01-01T00:00:00Z";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub run: RunId,
    pub asked: Asked,
    pub answers: Vec<Answer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Asked(Asked),
    Answered(Answered),
}

#[derive(Debug)]
pub(super) enum Hold {
    Free,
    Waits(ClaimOutcome),
    Answered(Step),
}

fn told(events: &[RunEvent]) -> impl DoubleEndedIterator<Item = Told> + '_ {
    events
        .iter()
        .filter(|event| !copied(event))
        .filter_map(step_text)
        .filter_map(|step| match Step::parse(&step) {
            Step::DirectorAsked { asked } => serde_json::from_str(&asked).ok().map(Told::Asked),
            Step::DirectorAnswered { answered } => {
                serde_json::from_str(&answered).ok().map(Told::Answered)
            }
            _ => None,
        })
}

pub fn last(events: &[RunEvent]) -> Option<Told> {
    told(events).next_back()
}

fn open(events: &[RunEvent]) -> Option<Asked> {
    match last(events)? {
        Told::Asked(asked) => Some(asked),
        Told::Answered(_) => None,
    }
}

pub(super) fn asked_of(
    ctx: &RunContext<'_>,
    run: &RunId,
    code: &StuckCode,
) -> Result<Option<Asked>, RunError> {
    if *code != StuckCode::ArbiterUnsure {
        return Ok(None);
    }
    Ok(open(&ctx.ledger.read(run)?))
}

pub(super) fn hold(ctx: &RunContext<'_>, issue: u64) -> Result<Hold, RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let Some(run) = stopped_run(ctx, issue, next)? else {
        return Ok(Hold::Free);
    };
    let events = ctx.ledger.read(&run)?;
    let seen = read_progress(&events);
    if recorded_code(&seen) != Some(StuckCode::ArbiterUnsure) {
        return Ok(Hold::Free);
    }
    let Some(asked) = open(&events) else {
        return Ok(Hold::Free);
    };
    let stuck = stuck_at(ctx, issue, &seen)?;
    let answers = given(ctx, stuck.as_ref(), &asked)?;
    let unanswered = decision::open(&asked.questions, &answers);
    ctx.held()?;
    if !unanswered.is_empty() {
        let above = stuck.and_then(|stuck| stuck.comment).unwrap_or(0);
        let pointed = own_comments(ctx, issue)?
            .iter()
            .any(|own| own.id > above && decision::is_pointer(&own.body));
        if !pointed {
            ctx.post_comment(issue, &decision::pointer(&asked, &unanswered))?;
        }
        ctx.set_state(issue, State::Stuck)?;
        let ids: Vec<&str> = unanswered
            .iter()
            .map(|question| question.id.as_str())
            .collect();
        return Ok(Hold::Waits(ClaimOutcome::Refused {
            reason: format!(
                "issue #{issue} waits for an answer to the Director's question on {}",
                ids.join(", ")
            ),
        }));
    }
    if let Err(why) = waive(ctx, &run, &asked)? {
        return Ok(Hold::Waits(ClaimOutcome::Skipped {
            reason: format!("the Director's rulings on issue #{issue} are not posted: {why}"),
        }));
    }
    let answered = serde_json::to_string(&Answered {
        run,
        asked,
        answers,
    })
    .map_err(|error| RunError::Invalid(error.to_string()))?;
    Ok(Hold::Answered(Step::DirectorAnswered { answered }))
}

fn given(
    ctx: &RunContext<'_>,
    stuck: Option<&StuckAt>,
    asked: &Asked,
) -> Result<Vec<Answer>, RunError> {
    let since = stuck.map_or(BEFORE_ANY_COMMENT, |stuck| stuck.floor.as_str());
    let feedback =
        ctx.tracker()?
            .pr_feedback(ctx.repo(), asked.pr, since, since, &ctx.config.instructors)?;
    let comments: Vec<(&str, &str)> = feedback
        .iter()
        .filter(|item| item.kind == FeedbackKind::PrComment)
        .map(|item| (item.author.as_str(), item.body.as_str()))
        .collect();
    let mut answers = decision::answers(&comments, &asked.questions);
    for answer in &mut answers {
        answer.text = ctx.hide(&answer.text);
    }
    Ok(answers)
}

fn waive(ctx: &RunContext<'_>, run: &RunId, asked: &Asked) -> Result<Result<(), String>, RunError> {
    if asked.decided.iter().all(|ruling| ruling.stands) {
        return Ok(Ok(()));
    }
    let rulings: Vec<Ruling> = asked
        .decided
        .iter()
        .map(|ruling| Ruling {
            id: ruling.id.clone(),
            verdict: if ruling.stands {
                Verdict::Stands
            } else {
                Verdict::Wrong
            },
            reason: ruling.reason.clone(),
        })
        .collect();
    let poster: Arc<dyn DirectorPoster> = match ctx.tracker()?.director_poster() {
        Ok(poster) => poster,
        Err(NoPoster::Never(why) | NoPoster::Missing(why)) => return Ok(Err(why)),
        Err(NoPoster::Later(error)) => return Err(error.into()),
    };
    let posted = poster
        .issue_comments(ctx.repo(), asked.pr)?
        .iter()
        .filter(|comment| {
            comment
                .author
                .as_deref()
                .is_some_and(|author| author.eq_ignore_ascii_case(poster.login()))
        })
        .any(|comment| {
            arbiter::read_comment(&comment.body, run, asked.k, &asked.head, &[]).is_some()
        });
    if !posted {
        poster.post_comment(
            ctx.repo(),
            asked.pr,
            &arbiter::comment(run, asked.k, &asked.head, &rulings),
        )?;
    }
    Ok(Ok(()))
}

pub(super) fn answered_paragraph(
    ctx: &RunContext<'_>,
    run: &RunId,
) -> Result<Option<String>, RunError> {
    for attempt in (1..=run.attempt()).rev() {
        let held = RunId::new(ctx.repo(), run.issue(), attempt).map_err(RunError::Invalid)?;
        let answered = told(&ctx.ledger.read(&held)?)
            .rev()
            .find_map(|told| match told {
                Told::Answered(answered) => Some(answered),
                Told::Asked(_) => None,
            });
        if let Some(answered) = answered {
            return Ok(Some(paragraph(ctx, &answered)));
        }
    }
    Ok(None)
}

fn paragraph(ctx: &RunContext<'_>, answered: &Answered) -> String {
    let Answered {
        run,
        asked,
        answers,
    } = answered;
    let answered = |kind: ChoiceKind| answers.iter().filter(move |answer| answer.kind == kind);
    let ruled = |stands: bool| {
        asked
            .decided
            .iter()
            .filter(move |ruling| ruling.stands == stands)
    };
    let fixes: Vec<(&str, &str)> = answered(ChoiceKind::Fix)
        .map(|answer| (answer.id.as_str(), answer.text.as_str()))
        .collect();
    let stands: Vec<(&str, &str)> = ruled(true)
        .map(|ruling| (ruling.id.as_str(), ruling.reason.as_str()))
        .collect();
    let settled: Vec<&str> = answered(ChoiceKind::Settle)
        .map(|answer| answer.id.as_str())
        .chain(ruled(false).map(|ruling| ruling.id.as_str()))
        .collect();
    messages::answered_paragraph(
        ctx.repo(),
        run,
        &messages::Answered {
            url: &asked.url,
            fixes: &fixes,
            stands: &stands,
            settled: &settled,
        },
    )
}
