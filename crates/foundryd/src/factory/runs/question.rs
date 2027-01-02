use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::progress::{Seen, read_progress, step_text};
use super::resumed::{StuckAt, copied, resumed_by_person, stuck_at};
use super::start::{ClaimOutcome, stopped_run};
use super::stuck::StuckCode;
use super::{RunContext, RunError, own_comments, recorded_code, ruling};
use crate::factory::arbiter::{self, Ruling, Verdict};
use crate::factory::decision::{self, Answer, Asked, ChoiceKind};
use crate::factory::github::read::FeedbackKind;
use crate::factory::github::{DirectorPoster, IssueComment, NoPoster, PullRequest};
use crate::factory::ledger::events::Event;
use crate::factory::ledger::steps::{Ruled, Step};
use crate::factory::lifecycle::State;
use crate::factory::messages;
use crate::factory::placing::{self, Reach};
use crate::workspaces::{ReviewSettle, SETTLED_BY};
use foundry_proto::factory::{IssueKey, RunEvent, RunId};
use foundry_proto::settings::SharedSettings;
use serde::{Deserialize, Serialize};

const BEFORE_ANY_COMMENT: &str = "1970-01-01T00:00:00Z";
const FROM_FOUNDRY: &str = "the Foundry board";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub run: RunId,
    pub asked: Asked,
    pub answers: Vec<Answer>,
}

impl Answered {
    fn ids(&self) -> impl Iterator<Item = &str> {
        let answered = self.answers.iter().map(|answer| answer.id.as_str());
        let ruled = self.asked.decided.iter().map(|ruling| ruling.id.as_str());
        answered.chain(ruled)
    }

    fn settled(&self, director: &str) -> Vec<ReviewSettle> {
        let chosen = self
            .answers
            .iter()
            .filter(|answer| answer.kind == ChoiceKind::Settle)
            .map(|answer| (answer.by.as_str(), &answer.id, &answer.text));
        let ruled = self
            .asked
            .decided
            .iter()
            .filter(|ruling| !ruling.stands)
            .map(|ruling| (director, &ruling.id, &ruling.reason));
        chosen
            .chain(ruled)
            .map(|(by, id, reason)| {
                credited(
                    by,
                    ReviewSettle {
                        id: id.clone(),
                        reason: reason.clone(),
                    },
                )
            })
            .collect()
    }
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
        .filter_map(|step| told_by(Step::parse(&step)))
}

fn told_by(step: Step) -> Option<Told> {
    match step {
        Step::DirectorAsked { asked } => serde_json::from_str(&asked).ok().map(Told::Asked),
        Step::DirectorAnswered { answered } => {
            serde_json::from_str(&answered).ok().map(Told::Answered)
        }
        _ => None,
    }
}

pub fn last(events: &[RunEvent]) -> Option<Told> {
    let mut told: Vec<Told> = Vec::new();
    for step in events
        .iter()
        .filter(|event| !copied(event))
        .filter_map(step_text)
    {
        match Step::parse(&step) {
            Step::RulingSaved { k, rulings, .. }
                if rulings.iter().all(|ruling| ruling.ruling != Ruled::Unsure) =>
            {
                while matches!(told.last(), Some(Told::Asked(asked)) if asked.k == k) {
                    told.pop();
                }
            }
            step => told.extend(told_by(step)),
        }
    }
    told.pop()
}

pub(crate) fn waits(events: &[RunEvent], seen: &Seen) -> bool {
    recorded_code(seen) == Some(StuckCode::ArbiterUnsure) && open(events).is_some()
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

pub(super) fn hold(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    issue: IssueKey,
) -> Result<Hold, RunError> {
    let next = ctx.ledger.next_attempt(ctx.repo(), issue)?;
    let Some(run) = stopped_run(ctx, issue, next)? else {
        return Ok(Hold::Free);
    };
    let events = ctx.ledger.read(&run)?;
    let seen = read_progress(&events);
    if !waits(&events, &seen) {
        return Ok(Hold::Free);
    }
    let Some(mut asked) = open(&events) else {
        return Ok(Hold::Free);
    };
    let pull = pull(ctx, &asked)?;
    if pull.as_ref().is_some_and(|pull| pull.merged) {
        return Ok(Hold::Free);
    }
    let stuck = stuck_at(ctx, issue, &seen)?;
    let answers = given(ctx, &run, stuck.as_ref(), &asked)?;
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
                "issue {issue:#} waits for an answer to the Director's question on {}",
                ids.join(", ")
            ),
        }));
    }
    if pull.is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&asked.head)) {
        asked.decided.retain(|ruling| ruling.stands);
    }
    if let Err(why) = waive(ctx, shared, &run, &asked)? {
        return Ok(Hold::Waits(ClaimOutcome::Skipped {
            reason: format!("the Director's rulings on issue {issue:#} are not posted: {why}"),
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
    run: &RunId,
    stuck: Option<&StuckAt>,
    asked: &Asked,
) -> Result<Vec<Answer>, RunError> {
    let since = stuck.map_or(BEFORE_ANY_COMMENT, |stuck| stuck.floor.as_str());
    let feedback =
        ctx.tracker()?
            .pr_feedback(ctx.repo(), asked.pr, since, since, &ctx.config.instructors)?;
    let mut comments: Vec<(&str, &str)> = feedback
        .iter()
        .filter(|item| item.kind == FeedbackKind::PrComment)
        .map(|item| (item.author.as_str(), item.body.as_str()))
        .collect();
    let given = ctx.ledger.run_answers().read(run)?;
    let from_foundry = given.as_ref().and_then(|given| {
        let at = comment_id(given.posted.as_deref()?)?;
        let lines: Vec<String> = given.answers.iter().map(decision::line_of).collect();
        Some((at, lines.join("\n")))
    });
    if let Some((at, lines)) = &from_foundry {
        let before = feedback
            .iter()
            .filter(|item| item.kind == FeedbackKind::PrComment)
            .take_while(|item| comment_id(&item.id).is_none_or(|id| id < *at))
            .count();
        comments.insert(before, (FROM_FOUNDRY, lines));
    }
    let mut answers = decision::answers(&comments, &asked.questions);
    for answer in &mut answers {
        answer.text = ctx.hide(&answer.text);
    }
    Ok(answers)
}

fn comment_id(named: &str) -> Option<u64> {
    let digits = named.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

fn pull(ctx: &RunContext<'_>, asked: &Asked) -> Result<Option<PullRequest>, RunError> {
    Ok(ctx.tracker()?.pull_request(ctx.repo(), asked.pr)?)
}

fn waive(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    run: &RunId,
    asked: &Asked,
) -> Result<Result<(), String>, RunError> {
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
    let owed = Owed {
        k: asked.k,
        head: &asked.head,
        pr: asked.pr,
        url: &asked.url,
        rulings: &rulings,
        note: "",
    };
    Ok(post(ctx, shared, run, &owed, false)?.map(|_| ()))
}

pub(super) struct Owed<'a> {
    pub(super) k: u32,
    pub(super) head: &'a str,
    pub(super) pr: u64,
    pub(super) url: &'a str,
    pub(super) rulings: &'a [Ruling],
    pub(super) note: &'a str,
}

pub(super) fn post(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    run: &RunId,
    asked: &Owed<'_>,
    standing_too: bool,
) -> Result<Result<Option<String>, String>, RunError> {
    if let Some(why) = ruling::refusal(ctx) {
        return Ok(Err(why));
    }
    if ctx.settings.project.director.is_empty()
        && placing::settles_reader(
            ctx.view,
            shared,
            placing::For::project(&ctx.project.fleet_login, shared, ctx.project.id),
            placing::Need::of_review(ctx.config.review_that_asks()),
        ) == Reach::None
    {
        return Ok(Err(ruling::NO_SETTLES_READER.into()));
    }
    let poster: Arc<dyn DirectorPoster> = match ctx.tracker()?.ruling_poster() {
        Ok(poster) => poster,
        Err(NoPoster::Never(why) | NoPoster::Missing(why)) => return Ok(Err(why)),
        Err(NoPoster::Later(error)) => return Err(error.into()),
    };
    let only_foundrys = ruling::unforgeable(ctx, run, poster.login())?;
    let posted: Vec<IssueComment> = poster
        .pr_comments(ctx.repo(), asked.pr)?
        .into_iter()
        .filter(|comment| {
            comment
                .author
                .as_deref()
                .is_some_and(|author| author.eq_ignore_ascii_case(poster.login()))
        })
        .collect();
    let at = |comment: &IssueComment| format!("{}#issuecomment-{}", asked.url, comment.id);
    let found = |ruling: &Ruling| {
        posted
            .iter()
            .rev()
            .filter(|_| only_foundrys)
            .find(|comment| arbiter::is_posted(ruling, &comment.body, run, asked.head))
    };
    let owed: Vec<Ruling> = asked
        .rulings
        .iter()
        .filter(|ruling| found(ruling).is_none())
        .cloned()
        .collect();
    if owed
        .iter()
        .any(|ruling| standing_too || ruling.verdict == Verdict::Wrong)
    {
        let text = arbiter::comment_noting(run, asked.k, asked.head, &owed, asked.note);
        let shown = poster.as_posted(&text)?;
        if let Some(same) = posted
            .iter()
            .find(|comment| same_text(&comment.body, &shown))
        {
            return Ok(Ok(Some(at(same))));
        }
        let url = poster.post_pr_comment(ctx.repo(), asked.pr, &text)?;
        return Ok(Ok(Some(url)));
    }
    Ok(Ok(asked.rulings.iter().find_map(found).map(at)))
}

fn same_text(one: &str, other: &str) -> bool {
    let plain = |text: &str| text.replace("\r\n", "\n").trim().to_owned();
    plain(one) == plain(other)
}

pub(super) fn answered_paragraph(
    ctx: &RunContext<'_>,
    run: &RunId,
) -> Result<Option<String>, RunError> {
    let mut own = true;
    let mut launched = false;
    let mut continued: Option<String> = None;
    let mut later: Vec<RunEvent> = Vec::new();
    for attempt in (1..=run.attempt()).rev() {
        let held = RunId::new(ctx.repo(), run.issue(), attempt).map_err(RunError::Invalid)?;
        let events = ctx.ledger.read(&held)?;
        let seen = read_progress(&events);
        own = own && (held == *run || resumed_by_person(&later, &held));
        if own {
            continued = continued.or(seen.launch_resumed_pr);
        } else if completed(&events) {
            return Ok(None);
        } else {
            launched |= seen.thread_id.is_some();
        }
        if let Some(answered) = last_answered(&events) {
            let same_pull = continued
                .as_deref()
                .is_some_and(|url| url.eq_ignore_ascii_case(&answered.asked.url));
            let told = own
                || same_pull
                || (!launched && !pull(ctx, &answered.asked)?.is_some_and(|pull| pull.merged));
            return Ok(told.then(|| paragraph(ctx, &answered)));
        }
        later = events;
    }
    Ok(None)
}

#[derive(Default)]
pub(super) struct FindingIds(BTreeSet<String>);

impl FindingIds {
    pub(super) fn holds(&self, id: &str) -> bool {
        self.0.contains(&id.to_ascii_uppercase())
    }

    pub(super) fn insert(&mut self, id: &str) -> bool {
        self.0.insert(id.to_ascii_uppercase())
    }
}

impl<'a> Extend<&'a str> for FindingIds {
    fn extend<I: IntoIterator<Item = &'a str>>(&mut self, ids: I) {
        self.0.extend(ids.into_iter().map(str::to_ascii_uppercase));
    }
}

impl<'a> FromIterator<&'a str> for FindingIds {
    fn from_iter<I: IntoIterator<Item = &'a str>>(ids: I) -> Self {
        let mut held = Self::default();
        held.extend(ids);
        held
    }
}

pub(super) fn kept_settles(
    ctx: &RunContext<'_>,
    run: &RunId,
    pr: u64,
    round: u32,
) -> Result<Vec<ReviewSettle>, RunError> {
    let mut rounds = BTreeMap::new();
    let mut settles = Vec::new();
    let mut decided = FindingIds::default();
    for attempt in (1..=run.attempt()).rev() {
        let held = RunId::new(ctx.repo(), run.issue(), attempt).map_err(RunError::Invalid)?;
        let events = ctx.ledger.read(&held)?;
        let own = held == *run;
        if !own && completed(&events) {
            break;
        }
        rounds.extend(posted_rounds(&events, own.then_some(round)));
        if let Some(answered) = last_answered(&events) {
            let asked_on = posted_rounds(&ctx.ledger.read(&answered.run)?, None);
            let asked_on = asked_on.into_keys().max().unwrap_or(0);
            let already_sent = rounds.iter().any(|(at, sent)| *sent && *at > asked_on);
            if answered.asked.pr != pr || already_sent {
                break;
            }
            let kept = answered.settled(&ctx.settings.project.director);
            settles.extend(kept.into_iter().filter(|settle| !decided.holds(&settle.id)));
            decided.extend(answered.ids());
        }
    }
    Ok(settles)
}

fn posted_rounds(events: &[RunEvent], except: Option<u32>) -> BTreeMap<u64, bool> {
    let unsent = ruling::rounds_sent_none(events);
    let mut rounds = BTreeMap::new();
    for step in events.iter().filter_map(step_text) {
        if let Step::ReviewSaved { k, round, .. } = Step::parse(&step)
            && Some(k) != except
        {
            rounds.entry(round).or_insert(!unsent.contains(&k));
        }
    }
    rounds
}

pub(super) fn credited(by: &str, settle: ReviewSettle) -> ReviewSettle {
    if by.is_empty() || by.eq_ignore_ascii_case(SETTLED_BY) {
        return settle;
    }
    ReviewSettle {
        reason: format!("settled by {by}: {}", settle.reason),
        ..settle
    }
}

fn last_answered(events: &[RunEvent]) -> Option<Answered> {
    told(events).rev().find_map(|told| match told {
        Told::Answered(answered) => Some(answered),
        Told::Asked(_) => None,
    })
}

pub(super) fn completed(events: &[RunEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            Event::from_parts(&event.event, &event.data),
            Some(Event::StateChanged {
                to: State::PrOpen,
                ..
            })
        )
    })
}

fn paragraph(ctx: &RunContext<'_>, answered: &Answered) -> String {
    let Answered {
        run,
        asked,
        answers,
    } = answered;
    let fixes: Vec<(&str, &str)> = answers
        .iter()
        .filter(|answer| answer.kind == ChoiceKind::Fix)
        .map(|answer| (answer.id.as_str(), answer.text.as_str()))
        .collect();
    let stands: Vec<(&str, &str)> = asked
        .decided
        .iter()
        .filter(|ruling| ruling.stands)
        .map(|ruling| (ruling.id.as_str(), ruling.reason.as_str()))
        .collect();
    let settles = answered.settled(&ctx.settings.project.director);
    let settled: Vec<&str> = settles.iter().map(|settle| settle.id.as_str()).collect();
    messages::answered_paragraph(
        run,
        &messages::Answered {
            url: &asked.url,
            fixes: &fixes,
            stands: &stands,
            settled: &settled,
        },
    )
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod review_settles {
    use foundry_proto::factory::RunId;

    use super::{Answered, kept_settles};
    use crate::factory::decision::{Answer, Asked, ChoiceKind, Decided};
    use crate::factory::ledger::steps::Step;
    use crate::factory::lifecycle::State;
    use crate::factory::runs::testing::{ISSUE, REPO, Rig};
    use crate::workspaces::ReviewSettle;

    fn run(attempt: u32) -> RunId {
        RunId::new(REPO, ISSUE, attempt).unwrap()
    }

    fn answer(id: &str, kind: ChoiceKind, text: &str) -> Answer {
        Answer {
            id: id.into(),
            kind,
            text: text.into(),
            by: "tom".into(),
        }
    }

    fn decided(id: &str, stands: bool, reason: &str) -> Decided {
        Decided {
            id: id.into(),
            stands,
            reason: reason.into(),
        }
    }

    fn answered_to(asking: u32, decided: Vec<Decided>, answers: Vec<Answer>) -> String {
        let answered = serde_json::to_string(&Answered {
            run: run(asking),
            asked: Asked {
                pr: 12,
                decided,
                ..Asked::default()
            },
            answers,
        })
        .unwrap();
        Step::DirectorAnswered { answered }.to_string()
    }

    fn answered() -> String {
        answered_to(
            1,
            vec![
                decided("F1", false, "the caller checks it"),
                decided("F2", true, "it is still there"),
            ],
            vec![
                answer("F3", ChoiceKind::Settle, "we accept this"),
                answer("F4", ChoiceKind::Fix, "add the guard"),
            ],
        )
    }

    fn reviewed(k: u32, round: u64) -> String {
        Step::ReviewSaved {
            k,
            status: "open".into(),
            round,
            score: "3".into(),
            head: "cb6b77800000000000000000000000000000000a".into(),
            blockers: 1,
            actions: 0,
            settled: 0,
            comment: "https://github.com/rawphp/softfac/pull/12#issuecomment-1".into(),
            ids: vec!["F1".into()],
        }
        .to_string()
    }

    fn kept() -> Vec<ReviewSettle> {
        [
            ("F3", "settled by tom: we accept this"),
            ("F1", "the caller checks it"),
        ]
        .map(|(id, reason)| ReviewSettle {
            id: id.into(),
            reason: reason.into(),
        })
        .into()
    }

    #[test]
    fn a_resumed_run_keeps_the_wrong_rulings_and_the_settle_answers_on_its_pull_request() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 1));
        rig.step(&run(2), &answered());
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 12, 1).unwrap(), kept());
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 13, 1).unwrap(), []);
        assert_eq!(kept_settles(&rig.ctx(), &run(1), 12, 1).unwrap(), []);
    }

    #[test]
    fn a_round_saved_since_the_answer_already_holds_its_settles() {
        let rig = Rig::on_fake();
        rig.step(&run(2), &answered());
        rig.step(&run(2), &reviewed(1, 1));
        assert_eq!(
            kept_settles(&rig.ctx(), &run(2), 12, 1).unwrap(),
            kept(),
            "round 1 read again"
        );
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 12, 2).unwrap(), []);
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), []);
    }

    #[test]
    fn a_round_that_posted_nothing_new_leaves_the_settles_to_the_next_round() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 4));
        rig.step(&run(1), &reviewed(2, 5));
        rig.step(&run(2), &answered());
        rig.step(&run(2), &reviewed(1, 5));
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 12, 2).unwrap(), kept());
        assert_eq!(
            kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(),
            kept(),
            "the next attempt"
        );
        rig.step(&run(2), &reviewed(2, 6));
        assert_eq!(
            kept_settles(&rig.ctx(), &run(2), 12, 2).unwrap(),
            kept(),
            "round 2 read again"
        );
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 12, 3).unwrap(), []);
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), []);
    }

    fn chose(k: u32, ids: &[&str]) -> String {
        Step::ReviewSettlesSent {
            k,
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        }
        .to_string()
    }

    #[test]
    fn a_posted_round_that_was_sent_no_settles_leaves_them_to_the_next_round() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 5));
        rig.step(&run(2), &answered());
        rig.step(&run(2), &chose(1, &[]));
        rig.step(&run(2), &reviewed(1, 6));
        assert_eq!(kept_settles(&rig.ctx(), &run(2), 12, 2).unwrap(), kept());
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), kept());
        rig.step(&run(2), &chose(2, &["F3", "F1"]));
        rig.step(&run(2), &reviewed(2, 6));
        assert_eq!(
            kept_settles(&rig.ctx(), &run(2), 12, 3).unwrap(),
            kept(),
            "round 2 was sent them and posted nothing"
        );
        rig.step(&run(3), &chose(1, &["F3", "F1"]));
        rig.step(&run(3), &reviewed(1, 6));
        assert_eq!(
            kept_settles(&rig.ctx(), &run(3), 12, 2).unwrap(),
            kept(),
            "nor did the next attempt"
        );
        rig.step(&run(3), &chose(2, &["F3", "F1"]));
        rig.step(&run(3), &reviewed(2, 7));
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 3).unwrap(), []);
        rig.step(&run(3), &chose(3, &[]));
        rig.step(&run(3), &reviewed(3, 7));
        assert_eq!(
            kept_settles(&rig.ctx(), &run(3), 12, 4).unwrap(),
            [],
            "round 3 owed none and posted nothing"
        );
    }

    #[test]
    fn a_settle_names_who_made_it_unless_foundry_director_did() {
        for (director, ruled) in [
            ("", "the caller checks it"),
            ("foundry-director", "the caller checks it"),
            (
                "director-bot",
                "settled by director-bot: the caller checks it",
            ),
        ] {
            let mut rig = Rig::on_fake();
            rig.settings.project.director = director.into();
            rig.step(&run(2), &answered());
            let reasons: Vec<String> = kept_settles(&rig.ctx(), &run(2), 12, 1)
                .unwrap()
                .into_iter()
                .map(|settle| settle.reason)
                .collect();
            assert_eq!(
                reasons,
                ["settled by tom: we accept this", ruled],
                "{director:?}"
            );
        }
    }

    #[test]
    fn an_attempt_that_ended_before_its_review_leaves_the_settles_to_the_next() {
        let rig = Rig::on_fake();
        rig.step(&run(2), &answered());
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), kept());
        rig.moved(&run(2), State::Building, State::PrOpen);
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), []);
    }

    #[test]
    fn an_attempt_completed_before_the_newest_answer_does_not_end_its_settles() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &answered_to(1, Vec::new(), Vec::new()));
        rig.moved(&run(1), State::Building, State::PrOpen);
        rig.step(&run(2), &reviewed(1, 5));
        let answers = vec![answer("F5", ChoiceKind::Settle, "this one too")];
        rig.step(&run(3), &answered_to(2, Vec::new(), answers));
        let settles = [ReviewSettle {
            id: "F5".into(),
            reason: "settled by tom: this one too".into(),
        }];
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), settles);
        assert_eq!(kept_settles(&rig.ctx(), &run(4), 12, 1).unwrap(), settles);
    }

    #[test]
    fn a_second_question_before_a_posted_round_keeps_the_first_answers_settles() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 5));
        rig.step(&run(2), &answered());
        rig.step(&run(2), &reviewed(1, 5));
        let second = vec![answer("F5", ChoiceKind::Settle, "this one too")];
        rig.step(&run(3), &answered_to(2, Vec::new(), second));
        let both: Vec<ReviewSettle> = [ReviewSettle {
            id: "F5".into(),
            reason: "settled by tom: this one too".into(),
        }]
        .into_iter()
        .chain(kept())
        .collect();
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), both);
        rig.step(&run(3), &reviewed(1, 6));
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 2).unwrap(), []);
    }

    #[test]
    fn a_round_posted_between_two_questions_already_holds_the_first_answers_settles() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 5));
        rig.step(&run(2), &answered());
        rig.step(&run(2), &reviewed(1, 6));
        let second = vec![answer("F5", ChoiceKind::Settle, "this one too")];
        rig.step(&run(3), &answered_to(2, Vec::new(), second));
        let ids: Vec<String> = kept_settles(&rig.ctx(), &run(3), 12, 1)
            .unwrap()
            .into_iter()
            .map(|settle| settle.id)
            .collect();
        assert_eq!(ids, ["F5"]);
    }

    #[test]
    fn the_newest_decision_on_a_finding_is_the_one_kept() {
        let rig = Rig::on_fake();
        rig.step(&run(1), &reviewed(1, 5));
        rig.step(&run(2), &answered());
        rig.step(&run(2), &reviewed(1, 5));
        let second = answered_to(
            2,
            vec![decided("f1", true, "the caller does not check it")],
            vec![answer("f3", ChoiceKind::Fix, "fix it after all")],
        );
        rig.step(&run(3), &second);
        assert_eq!(kept_settles(&rig.ctx(), &run(3), 12, 1).unwrap(), []);
    }
}
