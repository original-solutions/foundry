use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::director_thread::{
    CouncilAsked, CouncilPlace, DirectorAct, DirectorAction, DirectorActionState, DirectorIssue,
    DirectorMessageId, DirectorReply, in_thread_order,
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
use crate::factory::council::ready::ran_line_for_github;
use crate::factory::director_comments::{closing, comment};
use crate::factory::ledger::events::names::STOP_REQUESTED;
use crate::factory::ledger::{Hide, WallClock, format_ts};
use crate::factory::lifecycle::State;
use crate::factory::release_manager::NOTE_LIMIT;
use crate::factory::{github_repo, watched_on};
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
const NOT_A_PRESS: &str = "The action has no button.";
pub const MOST_QUESTIONS: usize = 3;
const PAST_QUESTIONS: &str = "One message can ask the council at most three questions.";
const CHOICES: RangeInclusive<usize> = 2..=4;
const OUTSIDE: &str =
    "The turn on a decision of the council acts only on the issues and runs its question named.";
const NO_QUESTION: &str = "The question this turn carries out is not held here.";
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
const EMPTY_COMMENT: &str = "Give the text of the comment.";
const HALF_DONE: &str = "The coordinator moved while this was done, so it may be half done.";
const WAITS: u32 = 150;
pub const NO_LEASE: &str = "no_lease";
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
    let past = actions
        .iter_mut()
        .filter(|act| matches!(act, DirectorAct::Council { .. }))
        .skip(MOST_QUESTIONS);
    for act in past {
        *act = DirectorAct::NotTaken {
            name: "council".to_owned(),
            reason: PAST_QUESTIONS.to_owned(),
        };
    }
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
        "retry"
            | "resume"
            | "answer"
            | "stop"
            | "label"
            | "comment"
            | "close"
            | "message"
            | "queue_note"
            | "council"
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
        Ok(DirectorAct::Comment { text, .. }) if comment(&text).is_none() => {
            refused(name, EMPTY_COMMENT.to_owned())
        }
        Ok(DirectorAct::Comment { repo, issue, text }) => DirectorAct::Comment {
            repo: github_repo(&repo).unwrap_or(repo),
            issue,
            text,
        },
        Ok(DirectorAct::Close {
            repo,
            issue,
            reason,
            other,
            why,
        }) => {
            let repo = github_repo(&repo).unwrap_or(repo);
            match closing(&repo, issue, reason, other.as_deref(), why.as_deref()) {
                Ok(closing) => DirectorAct::Close {
                    repo,
                    issue,
                    reason,
                    other: closing.other.map(|named| named.to_string()),
                    why,
                },
                Err(error) => refused(name, error),
            }
        }
        Ok(DirectorAct::Council {
            question,
            choices,
            leaning,
            why,
            issues,
            runs,
        }) => match asked_well(&question, &choices, leaning, &why, &issues, &runs) {
            Err(reason) => refused(name, reason.to_owned()),
            Ok(()) => DirectorAct::Council {
                question: question.trim().to_owned(),
                choices: choices
                    .iter()
                    .map(|choice| choice.trim().to_owned())
                    .collect(),
                leaning,
                why: why.trim().to_owned(),
                issues: issues
                    .into_iter()
                    .map(|named| DirectorIssue {
                        repo: github_repo(&named.repo).unwrap_or(named.repo),
                        issue: named.issue,
                    })
                    .collect(),
                runs,
            },
        },
        Ok(act) => act,
        Err(error) => refused(name, format!("The action could not be read: {error}")),
    }
}

const MOST_NAMED: usize = 10;

fn asked_well(
    question: &str,
    choices: &[String],
    leaning: u32,
    why: &str,
    issues: &[DirectorIssue],
    runs: &[RunId],
) -> Result<(), &'static str> {
    if question.trim().is_empty() {
        return Err("Give the question.");
    }
    if !CHOICES.contains(&choices.len()) || choices.iter().any(|choice| choice.trim().is_empty()) {
        return Err("Give two to four choices.");
    }
    if leaning == 0 || usize::try_from(leaning).is_ok_and(|leaning| leaning > choices.len()) {
        return Err("Give your leaning as the number of one of the choices.");
    }
    if why.trim().is_empty() {
        return Err("Say why you lean that way.");
    }
    if issues.is_empty() && runs.is_empty() {
        return Err("Name the issues or runs the question is about.");
    }
    if issues.len() + runs.len() > MOST_NAMED {
        return Err("Name at most ten issues and runs.");
    }
    Ok(())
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
        DirectorAct::Label { issue, .. }
        | DirectorAct::Comment { issue, .. }
        | DirectorAct::Close { issue, .. } => *issue,
        DirectorAct::Council { issues, runs, .. } => {
            return issues
                .iter()
                .map(|named| named.issue)
                .chain(runs.iter().map(RunId::issue))
                .any(|issue| issue.prefix().is_some());
        }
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
        DirectorAct::Comment { text, .. } => settling_line(text),
        DirectorAct::Close { why, .. } => why.as_deref().is_some_and(settling_line),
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
        DirectorAct::Comment { repo, issue, text } => DirectorAct::Comment {
            repo: hide(&repo),
            issue,
            text: hide(&text),
        },
        DirectorAct::Close {
            repo,
            issue,
            reason,
            other,
            why,
        } => DirectorAct::Close {
            repo: hide(&repo),
            issue,
            reason,
            other: other.map(|other| hide(&other)),
            why: why.map(|why| hide(&why)),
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
        DirectorAct::Council {
            question,
            choices,
            leaning,
            why,
            issues,
            runs,
        } => DirectorAct::Council {
            question: hide(&question),
            choices: choices.iter().map(|choice| hide(choice)).collect(),
            leaning,
            why: hide(&why),
            issues: issues
                .into_iter()
                .map(|named| DirectorIssue {
                    repo: hide(&named.repo),
                    issue: named.issue,
                })
                .collect(),
            runs,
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
    decisions: HashMap<Stamp, CouncilPlace>,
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
        Self {
            held,
            decisions: HashMap::new(),
        }
    }

    pub(super) fn among(mut self, thread: &[FactoryBody]) -> Self {
        self.decisions = thread
            .iter()
            .filter_map(|body| match body {
                FactoryBody::DirectorReply(reply) => Some((reply.place, reply.decision?)),
                _ => None,
            })
            .collect();
        self
    }

    pub(super) fn asked_at(&self, place: CouncilPlace) -> Option<&DirectorAction> {
        self.held.get(&(place.reply, place.index))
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

    pub fn releases(&self, reply: &DirectorReply, index: u32) -> &[String] {
        self.held
            .get(&(reply.place, index))
            .map_or(&[], |action| &action.releases)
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

    pub fn council(&self, reply: &DirectorReply, index: u32) -> Option<&CouncilAsked> {
        self.held(reply, index)?.council.as_ref()
    }

    pub fn decided(&self, reply: &DirectorReply, index: u32) -> Option<u32> {
        self.council(reply, index)?.decided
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
                && self.decisions.get(&action.reply).copied() == reply.decision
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
    fn reached(action: &DirectorAction) -> Option<(bool, usize, u32, bool, bool)> {
        action.council.as_ref().map(|asked| {
            (
                asked.decided.is_some(),
                asked.votes.len(),
                asked.given_back,
                asked.machine.is_some(),
                asked.turn_at.is_some(),
            )
        })
    }
    (rank(&one.state), &one.result, reached(one))
        > (rank(&other.state), &other.result, reached(other))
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

fn repo_of(act: &DirectorAct) -> Option<&str> {
    match act {
        DirectorAct::Retry { run }
        | DirectorAct::Resume { run, .. }
        | DirectorAct::Answer { run, .. }
        | DirectorAct::Stop { run } => Some(run.repo()),
        DirectorAct::Label { repo, .. }
        | DirectorAct::Comment { repo, .. }
        | DirectorAct::Close { repo, .. }
        | DirectorAct::QueueNote { repo, .. } => Some(repo),
        DirectorAct::Message { .. }
        | DirectorAct::Council { .. }
        | DirectorAct::NotTaken { .. }
        | DirectorAct::Unknown => None,
    }
}

fn issue_of(act: &DirectorAct) -> Option<(&str, IssueKey)> {
    match act {
        DirectorAct::Retry { run }
        | DirectorAct::Resume { run, .. }
        | DirectorAct::Answer { run, .. }
        | DirectorAct::Stop { run } => Some((run.repo(), run.issue())),
        DirectorAct::Label { repo, issue, .. }
        | DirectorAct::Comment { repo, issue, .. }
        | DirectorAct::Close { repo, issue, .. } => Some((repo, *issue)),
        DirectorAct::QueueNote { .. }
        | DirectorAct::Message { .. }
        | DirectorAct::Council { .. }
        | DirectorAct::NotTaken { .. }
        | DirectorAct::Unknown => None,
    }
}

fn decided_text(results: &Results, place: CouncilPlace) -> Option<String> {
    let asked = results.held.get(&(place.reply, place.index))?;
    let DirectorAct::Council {
        question, choices, ..
    } = &asked.act
    else {
        return None;
    };
    let council = asked.council.as_ref()?;
    let chosen = council.decided?;
    let choice = choices.get(usize::try_from(chosen).ok()?.checked_sub(1)?)?;
    let (who, ran) = match ran_line_for_github(council.members.len(), &council.missing, "members") {
        Some(ran) => ("Every member that ran", format!("\n\n{ran}")),
        None => ("Every member", String::new()),
    };
    Some(format!(
        "The council decided this. It was asked: {question}\n\n{who} chose {chosen}: {choice}{ran}\n\nAn instructor's comment on this issue changes it."
    ))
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
    waits: HashMap<(Stamp, u32), u32>,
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
        self.waits.clear();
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
            waits: HashMap::new(),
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
        let results = Results::of(actions).among(&thread);
        let replies = replies_in_order(thread);
        let mut waiting: Vec<(String, DirectorAction)> = Vec::new();
        let mut held_back: HashSet<String> = HashSet::new();
        for reply in &replies {
            for (index, act, state) in results.each(reply) {
                if state.ended()
                    || matches!(
                        act,
                        DirectorAct::Message { .. } | DirectorAct::Council { .. }
                    )
                {
                    continue;
                }
                let key = (reply.place, index);
                let begun = results.held.get(&key);
                let repo = repo_of(act).map(str::to_ascii_lowercase);
                let behind = repo.as_ref().is_some_and(|repo| held_back.contains(repo));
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
                    _ if behind => continue,
                    _ => self.act(&settings, reply, index, act, begun.cloned(), &results)?,
                };
                let noted = matches!(act, DirectorAct::QueueNote { .. });
                if !noted && ended.state == DirectorActionState::Asked {
                    *self.waits.entry(key).or_default() += 1;
                    held_back.extend(repo);
                    continue;
                }
                self.waits.remove(&key);
                let ended = self.tell_the_issue(&settings, reply, &results, ended);
                return self.end(ended);
            }
        }
        if held_back.is_empty() {
            self.quiet = Some(Quiet { revision, waiting });
        }
        Ok(())
    }

    fn tell_the_issue(
        &self,
        settings: &SharedSettings,
        reply: &DirectorReply,
        results: &Results,
        mut ended: DirectorAction,
    ) -> DirectorAction {
        if ended.state != DirectorActionState::Done {
            return ended;
        }
        let Some((place, text)) = reply
            .decision
            .and_then(|place| Some((place, decided_text(results, place)?)))
        else {
            return ended;
        };
        let Some((repo, issue)) = issue_of(&ended.act) else {
            return ended;
        };
        let pressed = match project_of(settings, repo) {
            None => Some(format!("No project works {repo}.")),
            Some(project) => {
                let path = format!(
                    "/api/projects/{}/issues/{issue}/director-comment",
                    project.0
                );
                let key = format!(
                    "{}-{}-{}-council",
                    place.reply.seq, place.reply.by, place.index
                );
                let body = json!({ "key": key, "text": (self.hide)(&text) });
                match self.cards.press(&path, Some(&body)) {
                    Pressed::Answered {
                        status: 200..=299,
                        body,
                    } => not_given(&body),
                    Pressed::Answered { status, body } => Some(said(status, &body)),
                    Pressed::Lost(reason) => Some(reason),
                }
            }
        };
        if let Some(why) = pressed {
            let why = (self.hide)(&why);
            let lacks = format!("The council's decision was not posted on #{issue}: {why}");
            ended.result = Some(match ended.result.take() {
                Some(result) => format!("{result} {lacks}"),
                None => lacks,
            });
        }
        ended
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
            releases: Vec::new(),
            result: None,
            state: DirectorActionState::Asked,
            council: None,
        };
        let half_done = begun.is_some()
            && matches!(act, DirectorAct::Comment { .. } | DirectorAct::Close { .. });
        let not_pressed = |reason: &str| {
            if half_done {
                unknown(&format!("{HALF_DONE} {reason}"))
            } else {
                refused(reason)
            }
        };
        let held = begun.clone();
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
        if let Some(reason) = refusal(settings, reply, act, results) {
            return Ok(ended(fresh, not_pressed(reason)));
        }
        let (path, body) = match self.card(settings, &fresh) {
            Ok(card) => card,
            Err(reason) => return Ok(ended(fresh, not_pressed(&(self.hide)(&reason)))),
        };
        let mut asked = DirectorAction {
            before: self.before(act)?,
            ..fresh
        };
        let written = held.is_some_and(|held| {
            half_done
                && held
                    == DirectorAction {
                        at: held.at.clone(),
                        ..asked.clone()
                    }
        });
        if !written {
            self.write(asked.clone())?;
        }
        let pressed = self.cards.press(&path, body.as_ref());
        let noted = matches!(act, DirectorAct::QueueNote { .. });
        let state = match pressed {
            Pressed::Lost(_)
            | Pressed::Answered {
                status: 200..=299 | 500 | 502 | 504,
                ..
            } if noted => return Ok(asked),
            Pressed::Answered { status, body } => match (status, not_given(&body)) {
                (200..=299, None) => {
                    asked.releases = released(&body).map(|issue| (self.hide)(issue)).collect();
                    DirectorActionState::Done
                }
                (200..=299, Some(reason)) if posted(&body) => {
                    unknown(&(self.hide)(&only_posted(Some(reason))))
                }
                (200..=299, Some(reason)) if unanswered(&body) => {
                    self.checked(act, &asked, reason)?
                }
                (200..=299, Some(reason)) => refused(&(self.hide)(&reason)),
                (500 | 502 | 504, _) => self.checked(act, &asked, said(status, &body))?,
                _ if half_done
                    && self
                        .waits
                        .get(&(reply.place, index))
                        .is_none_or(|n| *n < WAITS)
                    && no_holder(status, &body) =>
                {
                    DirectorActionState::Asked
                }
                _ => not_pressed(&(self.hide)(&said(status, &body))),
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
        action: &DirectorAction,
    ) -> Result<(String, Option<Value>), String> {
        let key = || {
            let place = action.reply;
            format!("{}-{}-{}", place.seq, place.by, action.index)
        };
        let project = |repo: &str| {
            project_of(settings, repo)
                .map(|project| format!("/api/projects/{}", project.0))
                .ok_or_else(|| format!("No project works {repo}."))
        };
        let of_issue = |repo: &str, issue: IssueKey, what: &str| {
            project(repo).map(|project| format!("{project}/issues/{issue}/{what}"))
        };
        Ok(match &action.act {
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
            DirectorAct::Label { repo, issue, label } => (
                of_issue(repo, *issue, "state-label")?,
                Some(json!({ "label": label })),
            ),
            DirectorAct::Comment { repo, issue, text } => (
                of_issue(repo, *issue, "director-comment")?,
                Some(json!({ "key": key(), "text": text })),
            ),
            DirectorAct::Close {
                repo,
                issue,
                reason,
                other,
                why,
            } => {
                let mut body = json!({ "key": key(), "reason": reason });
                for (name, value) in [("other", other), ("why", why)] {
                    if let Some(value) = value {
                        body[name] = json!(value);
                    }
                }
                (of_issue(repo, *issue, "director-close")?, Some(body))
            }
            DirectorAct::Message { .. } | DirectorAct::Council { .. } => {
                return Err(NOT_A_PRESS.to_owned());
            }
            DirectorAct::QueueNote { repo, note } => (
                format!("{}/merge-queue/note", project(repo)?),
                Some(json!({ "reply": action.reply, "index": action.index, "note": note })),
            ),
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
            DirectorAct::Comment { .. }
            | DirectorAct::Close { .. }
            | DirectorAct::Message { .. }
            | DirectorAct::QueueNote { .. }
            | DirectorAct::Council { .. }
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
    act: &DirectorAct,
    results: &Results,
) -> Option<&'static str> {
    if reply.follow_up {
        Some(ONE_TURN)
    } else if settings.director.paused {
        Some(PAUSED)
    } else if results.acted_on_another(reply) {
        Some(OTHER_REPLY)
    } else {
        reply
            .decision
            .and_then(|place| outside(act, results.asked_at(place)))
    }
}

fn outside(act: &DirectorAct, asked: Option<&DirectorAction>) -> Option<&'static str> {
    let Some(DirectorAct::Council { issues, runs, .. }) = asked.map(|asked| &asked.act) else {
        return Some(NO_QUESTION);
    };
    let named = match act {
        DirectorAct::Retry { run }
        | DirectorAct::Resume { run, .. }
        | DirectorAct::Answer { run, .. }
        | DirectorAct::Stop { run } => runs.contains(run),
        DirectorAct::Label { repo, issue, .. }
        | DirectorAct::Comment { repo, issue, .. }
        | DirectorAct::Close { repo, issue, .. } => issues
            .iter()
            .any(|named| named.issue == *issue && named.repo.eq_ignore_ascii_case(repo)),
        DirectorAct::Message { .. }
        | DirectorAct::QueueNote { .. }
        | DirectorAct::Council { .. } => false,
        DirectorAct::NotTaken { .. } | DirectorAct::Unknown => true,
    };
    (!named).then_some(OUTSIDE)
}

pub fn project_of(settings: &SharedSettings, repo: &str) -> Option<ProjectId> {
    let watching = watched_on(settings, repo).map(|held| held.project);
    watching.or_else(|| {
        let named = settings.projects.iter().find(|project| {
            github_repo(&project.repo).is_some_and(|held| held.eq_ignore_ascii_case(repo))
        });
        named.map(|project| project.id)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Due {
    pub message: DirectorMessageId,
    pub follow_up: bool,
    pub decision: Option<CouncilPlace>,
}

impl Due {
    pub fn plain(message: DirectorMessageId) -> Self {
        Self {
            message,
            follow_up: false,
            decision: None,
        }
    }

    pub fn of(reply: &DirectorReply) -> Self {
        Self {
            message: reply.message,
            follow_up: reply.follow_up,
            decision: reply.decision,
        }
    }
}

pub fn next_turn(thread: &[FactoryBody], results: &Results) -> Option<Due> {
    turns_owed(replies(thread).collect(), results)
        .into_iter()
        .next()
}

pub(super) fn turns_owed(mut replies: Vec<&DirectorReply>, results: &Results) -> Vec<Due> {
    let had: HashSet<_> = replies.iter().map(|reply| Due::of(reply)).collect();
    replies.sort_by(|a, b| in_thread_order(&a.place, &b.place));
    let mut owed = Vec::new();
    for reply in replies {
        for (index, _, state) in results.each(reply) {
            if *state == DirectorActionState::Done && results.decided(reply, index).is_some() {
                owed.push(Due {
                    message: reply.message,
                    follow_up: false,
                    decision: Some(CouncilPlace {
                        reply: reply.place,
                        index,
                    }),
                });
            }
        }
        if results.wants_a_turn(reply) {
            owed.push(Due {
                follow_up: true,
                ..Due::of(reply)
            });
        }
    }
    owed.retain(|due| !had.contains(due));
    owed
}

pub fn working(thread: &[FactoryBody], results: &Results) -> bool {
    replies(thread).any(|reply| {
        results.each(reply).any(|(index, act, state)| {
            let waited_for = match act {
                DirectorAct::Message { .. } => results.held(reply, index).is_none(),
                DirectorAct::Council { .. } => false,
                _ => true,
            };
            !state.ended() && waited_for
        })
    })
}

fn replies(thread: &[FactoryBody]) -> impl Iterator<Item = &DirectorReply> {
    thread.iter().filter_map(|body| match body {
        FactoryBody::DirectorReply(reply) => Some(reply),
        _ => None,
    })
}

fn released(body: &Value) -> impl Iterator<Item = &str> {
    let issues = body.get("releases").and_then(Value::as_array);
    issues.into_iter().flatten().filter_map(Value::as_str)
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

fn no_holder(status: u16, body: &Value) -> bool {
    status == 503 || body.get("reason").and_then(Value::as_str) == Some(NO_LEASE)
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
