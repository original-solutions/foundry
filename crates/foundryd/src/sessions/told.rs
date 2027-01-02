use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::ids::{SessionId, TerminalId};
use foundry_proto::state::SessionState;
use serde::{Deserialize, Serialize};

use super::factory::{MarkKind, folder, remove_folder};
use super::state::Hook;
use super::turns::{Hider, write_text};
use super::{Inner, Live, SessionError, Sessions, blocking, claude, lock};
use crate::tail::tail_bytes;
use crate::terminals::Held;

const TOLD: &str = "told";

const ANSWER_LIMIT: usize = 16 * 1024;

const TAKEN_WITHIN: Duration = Duration::from_secs(60);

const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

const TAKEN_AT_ALL_WITHIN: Duration = Duration::from_secs(30 * 60);

const ENDED: &str = "That session has ended.";
const ANOTHER_PROMPT: &str =
    "Another prompt came before the message's turn ended, so its answer cannot be told apart.";
const NOT_TAKEN: &str = "The message was typed, but the session did not take it as a prompt.";
const ENDED_UNTAKEN: &str = "The session ended before it took the message.";
const ENDED_UNANSWERED: &str = "The session ended before it answered.";
const HALF_TYPED: &str = "A person has typed into the session and not sent it yet.";
const NOT_A_PROMPT: &str =
    "A person sent the session a line it has not taken as a prompt, such as a slash command.";
const QUEUED: &str = "A line sent to the session may still be waiting for its turn.";
const UNSEEN: &str = "Foundry cannot tell whether a line is half typed in the session. The next prompt typed in it settles that.";
const NOT_READY: &str = "The session is still starting.";
const ONE_AT_A_TIME: &str = "The session has not taken an earlier message yet.";
const NOT_A_KEY: &str = "The message has no usable key.";
const REVIEW: &str = "That is a review session. No message reaches it.";
const RESUMED_GATE: &str = "That is a gate session a person resumed. No message reaches it.";
const COUNCIL: &str = "That is a council session. No message reaches it.";
const RULING: &str = "That is a ruling session. No message reaches it.";
const RELEASE_MANAGER: &str = "That is a Release Manager session. No message reaches it.";
const DIRECTORS_OWN: &str = "That is one of the Director's own sessions. No message reaches it.";
const UNKNOWN_KIND: &str = "Foundry cannot tell what that session is for. No message reaches it.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tell {
    pub key: String,
    pub session: SessionId,
    pub text: String,
    pub answer: bool,
    pub send: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Waiting(String),
    Typed,
    Sent,
    Answered(String),
    Refused(String),
    Dropped,
    Unsure(String),
}

impl Heard {
    fn waiting(reason: &str) -> Self {
        Self::Waiting(reason.to_owned())
    }

    fn refused(reason: &str) -> Self {
        Self::Refused(reason.to_owned())
    }

    fn unsure(reason: &str) -> Self {
        Self::Unsure(reason.to_owned())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    at: u64,
    wants: bool,
    before: u64,
    prompts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    dropped: bool,
}

impl Told {
    fn is_open(&self) -> bool {
        !self.dropped
            && (self.prompts == 0 || (self.wants && self.prompts == 1 && self.answer.is_none()))
    }

    fn is_untaken(&self, now: u64) -> bool {
        !self.dropped && self.prompts == 0 && !self.is_past(TAKEN_WITHIN, now)
    }

    fn is_past(&self, limit: Duration, now: u64) -> bool {
        u128::from(now.saturating_sub(self.at)) >= limit.as_millis()
    }

    fn turn_ended(&mut self, said: &str) {
        if self.prompts == 1 {
            self.answer = Some(said.to_owned());
        }
    }

    fn heard(&self, state: Option<SessionState>, now: u64) -> Heard {
        if self.dropped {
            return Heard::Dropped;
        }
        if let Some(answer) = &self.answer {
            return Heard::Answered(answer.clone());
        }
        if self.wants && self.prompts > 1 {
            return Heard::unsure(ANOTHER_PROMPT);
        }
        match (self.prompts > 0, state) {
            (true, None) if self.wants => Heard::unsure(ENDED_UNANSWERED),
            (true, _) => Heard::Sent,
            (false, None) => Heard::unsure(ENDED_UNTAKEN),
            (false, Some(state)) => {
                let limit = match state {
                    SessionState::Idle => TAKEN_WITHIN,
                    _ => TAKEN_AT_ALL_WITHIN,
                };
                match self.is_past(limit, now) {
                    true => Heard::unsure(NOT_TAKEN),
                    false => Heard::Typed,
                }
            }
        }
    }
}

pub(super) enum Heeded {
    Prompt,
    TurnEnd(String),
}

impl Heeded {
    pub(super) fn of(
        hook: Hook,
        text: &str,
        api_error: Option<&str>,
        notice: bool,
    ) -> Option<Self> {
        match hook {
            Hook::UserPromptSubmit if !notice => Some(Self::Prompt),
            Hook::Stop | Hook::StopAwaitingBackground | Hook::StopFailure => {
                Some(Self::TurnEnd(match (text.trim(), api_error) {
                    ("", Some(error)) => format!("The turn ended with an error: {error}"),
                    ("", None) => "The turn ended with no text.".to_owned(),
                    _ => text.to_owned(),
                }))
            }
            _ => None,
        }
    }
}

fn is_a_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn file(home: &Path, key: &str) -> PathBuf {
    home.join(format!("{key}.json"))
}

fn io(path: &Path, step: &str) -> impl FnOnce(std::io::Error) -> SessionError {
    let what = format!("{}: {step}", path.display());
    move |source| SessionError::Io { what, source }
}

fn read(path: &Path) -> Result<Option<Told>, SessionError> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| io(path, "read the message's record")(error.into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(path, "read the message's record")(error)),
    }
}

fn write(home: &Path, key: &str, told: &Told) -> Result<(), SessionError> {
    claude::private_dir(home)?;
    let path = file(home, key);
    let text = serde_json::to_string(told)
        .map_err(|error| io(&path, "write the message's record")(error.into()))?;
    write_text(&path, &text)
}

fn all(home: &Path) -> Result<Vec<(String, Told)>, SessionError> {
    let entries = match std::fs::read_dir(home) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io(home, "list the messages' records")(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let name = entry
            .map_err(io(home, "list the messages' records"))?
            .file_name();
        let Some(key) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        match read(&file(home, key)) {
            Ok(Some(told)) => found.push((key.to_owned(), told)),
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "a message's record is passed over"),
        }
    }
    Ok(found)
}

fn note(home: &Path, change: impl Fn(&mut Told)) -> Result<(), SessionError> {
    for (key, told) in all(home)?.into_iter().filter(|(_, told)| told.is_open()) {
        let mut next = told.clone();
        change(&mut next);
        if next != told {
            write(home, &key, &next)?;
        }
    }
    Ok(())
}

pub(super) fn remove(dir: &Path, session: SessionId) {
    let home = folder(dir, session);
    if home.join(TOLD).is_dir()
        && let Err(error) = remove_folder(&home)
    {
        tracing::warn!(%session, %error, "an expired session's folder was not removed");
    }
}

pub(super) fn holds_open(dir: &Path, session: SessionId, now: u64) -> bool {
    all(&folder(dir, session).join(TOLD)).map_or(true, |found| {
        found.iter().any(|(_, told)| !told.is_past(KEPT_FOR, now))
    })
}

#[cfg(test)]
pub(super) fn answered_at(dir: &Path, session: SessionId, at: u64) {
    let told = Told {
        at,
        wants: true,
        prompts: 1,
        answer: Some("Port 7000.".into()),
        ..Told::default()
    };
    write(&folder(dir, session).join(TOLD), "key", &told).unwrap();
}

fn half_typed(held: Held) -> &'static str {
    match held {
        Held::Sent => NOT_A_PROMPT,
        Held::Unseen => UNSEEN,
        Held::Clear => QUEUED,
        Held::Typed | Held::SentThenTyped => HALF_TYPED,
    }
}

fn kept(hider: &Hider, text: &str) -> String {
    tail_bytes(&hider.hide(text), ANSWER_LIMIT).to_owned()
}

fn not_idle(state: SessionState) -> &'static str {
    match state {
        SessionState::Starting => NOT_READY,
        SessionState::WaitingForYou => "The session is waiting for a person.",
        SessionState::Stuck => "The session is stuck.",
        _ => "The session is working.",
    }
}

impl Inner {
    fn told(&self, session: SessionId) -> PathBuf {
        folder(&self.dir, session).join(TOLD)
    }

    pub(super) fn hider_of(&self, live: &Live) -> Hider {
        live.given
            .iter()
            .chain(&live.also_hide)
            .cloned()
            .fold(self.hider().also(live.token.clone()), Hider::also)
    }

    pub(super) async fn heed(&self, live: &Arc<Live>, heeded: &Heeded) -> Result<(), SessionError> {
        let _body = live.body.lock().await;
        if !self.is_live(live) {
            return Ok(());
        }
        let (home, hider) = (self.told(live.id), self.hider_of(live));
        let ended = match heeded {
            Heeded::Prompt => None,
            Heeded::TurnEnd(text) => Some(text.clone()),
        };
        blocking(move || match ended {
            None => note(&home, |told| told.prompts += 1),
            Some(text) => note(&home, |told| told.turn_ended(&kept(&hider, &text))),
        })
        .await?
    }

    pub(super) async fn heed_journal(
        &self,
        live: &Arc<Live>,
        prompts: u64,
        turns: Vec<(u64, String)>,
    ) -> Result<(), SessionError> {
        let (home, hider) = (self.told(live.id), self.hider_of(live));
        blocking(move || {
            note(&home, |told| {
                told.prompts = prompts.saturating_sub(told.before);
                if told.wants
                    && let Some((_, text)) = turns.iter().find(|(at, _)| *at == told.before + 1)
                {
                    told.answer = Some(kept(&hider, text));
                }
            })
        })
        .await?
    }

    async fn why_held(&self, terminal: TerminalId) -> &'static str {
        match self.terminals.held_by(terminal).await {
            Ok(Some(held)) => half_typed(held),
            Ok(None) | Err(_) => "",
        }
    }

    fn untellable(&self, session: SessionId) -> Option<&'static str> {
        let state = lock(&self.factory);
        if state.seats.contains_key(&session) {
            return Some(COUNCIL);
        }
        match state.marks.get(&session)?.kind {
            Some(MarkKind::Build | MarkKind::Gate) => None,
            Some(MarkKind::Review | MarkKind::ReviewSeat) => Some(REVIEW),
            Some(MarkKind::ResumedGate) => Some(RESUMED_GATE),
            Some(MarkKind::Ruling) => Some(RULING),
            Some(MarkKind::ReleaseManager) => Some(RELEASE_MANAGER),
            Some(MarkKind::Draft | MarkKind::HandOff | MarkKind::Conversation) => {
                Some(DIRECTORS_OWN)
            }
            None => Some(UNKNOWN_KIND),
        }
    }

    async fn tell(&self, ask: Tell) -> Result<Heard, SessionError> {
        if !is_a_key(&ask.key) {
            return Ok(Heard::refused(NOT_A_KEY));
        }
        let (home, now) = (self.told(ask.session), self.wall_now());
        let live = self.live(ask.session);
        let body = match &live {
            Some(live) => Some(live.body.lock().await),
            None => None,
        };
        let held = live
            .as_ref()
            .zip(body)
            .filter(|(live, _)| self.is_live(live));
        let (at, key) = (home.clone(), ask.key.clone());
        let told = blocking(move || Ok::<_, SessionError>((read(&file(&at, &key))?, all(&at)?)));
        let (told, others) = told.await??;
        let state = held.as_ref().map(|(_, body)| body.state);
        if let Some(told) = told {
            return Ok(told.heard(state.filter(|state| !state.is_ended()), now));
        }
        let Some((live, body)) = held.filter(|(_, body)| !body.state.is_ended()) else {
            return Ok(Heard::refused(ENDED));
        };
        if let Some(reason) = self.untellable(ask.session) {
            return Ok(Heard::refused(reason));
        }
        let fresh = Told {
            at: now,
            wants: ask.answer,
            ..Told::default()
        };
        if !ask.send {
            let dropped = Told {
                dropped: true,
                ..fresh
            };
            blocking(move || write(&home, &ask.key, &dropped)).await??;
            return Ok(Heard::waiting(match body.state {
                SessionState::Idle => self.why_held(body.terminal).await,
                state => not_idle(state),
            }));
        }
        if body.state != SessionState::Idle {
            return Ok(Heard::waiting(not_idle(body.state)));
        }
        if live.first_pending.load(Ordering::Acquire) {
            return Ok(Heard::waiting(NOT_READY));
        }
        if others.iter().any(|(_, told)| told.is_untaken(now)) {
            return Ok(Heard::waiting(ONE_AT_A_TIME));
        }
        let Some(before) = live
            .journal
            .as_ref()
            .map_or(Some(0), |journal| journal.prompts())
        else {
            return Ok(Heard::waiting(NOT_READY));
        };
        let claim = match self.terminals.claim(body.terminal).await {
            Ok(Some(claim)) => claim,
            Ok(None) => return Ok(Heard::waiting(self.why_held(body.terminal).await)),
            Err(error) => {
                return Ok(Heard::Waiting(format!(
                    "The message was not typed: {error}."
                )));
            }
        };
        let hider = self.hider();
        let written = Told { before, ..fresh };
        let text = blocking(move || {
            let text = hider.hide_body(&ask.text)?;
            write(&home, &ask.key, &written).map(|()| text)
        });
        let text = match text.await? {
            Ok(text) => text,
            Err(error) => {
                return Ok(Heard::Waiting(format!(
                    "The message was not typed: {error}."
                )));
            }
        };
        Ok(
            match claim.send(Bytes::from(claude::typed_prompt(&text))).await {
                Ok(()) => Heard::Typed,
                Err(error) => {
                    Heard::Unsure(format!("The message may not have been typed: {error}."))
                }
            },
        )
    }
}

impl Sessions {
    pub async fn tell(&self, ask: Tell) -> Result<Heard, SessionError> {
        self.inner.tell(ask).await
    }
}

#[cfg(test)]
#[path = "told_tests.rs"]
mod tests;
