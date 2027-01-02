use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::director_thread::{
    CouncilAsked, CouncilVote, DirectorAct, DirectorAction, DirectorActionState, DirectorEvent,
    DirectorMessageId, DirectorReply, in_thread_order,
};
use foundry_proto::factory::{FactoryBody, FactorySettings, Provider, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{CouncilSeat, DisputedFindingMode, SharedSettings};
use uuid::Uuid;

use super::acts::{self, PAUSED, Results};
use super::body::numbered;
use super::conversation::{Issues, Part};
use super::question::{
    self, BRIEF_BYTES, QuestionAsk, QuestionMember, QuestionRead, QuestionStart,
};
use super::sessions::{QuestionPlace, ThreadSessions};
use super::sight::{Eyes, capped, run_name};
use super::{DirectorThreadError, message, replies_in_order};
use crate::factory::ledger::{Hide, WallClock, format_ts, parse_ts};
use crate::factory::runs::ruling;
use crate::factory::text::{data_block, layout, unverified_block};
use crate::factory::worker::WorkerError;
use crate::lock::lock;
use crate::store::Store;

pub const WAIT_WITHIN: Duration = Duration::from_secs(60 * 60);
pub const ANSWER_WITHIN: Duration = Duration::from_secs(50 * 60);
pub const SETUP_WITHIN: Duration = Duration::from_secs(10 * 60);
pub const ASK_AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);

pub const SPLIT: &str = "The council did not agree.";
pub const TO_A_PERSON: &str = "The council leaves it to a person.";
const LOST: &str = "its machine no longer has the question";
const NEWER_ANSWER: &str = "its machine gave an answer this build does not know";
const TOO_LONG: &str = "its members did not answer in time";
pub const TURNED_OFF: &str = "Disputed finding was turned off.";
pub const RUN_MOVED_ON: &str = "The run no longer waits for this ruling.";
const NO_PROJECT: &str = "no project of this fleet holds the issues or runs it names";

pub(super) struct Asking {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    wall: WallClock,
    eyes: Eyes,
    issues: Issues,
    open: Vec<DirectorAction>,
    read: Option<(u64, i64)>,
    running: Option<String>,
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
        let Some(first) = self.open.first().cloned() else {
            self.read = Some(revision);
            self.release(threads);
            return Ok(());
        };
        let settings = self.lock().settings()?;
        if settings.director.paused {
            for action in std::mem::take(&mut self.open) {
                let asked = action.council.clone().unwrap_or_default();
                self.stop_council(threads, &action, &asked);
                self.end(threads, action, asked, acts::refused(PAUSED))?;
            }
            return Ok(());
        }
        let asked = first.council.clone().unwrap_or_default();
        if let Some(why) = self.ruling_ended(&settings, &first)? {
            self.stop_council(threads, &first, &asked);
            return self.end(threads, first, asked, acts::refused(why));
        }
        self.ask(threads, &settings, first, asked)?;
        if self.lock().thread_revision()? == revision {
            self.read = Some(revision);
        }
        Ok(())
    }

    fn ruling_ended(
        &self,
        settings: &SharedSettings,
        action: &DirectorAction,
    ) -> Result<Option<&'static str>, DirectorThreadError> {
        let Some(run) = ruling_run(&action.act) else {
            return Ok(None);
        };
        let Some(project) = about(settings, &action.act) else {
            return Ok(None);
        };
        if settings.director_of(project).disputed_finding != DisputedFindingMode::Rule {
            return Ok(Some(TURNED_OFF));
        }
        let events = self.lock().run_events(run)?;
        Ok((!ruling::waits_on_the_council(&events)).then_some(RUN_MOVED_ON))
    }

    fn read_open(&self) -> Result<Vec<DirectorAction>, DirectorThreadError> {
        let (thread, actions, settings) = {
            let store = self.lock();
            (
                store.director_thread()?,
                store.director_actions()?,
                store.settings()?,
            )
        };
        let results = Results::of(actions).among(&thread);
        let mut open = Vec::new();
        for event in thread.iter().filter_map(asking_event) {
            for (index, act) in (0..).zip(&event.actions) {
                if !matches!(act, DirectorAct::Council { .. }) {
                    continue;
                }
                match results.held_at(&event.place, index) {
                    Some(held) if held.state.ended() => {}
                    Some(held) => open.push(held.clone()),
                    None => open.push(self.begin_for(event, index, act)?),
                }
            }
        }
        let replies = replies_in_order(thread);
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
        open.sort_by(|a, b| in_thread_order(&a.reply, &b.reply).then(a.index.cmp(&b.index)));
        Ok(open)
    }

    fn begin_for(
        &self,
        event: &DirectorEvent,
        index: u32,
        act: &DirectorAct,
    ) -> Result<DirectorAction, DirectorThreadError> {
        let action = DirectorAction {
            message: DirectorMessageId(Uuid::nil()),
            reply: event.place,
            index,
            at: format_ts((self.wall)()),
            act: act.clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            state: DirectorActionState::Asked,
            council: None,
        };
        self.write(action.clone())?;
        Ok(action)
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
        mut action: DirectorAction,
        mut asked: CouncilAsked,
    ) -> Result<(), DirectorThreadError> {
        let Some(project) = about(settings, &action.act) else {
            return self.could_not(threads, action, asked, NO_PROJECT);
        };
        let now = (self.wall)();
        let since =
            |at: &str| Duration::from_millis(now.saturating_sub(parse_ts(at).unwrap_or(now)));
        let waited = match &asked.turn_at {
            Some(at) => since(at),
            None => {
                asked.turn_at = Some(format_ts(now));
                self.keep(&mut action, &asked)?;
                Duration::ZERO
            }
        };
        let ask = QuestionAsk {
            key: message::key(&action.reply, action.index),
        };
        let placed_before = asked.machine.is_some();
        let machine = match asked.machine {
            Some(machine) => machine,
            None if waited >= WAIT_WITHIN => return self.waited_out(threads, action, asked),
            None if asked
                .given_at
                .as_deref()
                .is_some_and(|at| since(at) < ASK_AGAIN_AFTER) =>
            {
                return Ok(());
            }
            None => match threads.place_question(project, action.act.since()) {
                QuestionPlace::On(machine) => {
                    self.holds = true;
                    asked.machine = Some(machine);
                    asked.given_at = Some(format_ts(now));
                    self.keep(&mut action, &asked)?;
                    machine
                }
                QuestionPlace::Waits(why) => {
                    self.waits = why;
                    return Ok(());
                }
                QuestionPlace::Never(why) => return self.could_not(threads, action, asked, &why),
            },
        };
        if !self.holds {
            threads.hold_question(Some(machine));
            self.holds = true;
        }
        let read = if self.running.as_ref() == Some(&ask.key) {
            threads.council_read(machine, &ask)
        } else {
            let start = self.start(threads, settings, project, &ask, &action.act)?;
            threads.ask_council(machine, &start)
        };
        let given = asked.given_at.as_deref().map_or(waited, since);
        let late = given >= ANSWER_WITHIN + SETUP_WITHIN;
        let read = match read {
            Ok(read) => read,
            Err(WorkerError::Gone(_)) => QuestionRead::Unknown,
            Err(error) if !placed_before => {
                self.waits = error.to_string();
                self.stop_council(threads, &action, &asked);
                return self.wait_again(threads, action, asked);
            }
            Err(_) if !late => return Ok(()),
            Err(_) => QuestionRead::Running,
        };
        match read {
            QuestionRead::Running if late => {
                self.stop_council(threads, &action, &asked);
                self.could_not(threads, action, asked, TOO_LONG)
            }
            QuestionRead::Running => {
                self.running = Some(ask.key);
                self.waits.clear();
                Ok(())
            }
            QuestionRead::Waits { reason } => {
                self.waits = reason;
                if waited >= WAIT_WITHIN {
                    return self.waited_out(threads, action, asked);
                }
                self.wait_again(threads, action, asked)
            }
            QuestionRead::Answered { votes } => {
                asked.votes = self.shown(votes);
                asked.decided = question::decided(&asked.votes);
                let state = if asked.decided.is_some() {
                    DirectorActionState::Done
                } else if asked.votes.iter().any(|vote| vote.choice.is_none()) {
                    acts::refused(TO_A_PERSON)
                } else {
                    acts::refused(SPLIT)
                };
                self.end(threads, action, asked, state)
            }
            QuestionRead::CouldNotRun { reason, votes } => {
                asked.votes = self.shown(votes);
                self.could_not(threads, action, asked, &reason)
            }
            QuestionRead::Unknown => self.could_not(threads, action, asked, LOST),
            QuestionRead::Newer => self.could_not(threads, action, asked, NEWER_ANSWER),
        }
    }

    fn waited_out(
        &mut self,
        threads: &dyn ThreadSessions,
        action: DirectorAction,
        asked: CouncilAsked,
    ) -> Result<(), DirectorThreadError> {
        let mut why = "no machine or account was free within 60 minutes".to_owned();
        if !self.waits.is_empty() {
            why = format!("{why}: {}", self.waits);
        }
        self.could_not(threads, action, asked, &why)
    }

    fn wait_again(
        &mut self,
        threads: &dyn ThreadSessions,
        mut action: DirectorAction,
        mut asked: CouncilAsked,
    ) -> Result<(), DirectorThreadError> {
        asked.machine = None;
        asked.given_back = asked.given_back.saturating_add(1);
        self.running = None;
        self.release(threads);
        self.keep(&mut action, &asked)
    }

    fn stop_council(
        &self,
        threads: &dyn ThreadSessions,
        action: &DirectorAction,
        asked: &CouncilAsked,
    ) {
        let Some(machine) = asked.machine else {
            return;
        };
        let ask = QuestionAsk {
            key: message::key(&action.reply, action.index),
        };
        if let Err(error) = threads.council_stop(machine, &ask) {
            tracing::debug!(%machine, %error, "a council's question was not stopped");
        }
    }

    fn could_not(
        &mut self,
        threads: &dyn ThreadSessions,
        action: DirectorAction,
        asked: CouncilAsked,
        why: &str,
    ) -> Result<(), DirectorThreadError> {
        let why = (self.hide)(why);
        let why = why.trim_end_matches('.');
        let state = acts::refused(&format!("The council could not answer: {why}."));
        self.end(threads, action, asked, state)
    }

    fn end(
        &mut self,
        threads: &dyn ThreadSessions,
        mut action: DirectorAction,
        asked: CouncilAsked,
        state: DirectorActionState,
    ) -> Result<(), DirectorThreadError> {
        action.state = state;
        self.keep(&mut action, &asked)?;
        self.running = None;
        self.waits.clear();
        self.release(threads);
        Ok(())
    }

    fn keep(
        &self,
        action: &mut DirectorAction,
        asked: &CouncilAsked,
    ) -> Result<(), DirectorThreadError> {
        action.council = Some(asked.clone());
        self.write(action.clone())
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
            commit,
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
            commit: commit.clone(),
        })
    }

    fn write(&self, action: DirectorAction) -> Result<(), DirectorThreadError> {
        acts::write(&self.store, self.me, action)
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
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

fn asking_event(body: &FactoryBody) -> Option<&DirectorEvent> {
    match body {
        FactoryBody::DirectorEvent(event) if !event.actions.is_empty() => Some(event),
        _ => None,
    }
}

fn ruling_run(act: &DirectorAct) -> Option<&RunId> {
    match act {
        DirectorAct::Council {
            runs,
            commit: Some(_),
            ..
        } => runs.first(),
        _ => None,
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
