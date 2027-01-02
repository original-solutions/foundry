//! `POST /hooks/{session}`: where Claude Code's hooks, and the fake agent's, post their events.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequest as _, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::response::{IntoResponse as _, Response};
use foundry_proto::away::TrailEvent;
use foundry_proto::factory::{AtLimit, Provider};
use foundry_proto::ids::SessionId;
use foundry_proto::record::Session;
use foundry_proto::state::SessionState;
use foundry_proto::units::EpochMs;
use tokio::time::Instant;

use super::account_choice::TurnEnd;
use super::antigravity;
use super::antigravity_events::{Followed, Reader};
#[cfg(test)]
use super::brief::Brief;
use super::brief::{Arrival, Counts, HIDDEN, Hides, acts_on};
use super::claude;
use super::grok;
use super::grok_events::Taken;
use super::state::{Event, Hook, at_rest_after};
use super::told::Heeded;
use super::whole_suite;
use super::{Backoff, Inner, Live, SessionError, lock};
use crate::link_walk::{Step, walk};

/// How long a hook whose record cannot be written is tried again for, with a growing wait. No
/// try starts after it, so the answer usually reaches the hook command within the 5 seconds it
/// waits; a store that is slow to answer can make it later.
const KEEP_TRYING_FOR: Duration = Duration::from_secs(3);

/// Takes one hook call. Only loopback callers, and only with the session's own token, change
/// anything: a caller from another address, an unknown session and a wrong token all get 403,
/// and none of them is told which it was. Warnings name the session or the peer address, never
/// a token. A hook the store does not take is tried again for [`KEEP_TRYING_FOR`], then is 500.
/// The hook is applied in a task of its own: a caller that stops waiting drops this request,
/// and that must not stop a write between the record and the state kept in memory.
pub(super) async fn hook(
    State(inner): State<Arc<Inner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(session): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let live = match caller(&inner, peer, &session, &headers, "hook") {
        Ok(live) => live,
        Err(refused) => return refused.into_response(),
    };
    let started = std::time::Instant::now();
    let payload = serde_json::from_slice::<serde_json::Value>(&body).ok();
    if live.provider == Provider::Grok {
        let Some(payload) = payload else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if asks_the_seat_check(&headers) {
            return seat_checked(&inner, &live, payload, started).await;
        }
        let taken = lock(&live.grok).take(payload);
        return match taken {
            Taken {
                event: Some((hook, payload)),
                trail,
            } => arrived(inner, live, hook, payload, trail, started).await,
            Taken {
                event: None,
                trail: Some(failure),
            } => only_marked(inner, live, failure).await,
            _ => StatusCode::NO_CONTENT.into_response(),
        };
    }
    if live.provider == Provider::Antigravity {
        return of_an_antigravity_seat(inner, live, payload, started).await;
    }
    let Some((payload, hook)) = payload.and_then(|p| Hook::from_payload(&p).map(|hook| (p, hook)))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    answered(inner, live, hook, payload, started).await
}

async fn of_an_antigravity_seat(
    inner: Arc<Inner>,
    live: Arc<Live>,
    payload: Option<serde_json::Value>,
    started: std::time::Instant,
) -> Response {
    let Some(payload) = payload else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let of = live.clone();
    match super::blocking(move || lock(&of.seat_events).translate(payload)).await {
        Ok(Some((hook, payload))) => answered(inner, live, hook, payload, started).await,
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(super) async fn received(
    State(inner): State<Arc<Inner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(session): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    match caller(&inner, peer, &session, &headers, "hook") {
        Ok(live) if live.journal.is_some() => return announced(inner, live).await.into_response(),
        Ok(_) => {}
        Err(refused) => return refused.into_response(),
    }
    match Bytes::from_request(request, &()).await {
        Ok(body) => {
            hook(
                State(inner),
                ConnectInfo(peer),
                Path(session),
                headers,
                body,
            )
            .await
        }
        Err(refused) => refused.into_response(),
    }
}

async fn announced(inner: Arc<Inner>, live: Arc<Live>) -> StatusCode {
    let session = live.id;
    let read = tokio::spawn(async move {
        let give_up_at = Instant::now() + KEEP_TRYING_FOR;
        let mut backoff = Backoff::new();
        while let Err(error) = inner.read_journal(&live).await {
            if !again(&mut backoff, give_up_at, live.id, &error).await {
                return StatusCode::INTERNAL_SERVER_ERROR;
            }
        }
        StatusCode::NO_CONTENT
    });
    read.await.unwrap_or_else(|error| {
        tracing::error!(session = %session, %error, "journal not read");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

const JOURNAL_EVERY: Duration = Duration::from_secs(60);

const TURNS_KEPT: usize = 20;

pub(super) struct Following(std::sync::Mutex<Journal>);

struct Journal {
    reader: Reader,
    unreadable: bool,
    replayed: bool,
    unrecorded: Unrecorded,
}

#[derive(Clone)]
struct Unrecorded {
    state: SessionState,
    new_lines: bool,
    prompts: usize,
    taken: bool,
    conversation: Option<String>,
    turn_ended: bool,
    turns: VecDeque<(u64, String)>,
}

impl Following {
    pub(super) fn new(folder: &FsPath) -> Self {
        Self::from_the_start(folder, false)
    }

    pub(super) fn adopted(folder: &FsPath) -> Self {
        Self::from_the_start(folder, true)
    }

    fn from_the_start(folder: &FsPath, replayed: bool) -> Self {
        Self(std::sync::Mutex::new(Journal {
            reader: Reader::new(folder),
            unreadable: false,
            replayed,
            unrecorded: Unrecorded {
                state: SessionState::Starting,
                new_lines: false,
                prompts: 0,
                taken: false,
                conversation: None,
                turn_ended: false,
                turns: VecDeque::new(),
            },
        }))
    }

    fn read(&self, live: &Live, known: impl FnOnce() -> Known) -> Unrecorded {
        let mut journal = lock(&self.0);
        match journal.reader.read() {
            Ok(followed) => {
                journal.take(live.id, &followed);
                if !followed.events.is_empty() {
                    let (known, at) = (known(), crate::wall::system_ms());
                    for event in &followed.events {
                        let arrival = arrival_of(live.provider, event, &known);
                        lock(&live.brief).take(arrival, at);
                    }
                }
            }
            Err(error) => journal.failed(live.id, &error),
        }
        journal.unrecorded.clone()
    }

    pub(super) fn prompts(&self) -> Option<u64> {
        let journal = lock(&self.0);
        (!journal.replayed && !journal.unreadable).then_some(journal.unrecorded.prompts as u64)
    }

    pub(super) fn is_unreadable(&self) -> bool {
        lock(&self.0).unreadable
    }

    fn recorded(&self) {
        let unrecorded = &mut lock(&self.0).unrecorded;
        unrecorded.new_lines = false;
        unrecorded.taken = false;
        unrecorded.conversation = None;
        unrecorded.turn_ended = false;
    }
}

impl Journal {
    fn take(&mut self, session: SessionId, followed: &Followed) {
        let before = self.unrecorded.prompts;
        self.unrecorded.take(followed);
        self.unrecorded.taken |= !self.replayed && self.unrecorded.prompts > before;
        if self.replayed && followed.state == SessionState::Working {
            self.unrecorded.new_lines = false;
        }
        match &followed.stopped {
            Some(error) => self.failed(session, error),
            None => {
                self.unreadable = false;
                self.replayed = false;
            }
        }
    }

    fn failed(&mut self, session: SessionId, error: &dyn std::fmt::Display) {
        if !std::mem::replace(&mut self.unreadable, true) {
            tracing::warn!(%session, %error, "the session's journal cannot be read");
        }
    }
}

impl Unrecorded {
    fn take(&mut self, followed: &Followed) {
        self.state = followed.state;
        self.new_lines |= followed.new_lines;
        for event in &followed.events {
            let hook = Hook::from_payload(event).unwrap_or(Hook::Other);
            self.turn_ended |= hook == Hook::Stop;
            if let Some(prompted) = prompted_of(hook, event) {
                self.prompts += 1;
                self.conversation = Some(prompted.conversation);
            }
            if hook == Hook::Stop {
                self.turns
                    .push_back((self.prompts as u64, text_of(hook, event)));
                if self.turns.len() > TURNS_KEPT {
                    self.turns.pop_front();
                }
            }
        }
    }
}

impl Inner {
    pub(super) async fn read_journal(&self, live: &Arc<Live>) -> Result<(), SessionError> {
        if live.journal.is_none() {
            return Ok(());
        }
        let mut body = live.body.lock().await;
        if !self.is_live(live) {
            return Ok(());
        }
        let (of, known) = (live.clone(), self.known());
        let read = move || of.journal.as_ref().map(|journal| journal.read(&of, known));
        let Some(unrecorded) = super::blocking(read).await? else {
            return Ok(());
        };
        self.record_journal(live, &mut body, &unrecorded).await?;
        if let Some(journal) = &live.journal {
            journal.recorded();
        }
        Ok(())
    }

    async fn record_journal(
        &self,
        live: &Arc<Live>,
        body: &mut Session,
        read: &Unrecorded,
    ) -> Result<(), SessionError> {
        let at = super::now();
        self.heed_journal(
            live,
            read.prompts as u64,
            read.turns.iter().cloned().collect(),
        )
        .await?;
        let kept = body.clone();
        if let Some(conversation) = &read.conversation {
            self.take_prompt(body, conversation, None).await;
        }
        let event = Event::Journal {
            state: read.state,
            new_lines: read.new_lines,
        };
        let unwritten = *body != kept;
        if let Err(error) = self.apply(live, body, event, unwritten, at).await {
            *body = kept;
            return Err(error);
        }
        if read.taken {
            self.terminals.prompted(body.terminal).await;
            self.settle_if_idle(body).await;
        }
        if read.conversation.is_some() {
            self.trail_prompts(body, read.prompts, at).await?;
        }
        if read.turn_ended
            && let Some(job) = self.harvest(live.id, body.workspace, self.hider())
        {
            live.harvesting.turn_ended(job);
        }
        Ok(())
    }

    async fn settle_if_idle(&self, body: &Session) {
        if body.state == SessionState::Idle {
            self.terminals.settled(body.terminal).await;
        }
    }

    async fn trail_prompts(
        &self,
        body: &Session,
        prompts: usize,
        at: EpochMs,
    ) -> Result<(), SessionError> {
        let held = self
            .slot_count(body.origin, |event| {
                matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted)
            })
            .await?;
        for nth in held..prompts {
            let event = match nth {
                0 => TrailEvent::FirstPrompt {
                    transcript: body.transcript.clone(),
                },
                _ => TrailEvent::Prompted,
            };
            self.trail(body.origin, at, event).await?;
        }
        Ok(())
    }

    pub(super) async fn read_journal_or_warn(&self, live: &Arc<Live>) {
        if let Err(error) = self.read_journal(live).await {
            tracing::warn!(session = %live.id, %error, "what the session's journal says is not recorded; it is read again within a minute");
        }
    }
}

pub(super) async fn read_each_minute(inner: Arc<Inner>, live: Arc<Live>) {
    loop {
        tokio::time::sleep(JOURNAL_EVERY).await;
        if !inner.is_live(&live) {
            return;
        }
        inner.read_journal_or_warn(&live).await;
    }
}

pub(super) async fn key(
    State(inner): State<Arc<Inner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(session): Path<String>,
    headers: HeaderMap,
) -> Response {
    let live = match caller(&inner, peer, &session, &headers, "key") {
        Ok(live) => live,
        Err(refused) => return refused.into_response(),
    };
    let Some((_, keys)) = inner.session_keys() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let id = live.id;
    let (settings, _, _) = super::files(&inner.dir, id);
    let answer = tokio::task::spawn_blocking(move || {
        let base_url = claude::helper_base_url(&settings)?;
        Some(keys.key(&base_url, &id.to_string()))
    })
    .await;
    match answer {
        Ok(Some(Ok(issued))) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "text/plain")],
            issued.expose().to_owned(),
        )
            .into_response(),
        Ok(Some(Err(_))) => {
            tracing::warn!(session = %id, "key route: no valid session key to give");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Ok(None) => {
            tracing::warn!(session = %id, "key refused: the session was not started with an issued key");
            StatusCode::FORBIDDEN.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn caller(
    inner: &Inner,
    peer: SocketAddr,
    session: &str,
    headers: &HeaderMap,
    route: &'static str,
) -> Result<Arc<Live>, StatusCode> {
    if !peer.ip().to_canonical().is_loopback() {
        tracing::warn!(peer = %peer, route, "refused: not from this machine");
        return Err(StatusCode::FORBIDDEN);
    }
    let Some(live) = session
        .parse::<uuid::Uuid>()
        .ok()
        .and_then(|id| inner.live(SessionId(id)))
    else {
        tracing::warn!(session = %session, route, "refused: no such session or wrong token");
        return Err(StatusCode::FORBIDDEN);
    };
    let wanted = format!("Bearer {}", live.token);
    let presented = headers.get(AUTHORIZATION).map_or(&[][..], |v| v.as_bytes());
    if !ct_eq(presented, wanted.as_bytes()) {
        tracing::warn!(session = %session, route, "refused: no such session or wrong token");
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(live)
}

pub(super) async fn answered(
    inner: Arc<Inner>,
    live: Arc<Live>,
    hook: Hook,
    payload: serde_json::Value,
    started: std::time::Instant,
) -> Response {
    arrived(inner, live, hook, payload, None, started).await
}

async fn only_marked(inner: Arc<Inner>, live: Arc<Live>, failure: serde_json::Value) -> Response {
    let (marked_now, marked_before) = tokio::sync::oneshot::channel::<()>();
    let before = lock(&live.hook_applied).replace(marked_before);
    let at = crate::wall::system_ms();
    let marked = tokio::spawn(async move {
        if let Some(before) = before {
            let _ = before.await;
        }
        note(&inner, &live, failure, at).await;
        drop(marked_now);
    });
    if let Err(error) = marked.await {
        tracing::error!(%error, "a failed tool call was not marked");
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn arrived(
    inner: Arc<Inner>,
    live: Arc<Live>,
    hook: Hook,
    payload: serde_json::Value,
    trail: Option<serde_json::Value>,
    started: std::time::Instant,
) -> Response {
    let session = live.id;
    let on_codex_for_the_factory =
        live.provider == Provider::Codex && lock(&inner.factory).marks.contains_key(&live.id);
    let failed = on_codex_for_the_factory
        .then(|| codex_failed_turn(&payload, live.on_a_plan))
        .flatten();
    let turn_failed = failed.is_some();
    let payload = failed.unwrap_or(payload);
    let (applied_now, applied_before) = tokio::sync::oneshot::channel::<()>();
    let before = lock(&live.hook_applied).replace(applied_before);
    let at = crate::wall::system_ms();
    let answer_by = started + SEAT_ANSWER_WITHIN;
    let decided = decided(&inner, &live, hook, &payload, answer_by).await;
    let (applied_inner, applied_live) = (inner.clone(), live.clone());
    let applied = tokio::spawn(async move {
        let (inner, live) = (applied_inner, applied_live);
        let give_up_at = Instant::now() + KEEP_TRYING_FOR;
        if let Some(before) = before {
            let _ = before.await;
        }
        let hook = match live.provider {
            Provider::Codex if turn_failed => Hook::StopFailure,
            Provider::Codex => Hook::from_codex_payload(&payload).unwrap_or(Hook::Other),
            Provider::Antigravity if live.journal.is_some() => Hook::Other,
            Provider::Claude | Provider::Antigravity | Provider::Grok | Provider::Unknown => hook,
        };
        let ends_the_turn = matches!(hook, Hook::Stop | Hook::StopFailure);
        let late = if on_codex_for_the_factory && ends_the_turn {
            match already_failed(&inner, live.id, turn_id_of(&payload), give_up_at).await {
                Ok(late) => late,
                Err(status) => return status,
            }
        } else {
            false
        };
        let hook = if late {
            tracing::warn!(session = %live.id, "turn already failed, its later end not recorded");
            Hook::Interrupt
        } else {
            hook
        };
        if !late {
            let shown = trail.unwrap_or_else(|| payload.clone());
            let counts = note(&inner, &live, shown, at).await;
            if hook == Hook::PostToolUseFailure && !counts {
                return StatusCode::NO_CONTENT;
            }
        }
        let hook = match hook {
            Hook::PostToolUseFailure => Hook::PostToolUse,
            hook => hook,
        };
        let ending = Ending::of(hook, &payload);
        let ended = ending
            .as_ref()
            .and_then(|ending| ending.turn_on(live.provider));
        let at_rest = at_rest_after(hook, &payload);
        let said = Said {
            text: text_of(hook, &payload),
            api_error: ending
                .as_ref()
                .and_then(Ending::api_error)
                .map(str::to_owned),
            prompted: prompted_of(hook, &payload),
            transcript: transcript_of(&payload).map(str::to_owned),
            ran_model: ran_model_of(&payload).map(str::to_owned),
            turn_id: turn_id_of(&payload).to_owned(),
            ran_command: ran_command_of(hook, &payload),
        };
        let (before_it, after_it) = if turn_failed {
            (ended, None)
        } else {
            (None, ended)
        };
        let marked = match before_it {
            Some(end) => mark_account(&inner, &live, end, give_up_at).await,
            None => StatusCode::NO_CONTENT,
        };
        let status = apply(&inner, &live, hook, &said, at_rest, give_up_at).await;
        let status = match after_it {
            _ if status != StatusCode::NO_CONTENT => status,
            Some(end) => mark_account(&inner, &live, end, give_up_at).await,
            None => marked,
        };
        drop(applied_now);
        status
    });
    let Some(decided) = decided else {
        return applied
            .await
            .unwrap_or_else(|error| {
                tracing::error!(session = %session, %error, "hook not recorded");
                StatusCode::INTERNAL_SERVER_ERROR
            })
            .into_response();
    };
    match tokio::time::timeout_at(Instant::from_std(answer_by), applied).await {
        Ok(Ok(StatusCode::NO_CONTENT)) => {}
        _ => tracing::warn!(session = %session, "tool call answered, hook not recorded"),
    }
    let answer = tool_answer(&inner, &live, hook, decided, started);
    (StatusCode::OK, axum::Json(answer)).into_response()
}

fn asks_the_seat_check(headers: &HeaderMap) -> bool {
    headers
        .get(grok::SEAT_CHECK)
        .is_some_and(|asked| asked == grok::SEAT_CHECKED)
}

async fn seat_checked(
    inner: &Inner,
    live: &Live,
    payload: serde_json::Value,
    started: std::time::Instant,
) -> Response {
    let Some((worktree, folder)) = inner.seat_roots(live.id) else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let answer_by = started + SEAT_ANSWER_WITHIN;
    let decided = super::blocking(move || {
        grok_seat_decision(&payload, &worktree, &folder.join("messages"), answer_by)
    })
    .await
    .unwrap_or_else(|_| Err(Refusal::counted(claude::SEAT_UNCHECKED.to_owned())));
    axum::Json(tool_answer(inner, live, Hook::PreToolUse, decided, started)).into_response()
}

fn tool_answer(
    inner: &Inner,
    live: &Live,
    hook: Hook,
    decided: Result<(), Refusal>,
    started: std::time::Instant,
) -> serde_json::Value {
    let on_antigravity = live.provider == Provider::Antigravity;
    match decided {
        Ok(()) if on_antigravity => antigravity::tool_allow(),
        Ok(()) => claude::tool_allow(hook),
        Err(refusal) => {
            if refusal.counted && counts_refusal(started.elapsed()) {
                inner.seat_read_refused(live.id);
            }
            tracing::warn!(session = %live.id, counted = refusal.counted, "tool call refused");
            if on_antigravity {
                antigravity::tool_deny(&refusal.reason)
            } else {
                claude::tool_deny(hook, &refusal.reason)
            }
        }
    }
}

async fn decided(
    inner: &Inner,
    live: &Live,
    hook: Hook,
    payload: &serde_json::Value,
    answer_by: std::time::Instant,
) -> Option<Result<(), Refusal>> {
    if !matches!(hook, Hook::PreToolUse | Hook::PreSkillShellCommand) {
        return None;
    }
    if live.provider == Provider::Grok {
        return None;
    }
    let payload = payload.clone();
    if live.provider == Provider::Antigravity {
        if live.journal.is_some() {
            return None;
        }
        let unchecked = || Err(Refusal::counted(claude::SEAT_UNCHECKED.to_owned()));
        let Some((worktree, folder)) = inner.seat_roots(live.id) else {
            return Some(unchecked());
        };
        let home = inner.hub_home().map(PathBuf::from);
        return Some(
            super::blocking(move || {
                antigravity_seat_decision(&payload, &worktree, &folder, home.as_deref())
            })
            .await
            .unwrap_or_else(|_| unchecked()),
        );
    }
    if let Some((worktree, folder)) = inner.seat_roots(live.id) {
        if live.provider == Provider::Codex {
            return None;
        }
        let config = live
            .account_dir
            .clone()
            .or_else(|| inner.login.default_dir());
        let projects = config.map(|config| config.join("projects"));
        return Some(
            super::blocking(move || {
                seat_decision(&payload, &worktree, &folder, projects.as_deref(), answer_by)
            })
            .await
            .unwrap_or_else(|_| Err(Refusal::counted(claude::SEAT_UNCHECKED.to_owned()))),
        );
    }
    let session = live.id;
    let folder = super::factory::folder(&inner.dir, session);
    let checked = super::blocking(move || {
        let reach = match claude::read_reach(&folder) {
            Ok(reach) => reach?,
            Err(error) => {
                tracing::error!(session = %session, %error, "the session's roots cannot be read");
                return Some((Err(UNREADABLE.to_owned()), Vec::new()));
            }
        };
        Some((tool_decision(hook, &payload, &reach), reach.hosts))
    })
    .await
    .unwrap_or_else(|_| Some((Err(UNREADABLE.to_owned()), Vec::new())))?;
    let decision = match checked {
        (Ok(None), _) => Ok(()),
        (Ok(Some(host)), hosts) => {
            let lookup = tokio::net::lookup_host((host.clone(), 0));
            let found = async { Ok(lookup.await?.map(|at| at.ip()).collect()) };
            host_outside(&host, &hosts, found).await
        }
        (Err(reason), _) => Err(reason),
    };
    Some(decision.map_err(Refusal::uncounted))
}

const UNREADABLE: &str = "Foundry could not read this session's roots, so this call was refused \
     unchecked. This is not a refusal of the path, the host or the tool. Wait a few seconds, then \
     make the same call again.";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) reason: String,
    pub(super) counted: bool,
}

impl Refusal {
    fn counted(reason: String) -> Self {
        Self {
            reason,
            counted: true,
        }
    }

    fn uncounted(reason: String) -> Self {
        Self {
            reason,
            counted: false,
        }
    }
}

pub(super) fn seat_decision(
    payload: &serde_json::Value,
    worktree: &FsPath,
    folder: &FsPath,
    projects: Option<&FsPath>,
    answer_by: std::time::Instant,
) -> Result<(), Refusal> {
    let tool = payload
        .get("tool_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let input = payload
        .get("tool_input")
        .unwrap_or(&serde_json::Value::Null);
    let within = Within::of(worktree, folder, projects, payload);
    let search = |key: &str, needed: bool| {
        let path = input.get("path");
        within.search(path).map_err(Refusal::counted)?;
        stays_inside(key, input.get(key), needed).map_err(Refusal::counted)?;
        heads_inside(&within, key, path, input.get(key), BUDGET, answer_by)
    };
    match tool {
        "Read" => match input.get("file_path").and_then(serde_json::Value::as_str) {
            Some(path) => within.check(path),
            None => Err("A Read that names no file_path was refused.".to_owned()),
        }
        .map_err(Refusal::counted),
        "Grep" => search("glob", false),
        "Glob" => search("pattern", true),
        _ => Err(Refusal::counted(format!(
            "This session reads with Read, Grep and Glob only, so the tool {tool:?} was refused."
        ))),
    }
}

const UPDATED: &str = "*** Update File: ";
const MOVED: &str = "*** Move to: ";
const PATCHED: [&str; 4] = ["*** Add File: ", UPDATED, "*** Delete File: ", MOVED];

fn patched(patch: &str) -> impl Iterator<Item = &str> {
    let mut updating = false;
    patch.lines().filter_map(move |line| {
        let line = if updating {
            line.trim_end()
        } else {
            line.trim()
        };
        let (header, named) = PATCHED
            .iter()
            .find_map(|header| Some((*header, line.strip_prefix(header)?)))?;
        if header != MOVED {
            updating = header == UPDATED;
        }
        Some(named)
    })
}

pub(super) fn grok_seat_decision(
    payload: &serde_json::Value,
    worktree: &FsPath,
    messages: &FsPath,
    answer_by: std::time::Instant,
) -> Result<(), Refusal> {
    let text = |value: &serde_json::Value, key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let tool = text(payload, "tool_name").unwrap_or_default();
    let input = payload
        .get("tool_input")
        .unwrap_or(&serde_json::Value::Null);
    let names = match tool.as_str() {
        "read_file" => "target_file",
        "list_dir" => "target_directory",
        "grep" => "path",
        _ => {
            return Err(Refusal::counted(format!(
                "This session reads with read_file, grep and list_dir only, so the tool {tool:?} was refused."
            )));
        }
    };
    if payload.get("toolInputTruncated") == Some(&serde_json::Value::Bool(true)) {
        return Err(Refusal::counted(format!(
            "This {tool} call was cut short before Foundry could check it, so it was refused."
        )));
    }
    let base = text(payload, "cwd")
        .map(PathBuf::from)
        .filter(|cwd| cwd.is_absolute())
        .unwrap_or_else(|| messages.to_owned());
    let within = Within::from_folder(&base, worktree, messages);
    let path = match input.get(names) {
        None | Some(serde_json::Value::Null) if tool == "grep" || !names_more(input) => ".",
        None | Some(serde_json::Value::Null) => {
            return Err(Refusal::counted(format!(
                "A {tool} takes its path as {names}, and this call names something else, so it was refused."
            )));
        }
        Some(serde_json::Value::String(path)) if path.is_empty() => ".",
        Some(serde_json::Value::String(path)) => path,
        _ => {
            return Err(Refusal::counted(format!(
                "A {tool} whose {names} is not text was refused."
            )));
        }
    };
    if !is_read_as_written(path) {
        return Err(Refusal::counted(format!(
            "{path} is not a plain path, so this read was refused. Give the path with no quotes or spaces around it and no ~."
        )));
    }
    let glob = input.get("glob");
    for path in ways_to(&base, path) {
        if tool != "grep" {
            within.check(&path).map_err(Refusal::counted)?;
            continue;
        }
        within.check_search(&path).map_err(Refusal::counted)?;
        stays_inside("glob", glob, false).map_err(Refusal::counted)?;
        let path = serde_json::Value::from(path);
        heads_inside(&within, "glob", Some(&path), glob, BUDGET, answer_by)?;
    }
    Ok(())
}

fn ways_to(base: &FsPath, path: &str) -> Vec<String> {
    let joined = base.join(path);
    let climbs = joined
        .components()
        .any(|part| part == Component::ParentDir)
        .then(|| without_climbs(&joined).to_string_lossy().into_owned());
    std::iter::once(path.to_owned()).chain(climbs).collect()
}

fn names_more(input: &serde_json::Value) -> bool {
    use serde_json::Value::{Bool, Null, Number, Object};
    match input {
        Null => false,
        Object(fields) => !fields
            .values()
            .all(|value| matches!(value, Null | Bool(_) | Number(_))),
        _ => true,
    }
}

fn is_read_as_written(path: &str) -> bool {
    let dropped = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '\u{feff}');
    path.trim_matches(dropped) == path && !path.starts_with('~') && !path.contains('\0')
}

pub(super) fn antigravity_seat_decision(
    payload: &serde_json::Value,
    worktree: &FsPath,
    folder: &FsPath,
    home: Option<&FsPath>,
) -> Result<(), Refusal> {
    let text = |value: Option<&serde_json::Value>| {
        value
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let tool = text(payload.get("tool_name"));
    if tool != "read_file" {
        return Err(Refusal::uncounted(format!(
            "This session reads with read_file only, so the tool {tool:?} was refused."
        )));
    }
    let given = text(payload.pointer("/tool_input/Path"));
    if !FsPath::new(&given).is_absolute() {
        return Err(Refusal::counted(format!(
            "A read_file names an absolute Path in this session, so reading {given:?} was refused."
        )));
    }
    let Some(every_reading) = settled(worktree, &given) else {
        return Err(Refusal::counted(format!(
            "{given} could not be resolved, so this read was refused."
        )));
    };
    let roots: Vec<PathBuf> = [worktree.to_path_buf(), folder.join("messages")]
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect();
    let conversation = text(payload.get("session_id"));
    let open = every_reading.iter().all(|real| {
        roots.iter().any(|root| real.starts_with(root))
            || is_own_antigravity_output(real, home, &conversation)
    });
    if open {
        return Ok(());
    }
    Err(Refusal::counted(format!(
        "{given} is outside this seat's workspace and its message files, so this read was refused."
    )))
}

fn is_own_antigravity_output(real: &FsPath, home: Option<&FsPath>, conversation: &str) -> bool {
    let mut parts = FsPath::new(conversation).components();
    let (Some(Component::Normal(only)), None) = (parts.next(), parts.next()) else {
        return false;
    };
    if only != conversation {
        return false;
    }
    let own = home
        .map(|home| home.join(antigravity::SAVED_OUTPUT).join(conversation))
        .and_then(|own| std::fs::canonicalize(own).ok());
    let Some(inside) = own.and_then(|own| real.strip_prefix(own).ok().map(FsPath::to_path_buf))
    else {
        return false;
    };
    let log = inside
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("jsonl"));
    !log && !inside.starts_with(".system_generated/logs")
}

const PATH_FREE: [&str; 15] = [
    "TodoWrite",
    "WebSearch",
    "Agent",
    "Task",
    "Skill",
    "ToolSearch",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskUpdate",
    "TaskOutput",
    "TaskStop",
    "BashOutput",
    "update_plan",
    "write_stdin",
];

const CODEX_SUB_AGENTS: [&str; 12] = [
    "spawn_agent",
    "multi_agent_v1send_input",
    "multi_agent_v1resume_agent",
    "multi_agent_v1wait_agent",
    "multi_agent_v1close_agent",
    "collaborationspawn_agent",
    "collaborationsend_message",
    "collaborationfollowup_task",
    "collaborationwait_agent",
    "collaborationinterrupt_agent",
    "collaborationlist_agents",
    "list_agent_models",
];

fn stuck_naming(what: &str) -> String {
    format!(
        "work inside the worktree, or end with FACTORY-STOP: stuck and name the {what} you needed."
    )
}

fn tool_decision(
    hook: Hook,
    payload: &serde_json::Value,
    reach: &claude::Reach,
) -> Result<Option<String>, String> {
    if hook == Hook::PreSkillShellCommand {
        return match reach.sandboxed {
            true => Ok(None),
            false => Err(format!(
                "This session runs no command, so the skill's inline shell command was refused and \
                 did not run. Go on without it: {}",
                stuck_naming("command")
            )),
        };
    }
    let tool = payload
        .get("tool_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let input = payload
        .get("tool_input")
        .unwrap_or(&serde_json::Value::Null);
    let paths = Paths {
        reach,
        cwd: payload
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(FsPath::new)
            .filter(|cwd| cwd.is_absolute())
            .unwrap_or(&reach.worktree),
    };
    let named = |key: &str| {
        input
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                format!(
                    "This {tool} call has no text in {key}, so it was refused. Name what it works on \
                     there: {}",
                    stuck_naming("path or host")
                )
            })
    };
    match tool {
        "Bash" | "Edit" | "Write" | "NotebookEdit" | "apply_patch" if !reach.sandboxed => {
            Err(format!(
                "This session only reads: it runs no command and writes no file, so {tool} was refused. \
             Read instead: {}",
                stuck_naming("tool")
            ))
        }
        "Edit" | "Write" => paths.written(named("file_path")?).map(|()| None),
        "NotebookEdit" => paths.written(named("notebook_path")?).map(|()| None),
        "apply_patch" => {
            let mut files = patched(named("command")?).peekable();
            if files.peek().is_none() {
                return Err(format!(
                    "This apply_patch call names no file, so it was refused. Name each file in its \
                     own header line: {}",
                    stuck_naming("path")
                ));
            }
            files
                .try_for_each(|file| paths.written(file))
                .map(|()| None)
        }
        "Read" => paths.read(named("file_path")?).map(|()| None),
        "view_image" => paths.read(named("path")?).map(|()| None),
        "Grep" => {
            named("pattern")?;
            paths.searched(input.get("path")).map(|_| None)
        }
        "Glob" => paths
            .globbed(input.get("path"), named("pattern")?)
            .map(|()| None),
        "WebFetch" => fetched_host(named("url")?).map(Some),
        "Bash"
            if reach.suite_elsewhere
                && input
                    .get("command")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(whole_suite::runs_it) =>
        {
            Err(whole_suite::REFUSED.into())
        }
        "Bash" => Ok(None),
        _ if PATH_FREE.contains(&tool) || CODEX_SUB_AGENTS.contains(&tool) => Ok(None),
        _ => Err(format!(
            "Foundry does not know the tool {tool:?}, so it was refused. Use another tool: {}",
            stuck_naming("tool")
        )),
    }
}

const PROCESSES: &str = "/proc";

fn settled(cwd: &FsPath, given: &str) -> Option<Vec<PathBuf>> {
    let plain = |c: char| !c.is_whitespace() && c != '\u{feff}';
    let exact = given.starts_with(plain) && given.ends_with(plain) && !given.starts_with('~');
    let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
    if !exact || given.contains('\0') || !nfc.is_normalized(given) {
        return None;
    }
    let path = cwd.join(given);
    let mut settled = vec![resolve(&path)?];
    if path.components().any(|part| part == Component::ParentDir) {
        settled.push(resolve(&without_climbs(&path))?);
    }
    Some(settled)
}

struct Paths<'a> {
    reach: &'a claude::Reach,
    cwd: &'a FsPath,
}

impl Paths<'_> {
    fn settled(&self, given: &str) -> Option<Vec<PathBuf>> {
        settled(self.cwd, given)
    }

    fn written(&self, given: &str) -> Result<(), String> {
        let open = self
            .settled(given)
            .is_some_and(|paths| paths.iter().all(|path| self.writable(path)));
        if open {
            return Ok(());
        }
        let lessons = self.reach.lessons.iter().map(|root| root.join("*.md"));
        let roots: Vec<PathBuf> = self.reach.write.iter().cloned().chain(lessons).collect();
        Err(format!(
            "{given} is outside the paths this session's file tools may write, or is closed inside \
             them, so this write was refused. They write only in {}: {}",
            listed(&roots),
            stuck_naming("path")
        ))
    }

    fn writable(&self, path: &FsPath) -> bool {
        let lesson = path.extension().is_some_and(|end| end == "md")
            && self.reach.lessons.is_some()
            && path.parent() == self.reach.lessons.as_deref();
        lesson
            || (self.reach.write.iter().any(|root| path.starts_with(root))
                && !self.reach.closed.iter().any(|shut| in_any_case(path, shut)))
    }

    fn read(&self, given: &str) -> Result<(), String> {
        let open = self
            .settled(given)
            .is_some_and(|paths| paths.iter().all(|path| self.readable(path)));
        if open {
            Ok(())
        } else {
            Err(self.unread(given))
        }
    }

    fn readable(&self, path: &FsPath) -> bool {
        if path.starts_with(PROCESSES) {
            return false;
        }
        self.in_read_roots(path)
            || self.is_own_saved_output(path)
            || !(self.reach.denied.iter().any(|shut| in_any_case(path, shut))
                || is_same_file_as_any(path, &self.reach.denied))
    }

    fn in_read_roots(&self, path: &FsPath) -> bool {
        self.reach.read.iter().any(|root| path.starts_with(root))
    }

    fn is_own_saved_output(&self, path: &FsPath) -> bool {
        self.reach
            .denied
            .iter()
            .filter(|shut| shut.ends_with("projects"))
            .filter_map(|projects| path.strip_prefix(projects).ok())
            .any(|within| claude::is_own_saved_output(within, &self.reach.worktree))
    }

    fn searched(&self, given: Option<&serde_json::Value>) -> Result<PathBuf, String> {
        let given = match given {
            None | Some(serde_json::Value::Null) => match self.cwd.to_str() {
                Some(cwd) => cwd,
                None => return Err(self.unread("the working directory")),
            },
            Some(serde_json::Value::String(path)) => path,
            Some(_) => {
                return Err(format!(
                    "This search has a path that is not text, so it was refused: {}",
                    stuck_naming("path")
                ));
            }
        };
        let within = self
            .settled(given)
            .filter(|paths| paths.iter().all(|path| self.in_read_roots(path)))
            .and_then(|mut paths| paths.pop());
        match within {
            Some(path) if path.exists() => Ok(path),
            _ => Err(self.unread(given)),
        }
    }

    fn globbed(&self, path: Option<&serde_json::Value>, pattern: &str) -> Result<(), String> {
        let from = self.searched(path)?;
        let inside = |pattern: &String| {
            let head = match pattern.strip_prefix('/') {
                Some(rest) => format!("/{}", literal_head(rest)),
                None => literal_head(pattern),
            };
            !head.starts_with('~')
                && resolve(&from.join(head)).is_some_and(|path| self.in_read_roots(&path))
        };
        if !climbs(pattern) && alternatives_of(pattern).is_ok_and(|each| each.iter().all(inside)) {
            Ok(())
        } else {
            Err(self.unread(pattern))
        }
    }

    fn unread(&self, given: &str) -> String {
        format!(
            "{given} is not a path this session may read, so this call was refused. It may read and \
             search {}: {}",
            listed(&self.reach.read),
            stuck_naming("path")
        )
    }
}

fn listed(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|root| root.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn in_any_case(path: &FsPath, root: &FsPath) -> bool {
    let plain = |path: &FsPath| {
        let mut path = PathBuf::from(path.to_string_lossy().to_lowercase());
        while let Ok(within) = path.strip_prefix(DATA_VOLUME) {
            path = FsPath::new("/").join(within);
        }
        path
    };
    plain(path).starts_with(plain(root))
}

const DATA_VOLUME: &str = "/system/volumes/data";

fn is_same_file_as_any(path: &FsPath, roots: &[PathBuf]) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let named = |path: &FsPath| {
        let found = std::fs::metadata(path).ok()?;
        Some((found.dev(), found.ino()))
    };
    let shut: Vec<_> = roots.iter().filter_map(|root| named(root)).collect();
    path.ancestors()
        .filter_map(named)
        .any(|found| shut.contains(&found))
}

fn without_climbs(path: &FsPath) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

fn fetched_host(given: &str) -> Result<String, String> {
    let refused = || {
        format!(
            "WebFetch reads an http or https url that names a host, and {given:?} is not one, so it \
             was refused: {}",
            stuck_naming("host")
        )
    };
    let url = url::Url::parse(given).map_err(|_| refused())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(refused());
    }
    let host = match url.host().ok_or_else(refused)? {
        url::Host::Domain(name) => name.trim_end_matches('.').to_lowercase(),
        url::Host::Ipv4(at) => at.to_string(),
        url::Host::Ipv6(at) => at.to_string(),
    };
    if host.is_empty() {
        return Err(refused());
    }
    Ok(host)
}

const LOOKED_UP_WITHIN: Duration = Duration::from_secs(2);

async fn host_outside(
    host: &str,
    hosts: &[String],
    lookup: impl Future<Output = std::io::Result<Vec<IpAddr>>>,
) -> Result<(), String> {
    let refused = |why: &str| {
        Err(format!(
            "{host} {why}, so this fetch was refused: {}",
            stuck_naming("host")
        ))
    };
    let unanswered = || {
        Err(format!(
            "{host} could not be looked up, so this fetch was refused unchecked. This is not a \
             refusal of the host. Wait a few seconds, then make the same call again. If it still \
             cannot be looked up, {}",
            stuck_naming("host")
        ))
    };
    let own = "is this machine or a machine of the fleet";
    let named = |name: &String| name.trim_end_matches('.').eq_ignore_ascii_case(host);
    if host == "localhost" || host.ends_with(".localhost") || hosts.iter().any(named) {
        return refused(own);
    }
    let found = match host.parse::<IpAddr>() {
        Ok(at) => vec![at],
        Err(_) => match tokio::time::timeout(LOOKED_UP_WITHIN, lookup).await {
            Ok(Ok(found)) if !found.is_empty() => found,
            _ => return unanswered(),
        },
    };
    let fleet: Vec<IpAddr> = hosts
        .iter()
        .filter_map(|host| host.parse::<IpAddr>().ok())
        .map(plain_address)
        .collect();
    let closed = |at: IpAddr| fleet.contains(&at) || is_own_address(at);
    if found.into_iter().map(plain_address).any(closed) {
        return refused(own);
    }
    Ok(())
}

fn plain_address(at: IpAddr) -> IpAddr {
    match at.to_canonical() {
        IpAddr::V6(v6) => match v6.segments() {
            [0x64, 0xff9b, 0, 0, 0, 0, high, low] => {
                IpAddr::V4((u32::from(high) << 16 | u32::from(low)).into())
            }
            _ => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

fn is_own_address(at: IpAddr) -> bool {
    let tailnet = match at {
        IpAddr::V4(v4) => matches!(v4.octets(), [100, 64..=127, ..]),
        IpAddr::V6(v6) => v6.segments().starts_with(&[0xfd7a, 0x115c, 0xa1e0]),
    };
    tailnet || at.is_loopback() || at.is_unspecified()
}

struct Within {
    base: Option<PathBuf>,
    worktree: Option<PathBuf>,
    roots: Vec<PathBuf>,
    projects: Option<PathBuf>,
    conversation: Option<String>,
}

impl Within {
    fn of(
        worktree: &FsPath,
        folder: &FsPath,
        projects: Option<&FsPath>,
        payload: &serde_json::Value,
    ) -> Self {
        let worktree = std::fs::canonicalize(worktree).ok();
        let roots = worktree
            .iter()
            .cloned()
            .chain(std::fs::canonicalize(folder).ok())
            .collect();
        Self {
            base: worktree.clone(),
            worktree,
            roots,
            projects: projects.and_then(|at| std::fs::canonicalize(at).ok()),
            conversation: payload
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        }
    }

    fn from_folder(base: &FsPath, worktree: &FsPath, messages: &FsPath) -> Self {
        let worktree = std::fs::canonicalize(worktree).ok();
        let roots = worktree
            .iter()
            .cloned()
            .chain(std::fs::canonicalize(messages).ok())
            .collect();
        Self {
            base: std::fs::canonicalize(base).ok(),
            worktree,
            roots,
            projects: None,
            conversation: None,
        }
    }

    fn search(&self, path: Option<&serde_json::Value>) -> Result<(), String> {
        match path {
            None | Some(serde_json::Value::Null) => match &self.worktree {
                Some(_) => Ok(()),
                None => Err(
                    "The seat's workspace could not be resolved, so this search was refused."
                        .to_owned(),
                ),
            },
            Some(serde_json::Value::String(path)) => self.check_search(path),
            Some(_) => Err("A search whose path is not text was refused.".to_owned()),
        }
    }

    fn check(&self, given: &str) -> Result<(), String> {
        self.checked(given, Self::inside)
    }

    fn check_search(&self, given: &str) -> Result<(), String> {
        self.checked(given, Self::searchable)
    }

    fn checked(&self, given: &str, allowed: fn(&Self, &FsPath) -> bool) -> Result<(), String> {
        let unresolved = || format!("{given} could not be resolved, so this read was refused.");
        let Some(base) = &self.base else {
            return Err(unresolved());
        };
        if given.starts_with('~') {
            return Err(unresolved());
        }
        let real = resolve(&base.join(given)).ok_or_else(unresolved)?;
        if allowed(self, &real) {
            Ok(())
        } else {
            Err(format!(
                "{given} is outside this seat's workspace and its message files, so this read was refused."
            ))
        }
    }

    fn inside(&self, real: &FsPath) -> bool {
        self.in_roots(real) || self.is_saved_output(real)
    }

    fn searchable(&self, real: &FsPath) -> bool {
        self.in_roots(real) || (self.is_saved_output(real) && real.is_file())
    }

    fn in_roots(&self, real: &FsPath) -> bool {
        self.roots.iter().any(|root| real.starts_with(root))
    }

    fn is_saved_output(&self, real: &FsPath) -> bool {
        let (Some(worktree), Some(projects), Some(conversation)) =
            (&self.worktree, &self.projects, &self.conversation)
        else {
            return false;
        };
        real.strip_prefix(projects)
            .is_ok_and(|within| claude::is_seat_saved_output(within, worktree, conversation))
    }
}

fn follow(path: &FsPath) -> Option<PathBuf> {
    let mut missing = false;
    let walked = walk(FsPath::new("/"), path, |step| match step {
        Step::Up => !missing,
        Step::Into(next, _) if has_no_fixed_target(next) => false,
        Step::Into(_, Ok(_)) => true,
        Step::Into(_, Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            missing = true;
            true
        }
        Step::Into(_, Err(_)) => false,
    });
    walked.ok().and_then(|walked| walked.end)
}

fn has_no_fixed_target(path: &FsPath) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let (Some(parent), Some(name)) = (path.parent(), name) else {
        return false;
    };
    let process = matches!(name, "self" | "thread-self") || name.parse::<u32>().is_ok();
    (parent == FsPath::new("/proc") && process)
        || (parent == FsPath::new("/dev") && matches!(name, "fd" | "stdin" | "stdout" | "stderr"))
        || (parent == FsPath::new("/")
            && [".vol", ".nofollow", ".resolve"]
                .iter()
                .any(|by| name.eq_ignore_ascii_case(by)))
}

fn resolve(path: &FsPath) -> Option<PathBuf> {
    let followed = follow(path)?;
    let mut missing = Vec::new();
    let mut at = followed.as_path();
    loop {
        match std::fs::canonicalize(at) {
            Ok(mut real) => {
                real.extend(missing.iter().rev());
                return Some(real);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(at.file_name()?.to_owned());
                at = at.parent()?;
            }
            Err(_) => return None,
        }
    }
}

fn stays_inside(
    key: &str,
    pattern: Option<&serde_json::Value>,
    needed: bool,
) -> Result<(), String> {
    let pattern = match pattern {
        None | Some(serde_json::Value::Null) if !needed => return Ok(()),
        Some(serde_json::Value::String(pattern)) => pattern,
        _ => return Err(format!("A search whose {key} is not text was refused.")),
    };
    if pattern.starts_with(['/', '~']) || climbs(pattern) {
        return Err(format!(
            "The {key} {pattern} reaches outside this seat's workspace, so this read was refused."
        ));
    }
    Ok(())
}

const MOST_ALTERNATIVES: usize = 64;
const MOST_BRACES: usize = 16;
const MOST_PATTERN_BYTES: usize = 1024;

const SEAT_ANSWER_WITHIN: Duration = Duration::from_secs(claude::SEAT_CHECK_SECONDS - 1);

fn counts_refusal(elapsed: Duration) -> bool {
    elapsed < Duration::from_secs(claude::SEAT_CHECK_SECONDS)
}

#[derive(Clone, Copy)]
struct Budget {
    matched: usize,
    searched: usize,
}

const BUDGET: Budget = Budget {
    matched: 50_000,
    searched: 1_000_000,
};

fn heads_inside(
    within: &Within,
    key: &str,
    path: Option<&serde_json::Value>,
    pattern: Option<&serde_json::Value>,
    budget: Budget,
    answer_by: std::time::Instant,
) -> Result<(), Refusal> {
    let Some(pattern) = pattern.and_then(serde_json::Value::as_str) else {
        return Ok(());
    };
    let outside = || {
        Refusal::counted(format!(
            "The {key} {pattern} reaches outside this seat's workspace, so this read was refused."
        ))
    };
    let alternatives = alternatives_of(pattern).map_err(|over| {
        let found = match over {
            Over::Bytes => format!("is longer than {MOST_PATTERN_BYTES} bytes"),
            Over::Braces => format!("{pattern} has more than {MOST_BRACES} braces"),
            Over::Alternatives => {
                format!("{pattern} has more than {MOST_ALTERNATIVES} alternatives")
            }
        };
        Refusal::counted(format!("The {key} {found}, so this read was refused."))
    })?;
    let base = path.and_then(serde_json::Value::as_str).unwrap_or_default();
    let mut walk = Walk {
        within,
        budget,
        deadline: answer_by,
        now: &std::time::Instant::now,
    };
    for alternative in alternatives {
        let head = literal_head(&alternative);
        let joined = match (base.is_empty(), head.is_empty()) {
            (true, _) => head.clone(),
            (false, true) => base.to_owned(),
            (false, false) => format!("{base}/{head}"),
        };
        if !head.is_empty() {
            within.check_search(&joined).map_err(|_| outside())?;
        }
        let parts = parts_past(&alternative, &head);
        if parts.is_empty() {
            continue;
        }
        let root = within
            .base
            .as_ref()
            .and_then(|base| resolve(&base.join(&joined)))
            .ok_or_else(outside)?;
        walk.from(root, &parts).map_err(|stray| {
            let gave_up = |reason: String| Refusal {
                reason: format!("{reason} {NARROWER}"),
                counted: false,
            };
            match stray {
                Stray::Outside => outside(),
                Stray::Unchecked => Refusal::counted(format!(
                    "The {key} {pattern} matches a folder or link that could not be checked, so this read was refused."
                )),
                Stray::TooMany => gave_up(format!(
                    "The {key} {pattern} can match more than {} folders to check, so this read was refused.",
                    budget.matched
                )),
                Stray::TooWide => gave_up(format!(
                    "The {key} {pattern} searches more than {} folders, so this read was refused.",
                    budget.searched
                )),
                Stray::TooSlow => gave_up(format!(
                    "The {key} {pattern} took too long to check, so this read was refused."
                )),
            }
        })?;
    }
    Ok(())
}

const NARROWER: &str = "Nothing in it was found outside this seat's workspace. Name a folder in \
     path, or use fewer wildcard folders, and ask again.";

fn parts_past<'a>(alternative: &'a str, head: &str) -> Vec<&'a str> {
    let parts: Vec<&str> = alternative.split('/').collect();
    let headed = if head.is_empty() {
        0
    } else {
        head.split('/').count()
    };
    let rest = parts.get(headed..).unwrap_or_default();
    let between = &rest[..rest.len().saturating_sub(1)];
    match between.iter().rposition(|part| *part != "**") {
        None => Vec::new(),
        Some(last) => between[..=last].to_vec(),
    }
}

enum Stray {
    Outside,
    TooMany,
    TooWide,
    Unchecked,
    TooSlow,
}

struct Walk<'a> {
    within: &'a Within,
    budget: Budget,
    deadline: std::time::Instant,
    now: &'a dyn Fn() -> std::time::Instant,
}

fn gone(error: &std::io::Error) -> Result<(), Stray> {
    if error.kind() == std::io::ErrorKind::NotFound {
        Ok(())
    } else {
        Err(Stray::Unchecked)
    }
}

impl Walk<'_> {
    fn in_time(&self) -> Result<(), Stray> {
        if (self.now)() >= self.deadline {
            Err(Stray::TooSlow)
        } else {
            Ok(())
        }
    }

    fn spend(&mut self, any_depth: bool) -> Result<(), Stray> {
        self.in_time()?;
        let (left, empty) = if any_depth {
            (&mut self.budget.searched, Stray::TooWide)
        } else {
            (&mut self.budget.matched, Stray::TooMany)
        };
        *left = left.checked_sub(1).ok_or(empty)?;
        Ok(())
    }

    fn from(&mut self, root: PathBuf, parts: &[&str]) -> Result<(), Stray> {
        let mut seen = std::collections::HashSet::new();
        let mut folders = vec![(root, 0)];
        while let Some((folder, at)) = folders.pop() {
            self.in_time()?;
            let Some(part) = parts.get(at).copied() else {
                continue;
            };
            if !seen.insert((folder.clone(), at)) {
                continue;
            }
            let entries = match std::fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    gone(&error)?;
                    continue;
                }
            };
            let any_depth = part == "**";
            if any_depth {
                folders.push((folder.clone(), at + 1));
            }
            for entry in entries {
                self.in_time()?;
                let entry = entry.map_err(|_| Stray::Unchecked)?;
                if !any_depth && !part_matches(part, &entry.file_name().to_string_lossy()) {
                    continue;
                }
                let kind = match entry.file_type() {
                    Ok(kind) => kind,
                    Err(error) => {
                        gone(&error)?;
                        continue;
                    }
                };
                if !kind.is_dir() && !kind.is_symlink() {
                    continue;
                }
                self.spend(any_depth)?;
                let next = if kind.is_symlink() {
                    match std::fs::canonicalize(entry.path()) {
                        Ok(real) if self.within.searchable(&real) => real,
                        Ok(_) if any_depth => continue,
                        Ok(_) => return Err(Stray::Outside),
                        Err(error) => {
                            gone(&error)?;
                            continue;
                        }
                    }
                } else {
                    entry.path()
                };
                match std::fs::metadata(&next) {
                    Ok(found) if found.is_dir() => {
                        folders.push((next, if any_depth { at } else { at + 1 }));
                    }
                    Ok(_) => {}
                    Err(error) => gone(&error)?,
                }
            }
        }
        Ok(())
    }
}

fn folds(c: char) -> impl Iterator<Item = char> {
    std::iter::once(c)
        .chain(c.to_lowercase())
        .chain(c.to_uppercase())
}

fn same(a: char, b: char) -> bool {
    folds(a).any(|x| folds(b).any(|y| x == y))
}

fn part_matches(part: &str, name: &str) -> bool {
    if part.contains('(') {
        return true;
    }
    let part: Vec<char> = part.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        let step = match part.get(p) {
            Some('*') => {
                star = Some((p + 1, n));
                p += 1;
                continue;
            }
            Some('?') => Some(p + 1),
            Some('[') => match class_at(&part, p) {
                Some((matched, after)) => matched(name[n]).then_some(after),
                None => return true,
            },
            Some('\\') => part
                .get(p + 1)
                .filter(|escaped| same(**escaped, name[n]))
                .map(|_| p + 2),
            Some(literal) => same(*literal, name[n]).then_some(p + 1),
            None => None,
        };
        match (step, star) {
            (Some(after), _) => {
                p = after;
                n += 1;
            }
            (None, Some((after_star, from))) => {
                p = after_star;
                n = from + 1;
                star = Some((after_star, from + 1));
            }
            (None, None) => return false,
        }
    }
    part[p..].iter().all(|c| *c == '*')
}

fn class_at(part: &[char], open: usize) -> Option<(impl Fn(char) -> bool, usize)> {
    let mut at = open + 1;
    let negated = matches!(part.get(at), Some('!' | '^'));
    if negated {
        at += 1;
    }
    let first = at;
    let mut ranges = Vec::new();
    loop {
        let c = *part.get(at)?;
        if c == ']' && at > first {
            break;
        }
        if c == '[' && part.get(at + 1) == Some(&':') {
            return None;
        }
        let low = if c == '\\' {
            at += 1;
            *part.get(at)?
        } else {
            c
        };
        if part.get(at + 1) == Some(&'-') && part.get(at + 2).is_some_and(|end| *end != ']') {
            ranges.push((low, part[at + 2]));
            at += 3;
        } else {
            ranges.push((low, low));
            at += 1;
        }
    }
    let matched = move |c: char| {
        folds(c).any(|x| ranges.iter().any(|(low, high)| (*low..=*high).contains(&x)) != negated)
    };
    Some((matched, at + 1))
}

fn literal_head(pattern: &str) -> String {
    pattern
        .split('/')
        .take_while(|part| !part.contains(['*', '?', '[', '{', '}', '\\', '(']))
        .collect::<Vec<_>>()
        .join("/")
}

enum Over {
    Bytes,
    Braces,
    Alternatives,
}

fn climbs(pattern: &str) -> bool {
    pattern.split(['/', '{', '}', ',']).any(|part| part == "..")
}

fn alternatives_of(pattern: &str) -> Result<Vec<String>, Over> {
    if pattern.len() > MOST_PATTERN_BYTES {
        return Err(Over::Bytes);
    }
    if pattern.matches('{').count() > MOST_BRACES {
        return Err(Over::Braces);
    }
    let mut alternatives = Vec::new();
    match expand(pattern, &mut alternatives) {
        true => Ok(alternatives),
        false => Err(Over::Alternatives),
    }
}

fn expand(pattern: &str, into: &mut Vec<String>) -> bool {
    let Some(open) = pattern.find('{') else {
        into.push(pattern.to_owned());
        return into.len() <= MOST_ALTERNATIVES;
    };
    let mut depth = 0;
    let mut parts = Vec::new();
    let mut start = open + 1;
    let mut close = None;
    for (at, c) in pattern[open..].char_indices().map(|(i, c)| (open + i, c)) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    parts.push(&pattern[start..at]);
                    close = Some(at);
                    break;
                }
            }
            ',' if depth == 1 => {
                parts.push(&pattern[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        into.push(pattern.to_owned());
        return into.len() <= MOST_ALTERNATIVES;
    };
    let (before, after) = (&pattern[..open], &pattern[close + 1..]);
    parts
        .into_iter()
        .all(|part| expand(&format!("{before}{part}{after}"), into))
}

/// The text a hook carries that is kept whole for a factory session: a `Stop`'s or `StopFailure`'s
/// `last_assistant_message`, a `Notification`'s `message`, and the call a `PermissionRequest`
/// asks about or a `PreToolUse` makes, in the same words ([`asked`]), empty when absent.
fn text_of(hook: Hook, payload: &serde_json::Value) -> String {
    let key = match hook {
        Hook::Stop | Hook::StopAwaitingBackground | Hook::StopFailure => "last_assistant_message",
        Hook::Notification => "message",
        Hook::PermissionRequest | Hook::CodexPermissionRequest | Hook::PreToolUse => {
            return asked(payload);
        }
        _ => return String::new(),
    };
    payload
        .get(key)
        .and_then(|text| text.as_str())
        .unwrap_or_default()
        .to_owned()
}

const TASK_NOTICE: &str = "<task-notification>";

struct Prompted {
    conversation: String,
    transcript: Option<String>,
    notice: bool,
}

struct Said {
    text: String,
    api_error: Option<String>,
    prompted: Option<Prompted>,
    transcript: Option<String>,
    ran_model: Option<String>,
    turn_id: String,
    ran_command: bool,
}

fn ran_command_of(hook: Hook, payload: &serde_json::Value) -> bool {
    hook == Hook::SessionStart && matches!(payload["source"].as_str(), Some("clear" | "resume"))
}

fn transcript_of(payload: &serde_json::Value) -> Option<&str> {
    payload
        .get("transcript_path")
        .and_then(|path| path.as_str())
        .filter(|path| !path.is_empty())
}

fn turn_id_of(payload: &serde_json::Value) -> &str {
    payload
        .get("turn_id")
        .and_then(|id| id.as_str())
        .unwrap_or_default()
}

fn ran_model_of(payload: &serde_json::Value) -> Option<&str> {
    if payload.get("agent_id").is_some_and(|id| !id.is_null()) {
        return None;
    }
    payload
        .get("model")
        .and_then(|model| model.as_str())
        .filter(|model| !model.is_empty())
}

fn prompted_of(hook: Hook, payload: &serde_json::Value) -> Option<Prompted> {
    if hook != Hook::UserPromptSubmit {
        return None;
    }
    let conversation = payload.get("session_id")?.as_str()?;
    if conversation.is_empty() || conversation.starts_with('-') {
        return None;
    }
    Some(Prompted {
        conversation: conversation.to_owned(),
        transcript: transcript_of(payload).map(str::to_owned),
        notice: payload
            .get("prompt")
            .and_then(|prompt| prompt.as_str())
            .is_some_and(|prompt| prompt.starts_with(TASK_NOTICE)),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Ending {
    Completed,
    Failed { error: String, agent_at_work: bool },
}

impl Ending {
    fn of(hook: Hook, payload: &serde_json::Value) -> Option<Self> {
        let text = |key: &str| payload.get(key).and_then(|value| value.as_str());
        let agent_at_work = hook == Hook::StopAwaitingBackground;
        let ended = match agent_at_work {
            true => Hook::from_name(text("hook_event_name")?),
            false => hook,
        };
        match ended {
            Hook::Stop => Some(Self::Completed),
            Hook::StopFailure => Some(Self::Failed {
                error: text("error").unwrap_or(UNKNOWN).to_owned(),
                agent_at_work,
            }),
            _ => None,
        }
    }

    fn turn_on(&self, provider: Provider) -> Option<TurnEnd> {
        match self {
            Self::Failed { error, .. } if provider == Provider::Grok => {
                (error == SIGN_IN_REFUSED).then_some(TurnEnd::Refused)
            }
            _ => self.turn(),
        }
    }

    fn turn(&self) -> Option<TurnEnd> {
        match self {
            Self::Completed => Some(TurnEnd::Completed),
            Self::Failed { error, .. } if error == RATE_LIMIT => Some(TurnEnd::RateLimited),
            Self::Failed { error, .. } if REFUSED.contains(&error.as_str()) => {
                Some(TurnEnd::Refused)
            }
            Self::Failed { .. } => None,
        }
    }

    fn api_error(&self) -> Option<&str> {
        match self {
            Self::Failed {
                error,
                agent_at_work: false,
            } => Some(error),
            _ => None,
        }
    }
}

/// What a `PermissionRequest` asks about, one fact a line: `Tool:` and the tool's name, then
/// `Command:` and a `Bash` command, or `Input:` and what another tool acts on ([`acts_on`], as
/// the brief shows a call), or `Input fields:` and only the names of its input's fields when it
/// names none of those, since the values can be anything, then `Asked by:` when a subagent made
/// the call.
fn asked(payload: &serde_json::Value) -> String {
    let field = |key: &str| {
        payload
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|text| !text.is_empty())
    };
    let name = field("tool_name").unwrap_or("unknown");
    let mut lines = vec![format!("Tool: {name}")];
    if let Some(input) = payload.get("tool_input").filter(|input| !input.is_null()) {
        lines.push(match acts_on(name, input).filter(|on| !on.is_empty()) {
            Some(command) if name == "Bash" => format!("Command: {command}"),
            Some(on) => format!("Input: {on}"),
            None => {
                let keys: Vec<&str> = input
                    .as_object()
                    .map(|fields| fields.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                format!("Input fields: {}", keys.join(", "))
            }
        });
    }
    if let Some(kind) = field("agent_type") {
        lines.push(format!("Asked by: a {kind} subagent"));
    }
    lines.join("\n")
}

struct Known {
    live: crate::secrets::Hider,
    store: Option<Arc<crate::secrets::Hider>>,
}

impl Hides for Known {
    fn hidden(&self, text: &str) -> Option<String> {
        let store = self.store.as_ref()?;
        Some(store.hide_with(text, &self.live, HIDDEN))
    }
}

impl Inner {
    fn known(&self) -> impl FnOnce() -> Known + Send + 'static {
        let mut live = self.live_secrets();
        live.extend(
            lock(&self.live)
                .values()
                .flat_map(|live| live.also_hide.clone()),
        );
        let store = self.secrets.get().cloned();
        move || Known {
            live: crate::secrets::Hider::from_values(&live),
            store: store.and_then(|store| match store.hider() {
                Ok(hider) => Some(hider),
                Err(error) => {
                    tracing::warn!(%error, "a step is kept without its text");
                    None
                }
            }),
        }
    }
}

async fn note(inner: &Inner, live: &Live, payload: serde_json::Value, at: u64) -> bool {
    let (known, provider) = (inner.known(), live.provider);
    let read = super::blocking(move || arrival_of(provider, &payload, &known())).await;
    let arrival = match read {
        Ok(arrival) => arrival,
        Err(error) => {
            tracing::warn!(session = %live.id, %error, "a step was not kept");
            return true;
        }
    };
    let counts = lock(&live.brief).take(arrival, at);
    match counts {
        Counts::Yes => true,
        Counts::No => false,
        Counts::UnlessIdle => live.body.lock().await.state != SessionState::Idle,
    }
}

fn arrival_of(provider: Provider, payload: &serde_json::Value, hides: &impl Hides) -> Arrival {
    let arrival = Arrival::read(payload, hides);
    match (provider, arrival) {
        (Provider::Codex | Provider::Antigravity, Arrival::Failed(_)) => Arrival::Nothing,
        (
            Provider::Codex,
            Arrival::Ended {
                said,
                whole,
                failed,
                ..
            },
        ) => Arrival::Ended {
            said,
            whole,
            failed,
            silent: Hook::from_codex_payload(payload) == Some(Hook::Stop)
                && payload["last_assistant_message"].is_null(),
        },
        (_, arrival) => arrival,
    }
}

#[cfg(test)]
fn note_for(
    brief: &mut Brief,
    provider: Provider,
    payload: &serde_json::Value,
    hides: &impl Hides,
    at: u64,
) {
    brief.take(arrival_of(provider, payload, hides), at);
}

/// Applies `hook` until the store takes it, for [`KEEP_TRYING_FOR`]. A factory session's hook is
/// prepared once. A person's, a build's, a Codex seat's or a Grok seat's prompt also records its conversation.
async fn apply(
    inner: &Inner,
    live: &Arc<Live>,
    hook: Hook,
    said: &Said,
    at_rest: Option<bool>,
    give_up_at: Instant,
) -> StatusCode {
    if let Some(path) = &said.transcript {
        inner.keep_transcript(live.id, path).await;
    }
    let mut backoff = Backoff::new();
    let mut prepared = false;
    let notice = said
        .prompted
        .as_ref()
        .is_some_and(|prompted| prompted.notice);
    let heeded = Heeded::of(hook, &said.text, said.api_error.as_deref(), notice);
    let mut unheeded = heeded.as_ref();
    let at = super::now();
    let ran_model = said.ran_model.as_deref();
    let factory = lock(&inner.factory).marks.contains_key(&live.id);
    let ran_command = said.ran_command && live.body.lock().await.state != SessionState::Starting;
    let seat = matches!(live.provider, Provider::Codex | Provider::Grok);
    let records_it = {
        let body = live.body.lock().await;
        let kept_review = body
            .review
            .as_ref()
            .is_some_and(|review| review.pull_request.is_some());
        seat || body.run.is_some() || (kept_review && body.conversation.is_none())
    };
    let captured = match &said.prompted {
        Some(prompted) if factory && records_it => Some((
            prompted.conversation.as_str(),
            prompted.transcript.as_deref(),
        )),
        _ => None,
    };
    loop {
        let kept = match at_rest {
            Some(at_rest) => inner.mark_at_rest(live, at_rest).await,
            None => Ok(()),
        };
        let kept = match (kept, unheeded) {
            (Ok(()), Some(heeded)) => inner.heed(live, heeded).await,
            (kept, _) => kept,
        };
        if kept.is_ok() {
            unheeded = None;
        }
        let tried = if let Err(error) = kept {
            Err(error)
        } else if factory {
            inner
                .hook_step(
                    live,
                    hook,
                    &said.text,
                    said.api_error.as_deref(),
                    &said.turn_id,
                    captured,
                    ran_model,
                    &mut prepared,
                    at,
                )
                .await
        } else if let Some(prompted) = &said.prompted {
            inner
                .prompted(
                    live,
                    &prompted.conversation,
                    prompted.transcript.as_deref(),
                    ran_model,
                    prompted.notice,
                    at,
                )
                .await
        } else {
            inner.hooked(live, hook, ran_model, at).await
        };
        let error = match tried {
            Ok(_) => {
                if matches!(heeded, Some(Heeded::Prompt)) {
                    let terminal = live.body.lock().await.terminal;
                    inner.terminals.prompted(terminal).await;
                } else if ran_command {
                    let body = live.body.lock().await;
                    inner.terminals.handled(body.terminal).await;
                    inner.settle_if_idle(&body).await;
                }
                return StatusCode::NO_CONTENT;
            }
            Err(error) => error,
        };
        if !again(&mut backoff, give_up_at, live.id, &error).await {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
}

async fn again(
    backoff: &mut Backoff,
    give_up_at: Instant,
    session: SessionId,
    error: &super::SessionError,
) -> bool {
    let wait = backoff.next_wait();
    if Instant::now() + wait >= give_up_at {
        tracing::error!(session = %session, %error, "hook not recorded");
        return false;
    }
    if backoff.first_failure() {
        tracing::warn!(session = %session, %error, "hook not recorded; trying again");
    }
    tokio::time::sleep(wait).await;
    true
}

const RATE_LIMIT: &str = "rate_limit";

const SIGN_IN_REFUSED: &str = "authentication_failed";

const REFUSED: [&str; 2] = [SIGN_IN_REFUSED, "billing_error"];

const SERVER_ERROR: &str = "server_error";

const UNKNOWN: &str = "unknown";

const CODEX_TURN_KINDS: [&str; 2] = ["sampling", "foreground_compaction"];

const CODEX_LOST_CONNECTION: &str = "Connection failed: error sending request";

const CODEX_CUT_OFF_ANSWER: &str = "stream disconnected before completion: ";

const CODEX_PASSING_TEXTS: [&str; 3] = [
    CODEX_LOST_CONNECTION,
    CODEX_CUT_OFF_ANSWER,
    "We’re currently experiencing high demand, which may cause temporary errors.",
];

const CODEX_SPENT_QUOTA: &str = "Quota exceeded. Check your plan and billing details.";

const CODEX_PLAN_LIMITS: [&str; 4] = [
    " usage limit ",
    " usage limits ",
    " plan limit ",
    " plan limits ",
];

const CODEX_SHORT_WINDOWS: [&str; 3] = [" per second ", " per minute ", " per hour "];

const CODEX_TIME_FOLLOWS: [&str; 3] = [" retry in ", " retry after ", " try again in "];

const CODEX_SHORT_TIMES: [&str; 8] = [
    "moment", "moments", "second", "seconds", "minute", "minutes", "hour", "hours",
];

const CODEX_STATUS_FOLLOWS: [&str; 2] =
    ["unexpected status ", "exceeded retry limit, last status: "];

fn codex_failed_turn(payload: &serde_json::Value, on_a_plan: bool) -> Option<serde_json::Value> {
    let text = |key: &str| payload.get(key).and_then(serde_json::Value::as_str);
    let own_thread = text("thread_id").is_some_and(|thread| text("session_id") == Some(thread));
    let failed = Hook::from_codex_payload(payload) == Some(Hook::PostModelRequest)
        && text("status") == Some("failed")
        && text("kind").is_some_and(|kind| CODEX_TURN_KINDS.contains(&kind))
        && own_thread;
    failed.then(|| {
        serde_json::json!({
            "hook_event_name": Hook::StopFailure.name(),
            "session_id": payload["session_id"],
            "transcript_path": payload["transcript_path"],
            "model": payload["model"],
            "turn_id": payload["turn_id"],
            "error": codex_api_error(text("error"), &CODEX_PASSING_TEXTS, on_a_plan),
        })
    })
}

fn codex_api_error(message: Option<&str>, passing_texts: &[&str], on_a_plan: bool) -> &'static str {
    let [refused, unpaid] = REFUSED;
    let message = message.unwrap_or_default();
    match codex_status(message) {
        Some(401 | 403) => refused,
        Some(402) => unpaid,
        _ if on_a_plan && says_the_plan_is_at_its_limit(message) => unpaid,
        Some(429) if says_the_quota_is_spent(message) => unpaid,
        None if message == CODEX_SPENT_QUOTA => unpaid,
        Some(429 | 500..=599) => SERVER_ERROR,
        _ if says_the_failure_passes(message, passing_texts) => SERVER_ERROR,
        _ => UNKNOWN,
    }
}

fn says_the_failure_passes(message: &str, passing_texts: &[&str]) -> bool {
    passing_texts.iter().any(|text| match *text {
        CODEX_CUT_OFF_ANSWER => message.starts_with(CODEX_CUT_OFF_ANSWER),
        whole => message == whole,
    })
}

fn codex_status(message: &str) -> Option<u16> {
    let rest = CODEX_STATUS_FOLLOWS
        .iter()
        .find_map(|before| message.strip_prefix(before))?;
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    (digits.len() == 3).then(|| digits.parse().ok()).flatten()
}

fn says_the_plan_is_at_its_limit(message: &str) -> bool {
    let said = message.split(", url: ").next().unwrap_or_default();
    let words = spaced_words(said);
    CODEX_PLAN_LIMITS.iter().any(|text| words.contains(text))
}

fn says_the_quota_is_spent(message: &str) -> bool {
    let has_any = |texts: &[&str]| texts.iter().any(|text| message.contains(text));
    has_any(&[CODEX_SPENT_QUOTA, "exceeded your current quota"]) && !says_the_limit_passes(message)
}

fn says_the_limit_passes(message: &str) -> bool {
    let words = spaced_words(message);
    let starts_with_a_time = |rest: &str| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            || rest
                .split(' ')
                .take(4)
                .any(|word| CODEX_SHORT_TIMES.contains(&word))
    };
    let names_a_time = |before: &str| words.split(before).skip(1).any(starts_with_a_time);
    CODEX_SHORT_WINDOWS.iter().any(|text| words.contains(text))
        || CODEX_TIME_FOLLOWS.iter().any(|before| names_a_time(before))
}

fn spaced_words(message: &str) -> String {
    let mut words = String::from(" ");
    let mut before = ' ';
    for c in message.chars() {
        let starts_a_word = before.is_ascii_lowercase() && c.is_ascii_uppercase();
        let ends_a_word = !c.is_ascii_alphanumeric();
        if (starts_a_word || ends_a_word) && !words.ends_with(' ') {
            words.push(' ');
        }
        if !ends_a_word {
            words.push(c.to_ascii_lowercase());
        }
        before = c;
    }
    words.push(' ');
    words
}

async fn already_failed(
    inner: &Inner,
    session: SessionId,
    turn_id: &str,
    give_up_at: Instant,
) -> Result<bool, StatusCode> {
    let mut backoff = Backoff::new();
    loop {
        let error = match inner.turn_failed(session, turn_id).await {
            Ok(failed) => return Ok(failed),
            Err(error) => error,
        };
        if !again(&mut backoff, give_up_at, session, &error).await {
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    }
}

fn limit_by(session: SessionId, name: Option<&str>) -> AtLimit {
    let name = name.filter(|name| !name.is_empty()).map_or_else(
        || session.to_string().chars().take(8).collect(),
        str::to_owned,
    );
    AtLimit { session, name }
}

async fn mark_account(inner: &Inner, live: &Live, end: TurnEnd, give_up_at: Instant) -> StatusCode {
    let (on, by) = {
        let body = live.body.lock().await;
        let Some(on) = body.account.clone() else {
            return StatusCode::NO_CONTENT;
        };
        (on, limit_by(body.id, body.name.as_deref()))
    };
    let mut backoff = Backoff::new();
    loop {
        let error = match inner.login.turn_ended(live.provider, &on, end, &by).await {
            Ok(()) => return StatusCode::NO_CONTENT,
            Err(error) => error,
        };
        if !again(&mut backoff, give_up_at, live.id, &error).await {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
}

/// Whether `a` and `b` are equal bytes, taking the same time for any two of one length.
pub(super) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    fn asked(payload: serde_json::Value) -> String {
        text_of(Hook::PermissionRequest, &payload)
    }

    #[test]
    fn a_permission_request_keeps_the_tool_and_its_command() {
        assert_eq!(
            asked(json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "Bash",
                "tool_input": {"command": "rm -rf \"$(cat .factory/warp-dir)\"", "description": "Clean up"},
                "permission_suggestions": [],
            })),
            "Tool: Bash\nCommand: rm -rf \"$(cat .factory/warp-dir)\""
        );
    }

    #[test]
    fn a_permission_request_from_a_subagent_says_which_kind_asked() {
        assert_eq!(
            asked(json!({
                "tool_name": "Bash",
                "tool_input": {"command": "cd $W && python3 - <<'EOF'\nprint(1)\nEOF"},
                "agent_id": "a2b86f9ab36581028",
                "agent_type": "general-purpose",
            })),
            "Tool: Bash\nCommand: cd $W && python3 - <<'EOF'\nprint(1)\nEOF\nAsked by: a general-purpose subagent"
        );
    }

    #[test]
    fn a_permission_request_for_another_tool_keeps_what_it_acts_on() {
        assert_eq!(
            asked(
                json!({"tool_name": "Write", "tool_input": {"file_path": "/w/.claude/settings.json", "content": "{}"}})
            ),
            "Tool: Write\nInput: /w/.claude/settings.json"
        );
        assert_eq!(
            asked(
                json!({"tool_name": "WebFetch", "tool_input": {"url": "https://example.com", "prompt": "read"}})
            ),
            "Tool: WebFetch\nInput: https://example.com"
        );
        // What a tool acts on is chosen by its name, as the brief shows a call: a Grep's
        // pattern, not the folder it searches.
        assert_eq!(
            asked(json!({"tool_name": "Grep", "tool_input": {"pattern": "TODO", "path": "src"}})),
            "Tool: Grep\nInput: TODO"
        );
        // A tool whose input has none of the known fields names only its fields, never their
        // values, which can hold anything.
        assert_eq!(
            asked(
                json!({"tool_name": "mcp__x__deploy", "tool_input": {"endpoint": "e", "api_key": "sk-live-1"}})
            ),
            "Tool: mcp__x__deploy\nInput fields: api_key, endpoint"
        );
        // A payload with no tool says so rather than nothing.
        assert_eq!(
            asked(json!({"hook_event_name": "PermissionRequest"})),
            "Tool: unknown"
        );
    }

    mod what_a_step_gains {
        use super::*;
        use crate::sessions::brief::{Mark, Outcome};

        const EVERY: [Provider; 4] = [
            Provider::Claude,
            Provider::Codex,
            Provider::Grok,
            Provider::Antigravity,
        ];

        fn trail(provider: Provider, payloads: &[serde_json::Value]) -> Vec<Mark> {
            let mut brief = Brief::default();
            for payload in payloads {
                note_for(&mut brief, provider, payload, &["sk-gateway"], 0);
            }
            brief.trail.into()
        }

        #[test]
        fn every_turn_of_every_agent_ends_with_what_it_said_and_a_failed_request_says_so() {
            for provider in EVERY {
                let steps = trail(
                    provider,
                    &[
                        json!({"hook_event_name": "Stop", "last_assistant_message": "One.\n\nTwo."}),
                        json!({"hook_event_name": "StopFailure"}),
                        json!({"hook_event_name": "Stop", "last_assistant_message": "Three."}),
                    ],
                );
                let ends: Vec<_> = steps
                    .iter()
                    .map(|step| (step.said.as_deref(), step.outcome))
                    .collect();
                assert_eq!(
                    ends,
                    [
                        (Some("One.\n\nTwo."), None),
                        (None, Some(Outcome::Failed)),
                        (Some("Three."), None),
                    ],
                    "{provider:?}"
                );
            }
        }

        #[test]
        fn a_failed_tool_is_marked_for_claude_and_grok_only() {
            for provider in EVERY {
                let steps = trail(
                    provider,
                    &[
                        json!({"hook_event_name": "PreToolUse", "tool_name": "Bash",
                            "tool_use_id": "a", "tool_input": {"command": "ls"}}),
                        json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
                            "tool_use_id": "a", "error": "Exit code 1"}),
                    ],
                );
                let marked = matches!(provider, Provider::Claude | Provider::Grok);
                assert_eq!(
                    steps[0].outcome,
                    marked.then_some(Outcome::Failed),
                    "{provider:?}"
                );
            }
        }
    }

    mod stop_failure {
        use super::*;

        fn failed(error: Option<&str>) -> serde_json::Value {
            let mut payload = json!({
                "hook_event_name": "StopFailure",
                "last_assistant_message": "API Error: Request rejected (429)",
                "error_details": "All credentials are cooling down",
            });
            if let Some(error) = error {
                payload["error"] = error.into();
            }
            payload
        }

        fn api_error_of(payload: &serde_json::Value) -> Option<String> {
            let hook = Hook::from_payload(payload).unwrap();
            Ending::of(hook, payload).and_then(|ending| ending.api_error().map(str::to_owned))
        }

        #[test]
        fn keeps_the_last_message_and_the_error() {
            let payload = failed(Some("rate_limit"));
            assert_eq!(
                text_of(Hook::StopFailure, &payload),
                "API Error: Request rejected (429)"
            );
            assert_eq!(api_error_of(&payload).as_deref(), Some("rate_limit"));
        }

        #[test]
        fn a_failure_that_names_no_error_is_still_one() {
            assert_eq!(api_error_of(&failed(None)).as_deref(), Some("unknown"));
        }

        #[test]
        fn one_that_leaves_a_background_agent_at_work_has_no_api_error() {
            let mut payload = failed(Some("server_error"));
            payload["background_tasks"] =
                json!([{"id": "a1", "type": "subagent", "status": "running"}]);
            let hook = Hook::from_payload(&payload).unwrap();
            assert_eq!(api_error_of(&payload), None);
            assert_eq!(text_of(hook, &payload), "API Error: Request rejected (429)");
        }

        #[test]
        fn no_other_hook_has_an_api_error() {
            for event in ["Stop", "Notification", "UserPromptSubmit"] {
                let mut payload = failed(Some("rate_limit"));
                payload["hook_event_name"] = event.into();
                assert_eq!(api_error_of(&payload), None, "{event}");
                payload["background_tasks"] =
                    json!([{"id": "a1", "type": "subagent", "status": "running"}]);
                assert_eq!(
                    api_error_of(&payload),
                    None,
                    "{event} with an agent at work"
                );
            }
        }
    }

    #[test]
    fn ct_eq_is_true_only_for_equal_bytes() {
        assert!(ct_eq(b"", b""));
        assert!(ct_eq(b"Bearer abc", b"Bearer abc"));
        assert!(!ct_eq(b"Bearer abc", b"Bearer abd"));
        assert!(!ct_eq(b"Bearer abc", b"Bearer ab"));
        assert!(!ct_eq(b"Bearer ab", b"Bearer abc"));
        assert!(!ct_eq(b"a", b""));
    }
}

#[cfg(test)]
mod antigravity_journal_cut_short {
    use std::io::ErrorKind;

    use super::*;

    fn working(stopped: Option<ErrorKind>) -> Followed {
        Followed {
            state: SessionState::Working,
            events: Vec::new(),
            new_lines: true,
            stopped,
        }
    }

    #[test]
    fn a_read_that_stopped_on_an_error_is_unreadable_until_one_reaches_the_end() {
        let following = Following::new(FsPath::new("unused"));
        let id = SessionId::random();

        lock(&following.0).take(id, &working(Some(ErrorKind::Other)));
        assert!(following.is_unreadable());
        assert!(lock(&following.0).unrecorded.new_lines);

        lock(&following.0).take(id, &working(None));
        assert!(!following.is_unreadable());
    }

    #[test]
    fn the_rest_of_a_replay_that_stopped_on_an_error_is_not_new_work() {
        let following = Following::adopted(FsPath::new("unused"));
        let id = SessionId::random();
        for (stopped, new_lines) in [(Some(ErrorKind::Other), false), (None, false), (None, true)] {
            let mut journal = lock(&following.0);
            journal.take(id, &working(stopped));
            assert_eq!(journal.unrecorded.new_lines, new_lines);
        }
    }

    #[test]
    fn a_prompt_is_taken_only_when_it_is_read_after_the_replay() {
        let following = Following::adopted(FsPath::new("unused"));
        let id = SessionId::random();
        let prompted = |stopped| Followed {
            events: vec![serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "a-conversation",
                "prompt": "go",
            })],
            ..working(stopped)
        };
        for (read, taken) in [
            (prompted(Some(ErrorKind::Other)), false),
            (prompted(None), false),
            (working(None), false),
            (prompted(None), true),
            (working(None), true),
        ] {
            let mut journal = lock(&following.0);
            journal.take(id, &read);
            assert!(journal.unrecorded.conversation.is_some());
            assert_eq!(journal.unrecorded.taken, taken);
        }

        following.recorded();
        assert!(!lock(&following.0).unrecorded.taken);
    }
}

#[cfg(test)]
mod at_limit {
    use foundry_proto::ids::SessionId;
    use serde_json::json;

    use super::*;

    const AT_WORK: &str = r#"[{"id": "a1", "type": "subagent", "status": "running"}]"#;

    fn ended(event: &str, error: Option<&str>, at_work: bool) -> Option<TurnEnd> {
        let mut payload = json!({"hook_event_name": event, "last_assistant_message": "x"});
        if let Some(error) = error {
            payload["error"] = error.into();
        }
        if at_work {
            payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
        }
        Ending::of(Hook::from_payload(&payload).unwrap(), &payload).and_then(|ending| ending.turn())
    }

    #[test]
    fn a_rate_limit_with_an_agent_at_work_is_one_failure_that_marks_the_account_and_holds_its_api_error_while_the_agent_works()
     {
        let mut payload = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
        let hook = Hook::from_payload(&payload).unwrap();
        let ending = Ending::of(hook, &payload).unwrap();

        assert_eq!(hook, Hook::StopAwaitingBackground);
        assert_eq!(
            ending,
            Ending::Failed {
                error: RATE_LIMIT.to_owned(),
                agent_at_work: true,
            }
        );
        assert_eq!(ending.turn(), Some(TurnEnd::RateLimited));
        assert_eq!(ending.api_error(), None);
    }

    #[test]
    fn a_rate_limit_with_nothing_at_work_is_one_failure_that_marks_the_account_and_is_its_api_error()
     {
        let payload = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        let hook = Hook::from_payload(&payload).unwrap();
        let ending = Ending::of(hook, &payload).unwrap();

        assert_eq!(
            ending,
            Ending::Failed {
                error: RATE_LIMIT.to_owned(),
                agent_at_work: false,
            }
        );
        assert_eq!(ending.turn(), Some(TurnEnd::RateLimited));
        assert_eq!(ending.api_error(), Some(RATE_LIMIT));
    }

    #[test]
    fn a_stop_is_one_completed_ending_with_no_api_error_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            let mut payload = json!({"hook_event_name": "Stop", "error": "rate_limit"});
            if at_work {
                payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
            }
            let ending = Ending::of(Hook::from_payload(&payload).unwrap(), &payload).unwrap();

            assert_eq!(ending, Ending::Completed, "{at_work}");
            assert_eq!(ending.api_error(), None, "{at_work}");
        }
    }

    #[test]
    fn a_rate_limit_stop_failure_is_a_rate_limited_turn_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            assert_eq!(
                ended("StopFailure", Some("rate_limit"), at_work),
                Some(TurnEnd::RateLimited),
                "{at_work}"
            );
        }
    }

    mod refused_by_the_vendor {
        use super::*;

        #[test]
        fn an_authentication_or_billing_failure_is_a_refused_turn_with_or_without_an_agent_at_work()
        {
            for error in ["authentication_failed", "billing_error"] {
                for at_work in [false, true] {
                    assert_eq!(
                        ended("StopFailure", Some(error), at_work),
                        Some(TurnEnd::Refused),
                        "{error} {at_work}"
                    );
                    assert_eq!(
                        ended("Stop", Some(error), at_work),
                        Some(TurnEnd::Completed),
                        "{error} {at_work}"
                    );
                }
            }
        }
    }

    #[test]
    fn another_stop_failure_ends_no_turn_with_or_without_an_agent_at_work() {
        for error in [
            None,
            Some("unknown"),
            Some("server_error"),
            Some("invalid_request"),
            Some("rate_limited"),
        ] {
            for at_work in [false, true] {
                assert_eq!(
                    ended("StopFailure", error, at_work),
                    None,
                    "{error:?} {at_work}"
                );
            }
        }
    }

    #[test]
    fn a_stop_is_a_completed_turn_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            assert_eq!(
                ended("Stop", None, at_work),
                Some(TurnEnd::Completed),
                "{at_work}"
            );
        }
    }

    #[test]
    fn a_prompt_or_tool_hook_ends_no_turn() {
        for event in [
            "UserPromptSubmit",
            "PreToolUse",
            "SessionStart",
            "Notification",
        ] {
            assert_eq!(ended(event, Some("rate_limit"), false), None, "{event}");
        }
    }

    #[test]
    fn the_session_is_named_by_its_name_or_else_its_short_id() {
        let id = SessionId::random();

        assert_eq!(
            limit_by(id, Some("fix-login-redirect")),
            AtLimit {
                session: id,
                name: "fix-login-redirect".into()
            }
        );
        assert_eq!(limit_by(id, None).name, id.to_string()[..8]);
        assert_eq!(limit_by(id, Some("")).name, id.to_string()[..8]);
    }
}

#[cfg(test)]
mod ran_model {
    use super::ran_model_of;
    use serde_json::json;

    #[test]
    fn the_main_conversation_s_model_is_taken_as_it_is_written() {
        for model in ["claude-opus-5-6", "gpt-5.5-codex"] {
            let payload = json!({ "hook_event_name": "PostToolUse", "model": model });
            assert_eq!(ran_model_of(&payload), Some(model));
        }
        let payload = json!({ "agent_id": null, "model": "claude-opus-5-6" });
        assert_eq!(ran_model_of(&payload), Some("claude-opus-5-6"));
    }

    #[test]
    fn a_subagent_s_model_is_not_the_session_s() {
        for agent in [json!("a81"), json!(""), json!(7)] {
            let payload = json!({ "agent_id": agent, "model": "claude-sonnet-5-6" });
            assert_eq!(ran_model_of(&payload), None, "{payload}");
        }
    }

    #[test]
    fn a_payload_without_a_model_names_none() {
        for payload in [
            json!({ "hook_event_name": "UserPromptSubmit" }),
            json!({ "model": null }),
            json!({ "model": "" }),
            json!({ "model": { "id": "claude-opus-5-6" } }),
            json!(null),
        ] {
            assert_eq!(ran_model_of(&payload), None, "{payload}");
        }
    }
}

#[cfg(test)]
mod antigravity_seat {
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;

    const ID: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    const CONVERSATION: &str = "0b7c1f0e-3a35-4b0c-9f7e-1a2b3c4d5e6f";

    struct Seat {
        _dir: tempfile::TempDir,
        root: PathBuf,
        worktree: PathBuf,
        folder: PathBuf,
        home: PathBuf,
    }

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "text").unwrap();
    }

    fn seat() -> Seat {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let seat = Seat {
            _dir: dir,
            worktree: root.join("worktree"),
            folder: root.join("sessions").join(ID),
            home: root.join("home"),
            root,
        };
        put(&seat.worktree.join("src/main.rs"));
        put(&seat.folder.join("messages/first.md"));
        put(&seat.folder.join("settings.json"));
        put(&seat.folder.join(".agents/hooks.json"));
        put(&seat.root.join("sessions").join(format!("{ID}.curl")));
        put(&seat.root.join("secret"));
        put(&seat.root.join("worktree-beside/secret"));
        seat
    }

    impl Seat {
        fn saved(&self, conversation: &str, file: &str) -> PathBuf {
            let saved = self
                .home
                .join(antigravity::SAVED_OUTPUT)
                .join(conversation)
                .join(file);
            put(&saved);
            saved
        }

        fn asks(&self, payload: &Value) -> Result<(), Refusal> {
            antigravity_seat_decision(payload, &self.worktree, &self.folder, Some(&self.home))
        }

        fn reads(&self, path: &Path) -> Result<(), Refusal> {
            self.asks(&read(json!({"Path": path}), CONVERSATION))
        }

        fn refuses(&self, path: &Path) {
            let refusal = self.reads(path).expect_err(&path.to_string_lossy());
            assert!(refusal.counted, "{refusal:?}");
            assert!(
                refusal.reason.contains(&*path.to_string_lossy()),
                "{refusal:?}"
            );
        }
    }

    fn read(input: Value, conversation: &str) -> Value {
        json!({"tool_name": "read_file", "tool_input": input, "session_id": conversation})
    }

    #[test]
    fn a_read_of_the_worktree_or_of_the_seats_message_files_is_allowed() {
        let s = seat();
        for file in [
            s.worktree.join("src/main.rs"),
            s.worktree.join("src/../src/main.rs"),
            s.worktree.join("src/missing.rs"),
            s.worktree.clone(),
            s.folder.join("messages/first.md"),
        ] {
            assert_eq!(s.reads(&file), Ok(()), "{}", file.display());
        }
    }

    #[test]
    fn a_read_of_anything_else_is_refused_and_its_reason_names_the_path() {
        let s = seat();
        for file in [
            s.root.join("secret"),
            s.worktree.join("../secret"),
            s.root.join("worktree-beside/secret"),
            s.folder.clone(),
            s.folder.join("settings.json"),
            s.folder.join(".agents/hooks.json"),
            s.folder.join("messages/../settings.json"),
            s.root.join("sessions").join(format!("{ID}.curl")),
            s.home.join(".gemini/antigravity-cli/settings.json"),
            PathBuf::from("/etc/passwd"),
            PathBuf::from("/"),
        ] {
            s.refuses(&file);
        }
    }

    #[test]
    fn a_link_that_leaves_the_worktree_or_the_messages_is_refused() {
        let s = seat();
        symlink(s.root.join("secret"), s.worktree.join("link")).unwrap();
        symlink(&s.root, s.worktree.join("dir")).unwrap();
        symlink("../settings.json", s.folder.join("messages/up")).unwrap();
        symlink("loop", s.worktree.join("loop")).unwrap();
        for file in [
            s.worktree.join("link"),
            s.worktree.join("dir/secret"),
            s.worktree.join("dir/missing"),
            s.worktree.join("loop"),
            s.folder.join("messages/up"),
        ] {
            s.refuses(&file);
        }
        symlink(s.worktree.join("src/main.rs"), s.worktree.join("main")).unwrap();
        assert_eq!(s.reads(&s.worktree.join("main")), Ok(()));
    }

    #[test]
    fn a_path_is_followed_through_forty_links_and_no_more() {
        let s = seat();
        symlink("src/main.rs", s.worktree.join("1")).unwrap();
        for at in 2..=41 {
            symlink((at - 1).to_string(), s.worktree.join(at.to_string())).unwrap();
        }

        assert_eq!(s.reads(&s.worktree.join("40")), Ok(()));
        s.refuses(&s.worktree.join("41"));
    }

    #[test]
    fn a_climb_past_a_link_is_refused_when_either_way_of_reading_it_leaves_the_roots() {
        let s = seat();
        let deep = s.worktree.join("deep/er/est");
        std::fs::create_dir_all(&deep).unwrap();
        symlink(&deep, s.worktree.join("link")).unwrap();
        symlink(s.root.join("sessions"), s.worktree.join("away")).unwrap();

        s.refuses(&s.worktree.join("link/../../worktree-beside/secret"));
        s.refuses(&s.worktree.join("away/../secret"));
        let still_inside = s.worktree.join("link/../note.md");
        assert_eq!(s.reads(&still_inside), Ok(()));
    }

    #[test]
    fn a_path_antigravity_could_read_as_another_one_is_refused() {
        let s = seat();
        symlink(s.root.join("secret"), s.worktree.join("link")).unwrap();
        for given in ["link ", "link\n", "link\u{feff}", "li\0nk", "cafe\u{301}"] {
            s.refuses(&s.worktree.join(given));
        }
    }

    #[test]
    fn a_read_with_no_absolute_path_is_refused() {
        let s = seat();
        for input in [
            json!({}),
            json!({"Path": ""}),
            json!({"Path": 7}),
            json!({"Path": "src/main.rs"}),
            json!({"Path": "first.md"}),
            json!({"Path": "~/.ssh/id_ed25519"}),
            json!({"file_path": s.worktree.join("src/main.rs")}),
        ] {
            assert!(
                s.asks(&read(input.clone(), CONVERSATION)).is_err(),
                "{input}"
            );
        }
        assert!(s.asks(&json!({"tool_name": "read_file"})).is_err());
    }

    #[test]
    fn every_tool_but_read_file_is_refused_and_named_and_does_not_count_as_a_read() {
        let s = seat();
        let inside = s.worktree.join("src/main.rs");
        for tool in [
            "write_file",
            "edit_file",
            "run_command",
            "search_web",
            "call_mcp_tool",
            "list_resources",
            "read_resource",
            "invoke_subagent",
            "define_subagent",
            "ask_question",
            "browser_open",
            "a_tool_of_a_later_release",
            "Read",
        ] {
            let payload = json!({
                "tool_name": tool,
                "tool_input": {"Path": inside},
                "session_id": CONVERSATION,
            });
            let refusal = s.asks(&payload).expect_err(tool);
            assert!(refusal.reason.contains(tool), "{refusal:?}");
            assert!(!refusal.counted, "{refusal:?}");
        }
        let unnamed = s.asks(&json!({"tool_input": {"Path": inside}}));
        assert!(!unnamed.unwrap_err().counted);
    }

    #[test]
    fn a_seat_reads_its_own_saved_output_and_no_other_conversations() {
        let s = seat();
        for file in ["output.txt", ".system_generated/steps/3/output.txt"] {
            assert_eq!(s.reads(&s.saved(CONVERSATION, file)), Ok(()), "{file}");
        }
        s.refuses(&s.saved("9c1d2e3f-0000-4000-8000-000000000001", "output.txt"));
        s.refuses(&s.home.join(antigravity::SAVED_OUTPUT));
        let saved = s.saved(CONVERSATION, "output.txt");
        assert!(
            antigravity_seat_decision(
                &read(json!({"Path": saved}), CONVERSATION),
                &s.worktree,
                &s.folder,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn a_seat_reads_no_transcript_its_own_included() {
        let s = seat();
        for file in [
            ".system_generated/logs/transcript_full.jsonl",
            ".system_generated/logs/overview.txt",
            "copy.jsonl",
            "copy.JSONL",
        ] {
            s.refuses(&s.saved(CONVERSATION, file));
        }
    }

    #[test]
    fn a_conversation_id_that_is_not_one_folder_name_opens_nothing() {
        let s = seat();
        let saved = s.saved("another", "output.txt");
        for conversation in ["", ".", "..", "another/", "x/../another", "/"] {
            let asked = s.asks(&read(json!({"Path": saved}), conversation));
            assert!(asked.is_err(), "{conversation:?}");
        }
        assert_eq!(s.asks(&read(json!({"Path": saved}), "another")), Ok(()));
    }
}

#[cfg(test)]
mod council_seat {
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;

    struct Seat {
        _root: tempfile::TempDir,
        root: PathBuf,
        worktree: PathBuf,
        folder: PathBuf,
    }

    fn seat() -> Seat {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().to_path_buf();
        let worktree = base.join("worktree");
        let sessions = base.join("sessions");
        let folder = sessions.join("67e55044-10b1-426f-9247-bb680e5fe0c8");
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::create_dir_all(folder.join("messages")).unwrap();
        std::fs::write(worktree.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(folder.join("messages/first.md"), "review this").unwrap();
        std::fs::write(
            sessions.join("67e55044-10b1-426f-9247-bb680e5fe0c8.curl"),
            "header = \"Authorization: Bearer x\"",
        )
        .unwrap();
        std::fs::write(base.join("secret"), "not for a seat").unwrap();
        std::fs::create_dir(base.join("outside")).unwrap();
        Seat {
            _root: root,
            root: base,
            worktree,
            folder,
        }
    }

    fn call(tool: &str, input: Value) -> Value {
        json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input})
    }

    fn decided(seat: &Seat, payload: &Value) -> Result<(), String> {
        refused(seat, payload).map_err(|refusal| refusal.reason)
    }

    fn refused(seat: &Seat, payload: &Value) -> Result<(), Refusal> {
        seat_decision(
            payload,
            &seat.worktree,
            &seat.folder,
            None,
            std::time::Instant::now() + Duration::from_secs(30),
        )
    }

    fn path(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn a_read_inside_the_worktree_or_the_seats_folder_is_allowed() {
        let s = seat();
        for file in [
            path(&s.worktree.join("src/main.rs")),
            "src/main.rs".to_owned(),
            "./src/../src/main.rs".to_owned(),
            path(&s.folder.join("messages/first.md")),
            path(&s.worktree),
        ] {
            assert_eq!(
                decided(&s, &call("Read", json!({"file_path": file}))),
                Ok(()),
                "{file}"
            );
        }
    }

    #[test]
    fn a_read_outside_is_refused_and_its_reason_names_the_path() {
        let s = seat();
        for file in [
            path(&s.root.join("secret")),
            "../secret".to_owned(),
            "src/../../secret".to_owned(),
            "/etc/passwd".to_owned(),
            path(
                &s.root
                    .join("sessions/67e55044-10b1-426f-9247-bb680e5fe0c8.curl"),
            ),
            path(&s.root.join("sessions")),
            path(&s.root),
        ] {
            let refused = decided(&s, &call("Read", json!({"file_path": file})));
            let reason = refused.expect_err(&file);
            assert!(reason.contains(&file), "{reason}");
        }
    }

    #[test]
    fn a_read_through_a_symlink_in_the_worktree_to_outside_is_refused() {
        let s = seat();
        symlink(s.root.join("secret"), s.worktree.join("link")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("dir")).unwrap();
        symlink(
            "../../67e55044-10b1-426f-9247-bb680e5fe0c8.curl",
            s.folder.join("messages/up"),
        )
        .unwrap();
        for file in [
            path(&s.worktree.join("link")),
            "link".to_owned(),
            "dir/missing.txt".to_owned(),
            path(&s.folder.join("messages/up")),
        ] {
            assert!(
                decided(&s, &call("Read", json!({"file_path": file}))).is_err(),
                "{file}"
            );
        }
    }

    #[test]
    fn a_symlink_that_stays_inside_is_allowed() {
        let s = seat();
        symlink(s.worktree.join("src/main.rs"), s.worktree.join("main")).unwrap();
        assert_eq!(
            decided(&s, &call("Read", json!({"file_path": "main"}))),
            Ok(())
        );
    }

    #[test]
    fn a_missing_file_resolves_through_its_nearest_existing_parent() {
        let s = seat();
        for file in [
            "src/missing.rs".to_owned(),
            "new/deeper/missing.rs".to_owned(),
            path(&s.worktree.join("new/missing.rs")),
        ] {
            assert_eq!(
                decided(&s, &call("Read", json!({"file_path": file}))),
                Ok(()),
                "{file}"
            );
        }
        for file in [
            "new/../../secret".to_owned(),
            "new/../..".to_owned(),
            path(&s.root.join("missing.txt")),
            path(&s.root.join("outside/missing/deeper")),
        ] {
            assert!(
                decided(&s, &call("Read", json!({"file_path": file}))).is_err(),
                "{file}"
            );
        }
    }

    #[test]
    fn a_path_that_cannot_be_resolved_is_refused() {
        let s = seat();
        for input in [
            json!({}),
            json!({"file_path": 7}),
            json!({"file_path": "src/main.rs/below"}),
            json!({"file_path": "~/.ssh/id_ed25519"}),
        ] {
            assert!(
                decided(&s, &call("Read", input.clone())).is_err(),
                "{input}"
            );
        }
        symlink("loop", s.worktree.join("loop")).unwrap();
        assert!(decided(&s, &call("Read", json!({"file_path": "loop"}))).is_err());
    }

    #[test]
    fn a_grep_or_a_glob_with_no_path_searches_the_worktree() {
        let s = seat();
        assert_eq!(
            decided(&s, &call("Grep", json!({"pattern": "fn main"}))),
            Ok(())
        );
        assert_eq!(
            decided(&s, &call("Glob", json!({"pattern": "**/*.rs"}))),
            Ok(())
        );
    }

    #[test]
    fn a_grep_or_a_glob_path_follows_the_reads_rules() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("dir")).unwrap();
        for tool in ["Grep", "Glob"] {
            for inside in ["src", ".", path(&s.folder).as_str()] {
                assert_eq!(
                    decided(&s, &call(tool, json!({"pattern": "x", "path": inside}))),
                    Ok(()),
                    "{tool} {inside}"
                );
            }
            for outside in [
                "..",
                "dir",
                "/",
                path(&s.root.join("outside")).as_str(),
                "~",
            ] {
                let reason = decided(&s, &call(tool, json!({"pattern": "x", "path": outside})))
                    .expect_err(outside);
                assert!(reason.contains(outside), "{reason}");
            }
        }
    }

    #[test]
    fn a_grep_glob_that_is_absolute_or_climbs_is_refused() {
        let s = seat();
        for glob in ["*.rs", "**/*.{rs,toml}", "src/..x/*", "a..b"] {
            assert_eq!(
                decided(&s, &call("Grep", json!({"pattern": "x", "glob": glob}))),
                Ok(()),
                "{glob}"
            );
        }
        for glob in [
            "/etc/*",
            "../*",
            "src/../../*",
            "**/..",
            "{src,..}/*",
            "*.{rs,..}",
            "~/*",
        ] {
            let reason =
                decided(&s, &call("Grep", json!({"pattern": "x", "glob": glob}))).expect_err(glob);
            assert!(reason.contains(glob), "{reason}");
        }
        assert!(decided(&s, &call("Grep", json!({"pattern": "x", "glob": 3}))).is_err());
    }

    #[test]
    fn a_glob_pattern_that_is_absolute_or_climbs_is_refused() {
        let s = seat();
        for pattern in ["**/*.rs", "src/*", "*.{rs,md}"] {
            assert_eq!(
                decided(&s, &call("Glob", json!({"pattern": pattern}))),
                Ok(()),
                "{pattern}"
            );
        }
        for pattern in [
            "/etc/*",
            "../secret",
            "src/../../*",
            "..",
            "{src,..}/*",
            "~/.ssh/*",
        ] {
            let reason =
                decided(&s, &call("Glob", json!({"pattern": pattern}))).expect_err(pattern);
            assert!(reason.contains(pattern), "{reason}");
        }
        for input in [json!({}), json!({"pattern": ["*"]})] {
            assert!(
                decided(&s, &call("Glob", input.clone())).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn a_pattern_whose_literal_head_is_a_symlink_to_outside_is_refused() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("linkdir")).unwrap();
        symlink(s.root.join("secret"), s.worktree.join("linkfile")).unwrap();
        for pattern in [
            "linkdir/*",
            "linkdir/**/*.txt",
            "./linkdir/*",
            "src/../linkdir/*",
            "linkfile",
            "{src,linkdir}/*",
            "{linkdir}/*",
            "src/{x,../linkdir}/*",
        ] {
            let globbed = decided(&s, &call("Glob", json!({"pattern": pattern})));
            let reason = globbed.expect_err(pattern);
            assert!(reason.contains(pattern), "{reason}");
            let grepped = decided(&s, &call("Grep", json!({"pattern": "x", "glob": pattern})));
            let reason = grepped.expect_err(pattern);
            assert!(reason.contains(pattern), "{reason}");
        }
        for (path, pattern) in [
            (".", "linkdir/*"),
            (path(&s.worktree).as_str(), "linkdir/*"),
            ("src/..", "linkdir/*"),
        ] {
            assert!(
                decided(&s, &call("Glob", json!({"path": path, "pattern": pattern}))).is_err(),
                "{path} {pattern}"
            );
            assert!(
                decided(
                    &s,
                    &call(
                        "Grep",
                        json!({"pattern": "x", "path": path, "glob": pattern})
                    )
                )
                .is_err(),
                "{path} {pattern}"
            );
        }
    }

    #[test]
    fn a_pattern_whose_literal_head_stays_inside_is_allowed() {
        let s = seat();
        std::fs::create_dir(s.worktree.join("docs")).unwrap();
        symlink(s.worktree.join("docs"), s.worktree.join("inlink")).unwrap();
        for pattern in [
            "**/*.rs",
            "src/*",
            "src/**/*.rs",
            "*.{rs,md}",
            "{src,docs}/*",
            "inlink/*",
            "src/main.rs",
            "missing/dir/*",
            "*/*",
        ] {
            assert_eq!(
                decided(&s, &call("Glob", json!({"pattern": pattern}))),
                Ok(()),
                "{pattern}"
            );
            assert_eq!(
                decided(&s, &call("Grep", json!({"pattern": "x", "glob": pattern}))),
                Ok(()),
                "{pattern}"
            );
        }
        assert_eq!(
            decided(&s, &call("Glob", json!({"path": "src", "pattern": "*.rs"}))),
            Ok(())
        );
    }

    #[test]
    fn a_pattern_with_too_many_alternatives_is_refused() {
        let s = seat();
        let pattern = "{a,b,c,d}{a,b,c,d}{a,b,c,d}{a,b,c,d}/*";
        assert!(decided(&s, &call("Glob", json!({"pattern": pattern}))).is_err());
    }

    fn refused_both_ways(s: &Seat, pattern: &str) {
        let globbed = decided(s, &call("Glob", json!({"pattern": pattern})));
        let reason = globbed.expect_err(pattern);
        assert!(reason.contains(pattern), "{reason}");
        let grepped = decided(s, &call("Grep", json!({"pattern": "x", "glob": pattern})));
        let reason = grepped.expect_err(pattern);
        assert!(reason.contains(pattern), "{reason}");
    }

    fn allowed_both_ways(s: &Seat, pattern: &str) {
        assert_eq!(
            decided(s, &call("Glob", json!({"pattern": pattern}))),
            Ok(()),
            "{pattern}"
        );
        assert_eq!(
            decided(s, &call("Grep", json!({"pattern": "x", "glob": pattern}))),
            Ok(()),
            "{pattern}"
        );
    }

    #[test]
    fn a_wildcard_that_can_match_a_symlink_to_outside_is_refused() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("linkdir")).unwrap();
        for pattern in [
            "*/*",
            "l*/*",
            "?inkdir/*",
            "[l]inkdir/*",
            "*/sub/*",
            "*/**/*.txt",
            "**/l*/*",
            "{src,*}/*",
            "*/*/*",
        ] {
            refused_both_ways(&s, pattern);
        }
        assert!(decided(&s, &call("Glob", json!({"path": ".", "pattern": "*/*"}))).is_err());
    }

    #[test]
    fn a_symlink_to_outside_deeper_than_a_wildcard_can_reach_is_refused_only_when_reached() {
        let s = seat();
        std::fs::create_dir_all(s.worktree.join("deep/a")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("deep/a/out")).unwrap();
        for pattern in ["*/*", "*/*/*", "*/*.rs", "deep/*/*", "src/*/*"] {
            allowed_both_ways(&s, pattern);
        }
        for pattern in [
            "*/*/*/*",
            "deep/*/*/*",
            "**/o*/*",
            "**/*/*.txt",
            "deep/a/*/*",
        ] {
            refused_both_ways(&s, pattern);
        }
    }

    #[test]
    fn a_recursive_wildcard_or_a_last_part_wildcard_is_allowed_beside_a_symlink_to_outside() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("linkdir")).unwrap();
        symlink(s.root.join("secret"), s.worktree.join("linkfile")).unwrap();
        for pattern in ["**/*.rs", "src/**/*.rs", "**/*", "*", "*.txt", "src/*"] {
            allowed_both_ways(&s, pattern);
        }
    }

    #[test]
    fn a_wildcard_walk_through_a_symlink_loop_inside_ends() {
        let s = seat();
        std::fs::create_dir(s.worktree.join("docs")).unwrap();
        symlink(&s.worktree, s.worktree.join("docs/up")).unwrap();
        symlink(s.worktree.join("docs"), s.worktree.join("inlink")).unwrap();
        for pattern in ["**/d*/*", "*/*/*/*/*"] {
            allowed_both_ways(&s, pattern);
        }
        std::fs::create_dir_all(s.worktree.join("docs/far/away")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("docs/far/away/out")).unwrap();
        refused_both_ways(&s, "**/ou*/*");
        allowed_both_ways(&s, "**/x*/*");
    }

    const SMALL: Budget = Budget {
        matched: 20,
        searched: 100,
    };

    #[test]
    fn a_walk_past_the_time_to_answer_by_is_refused_without_being_counted() {
        let s = seat();
        std::fs::create_dir_all(s.worktree.join("crate/tests")).unwrap();
        assert_eq!(walked(&s, "**/tests/*.rs", SMALL), Ok(()));
        for pattern in ["**/tests/*.rs", "*/*/*", "{zz,crate}/*/*"] {
            let refusal = walked_by(&s, pattern, SMALL, std::time::Instant::now()).unwrap_err();
            let reason = &refusal.reason;
            assert!(reason.contains(pattern), "{reason}");
            assert!(reason.contains("took too long to check"), "{reason}");
            assert!(reason.ends_with(NARROWER), "{reason}");
            assert!(!refusal.counted, "{reason}");
        }
        let check = Duration::from_secs(claude::SEAT_CHECK_SECONDS);
        assert!(SEAT_ANSWER_WITHIN + Duration::from_secs(1) <= check);
    }

    #[test]
    fn a_walk_that_runs_out_of_time_inside_one_folder_of_files_is_refused() {
        let s = seat();
        let flat = s.worktree.join("flat");
        std::fs::create_dir(&flat).unwrap();
        for n in 0..8 {
            std::fs::write(flat.join(format!("{n}.rs")), "").unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let asked = std::cell::Cell::new(0_u32);
        let clock = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                deadline - Duration::from_secs(1)
            } else {
                deadline
            }
        };
        let within = Within::of(&s.worktree, &s.folder, None, &Value::Null);
        let mut walk = Walk {
            within: &within,
            budget: SMALL,
            deadline,
            now: &clock,
        };

        assert!(matches!(walk.from(flat, &["*"]), Err(Stray::TooSlow)));
        assert!(asked.get() > 1);
    }

    #[test]
    fn a_refusal_is_counted_unless_the_walk_gave_up_on_its_budget() {
        let s = seat();
        let soon = std::time::Instant::now() + Duration::from_secs(30);
        let outside = refused(&s, &call("Read", json!({"file_path": "/etc/passwd"})));
        assert!(outside.unwrap_err().counted);
        let climbing = refused(&s, &call("Glob", json!({"pattern": "../*"})));
        assert!(climbing.unwrap_err().counted);

        folders_in(&s.worktree.join("many"), SMALL.matched + 1);
        let too_many = walked_by(&s, "*/*/*", SMALL, soon).unwrap_err();
        assert!(
            too_many.reason.contains("can match more than"),
            "{too_many:?}"
        );
        assert!(too_many.reason.ends_with(NARROWER), "{too_many:?}");
        assert!(!too_many.counted);
        folders_in(&s.worktree.join("more"), SMALL.searched);
        let too_wide = walked_by(&s, "**/tests/*.rs", SMALL, soon).unwrap_err();
        assert!(
            too_wide.reason.contains("searches more than"),
            "{too_wide:?}"
        );
        assert!(!too_wide.counted);

        symlink(s.root.join("outside"), s.worktree.join("src/linkdir")).unwrap();
        let through = walked_by(&s, "s*/*/*", SMALL, soon).unwrap_err();
        assert!(through.reason.contains("reaches outside"), "{through:?}");
        assert!(through.counted);
    }

    #[test]
    fn a_refusal_answered_after_the_check_gave_up_is_not_counted_again() {
        let check = Duration::from_secs(claude::SEAT_CHECK_SECONDS);
        assert!(counts_refusal(Duration::ZERO));
        assert!(counts_refusal(check - Duration::from_millis(1)));
        assert!(!counts_refusal(check));
        assert!(!counts_refusal(check * 2));
    }

    fn walked(s: &Seat, pattern: &str, budget: Budget) -> Result<(), String> {
        let answer_by = std::time::Instant::now() + Duration::from_secs(30);
        walked_by(s, pattern, budget, answer_by).map_err(|refusal| refusal.reason)
    }

    fn walked_by(
        s: &Seat,
        pattern: &str,
        budget: Budget,
        answer_by: std::time::Instant,
    ) -> Result<(), Refusal> {
        heads_inside(
            &Within::of(&s.worktree, &s.folder, None, &Value::Null),
            "pattern",
            None,
            Some(&json!(pattern)),
            budget,
            answer_by,
        )
    }

    fn folders_in(at: &Path, count: usize) {
        std::fs::create_dir_all(at).unwrap();
        for n in 0..count {
            std::fs::create_dir(at.join(n.to_string())).unwrap();
        }
    }

    #[test]
    fn a_wildcard_walk_over_too_many_entries_is_refused() {
        let s = seat();
        folders_in(&s.worktree.join("many"), SMALL.matched + 1);
        let reason = walked(&s, "*/*/*", SMALL).unwrap_err();
        assert!(
            reason.contains("can match more than 20 folders"),
            "{reason}"
        );
        assert_eq!(walked(&s, "*/*", SMALL), Ok(()));
        assert_eq!(walked(&s, "**/tests/*.rs", SMALL), Ok(()));
        folders_in(&s.worktree.join("more"), SMALL.searched);
        let reason = walked(&s, "**/tests/*.rs", SMALL).unwrap_err();
        assert!(
            reason.contains("searches more than 100 folders"),
            "{reason}"
        );
    }

    #[test]
    fn a_wildcard_walk_counts_only_the_folders_and_links_a_part_can_match() {
        let s = seat();
        std::fs::create_dir_all(s.worktree.join("crate/tests")).unwrap();
        let files = s.worktree.join("target");
        std::fs::create_dir(&files).unwrap();
        for n in 0..=SMALL.searched {
            std::fs::write(files.join(n.to_string()), "").unwrap();
        }
        folders_in(&s.worktree.join("other"), SMALL.matched + 1);
        for pattern in [
            "**/tests/*.rs",
            "c*/*/*.rs",
            "{crate,src}/*/*.rs",
            "?rate/*/*",
        ] {
            assert_eq!(walked(&s, pattern, SMALL), Ok(()), "{pattern}");
        }
        assert!(walked(&s, "*/*/*", SMALL).is_err());
        let link = s.worktree.join("crate/link");
        symlink(s.root.join("outside"), &link).unwrap();
        for pattern in ["c*/*/*.rs", "**/l*/*", "?rate/*/*"] {
            refused_both_ways(&s, pattern);
            assert!(walked(&s, pattern, SMALL).is_err(), "{pattern}");
        }
        assert_eq!(walked(&s, "**/tests/*.rs", SMALL), Ok(()));
    }

    #[test]
    fn a_recursive_wildcard_does_not_spend_the_budget_for_folders_a_part_matches() {
        let s = seat();
        std::fs::create_dir_all(s.worktree.join("crate/tests")).unwrap();
        folders_in(&s.worktree.join("web/node_modules"), SMALL.matched * 3);
        for pattern in ["**/tests/*.rs", "**/src/*.rs", "src/**/*.rs", "**/x*/*"] {
            assert_eq!(walked(&s, pattern, SMALL), Ok(()), "{pattern}");
        }
        symlink(
            s.root.join("outside"),
            s.worktree.join("web/node_modules/0/out"),
        )
        .unwrap();
        assert!(walked(&s, "**/ou*/*", SMALL).is_err());
        assert_eq!(walked(&s, "**/tests/*.rs", SMALL), Ok(()));
    }

    #[test]
    fn a_folder_or_link_the_walk_cannot_read_refuses_the_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let s = seat();
        let locked = s.worktree.join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        symlink(locked.join("inner"), s.worktree.join("trap")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&locked).is_err();
        let refused = ["*/*/*", "t*/*", "**/inner/*"].map(|pattern| {
            let globbed = decided(&s, &call("Glob", json!({"pattern": pattern})));
            let grepped = decided(&s, &call("Grep", json!({"pattern": "x", "glob": pattern})));
            (pattern, globbed, grepped)
        });
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            unreadable,
            "a folder of mode 000 can be read: the test is run as root"
        );
        for (pattern, globbed, grepped) in refused {
            for reason in [globbed, grepped] {
                let reason = reason.expect_err(pattern);
                assert!(reason.contains(pattern), "{reason}");
            }
        }
    }

    #[test]
    fn a_brace_alternative_is_walked_even_when_an_earlier_one_walked_the_same_folder() {
        let s = seat();
        std::fs::create_dir(s.worktree.join("crate")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("crate/linkdir")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("linkdir")).unwrap();
        for pattern in [
            "*/{zz,linkdir}/*",
            "**/{zz,linkdir}/*",
            "{zz,l*}/*",
            "{zz/*,*}/*",
        ] {
            refused_both_ways(&s, pattern);
        }
    }

    #[test]
    fn a_folder_the_walk_reaches_but_cannot_read_or_look_inside_refuses_the_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let s = seat();
        let locked = s.worktree.join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        let shut = s.worktree.join("shut");
        std::fs::create_dir_all(shut.join("inner")).unwrap();
        symlink(s.worktree.join("src"), shut.join("back")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o444)).unwrap();
        let unreadable = std::fs::read_dir(&locked).is_err();
        let refused = ["l*/*/*", "*/*/*", "**/inner/*", "s*/i*/*", "s*/b*/*"].map(|pattern| {
            let globbed = decided(&s, &call("Glob", json!({"pattern": pattern})));
            let grepped = decided(&s, &call("Grep", json!({"pattern": "x", "glob": pattern})));
            (pattern, globbed, grepped)
        });
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            unreadable,
            "a folder of mode 000 can be read: the test is run as root"
        );
        for (pattern, globbed, grepped) in refused {
            for reason in [globbed, grepped] {
                let reason = reason.expect_err(pattern);
                assert!(reason.contains(pattern), "{reason}");
                assert!(reason.contains("could not be checked"), "{reason}");
            }
        }
    }

    #[test]
    fn a_wildcard_matches_a_name_whose_case_folds_to_another_length() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("İnkdir")).unwrap();
        for pattern in [
            "?nkdir/*",
            "[İ]nkdir/*",
            "[i]nkdir/*",
            "İ*/*",
            "i?kdir/*",
            "?NKDIR/*",
        ] {
            refused_both_ways(&s, pattern);
        }
        allowed_both_ways(&s, "?x/*");
    }

    #[test]
    fn a_part_with_an_extglob_or_a_posix_class_is_taken_to_match_any_name() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("linkdir")).unwrap();
        for pattern in [
            "@(linkdir)/*",
            "+(l)inkdir/*",
            "!(src)/*",
            "[[:alpha:]]inkdir/*",
        ] {
            refused_both_ways(&s, pattern);
        }
    }

    #[test]
    fn a_pattern_with_too_many_braces_or_bytes_is_refused_without_recursing() {
        let s = seat();
        let nested = format!("{}a{}", "{".repeat(20_000), "}".repeat(20_000));
        let repeated = "{a}".repeat(20_000);
        let open = "{".repeat(20_000);
        let long = "a".repeat(MOST_PATTERN_BYTES + 1);
        let stars = "*".repeat(MOST_PATTERN_BYTES + 1);
        let braces = "{a}".repeat(MOST_BRACES + 1);
        for pattern in [&nested, &repeated, &open, &long, &stars, &braces] {
            assert!(
                decided(&s, &call("Glob", json!({"pattern": pattern}))).is_err(),
                "{}",
                pattern.len()
            );
            assert!(
                decided(&s, &call("Grep", json!({"pattern": "x", "glob": pattern}))).is_err(),
                "{}",
                pattern.len()
            );
        }
        allowed_both_ways(&s, &"{a}".repeat(MOST_BRACES));
    }

    #[test]
    fn any_other_tool_is_refused() {
        let s = seat();
        for tool in ["Bash", "Edit", "Write", "WebFetch", "Task", ""] {
            assert_eq!(
                decided(&s, &call(tool, json!({"file_path": "src/main.rs"}))),
                Err(format!(
                    "This session reads with Read, Grep and Glob only, so the tool {tool:?} was refused."
                ))
            );
        }
        assert!(decided(&s, &json!({"hook_event_name": "PreToolUse"})).is_err());
    }

    #[test]
    fn the_worktree_and_the_folder_may_be_reached_through_a_symlink() {
        let s = seat();
        let linked = s.root.join("linked-worktree");
        symlink(&s.worktree, &linked).unwrap();
        assert_eq!(
            seat_decision(
                &call("Read", json!({"file_path": "src/main.rs"})),
                &linked,
                &s.folder,
                None,
                std::time::Instant::now() + Duration::from_secs(30),
            ),
            Ok(())
        );
        assert_eq!(
            seat_decision(
                &call(
                    "Read",
                    json!({"file_path": path(&s.worktree.join("src/main.rs"))})
                ),
                &linked,
                &s.folder,
                None,
                std::time::Instant::now() + Duration::from_secs(30),
            ),
            Ok(())
        );
    }
}

#[cfg(test)]
mod seat_saved_output {
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;

    const OWN: &str = "0b7f3c52-6a0e-4a53-9a39-0a1b2c3d4e5f";
    const OTHER: &str = "9d2e8f10-1c4b-4c57-8f0e-6f7a8b9c0d1e";

    struct Seat {
        _root: tempfile::TempDir,
        root: PathBuf,
        worktree: PathBuf,
        folder: PathBuf,
        projects: PathBuf,
        own: PathBuf,
    }

    fn encoded(worktree: &Path) -> String {
        std::fs::canonicalize(worktree)
            .unwrap()
            .to_str()
            .unwrap()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    }

    fn put(file: &Path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "kept").unwrap();
    }

    fn seat() -> Seat {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let worktree = root.join("worktree");
        let folder = root.join("sessions/67e55044-10b1-426f-9247-bb680e5fe0c8");
        let projects = root.join("claude/projects");
        for made in [&worktree, &folder, &root.join("elsewhere")] {
            std::fs::create_dir_all(made).unwrap();
        }
        let own = projects.join(encoded(&worktree));
        put(&own.join(OWN).join("tool-results/toolu_1.txt"));
        Seat {
            _root: dir,
            root,
            worktree,
            folder,
            projects,
            own,
        }
    }

    impl Seat {
        fn results(&self) -> PathBuf {
            self.own.join(OWN).join("tool-results")
        }

        fn asked(&self, projects: Option<&Path>, payload: &Value) -> Result<(), Refusal> {
            seat_decision(
                payload,
                &self.worktree,
                &self.folder,
                projects,
                std::time::Instant::now() + Duration::from_secs(30),
            )
        }

        fn read(&self, file: &Path) -> Result<(), Refusal> {
            self.asked(Some(&self.projects), &read(json!(OWN), file))
        }

        fn refuses(&self, file: &Path) {
            for payload in [read(json!(OWN), file), grep(json!(OWN), file)] {
                counted(&self.asked(Some(&self.projects), &payload), &payload);
            }
        }
    }

    fn counted(decision: &Result<(), Refusal>, of: &Value) {
        let refusal = decision.as_ref().expect_err(&of.to_string());
        assert!(refusal.counted, "{of}");
        assert!(refusal.reason.contains("is outside"), "{}", refusal.reason);
    }

    fn call(session: Value, tool: &str, input: Value) -> Value {
        json!({
            "hook_event_name": "PreToolUse",
            "session_id": session,
            "tool_name": tool,
            "tool_input": input,
        })
    }

    fn read(session: Value, file: &Path) -> Value {
        call(session, "Read", json!({"file_path": file}))
    }

    fn grep(session: Value, file: &Path) -> Value {
        call(session, "Grep", json!({"pattern": "kept", "path": file}))
    }

    #[test]
    fn a_read_and_a_grep_of_its_own_saved_output_are_allowed() {
        let s = seat();
        let file = s.results().join("toolu_1.txt");
        for payload in [read(json!(OWN), &file), grep(json!(OWN), &file)] {
            assert_eq!(s.asked(Some(&s.projects), &payload), Ok(()), "{payload}");
        }
    }

    #[test]
    fn a_search_of_a_folder_in_its_saved_output_is_refused_and_of_a_file_there_is_not() {
        let s = seat();
        let page = s.results().join("page");
        put(&page.join("1.txt"));
        put(&page.join("leak.jsonl"));
        for payload in [
            grep(json!(OWN), &page),
            call(json!(OWN), "Glob", json!({"pattern": "*", "path": page})),
            call(json!(OWN), "Glob", json!({"pattern": "**/*", "path": page})),
        ] {
            counted(&s.asked(Some(&s.projects), &payload), &payload);
        }
        for payload in [
            read(json!(OWN), &page.join("1.txt")),
            grep(json!(OWN), &page.join("1.txt")),
        ] {
            assert_eq!(s.asked(Some(&s.projects), &payload), Ok(()), "{payload}");
        }
    }

    #[test]
    fn a_search_that_reaches_its_saved_output_through_a_link_in_the_worktree_is_refused() {
        let s = seat();
        let page = s.results().join("page");
        put(&page.join("deep/leak.jsonl"));
        std::fs::create_dir_all(s.worktree.join("links")).unwrap();
        symlink(&page, s.worktree.join("links/page")).unwrap();
        for pattern in ["links/page/*", "links/*/deep/*"] {
            for (tool, key) in [("Grep", "glob"), ("Glob", "pattern")] {
                let mut input = json!({"pattern": "kept"});
                input[key] = json!(pattern);
                let payload = call(json!(OWN), tool, input);
                let decision = s.asked(Some(&s.projects), &payload);
                let refusal = decision.expect_err(&payload.to_string());
                assert!(refusal.counted, "{payload}");
                assert!(refusal.reason.contains("outside"), "{}", refusal.reason);
            }
        }
    }

    #[test]
    fn a_config_folder_reached_through_a_symlink_still_holds_its_own_saved_output() {
        let s = seat();
        let linked = s.root.join("linked");
        symlink(s.root.join("claude"), &linked).unwrap();
        let projects = linked.join("projects");
        let file = projects
            .join(encoded(&s.worktree))
            .join(OWN)
            .join("tool-results/toolu_1.txt");
        assert_eq!(s.asked(Some(&projects), &read(json!(OWN), &file)), Ok(()));
    }

    #[test]
    fn its_own_saved_output_is_refused_when_no_projects_folder_is_known() {
        let s = seat();
        let payload = read(json!(OWN), &s.results().join("toolu_1.txt"));
        counted(&s.asked(None, &payload), &payload);
        counted(&s.asked(Some(&s.root.join("absent")), &payload), &payload);
    }

    #[test]
    fn another_sessions_saved_output_is_refused() {
        let s = seat();
        let file = s.own.join(OTHER).join("tool-results/toolu_1.txt");
        put(&file);
        s.refuses(&file);
    }

    #[test]
    fn another_projects_saved_output_is_refused() {
        let s = seat();
        let file = s
            .projects
            .join(encoded(&s.root.join("elsewhere")))
            .join(OWN)
            .join("tool-results/toolu_1.txt");
        put(&file);
        s.refuses(&file);
    }

    #[test]
    fn a_transcript_a_memory_and_a_folder_above_the_saved_output_are_refused() {
        let s = seat();
        for file in [
            s.own.join(format!("{OWN}.jsonl")),
            s.results().join("leak.jsonl"),
            s.results().join("LEAK.JSONL"),
            s.own.join("memory/note.md"),
            s.own.join(OWN).join("subagents/agent-1.txt"),
        ] {
            put(&file);
            s.refuses(&file);
        }
        for folder in [
            s.results(),
            s.own.join(OWN),
            s.own.clone(),
            s.projects.clone(),
        ] {
            s.refuses(&folder);
        }
    }

    #[test]
    fn a_symlink_in_its_saved_output_to_a_file_outside_is_refused() {
        let s = seat();
        let secret = s.root.join("secret");
        let transcript = s.own.join(format!("{OWN}.jsonl"));
        put(&secret);
        put(&transcript);
        for (name, target) in [("secret.txt", &secret), ("transcript.txt", &transcript)] {
            let link = s.results().join(name);
            symlink(target, &link).unwrap();
            s.refuses(&link);
        }
    }

    #[test]
    fn a_path_that_climbs_out_of_its_saved_output_is_refused() {
        let s = seat();
        let transcript = s.own.join(format!("{OWN}.jsonl"));
        put(&transcript);
        s.refuses(&s.results().join(format!("../../{OWN}.jsonl")));
    }

    #[test]
    fn a_call_whose_session_id_is_not_one_folder_name_is_refused() {
        let s = seat();
        let file = s.results().join("toolu_1.txt");
        for session in [
            Value::Null,
            json!(7),
            json!(""),
            json!("."),
            json!(".."),
            json!("../x"),
            json!(format!("../{OWN}")),
            json!(format!("{OWN}/")),
            json!(format!("{OWN}/tool-results")),
            json!(format!("/{OWN}")),
        ] {
            let payload = read(session, &file);
            counted(&s.asked(Some(&s.projects), &payload), &payload);
        }
        let mut missing = read(Value::Null, &file);
        missing.as_object_mut().unwrap().remove("session_id");
        counted(&s.asked(Some(&s.projects), &missing), &missing);
    }

    #[test]
    fn the_worktree_and_the_message_files_stay_readable() {
        let s = seat();
        for file in [s.worktree.join("a.rs"), s.folder.join("messages/first.md")] {
            put(&file);
            assert_eq!(s.read(&file), Ok(()));
        }
    }
}

#[cfg(test)]
mod tool_check {
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use foundry_proto::settings::Machine;
    use serde_json::{Value, json};

    use super::*;

    pub(super) struct Tree {
        _dir: tempfile::TempDir,
        pub(super) root: PathBuf,
        pub(super) home: PathBuf,
        pub(super) data: PathBuf,
        pub(super) worktree: PathBuf,
        pub(super) folder: PathBuf,
        pub(super) clone: PathBuf,
        pub(super) own: PathBuf,
        pub(super) built: claude::Reach,
        pub(super) reading: claude::Reach,
    }

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
    }

    pub(super) fn tree() -> Tree {
        let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (home, data) = (root.join("home"), root.join("data"));
        let clone = data.join("clones/p.git");
        let own = clone.join("worktrees/tree");
        let worktree = data.join("worktrees/p/w");
        let folder = data.join("sessions/s");
        for made in [&own, &worktree, &clone.join("objects"), &clone.join("refs")] {
            std::fs::create_dir_all(made).unwrap();
        }
        for file in [
            worktree.join("src/main.rs"),
            own.join("commondir"),
            own.join("gitdir"),
            clone.join("config"),
            clone.join("worktrees/other/HEAD"),
            folder.join("messages/m.md"),
            data.join("secrets.json"),
            data.join("sessions/other.curl"),
            data.join("sessions/other/messages/m.md"),
            data.join("versions/v1/foundryd"),
            data.join("worktrees/p/sibling/src/lib.rs"),
            data.join("git-askpass"),
            data.join("bin/foundry-hold"),
            data.join("hub-stage/.claude/skills/s/SKILL.md"),
            home.join("hub/s/SKILL.md"),
            home.join(".ssh/id_ed25519"),
            home.join("notes.txt"),
        ] {
            put(&file);
        }
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", own.display()),
        )
        .unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        let credentials = [home.join(".ssh"), home.join(".claude/projects")];
        let seen = crate::skills::hub::Seen {
            stage: data.join("hub-stage"),
            folders: vec![data.join("hub-stage")],
            sources: vec![home.join("hub/s")],
            skills: Vec::new(),
        };
        let machines = [Machine {
            id: foundry_proto::ids::MachineId::random(),
            name: "beta".into(),
            address: "192.0.2.7".into(),
            key: foundry_proto::hex::Hex::default(),
        }];
        let names = ["beta.tail1.ts.net".to_owned()];
        let bounds = claude::Bounds {
            worktree: &worktree,
            folder: &folder,
            data: &data,
            clone: &clone,
            credentials: &credentials,
            seen: Some(&seen),
            machines: &machines,
            names: &names,
        };
        let sandbox = claude::sandbox(&bounds).unwrap();
        let built = claude::reach(&bounds, Some(&sandbox));
        let reading = claude::reach(&bounds, None);
        for lessons in ["lessons/s.md", "lessons-delivered/s.md"] {
            put(&folder.join("skills").join(lessons));
        }
        Tree {
            _dir: dir,
            root,
            home,
            data,
            worktree,
            folder,
            clone,
            own,
            built,
            reading,
        }
    }

    fn call(tool: &str, input: Value) -> Value {
        json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input})
    }

    fn asked(reach: &claude::Reach, tool: &str, input: Value) -> Result<Option<String>, String> {
        tool_decision(Hook::PreToolUse, &call(tool, input), reach)
    }

    pub(super) fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    mod whole_suite_elsewhere {
        use super::*;

        const WHOLE: &str = "nohup cargo nextest run --workspace > full.log 2>&1 &";

        fn bash(suite_elsewhere: bool, input: Value) -> Result<Option<String>, String> {
            let reach = claude::Reach {
                suite_elsewhere,
                ..tree().built
            };
            asked(&reach, "Bash", input)
        }

        #[test]
        fn the_whole_suite_is_refused_with_what_to_run_instead() {
            assert_eq!(
                bash(true, json!({"command": WHOLE})).unwrap_err(),
                "This session does not run the whole suite: it runs outside the session after you \
                 push. Run only the tests that cover what you changed, with `-p <crate> -E \
                 'test(<name>)'`."
            );
        }

        #[test]
        fn a_narrowed_run_is_allowed() {
            let command = "cargo nextest run -p foundryd -E 'test(x)'";
            assert_eq!(bash(true, json!({"command": command})), Ok(None));
        }

        #[test]
        fn a_call_with_no_command_is_allowed_as_before() {
            assert_eq!(bash(true, json!({})), Ok(None));
        }

        #[test]
        fn a_session_that_runs_its_own_suite_is_allowed_it() {
            assert_eq!(bash(false, json!({"command": WHOLE})), Ok(None));
        }
    }

    const WRITERS: [(&str, &str); 3] = [
        ("Edit", "file_path"),
        ("Write", "file_path"),
        ("NotebookEdit", "notebook_path"),
    ];

    fn writes(t: &Tree, path: &str) -> [Result<Option<String>, String>; 3] {
        WRITERS.map(|(tool, key)| asked(&t.built, tool, json!({key: path})))
    }

    fn writable(t: &Tree, path: &str) {
        for answer in writes(t, path) {
            assert_eq!(answer, Ok(None), "{path}");
        }
    }

    fn unwritable(t: &Tree, path: &str) {
        for answer in writes(t, path) {
            let reason = answer.expect_err(path);
            assert!(reason.contains("FACTORY-STOP: stuck"), "{path}: {reason}");
        }
    }

    fn reads(reach: &claude::Reach, path: &str) -> Result<Option<String>, String> {
        asked(reach, "Read", json!({"file_path": path}))
    }

    fn searches(reach: &claude::Reach, path: &str) -> [Result<Option<String>, String>; 2] {
        ["Grep", "Glob"].map(|tool| asked(reach, tool, json!({"pattern": "x", "path": path})))
    }

    #[test]
    fn a_write_inside_each_root_is_allowed() {
        let t = tree();
        for path in [
            t.worktree.join("src/main.rs"),
            t.worktree.join("new/deep/file.rs"),
            t.worktree.join(".github/workflows/x.yml"),
            t.worktree.join("sub/.claude-notes.md"),
            t.folder.join("gh/hosts.yml"),
            t.folder.join("tmp/x"),
            t.data.join("cache/cargo/config.toml"),
            t.clone.join("objects/ab/cd"),
            t.clone.join("refs/heads/x"),
            t.clone.join("logs/HEAD"),
            t.own.join("index"),
        ] {
            writable(&t, &text(&path));
        }
        writable(&t, "src/main.rs");
        writable(&t, "src/../README.md");
    }

    #[test]
    fn a_write_outside_the_roots_or_to_a_closed_path_is_denied() {
        let t = tree();
        let outside = t.root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, t.worktree.join("linkdir")).unwrap();
        symlink(outside.join("gone"), t.worktree.join("dangling")).unwrap();
        symlink(t.home.join("notes.txt"), t.worktree.join("linkfile")).unwrap();
        for path in [
            t.worktree.join("linkdir/x"),
            t.worktree.join("dangling"),
            t.worktree.join("dangling/x"),
            t.worktree.join("linkfile"),
            t.worktree.join("linkdir/../../../x"),
            t.worktree.join(".git"),
            t.worktree.join(".claude"),
            t.worktree.join(".claude/settings.json"),
            t.worktree.join(".claude/settings.local.json"),
            t.worktree.join(".claude/skills/x/SKILL.md"),
            t.worktree.join("src/../.claude/settings.json"),
            t.clone.join("hooks/pre-push"),
            t.clone.join("config"),
            t.clone.join("info/attributes"),
            t.clone.join("commondir"),
            t.clone.join("packed-refs"),
            t.clone.join("objects/info/alternates"),
            t.clone.join("refs/replace/ab"),
            t.own.join("commondir"),
            t.own.join("gitdir"),
            t.own.join("config.worktree"),
            t.clone.join("worktrees/other/HEAD"),
            t.data.join("worktrees/p/sibling/src/lib.rs"),
            t.data.join("worktrees/p/w-more/x"),
            t.data.join("secrets.json"),
            t.data.join("sessions/other.curl"),
            t.data.join("hub-stage/.claude/skills/s/SKILL.md"),
            t.home.join("hub/s/SKILL.md"),
            t.home.join("notes.txt"),
            PathBuf::from("/"),
        ] {
            unwritable(&t, &text(&path));
        }
        for path in ["..", "../sibling/x", "src/../../x", "~/x", "~", "", " "] {
            unwritable(&t, path);
        }
    }

    #[test]
    fn a_closed_path_is_denied_in_any_letter_case() {
        let t = tree();
        unwritable(&t, &text(&t.worktree.join(".Claude/settings.json")));
        unwritable(&t, &text(&t.worktree.join(".GIT")));
        unwritable(&t, &text(&t.own.join("Config.worktree")));
    }

    #[test]
    fn a_write_denial_names_the_roots_and_says_what_to_do_instead() {
        let t = tree();
        for reason in writes(&t, "../sibling/x") {
            let reason = reason.unwrap_err();
            for words in [
                "../sibling/x",
                &text(&t.worktree),
                &text(&t.data.join("cache")),
                &text(&t.folder.join("skills/lessons/*.md")),
                "work inside the worktree",
                "FACTORY-STOP: stuck",
            ] {
                assert!(reason.contains(words), "{words}: {reason}");
            }
        }
    }

    #[test]
    fn a_write_to_the_cache_is_allowed_and_to_a_persons_own_caches_denied() {
        let t = tree();
        writable(&t, &text(&t.data.join("cache/npm/_cacache/x")));
        for cache in [".cargo", ".npm", "go", ".cache", "Library/Caches"] {
            unwritable(&t, &text(&t.home.join(cache).join("x")));
        }
    }

    #[test]
    fn of_the_session_folder_only_gh_tmp_and_a_lessons_file_are_written() {
        let t = tree();
        writable(&t, &text(&t.folder.join("skills/lessons/s.md")));
        writable(&t, &text(&t.folder.join("skills/lessons/new.md")));
        symlink(
            t.home.join("notes.txt"),
            t.folder.join("skills/lessons/link.md"),
        )
        .unwrap();
        for file in [
            "skills/lessons",
            "skills/lessons/s.txt",
            "skills/lessons/deep/s.md",
            "skills/lessons/link.md",
            "skills/lessons/../lessons-delivered/s.md",
            "skills/lessons-delivered/s.md",
            "skills/x/SKILL.md",
            "factory",
            "workspace",
            "gate",
            "reach.json",
            "messages/m.md",
        ] {
            unwritable(&t, &text(&t.folder.join(file)));
        }
    }

    #[test]
    fn a_call_whose_path_is_missing_or_not_text_is_denied() {
        let t = tree();
        for (tool, key) in WRITERS.into_iter().chain([("Read", "file_path")]) {
            for input in [
                json!({}),
                json!({key: null}),
                json!({key: 7}),
                json!({key: ["src/main.rs"]}),
                json!({"path": "src/main.rs"}),
                json!("src/main.rs"),
                Value::Null,
            ] {
                let reason = asked(&t.built, tool, input.clone()).expect_err(tool);
                assert!(reason.contains(key), "{input}: {reason}");
            }
        }
        for tool in ["Grep", "Glob"] {
            for path in [json!(7), json!(["src"])] {
                assert!(asked(&t.built, tool, json!({"pattern": "x", "path": path})).is_err());
            }
            for input in [json!("src"), Value::Null] {
                assert!(asked(&t.built, tool, input).is_err(), "{tool}");
            }
        }
        assert!(asked(&t.built, "Glob", json!({})).is_err());
    }

    #[test]
    fn a_path_the_tool_would_read_another_way_than_the_check_is_denied() {
        let t = tree();
        for path in [
            "~/notes.txt",
            "~root/x",
            " /etc/hosts",
            "src/main.rs ",
            "\u{feff}src/main.rs",
            "src/main.rs\u{a0}",
            "a\0b",
            "cafe\u{301}.md",
        ] {
            unwritable(&t, path);
            assert!(reads(&t.built, path).is_err(), "{path:?}");
        }
        writable(&t, "caf\u{e9}.md");
    }

    #[test]
    fn a_climb_past_a_link_is_denied_when_either_way_of_reading_it_leaves_the_roots() {
        let t = tree();
        std::fs::create_dir_all(t.worktree.join("deep/er/est")).unwrap();
        symlink(t.worktree.join("deep/er/est"), t.worktree.join("link")).unwrap();
        let past = text(&t.worktree.join("link/../../sibling/src/lib.rs"));
        unwritable(&t, &past);
        assert!(reads(&t.built, &past).is_err());
        writable(&t, &text(&t.worktree.join("link/../x")));
    }

    #[test]
    fn a_relative_path_is_resolved_against_the_sessions_working_directory() {
        let t = tree();
        let from = |cwd: &str, path: &str| {
            let mut call = call("Edit", json!({"file_path": path}));
            call["cwd"] = json!(cwd);
            tool_decision(Hook::PreToolUse, &call, &t.built)
        };
        let src = text(&t.worktree.join("src"));
        assert_eq!(from(&src, "../README.md"), Ok(None));
        assert!(from(&src, "../../README.md").is_err());
        assert!(from(&text(&t.home), "notes.txt").is_err());
        assert_eq!(from("not/absolute", "README.md"), Ok(None));
    }

    #[test]
    fn a_read_of_the_sessions_own_roots_or_of_nothing_secret_is_allowed() {
        let t = tree();
        for reach in [&t.built, &t.reading] {
            for path in [
                t.worktree.join("src/main.rs"),
                t.worktree.join(".claude/settings.json"),
                t.folder.join("messages/m.md"),
                t.folder.join("skills/lessons/s.md"),
                t.data.join("hub-stage/.claude/skills/s/SKILL.md"),
                t.home.join("hub/s/SKILL.md"),
                t.clone.join("config"),
                t.data.join("cache/cargo/registry/x"),
                t.data.join("git-askpass"),
                t.data.join("bin/foundry-hold"),
                t.home.join("notes.txt"),
                PathBuf::from("/usr/include/stdio.h"),
            ] {
                assert_eq!(reads(reach, &text(&path)), Ok(None), "{path:?}");
            }
            assert_eq!(reads(reach, "src/main.rs"), Ok(None));
        }
    }

    #[test]
    fn a_search_is_allowed_in_the_roots_only_and_with_no_path_searches_the_worktree() {
        let t = tree();
        for reach in [&t.built, &t.reading] {
            for path in [
                t.worktree.clone(),
                t.worktree.join("src"),
                t.folder.join("messages"),
                t.folder.join("skills/lessons"),
                t.data.join("hub-stage"),
                t.home.join("hub/s"),
                t.clone.clone(),
            ] {
                for answer in searches(reach, &text(&path)) {
                    assert_eq!(answer, Ok(None), "{path:?}");
                }
            }
            for tool in ["Grep", "Glob"] {
                for input in [
                    json!({"pattern": "x"}),
                    json!({"pattern": "x", "path": null}),
                    json!({"pattern": "x", "path": "src"}),
                ] {
                    assert_eq!(asked(reach, tool, input), Ok(None), "{tool}");
                }
            }
            for path in ["~", "/", "/usr", "..", "../sibling", "src/../.."] {
                for answer in searches(reach, path) {
                    let reason = answer.expect_err(path);
                    assert!(reason.contains(&text(&t.worktree)), "{reason}");
                    assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
                }
            }
            for path in [&t.home, &t.data, &t.data.join("worktrees")] {
                for answer in searches(reach, &text(path)) {
                    assert!(answer.is_err(), "{path:?}");
                }
            }
        }
        let gone = claude::Reach {
            worktree: t.root.join("gone"),
            ..t.built.clone()
        };
        assert!(asked(&gone, "Grep", json!({"pattern": "x"})).is_err());
    }

    #[test]
    fn a_read_or_search_of_foundrys_or_a_persons_secrets_is_denied_however_it_is_named() {
        let t = tree();
        symlink(t.data.join("secrets.json"), t.worktree.join("lsecrets")).unwrap();
        symlink(t.home.join(".ssh/id_ed25519"), t.worktree.join("lkey")).unwrap();
        symlink(t.home.join(".ssh"), t.worktree.join("lssh")).unwrap();
        symlink(t.data.join("versions"), t.worktree.join("lversions")).unwrap();
        symlink(t.data.join("sessions"), t.worktree.join("lsessions")).unwrap();
        symlink(t.data.join("worktrees/p/sibling"), t.worktree.join("lsib")).unwrap();
        for reach in [&t.built, &t.reading] {
            for path in [
                text(&t.data.join("secrets.json")),
                text(&t.data.join("SECRETS.json")),
                text(&t.data.join("store.sqlite")),
                text(&t.data.join("sessions/other.curl")),
                text(&t.data.join("sessions/other/messages/m.md")),
                text(&t.data.join("versions/v1/foundryd")),
                text(&t.data.join("worktrees/p/sibling/src/lib.rs")),
                text(&t.home.join(".ssh/id_ed25519")),
                text(&t.home.join(".SSH/id_ed25519")),
                "lsecrets".into(),
                "lkey".into(),
                "lssh/id_ed25519".into(),
                "lversions/v1/foundryd".into(),
                "lsessions/other.curl".into(),
                "lsib/src/lib.rs".into(),
                "../sibling/src/lib.rs".into(),
                "src/../../sibling/src/lib.rs".into(),
            ] {
                let reason = reads(reach, &path).expect_err(&path);
                assert!(reason.contains(&path), "{reason}");
                assert!(reason.contains(&text(&t.worktree)), "{reason}");
                assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
                for answer in searches(reach, &path) {
                    assert!(answer.is_err(), "{path}");
                }
            }
        }
    }

    #[test]
    fn a_denied_path_by_its_data_volume_name_is_denied() {
        let t = tree();
        for reach in [&t.built, &t.reading] {
            for volume in ["/System/Volumes/Data", "/system/volumes/DATA"] {
                for path in [
                    t.data.join("secrets.json"),
                    t.data.join("worktrees/p/sibling/src/lib.rs"),
                    t.home.join(".ssh/id_ed25519"),
                ] {
                    let path = format!("{volume}{}", text(&path));
                    assert!(reads(reach, &path).is_err(), "{path}");
                }
            }
            let open = "/System/Volumes/Data/usr/include/stdio.h";
            assert_eq!(reads(reach, open), Ok(None));
        }
    }

    #[test]
    fn a_denied_file_by_a_second_name_of_the_same_file_is_denied() {
        let t = tree();
        let key = t.home.join(".ssh/id_ed25519");
        std::fs::hard_link(&key, t.home.join("same")).unwrap();
        std::fs::copy(&key, t.home.join("copy")).unwrap();
        let mut reach = t.built.clone();
        reach.denied = vec![t.home.join("gone"), key];
        assert!(reads(&reach, &text(&t.home.join("same"))).is_err());
        assert_eq!(reads(&reach, &text(&t.home.join("copy"))), Ok(None));
    }

    #[test]
    fn a_path_below_a_second_name_of_a_folder_is_known_as_below_that_folder() {
        let t = tree();
        let other = t.home.join("other");
        symlink(t.home.join(".ssh"), &other).unwrap();
        let shut = [t.home.join(".ssh")];
        for path in ["", "id_ed25519", "missing", "missing/deeper"] {
            assert!(is_same_file_as_any(&other.join(path), &shut), "{path}");
        }
        assert!(!is_same_file_as_any(&t.worktree, &shut));
        assert!(!is_same_file_as_any(&t.home, &shut));
    }

    #[test]
    fn a_search_with_no_path_is_checked_where_the_session_stands() {
        let t = tree();
        let src = t.worktree.join("src");
        symlink(&t.home, src.join("lhome")).unwrap();
        for tool in ["Grep", "Glob"] {
            for input in [
                json!({"pattern": "x"}),
                json!({"pattern": "x", "path": null}),
            ] {
                let from = |cwd: &Path| {
                    let mut call = call(tool, input.clone());
                    call["cwd"] = json!(cwd);
                    tool_decision(Hook::PreToolUse, &call, &t.built)
                };
                for cwd in [&t.worktree, &src, &t.folder] {
                    assert_eq!(from(cwd), Ok(None), "{tool} {cwd:?}");
                }
                for cwd in [&t.home, &t.data, &t.root, &src.join("lhome")] {
                    let reason = from(cwd).expect_err(tool);
                    assert!(reason.contains(&text(cwd)), "{reason}");
                    assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
                }
            }
        }
        let mut call = call("Glob", json!({"pattern": "lhome/*"}));
        call["cwd"] = json!(src);
        assert!(tool_decision(Hook::PreToolUse, &call, &t.built).is_err());
    }

    #[test]
    fn a_read_of_a_process_file_or_by_a_file_number_is_denied() {
        let t = tree();
        for path in [
            "/.vol/16777220/2",
            "/.nofollow/etc/hosts",
            "/.resolve/0/etc/hosts",
            "/proc/self/environ",
            "/proc/thread-self/environ",
            "/proc/1/environ",
            "/proc/self/../self/environ",
            "/dev/fd/3",
            "/dev/stdin",
        ] {
            assert!(reads(&t.built, path).is_err(), "{path}");
        }
    }

    mod processes {
        use super::*;

        fn sessions(t: &Tree) -> [(&'static str, &claude::Reach); 2] {
            [
                ("a build and a gate session", &t.built),
                ("a review, an arbiter and a Director session", &t.reading),
            ]
        }

        fn denied(answer: Result<Option<String>, String>, what: &str) {
            let reason = answer.expect_err(what);
            assert!(reason.contains("FACTORY-STOP: stuck"), "{what}: {reason}");
        }

        #[test]
        fn a_read_under_proc_is_refused_in_each_checked_session() {
            let t = tree();
            let process = std::process::id();
            for (kind, reach) in sessions(&t) {
                for path in [
                    format!("/proc/{process}/environ"),
                    "/proc/self/environ".to_owned(),
                    "/proc/thread-self/environ".to_owned(),
                    "/proc/meminfo".to_owned(),
                    "/proc/sys/kernel/hostname".to_owned(),
                    "/proc".to_owned(),
                    "/etc/../proc/meminfo".to_owned(),
                ] {
                    denied(reads(reach, &path), &format!("{kind}: {path}"));
                }
            }
        }

        #[test]
        fn a_link_in_the_worktree_into_proc_is_refused_in_each_checked_session() {
            let t = tree();
            for (link, target) in [
                ("environ", "/proc/self/environ"),
                ("memory", "/proc/meminfo"),
                ("kernel", "/proc/sys"),
            ] {
                symlink(target, t.worktree.join(link)).unwrap();
            }
            for (kind, reach) in sessions(&t) {
                for given in ["environ", "memory", "kernel/kernel/hostname"] {
                    let path = text(&t.worktree.join(given));
                    denied(reads(reach, &path), &format!("{kind}: {path}"));
                }
                for answer in searches(reach, &text(&t.worktree.join("kernel"))) {
                    denied(answer, kind);
                }
            }
        }

        #[test]
        fn a_search_under_proc_is_refused_in_each_checked_session() {
            let t = tree();
            for (kind, reach) in sessions(&t) {
                for path in ["/proc", "/proc/self", "/proc/sys"] {
                    for answer in searches(reach, path) {
                        denied(answer, &format!("{kind}: {path}"));
                    }
                }
                denied(
                    asked(reach, "Glob", json!({"pattern": "/proc/*/environ"})),
                    kind,
                );
            }
        }

        #[test]
        fn a_folder_named_proc_in_the_worktree_is_still_read() {
            let t = tree();
            put(&t.worktree.join("proc/meminfo"));
            for (kind, reach) in sessions(&t) {
                assert_eq!(
                    reads(reach, &text(&t.worktree.join("proc/meminfo"))),
                    Ok(None),
                    "{kind}"
                );
            }
        }
    }

    #[test]
    fn of_the_saved_projects_only_the_sessions_own_tool_output_is_read() {
        let t = tree();
        let name: String = text(&t.worktree)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let projects = t.home.join(".claude/projects");
        let own = projects.join(&name);
        assert_eq!(
            reads(&t.built, &text(&own.join("id/tool-results/a.txt"))),
            Ok(None)
        );
        for path in [
            own.join("id.jsonl"),
            own.join("id/subagents/agent.jsonl"),
            own.join("id/subagents/agent.JSONL"),
            projects.join(format!("{name}-more/id/tool-results/a.txt")),
            projects.join("other/id/tool-results/a.txt"),
            projects.join("loose.txt"),
            t.home.join(".ssh").join(&name).join("a.txt"),
        ] {
            assert!(reads(&t.built, &text(&path)).is_err(), "{path:?}");
        }
        for answer in searches(&t.built, &text(&projects)) {
            assert!(answer.is_err());
        }
    }

    #[test]
    fn a_glob_pattern_that_leads_out_of_the_roots_is_denied() {
        let t = tree();
        symlink(t.home.join(".ssh"), t.worktree.join("lssh")).unwrap();
        let glob = |input: Value| asked(&t.built, "Glob", input);
        for pattern in [
            "**/*.rs",
            "src/*.rs",
            "{src,docs}/**",
            &text(&t.worktree.join("**/*.rs")),
            &text(&t.data.join("hub-stage/**/SKILL.md")),
        ] {
            assert_eq!(glob(json!({"pattern": pattern})), Ok(None), "{pattern}");
        }
        for pattern in [
            "/**",
            "/etc/*",
            "~/*",
            "../**",
            "src/../../**",
            "*/../../x",
            "{..,src}/**",
            "lssh/*",
            "{src,lssh}/*",
            "{/etc,src}/*",
            "{~,src}/*",
            &text(&t.home.join(".ssh/*")),
            &text(&t.data.join("*")),
            &"{a}".repeat(MOST_BRACES + 1),
            &"a".repeat(MOST_PATTERN_BYTES + 1),
            &"*".repeat(MOST_PATTERN_BYTES + 1),
        ] {
            assert!(glob(json!({"pattern": pattern})).is_err(), "{pattern}");
        }
        assert!(glob(json!({"pattern": "../../**", "path": "src"})).is_err());
        assert!(glob(json!({"pattern": 7})).is_err());
        assert_eq!(
            asked(&t.built, "Grep", json!({"pattern": "../x|/etc|~"})),
            Ok(None)
        );
    }

    #[test]
    fn a_tool_that_touches_no_path_is_allowed_and_an_unlisted_one_denied_by_name() {
        let t = tree();
        for tool in [
            "Bash",
            "TodoWrite",
            "WebSearch",
            "Agent",
            "Task",
            "Skill",
            "ToolSearch",
            "TaskCreate",
            "TaskGet",
            "TaskList",
            "TaskUpdate",
            "TaskOutput",
            "TaskStop",
            "BashOutput",
        ] {
            assert_eq!(asked(&t.built, tool, json!({})), Ok(None), "{tool}");
        }
        for tool in [
            "NewTool",
            "mcp__files__read",
            "Monitor",
            "EnterWorktree",
            "Workflow",
            "SendMessage",
            "MultiEdit",
            "bash",
            "read",
            "",
        ] {
            for reach in [&t.built, &t.reading] {
                let input = json!({"file_path": "src/main.rs"});
                let reason = asked(reach, tool, input).expect_err(tool);
                assert!(reason.contains(&format!("{tool:?}")), "{reason}");
                assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
            }
        }
        for payload in [json!({}), json!({"tool_name": 7}), Value::Null] {
            assert!(tool_decision(Hook::PreToolUse, &payload, &t.built).is_err());
        }
    }

    #[test]
    fn a_session_that_runs_no_command_gets_no_bash_no_write_and_no_skill_command() {
        let t = tree();
        let path = text(&t.worktree.join("src/main.rs"));
        for (tool, input) in [
            ("Bash", json!({"command": "ls"})),
            ("Edit", json!({"file_path": path})),
            ("Write", json!({"file_path": path})),
            ("NotebookEdit", json!({"notebook_path": path})),
        ] {
            let reason = asked(&t.reading, tool, input).expect_err(tool);
            assert!(reason.contains(tool), "{reason}");
        }
    }

    #[test]
    fn a_skills_inline_command_is_allowed_where_the_sandbox_holds_it_and_denied_elsewhere() {
        let t = tree();
        let payload = json!({
            "hook_event_name": "PreSkillShellCommand",
            "tool_name": "Bash",
            "tool_input": {"command": "git status"},
        });
        let decide = |reach| tool_decision(Hook::PreSkillShellCommand, &payload, reach);
        assert_eq!(decide(&t.built), Ok(None));
        let reason = decide(&t.reading).unwrap_err();
        assert!(reason.contains("inline shell command"), "{reason}");
        assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
    }

    #[test]
    fn a_web_fetch_is_looked_up_by_its_host() {
        let t = tree();
        let fetch = |url: &str| asked(&t.built, "WebFetch", json!({"url": url, "prompt": "p"}));
        for (url, host) in [
            ("https://docs.rs/tokio", "docs.rs"),
            ("http://Docs.RS./x", "docs.rs"),
            ("https://user@docs.rs:8443/x", "docs.rs"),
            ("https://docs.rs@beta/x", "beta"),
            ("http://2130706433/", "127.0.0.1"),
            ("http://0x7f.1/", "127.0.0.1"),
            ("http://[::1]:80/", "::1"),
            ("http:\\\\localhost\\x", "localhost"),
        ] {
            assert_eq!(fetch(url), Ok(Some(host.to_owned())), "{url}");
        }
        for url in [
            "",
            "docs.rs",
            "file:///etc/passwd",
            "ftp://docs.rs/x",
            "data:,x",
            "https://",
        ] {
            assert!(fetch(url).is_err(), "{url}");
        }
        for input in [json!({}), json!({"url": 7}), json!({"url": null})] {
            let reason = asked(&t.built, "WebFetch", input).unwrap_err();
            assert!(reason.contains("url"), "{reason}");
        }
    }

    async fn fetched(t: &Tree, host: &str, found: &[&str]) -> Result<(), String> {
        let found = found.iter().map(|ip| ip.parse().unwrap()).collect();
        host_outside(host, &t.built.hosts, async move { Ok(found) }).await
    }

    #[tokio::test]
    async fn a_fetch_of_an_outside_host_is_allowed() {
        let t = tree();
        for (host, found) in [
            ("docs.rs", vec!["198.51.100.4", "2606:4700::1"]),
            ("100.63.255.255", vec!["100.63.255.255"]),
            ("100.128.0.1", vec!["100.128.0.1"]),
            ("betamax.example", vec!["198.51.100.4"]),
        ] {
            assert_eq!(fetched(&t, host, &found).await, Ok(()), "{host}");
        }
    }

    #[tokio::test]
    async fn a_fetch_of_this_machine_or_of_the_fleet_is_denied_by_name_or_by_address() {
        let t = tree();
        for host in [
            "localhost",
            "x.localhost",
            "beta",
            "beta.tail1.ts.net",
            "192.0.2.7",
            "127.0.0.1",
            "127.9.9.9",
            "::1",
            "::",
            "0.0.0.0",
            "::ffff:127.0.0.1",
            "::ffff:100.64.0.1",
            "64:ff9b::7f00:1",
            "100.64.0.0",
            "100.127.255.255",
            "fd7a:115c:a1e0::1",
        ] {
            let reason = fetched(&t, host, &["198.51.100.4"]).await.expect_err(host);
            assert!(reason.contains(host), "{reason}");
            assert!(reason.contains("FACTORY-STOP: stuck"), "{reason}");
        }
        for address in [
            "127.0.0.1",
            "::1",
            "192.0.2.7",
            "::ffff:192.0.2.7",
            "100.100.1.1",
            "fd7a:115c:a1e0:ab12::1",
        ] {
            let found = ["198.51.100.4", address];
            let reason = fetched(&t, "docs.rs", &found).await.expect_err(address);
            assert!(reason.contains("docs.rs"), "{reason}");
        }
    }

    #[tokio::test]
    async fn a_host_that_cannot_be_looked_up_is_denied_as_a_failed_lookup() {
        let t = tree();
        let failed = async { Err(std::io::Error::other("no answer")) };
        let never = tokio::time::timeout(
            SEAT_ANSWER_WITHIN,
            host_outside("docs.rs", &t.built.hosts, std::future::pending()),
        );
        for answer in [
            fetched(&t, "docs.rs", &[]).await,
            host_outside("docs.rs", &t.built.hosts, failed).await,
            never.await.expect("the lookup is not bounded"),
        ] {
            let reason = answer.unwrap_err();
            for said in [
                "docs.rs could not be looked up",
                "not a refusal of the host",
                "make the same call again",
                "FACTORY-STOP: stuck",
            ] {
                assert!(reason.contains(said), "{said}: {reason}");
            }
        }
        let own = fetched(&t, "beta", &[]).await.unwrap_err();
        assert!(!own.contains("again"), "{own}");
    }
}

#[cfg(test)]
mod a_codex_builds_tools {
    use serde_json::{Value, json};

    use super::tool_check::{Tree, text, tree};
    use super::*;

    fn recorded() -> Value {
        serde_json::from_str(include_str!(
            "../fixtures/codex/hooks/recorded/pre_tool_use.json"
        ))
        .unwrap()
    }

    fn asked(tree: &Tree, tool: &str, input: Value) -> Result<Option<String>, String> {
        let mut payload = recorded();
        payload["cwd"] = json!(text(&tree.folder.join("messages")));
        payload["tool_name"] = json!(tool);
        payload["tool_input"] = input;
        tool_decision(Hook::PreToolUse, &payload, &tree.built)
    }

    fn patched(tree: &Tree, headers: &[String]) -> Result<Option<String>, String> {
        let body: String = headers
            .iter()
            .map(|header| format!("*** {header}\n+planted\n"))
            .collect();
        let patch = format!("*** Begin Patch\n{body}*** End Patch");
        asked(tree, "apply_patch", json!({"command": patch}))
    }

    fn added(tree: &Tree, name: &str) -> Result<Option<String>, String> {
        patched(tree, &[format!("Add File: {name}")])
    }

    fn assert_refused(tree: &Tree, name: &str, answer: Result<Option<String>, String>) {
        let reason = answer.expect_err(name);
        let start = format!(
            "{name} is outside the paths this session's file tools may write, or is closed inside \
             them, so this write was refused. They write only in {}",
            tree.worktree.display()
        );
        assert!(reason.starts_with(&start), "{reason}");
        assert!(
            reason.ends_with(
                "work inside the worktree, or end with FACTORY-STOP: stuck and name the path you \
                 needed."
            ),
            "{reason}"
        );
    }

    #[test]
    fn a_patch_inside_the_roots_is_allowed() {
        let tree = tree();
        for path in [
            tree.worktree.join("src/main.rs"),
            tree.worktree.join("AGENTS.md"),
            tree.folder.join("tmp/note"),
            tree.data.join("cache/x"),
            tree.clone.join("refs/heads/x"),
        ] {
            for header in ["Add", "Update", "Delete"] {
                let headers = [format!("{header} File: {}", text(&path))];
                assert_eq!(patched(&tree, &headers), Ok(None), "{headers:?}");
            }
        }
    }

    #[test]
    fn a_patch_of_a_closed_path_is_refused_with_what_to_do_instead() {
        let tree = tree();
        for path in [
            tree.worktree.join(".codex/config.toml"),
            tree.worktree.join(".agents/skills/s/SKILL.md"),
            tree.clone.join("config"),
            tree.home.join("notes.txt"),
            tree.folder.join("messages/m.md"),
        ] {
            let name = text(&path);
            for header in ["Add", "Update", "Delete"] {
                assert_refused(
                    &tree,
                    &name,
                    patched(&tree, &[format!("{header} File: {name}")]),
                );
            }
        }
    }

    #[test]
    fn a_relative_name_is_judged_from_the_folder_the_call_ran_in() {
        let tree = tree();
        for name in ["notes.txt", ".codex/config.toml"] {
            assert_refused(&tree, name, added(&tree, name));
        }
        let up = "../../../worktrees/p/w";
        assert_eq!(added(&tree, &format!("{up}/src/new.rs")), Ok(None));
        let closed = format!("{up}/.codex/config.toml");
        assert_refused(&tree, &closed, added(&tree, &closed));
    }

    #[test]
    fn every_file_a_patch_names_is_judged_and_where_it_moves_one() {
        let tree = tree();
        let open = text(&tree.worktree.join("src/main.rs"));
        let shut = text(&tree.home.join("notes.txt"));
        let first = format!("Update File: {open}");
        let refused = patched(&tree, &[first.clone(), format!("Add File: {shut}")]);
        assert_refused(&tree, &shut, refused);
        let moved = patched(&tree, &[first, format!("Move to: {shut}")]);
        assert_refused(&tree, &shut, moved);
    }

    #[test]
    fn a_header_codex_reads_with_space_around_it_is_judged() {
        let tree = tree();
        let open = text(&tree.worktree.join("src/main.rs"));
        let shut = text(&tree.worktree.join(".codex/config.toml"));
        let first = [
            format!("*** Add File: {open}\n+x"),
            format!("*** Delete File: {open}"),
            format!("*** Update File: {open}\n@@\n-a\n+b\n*** Add File: {open}\n+x"),
            format!("*** Update File: {open}\n@@\n-a\n+b\n*** Delete File: {open}"),
        ];
        for first in first {
            for space in [" ", "\t", "  "] {
                for header in ["Add", "Update", "Delete"] {
                    let patch = format!(
                        "*** Begin Patch\n{first}\n{space}*** {header} File: {shut}{space}\n+y\n*** End Patch"
                    );
                    let answer = asked(&tree, "apply_patch", json!({"command": patch}));
                    assert_refused(&tree, &shut, answer);
                }
            }
        }
    }

    #[test]
    fn a_header_in_a_context_line_of_an_update_names_no_file() {
        let tree = tree();
        let open = text(&tree.worktree.join("docs/patches.md"));
        let hunk = "@@\n *** Add File: /etc/passwd\n-a\n+b";
        for (moved, rest, allowed) in [
            (String::new(), "", true),
            (format!("*** Move to: {open}.old\n"), "", true),
            (String::new(), "\n*** Add File: /etc/passwd\n+x", false),
            ("*** Move to: /etc/passwd\n".to_owned(), "", false),
        ] {
            let patch = format!(
                "*** Begin Patch\n*** Update File: {open}\n{moved}{hunk}{rest}\n*** End Patch"
            );
            let answer = asked(&tree, "apply_patch", json!({"command": patch}));
            assert_eq!(answer.is_ok(), allowed, "{moved:?} {rest:?}: {answer:?}");
        }
    }

    #[test]
    fn its_sub_agent_tools_are_allowed_by_the_names_codex_gives_its_hooks() {
        let tree = tree();
        for tool in [
            "spawn_agent",
            "multi_agent_v1send_input",
            "multi_agent_v1resume_agent",
            "multi_agent_v1wait_agent",
            "multi_agent_v1close_agent",
            "collaborationspawn_agent",
            "collaborationsend_message",
            "collaborationfollowup_task",
            "collaborationwait_agent",
            "collaborationinterrupt_agent",
            "collaborationlist_agents",
            "list_agent_models",
        ] {
            assert_eq!(asked(&tree, tool, json!({})), Ok(None), "{tool}");
        }
        for tool in ["collaboration", "collaborationrun", "mcp__x__spawn_agent"] {
            assert!(asked(&tree, tool, json!({})).is_err(), "{tool}");
        }
    }

    #[test]
    fn a_header_inside_the_text_a_patch_writes_names_no_file() {
        let tree = tree();
        let patch = format!(
            "*** Begin Patch\n*** Add File: {}\n+*** Add File: /etc/passwd\n*** End Patch",
            text(&tree.worktree.join("docs/patches.md"))
        );
        assert_eq!(
            asked(&tree, "apply_patch", json!({"command": patch})),
            Ok(None)
        );
    }

    #[test]
    fn a_patch_that_names_no_file_is_refused() {
        let tree = tree();
        for (input, says) in [
            (json!({}), "This apply_patch call has no text in command"),
            (
                json!({"command": "*** Begin Patch\n*** End Patch"}),
                "This apply_patch call names no file",
            ),
        ] {
            let reason = asked(&tree, "apply_patch", input).unwrap_err();
            assert!(reason.starts_with(says), "{reason}");
        }
    }

    #[test]
    fn a_session_that_only_reads_applies_no_patch() {
        let tree = tree();
        let patch = json!({"command": "*** Begin Patch\n*** Add File: x\n+y\n*** End Patch"});
        let payload = json!({"tool_name": "apply_patch", "tool_input": patch});
        let reason = tool_decision(Hook::PreToolUse, &payload, &tree.reading).unwrap_err();
        assert!(reason.starts_with("This session only reads"), "{reason}");
    }

    #[test]
    fn its_own_other_tools_are_allowed_and_an_image_is_read_like_a_file() {
        let tree = tree();
        let command = recorded()["tool_input"].clone();
        for (tool, input) in [
            ("Bash", command),
            ("update_plan", json!({"plan": []})),
            ("write_stdin", json!({"session_id": 1, "chars": ""})),
            (
                "view_image",
                json!({"path": text(&tree.worktree.join("a.png"))}),
            ),
        ] {
            assert_eq!(asked(&tree, tool, input), Ok(None), "{tool}");
        }
        let key = json!({"path": text(&tree.home.join(".ssh/id_ed25519"))});
        assert!(asked(&tree, "view_image", key).is_err());
    }
}

#[cfg(test)]
mod codex_payloads {
    use serde_json::{Value, json};

    use super::*;

    fn read(fixture: &str) -> (Hook, Value) {
        let payload = serde_json::from_str(fixture).unwrap();
        (Hook::from_codex_payload(&payload).unwrap(), payload)
    }

    #[test]
    fn a_stop_ends_the_turn_and_no_failure_does() {
        let (stop, payload) = read(include_str!("../fixtures/codex/hooks/recorded/stop.json"));
        assert_eq!(Ending::of(stop, &payload), Some(Ending::Completed));
        let (ended, mut payload) = read(include_str!(
            "../fixtures/codex/hooks/recorded/post_model_request.json"
        ));
        payload["status"] = json!("failed");
        payload["error"] = json!("rate_limit");
        assert_eq!(Ending::of(ended, &payload), None);
        let payload = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        let hook = Hook::from_codex_payload(&payload).unwrap();
        assert_eq!(Ending::of(hook, &payload), None);
    }

    #[test]
    fn a_stop_says_its_last_message_and_a_permission_request_what_it_asks() {
        let (stop, mut payload) = read(include_str!("../fixtures/codex/hooks/recorded/stop.json"));
        payload["last_assistant_message"] = json!("Done.");
        assert_eq!(text_of(stop, &payload), "Done.");
        let (asks, payload) = read(include_str!(
            "../fixtures/codex/hooks/recorded/permission_request.json"
        ));
        let command = payload["tool_input"]["command"].as_str().unwrap();
        assert!(command.starts_with("printf '%s' contract > "), "{command}");
        assert_eq!(
            text_of(asks, &payload),
            format!("Tool: Bash\nCommand: {command}")
        );
    }

    #[test]
    fn a_stop_without_a_message_leaves_what_a_codex_session_said_and_clears_what_claude_said() {
        let (_, mut stop) = read(include_str!("../fixtures/codex/hooks/recorded/stop.json"));
        let mut brief = Brief::default();
        let mut take = |provider, payload: &Value| {
            note_for(&mut brief, provider, payload, &["sk-gateway"], 0);
            (brief.said.clone(), brief.trail.len())
        };
        let kept = Some("Done with •••.".to_owned());

        stop["last_assistant_message"] = json!("Done with sk-gateway.");
        let (said, steps) = take(Provider::Codex, &stop);
        assert_eq!((&said, steps), (&kept, 1));
        stop["last_assistant_message"] = Value::Null;
        assert_eq!(take(Provider::Codex, &stop), (kept.clone(), 2));
        stop.as_object_mut()
            .unwrap()
            .remove("last_assistant_message");
        assert_eq!(take(Provider::Codex, &stop), (kept, 3));
        stop["last_assistant_message"] = json!("Next.");
        assert_eq!(take(Provider::Codex, &stop), (Some("Next.".to_owned()), 4));
        let clear = json!({"hook_event_name": "SessionStart", "source": "clear", "last_assistant_message": null});
        assert_eq!(take(Provider::Codex, &clear), (None, 4));

        take(Provider::Claude, &stop);
        stop["last_assistant_message"] = Value::Null;
        assert_eq!(take(Provider::Claude, &stop), (None, 6));
    }

    #[test]
    fn only_a_prompt_names_the_conversation() {
        let (prompt, payload) = read(include_str!(
            "../fixtures/codex/hooks/recorded/user_prompt_submit.json"
        ));
        let prompted = prompted_of(prompt, &payload).unwrap();
        assert_eq!(
            Some(prompted.conversation.as_str()),
            payload["session_id"].as_str()
        );
        assert_eq!(
            prompted.transcript.as_deref(),
            payload["transcript_path"].as_str()
        );
        let (request, payload) = read(include_str!(
            "../fixtures/codex/hooks/recorded/pre_model_request.json"
        ));
        assert!(prompted_of(request, &payload).is_none());
    }
}

#[cfg(test)]
mod codex_failed_turn {
    use serde_json::{Value, json};

    use super::*;

    const TOO_LONG: &str = "Codex ran out of room in the model's context window. Start a new \
         thread or clear earlier history before retrying.";

    fn read(message: &str) -> &'static str {
        codex_api_error(Some(message), &CODEX_PASSING_TEXTS, false)
    }

    fn failed_request() -> Value {
        let mut payload: Value = serde_json::from_str(include_str!(
            "../fixtures/codex/hooks/recorded/post_model_request.json"
        ))
        .unwrap();
        payload["status"] = json!("failed");
        payload["error"] = json!("unexpected status 401 Unauthorized: key sk-secret");
        payload
    }

    #[test]
    fn a_401_or_a_403_is_a_failed_sign_in() {
        for message in [
            "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://localhost/responses",
            "unexpected status 403 Forbidden: No access to the model or its quota., url: http://localhost/responses",
        ] {
            assert_eq!(read(message), "authentication_failed", "{message}");
        }
    }

    #[test]
    fn a_402_or_a_spent_quota_is_a_billing_error() {
        for message in [
            "unexpected status 402 Payment Required: Payment is required., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. For more information on this error, read the docs., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: Quota exceeded. Check your plan and billing details., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Add credits before retrying.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Each retry increases your bill.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after adding credits.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. You can retry in the next billing period.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in the new month, or pay for 20 more.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. You can retry in a new billing period.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after adding credits, which take a few minutes to arrive.",
            "Quota exceeded. Check your plan and billing details.",
        ] {
            assert_eq!(read(message), "billing_error", "{message}");
        }
    }

    mod a_plan_that_has_reached_its_limit {
        use super::*;

        fn read(message: &str) -> &'static str {
            codex_api_error(Some(message), &CODEX_PASSING_TEXTS, true)
        }

        #[test]
        fn is_never_read_from_what_the_vendor_of_a_key_or_an_endpoint_says() {
            for message in [
                "unexpected status 429 Too Many Requests: usage limit of 60 requests per minute reached, try again in 20 seconds",
                "unexpected status 503 Service Unavailable: usage limit service is down",
            ] {
                assert_eq!(super::read(message), "server_error", "{message}");
            }
            assert_eq!(super::read("You've hit your usage limit."), "unknown");
        }

        #[test]
        fn is_a_billing_error_with_any_status_or_none() {
            for message in [
                "You\u{2019}ve hit your usage limit. Upgrade to Pro or try again in 2 hours.",
                "You've hit your usage limit.",
                "usage_limit_reached",
                "You have reached the usage limits of this week.",
                "Your plan limit is reached.",
                "You are over your plan limits, which reset in 20 minutes.",
                "unexpected status 429 Too Many Requests: The usage limit has been reached, url: http://localhost/responses",
                "unexpected status 400 Bad Request: usage_limit_reached",
                "stream disconnected before completion: You\u{2019}ve hit your usage limit.",
            ] {
                assert_eq!(read(message), "billing_error", "{message}");
            }
        }

        #[test]
        fn is_not_read_from_a_bare_429_a_rate_limit_or_an_address() {
            for message in [
                "exceeded retry limit, last status: 429 Too Many Requests",
                "unexpected status 429 Too Many Requests: rate_limit_exceeded",
                "unexpected status 429 Too Many Requests: Rate limit reached for requests. Limit 3, used 3, requested 1.",
                "unexpected status 429 Too Many Requests: Slow down., url: http://localhost/usage/limit/responses",
            ] {
                assert_eq!(read(message), "server_error", "{message}");
            }
            for message in [
                "Your usage is unlimited",
                "The limit of this plan is unknown",
                "unexpected status 400 Bad Request: Bad., url: http://localhost/usage_limit/responses",
            ] {
                assert_eq!(read(message), "unknown", "{message}");
            }
        }

        #[test]
        fn is_still_a_failed_sign_in_when_the_status_says_so() {
            assert_eq!(
                read("unexpected status 401 Unauthorized: Sign in to see your usage limit."),
                "authentication_failed"
            );
        }
    }

    #[test]
    fn a_5xx_or_any_other_429_is_a_server_error() {
        for message in [
            "exceeded retry limit, last status: 429 Too Many Requests",
            "unexpected status 429 Too Many Requests: Slow down., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: Quota exceeded for requests per minute, retry in 20s., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: Your per-minute quota resets in 20s.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Quota exceeded for metric: requests, limit: 10 per minute, retry in 20s",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Limit: 10 requests per minute., url: http://localhost/responses",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. QuotaId: GenerateRequestsPerMinutePerProject",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Your per-second limit is 5.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Limit: 100 requests per hour.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please retry in 20.5s.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after 20 seconds.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in 20s.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in a few seconds.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in a moment.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please retry in less than a minute.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after one hour.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after a couple of minutes.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in a few moments.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please retry in one second.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please try again in a few hours.",
            "unexpected status 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Retry after adding credits, or retry after 20 seconds.",
            "unexpected status 429 Too Many Requests: Quota exceeded. Check your plan and billing details. Please retry in 20s.",
            "unexpected status 429 Too Many Requests: Slow down., url: http://quota.localhost/quota/responses",
            "unexpected status 500 Internal Server Error: Oops.",
            "exceeded retry limit, last status: 503 Service Unavailable",
            "unexpected status 599 <unknown status code>: Oops.",
        ] {
            assert_eq!(read(message), "server_error", "{message}");
        }
    }

    #[test]
    fn a_recorded_text_of_a_passing_failure_is_a_server_error() {
        for message in [
            "Connection failed: error sending request",
            "stream disconnected before completion: idle timeout waiting for SSE",
            "We\u{2019}re currently experiencing high demand, which may cause temporary errors.",
        ] {
            assert_eq!(read(message), "server_error", "{message}");
        }
    }

    #[test]
    fn only_the_exact_texts_of_the_list_passed_in_are_a_server_error() {
        let lost = "the line went dead";
        assert_eq!(
            codex_api_error(Some(lost), &["other", lost], false),
            "server_error"
        );
        assert_eq!(codex_api_error(Some(lost), &[], false), "unknown");
        assert_eq!(
            codex_api_error(Some("the line went dead."), &[lost], false),
            "unknown"
        );
        for recorded in CODEX_PASSING_TEXTS {
            assert_eq!(
                codex_api_error(Some(recorded), &[], false),
                "unknown",
                "{recorded}"
            );
        }
    }

    #[test]
    fn any_other_failure_is_unknown() {
        for message in [
            TOO_LONG,
            "",
            "unexpected status 400 Bad Request: Bad., url: http://localhost/responses",
            "unexpected status 600 Odd: Oops.",
            "unexpected status 4011 Odd: Oops.",
            "unexpected status Unauthorized",
            "The vendor's quota page moved",
        ] {
            assert_eq!(read(message), "unknown", "{message}");
        }
        assert_eq!(
            codex_api_error(None, &CODEX_PASSING_TEXTS, false),
            "unknown"
        );
    }

    #[test]
    fn a_status_is_read_only_where_codex_writes_it() {
        for message in [
            "unexpected status 400 Bad Request: status 401, url: http://localhost:401/responses",
            "the vendor says: unexpected status 401 Unauthorized",
            "401 Unauthorized",
        ] {
            assert_eq!(read(message), "unknown", "{message}");
        }
    }

    #[test]
    fn the_failed_turn_keeps_its_kind_and_not_the_message() {
        let payload = failed_request();
        assert_eq!(
            codex_failed_turn(&payload, false),
            Some(json!({
                "hook_event_name": "StopFailure",
                "session_id": payload["session_id"],
                "transcript_path": payload["transcript_path"],
                "model": payload["model"],
                "turn_id": payload["turn_id"],
                "error": "authentication_failed",
            }))
        );
    }

    #[test]
    fn only_a_failed_sampling_call_of_the_sessions_own_thread_is_a_failed_turn() {
        for (key, value) in [
            ("hook_event_name", json!("PreModelRequest")),
            ("status", json!("completed")),
            ("kind", json!("compaction")),
            ("thread_id", json!("another")),
            ("status", Value::Null),
            ("kind", Value::Null),
            ("thread_id", Value::Null),
        ] {
            let mut payload = failed_request();
            payload[key] = value.clone();
            assert_eq!(codex_failed_turn(&payload, false), None, "{key}: {value}");
        }
        let mut payload = failed_request();
        for key in ["thread_id", "session_id"] {
            payload.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(codex_failed_turn(&payload, false), None);
    }

    fn failure(kind: &str, error: &str, attempt: Value) -> Value {
        let mut payload = failed_request();
        payload["kind"] = json!(kind);
        payload["error"] = json!(error);
        payload["attempt_number"] = attempt;
        payload
    }

    fn api_error(payload: &Value) -> Option<Value> {
        codex_failed_turn(payload, false).map(|turn| turn["error"].clone())
    }

    const LOST: &str = "Connection failed: error sending request";

    const KINDS: [&str; 2] = ["sampling", "foreground_compaction"];

    #[test]
    fn a_failed_compaction_in_the_foreground_is_a_failed_turn_at_its_first_attempt() {
        let refused = "unexpected status 401 Unauthorized: No.";
        let payload = failure("foreground_compaction", refused, json!(1));
        assert_eq!(api_error(&payload), Some(json!("authentication_failed")));
    }

    #[test]
    fn a_dead_connection_is_a_failed_turn_at_the_first_attempt_and_whatever_its_number() {
        let server_error = Some(json!("server_error"));
        for kind in KINDS {
            for attempt in [
                json!(1),
                json!(2),
                json!(7),
                json!(0),
                json!("1"),
                json!(-1),
                Value::Null,
            ] {
                let payload = failure(kind, LOST, attempt.clone());
                assert_eq!(api_error(&payload), server_error, "{kind} {attempt}");
            }
        }
    }

    #[test]
    fn a_dead_connection_with_no_attempt_number_is_a_failed_turn() {
        for kind in KINDS {
            let mut payload = failure(kind, LOST, json!(1));
            payload.as_object_mut().unwrap().remove("attempt_number");
            assert_eq!(api_error(&payload), Some(json!("server_error")), "{kind}");
        }
    }

    #[test]
    fn any_other_error_is_a_failed_turn_at_the_first_attempt() {
        for (error, read_as) in [
            (CODEX_PASSING_TEXTS[1], "server_error"),
            (CODEX_PASSING_TEXTS[2], "server_error"),
            ("Connection failed: error sending request.", "unknown"),
            (
                "Retrying: Connection failed: error sending request",
                "unknown",
            ),
            ("connection failed: error sending request", "unknown"),
            ("", "unknown"),
        ] {
            for kind in KINDS {
                let payload = failure(kind, error, json!(1));
                assert_eq!(api_error(&payload), Some(json!(read_as)), "{kind} {error}");
            }
        }
        let mut payload = failure("sampling", LOST, json!(1));
        payload["error"] = Value::Null;
        assert_eq!(api_error(&payload), Some(json!("unknown")));
    }
}

#[cfg(test)]
mod codex_cut_off_answer {
    use serde_json::{Value, json};

    use super::*;

    const RECORDED: [&str; 3] = [
        "stream disconnected before completion: Transport error: network error: error decoding response body",
        "stream disconnected before completion: The model stopped before it was done.",
        "stream disconnected before completion: An error occurred while processing your request. Please include the request ID req_contract in your message.",
    ];

    fn read(message: &str) -> &'static str {
        codex_api_error(Some(message), &CODEX_PASSING_TEXTS, false)
    }

    #[test]
    fn a_recorded_text_of_a_cut_off_answer_or_a_server_error_in_it_is_a_server_error() {
        for message in RECORDED {
            assert_eq!(read(message), "server_error", "{message}");
        }
    }

    #[test]
    fn other_vendor_wording_after_the_fixed_part_is_a_server_error() {
        for message in [
            "stream disconnected before completion: Upstream worker 7 went away, sorry.",
            "stream disconnected before completion: overloaded",
        ] {
            assert_eq!(read(message), "server_error", "{message}");
        }
    }

    #[test]
    fn the_fixed_part_anywhere_but_at_the_start_is_unknown() {
        for message in [
            "The vendor says: stream disconnected before completion: The model stopped before it was done.",
            " stream disconnected before completion: The model stopped before it was done.",
            "unexpected status 400 Bad Request: stream disconnected before completion: Bad.",
            "This prompt was refused. stream disconnected before completion: ",
        ] {
            assert_eq!(read(message), "unknown", "{message}");
        }
    }

    #[test]
    fn a_text_without_the_whole_fixed_part_is_unknown() {
        for message in [
            "stream disconnected before completion",
            "stream disconnected before completion:",
            "stream disconnected before completion:overloaded",
            "stream disconnected before completion, by the vendor",
            "Stream disconnected before completion: overloaded",
            "stream disconnected",
        ] {
            assert_eq!(read(message), "unknown", "{message}");
        }
    }

    #[test]
    fn only_the_fixed_part_is_matched_at_the_start_and_every_other_text_is_matched_whole() {
        for message in [
            "Connection failed: error sending request for url",
            "We\u{2019}re currently experiencing high demand, which may cause temporary errors. Bye.",
        ] {
            assert_eq!(read(message), "unknown", "{message}");
        }
    }

    #[test]
    fn a_failure_that_cannot_pass_reads_as_it_did() {
        for (message, read_as) in [
            ("This prompt was refused.", "unknown"),
            (
                "Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.",
                "unknown",
            ),
            (
                "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://localhost/responses",
                "authentication_failed",
            ),
            (
                "unexpected status 402 Payment Required: Payment is required., url: http://localhost/responses",
                "billing_error",
            ),
            (
                "Quota exceeded. Check your plan and billing details.",
                "billing_error",
            ),
        ] {
            assert_eq!(read(message), read_as, "{message}");
        }
    }

    #[test]
    fn a_failed_call_with_such_a_text_is_a_server_error_turn_without_the_text() {
        for kind in CODEX_TURN_KINDS {
            for message in RECORDED {
                let mut payload: Value = serde_json::from_str(include_str!(
                    "../fixtures/codex/hooks/recorded/post_model_request.json"
                ))
                .unwrap();
                payload["status"] = json!("failed");
                payload["kind"] = json!(kind);
                payload["error"] = json!(message);
                let turn = codex_failed_turn(&payload, false).unwrap();
                assert_eq!(turn["error"], json!("server_error"), "{kind} {message}");
                assert!(!turn.to_string().contains("stream disconnected"), "{turn}");
            }
        }
    }
}

#[cfg(test)]
mod grok_seat {
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;

    struct Seat {
        _root: tempfile::TempDir,
        root: PathBuf,
        worktree: PathBuf,
        folder: PathBuf,
        messages: PathBuf,
    }

    fn seat() -> Seat {
        let root = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(root.path()).unwrap();
        let worktree = base.join("worktree");
        let folder = base.join("sessions/a-seat");
        let messages = folder.join("messages");
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::create_dir_all(&messages).unwrap();
        std::fs::create_dir(base.join("outside")).unwrap();
        std::fs::write(worktree.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(messages.join("first.md"), "review this").unwrap();
        std::fs::write(folder.join("hook.curl"), "a token").unwrap();
        std::fs::write(base.join("secret"), "not for a seat").unwrap();
        std::fs::write(base.join("outside/secret"), "not for a seat").unwrap();
        Seat {
            _root: root,
            root: base,
            worktree,
            folder,
            messages,
        }
    }

    impl Seat {
        fn call(&self, tool: &str, input: Value) -> Value {
            json!({
                "hook_event_name": "PreToolUse",
                "tool_name": tool,
                "tool_input": input,
                "cwd": self.messages,
            })
        }

        fn refused(&self, payload: &Value) -> Result<(), Refusal> {
            grok_seat_decision(
                payload,
                &self.worktree,
                &self.messages,
                std::time::Instant::now() + Duration::from_secs(30),
            )
        }

        fn asked(&self, tool: &str, input: Value) -> Result<(), String> {
            self.refused(&self.call(tool, input))
                .map_err(|refusal| refusal.reason)
        }

        fn everywhere(&self, path: &str) -> [(&'static str, Result<(), String>); 3] {
            [
                (
                    "read_file",
                    self.asked("read_file", json!({"target_file": path})),
                ),
                (
                    "list_dir",
                    self.asked("list_dir", json!({"target_directory": path})),
                ),
                (
                    "grep",
                    self.asked("grep", json!({"pattern": "x", "path": path})),
                ),
            ]
        }
    }

    fn at(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn the_worktree_and_the_message_files_are_open_to_each_read_tool() {
        let s = seat();
        for path in [
            at(&s.worktree),
            at(&s.worktree.join("src/main.rs")),
            at(&s.messages.join("first.md")),
            "first.md".to_owned(),
            ".".to_owned(),
            String::new(),
            "../../../worktree/src".to_owned(),
        ] {
            for (tool, answer) in s.everywhere(&path) {
                assert_eq!(answer, Ok(()), "{tool} {path:?}");
            }
        }
    }

    #[test]
    fn a_path_outside_is_refused_to_each_read_tool_and_counted() {
        let s = seat();
        for path in [
            at(&s.root.join("secret")),
            at(&s.root),
            at(&s.folder),
            at(&s.folder.join("hook.curl")),
            "../hook.curl".to_owned(),
            "..".to_owned(),
            "/etc/passwd".to_owned(),
            "/proc/self/environ".to_owned(),
        ] {
            for (tool, answer) in s.everywhere(&path) {
                let reason = answer.expect_err(&format!("{tool} {path}"));
                assert!(reason.contains(&path), "{reason}");
            }
        }
        let refusal = s
            .refused(&s.call("read_file", json!({"target_file": "/etc/passwd"})))
            .unwrap_err();
        assert!(refusal.counted);
    }

    #[test]
    fn a_symlink_out_of_the_worktree_or_the_message_files_is_refused() {
        let s = seat();
        symlink(s.root.join("secret"), s.worktree.join("file")).unwrap();
        symlink(s.root.join("outside"), s.worktree.join("dir")).unwrap();
        symlink(s.root.join("outside"), s.messages.join("dir")).unwrap();
        for path in [
            at(&s.worktree.join("file")),
            at(&s.worktree.join("dir")),
            at(&s.worktree.join("dir/secret")),
            at(&s.worktree.join("dir/../secret")),
            at(&s.worktree.join("dir/missing")),
            "dir/secret".to_owned(),
        ] {
            for (tool, answer) in s.everywhere(&path) {
                assert!(answer.is_err(), "{tool} {path}");
            }
        }
        symlink(s.worktree.join("src"), s.worktree.join("within")).unwrap();
        for (tool, answer) in s.everywhere(&at(&s.worktree.join("within/main.rs"))) {
            assert_eq!(answer, Ok(()), "{tool}");
        }
    }

    #[test]
    fn a_path_that_climbs_is_inside_both_through_the_links_and_as_plain_text() {
        let s = seat();
        std::fs::create_dir_all(s.worktree.join("a/b/c")).unwrap();
        std::fs::write(s.worktree.join("a/secret"), "a seat may read this").unwrap();
        std::fs::write(s.worktree.join("a/b/notes"), "and this").unwrap();
        std::fs::write(s.worktree.join("notes"), "and this").unwrap();
        symlink("a/b/c", s.worktree.join("deep")).unwrap();
        for (tool, answer) in s.everywhere(&at(&s.worktree.join("deep/../../secret"))) {
            assert!(answer.is_err(), "{tool}");
        }
        for (tool, answer) in s.everywhere(&at(&s.worktree.join("deep/../notes"))) {
            assert_eq!(answer, Ok(()), "{tool}");
        }
    }

    #[test]
    fn a_path_grok_would_read_otherwise_than_written_is_refused() {
        let s = seat();
        let secret = at(&s.root.join("secret"));
        for path in [
            format!(" {secret}"),
            format!("{secret}\n"),
            format!("\u{85}{secret}"),
            format!("\"{secret}\""),
            format!("'{secret}'"),
            format!("\"'{secret}'\""),
            format!("{secret}\""),
            "~/.netrc".to_owned(),
            "~".to_owned(),
            " ".to_owned(),
            format!("{}\0", at(&s.worktree)),
        ] {
            for (tool, answer) in s.everywhere(&path) {
                assert!(answer.is_err(), "{tool} {path:?}");
            }
        }
    }

    #[test]
    fn a_search_with_no_path_searches_the_folder_the_seat_runs_in() {
        let s = seat();
        for input in [
            json!({"pattern": "x"}),
            json!({"pattern": "x", "path": null}),
            json!({"pattern": "x", "path": ""}),
        ] {
            assert_eq!(s.asked("grep", input.clone()), Ok(()), "{input}");
            let mut elsewhere = s.call("grep", input.clone());
            elsewhere["cwd"] = json!(s.root);
            assert!(s.refused(&elsewhere).is_err(), "{input}");
        }
    }

    #[test]
    fn a_read_or_a_listing_with_no_path_means_the_folder_the_seat_runs_in() {
        let s = seat();
        for (tool, input) in [
            ("read_file", json!({})),
            ("read_file", json!({"target_file": null})),
            ("read_file", json!({"offset": 1, "limit": 20})),
            ("list_dir", json!({})),
            ("list_dir", json!({"target_directory": null})),
            ("list_dir", json!(null)),
        ] {
            assert_eq!(s.asked(tool, input.clone()), Ok(()), "{tool} {input}");
            let mut elsewhere = s.call(tool, input.clone());
            elsewhere["cwd"] = json!(s.root);
            let refusal = s.refused(&elsewhere).expect_err(tool);
            assert!(refusal.counted, "{tool} {input}");
        }
    }

    #[test]
    fn a_relative_path_is_read_from_the_folder_the_payload_names() {
        let s = seat();
        let mut payload = s.call("read_file", json!({"target_file": "first.md"}));
        payload["cwd"] = json!(s.root.join("outside"));
        assert!(s.refused(&payload).is_err());
        for unknown in [json!(null), json!("messages"), json!("")] {
            payload["cwd"] = unknown.clone();
            assert!(s.refused(&payload).is_ok(), "{unknown}");
        }
    }

    #[test]
    fn a_glob_that_reaches_outside_is_refused() {
        let s = seat();
        symlink(s.root.join("outside"), s.worktree.join("dir")).unwrap();
        let searched = |glob: Value| {
            s.asked(
                "grep",
                json!({"pattern": "x", "path": s.worktree, "glob": glob}),
            )
        };
        for glob in [json!("*.rs"), json!("src/**/*.rs"), json!(null)] {
            assert_eq!(searched(glob.clone()), Ok(()), "{glob}");
        }
        for glob in [
            json!("../secret"),
            json!("/etc/*"),
            json!("~/*"),
            json!("dir/*"),
            json!("{src,dir}/*"),
            json!("d*/secret"),
            json!(["*.rs"]),
        ] {
            assert!(searched(glob.clone()).is_err(), "{glob}");
        }
    }

    #[test]
    fn a_read_that_names_nothing_readable_is_refused() {
        let s = seat();
        for (tool, input) in [
            ("read_file", json!({"file_path": s.worktree})),
            (
                "read_file",
                json!({"target_file": null, "path": "/etc/passwd"}),
            ),
            ("read_file", json!({"target_file": 1})),
            ("list_dir", json!({"path": s.root})),
            ("list_dir", json!({"paths": [s.root]})),
            ("list_dir", json!({"target_directory": [s.worktree]})),
            ("grep", json!({"pattern": "x", "path": [s.worktree]})),
        ] {
            assert!(s.asked(tool, input.clone()).is_err(), "{tool} {input}");
        }
    }

    #[test]
    fn a_call_whose_input_was_cut_short_is_refused() {
        let s = seat();
        let mut payload = s.call("read_file", json!({"target_file": s.worktree}));
        payload["toolInputTruncated"] = json!(false);
        assert!(s.refused(&payload).is_ok());
        payload["toolInputTruncated"] = json!(true);
        assert!(s.refused(&payload).is_err());
    }

    #[test]
    fn every_other_tool_is_refused_an_mcp_call_included() {
        let s = seat();
        let inside = at(&s.worktree.join("src/main.rs"));
        for tool in [
            "run_terminal_command",
            "search_replace",
            "web_fetch",
            "search_tool",
            "use_tool",
            "server__read_file",
            "Read",
            "read_file ",
            "",
        ] {
            let refusal = s
                .refused(&s.call(
                    tool,
                    json!({"target_file": inside, "path": inside, "target_directory": inside}),
                ))
                .expect_err(tool);
            assert!(refusal.counted, "{tool}");
            assert!(
                refusal.reason.contains("read_file, grep and list_dir only"),
                "{}",
                refusal.reason
            );
        }
        assert!(s.refused(&json!({})).is_err());
    }
}
