use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use foundry_proto::factory::{
    AnswerFailure, AnswerKind, AnswerPart, GivenAnswer, RunAnswerRecord, RunId, RunRulingFinding,
};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::RUN_ANSWER_SINCE;
use serde::Serialize;

use super::activity::decision_now;
use super::directing::refusal;
use super::progress::{Seen, read_progress};
use super::question::{self, Told};
use crate::factory::decision::{self, Asked, ChoiceKind};
use crate::factory::github::write::Retried;
use crate::factory::github::{Commenting, DirectorPoster, NoPoster, Tracker};
use crate::factory::ledger::{Hide, Ledger};
use crate::factory::lifecycle::State;
use crate::factory::run_answers::{RunAnswerError, RunAnswers, tried_under};
use crate::factory::worker::Guard;
use crate::factory::{Leases, Watched, config, issue_url, watched};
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
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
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
    pub issue: u32,
    pub issue_url: String,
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

pub struct Desk {
    pub me: MachineId,
    pub store: Arc<Mutex<Store>>,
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
                .map_err(NotPosting::why)
                .and_then(|poster| self.post(held, run, &record, &*poster))
        } else {
            Err(format!(
                "run {run} went on without this answer, so nothing was posted"
            ))
        };
        match posted {
            Ok(url) => held
                .answers
                .posted(run, &url)
                .map_err(|error| self.failed(&error))?,
            Err(why) => {
                let failed = held.answers.failed(run, AnswerPart::Post, &why);
                return self.recorded(held, run, failed, cannot_post);
            }
        };
        self.finish(held, run)
    }

    fn finish(&self, held: &Held, run: &RunId) -> Result<OpenDecision, Refused> {
        let done = match self.resume(held, run) {
            Ok(()) => held.answers.resumed(run),
            Err(why) => held.answers.failed(run, AnswerPart::Resume, &why),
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
    ) -> Result<String, String> {
        let (repo, asked) = (run.repo(), &held.asked);
        held.guard.check().map_err(|lost| lost.reason)?;
        let earlier: Vec<_> = poster
            .issue_comments(repo, asked.pr)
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
            return Err(format!(
                "a comment of the Director login already answers this run with other words, so \
                 nothing was posted: delete {} and press Retry",
                at(other.id)
            ));
        }
        held.answers
            .posting(run, poster.login())
            .map_err(|error| error.to_string())?;
        held.guard.check().map_err(|lost| lost.reason)?;
        poster
            .post_comment(
                repo,
                asked.pr,
                &decision::answered_comment(run, &record.answers),
            )
            .map_err(|error| error.to_string())
    }

    fn resume(&self, held: &Held, run: &RunId) -> Result<(), String> {
        if !held.open {
            return Ok(());
        }
        let (repo, issue) = (run.repo(), run.issue());
        let Some(approved_at) = &held.seen.approved_at else {
            return Err(format!(
                "no approval of the text of issue #{issue} is recorded: review the issue text, \
                 then apply factory:ready on GitHub"
            ));
        };
        held.guard.check().map_err(|lost| lost.reason)?;
        match held
            .tracker
            .retry_stuck(repo, issue, approved_at)
            .map_err(|error| error.to_string())?
        {
            Retried::Ready => Ok(()),
            Retried::NotStuck if going(&*held.tracker, repo, issue)? => Ok(()),
            Retried::NotStuck => Err(format!(
                "issue #{issue} no longer carries factory:stuck: apply factory:ready on GitHub"
            )),
            Retried::TextNotApproved => Err(format!(
                "the text of issue #{issue} is not as an instructor approved it, or that cannot \
                 be told: review the issue text, then apply factory:ready on GitHub"
            )),
            Retried::NoInstructors(why) => Err(format!(
                "{why}, so the text of issue #{issue} cannot be checked against its approval"
            )),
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
        let instructors = match config::instructors(&*held.tracker, &watched.repo) {
            Ok(Ok(instructors)) => instructors,
            Ok(Err(why)) => return Err(NotPosting::Cannot(why)),
            Err(error) => {
                return Err(NotPosting::Later(format!(
                    "the factory config of {} could not be read: {error}",
                    watched.repo
                )));
            }
        };
        if let Some(why) = refusal(&watched.director, &watched.logins, &instructors) {
            return Err(NotPosting::Cannot(why));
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

    fn behind(&self) -> Result<Option<String>, String> {
        let store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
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
        let settings = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .settings()
            .map_err(|error| self.failed(&error))?;
        let Some(watched) = watched(&settings)
            .into_iter()
            .find(|watched| watched.repo.eq_ignore_ascii_case(repo))
        else {
            return Err(Refused::Conflict(format!(
                "no project whose factory is on works {repo}, so nothing was changed"
            )));
        };
        let Some((guard, generation)) = self
            .leases
            .of_repo(repo)
            .and_then(|(_, leased)| leased.holding())
        else {
            return Err(Refused::Conflict(format!(
                "this machine does not hold the lease of {repo}, so nothing was changed; try again"
            )));
        };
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
            return Err(Refused::Unavailable(format!(
                "this machine holds no GitHub login of {repo}, so nothing was changed"
            )));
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
            issue: number(run.issue())?,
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

fn going(tracker: &dyn Tracker, repo: &str, issue: u64) -> Result<bool, String> {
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
        reasoning: of(|about| &about.reasoning),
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
