use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::factory::{
    AnswerFailure, AnswerKind, AnswerPart, GivenAnswer, IssueKey, RunAnswerRecord, RunId,
    RunRulingFinding,
};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::RUN_ANSWER_SINCE;
use serde::Serialize;

use super::activity::decision_now;
use super::directing::refusal;
use super::progress::{Seen, read_progress};
use super::question::{self, Told};
use super::ruling::NO_SETTLES_READER;
use crate::factory::acting::{acting_on, no_login};
use crate::factory::decision::{self, Asked, ChoiceKind};
use crate::factory::github::write::Retried;
use crate::factory::github::{Commenting, DirectorPoster, IssueHost, NoPoster, TrackerError};
use crate::factory::ledger::{Hide, Ledger};
use crate::factory::lifecycle::State;
use crate::factory::placing;
use crate::factory::run_answers::{RunAnswerError, RunAnswers, tried_under};
use crate::factory::worker::{Guard, StoreView};
use crate::factory::{Leases, Watched, config, issue_url};
use crate::lock::lock;
use crate::store::Store;

const CUT_OFF: &str = "Foundry stopped before it finished";

pub type Reach = Arc<dyn Fn(&Watched, Hide) -> Option<Arc<dyn Commenting>> + Send + Sync>;

pub struct Answering {
    reach: Reach,
    busy: Mutex<HashSet<RunId>>,
}

impl Answering {
    pub fn new(reach: Reach) -> Self {
        Self {
            reach,
            busy: Mutex::default(),
        }
    }

    fn busy(&self) -> MutexGuard<'_, HashSet<RunId>> {
        lock(&self.busy)
    }

    fn take(&self, run: &RunId) -> Option<Busy<'_>> {
        self.busy().insert(run.clone()).then(|| Busy {
            of: self,
            run: run.clone(),
        })
    }
}

struct Busy<'a> {
    of: &'a Answering,
    run: RunId,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.of.busy().remove(&self.run);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct OpenDecision {
    pub issue: IssueKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub issue_url: Option<String>,
    pub pr: u32,
    pub pr_url: String,
    pub questions: Vec<OpenQuestion>,
    pub decided: Vec<RunRulingFinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub report: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub given: Option<GivenDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub cannot_post: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct OpenQuestion {
    pub id: String,
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub reasoning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub objection: Option<String>,
    pub choices: Vec<OpenChoice>,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct OpenChoice {
    pub kind: AnswerKind,
    pub text: String,
    pub needs_text: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct GivenDecision {
    pub answers: Vec<GivenAnswer>,
    pub lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub posted: Option<String>,
    pub resumed: bool,
    pub working: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub failed: Option<AnswerFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Invalid(String),
    Conflict(String),
    Unavailable(String),
    Failed(String),
}

enum NotPosting {
    Cannot(String),
    Later(String),
}

type Poster = Result<Arc<dyn DirectorPoster>, NotPosting>;

impl NotPosting {
    fn why(self) -> String {
        match self {
            Self::Cannot(why) | Self::Later(why) => why,
        }
    }
}

struct NotDone {
    why: String,
    unanswered: bool,
}

impl From<String> for NotDone {
    fn from(why: String) -> Self {
        Self {
            why,
            unanswered: false,
        }
    }
}

impl NotDone {
    fn of_write(error: &TrackerError) -> Self {
        Self {
            why: error.to_string(),
            unanswered: error.gave_no_answer(),
        }
    }

    fn failure(self, part: AnswerPart) -> AnswerFailure {
        AnswerFailure {
            part,
            reason: self.why,
            unanswered: self.unanswered,
        }
    }
}

pub struct Desk {
    pub me: MachineId,
    pub store: Arc<Mutex<Store>>,
    pub online: BTreeSet<MachineId>,
    pub leases: Arc<Leases>,
    pub hide: Hide,
    pub answering: Arc<Answering>,
}

struct Held {
    watched: Watched,
    guard: Arc<dyn Guard>,
    tracker: Arc<dyn Commenting>,
    answers: RunAnswers,
    asked: Asked,
    decided: Vec<RunRulingFinding>,
    seen: Seen,
    open: bool,
}

impl Desk {
    pub fn show(&self, run: &RunId) -> Result<OpenDecision, Refused> {
        let held = self.held(run)?;
        let given = self.given(&held, run)?;
        if given.is_none() && !held.open {
            return Err(moved_on(run));
        }
        let settled = given.as_ref().is_some_and(|given| given.posted.is_some())
            || self.answering.busy().contains(run);
        let cannot_post = if settled {
            None
        } else {
            self.cannot_post(&self.poster(&held))
        };
        self.shown(&held, run, given, cannot_post)
    }

    pub fn answer(&self, run: &RunId, given: &[GivenAnswer]) -> Result<OpenDecision, Refused> {
        let held = self.held(run)?;
        if self.given(&held, run)?.is_some() {
            return Err(answered(run));
        }
        if !held.open {
            return Err(moved_on(run));
        }
        let accepted = decision::accept(given, &held.asked.questions)
            .map_err(|refused| Refused::Invalid(not_accepted(&refused)))?;
        let _busy = self.answering.take(run).ok_or_else(|| answered(run))?;
        let poster = self.poster(&held);
        if let Some(why) = self.cannot_post(&poster) {
            return self.shown(&held, run, None, Some(why));
        }
        self.holding(&held, run)?;
        let record = held.answers.answer(run, accepted).map_err(|error| {
            if matches!(error, RunAnswerError::Answered { .. }) {
                answered(run)
            } else {
                self.failed(&error)
            }
        })?;
        self.go_on(&held, run, record, poster)
    }

    pub fn retry(&self, run: &RunId) -> Result<OpenDecision, Refused> {
        let held = self.held(run)?;
        let _busy = self.answering.take(run).ok_or_else(|| {
            Refused::Conflict(format!(
                "the answer to run {run} is already being sent, so nothing more was done"
            ))
        })?;
        let Some(record) = self.given(&held, run)? else {
            return Err(Refused::Conflict(format!(
                "run {run} has no stored answer to go on from"
            )));
        };
        if record.resumed {
            return self.recorded(&held, run, Ok(record), None);
        }
        if record.posted.is_some() {
            return self.finish(&held, run);
        }
        let poster = self.poster(&held);
        self.go_on(&held, run, record, poster)
    }

    fn go_on(
        &self,
        held: &Held,
        run: &RunId,
        record: RunAnswerRecord,
        poster: Poster,
    ) -> Result<OpenDecision, Refused> {
        let cannot_post = self.cannot_post(&poster);
        let posted = if held.open {
            poster
                .map_err(|not| NotDone::from(not.why()))
                .and_then(|poster| self.post(held, run, &record, &*poster))
        } else {
            Err(NotDone::from(format!(
                "run {run} went on without this answer, so nothing was posted"
            )))
        };
        match posted {
            Ok(url) => held
                .answers
                .posted(run, &url)
                .map_err(|error| self.failed(&error))?,
            Err(why) => {
                let failed = held.answers.failed(run, why.failure(AnswerPart::Post));
                return self.recorded(held, run, failed, cannot_post);
            }
        };
        self.finish(held, run)
    }

    fn finish(&self, held: &Held, run: &RunId) -> Result<OpenDecision, Refused> {
        let done = match self.resume(held, run) {
            Ok(()) => held.answers.resumed(run),
            Err(why) => held.answers.failed(run, why.failure(AnswerPart::Resume)),
        };
        self.recorded(held, run, done, None)
    }

    fn recorded(
        &self,
        held: &Held,
        run: &RunId,
        written: Result<RunAnswerRecord, RunAnswerError>,
        cannot_post: Option<String>,
    ) -> Result<OpenDecision, Refused> {
        let written = written.map_err(|error| self.failed(&error))?;
        let mut shown = self.shown(held, run, Some(written), cannot_post)?;
        if let Some(given) = &mut shown.given {
            given.working = false;
        }
        Ok(shown)
    }

    fn post(
        &self,
        held: &Held,
        run: &RunId,
        record: &RunAnswerRecord,
        poster: &dyn DirectorPoster,
    ) -> Result<String, NotDone> {
        let (repo, asked) = (run.repo(), &held.asked);
        held.guard.check().map_err(|lost| lost.reason)?;
        let earlier: Vec<_> = poster
            .pr_comments(repo, asked.pr)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|comment| {
                comment.author.as_deref().is_some_and(|author| {
                    author.eq_ignore_ascii_case(poster.login()) || tried_under(record, author)
                }) && decision::is_answered_comment(run, &comment.body)
            })
            .collect();
        let at = |id: u64| format!("{}#issuecomment-{id}", asked.url);
        let lines = poster
            .as_posted(&decision::answered_lines(&record.answers))
            .map_err(|error| error.to_string())?;
        if let Some(same) = earlier
            .iter()
            .find(|comment| decision::is_answered_with(&comment.body, &lines))
        {
            return Ok(at(same.id));
        }
        if let Some(other) = earlier.first() {
            return Err(NotDone::from(format!(
                "a comment by {} already answers this run with other words, so nothing was \
                 posted: delete {} and press Retry",
                other.author.as_deref().unwrap_or(poster.login()),
                at(other.id)
            )));
        }
        held.answers
            .posting(run, poster.login())
            .map_err(|error| error.to_string())?;
        held.guard.check().map_err(|lost| lost.reason)?;
        poster
            .post_pr_comment(
                repo,
                asked.pr,
                &decision::answered_comment(run, &record.answers),
            )
            .map_err(|error| NotDone::of_write(&error))
    }

    fn resume(&self, held: &Held, run: &RunId) -> Result<(), NotDone> {
        if !held.open {
            return Ok(());
        }
        let (repo, issue) = (run.repo(), run.issue());
        let Some(approved_at) = &held.seen.approved_at else {
            return Err(NotDone::from(format!(
                "no approval of the text of issue {issue:#} is recorded: review the issue text, \
                 then apply factory:ready on GitHub"
            )));
        };
        held.guard.check().map_err(|lost| lost.reason)?;
        match held
            .tracker
            .retry_stuck(repo, issue, approved_at)
            .map_err(|error| NotDone::of_write(&error))?
        {
            Retried::Ready => Ok(()),
            Retried::NotStuck if going(&*held.tracker, repo, issue)? => Ok(()),
            Retried::NotStuck => Err(NotDone::from(format!(
                "issue {issue:#} no longer carries factory:stuck: apply factory:ready on GitHub"
            ))),
            Retried::TextNotApproved => Err(NotDone::from(format!(
                "the text of issue {issue:#} is not as an instructor approved it, or that cannot \
                 be told: review the issue text, then apply factory:ready on GitHub"
            ))),
            Retried::NoInstructors(why) => Err(NotDone::from(format!(
                "{why}, so the text of issue {issue:#} cannot be checked against its approval"
            ))),
        }
    }

    fn poster(&self, held: &Held) -> Poster {
        let watched = &held.watched;
        if let Some(why) = self.behind().map_err(NotPosting::Later)? {
            return Err(NotPosting::Cannot(why));
        }
        if let Some(why) = refusal(&watched.director, &watched.logins, &[]) {
            return Err(NotPosting::Cannot(why));
        }
        let config = match config::read_default(&*held.tracker, &watched.repo) {
            Ok(Ok(config)) => config,
            Ok(Err(why)) => return Err(NotPosting::Cannot(why)),
            Err(error) => {
                return Err(NotPosting::Later(format!(
                    "the factory config of {} could not be read: {error}",
                    watched.repo
                )));
            }
        };
        if let Some(why) = refusal(&watched.director, &watched.logins, &config.instructors) {
            return Err(NotPosting::Cannot(why));
        }
        if watched.director.is_empty()
            && !self
                .settles_read(watched, config.review_that_asks())
                .map_err(NotPosting::Later)?
        {
            return Err(NotPosting::Cannot(NO_SETTLES_READER.into()));
        }
        held.tracker.ruling_poster().map_err(|none| match none {
            NoPoster::Never(why) | NoPoster::Missing(why) => NotPosting::Cannot(why),
            NoPoster::Later(error) => NotPosting::Later(error.to_string()),
        })
    }

    fn cannot_post(&self, poster: &Poster) -> Option<String> {
        match poster {
            Err(NotPosting::Cannot(why)) => Some((self.hide)(why)),
            Ok(_) | Err(NotPosting::Later(_)) => None,
        }
    }

    fn settles_read(&self, watched: &Watched, review: config::Review) -> Result<bool, String> {
        let store = lock(&self.store);
        let settings = store.settings().map_err(|error| error.to_string())?;
        let view = StoreView::read_placing(
            &store,
            self.me,
            self.online.clone(),
            self.leases.unreachable(),
        )
        .map_err(|error| error.to_string())?;
        let who = placing::For::project(&watched.login, &settings, watched.project);
        let reader =
            placing::settles_reader(&view, &settings, who, placing::Need::of_review(review));
        Ok(reader != placing::Reach::None)
    }

    fn behind(&self) -> Result<Option<String>, String> {
        let store = lock(&self.store);
        let behind = store
            .fleet_behind(self.me, RUN_ANSWER_SINCE)
            .map_err(|error| error.to_string())?;
        let Some((machine, speaks)) = behind else {
            return Ok(None);
        };
        let name = store
            .settings()
            .map_err(|error| error.to_string())?
            .machine_name(machine);
        Ok(Some(match speaks {
            Some(speaks) => format!(
                "machine {name} speaks protocol {speaks}, below {RUN_ANSWER_SINCE}, so an answer \
                 given here could be lost: update that machine"
            ),
            None => format!(
                "the protocol of machine {name} is not known, so an answer given here could be \
                 lost"
            ),
        }))
    }

    fn held(&self, run: &RunId) -> Result<Held, Refused> {
        let repo = run.repo();
        let settings = lock(&self.store)
            .settings()
            .map_err(|error| self.failed(&error))?;
        let (watched, (guard, generation)) =
            acting_on(&settings, &self.leases, repo).map_err(Refused::Conflict)?;
        let ledger = Ledger::new(self.store.clone(), self.me, generation, self.hide.clone());
        let events = ledger.read(run).map_err(|error| self.failed(&error))?;
        let (Some(Told::Asked(asked)), Some(told)) =
            (question::last(&events), decision_now(&events))
        else {
            return Err(moved_on(run));
        };
        let seen = read_progress(&events);
        let next = ledger
            .next_attempt(repo, run.issue())
            .map_err(|error| self.failed(&error))?;
        let open = question::waits(&events, &seen) && next == run.attempt() + 1;
        let Some(tracker) = (self.answering.reach)(&watched, self.hide.clone()) else {
            return Err(Refused::Unavailable(no_login(repo)));
        };
        Ok(Held {
            watched,
            guard,
            tracker,
            answers: ledger.run_answers(),
            asked,
            decided: told.decided,
            seen,
            open,
        })
    }

    fn given(&self, held: &Held, run: &RunId) -> Result<Option<RunAnswerRecord>, Refused> {
        held.answers.read(run).map_err(|error| self.failed(&error))
    }

    fn holding(&self, held: &Held, run: &RunId) -> Result<(), Refused> {
        held.guard.check().map(|_| ()).map_err(|lost| {
            Refused::Conflict((self.hide)(&format!(
                "the lease was lost before the answer to run {run} was stored, so nothing was \
                 changed: {}",
                lost.reason
            )))
        })
    }

    fn failed(&self, error: &dyn std::fmt::Display) -> Refused {
        Refused::Failed((self.hide)(&error.to_string()))
    }

    fn shown(
        &self,
        held: &Held,
        run: &RunId,
        given: Option<RunAnswerRecord>,
        cannot_post: Option<String>,
    ) -> Result<OpenDecision, Refused> {
        let asked = &held.asked;
        let number = |number: u64| {
            u32::try_from(number).map_err(|_| Refused::Failed(format!("{number} is no GitHub id")))
        };
        let posted = given.as_ref().is_some_and(|given| given.posted.is_some());
        let working = self.answering.busy().contains(run);
        Ok(OpenDecision {
            issue: run.issue(),
            issue_url: issue_url(run.repo(), run.issue()),
            pr: number(asked.pr)?,
            pr_url: asked.url.clone(),
            questions: asked
                .questions
                .iter()
                .map(|question| open_question(asked, question))
                .collect(),
            decided: held.decided.clone(),
            report: filled(&asked.report),
            cannot_post,
            given: given.map(|given| GivenDecision {
                failed: given.failed.or_else(|| {
                    (!given.resumed && !working).then(|| AnswerFailure {
                        part: if posted {
                            AnswerPart::Resume
                        } else {
                            AnswerPart::Post
                        },
                        reason: CUT_OFF.to_owned(),
                        unanswered: false,
                    })
                }),
                lines: given.answers.iter().map(decision::line_of).collect(),
                answers: given.answers,
                posted: given.posted,
                resumed: given.resumed,
                working,
            }),
        })
    }
}

fn going(tracker: &dyn IssueHost, repo: &str, issue: IssueKey) -> Result<bool, String> {
    let labels = tracker
        .issue_labels(repo, &[issue])
        .map_err(|error| error.to_string())?;
    Ok(labels.get(&issue).is_some_and(|issue| {
        [State::Ready, State::Triage, State::Building, State::PrOpen]
            .iter()
            .any(|state| issue.labels.iter().any(|label| label == state.label()))
    }))
}

fn open_question(asked: &Asked, question: &decision::Question) -> OpenQuestion {
    let about = asked.about.iter().find(|about| about.id == question.id);
    let of = |field: fn(&decision::About) -> &str| about.and_then(|about| filled(field(about)));
    OpenQuestion {
        id: question.id.clone(),
        question: question.text.clone(),
        site: of(|about| &about.site),
        title: of(|about| &about.title),
        reasoning: about.and_then(|about| {
            filled(
                &[about.reasoning.as_str(), about.council.as_str()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            )
        }),
        objection: of(|about| &about.objection),
        choices: question
            .choices
            .iter()
            .map(|choice| OpenChoice {
                kind: match choice.kind {
                    ChoiceKind::Settle => AnswerKind::Settle,
                    ChoiceKind::Fix => AnswerKind::Fix,
                },
                text: choice.text.clone(),
                needs_text: decision::needs_text(choice),
            })
            .collect(),
        lines: decision::lines_to_paste(question),
    }
}

fn filled(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn answered(run: &RunId) -> Refused {
    Refused::Conflict(format!(
        "the question of run {run} is already answered, so nothing more was posted"
    ))
}

fn moved_on(run: &RunId) -> Refused {
    Refused::Conflict(format!(
        "run {run} no longer waits for an answer, so nothing was posted"
    ))
}

fn not_accepted(refused: &decision::Refused) -> String {
    match refused {
        decision::Refused::NotAsked(id) => {
            format!("{id} is not one open question of this run, answered once")
        }
        decision::Refused::Missing(ids) => {
            format!("answer every open question: {} has none", ids.join(", "))
        }
        decision::Refused::NoText(id) => format!("give the answer to {id} a text"),
        decision::Refused::TooLong(id) => format!(
            "the answer to {id} is longer than {} characters",
            decision::ANSWER_LIMIT
        ),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod the_project_connection {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, MachineHeld, ProjectFactory};
    use foundry_proto::ids::ProjectId;
    use foundry_proto::record::{AnyRecord, MachineSample, Record};
    use foundry_proto::settings::{Project, SharedSettings};
    use tempfile::TempDir;

    use super::*;
    use crate::factory::Leased;
    use crate::factory::decision::{Choice, Question, SEND_BACK};
    use crate::factory::github::fake::{DirectorCall, FakeGitHub, FakeIssue, approval_history};
    use crate::factory::github::{Hiding, Poster as Credential};
    use crate::factory::lease::LeaseState;
    use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome};
    use crate::factory::ledger::steps::Step;
    use crate::factory::ledger::testing::{open_store, shown};
    use crate::factory::pass::IssuesRead;
    use crate::factory::runs::{Stop, StuckCode, StuckStop, recorded_reason};
    use crate::factory::testing::Fixed;
    use crate::factory::worker::AlwaysHeld;

    const REPO: &str = "rawphp/softfac";
    const LOGIN: &str = "softfac-bot";
    const INSTRUCTOR: &str = "octocat";
    const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const APPROVED: &str = "2026-12-01T00:00:00Z";
    const ISSUE: u64 = 8;
    const PR: u64 = 12;

    struct Board {
        _dir: TempDir,
        hub: Arc<FakeGitHub>,
        desk: Desk,
        run: RunId,
    }

    fn asked() -> Asked {
        Asked {
            k: 1,
            head: HEAD.into(),
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
            questions: vec![
                Question {
                    id: "F1".into(),
                    text: "Should the draft be kept for good?".into(),
                    choices: vec![Choice {
                        kind: ChoiceKind::Settle,
                        text: "Keep the change as it is.".into(),
                    }],
                },
                Question {
                    id: "F2".into(),
                    text: "Is the slow path worth a test?".into(),
                    choices: vec![Choice {
                        kind: ChoiceKind::Fix,
                        text: SEND_BACK.into(),
                    }],
                },
            ],
            decided: Vec::new(),
            about: Vec::new(),
            report: "I dispute F1 and F2.".into(),
        }
    }

    fn settings(project: ProjectId, director: &str) -> SharedSettings {
        let mut settings = SharedSettings {
            seq: 1,
            projects: vec![Project {
                id: project,
                name: "softfac".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            }],
            ..SharedSettings::default()
        };
        settings.project_factory.insert(
            project,
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                director: director.into(),
                ..ProjectFactory::default()
            },
        );
        settings
    }

    fn hub() -> Arc<FakeGitHub> {
        let hub = Arc::new(FakeGitHub::new(LOGIN, shown()));
        hub.set_director(Some(LOGIN));
        hub.set_default_branch(REPO, "main");
        hub.set_tip(REPO, "main", HEAD);
        hub.put_file(
            REPO,
            ".dw/config.yml",
            HEAD,
            &format!(
                "factory:\n  instructors: [{INSTRUCTOR}]\n  base: main\n  provision: []\n  \
                 gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  \
                 autonomy: pr\n"
            ),
        );
        hub.put_issue(
            REPO,
            ISSUE,
            FakeIssue {
                title: "Keep the draft".into(),
                body: "The brief.".into(),
                labels: vec!["factory:stuck".into()],
                history: approval_history(APPROVED, INSTRUCTOR, &[]),
                ..FakeIssue::default()
            },
        );
        hub
    }

    fn unsure(ledger: &Ledger, run: &RunId) {
        let cause = Cause::new(CauseStep::Gate, "test");
        let stop = Stop::new("the Arbiter is unsure");
        let step = |step: Step| Event::StepChanged {
            step: step.to_string(),
        };
        for event in [
            Event::Claimed {
                machine: "machine-0".into(),
                github_user: LOGIN.into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            Event::StateChanged {
                from: State::Triage,
                to: State::Building,
            },
            step(Step::Approved {
                at: APPROVED.into(),
            }),
            Event::PrOpened {
                pr: PR,
                url: asked().url,
            },
            step(Step::DirectorAsked {
                asked: serde_json::to_string(&asked()).unwrap(),
            }),
            step(Step::StuckStop {
                decision: serde_json::to_string(&StuckStop {
                    code: StuckCode::ArbiterUnsure,
                    stop: stop.clone(),
                })
                .unwrap(),
            }),
            Event::Stuck {
                reason: recorded_reason(&stop),
                branch: None,
                commits_ahead: None,
            },
        ] {
            ledger.write(run, &event, &cause).unwrap();
        }
        ledger
            .finish(run, Outcome::Stuck, None, None, &cause, None)
            .unwrap();
    }

    fn reach(hub: Arc<FakeGitHub>) -> Reach {
        Arc::new(move |_, hide| {
            let posting = hub.clone();
            Some(Arc::new(
                Hiding::new(hub.clone(), hide)
                    .with_arbiter_poster(Arc::new(|| {
                        Ok(Credential {
                            login: LOGIN.into(),
                            token: "the-project-token".into(),
                        })
                    }))
                    .with_ruling_poster(Arc::new(move |_| posting.director_poster().unwrap())),
            ))
        })
    }

    fn reviews(store: &Mutex<Store>, me: MachineId) {
        let mut store = store.lock().unwrap();
        let sample = AnyRecord::MachineSample(Record {
            owner: me,
            version: 1,
            deleted: false,
            body: MachineSample::fixture(),
        });
        store.apply(&sample, me).unwrap();
        let held = FactoryRecord {
            owner: me,
            version: 1,
            body: FactoryBody::Held(MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                review: true,
                sandbox: Some(true),
                ..Default::default()
            }),
        };
        store.apply_factory(&held, me).unwrap();
    }

    fn waiting(director: &str) -> Board {
        waiting_on(director, true)
    }

    fn waiting_on(director: &str, reviewed: bool) -> Board {
        let (dir, store) = open_store();
        let (me, project) = (MachineId::random(), ProjectId::random());
        if reviewed {
            reviews(&store, me);
        }
        store
            .lock()
            .unwrap()
            .apply_settings(settings(project, director))
            .unwrap();
        let run = RunId::new(REPO, ISSUE, 1).unwrap();
        unsure(&Ledger::new(store.clone(), me, 3, shown()), &run);
        let leases = Arc::new(Leases::default());
        let held = LeaseState::Held { generation: 3 };
        leases.put(
            project,
            Leased {
                repo: REPO.into(),
                lease: Arc::new(Fixed {
                    state: held.clone(),
                    guard: Arc::new(AlwaysHeld(3)),
                }),
                state: Arc::new(Mutex::new(Some(held))),
                issues: IssuesRead::default(),
            },
        );
        let hub = hub();
        Board {
            _dir: dir,
            desk: Desk {
                me,
                store,
                online: BTreeSet::from([me]),
                leases,
                hide: shown(),
                answering: Arc::new(Answering::new(reach(hub.clone()))),
            },
            hub,
            run,
        }
    }

    fn answers() -> Vec<GivenAnswer> {
        vec![
            GivenAnswer {
                id: "F1".into(),
                kind: AnswerKind::Settle,
                text: "Keep the change as it is.".into(),
            },
            GivenAnswer {
                id: "F2".into(),
                kind: AnswerKind::Fix,
                text: "Add the slow test.".into(),
            },
        ]
    }

    #[test]
    fn an_answer_is_refused_and_posts_nothing_without_the_lease_or_with_the_factory_off() {
        let mut board = waiting("");
        let held = std::mem::take(&mut board.desk.leases);
        assert_eq!(
            board.desk.answer(&board.run, &answers()).unwrap_err(),
            Refused::Conflict(format!(
                "this machine does not hold the lease of {REPO}, so nothing was changed; try again"
            ))
        );
        board.desk.leases = held;
        {
            let mut store = board.desk.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            for factory in settings.project_factory.values_mut() {
                factory.on = false;
            }
            assert!(store.apply_settings(settings).unwrap());
        }
        assert_eq!(
            board.desk.answer(&board.run, &answers()).unwrap_err(),
            Refused::Conflict(format!(
                "no project whose factory is on works {REPO}, so nothing was changed"
            ))
        );
        assert!(board.hub.director_calls().is_empty());
    }

    #[test]
    fn with_no_login_an_answer_is_unavailable_but_a_run_that_moved_on_still_says_so() {
        let mut board = waiting("");
        board.desk.answering = Arc::new(Answering::new(Arc::new(|_, _| None)));
        assert_eq!(
            board.desk.answer(&board.run, &answers()).unwrap_err(),
            Refused::Unavailable(format!(
                "this machine holds no GitHub login of {REPO}, so nothing was changed"
            ))
        );
        let answered = question::Answered {
            run: board.run.clone(),
            asked: asked(),
            answers: Vec::new(),
        };
        let resumed = RunId::new(REPO, ISSUE, 2).unwrap();
        let ledger = Ledger::new(board.desk.store.clone(), board.desk.me, 3, shown());
        for event in [
            Event::Claimed {
                machine: "machine-0".into(),
                github_user: LOGIN.into(),
            },
            Event::StepChanged {
                step: Step::DirectorAnswered {
                    answered: serde_json::to_string(&answered).unwrap(),
                }
                .to_string(),
            },
        ] {
            let cause = Cause::new(CauseStep::Gate, "test");
            ledger.write(&resumed, &event, &cause).unwrap();
        }
        assert_eq!(
            board.desk.answer(&resumed, &answers()).unwrap_err(),
            Refused::Conflict(format!(
                "run {resumed} no longer waits for an answer, so nothing was posted"
            ))
        );
        assert!(board.hub.director_calls().is_empty());
    }

    #[test]
    fn a_board_answer_is_posted_by_it_when_no_director_is_named() {
        let board = waiting("");
        assert_eq!(board.desk.show(&board.run).unwrap().cannot_post, None);
        let shown = board.desk.answer(&board.run, &answers()).unwrap();
        assert_eq!(shown.cannot_post, None);
        let given = shown.given.expect("the answer is stored");
        assert_eq!((given.failed, given.resumed), (None, true));
        let calls = board.hub.director_calls();
        let [
            DirectorCall::Post {
                login,
                repo,
                issue,
                text,
            },
        ] = &calls[..]
        else {
            panic!("expected one posted answer, got {calls:?}");
        };
        assert_eq!(
            (login.as_str(), repo.as_str(), *issue),
            (LOGIN, REPO, PR.into())
        );
        assert!(
            text.contains("settle F1: Keep the change as it is."),
            "{text}"
        );
        assert!(text.contains("fix F2: Add the slow test."), "{text}");
        assert_eq!(board.hub.labels(REPO, ISSUE), ["factory:ready"]);
    }

    #[test]
    fn a_board_answer_is_not_posted_when_no_machine_would_hand_it_to_the_next_review() {
        let board = waiting_on("", false);
        let shown = board.desk.answer(&board.run, &answers()).unwrap();
        let why = shown.cannot_post.expect("the answer was let through");
        assert!(why.contains("REVIEW_SETTLES_SINCE"), "{why}");
        assert_eq!(shown.given, None);
        assert!(board.hub.director_calls().is_empty());
        assert_eq!(board.hub.labels(REPO, ISSUE), ["factory:stuck"]);
    }

    fn reader_offline(board: &mut Board, seconds: u64) {
        let me = board.desk.me;
        let mut store = board.desk.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines = vec![crate::factory::runs::testing::named_machine(me, "mac")];
        store.apply_settings(settings).unwrap();
        drop(store);
        board.desk.online = BTreeSet::new();
        board
            .desk
            .leases
            .found_unreachable([(me, std::time::Duration::from_secs(seconds))].into());
    }

    #[test]
    fn a_board_answer_is_not_posted_once_the_only_reader_is_gone() {
        let mut board = waiting_on("", true);
        reader_offline(&mut board, 300);
        let shown = board.desk.answer(&board.run, &answers()).unwrap();
        let why = shown.cannot_post.expect("the answer was let through");
        assert!(why.contains("REVIEW_SETTLES_SINCE"), "{why}");
        assert!(board.hub.director_calls().is_empty());
    }

    #[test]
    fn a_board_answer_is_posted_while_the_only_reader_is_just_away() {
        let mut board = waiting_on("", true);
        reader_offline(&mut board, 299);
        let shown = board.desk.answer(&board.run, &answers()).unwrap();
        assert_eq!(shown.cannot_post, None);
        assert_eq!(board.hub.director_calls().len(), 1);
    }

    #[test]
    fn a_board_answer_reads_the_placing_without_the_fleets_sessions() {
        use crate::store::Op;
        let board = waiting_on("", true);
        board.desk.store.lock().unwrap().fail(Op::Since, 1);
        let shown = board.desk.answer(&board.run, &answers()).unwrap();
        assert_eq!(shown.cannot_post, None);
        assert_eq!(board.desk.store.lock().unwrap().failing(Op::Since), 1);
    }

    #[test]
    fn a_named_login_that_may_not_direct_still_posts_no_board_answer() {
        for (director, refused) in [
            ("softfac-app[bot]", "[bot]"),
            (LOGIN, "one of the project's GitHub logins"),
            (INSTRUCTOR, "an instructor in"),
        ] {
            let board = waiting(director);
            let shown = board.desk.answer(&board.run, &answers()).unwrap();
            let why = shown
                .cannot_post
                .unwrap_or_else(|| panic!("{director} was let through"));
            assert!(why.contains(refused), "{director}: {why}");
            assert_eq!(shown.given, None, "{director}");
            assert!(board.hub.director_calls().is_empty(), "{director}");
            assert_eq!(board.hub.labels(REPO, ISSUE), ["factory:stuck"]);
        }
    }
}
