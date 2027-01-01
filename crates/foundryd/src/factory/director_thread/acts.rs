use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::director_thread::{
    DirectorAct, DirectorAction, DirectorActionState, DirectorMessageId, DirectorReply,
    in_thread_order,
};
use foundry_proto::factory::{
    AnswerKind, DirectorDecision, DirectorDraft, DirectorState, FactoryBody, GivenAnswer, IssueKey,
    QueueNoteState, ResumeAsk, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{SharedSettings, Stamp};
use serde_json::{Value, json};

use super::conversation::Part;
use super::message::MESSAGE_LIMIT;
use super::sessions::ThreadSessions;
use super::{DirectorThreadError, replies_in_order};
use crate::factory::ledger::events::names::STOP_REQUESTED;
use crate::factory::ledger::{Hide, WallClock, format_ts};
use crate::factory::lifecycle::State;
use crate::factory::release_manager::NOTE_LIMIT;
use crate::factory::{github_repo, watched};
use crate::lock::lock;
use crate::store::{Applied, Store, StoreError};

pub const MOST_ACTIONS: usize = 20;
pub const PAUSED: &str = "The Director is paused.";
pub const LIST_FENCE: &str = "```actions";

const FENCE: &str = "```";
const ONE_TURN: &str = "The turn after a refusal can take no action.";
const OTHER_REPLY: &str = "Another reply to the same message was already acted on.";
const NEWER_ACT: &str = "This build does not know the action.";
const NOT_AN_ACTION: &str = "The Director has no such action.";
pub(super) const NEVER_SETTLES: &str = "The Director never settles a review finding.";
const NOT_A_PRESS: &str = "A message has no button.";
const NO_TEXT: &str = "A message needs text.";
const LABELS: &str = "The Director sets only factory:ready and factory:proposed.";
const PREFIXED: &str = "The Director cannot act on an issue key with a prefix yet.";
const LABELS_UNREAD: &str =
    "The coordinator moved while this was done, and the issue's labels could not be read.";
const LABEL_MOVED: &str =
    "The coordinator moved while this was done, and the issue's label changed since.";
const ANSWER_UNFINISHED: &str = "Foundry stopped before the answer was known to be posted and the run resumed. The run's card shows what is left.";
const ANSWERS_POSTED: &str =
    "The answers were posted on the pull request, but the run is not known to have been resumed.";
const NO_REPLY: &str = "The Release Manager did not reply to the note.";
const NOTE_LOST: &str = "The note is not known to have reached the merge queue.";
const NOTE_LATE: &str =
    "The Release Manager did not reply to the note within 15 minutes. It may still read it.";
const LOST_AFTER_MS: u64 = 2 * 60_000;
const LATE_AFTER_MS: u64 = 15 * 60_000;
const MOVED_ON: &str =
    "The coordinator moved while this was done, and the run changed in a way it cannot check.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub text: String,
    pub actions: Vec<DirectorAct>,
    pub left: u32,
}

pub fn listed(reply: &str) -> Listed {
    let Some((text, list)) = split(reply) else {
        return Listed {
            text: reply.to_owned(),
            actions: Vec::new(),
            left: 0,
        };
    };
    let mut actions = match serde_json::from_str::<Vec<Value>>(list) {
        Ok(items) => items.into_iter().map(act).collect(),
        Err(error) => vec![DirectorAct::NotTaken {
            name: "actions".to_owned(),
            reason: format!("The list of actions could not be read: {error}"),
        }],
    };
    let left = actions.len().saturating_sub(MOST_ACTIONS);
    actions.truncate(MOST_ACTIONS);
    Listed {
        text: text.to_owned(),
        actions,
        left: u32::try_from(left).unwrap_or(u32::MAX),
    }
}

fn split(reply: &str) -> Option<(&str, &str)> {
    let inside = reply.trim_end().strip_suffix(FENCE)?.strip_suffix('\n')?;
    let at = if inside.starts_with(LIST_FENCE) {
        0
    } else {
        inside.rfind(&format!("\n{LIST_FENCE}"))? + 1
    };
    let (text, list) = (&inside[..at], &inside[at + LIST_FENCE.len()..]);
    let (rest, list) = list.split_once('\n')?;
    let fenced = list
        .lines()
        .any(|line| line.trim_start().starts_with(FENCE));
    let open = text
        .lines()
        .filter(|line| line.trim_start().starts_with(FENCE))
        .count()
        % 2
        == 1;
    (rest.trim().is_empty() && !fenced && !open).then(|| (text.trim_end(), list))
}

fn act(item: Value) -> DirectorAct {
    let name = item
        .get("do")
        .and_then(Value::as_str)
        .unwrap_or("an action with no name")
        .to_owned();
    let refused = |name: String, reason: String| DirectorAct::NotTaken { name, reason };
    if !matches!(
        name.as_str(),
        "retry" | "resume" | "answer" | "stop" | "label" | "message" | "queue_note"
    ) {
        return refused(name, NOT_AN_ACTION.to_owned());
    }
    match serde_json::from_value::<DirectorAct>(item) {
        Ok(act) if prefixed(&act) => refused(name, PREFIXED.to_owned()),
        Ok(DirectorAct::Label { label, .. }) if !settable(&label) => {
            refused(name, LABELS.to_owned())
        }
        Ok(DirectorAct::Label { repo, issue, label }) => DirectorAct::Label {
            repo: github_repo(&repo).unwrap_or(repo),
            issue,
            label,
        },
        Ok(DirectorAct::Message { text, .. }) if text.trim().is_empty() => {
            refused(name, NO_TEXT.to_owned())
        }
        Ok(DirectorAct::Message { text, .. }) if text.chars().count() > MESSAGE_LIMIT => refused(
            name,
            format!("A message holds at most {MESSAGE_LIMIT} characters."),
        ),
        Ok(DirectorAct::QueueNote { repo, note }) => match said_to_the_queue(&note) {
            Ok(note) => DirectorAct::QueueNote {
                repo: github_repo(&repo).unwrap_or(repo),
                note,
            },
            Err(reason) => refused(name, reason),
        },
        Ok(act) if settles(&act) => refused(name, NEVER_SETTLES.to_owned()),
        Ok(DirectorAct::Answer {
            text: Some(_),
            answers,
            ..
        }) if !answers.is_empty() => refused(name, "Give text or answers, not both.".to_owned()),
        Ok(act) => act,
        Err(error) => refused(name, format!("The action could not be read: {error}")),
    }
}

fn said_to_the_queue(note: &str) -> Result<String, String> {
    let note = note.trim();
    if note.is_empty() {
        return Err("The note is empty.".to_owned());
    }
    if note.chars().count() > NOTE_LIMIT {
        return Err(format!("A note is at most {NOTE_LIMIT} characters."));
    }
    Ok(note.to_owned())
}

fn prefixed(act: &DirectorAct) -> bool {
    let issue = match act {
        DirectorAct::Retry { run }
        | DirectorAct::Resume { run, .. }
        | DirectorAct::Answer { run, .. }
        | DirectorAct::Stop { run } => run.issue(),
        DirectorAct::Label { issue, .. } => *issue,
        DirectorAct::Message { .. }
        | DirectorAct::QueueNote { .. }
        | DirectorAct::NotTaken { .. }
        | DirectorAct::Unknown => {
            return false;
        }
    };
    issue.prefix().is_some()
}

fn settles(act: &DirectorAct) -> bool {
    match act {
        DirectorAct::Resume { message, .. } => message.as_deref().is_some_and(settling_line),
        DirectorAct::Answer { text, answers, .. } => {
            text.as_deref().is_some_and(settling_line)
                || answers
                    .iter()
                    .any(|answer| answer.kind == AnswerKind::Settle || settling_line(&answer.text))
        }
        DirectorAct::Message { text, .. } => settling_line(text),
        _ => false,
    }
}

fn settling_line(text: &str) -> bool {
    text.lines().any(|line| {
        let Some((head, _)) = line.split_once(':') else {
            return false;
        };
        let words: Vec<&str> = head
            .split(|c: char| !c.is_alphanumeric() && !"-_.".contains(c))
            .filter(|word| word.chars().any(char::is_alphanumeric))
            .collect();
        words.len() == 2 && words[0].eq_ignore_ascii_case("settle")
    })
}

fn settable(label: &str) -> bool {
    [State::Ready, State::Proposed]
        .iter()
        .any(|state| state.label() == label)
}

pub(super) fn hidden(act: DirectorAct, hide: &dyn Fn(&str) -> String) -> DirectorAct {
    match act {
        DirectorAct::Resume { run, message } => DirectorAct::Resume {
            run,
            message: message.map(|text| hide(&text)),
        },
        DirectorAct::Answer { run, text, answers } => DirectorAct::Answer {
            run,
            text: text.map(|text| hide(&text)),
            answers: answers
                .into_iter()
                .map(|answer| GivenAnswer {
                    id: hide(&answer.id),
                    text: hide(&answer.text),
                    ..answer
                })
                .collect(),
        },
        DirectorAct::Label { repo, issue, label } => DirectorAct::Label {
            repo: hide(&repo),
            issue,
            label,
        },
        DirectorAct::Message {
            session,
            text,
            answer,
        } => DirectorAct::Message {
            session,
            text: hide(&text),
            answer,
        },
        DirectorAct::QueueNote { repo, note } => DirectorAct::QueueNote {
            repo: hide(&repo),
            note: hide(&note),
        },
        DirectorAct::NotTaken { name, reason } => DirectorAct::NotTaken {
            name: hide(&name),
            reason: hide(&reason),
        },
        kept @ (DirectorAct::Retry { .. } | DirectorAct::Stop { .. } | DirectorAct::Unknown) => {
            kept
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    held: HashMap<(Stamp, u32), DirectorAction>,
}

impl Results {
    pub fn of(actions: Vec<DirectorAction>) -> Self {
        let mut held: HashMap<(Stamp, u32), DirectorAction> = HashMap::new();
        for action in actions {
            let key = (action.reply, action.index);
            if held.get(&key).is_none_or(|kept| beats(&action, kept)) {
                held.insert(key, action);
            }
        }
        Self { held }
    }

    pub fn records(&self) -> impl Iterator<Item = &DirectorAction> {
        let mut all: Vec<_> = self.held.values().collect();
        all.sort_by(|a, b| in_thread_order(&a.reply, &b.reply).then(a.index.cmp(&b.index)));
        all.into_iter()
    }

    pub fn state(&self, reply: &DirectorReply, index: u32) -> &DirectorActionState {
        self.held
            .get(&(reply.place, index))
            .map_or(&DirectorActionState::Asked, |action| &action.state)
    }

    pub fn said(&self, reply: &DirectorReply, index: u32) -> Option<&str> {
        self.held.get(&(reply.place, index))?.result.as_deref()
    }

    pub fn each<'a>(
        &'a self,
        reply: &'a DirectorReply,
    ) -> impl Iterator<Item = (u32, &'a DirectorAct, &'a DirectorActionState)> {
        (0..)
            .zip(&reply.actions)
            .map(|(index, act)| (index, act, self.state(reply, index)))
    }

    pub fn pending(&self, reply: &DirectorReply) -> bool {
        self.each(reply).any(|(_, _, state)| !state.ended())
    }

    pub fn wants_a_turn(&self, reply: &DirectorReply) -> bool {
        !self.pending(reply)
            && self
                .each(reply)
                .any(|(_, _, state)| *state != DirectorActionState::Done)
    }

    pub(super) fn held(&self, reply: &DirectorReply, index: u32) -> Option<&DirectorAction> {
        self.held.get(&(reply.place, index))
    }

    pub(super) fn hold(&mut self, action: DirectorAction) {
        self.held.insert((action.reply, action.index), action);
    }

    fn acted_on_another(&self, reply: &DirectorReply) -> bool {
        self.held.values().any(|action| {
            action.message == reply.message
                && action.reply != reply.place
                && !matches!(action.state, DirectorActionState::Refused { .. })
        })
    }
}

fn beats(one: &DirectorAction, other: &DirectorAction) -> bool {
    fn rank(state: &DirectorActionState) -> (u8, &str) {
        match state {
            DirectorActionState::Asked => (0, ""),
            DirectorActionState::Later => (1, ""),
            DirectorActionState::Unknown { reason } => (2, reason),
            DirectorActionState::Refused { reason } => (3, reason),
            DirectorActionState::Done => (4, ""),
        }
    }
    (rank(&one.state), &one.result) > (rank(&other.state), &other.result)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pressed {
    Answered { status: u16, body: Value },
    Lost(String),
}

pub trait Cards: Send + Sync {
    fn press(&self, path: &str, body: Option<&Value>) -> Pressed;
    fn labels(&self, repo: &str, issue: IssueKey) -> Option<Vec<String>>;
}

enum Looked {
    Done,
    NotDone,
    Refused(String),
    Unsure(&'static str),
    Posted(Option<String>),
}

struct Quiet {
    revision: (u64, i64),
    waiting: Vec<(String, DirectorAction)>,
}

pub struct Acting {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    wall: WallClock,
    cards: Arc<dyn Cards>,
    owed: Option<DirectorAction>,
    quiet: Option<Quiet>,
    notes: HashMap<(Stamp, u32), u64>,
}

impl Part for Acting {
    fn tick(&mut self, _: &dyn ThreadSessions) {
        if let Err(error) = self.turn() {
            tracing::warn!("the Director's actions wait: {error}");
        }
    }

    fn stop(&mut self, _: &dyn ThreadSessions) {
        self.quiet = None;
        self.notes.clear();
    }
}

impl Acting {
    pub fn new(
        store: Arc<Mutex<Store>>,
        me: MachineId,
        hide: Hide,
        wall: WallClock,
        cards: Arc<dyn Cards>,
    ) -> Self {
        Self {
            me,
            store,
            hide,
            wall,
            cards,
            owed: None,
            quiet: None,
            notes: HashMap::new(),
        }
    }

    pub fn turn(&mut self) -> Result<(), DirectorThreadError> {
        if let Some(owed) = self.owed.clone() {
            self.write(owed)?;
            self.owed = None;
        }
        let revision = self.lock().thread_revision()?;
        if let Some(quiet) = self.quiet.take_if(|quiet| quiet.revision == revision) {
            return self.wait(quiet);
        }
        let (thread, actions, settings) = {
            let store = self.lock();
            (
                store.director_thread()?,
                store.director_actions()?,
                store.settings_shared()?,
            )
        };
        let results = Results::of(actions);
        let replies = replies_in_order(thread);
        let mut waiting: Vec<(String, DirectorAction)> = Vec::new();
        for reply in &replies {
            for (index, act, state) in results.each(reply) {
                if state.ended() || matches!(act, DirectorAct::Message { .. }) {
                    continue;
                }
                let begun = results.held.get(&(reply.place, index));
                let ended = match (act, begun) {
                    (DirectorAct::QueueNote { repo, .. }, _)
                        if waiting
                            .iter()
                            .any(|(held, _)| held.eq_ignore_ascii_case(repo)) =>
                    {
                        continue;
                    }
                    (DirectorAct::QueueNote { repo, .. }, Some(begun)) => {
                        let Some(ended) = self.heard(&settings, repo, begun)? else {
                            waiting.push((repo.clone(), begun.clone()));
                            continue;
                        };
                        ended
                    }
                    _ => self.act(&settings, reply, index, act, begun.cloned(), &results)?,
                };
                return self.end(ended);
            }
        }
        self.quiet = Some(Quiet { revision, waiting });
        Ok(())
    }

    fn wait(&mut self, quiet: Quiet) -> Result<(), DirectorThreadError> {
        if !quiet.waiting.is_empty() {
            let settings = self.lock().settings_shared()?;
            for (repo, begun) in &quiet.waiting {
                if let Some(ended) = self.heard(&settings, repo, begun)? {
                    return self.end(ended);
                }
            }
        }
        self.quiet = Some(quiet);
        Ok(())
    }

    fn end(&mut self, ended: DirectorAction) -> Result<(), DirectorThreadError> {
        self.owed = Some(ended.clone());
        self.write(ended)?;
        self.owed = None;
        Ok(())
    }

    fn heard(
        &mut self,
        settings: &SharedSettings,
        repo: &str,
        begun: &DirectorAction,
    ) -> Result<Option<DirectorAction>, StoreError> {
        let key = (begun.reply, begun.index);
        let now = (self.wall)();
        let waited = now.saturating_sub(*self.notes.entry(key).or_insert(now));
        let record = match project_of(settings, repo) {
            Some(project) => self.lock().queue_record(project)?,
            None => None,
        };
        let note = record
            .and_then(|held| held.record.note)
            .filter(|note| note.is(begun.reply, begun.index));
        let (state, result) = match note.map(|note| note.state) {
            Some(QueueNoteState::Answered { answer }) => {
                (DirectorActionState::Done, Some((self.hide)(&answer)))
            }
            Some(QueueNoteState::NoReply) => (unknown(NO_REPLY), None),
            Some(QueueNoteState::Refused { reason }) => (refused(&(self.hide)(&reason)), None),
            Some(QueueNoteState::Failed { reason }) => (unknown(&(self.hide)(&reason)), None),
            None if waited >= LOST_AFTER_MS => (unknown(NOTE_LOST), None),
            Some(_) if waited >= LATE_AFTER_MS => (unknown(NOTE_LATE), None),
            _ => return Ok(None),
        };
        self.notes.remove(&key);
        Ok(Some(DirectorAction {
            state,
            result,
            ..begun.clone()
        }))
    }

    fn act(
        &self,
        settings: &SharedSettings,
        reply: &DirectorReply,
        index: u32,
        act: &DirectorAct,
        begun: Option<DirectorAction>,
        results: &Results,
    ) -> Result<DirectorAction, DirectorThreadError> {
        let ended = |action: DirectorAction, state| DirectorAction { state, ..action };
        let fresh = DirectorAction {
            message: reply.message,
            reply: reply.place,
            index,
            at: format_ts((self.wall)()),
            act: act.clone(),
            before: None,
            result: None,
            state: DirectorActionState::Asked,
        };
        if let Some(begun) = begun {
            match self.look(act, begun.before.as_deref())? {
                Looked::Done => return Ok(ended(begun, DirectorActionState::Done)),
                Looked::Refused(reason) => {
                    return Ok(ended(begun, refused(&(self.hide)(&reason))));
                }
                Looked::Unsure(reason) => return Ok(ended(begun, unknown(reason))),
                Looked::Posted(reason) => {
                    return Ok(ended(begun, unknown(&(self.hide)(&only_posted(reason)))));
                }
                Looked::NotDone => {}
            }
        }
        if let Some(reason) = refusal(settings, reply, results) {
            return Ok(ended(fresh, refused(reason)));
        }
        let (path, body) = match self.card(settings, act, (reply.place, index)) {
            Ok(card) => card,
            Err(reason) => return Ok(ended(fresh, refused(&(self.hide)(&reason)))),
        };
        let asked = DirectorAction {
            before: self.before(act)?,
            ..fresh
        };
        self.write(asked.clone())?;
        let pressed = self.cards.press(&path, body.as_ref());
        let noted = matches!(act, DirectorAct::QueueNote { .. });
        let state = match pressed {
            Pressed::Lost(_)
            | Pressed::Answered {
                status: 200..=299 | 500 | 502 | 504,
                ..
            } if noted => return Ok(asked),
            Pressed::Answered { status, body } => match (status, not_given(&body)) {
                (200..=299, None) => DirectorActionState::Done,
                (200..=299, Some(reason)) if posted(&body) => {
                    unknown(&(self.hide)(&only_posted(Some(reason))))
                }
                (200..=299, Some(reason)) if unanswered(&body) => {
                    self.checked(act, &asked, reason)?
                }
                (200..=299, Some(reason)) => refused(&(self.hide)(&reason)),
                (500 | 502 | 504, _) => self.checked(act, &asked, said(status, &body))?,
                _ => refused(&(self.hide)(&said(status, &body))),
            },
            Pressed::Lost(reason) => self.checked(act, &asked, reason)?,
        };
        Ok(ended(asked, state))
    }

    fn checked(
        &self,
        act: &DirectorAct,
        asked: &DirectorAction,
        reason: String,
    ) -> Result<DirectorActionState, StoreError> {
        Ok(match self.look(act, asked.before.as_deref())? {
            Looked::Done => DirectorActionState::Done,
            Looked::Refused(reason) => refused(&(self.hide)(&reason)),
            Looked::Posted(reason) => unknown(&(self.hide)(&only_posted(reason))),
            Looked::NotDone | Looked::Unsure(_) => unknown(&(self.hide)(&reason)),
        })
    }

    fn card(
        &self,
        settings: &SharedSettings,
        act: &DirectorAct,
        (place, index): (Stamp, u32),
    ) -> Result<(String, Option<Value>), String> {
        Ok(match act {
            DirectorAct::Retry { run } => (format!("/api/attention/run_stuck:{run}/retry"), None),
            DirectorAct::Resume { run, message } => (
                format!("/api/factory/runs/{run}/resume"),
                message
                    .as_ref()
                    .map(|message| json!({ "message": message })),
            ),
            DirectorAct::Answer { run, answers, .. } if !answers.is_empty() => (
                format!("/api/factory/runs/{run}/answer"),
                Some(json!({ "answers": answers, "director": true })),
            ),
            DirectorAct::Answer { run, text, .. } => (
                format!("/api/attention/run_needs_info:{run}/send"),
                text.as_ref().map(|text| json!({ "text": text })),
            ),
            DirectorAct::Stop { run } => (format!("/api/factory/runs/{run}/stop"), None),
            DirectorAct::Label { repo, issue, label } => {
                let project = project_of(settings, repo)
                    .ok_or_else(|| format!("No project works {repo}."))?;
                (
                    format!("/api/projects/{}/issues/{issue}/state-label", project.0),
                    Some(json!({ "label": label })),
                )
            }
            DirectorAct::Message { .. } => return Err(NOT_A_PRESS.to_owned()),
            DirectorAct::QueueNote { repo, note } => {
                let project = project_of(settings, repo)
                    .ok_or_else(|| format!("No project works {repo}."))?;
                (
                    format!("/api/projects/{}/merge-queue/note", project.0),
                    Some(json!({ "reply": place, "index": index, "note": note })),
                )
            }
            DirectorAct::NotTaken { reason, .. } => return Err(reason.clone()),
            DirectorAct::Unknown => return Err(NEWER_ACT.to_owned()),
        })
    }

    fn before(&self, act: &DirectorAct) -> Result<Option<String>, StoreError> {
        Ok(match act {
            DirectorAct::Resume { run, .. } => self.asked_resume(run)?.map(|(mark, _)| mark),
            DirectorAct::Answer { run, answers, .. } if answers.is_empty() => {
                self.drafted(run)?.map(|(mark, _)| mark)
            }
            DirectorAct::Label { repo, issue, .. } => self
                .cards
                .labels(repo, *issue)
                .map(|labels| states(&labels)),
            _ => None,
        })
    }

    fn look(&self, act: &DirectorAct, before: Option<&str>) -> Result<Looked, StoreError> {
        Ok(match act {
            DirectorAct::Retry { run } => {
                let later = self
                    .lock()
                    .runs_of_issue(run.repo(), run.issue())?
                    .iter()
                    .any(|held| held.attempt() > run.attempt());
                if later {
                    return Ok(Looked::Done);
                }
                match self.cards.labels(run.repo(), run.issue()) {
                    None => Looked::Unsure(LABELS_UNREAD),
                    Some(labels) if carries(&labels, State::Ready) => Looked::Done,
                    Some(labels) if carries(&labels, State::Stuck) => Looked::NotDone,
                    Some(_) => Looked::Unsure(MOVED_ON),
                }
            }
            DirectorAct::Resume { run, message } => {
                let now = self.asked_resume(run)?;
                match now {
                    Some((mark, _)) if Some(mark.as_str()) == before => Looked::NotDone,
                    None if before.is_none() => Looked::NotDone,
                    Some((_, ask)) if ask.message == *message => Looked::Done,
                    _ => Looked::Unsure(MOVED_ON),
                }
            }
            DirectorAct::Answer { run, answers, .. } if !answers.is_empty() => {
                match self.lock().run_answer(run)? {
                    None => Looked::NotDone,
                    Some(held) if held.record.answers == *answers => match held.record.failed {
                        _ if held.record.resumed => Looked::Done,
                        failed if held.record.posted.is_some() => {
                            Looked::Posted(failed.map(|failed| failed.reason))
                        }
                        Some(failed) if !failed.unanswered => Looked::Refused(failed.reason),
                        _ => Looked::Unsure(ANSWER_UNFINISHED),
                    },
                    Some(_) => Looked::Unsure(MOVED_ON),
                }
            }
            DirectorAct::Answer { run, text, .. } => match self.drafted(run)? {
                Some((mark, _)) if Some(mark.as_str()) == before => Looked::NotDone,
                None if before.is_none() => Looked::NotDone,
                Some((_, sent)) if sent && text.is_none() => Looked::Done,
                Some((_, sent)) if sent && self.sent_text(run)? == *text => Looked::Done,
                _ => Looked::Unsure(MOVED_ON),
            },
            DirectorAct::Stop { run } => {
                if self.lock().run_has_event(run, STOP_REQUESTED)? {
                    Looked::Done
                } else {
                    Looked::NotDone
                }
            }
            DirectorAct::Label { repo, issue, label } => match self.cards.labels(repo, *issue) {
                None => Looked::Unsure(LABELS_UNREAD),
                Some(labels) if labels.contains(label) => Looked::Done,
                Some(labels) if before == Some(states(&labels).as_str()) => Looked::NotDone,
                Some(_) => Looked::Unsure(LABEL_MOVED),
            },
            DirectorAct::Message { .. }
            | DirectorAct::QueueNote { .. }
            | DirectorAct::NotTaken { .. }
            | DirectorAct::Unknown => Looked::NotDone,
        })
    }

    fn asked_resume(&self, run: &RunId) -> Result<Option<(String, ResumeAsk)>, StoreError> {
        let held = self.lock().resume_ask(run)?;
        Ok(held.map(|held| (format!("{}/{}", held.owner, held.version), held.record)))
    }

    fn drafted(&self, run: &RunId) -> Result<Option<(String, bool)>, StoreError> {
        let held = self.lock().director_record(run)?;
        Ok(held.map(|held| {
            let state = &held.record.state;
            let sent = matches!(state, DirectorState::Posted | DirectorState::Readied { .. });
            (format!("{}/{}", held.owner, held.version), sent)
        }))
    }

    fn sent_text(&self, run: &RunId) -> Result<Option<String>, StoreError> {
        let held = self.lock().director_record(run)?;
        Ok(held.and_then(|held| match held.record.decision {
            Some(DirectorDecision::SentEdited { text, .. }) => Some(text),
            _ => match held.record.draft {
                Some(DirectorDraft::Answer { text, .. }) => Some(text),
                _ => None,
            },
        }))
    }

    fn write(&self, action: DirectorAction) -> Result<(), DirectorThreadError> {
        write(&self.store, self.me, action)
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

pub(super) fn write(
    store: &Mutex<Store>,
    me: MachineId,
    action: DirectorAction,
) -> Result<(), DirectorThreadError> {
    let (_, applied) = lock(store).write_own_factory(me, FactoryBody::DirectorAction(action))?;
    match applied {
        Applied::Stored => Ok(()),
        applied => Err(DirectorThreadError::NotStored { applied }),
    }
}

pub(super) fn refusal(
    settings: &SharedSettings,
    reply: &DirectorReply,
    results: &Results,
) -> Option<&'static str> {
    if reply.follow_up {
        Some(ONE_TURN)
    } else if settings.director.paused {
        Some(PAUSED)
    } else if results.acted_on_another(reply) {
        Some(OTHER_REPLY)
    } else {
        None
    }
}

fn project_of(settings: &SharedSettings, repo: &str) -> Option<ProjectId> {
    let watching = watched(settings)
        .into_iter()
        .find(|held| held.repo.eq_ignore_ascii_case(repo))
        .map(|held| held.project);
    watching.or_else(|| {
        let named = settings.projects.iter().find(|project| {
            github_repo(&project.repo).is_some_and(|held| held.eq_ignore_ascii_case(repo))
        });
        named.map(|project| project.id)
    })
}

pub fn next_message(thread: &[FactoryBody], results: &Results) -> Option<DirectorMessageId> {
    let followed: Vec<_> = replies(thread)
        .filter(|reply| reply.follow_up)
        .map(|reply| reply.message)
        .collect();
    replies(thread)
        .filter(|reply| results.wants_a_turn(reply) && !followed.contains(&reply.message))
        .min_by(|a, b| in_thread_order(&a.place, &b.place))
        .map(|reply| reply.message)
}

pub fn working(thread: &[FactoryBody], results: &Results) -> bool {
    replies(thread).any(|reply| {
        results.each(reply).any(|(index, act, state)| {
            let told =
                matches!(act, DirectorAct::Message { .. }) && results.held(reply, index).is_some();
            !state.ended() && !told
        })
    })
}

fn replies(thread: &[FactoryBody]) -> impl Iterator<Item = &DirectorReply> {
    thread.iter().filter_map(|body| match body {
        FactoryBody::DirectorReply(reply) => Some(reply),
        _ => None,
    })
}

fn states(labels: &[String]) -> String {
    let mut held: Vec<_> = labels
        .iter()
        .filter(|label| label.starts_with(State::PREFIX))
        .map(String::as_str)
        .collect();
    held.sort_unstable();
    held.join(" ")
}

fn carries(labels: &[String], state: State) -> bool {
    labels.iter().any(|label| label == state.label())
}

pub(super) fn refused(reason: &str) -> DirectorActionState {
    DirectorActionState::Refused {
        reason: reason.to_owned(),
    }
}

pub(super) fn unknown(reason: &str) -> DirectorActionState {
    DirectorActionState::Unknown {
        reason: reason.to_owned(),
    }
}

fn said(status: u16, body: &Value) -> String {
    body.get("error")
        .and_then(Value::as_str)
        .map_or_else(|| format!("Foundry answered {status}."), str::to_owned)
}

fn only_posted(reason: Option<String>) -> String {
    match reason {
        Some(reason) => format!("{ANSWERS_POSTED} {reason}"),
        None => ANSWERS_POSTED.to_owned(),
    }
}

fn posted(body: &Value) -> bool {
    body.pointer("/given/posted").is_some_and(Value::is_string)
}

fn unanswered(body: &Value) -> bool {
    body.pointer("/given/failed/unanswered") == Some(&Value::Bool(true))
}

fn not_given(body: &Value) -> Option<String> {
    let given = body.get("given").filter(|given| !given.is_null());
    match given {
        Some(given) => given
            .pointer("/failed/reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
        None => body
            .get("cannot_post")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "acts_support_tests.rs"]
pub(crate) mod testing;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "acts_tests.rs"]
mod tests;
