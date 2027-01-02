use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::director_thread::{
    CouncilAsked, CouncilVote, DirectorAct, DirectorAction, DirectorActionState, DirectorIssue,
    DirectorReply,
};
use foundry_proto::factory::{DirectorQuestion, FactorySettings, Provider};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{CouncilSeat, NeedsInfoMode, SharedSettings};

use super::acts::{self, PAUSED, Results};
use super::body::numbered;
use super::conversation::{Issues, Part};
use super::question::{
    self, BRIEF_BYTES, QuestionAsk, QuestionMember, QuestionRead, QuestionStart,
};
use super::sessions::{QuestionPlace, ThreadSessions};
use super::sight::{Eyes, capped, run_name};
use super::{DirectorThreadError, message, replies_in_order};
use crate::factory::director_records::keep_question;
use crate::factory::ledger::{Hide, WallClock, format_ts, parse_ts};
use crate::factory::text::{data_block, layout, sha256, unverified_block};
use crate::factory::worker::WorkerError;
use crate::lock::lock;
use crate::store::Store;
use crate::store::factory::StoredDirector;

pub const WAIT_WITHIN: Duration = Duration::from_secs(60 * 60);
pub const ANSWER_WITHIN: Duration = Duration::from_secs(50 * 60);
pub const SETUP_WITHIN: Duration = Duration::from_secs(10 * 60);
pub const ASK_AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);

pub const SPLIT: &str = "The council did not agree.";
pub const TO_A_PERSON: &str = "The council leaves it to a person.";
const LOST: &str = "its machine no longer has the question";
const NEWER_ANSWER: &str = "its machine gave an answer this build does not know";
const TOO_LONG: &str = "its members did not answer in time";
const NO_PROJECT: &str = "no project of this fleet holds the issues or runs it names";

#[derive(Clone)]
enum Home {
    Thread(Box<DirectorAction>),
    Draft(Box<StoredDirector>, Box<DirectorQuestion>),
}

enum Ended {
    Decided,
    Undecided(String),
}

#[derive(Clone)]
struct Open {
    key: String,
    act: DirectorAct,
    asked: CouncilAsked,
    home: Home,
}

impl Open {
    fn of_thread(action: DirectorAction) -> Self {
        Self {
            key: message::key(&action.reply, action.index),
            act: action.act.clone(),
            asked: action.council.clone().unwrap_or_default(),
            home: Home::Thread(Box::new(action)),
        }
    }

    fn of_draft(held: StoredDirector) -> Option<Self> {
        let record = &held.record;
        let question = record.council.clone()?;
        Some(Self {
            key: draft_key(&record.run.to_string()),
            act: DirectorAct::Council {
                question: question.question.clone(),
                choices: question.choices.clone(),
                leaning: question.leaning,
                why: question.why.clone(),
                issues: vec![DirectorIssue {
                    repo: record.run.repo().to_owned(),
                    issue: record.run.issue(),
                }],
                runs: vec![record.run.clone()],
            },
            asked: question.asked.clone(),
            home: Home::Draft(Box::new(held), Box::new(question)),
        })
    }

    fn rests(&self, settings: &SharedSettings) -> bool {
        matches!(self.home, Home::Draft(..))
            && about(settings, &self.act).is_none_or(|project| {
                let director = settings.director_of(project);
                director.paused || director.needs_info == NeedsInfoMode::Off
            })
    }
}

fn draft_key(run: &str) -> String {
    format!("draft-{}", sha256(run))
}

pub(super) struct Asking {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    wall: WallClock,
    eyes: Eyes,
    issues: Issues,
    open: Vec<Open>,
    read: Option<(u64, i64)>,
    running: Option<(String, MachineId)>,
    holds: bool,
    waits: String,
}

impl Part for Asking {
    fn tick(&mut self, threads: &dyn ThreadSessions) {
        if let Err(error) = self.turn(threads) {
            self.read = None;
            tracing::warn!("the Director's question to the council waits: {error}");
        }
    }

    fn stop(&mut self, threads: &dyn ThreadSessions) {
        self.read = None;
        self.open.clear();
        self.running = None;
        self.release(threads);
    }
}

impl Asking {
    pub(super) fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        hide: Hide,
        wall: WallClock,
        issues: Issues,
        eyes: Eyes,
    ) -> Self {
        Self {
            me,
            store,
            hide,
            wall,
            eyes,
            issues,
            open: Vec::new(),
            read: None,
            running: None,
            holds: false,
            waits: String::new(),
        }
    }

    pub(super) fn turn(&mut self, threads: &dyn ThreadSessions) -> Result<(), DirectorThreadError> {
        let revision = self.lock().thread_revision()?;
        if self.read.take() != Some(revision) {
            self.open = self.read_open()?;
        }
        self.stop_what_closed(threads);
        if self.open.is_empty() {
            self.read = Some(revision);
            self.release(threads);
            return Ok(());
        }
        let settings = self.lock().settings()?;
        for open in self.open.clone() {
            if open.rests(&settings) {
                self.rest(threads, open)?;
            } else if settings.director.paused {
                self.stop_council(threads, &open);
                self.end(threads, open, Ended::Undecided(PAUSED.to_owned()))?;
            }
        }
        if settings.director.paused {
            self.open.retain(|open| open.rests(&settings));
        }
        let first = self.open.iter().find(|open| !open.rests(&settings));
        match first.cloned() {
            Some(first) => self.ask(threads, &settings, first)?,
            None => self.release(threads),
        }
        if !self.open.is_empty() && self.lock().thread_revision()? == revision {
            self.read = Some(revision);
        }
        Ok(())
    }

    fn stop_what_closed(&mut self, threads: &dyn ThreadSessions) {
        let Some((key, machine)) = &self.running else {
            return;
        };
        if self.open.iter().any(|open| open.key == *key) {
            return;
        }
        stop_question(threads, *machine, key);
        self.running = None;
        self.release(threads);
    }

    fn rest(
        &mut self,
        threads: &dyn ThreadSessions,
        mut open: Open,
    ) -> Result<(), DirectorThreadError> {
        if open.asked == CouncilAsked::default() {
            return Ok(());
        }
        self.stop_council(threads, &open);
        if open.asked.machine.is_some() {
            self.running = None;
            self.release(threads);
        }
        open.asked = CouncilAsked::default();
        self.keep(threads, &mut open)?;
        Ok(())
    }

    fn read_open(&self) -> Result<Vec<Open>, DirectorThreadError> {
        let (thread, actions, settings, drafts) = {
            let store = self.lock();
            (
                store.director_thread()?,
                store.director_actions()?,
                store.settings()?,
                store.director_questions(self.me)?,
            )
        };
        let results = Results::of(actions).among(&thread);
        let replies = replies_in_order(thread);
        let mut open = Vec::new();
        for reply in &replies {
            let rest_ended = (0..).zip(&reply.actions).all(|(index, act)| {
                matches!(
                    act,
                    DirectorAct::Message { .. } | DirectorAct::Council { .. }
                ) || results.state(reply, index).ended()
            });
            if !rest_ended {
                continue;
            }
            for (index, act) in (0..).zip(&reply.actions) {
                if !matches!(act, DirectorAct::Council { .. })
                    || results.state(reply, index).ended()
                {
                    continue;
                }
                match results.held(reply, index) {
                    Some(held) => open.push(held.clone()),
                    None => open.extend(self.begin(&settings, reply, index, act, &results)?),
                }
            }
        }
        let mut open: Vec<_> = open
            .into_iter()
            .map(Open::of_thread)
            .chain(drafts.into_iter().filter_map(Open::of_draft))
            .collect();
        open.sort_by_key(|open| (open.asked.machine.is_none(), open.asked.turn_at.is_none()));
        Ok(open)
    }

    fn begin(
        &self,
        settings: &SharedSettings,
        reply: &DirectorReply,
        index: u32,
        act: &DirectorAct,
        results: &Results,
    ) -> Result<Option<DirectorAction>, DirectorThreadError> {
        let refused = acts::refusal(settings, reply, act, results);
        let action = DirectorAction {
            message: reply.message,
            reply: reply.place,
            index,
            at: format_ts((self.wall)()),
            act: act.clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            state: refused.map_or(DirectorActionState::Asked, |reason| {
                acts::refused(&(self.hide)(reason))
            }),
            council: None,
        };
        self.write(action.clone())?;
        Ok(refused.is_none().then_some(action))
    }

    fn ask(
        &mut self,
        threads: &dyn ThreadSessions,
        settings: &SharedSettings,
        mut open: Open,
    ) -> Result<(), DirectorThreadError> {
        let Some(project) = about(settings, &open.act) else {
            return self.could_not(threads, open, NO_PROJECT);
        };
        let now = (self.wall)();
        let since =
            |at: &str| Duration::from_millis(now.saturating_sub(parse_ts(at).unwrap_or(now)));
        let waited = match &open.asked.turn_at {
            Some(at) => since(at),
            None => {
                open.asked.turn_at = Some(format_ts(now));
                if !self.keep(threads, &mut open)? {
                    return Ok(());
                }
                Duration::ZERO
            }
        };
        let ask = QuestionAsk {
            key: open.key.clone(),
        };
        let placed_before = open.asked.machine.is_some();
        let machine = match open.asked.machine {
            Some(machine) => machine,
            None if waited >= WAIT_WITHIN => return self.waited_out(threads, open),
            None if open
                .asked
                .given_at
                .as_deref()
                .is_some_and(|at| since(at) < ASK_AGAIN_AFTER) =>
            {
                return Ok(());
            }
            None => match threads.place_question(project) {
                QuestionPlace::On(machine) => {
                    self.holds = true;
                    open.asked.machine = Some(machine);
                    open.asked.given_at = Some(format_ts(now));
                    if !self.keep(threads, &mut open)? {
                        return Ok(());
                    }
                    machine
                }
                QuestionPlace::Waits(why) => {
                    self.waits = why;
                    return Ok(());
                }
                QuestionPlace::Never(why) => return self.could_not(threads, open, &why),
            },
        };
        if !self.holds {
            threads.hold_question(Some(machine));
            self.holds = true;
        }
        let read = if self
            .running
            .as_ref()
            .is_some_and(|(key, _)| *key == ask.key)
        {
            threads.council_read(machine, &ask)
        } else {
            let start = self.start(threads, settings, project, &ask, &open.act)?;
            threads.ask_council(machine, &start)
        };
        let given = open.asked.given_at.as_deref().map_or(waited, since);
        let late = given >= ANSWER_WITHIN + SETUP_WITHIN;
        let read = match read {
            Ok(read) => read,
            Err(WorkerError::Gone(_)) => QuestionRead::Unknown,
            Err(error) if !placed_before => {
                self.waits = error.to_string();
                self.stop_council(threads, &open);
                return self.wait_again(threads, open);
            }
            Err(_) if !late => return Ok(()),
            Err(_) => QuestionRead::Running,
        };
        match read {
            QuestionRead::Running if late => {
                self.stop_council(threads, &open);
                self.could_not(threads, open, TOO_LONG)
            }
            QuestionRead::Running => {
                self.running = Some((ask.key, machine));
                self.waits.clear();
                Ok(())
            }
            QuestionRead::Waits { reason } => {
                self.waits = reason;
                if waited >= WAIT_WITHIN {
                    return self.waited_out(threads, open);
                }
                self.wait_again(threads, open)
            }
            QuestionRead::Answered { votes } => {
                open.asked.votes = self.shown(votes);
                open.asked.decided = question::decided(&open.asked.votes);
                let ended = if open.asked.decided.is_some() {
                    Ended::Decided
                } else if open.asked.votes.iter().any(|vote| vote.choice.is_none()) {
                    Ended::Undecided(TO_A_PERSON.to_owned())
                } else {
                    Ended::Undecided(SPLIT.to_owned())
                };
                self.end(threads, open, ended)
            }
            QuestionRead::CouldNotRun { reason, votes } => {
                open.asked.votes = self.shown(votes);
                self.could_not(threads, open, &reason)
            }
            QuestionRead::Unknown => self.could_not(threads, open, LOST),
            QuestionRead::Newer => self.could_not(threads, open, NEWER_ANSWER),
        }
    }

    fn waited_out(
        &mut self,
        threads: &dyn ThreadSessions,
        open: Open,
    ) -> Result<(), DirectorThreadError> {
        let mut why = "no machine or account was free within 60 minutes".to_owned();
        if !self.waits.is_empty() {
            why = format!("{why}: {}", self.waits);
        }
        self.could_not(threads, open, &why)
    }

    fn wait_again(
        &mut self,
        threads: &dyn ThreadSessions,
        mut open: Open,
    ) -> Result<(), DirectorThreadError> {
        open.asked.machine = None;
        open.asked.given_back = open.asked.given_back.saturating_add(1);
        self.running = None;
        self.release(threads);
        self.keep(threads, &mut open)?;
        Ok(())
    }

    fn stop_council(&self, threads: &dyn ThreadSessions, open: &Open) {
        if let Some(machine) = open.asked.machine {
            stop_question(threads, machine, &open.key);
        }
    }

    fn could_not(
        &mut self,
        threads: &dyn ThreadSessions,
        open: Open,
        why: &str,
    ) -> Result<(), DirectorThreadError> {
        let why = (self.hide)(why);
        let why = why.trim_end_matches('.');
        let ended = Ended::Undecided(format!("The council could not answer: {why}."));
        self.end(threads, open, ended)
    }

    fn end(
        &mut self,
        threads: &dyn ThreadSessions,
        mut open: Open,
        ended: Ended,
    ) -> Result<(), DirectorThreadError> {
        match (&mut open.home, ended) {
            (Home::Thread(action), Ended::Decided) => action.state = DirectorActionState::Done,
            (Home::Thread(action), Ended::Undecided(why)) => action.state = acts::refused(&why),
            (Home::Draft(..), Ended::Decided) => {}
            (Home::Draft(_, question), Ended::Undecided(why)) => question.reason = Some(why),
        }
        self.keep(threads, &mut open)?;
        self.running = None;
        self.waits.clear();
        self.release(threads);
        Ok(())
    }

    fn keep(
        &mut self,
        threads: &dyn ThreadSessions,
        open: &mut Open,
    ) -> Result<bool, DirectorThreadError> {
        let held = match &mut open.home {
            Home::Thread(action) => {
                action.council = Some(open.asked.clone());
                return self.write((**action).clone()).map(|()| true);
            }
            Home::Draft(held, question) => {
                question.asked = open.asked.clone();
                let mut store = lock(&self.store);
                keep_question(&mut store, self.me, &self.hide, held, (**question).clone())?
                    .map(|now| **held = now)
            }
        };
        if held.is_none() {
            self.stop_council(threads, open);
            self.open.clear();
            self.running = None;
            self.release(threads);
        }
        Ok(held.is_some())
    }

    fn release(&mut self, threads: &dyn ThreadSessions) {
        if std::mem::take(&mut self.holds) {
            threads.hold_question(None);
        }
    }

    fn shown(&self, votes: Vec<CouncilVote>) -> Vec<CouncilVote> {
        votes
            .into_iter()
            .map(|vote| CouncilVote {
                why: (self.hide)(&vote.why),
                ..vote
            })
            .collect()
    }

    fn start(
        &self,
        threads: &dyn ThreadSessions,
        settings: &SharedSettings,
        project: ProjectId,
        ask: &QuestionAsk,
        act: &DirectorAct,
    ) -> Result<QuestionStart, DirectorThreadError> {
        let DirectorAct::Council {
            question,
            choices,
            issues,
            runs,
            ..
        } = act
        else {
            unreachable!("only a council's question is asked")
        };
        let factory = settings.factory.clone().unwrap_or_default();
        let head = format!(
            "## The question\n\n{}\n\n## The choices\n\n{}",
            layout(question),
            numbered(choices)
        );
        let mut rest = Vec::new();
        let named = self.eyes.named_issues(settings, &self.issues, issues);
        if !named.is_empty() {
            rest.push((
                "## The issues it is about",
                data("issues", &named.join("\n")),
            ));
        }
        let learnings = learnings(settings, project);
        if !learnings.is_empty() {
            rest.push((
                "## Learnings",
                Box::new(move |most| capped(&learnings, most)),
            ));
        }
        let said = self.eyes.last_words(threads, runs)?;
        for (run, said) in runs.iter().zip(said) {
            let name = run_name(run);
            rest.push((
                "## A run's last message",
                Box::new(move |most| {
                    format!("{name}\n\n{}", unverified_block(&capped(&said, most)))
                }),
            ));
        }
        Ok(QuestionStart {
            key: ask.key.clone(),
            project,
            members: (1..)
                .zip(&settings.council.members)
                .map(|(number, member)| named_member(number, member, &factory))
                .collect(),
            choices: u32::try_from(choices.len()).unwrap_or(u32::MAX),
            brief: (self.hide)(&fitted(head, rest)),
        })
    }

    fn write(&self, action: DirectorAction) -> Result<(), DirectorThreadError> {
        acts::write(&self.store, self.me, action)
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

fn stop_question(threads: &dyn ThreadSessions, machine: MachineId, key: &str) {
    let ask = QuestionAsk {
        key: key.to_owned(),
    };
    if let Err(error) = threads.council_stop(machine, &ask) {
        tracing::debug!(%machine, %error, "a council's question was not stopped");
    }
}

type Section = (&'static str, Box<dyn Fn(usize) -> String>);

const SECTION_ROOM: usize = 512;

fn data(label: &'static str, text: &str) -> Box<dyn Fn(usize) -> String> {
    let text = text.to_owned();
    Box::new(move |most| data_block(label, &capped(&text, most)))
}

fn fitted(head: String, rest: Vec<Section>) -> String {
    let mut brief = head;
    let mut left = rest.len();
    for (title, text) in rest {
        let free = BRIEF_BYTES.saturating_sub(brief.len()) / left.max(1);
        let text = text(free.saturating_sub(SECTION_ROOM));
        brief.push_str(&format!("\n\n{title}\n\n{text}"));
        left -= 1;
    }
    brief
}

fn learnings(settings: &SharedSettings, project: ProjectId) -> String {
    settings
        .learnings
        .get(&project)
        .into_iter()
        .flatten()
        .map(|(number, learning)| format!("### Learning {number}\n\n{}", layout(&learning.text)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn named_member(number: u32, seat: &CouncilSeat, factory: &FactorySettings) -> QuestionMember {
    let (provider, model, effort) = match seat.resolved_agent() {
        Some((provider, model, effort)) => (
            provider,
            model.to_owned(),
            effort.unwrap_or_default().to_owned(),
        ),
        None => {
            let (model, effort) = seat.model_and_effort(factory);
            (Provider::Claude, model, effort)
        }
    };
    QuestionMember {
        name: format!("Member {number:02}"),
        provider,
        model,
        effort,
        account: seat.account.clone(),
    }
}

fn about(settings: &SharedSettings, act: &DirectorAct) -> Option<ProjectId> {
    let DirectorAct::Council { issues, runs, .. } = act else {
        return None;
    };
    issues
        .iter()
        .map(|issue| issue.repo.as_str())
        .chain(runs.iter().map(|run| run.repo()))
        .find_map(|repo| acts::project_of(settings, repo))
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "asking_tests.rs"]
mod tests;
