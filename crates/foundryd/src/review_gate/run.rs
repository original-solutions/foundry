use std::collections::BTreeSet;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::record::{ReviewChecked, ReviewPersona};
use futures::future::{BoxFuture, join_all, try_join_all};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use super::answer::{Checked, New, checker_answer, persona_answer};
use super::finding::{Earlier, Finding, State, ids_hold};
use super::mark::Mark;
use super::material::{Material, Words};
use super::patch::{Change, Heads};
use super::quote::Texts;
use super::rules::{Did, Held, How, Outcome, settle, wanted};
use super::score::score;
use crate::review_prompts::{Persona, Prompts};
use crate::seats::{FailedTurn, Look, Refused, SeatHost, Seats, Unsent};
use crate::secrets::redact;
use crate::sessions::message::Message;

pub(crate) const CHECKER: &str = "The checker";
pub(crate) const CHECKER_ID: &str = "checker";
pub(crate) const STOPPED: &str = "the review was stopped";
const STOP_LOOK: Duration = Duration::from_millis(500);
const LONGEST_REASON: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Opening {
    pub(crate) persona: String,
    pub(crate) name: String,
    pub(crate) panel: Vec<ReviewPersona>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Findings(u32),
    Checked(ReviewChecked),
}

impl Found {
    fn findings(found: &[Finding]) -> Self {
        Self::Findings(count(found.len()))
    }

    fn checked(new: &[New], earlier: &[Earlier], outcome: &Outcome) -> Self {
        let dropped = outcome
            .did
            .iter()
            .filter(|did| {
                did.left
                    .as_ref()
                    .is_some_and(|left| left.how == How::Dropped)
            })
            .count();
        let kept = outcome
            .open
            .iter()
            .filter(|held| earlier.iter().all(|one| one.id != held.id))
            .count();
        Self::Checked(ReviewChecked {
            kept: count(kept),
            joined: count(new.len().saturating_sub(kept + dropped)),
            dropped: count(dropped),
        })
    }
}

pub(crate) fn count(many: usize) -> u32 {
    u32::try_from(many).unwrap_or(u32::MAX)
}

pub(crate) trait ReviewHost: SeatHost<Start = Opening> {
    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>>;

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>>;

    fn idle(&self, session: SessionId) -> BoxFuture<'static, bool>;

    fn found(&self, session: SessionId, found: Found) -> BoxFuture<'static, ()>;
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Times {
    pub(crate) persona: Duration,
    pub(crate) checker: Duration,
    pub(crate) look_every: Duration,
    pub(crate) pause: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Times {
            persona: Duration::from_mins(12),
            checker: Duration::from_mins(8),
            look_every: Duration::from_secs(5),
            pause: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Raised {
    pub id: String,
    pub name: String,
    pub findings: Vec<Held>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Reviewed {
    pub personas: Vec<Raised>,
    pub checked: bool,
    pub did: Vec<Did>,
    pub open: Vec<Held>,
    pub fixed: Vec<Held>,
    pub binary: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Earlier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ran: String,
    pub score: u8,
}

const OTHERS_RAN: &str = "the personas or their prompts are not those of the last review";

pub(crate) struct Asked<'a> {
    pub(crate) workspace: WorkspaceId,
    pub(crate) checkout: &'a Path,
    pub(crate) copies: &'a Path,
    pub(crate) heads: Heads<'a>,
    pub(crate) words: Words,
    pub(crate) earlier: Vec<Earlier>,
    pub(crate) prompts: Prompts,
    pub(crate) last_ran: Option<String>,
    pub(crate) times: Times,
}

fn texts_ran(prompts: &Prompts, personas: &[Persona]) -> String {
    let texts = serde_json::json!([prompts.shared, prompts.checker, personas]);
    crate::factory::text::sha256(&texts.to_string())
}

pub(crate) async fn review<H: ReviewHost>(
    host: H,
    asked: Asked<'_>,
    stopped: &Arc<AtomicBool>,
) -> Result<Reviewed, String> {
    asked.prompts.ask_for_answers()?;
    ids_hold(&asked.earlier)?;
    let read = async {
        let change = Change::read(asked.copies, asked.checkout, asked.heads).await?;
        let earlier = change.moved(asked.earlier).await;
        Ok((change, earlier))
    };
    let (change, earlier) = unless_stopped(stopped, read)
        .await
        .map_err(|why: String| redact(&why))?;
    let personas = asked.prompts.for_repo(change.rules.as_deref())?;
    let mut material = Material::of(&change, asked.words, earlier);
    let ran = texts_ran(&asked.prompts, &personas);
    if material.since.is_some() && asked.last_ran.is_some_and(|last| last != ran) {
        material.since = None;
        material.whole = Some(OTHERS_RAN.to_owned());
    }
    let issue = material.issue_texts();
    let review = Review {
        workspace: asked.workspace,
        material,
        personas,
        prompts: asked.prompts,
        times: asked.times,
    };
    let texts = |paths: BTreeSet<String>| async move { change.texts(&paths, issue).await };
    review.run(host, texts, stopped).await
}

pub(crate) struct Review {
    pub(crate) workspace: WorkspaceId,
    pub(crate) material: Material,
    pub(crate) personas: Vec<Persona>,
    pub(crate) prompts: Prompts,
    pub(crate) times: Times,
}

impl Review {
    pub(crate) async fn run<H, F, T>(
        self,
        host: H,
        texts: F,
        stopped: &Arc<AtomicBool>,
    ) -> Result<Reviewed, String>
    where
        H: ReviewHost,
        F: FnOnce(BTreeSet<String>) -> T,
        T: Future<Output = Result<Texts, String>>,
    {
        let mark = self.material.mark(&self.prompts, &self.personas);
        let run = Run {
            seats: Seats::new(host, STOPPED),
            workspace: self.workspace,
            panel: self
                .personas
                .iter()
                .map(|one| ReviewPersona {
                    id: one.id.clone(),
                    name: one.name.clone(),
                })
                .collect(),
            mark,
            times: self.times,
            stopped: stopped.clone(),
        };
        let reviewed = unless_stopped(stopped, run.whole(&self, texts)).await;
        run.seats.close().await;
        reviewed
            .and_then(|reviewed| without_secrets(&reviewed))
            .map_err(|why| redact(&why))
    }
}

async fn unless_stopped<T>(
    stopped: &Arc<AtomicBool>,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let stop = async {
        while !stopped.load(Ordering::SeqCst) {
            tokio::time::sleep(STOP_LOOK).await;
        }
    };
    tokio::select! {
        biased;
        () = stop => Err(STOPPED.to_owned()),
        done = work => done,
    }
}

struct Seat {
    session: SessionId,
    turn: u64,
    deadline: Instant,
}

struct Task<'a, R> {
    id: &'a str,
    who: &'a str,
    first: Message,
    limit: Duration,
    read: R,
}

enum Came<T> {
    Answer(T),
    Unreadable(String),
    Failed(String),
    Gone,
    Late,
}

struct Run<H: ReviewHost> {
    seats: Seats<H>,
    workspace: WorkspaceId,
    panel: Vec<ReviewPersona>,
    mark: Mark,
    times: Times,
    stopped: Arc<AtomicBool>,
}

impl<H: ReviewHost> Run<H> {
    async fn whole<F, T>(&self, review: &Review, texts: F) -> Result<Reviewed, String>
    where
        F: FnOnce(BTreeSet<String>) -> T,
        T: Future<Output = Result<Texts, String>>,
    {
        let material = &review.material;
        let tasks: Vec<_> = review
            .personas
            .iter()
            .map(|persona| Task {
                id: persona.id.as_str(),
                who: persona.name.as_str(),
                first: material.for_persona(&self.mark, &review.prompts.shared, persona),
                limit: self.times.persona,
                read: |text: &str| persona_answer(&self.mark, text),
            })
            .collect();
        let opened = join_all(tasks.iter().map(|task| self.open(task))).await;
        let host = self.seats.host();
        let first = try_join_all(tasks.iter().zip(opened).map(|(task, opened)| async move {
            let (seat, findings) = self.answer(task, opened).await?;
            let found = Found::findings(&findings);
            host.found(seat.session, found).await;
            Ok::<_, String>((seat, findings, found))
        }))
        .await?;
        let found = try_join_all(tasks.iter().zip(first).map(
            |(task, (seat, findings, before))| async move {
                let session = seat.session;
                let findings = self.last(task, seat, findings).await?;
                let found = Found::findings(&findings);
                if found != before {
                    host.found(session, found).await;
                }
                Ok::<_, String>(findings)
            },
        ))
        .await?;
        let (personas, new) = numbered(&review.personas, found);
        let earlier = &material.earlier;
        let checked = !new.is_empty() || earlier.iter().any(|one| one.state == State::Open);
        let (answer, texts, checker) = if checked {
            let task = Task {
                id: CHECKER_ID,
                who: CHECKER,
                first: material.for_checker(&self.mark, &review.prompts.checker, &new),
                limit: self.times.checker,
                read: |text: &str| checker_answer(&self.mark, text, &new, earlier),
            };
            let opened = self.open(&task).await;
            let (seat, answer) = self.answer(&task, opened).await?;
            let session = seat.session;
            let answer = self.last(&task, seat, answer).await?;
            let texts = texts(wanted(&answer)).await?;
            (answer, texts, Some(session))
        } else {
            (Checked::default(), Texts::default(), None)
        };
        let outcome = settle(&answer, &new, earlier, &texts);
        if let Some(session) = checker {
            host.found(session, Found::checked(&new, earlier, &outcome))
                .await;
        }
        Ok(Reviewed {
            personas,
            checked,
            score: score(outcome.open.iter().map(|one| one.finding.severity)),
            did: outcome.did,
            open: outcome.open,
            fixed: outcome.fixed,
            binary: material.binary.clone(),
            earlier: earlier.clone(),
            whole: material.whole.clone(),
            ran: texts_ran(&review.prompts, &review.personas),
        })
    }

    async fn open<R>(&self, task: &Task<'_, R>) -> Result<Seat, String> {
        let session = self
            .seats
            .open(
                self.workspace,
                Opening {
                    persona: task.id.to_owned(),
                    name: task.who.to_owned(),
                    panel: self.panel.clone(),
                },
                task.first.clone(),
                &self.stopped,
            )
            .await
            .map_err(|refused| match refused {
                Refused::Account(why) | Refused::Other(why) => {
                    format!("its session could not start: {why}")
                }
            })?;
        Ok(Seat {
            session,
            turn: 0,
            deadline: Instant::now() + task.limit,
        })
    }

    async fn answer<T, R>(
        &self,
        task: &Task<'_, R>,
        mut opened: Result<Seat, String>,
    ) -> Result<(Seat, T), String>
    where
        R: Fn(&str) -> Result<T, String>,
    {
        let mut last = false;
        loop {
            let (why, next) = match opened {
                Err(why) => (why, Next::AfterAPause),
                Ok(mut seat) => match self.come(&mut seat, &task.read, None).await {
                    Came::Answer(answer) => return Ok((seat, answer)),
                    Came::Unreadable(why) => {
                        let why = short(&why);
                        (
                            format!("its answer could not be read: {why}"),
                            Next::Ask(seat, format!("Your answer could not be read: {why}.")),
                        )
                    }
                    Came::Failed(why) => (
                        format!("its turn failed: {}", short(&why)),
                        Next::AskAfterAPause(seat),
                    ),
                    Came::Gone => (
                        "its session ended before it answered".to_owned(),
                        Next::Anew(seat),
                    ),
                    Came::Late => (
                        format!("it gave no answer in {} minutes", task.limit.as_secs() / 60),
                        Next::Anew(seat),
                    ),
                },
            };
            if last {
                return Err(format!("{}: {why}", task.who));
            }
            last = true;
            let (seat, says) = match next {
                Next::AfterAPause => {
                    tokio::time::sleep(self.times.pause).await;
                    opened = self.open(task).await;
                    continue;
                }
                Next::Anew(seat) => {
                    opened = self.anew(task, &seat).await;
                    continue;
                }
                Next::Ask(seat, says) => (seat, says),
                Next::AskAfterAPause(seat) => {
                    tokio::time::sleep(self.times.pause).await;
                    (seat, "Your last turn was cut off.".to_owned())
                }
            };
            opened = match self
                .seats
                .host()
                .send(seat.session, self.again(&says))
                .await
            {
                Ok(()) => Ok(Seat {
                    deadline: Instant::now() + task.limit,
                    ..seat
                }),
                Err(Unsent::Busy) => {
                    last = false;
                    Ok(seat)
                }
                Err(Unsent::Gone | Unsent::Failed(_)) => self.anew(task, &seat).await,
            };
        }
    }

    async fn anew<R>(&self, task: &Task<'_, R>, old: &Seat) -> Result<Seat, String> {
        self.seats.end(old.session).await;
        self.open(task).await
    }

    fn again(&self, says: &str) -> Message {
        let mark = &self.mark;
        Message {
            line: format!(
                "{says} Do your task and give your whole answer: one JSON object, in the form your \
                 task asks for, between <answer-{mark}> and </answer-{mark}>, with nothing after it."
            ),
            body: None,
        }
    }

    async fn last<T, R>(&self, task: &Task<'_, R>, mut seat: Seat, answer: T) -> Result<T, String>
    where
        R: Fn(&str) -> Result<T, String>,
    {
        match self.come(&mut seat, &task.read, Some(answer)).await {
            Came::Answer(answer) => Ok(answer),
            _ => Err(format!("{}: its answer was lost", task.who)),
        }
    }

    async fn come<T, R>(&self, seat: &mut Seat, read: &R, held: Option<T>) -> Came<T>
    where
        R: Fn(&str) -> Result<T, String>,
    {
        let host = self.seats.host();
        let mut held = held.map(Came::Answer);
        loop {
            let idle = host.idle(seat.session).await;
            let gone = loop {
                let came = match host.look(seat.session, seat.turn + 1).await {
                    Ok(Look::Running) => break false,
                    Ok(Look::Gone) => break true,
                    Ok(Look::Ended(text)) => match read(&text) {
                        Ok(answer) => Came::Answer(answer),
                        Err(why) => Came::Unreadable(why),
                    },
                    Err(FailedTurn(why)) => Came::Failed(why),
                };
                seat.turn += 1;
                if matches!(came, Came::Answer(_)) || !matches!(held, Some(Came::Answer(_))) {
                    held = Some(came);
                }
            };
            if idle || gone {
                if let Some(came) = held {
                    return came;
                }
                if gone {
                    return Came::Gone;
                }
            }
            let now = Instant::now();
            if now >= seat.deadline {
                return match held {
                    Some(Came::Answer(answer)) => Came::Answer(answer),
                    _ => Came::Late,
                };
            }
            tokio::time::sleep_until(seat.deadline.min(now + self.times.look_every)).await;
        }
    }
}

enum Next {
    AfterAPause,
    Anew(Seat),
    Ask(Seat, String),
    AskAfterAPause(Seat),
}

fn short(why: &str) -> String {
    let why: String = redact(why)
        .chars()
        .map(|one| if one.is_control() { ' ' } else { one })
        .collect();
    let why = why.trim().trim_end_matches('.');
    match why.char_indices().nth(LONGEST_REASON) {
        Some((at, _)) => format!("{}…", &why[..at]),
        None => why.to_owned(),
    }
}

fn numbered(personas: &[Persona], found: Vec<Vec<Finding>>) -> (Vec<Raised>, Vec<New>) {
    let mut new: Vec<New> = Vec::new();
    let raised = personas
        .iter()
        .zip(found)
        .map(|(persona, findings)| {
            let from = new.len();
            for mut finding in findings {
                finding.personas = vec![persona.name.clone()];
                let id = format!("n{}", new.len() + 1);
                new.push(New { id, finding });
            }
            Raised {
                id: persona.id.clone(),
                name: persona.name.clone(),
                findings: new[from..]
                    .iter()
                    .map(|one| Held {
                        id: one.id.clone(),
                        finding: one.finding.clone(),
                    })
                    .collect(),
            }
        })
        .collect();
    (raised, new)
}

fn without_secrets(reviewed: &Reviewed) -> Result<Reviewed, String> {
    let mut value = serde_json::to_value(reviewed).map_err(|error| error.to_string())?;
    hide(&mut value);
    serde_json::from_value(value)
        .map_err(|_| "a finding could not be told without the secret in it".to_owned())
}

fn hide(value: &mut Value) {
    match value {
        Value::String(text) => *text = redact(text),
        Value::Array(all) => all.iter_mut().for_each(hide),
        Value::Object(all) => all.values_mut().for_each(hide),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}
