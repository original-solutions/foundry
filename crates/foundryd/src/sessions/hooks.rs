//! `POST /hooks/{session}`: where Claude Code's hooks, and the fake agent's, post their events.

use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::response::{IntoResponse as _, Response};
use foundry_proto::factory::AtLimit;
use foundry_proto::ids::SessionId;
use tokio::time::Instant;

use super::brief::acts_on;
use super::claude::{self, TurnEnd};
use super::state::{Event, Hook, at_rest_after};
use super::{Backoff, Inner, Live, lock};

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
    let payload = serde_json::from_slice::<serde_json::Value>(&body).ok();
    let Some((payload, hook)) = payload.and_then(|p| Hook::from_payload(&p).map(|hook| (p, hook)))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    answered(inner, live, hook, payload, std::time::Instant::now()).await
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
    let session = live.id;
    let (applied_now, applied_before) = tokio::sync::oneshot::channel::<()>();
    let before = lock(&live.hook_applied).replace(applied_before);
    let answer_by = started + SEAT_ANSWER_WITHIN;
    let decided = seat_decided(&inner, &live, hook, &payload, answer_by).await;
    note(&inner, &live, &payload);
    let text = text_of(hook, &payload);
    let ending = Ending::of(hook, &payload);
    let api_error = ending
        .as_ref()
        .and_then(Ending::api_error)
        .map(str::to_owned);
    let ended = ending.as_ref().and_then(Ending::turn);
    let at_rest = at_rest_after(hook, &payload);
    let prompted = prompted_of(hook, &payload);
    let said = Said {
        text,
        api_error,
        prompted,
        transcript: transcript_of(&payload).map(str::to_owned),
    };
    let (applied_inner, applied_live) = (inner.clone(), live.clone());
    let applied = tokio::spawn(async move {
        let (inner, live) = (applied_inner, applied_live);
        let give_up_at = Instant::now() + KEEP_TRYING_FOR;
        if let Some(before) = before {
            let _ = before.await;
        }
        let status = apply(&inner, &live, hook, &said, at_rest, give_up_at).await;
        let status = match ended {
            Some(end) if status == StatusCode::NO_CONTENT => {
                mark_account(&inner, &live, end, give_up_at).await
            }
            _ => status,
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
        _ => tracing::warn!(session = %session, "council seat read answered, hook not recorded"),
    }
    let answer = match decided {
        Ok(()) => claude::seat_allow(),
        Err(refusal) => {
            if refusal.counted && counts_refusal(started.elapsed()) {
                inner.seat_read_refused(live.id);
            }
            tracing::warn!(session = %session, counted = refusal.counted, "council seat read refused");
            claude::seat_deny(&refusal.reason)
        }
    };
    (StatusCode::OK, axum::Json(answer)).into_response()
}

async fn seat_decided(
    inner: &Inner,
    live: &Live,
    hook: Hook,
    payload: &serde_json::Value,
    answer_by: std::time::Instant,
) -> Option<Result<(), Refusal>> {
    if hook != Hook::PreToolUse {
        return None;
    }
    let worktree = inner.seat_worktree(live.id)?;
    let folder = super::factory::folder(&inner.dir, live.id);
    let payload = payload.clone();
    Some(
        super::blocking(move || seat_decision(&payload, &worktree, &folder, answer_by))
            .await
            .unwrap_or_else(|_| Err(Refusal::counted(claude::SEAT_UNCHECKED.to_owned()))),
    )
}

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
}

pub(super) fn seat_decision(
    payload: &serde_json::Value,
    worktree: &FsPath,
    folder: &FsPath,
    answer_by: std::time::Instant,
) -> Result<(), Refusal> {
    let tool = payload
        .get("tool_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let input = payload
        .get("tool_input")
        .unwrap_or(&serde_json::Value::Null);
    let within = Within::of(worktree, folder);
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
            "A council seat reads with Read, Grep and Glob only, so the tool {tool:?} was refused."
        ))),
    }
}

struct Within {
    worktree: Option<PathBuf>,
    roots: Vec<PathBuf>,
}

impl Within {
    fn of(worktree: &FsPath, folder: &FsPath) -> Self {
        let worktree = std::fs::canonicalize(worktree).ok();
        let roots = worktree
            .iter()
            .cloned()
            .chain(std::fs::canonicalize(folder).ok())
            .collect();
        Self { worktree, roots }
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
            Some(serde_json::Value::String(path)) => self.check(path),
            Some(_) => Err("A search whose path is not text was refused.".to_owned()),
        }
    }

    fn check(&self, given: &str) -> Result<(), String> {
        let unresolved = || format!("{given} could not be resolved, so this read was refused.");
        let Some(worktree) = &self.worktree else {
            return Err(unresolved());
        };
        if given.starts_with('~') {
            return Err(unresolved());
        }
        let real = resolve(&worktree.join(given)).ok_or_else(unresolved)?;
        if self.inside(&real) {
            Ok(())
        } else {
            Err(format!(
                "{given} is outside this seat's workspace and its message files, so this read was refused."
            ))
        }
    }

    fn inside(&self, real: &FsPath) -> bool {
        self.roots.iter().any(|root| real.starts_with(root))
    }
}

fn resolve(path: &FsPath) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut at = path;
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
    let climbs = pattern.split(['/', '{', '}', ',']).any(|part| part == "..");
    if pattern.starts_with(['/', '~']) || climbs {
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
    if pattern.len() > MOST_PATTERN_BYTES {
        return Err(Refusal::counted(format!(
            "The {key} is longer than {MOST_PATTERN_BYTES} bytes, so this read was refused."
        )));
    }
    if pattern.matches('{').count() > MOST_BRACES {
        return Err(Refusal::counted(format!(
            "The {key} {pattern} has more than {MOST_BRACES} braces, so this read was refused."
        )));
    }
    let base = path.and_then(serde_json::Value::as_str).unwrap_or_default();
    let mut alternatives = Vec::new();
    if !expand(pattern, &mut alternatives) {
        return Err(Refusal::counted(format!(
            "The {key} {pattern} has more than {MOST_ALTERNATIVES} alternatives, so this read was refused."
        )));
    }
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
            within.check(&joined).map_err(|_| outside())?;
        }
        let parts = parts_past(&alternative, &head);
        if parts.is_empty() {
            continue;
        }
        let root = within
            .worktree
            .as_ref()
            .and_then(|worktree| resolve(&worktree.join(&joined)))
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
                        Ok(real) if self.within.inside(&real) => real,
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
        Hook::PermissionRequest | Hook::PreToolUse => return asked(payload),
        _ => return String::new(),
    };
    payload
        .get(key)
        .and_then(|text| text.as_str())
        .unwrap_or_default()
        .to_owned()
}

struct Prompted {
    conversation: String,
    transcript: Option<String>,
}

struct Said {
    text: String,
    api_error: Option<String>,
    prompted: Option<Prompted>,
    transcript: Option<String>,
}

fn transcript_of(payload: &serde_json::Value) -> Option<&str> {
    payload
        .get("transcript_path")
        .and_then(|path| path.as_str())
        .filter(|path| !path.is_empty())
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
        match Hook::from_name(text("hook_event_name")?) {
            Hook::Stop => Some(Self::Completed),
            Hook::StopFailure => Some(Self::Failed {
                error: text("error").unwrap_or("unknown").to_owned(),
                agent_at_work: hook == Hook::StopAwaitingBackground,
            }),
            _ => None,
        }
    }

    fn turn(&self) -> Option<TurnEnd> {
        match self {
            Self::Completed => Some(TurnEnd::Completed),
            Self::Failed { error, .. } if error == RATE_LIMIT => Some(TurnEnd::RateLimited),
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

/// Takes `payload` into the session's brief, with every live session's token and what it was
/// given (its gateway key and, on a factory session, `GH_TOKEN`) hidden in what it keeps. Those
/// are held in memory, so a hook never reads the secret store.
fn note(inner: &Inner, live: &Live, payload: &serde_json::Value) {
    let memory = inner.live_secrets();
    let secrets: Vec<&str> = memory.iter().map(String::as_str).collect();
    lock(&live.brief).note(payload, &secrets, crate::wall::system_ms());
}

/// Applies `hook` until the store takes it, for [`KEEP_TRYING_FOR`]. A factory session's hook is
/// prepared once; a person's prompt also records its conversation, transcript and missing folder.
async fn apply(
    inner: &Inner,
    live: &Arc<Live>,
    hook: Hook,
    said: &Said,
    at_rest: Option<bool>,
    give_up_at: Instant,
) -> StatusCode {
    if let Some(path) = &said.transcript {
        inner.keep_transcript(live.id, path);
    }
    let mut backoff = Backoff::new();
    let mut prepared = false;
    let at = super::now();
    let factory = lock(&inner.factory).marks.contains_key(&live.id);
    let captured = match &said.prompted {
        Some(prompted) if factory && live.body.lock().await.run.is_some() => Some((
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
        let tried = if let Err(error) = kept {
            Err(error)
        } else if factory {
            inner
                .hook_step(
                    live,
                    hook,
                    &said.text,
                    said.api_error.as_deref(),
                    captured,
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
                    at,
                )
                .await
        } else {
            inner.event_at(live, Event::Hook(hook), at).await
        };
        let error = match tried {
            Ok(_) => return StatusCode::NO_CONTENT,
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
        let error = match inner.login.turn_ended(&on, end, &by).await {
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

    #[test]
    fn another_stop_failure_ends_no_turn_with_or_without_an_agent_at_work() {
        for error in [
            None,
            Some("unknown"),
            Some("server_error"),
            Some("authentication_failed"),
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
        let within = Within::of(&s.worktree, &s.folder);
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
            &Within::of(&s.worktree, &s.folder),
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
        let braces = "{a}".repeat(MOST_BRACES + 1);
        for pattern in [&nested, &repeated, &open, &long, &braces] {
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
            assert!(
                decided(&s, &call(tool, json!({"file_path": "src/main.rs"}))).is_err(),
                "{tool}"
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
                std::time::Instant::now() + Duration::from_secs(30),
            ),
            Ok(())
        );
    }
}
