//! Each turn's final message on disk, and `session_turn`.
//!
//! For a factory session, a `Stop` writes `turns/<n>.txt` in the session's folder and only then
//! the session's `session_turn` record with turn `n`, so a reader who sees the number finds the
//! file. A `UserPromptSubmit` adds one to the prompt count and takes the question away; a
//! `Notification` that makes the session wait writes `question.txt`. A `PermissionRequest`
//! writes what it asks about to `asked.txt`, which the question names when the dialog shows
//! after all; the `PreToolUse` of another call, a prompt, a `Stop` and that question take
//! it away. A session keeps the counts it `want`s in memory, and the counts its record holds as
//! `stored`; both are read from the store when the daemon has not seen the session since it
//! started.
//!
//! A hook is applied in steps. [`Inner::prepare`] does what must happen once: it writes the
//! file, then a small `counts` file holding the counts the session wants, then changes `want`
//! in memory. A failure of it changes nothing in memory, so it can be run again. The hook then
//! applies the state, and [`Inner::flush`], which can run any number of times, writes the
//! record when `want` differs from `stored`. The sweeper flushes a session whose record is
//! still behind, live or ended, so a record that failed past the hook's retries is stored
//! later. The `counts` file keeps what is wanted across a restart: a daemon that takes the
//! session up reads it back and the sweeper flushes it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use foundry_proto::factory::{FactoryBody, Provider, SessionTurn};
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::Session;
use foundry_proto::state::SessionState;
use foundry_proto::units::EpochMs;

use super::state::next_state;
use super::state::{Event, Hook};
use super::{Inner, Live, SessionError, Sessions, blocking, claude, factory, lock, ran};
use crate::secrets::Secrets;

/// The folder in a session's folder that holds a file per turn.
const TURNS: &str = "turns";

/// The file in a session's folder that holds the newest question.
const QUESTION: &str = "question.txt";

/// The file in a session's folder that holds what the newest permission request asked about,
/// until the dialog shows, another call starts, a prompt comes or the turn ends.
const ASKED: &str = "asked.txt";

/// The file in a session's folder that holds the counts it wants.
const COUNTS: &str = "counts";

/// What replaces a secret in what is kept on disk.
const HIDDEN: &str = "***";

/// A turn's final message and the question that waits, as [`Sessions::turn_text`] gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnText {
    /// The turn's whole final message, with known secrets hidden. Empty for turn 0.
    pub message: String,
    /// The newest question, asked since the last prompt: only a prompt clears it.
    pub question: Option<String>,
    pub api_error: Option<String>,
}

/// The numbers a `session_turn` record holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// The newest turn's number.
    pub turn: u64,
    /// How many prompts were submitted.
    pub prompts: u64,
    /// Whether a question was asked since the last prompt. Only a prompt clears it.
    pub question: bool,
}

impl Counts {
    /// The counts after a turn ends.
    pub fn after_stop(self) -> Counts {
        Counts {
            turn: self.turn + 1,
            ..self
        }
    }

    /// The counts after a prompt is submitted: one more, and no question waits.
    pub fn after_prompt(self) -> Counts {
        Counts {
            prompts: self.prompts + 1,
            question: false,
            ..self
        }
    }

    /// The counts after the session asked a question.
    pub fn after_question(self) -> Counts {
        Counts {
            question: true,
            ..self
        }
    }

    /// The counts as the `counts` file holds them: turn, prompts and 0 or 1, in one line.
    pub fn to_text(self) -> String {
        format!("{} {} {}", self.turn, self.prompts, u8::from(self.question))
    }

    /// The counts a `counts` file holds, or `None` for anything else.
    pub fn parse(text: &str) -> Option<Counts> {
        let mut words = text.lines().next()?.split_whitespace();
        let (turn, prompts, question) = (words.next()?, words.next()?, words.next()?);
        if words.next().is_some() {
            return None;
        }
        Some(Counts {
            turn: turn.parse().ok()?,
            prompts: prompts.parse().ok()?,
            question: match question {
                "0" => false,
                "1" => true,
                _ => return None,
            },
        })
    }

    /// Whether these counts, from the `counts` file, are newer than `stored`, those of the
    /// record: they differ and neither number is behind.
    pub fn is_ahead_of(self, stored: Counts) -> bool {
        self != stored && self.turn >= stored.turn && self.prompts >= stored.prompts
    }
}

/// What a session's record holds, and what it should hold once its hooks are flushed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Tally {
    /// The counts after every hook prepared so far.
    pub want: Counts,
    /// The counts of the newest record written.
    pub stored: Counts,
}

/// The file that holds turn `turn`'s message, in the session's `folder`.
pub(super) fn turn_file(folder: &Path, turn: u64) -> PathBuf {
    folder.join(TURNS).join(format!("{turn}.txt"))
}

fn error_file(folder: &Path, turn: u64) -> PathBuf {
    folder.join(TURNS).join(format!("{turn}.error"))
}

/// The file that holds the counts the session wants, in the session's `folder`.
pub(super) fn counts_file(folder: &Path) -> PathBuf {
    folder.join(COUNTS)
}

/// Removes the file at `path`, `what` naming it in an error. A file that is not there is no
/// error.
async fn remove(path: PathBuf, what: &str) -> Result<(), SessionError> {
    blocking(move || match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    })
    .await?
    .map_err(|source| SessionError::Io {
        what: format!("{what}: remove it"),
        source,
    })
}

/// The file that holds what the newest permission request asked about, in the session's
/// `folder`.
fn asked_file(folder: &Path) -> PathBuf {
    folder.join(ASKED)
}

/// What the asked file at `path` holds, `None` when it is not there or empty. Any other failure
/// to read it is logged for session `id` and also gives `None`: the question still goes out,
/// only without the call it names.
async fn read_asked(id: SessionId, path: PathBuf) -> Result<Option<String>, SessionError> {
    let kept = match blocking(move || std::fs::read_to_string(path)).await? {
        Ok(kept) => Some(kept),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(session = %id, %error, "the asked file: read it");
            None
        }
    };
    Ok(kept.filter(|kept| !kept.is_empty()))
}

/// The file that holds the newest question, in the session's `folder`.
pub(super) fn question_file(folder: &Path) -> PathBuf {
    folder.join(QUESTION)
}

/// `text` with each non-empty one of `secrets` hidden.
pub(super) fn hide_each(text: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(text.to_owned(), |text, secret| text.replace(secret, HIDDEN))
}

/// Writes `text` to `path`, whole or not at all: to `<path>.new` first, readable by this user
/// only, in a folder that is too, and then over `path`. A `.new` file left by an earlier try is
/// removed first.
pub(super) fn write_text(path: &Path, text: &str) -> Result<(), SessionError> {
    let mut name = path.as_os_str().to_owned();
    name.push(".new");
    let new = PathBuf::from(name);
    match std::fs::remove_file(&new) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(SessionError::Io {
                what: format!("{}: remove the old file", new.display()),
                source,
            });
        }
    }
    claude::write_new_private(&new, text.as_bytes())?;
    std::fs::rename(&new, path).map_err(|source| SessionError::Io {
        what: format!("{}: put the file in place", path.display()),
        source,
    })
}

/// Hides secrets in what is kept on disk: the gateway key and the live sessions' tokens, then
/// what [`crate::secrets::hide_known`] hides. It reads the secret store, so it runs on the
/// blocking pool.
pub(super) struct Hider {
    pub(super) memory: Vec<String>,
    pub(super) secrets: Option<Arc<dyn Secrets>>,
}

impl Hider {
    /// Hides `secret` too, a token that is not yet in the live sessions.
    pub fn also(mut self, secret: String) -> Self {
        self.memory.push(secret);
        self
    }

    /// `text`, a message's body, hidden. A body is input the caller expects delivered, so
    /// unlike [`Hider::hide`] this never gives the placeholder: with no secret store, or one
    /// that cannot be read, it is an error and nothing is to be written. The store is read once,
    /// by [`crate::secrets::hide_known`], which exposes no way to hide with values read
    /// elsewhere; an unreadable store shows as its placeholder in the result, and is checked
    /// for there.
    pub fn hide_body(&self, text: &str) -> Result<String, SessionError> {
        if self.secrets.is_none() {
            return Err(SessionError::SecretsUnreadable);
        }
        crate::secrets::if_read(text, self.hide(text)).ok_or(SessionError::SecretsUnreadable)
    }

    /// `text` as it is kept on disk. With no secret store, none of it is kept.
    pub fn hide(&self, text: &str) -> String {
        let Some(secrets) = &self.secrets else {
            return crate::secrets::HIDDEN_UNREADABLE.to_owned();
        };
        let known: Vec<&str> = self.memory.iter().map(String::as_str).collect();
        crate::secrets::hide_known(&hide_each(text, &known), secrets.as_ref())
    }
}

impl Sessions {
    /// Turn `turn`'s final message of factory session `session`, and the question that waits.
    /// `None` when this daemon knows no such factory session, or when a turn from 1 up has no
    /// readable file, as when its folder is gone. Turn 0 has an empty message.
    pub async fn turn_text(&self, session: SessionId, turn: u64) -> Option<TurnText> {
        lock(&self.inner.factory).marks.get(&session)?;
        let folder = factory::folder(&self.inner.dir, session);
        blocking(move || {
            let (message, api_error) = if turn == 0 {
                (String::new(), None)
            } else {
                let api_error = match std::fs::read_to_string(error_file(&folder, turn)) {
                    Ok(error) => Some(error),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(_) => return None,
                };
                (
                    std::fs::read_to_string(turn_file(&folder, turn)).ok()?,
                    api_error,
                )
            };
            let question = std::fs::read_to_string(question_file(&folder)).ok();
            Some(TurnText {
                message,
                question,
                api_error,
            })
        })
        .await
        .ok()
        .flatten()
    }
}

impl Inner {
    /// Every live session's hook token and what it was given: its gateway key and, on a
    /// factory session, `GH_TOKEN`.
    pub(super) fn live_secrets(&self) -> Vec<String> {
        lock(&self.live)
            .values()
            .flat_map(|live| std::iter::once(live.token.clone()).chain(live.given.clone()))
            .collect()
    }

    /// Every secret to hide in text this daemon keeps without reading the store through
    /// [`crate::secrets::hide_known`]: [`Inner::live_secrets`] and what the store's
    /// [`Secrets::hidden`] names, which is every value it holds, every value a live session was
    /// given and every value this process replaced. When the store cannot be read this logs
    /// that, never a value, and gives the rest. The store is read on the blocking pool.
    pub(super) async fn memory_secrets(&self) -> Vec<String> {
        let mut secrets = self.live_secrets();
        if let Some(store) = self.secrets.get().cloned() {
            match blocking(move || store.hidden()).await {
                Ok(Ok(hidden)) => secrets.extend(hidden),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "sessions: the secret store could not be read to hide its values");
                }
                Err(error) => {
                    tracing::warn!(%error, "sessions: the read of the secret store did not finish");
                }
            }
        }
        secrets
    }

    /// What hides secrets in what is written to disk, as of now.
    pub(super) fn hider(&self) -> Hider {
        Hider {
            memory: self.live_secrets(),
            secrets: self.secrets.get().cloned(),
        }
    }

    /// Applies `hook` to a factory session, with `text`, which is `last_assistant_message` of
    /// a `Stop`, `message` of a `Notification` and the call a `PermissionRequest` asks about or
    /// a `PreToolUse` makes, and empty for any other hook. `prepared` says whether [`Inner::prepare`] already succeeded
    /// for this hook, and is set when it does, so a caller that tries again does not count the
    /// hook twice. A session that is not a live factory session just takes the event.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn hook_step(
        &self,
        live: &Arc<Live>,
        hook: Hook,
        text: &str,
        api_error: Option<&str>,
        turn_id: &str,
        prompted: Option<(&str, Option<&str>)>,
        ran_model: Option<&str>,
        prepared: &mut bool,
        at: EpochMs,
    ) -> Result<SessionState, SessionError> {
        let mut body = live.body.lock().await;
        let mark = lock(&self.factory).marks.get(&live.id).copied();
        let Some(mark) = mark.filter(|_| self.is_live(live)) else {
            return self
                .hooked_locked(live, &mut body, hook, ran_model, at)
                .await;
        };
        if !*prepared {
            self.prepare(&body, hook, text, api_error, turn_id).await?;
            *prepared = true;
        }
        let kept = body.clone();
        if let Some((conversation, transcript)) = prompted {
            self.take_prompt(&mut body, conversation, transcript).await;
        }
        ran(&mut body, ran_model);
        if body.director_thread {
            let newest = lock(&self.factory).transcripts.get(&body.id).cloned();
            if newest.is_some() {
                body.transcript = newest;
            }
        }
        let unwritten = *body != kept;
        let state = match self
            .apply(live, &mut body, Event::Hook(hook), unwritten, at)
            .await
        {
            Ok(state) => state,
            Err(error) => {
                *body = kept;
                return Err(error);
            }
        };
        if let Some(project) = mark.project() {
            self.flush(&body, project).await?;
        }
        Ok(state)
    }

    /// The once-only part of a hook, with the session's lock held: the file, and then `want`.
    /// A failure changes nothing in memory.
    async fn prepare(
        &self,
        body: &Session,
        hook: Hook,
        text: &str,
        api_error: Option<&str>,
        turn_id: &str,
    ) -> Result<(), SessionError> {
        let id = body.id;
        let folder = factory::folder(&self.dir, id);
        match hook {
            Hook::Stop | Hook::StopAwaitingBackground | Hook::StopFailure => {
                let next = self.tally(id).await?.want.after_stop();
                self.write_file(turn_file(&folder, next.turn), text).await?;
                let error = error_file(&folder, next.turn);
                match api_error {
                    Some(api_error) => self.write_file(error, api_error).await?,
                    None => remove(error, "the turn's error file").await?,
                }
                remove(asked_file(&folder), "the asked file").await?;
                let codex_failed = body.provider == Provider::Codex && hook == Hook::StopFailure;
                self.save_counts(&folder, next, codex_failed.then_some(turn_id))
                    .await?;
                self.change(id, |want| *want = next);
            }
            Hook::UserPromptSubmit => {
                let next = self.tally(id).await?.want.after_prompt();
                remove(question_file(&folder), "the question file").await?;
                remove(asked_file(&folder), "the asked file").await?;
                self.save_counts(&folder, next, None).await?;
                self.change(id, |want| *want = next);
            }
            // What a dialog would ask about. The factory's hook refuses the request, so no
            // dialog shows and nothing waits; a `Notification` after it means one showed.
            Hook::PermissionRequest => {
                self.write_file(asked_file(&folder), text).await?;
            }
            // Another call: the request before it is over, so a dialog from here on is not
            // about it. The `PreToolUse` of the very call the request asks about keeps it, as
            // `text` names that call in the same words: Claude Code's hooks reference runs
            // `PreToolUse` first, which no run here has shown yet, and either order keeps it.
            // One request is kept per session, whichever agent made it, and any agent's other
            // call drops it: keeping one per agent was left out of #624.
            Hook::PreToolUse => {
                let asked = asked_file(&folder);
                if let Some(kept) = read_asked(id, asked.clone()).await? {
                    let (hider, call) = (self.hider(), text.to_owned());
                    if kept != blocking(move || hider.hide(&call)).await? {
                        remove(asked, "the asked file").await?;
                    }
                }
            }
            // Claude Code's notice after a minute idle is `Hook::IdleNotice`, which asks
            // nothing and writes no question.
            Hook::Notification => {
                // A session that waits on a question already keeps that one.
                let asks = body.state != SessionState::WaitingForYou
                    && next_state(body.state, Event::Hook(hook)) == SessionState::WaitingForYou;
                if asks {
                    let next = self.tally(id).await?.want.after_question();
                    let asked = asked_file(&folder);
                    let question = match read_asked(id, asked.clone()).await? {
                        Some(asked) => format!("{text}\n\n{asked}"),
                        None => text.to_owned(),
                    };
                    self.write_file(question_file(&folder), &question).await?;
                    self.save_counts(&folder, next, None).await?;
                    remove(asked, "the asked file").await?;
                    self.change(id, |want| *want = next);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) async fn turn_failed(
        &self,
        session: SessionId,
        turn_id: &str,
    ) -> Result<bool, SessionError> {
        let file = counts_file(&factory::folder(&self.dir, session));
        match blocking(move || std::fs::read_to_string(file)).await? {
            Ok(kept) => Ok(kept.split_once('\n').is_some_and(|(_, id)| id == turn_id)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(SessionError::Io {
                what: "the counts file: read it".to_owned(),
                source,
            }),
        }
    }

    /// Writes `counts` to the session's `counts` file, whole or not at all.
    async fn save_counts(
        &self,
        folder: &Path,
        counts: Counts,
        failed_turn_id: Option<&str>,
    ) -> Result<(), SessionError> {
        let file = counts_file(folder);
        let mut text = counts.to_text();
        if let Some(turn_id) = failed_turn_id {
            text.push('\n');
            text.push_str(turn_id);
        }
        blocking(move || write_text(&file, &text)).await?
    }

    /// Changes the counts the session wants. Its tally is in memory: `prepare` loaded it.
    fn change(&self, session: SessionId, change: impl FnOnce(&mut Counts)) {
        if let Some(tally) = lock(&self.factory).counts.get_mut(&session) {
            change(&mut tally.want);
        }
    }

    /// The session's tally: kept in memory, or else what the store holds as `stored` and what
    /// is wanted as the `counts` file holds it when that is ahead of the record, or else zeros.
    pub(super) async fn tally(&self, session: SessionId) -> Result<Tally, SessionError> {
        if let Some(tally) = lock(&self.factory).counts.get(&session) {
            return Ok(*tally);
        }
        let found = self
            .on_store(move |store| store.session_turn(session))
            .await?;
        let stored = found.map_or_else(Counts::default, |turn| Counts {
            turn: turn.turn,
            prompts: turn.prompts,
            question: turn.question,
        });
        let file = counts_file(&factory::folder(&self.dir, session));
        let wanted = blocking(move || std::fs::read_to_string(file).ok())
            .await?
            .and_then(|text| Counts::parse(&text))
            .filter(|counts| counts.is_ahead_of(stored));
        let tally = Tally {
            want: wanted.unwrap_or(stored),
            stored,
        };
        Ok(*lock(&self.factory).counts.entry(session).or_insert(tally))
    }

    /// Takes up the tally of each factory session this daemon found marks for, that is not yet
    /// swept and has none in memory, when its `counts` file is there: the file may be ahead of
    /// the record, and the sweeper writes the record from the tally. The adopt runs it, and so
    /// does every look of the sweeper, so a tally that could not be read is read again. One
    /// that cannot be read is also read at its session's next hook. With `warned`, the sweeper's
    /// record of failures, a failure in a row is logged once, not at every look.
    pub(super) async fn load_behind(&self, warned: Option<&mut super::Backoff>) {
        let sessions: Vec<SessionId> = {
            let state = lock(&self.factory);
            state
                .workspaces
                .keys()
                .filter(|id| state.marks.contains_key(id) && !state.counts.contains_key(id))
                .copied()
                .collect()
        };
        let mut failed = None;
        for session in sessions {
            let file = counts_file(&factory::folder(&self.dir, session));
            if !blocking(move || file.is_file()).await.unwrap_or(false) {
                continue;
            }
            if let Err(error) = self.tally(session).await {
                failed = Some((session, error));
            }
        }
        match (failed, warned) {
            (Some((session, error)), Some(warned)) => {
                if warned.first_failure() {
                    tracing::warn!(session = %session, %error, "a factory session's counts were not read; trying again");
                }
            }
            (Some((session, error)), None) => {
                tracing::warn!(session = %session, %error, "a factory session's counts were not read; trying again");
            }
            (None, Some(warned)) => warned.reset(),
            (None, None) => {}
        }
    }

    /// Writes the session's record when the counts it wants are not the ones it holds, and
    /// keeps them as stored once it is written. It can be run again at any time. The caller
    /// holds the session's lock.
    pub(super) async fn flush(
        &self,
        session: &Session,
        project: ProjectId,
    ) -> Result<(), SessionError> {
        self.flush_for(session.id, session.workspace, project).await
    }

    /// [`Inner::flush`] for a session that need not be live: with its id, workspace and
    /// project from the factory state.
    pub(super) async fn flush_for(
        &self,
        session: SessionId,
        workspace: WorkspaceId,
        project: ProjectId,
    ) -> Result<(), SessionError> {
        let tally = self.tally(session).await?;
        if tally.want == tally.stored {
            return Ok(());
        }
        let me = self.me;
        let want = tally.want;
        let turn = SessionTurn {
            session,
            workspace,
            project,
            turn: want.turn,
            prompts: want.prompts,
            question: want.question,
        };
        self.on_store(move |store| {
            store.write_own_factory(me, FactoryBody::Turn(turn))?;
            Ok(())
        })
        .await?;
        if let Some(tally) = lock(&self.factory).counts.get_mut(&session) {
            tally.stored = want;
        }
        Ok(())
    }

    /// Writes `text` to `path` as [`write_text`] does, hidden as [`Hider`] hides it.
    async fn write_file(&self, path: PathBuf, text: &str) -> Result<(), SessionError> {
        let (hider, text) = (self.hider(), text.to_owned());
        blocking(move || write_text(&path, &hider.hide(&text))).await?
    }
}

pub(super) const HARVEST_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) struct Harvest {
    pub(super) session: SessionId,
    pub(super) workspace: WorkspaceId,
    pub(super) folder: PathBuf,
    pub(super) store: Arc<std::sync::Mutex<crate::store::Store>>,
    pub(super) hider: Hider,
    pub(super) lessons: crate::lessons::Sender,
    #[cfg(test)]
    pub(super) probe: Arc<HarvestProbe>,
}

impl Harvest {
    fn run(&self) -> Result<(), SessionError> {
        #[cfg(test)]
        self.probe.ran();
        let found = crate::lessons::harvest(&self.folder, |text| self.hider.hide_body(text))?;
        if found.is_empty() {
            return Ok(());
        }
        let (settings, project) = {
            let store = lock(&self.store);
            let project = store
                .workspace(self.workspace)?
                .filter(|record| !record.deleted)
                .map(|record| record.body.project);
            (store.settings()?, project)
        };
        let at = crate::wall::system_ms();
        for lesson in crate::lessons::adds(self.session, project, at, found, &settings) {
            self.lessons.add(lesson);
        }
        Ok(())
    }

    pub(super) async fn run_logged(self: Arc<Self>, when: &str) {
        let session = self.session;
        let ran = blocking(move || self.run()).await.and_then(|ran| ran);
        if let Err(error) = ran {
            tracing::warn!(%session, %error, "lessons: the {when} harvest failed");
        }
    }
}

#[derive(Default)]
struct Running {
    running: bool,
    again: bool,
    closed: bool,
}

pub(super) struct Harvesting {
    state: std::sync::Mutex<Running>,
    idle: tokio::sync::watch::Sender<bool>,
}

impl Default for Harvesting {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::default(),
            idle: tokio::sync::watch::Sender::new(true),
        }
    }
}

impl Harvesting {
    pub(super) fn turn_ended(self: &Arc<Self>, job: Arc<Harvest>) {
        {
            let mut state = lock(&self.state);
            if state.closed {
                return;
            }
            if state.running {
                state.again = true;
                return;
            }
            state.running = true;
            self.idle.send_replace(false);
        }
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                job.clone().run_logged("turn-end").await;
                let mut state = lock(&me.state);
                if state.again && !state.closed {
                    state.again = false;
                    continue;
                }
                state.running = false;
                state.again = false;
                me.idle.send_replace(true);
                break;
            }
        });
    }

    pub(super) async fn ended(&self, wait: std::time::Duration, session: SessionId) {
        let mut idle = {
            let mut state = lock(&self.state);
            state.closed = true;
            self.idle.subscribe()
        };
        let waited = tokio::time::timeout(wait, idle.wait_for(|idle| *idle)).await;
        if waited.is_err() {
            tracing::warn!(%session, "lessons: a turn-end harvest outlasted {wait:?}, so it is abandoned");
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct HarvestProbe {
    pub(super) runs: std::sync::atomic::AtomicUsize,
    pub(super) slow: std::sync::atomic::AtomicUsize,
    pub(super) delay: std::sync::Mutex<std::time::Duration>,
}

#[cfg(test)]
impl HarvestProbe {
    fn ran(&self) {
        self.runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if super::take_one(&self.slow) {
            std::thread::sleep(*lock(&self.delay));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_stop_raises_turn_and_keeps_the_rest() {
        let before = Counts {
            turn: 4,
            prompts: 9,
            question: true,
        };
        assert_eq!(
            before.after_stop(),
            Counts {
                turn: 5,
                prompts: 9,
                question: true
            }
        );
    }

    #[test]
    fn a_prompt_adds_one_and_clears_the_question() {
        let before = Counts {
            turn: 4,
            prompts: 9,
            question: true,
        };
        assert_eq!(
            before.after_prompt(),
            Counts {
                turn: 4,
                prompts: 10,
                question: false
            }
        );
    }

    #[test]
    fn a_question_sets_the_flag_and_keeps_the_counts() {
        let before = Counts {
            turn: 4,
            prompts: 9,
            question: false,
        };
        assert_eq!(
            before.after_question(),
            Counts {
                turn: 4,
                prompts: 9,
                question: true
            }
        );
    }

    #[test]
    fn hide_each_replaces_every_secret_and_skips_empty_ones() {
        let text = "key K1 and K2 and K1 again";
        assert_eq!(
            hide_each(text, &["K1", "", "K2"]),
            "key *** and *** and *** again"
        );
        assert_eq!(hide_each(text, &[]), text);
    }

    #[test]
    fn a_text_file_is_replaced_whole_and_private_and_a_stale_new_file_is_no_matter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turns").join("1.txt");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path.with_extension("txt.new"), "stale").unwrap();

        write_text(&path, "first").unwrap();
        write_text(&path, "second").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!path.with_extension("txt.new").exists());
    }

    #[test]
    fn counts_are_written_as_text_and_read_back_and_junk_is_no_counts() {
        let counts = Counts {
            turn: 12,
            prompts: 7,
            question: true,
        };
        assert_eq!(Counts::parse(&counts.to_text()), Some(counts));
        assert_eq!(
            Counts::parse(&Counts::default().to_text()),
            Some(Counts::default())
        );
        for junk in ["", "1 2", "a b c", "1 2 3", "1 2 1 4"] {
            assert_eq!(Counts::parse(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn counts_are_read_from_the_first_line_and_the_failed_turn_after_it_is_no_part_of_them() {
        let counts = Counts {
            turn: 1,
            prompts: 2,
            question: true,
        };
        for text in ["1 2 1\n", "1 2 1\nan-id", "1 2 1\n4 5 0"] {
            assert_eq!(Counts::parse(text), Some(counts), "{text:?}");
        }
        for junk in ["\n1 2 1", "1 2\n1", "junk\n1 2 1"] {
            assert_eq!(Counts::parse(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn counts_in_a_file_are_ahead_of_a_record_only_when_neither_number_is_behind() {
        let at = |turn, prompts, question| Counts {
            turn,
            prompts,
            question,
        };
        let stored = at(2, 3, false);
        assert!(at(3, 3, false).is_ahead_of(stored));
        assert!(at(2, 4, false).is_ahead_of(stored));
        assert!(at(2, 3, true).is_ahead_of(stored));
        assert!(!stored.is_ahead_of(stored));
        assert!(!at(1, 9, false).is_ahead_of(stored));
        assert!(!at(9, 2, true).is_ahead_of(stored));
    }

    #[test]
    fn a_turn_and_the_question_have_their_own_files_in_the_session_folder() {
        let folder = std::path::Path::new("/data/sessions/s");
        assert_eq!(turn_file(folder, 3), folder.join("turns").join("3.txt"));
        assert_eq!(question_file(folder), folder.join("question.txt"));
    }

    mod issued_keys {
        use super::*;

        #[test]
        fn an_issued_key_is_hidden_by_its_form_though_no_session_was_given_it() {
            let key = format!("fsk_{}", "k".repeat(48));
            let hider = Hider {
                memory: Vec::new(),
                secrets: Some(Arc::new(crate::secrets::MemorySecrets::default())),
            };
            let hidden = hider.hide(&format!("the key was {key} here"));
            assert!(!hidden.contains(&key), "{hidden}");
            assert!(hidden.starts_with("the key was "), "{hidden}");
        }
    }
}
