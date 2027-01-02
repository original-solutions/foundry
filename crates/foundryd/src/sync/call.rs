//! A call to another machine's API, carried over a link of its own.
//!
//! Machine A carries a call for a workspace or terminal machine B owns with [`Peers::call`]. It
//! opens a link to B as a relay does ([`Inner::open_link`]), so the link proves both machines'
//! keys as every peer link does, and opens it with a [`PeerMessage::Call`] in place of a hello.
//! B's [`Peers::accept`] hands that link to [`serve`], which makes the call to B's own API on
//! loopback, marked [`CARRIED`] so that API runs it only for B and never carries it on, and
//! sends back one answer: the status and body B's API gave, and the newest version of B's own
//! records once it had. B beats every [`TICK`] while the call runs, and A takes a link silent
//! for [`OFFLINE_AFTER`] as down.
//!
//! A gives the answer back once it holds B's records up to that version, or [`OFFLINE_AFTER`]
//! has passed, so a call that follows on from this one, such as starting a session in the
//! workspace it made, finds what it made already here.
//!
//! A call goes only to a machine in the machine list, heard from within [`OFFLINE_AFTER`], with
//! an open record link that speaks the protocol its route needs ([`needs`]). For a host's token
//! the machine's own record must also
//! report that host's token flag, which a build that refuses the name never writes.
//! Any other is refused before a link opens, so the refusal
//! changes nothing anywhere and an older machine is never sent one. No end ever logs a body.
//!
//! A route whose answer must leave before this daemon stops, a machine's install, asks for the
//! stop with [`STOP_AFTER`] on its answer to a carried call. B then fires the [`Stop`] its
//! peers were given ([`Peers::stop_after_calls`]) once that answer is on the link and A has
//! closed it, or the link is gone ([`answer`]). That answer names no version of B's records,
//! since B stops before it could send them, so A waits for none. The route fires the same stop
//! by itself [`STOP_WITHIN`] after it asked, so an answer the link cannot take still stops B,
//! and a [`Stop`] acts only once.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::HostKind;
use foundry_proto::hex::{self, Hex};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::{
    ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, CLI_UPDATE_SINCE, COUNCIL_ASK_SINCE,
    COUNCIL_SETTLE_SINCE, Call, DIRECTOR_ACTS_SINCE, DIRECTOR_CALLS_SINCE, DIRECTOR_COMMENTS_SINCE,
    DIRECTOR_MESSAGE_SINCE, DIRECTOR_SAVE_SINCE, DIRECTOR_SIGHT_SINCE, DIRECTOR_SINCE,
    DIRECTOR_THREAD_SINCE, FACTORY_CONFIG_SINCE, FACTORY_RESUME_SINCE, FORGET_SINCE, GROK_SINCE,
    ISSUE_SEARCH_SINCE, MIN_PROTOCOL, PROTOCOL, PULL_READ_SINCE, PeerMessage, QUEUE_NOTE_SINCE,
    QUEUE_RECORD_SINCE, RELEASE_MANAGER_SINCE, RESUME_COMMENTS_SINCE, RULING_COUNCIL_SINCE,
    RUN_ANSWER_SINCE, SETTLE_SINCE, STORAGE_SINCE,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{Instant, timeout};

use crate::secrets::{has_service_prefix, host_token};

use super::link::listed;
use super::relay::{beat, last_word};
use super::{Conn, Inner, OFFLINE_AFTER, Peers, Unopened, lock, on_store};

#[cfg(doc)]
use super::TICK;

pub const UNANSWERED: &str = "unanswered";

/// The header that marks a request to this machine's API as a call another machine carried
/// here: the API runs it only for this machine and never carries it on.
pub const CARRIED: &str = "x-foundry-carried";

/// How long the owner's API may take to answer a carried call: longer than any git step a
/// create runs, which the workspaces bound at ten minutes.
pub(crate) const CALL_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How often a caller checks whether the records a call wrote have arrived.
const SYNCED_EVERY: Duration = Duration::from_millis(50);

/// The header on a route's answer that asks for this daemon to stop once that answer has left:
/// [`serve`] fires the machine's [`Stop`] after it sent it on the link.
pub const STOP_AFTER: &str = "x-foundry-stop-after";

/// How long after a route asked for a stop the daemon stops anyway, when its answer could not
/// be sent.
pub const STOP_WITHIN: Duration = Duration::from_secs(5);

/// The hosts whose token a call to `path` with `body` may carry: the host a store of a secret
/// is named for ([`host_token`]), none for any other secret, and every host for a secret's body
/// that does not read as `{name}`, which fails closed.
fn tokens_in(path: &str, body: &[u8]) -> Vec<HostKind> {
    let parts: Vec<&str> = path.split('/').collect();
    if !matches!(parts.as_slice(), ["", "api", "machines", _, "secrets"]) {
        return Vec::new();
    }
    named(body).map_or_else(
        || HostKind::ALL.to_vec(),
        |name| host_token(&name).into_iter().collect(),
    )
}

/// The one field read of a store's body; the value is never parsed out.
fn named(body: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    serde_json::from_slice::<Named>(body)
        .ok()
        .map(|named| named.name)
}

fn names_a_service_token(path: &str, body: &[u8]) -> bool {
    let store = match path.split('/').collect::<Vec<_>>().as_slice() {
        ["", "api", "machines", _, "secrets"] => true,
        ["", "api", "machines", _, "secrets", "clear"] => false,
        _ => return false,
    };
    named(body).map_or(store, |name| has_service_prefix(&name))
}

/// The protocol a link must speak for a call to `path` with `body`. A secret that may be a host's
/// token ([`tokens_in`]) needs that host's protocol ([`HostKind::since`]).
/// A secret's body that does not read as `{name}` fails closed: it needs the
/// highest protocol any host's token needs. A machine at that protocol may still be a build that
/// refuses the name, so [`Peers::call`] also asks its own record whether it holds the token's flag.
fn needs(path: &str, body: &[u8]) -> u16 {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["", "api", "machines", _, "cli-update"] => CLI_UPDATE_SINCE,
        ["", "api", "machines", _, "secrets"] => tokens_in(path, body)
            .into_iter()
            .map(HostKind::since)
            .fold(MIN_PROTOCOL, u16::max),
        ["", "api", "machines", _, "storage" | "cleanups"] => STORAGE_SINCE,
        ["", "api", "machines", _, "accounts", "sign-in"]
        | ["", "api", "machines", _, "accounts", "sign-in", _]
        | ["", "api", "machines", _, "accounts", "sign-in", _, "cancel"]
        | ["", "api", "machines", _, "secrets", "clear"] => ACCOUNTS_SINCE,
        ["", "api", "machines", _, "accounts", "key"] => AGENT_PROVIDERS_SINCE,
        ["", "api", "machines", _, "accounts", _, "remove"] => GROK_SINCE,
        ["", "api", "projects", _, "factory-config"]
        | ["", "api", "projects", _, "factory-config", "read"] => FACTORY_CONFIG_SINCE,
        ["", "api", "projects", _, "issues", _, "state-label"] => DIRECTOR_ACTS_SINCE,
        [
            "",
            "api",
            "projects",
            _,
            "issues",
            _,
            "director-comment" | "director-close",
        ] => DIRECTOR_COMMENTS_SINCE,
        ["", "api", "sessions", _, "unsettle"] => SETTLE_SINCE,
        ["", "api", "sessions", _, "forget"] => FORGET_SINCE,
        ["", "api", "sessions", _, "factory", "resume"] if names_a_comment(body) => {
            RESUME_COMMENTS_SINCE
        }
        ["", "api", "sessions", _, "factory", "resumed"] => RESUME_COMMENTS_SINCE,
        ["", "api", "sessions", _, "factory", "resume"]
        | ["", "api", "factory", "runs", _, "resume"] => FACTORY_RESUME_SINCE,
        ["", "api", "issues", "search"] => ISSUE_SEARCH_SINCE,
        ["", "api", "workspaces", _, "factory", "director"]
        | ["", "api", "workspaces", _, "factory", "director", "state"] => DIRECTOR_SINCE,
        ["", "api", "workspaces", _, "factory", "release-manager"]
        | [
            "",
            "api",
            "workspaces",
            _,
            "factory",
            "release-manager",
            "state",
        ]
        | [
            "",
            "api",
            "workspaces",
            _,
            "factory",
            "release-manager",
            "stop",
        ] => RELEASE_MANAGER_SINCE,
        ["", "api", "machines", _, "director", "work"] => DIRECTOR_THREAD_SINCE,
        ["", "api", "factory", "runs", _, "settle"] => COUNCIL_SETTLE_SINCE,
        ["", "api", "factory", "runs", _, "pull"] => PULL_READ_SINCE,
        ["", "api", "factory", "runs", _, "queue"]
        | ["", "api", "projects", _, "merge-queue", "try-again"] => QUEUE_RECORD_SINCE,
        ["", "api", "projects", _, "merge-queue", "note"] => QUEUE_NOTE_SINCE,
        ["", "api", "factory", "runs", _, "answer"] if is_the_directors(body) => {
            DIRECTOR_ACTS_SINCE
        }
        ["", "api", "factory", "runs", _, "decision" | "answer"] => RUN_ANSWER_SINCE,
        ["", "api", "machines", _, "director-thread", "last-messages"] => DIRECTOR_SIGHT_SINCE,
        ["", "api", "machines", _, "director-thread", "message"] => DIRECTOR_MESSAGE_SINCE,
        ["", "api", "machines", _, "director-thread", "question", _] if names_a_commit(body) => {
            RULING_COUNCIL_SINCE
        }
        ["", "api", "machines", _, "director-thread", "question", _] => COUNCIL_ASK_SINCE,
        ["", "api", "machines", _, "director-thread", _] => DIRECTOR_CALLS_SINCE,
        [
            "",
            "api",
            "director",
            "summaries",
            _,
            _,
            "learnings",
            _,
            "save",
        ] => DIRECTOR_SAVE_SINCE,
        _ => MIN_PROTOCOL,
    }
}

fn is_the_directors(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .is_ok_and(|body| body.get("director") == Some(&serde_json::Value::Bool(true)))
}

fn names_a_commit(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .is_ok_and(|body| body.get("commit").is_some_and(|commit| !commit.is_null()))
}

fn names_a_comment(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|body| {
        body.get("comment")
            .is_some_and(|comment| !comment.is_null())
    })
}

/// Stops this daemon once, however many ask: the route that asked, after its answer left or
/// [`STOP_WITHIN`] later, and a carried call's link after the answer it sent.
#[derive(Clone)]
pub struct Stop(Arc<Stopping>);

struct Stopping {
    fired: AtomicBool,
    action: Box<dyn Fn() + Send + Sync>,
}

impl Stop {
    /// A stop that runs `action` the first time it fires, and never again.
    pub fn new(action: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(Stopping {
            fired: AtomicBool::new(false),
            action: Box::new(action),
        }))
    }

    /// Raises SIGTERM on this process, as the updater stopped the daemon before #272: the
    /// daemon stops as it does for the service's own SIGTERM, and the service starts it again.
    pub fn sigterm() -> Self {
        Self::new(|| {
            tracing::info!("update: stopping, so the service starts the installed version");
            if let Err(error) = nix::sys::signal::raise(nix::sys::signal::Signal::SIGTERM) {
                tracing::error!("update: cannot raise SIGTERM: {error}");
            }
        })
    }

    /// Stops, unless it already did.
    pub fn fire(&self) {
        if !self.0.fired.swap(true, Ordering::SeqCst) {
            (self.0.action)();
        }
    }

    /// Whether it has stopped.
    pub fn fired(&self) -> bool {
        self.0.fired.load(Ordering::SeqCst)
    }

    /// Stops `limit` from now, unless it stopped before. Call it inside the runtime.
    pub fn fire_within(&self, limit: Duration) {
        let stop = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            stop.fire();
        });
    }
}

/// One message on a call link past the call that opened it, owner to caller. Its `Debug` leaves
/// out the answer's body, which may come from a route that took a secret.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    /// The owner's API's answer: its status, its body's bytes as hex, and the newest version of
    /// the owner's own records once it answered, or 0 when the owner stops after this answer.
    Answer {
        status: u16,
        body: String,
        version: u64,
    },
    /// Every [`TICK`] while the call runs: the relay's beat, written the same way.
    Beat,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Answer {
                status, version, ..
            } => f
                .debug_struct("Answer")
                .field("status", status)
                .field("version", version)
                .finish_non_exhaustive(),
            Self::Beat => f.write_str("Beat"),
        }
    }
}

/// What the owner's API answered.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub body: Bytes,
}

/// Why a call was not answered by its owner.
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// The owner is not in the machine list. Nothing was sent.
    #[error("machine {0} is not in the machine list")]
    NotListed(MachineId),
    /// The owner, named here, has not been heard from within [`OFFLINE_AFTER`]. Nothing was
    /// sent.
    #[error("{0} is offline")]
    Offline(String),
    /// The owner, named here, speaks a protocol older than the call needs. Nothing was sent.
    #[error("{0} runs an older Foundry, which cannot take this call")]
    Older(String),
    /// The link to the owner, named here, could not be opened. Nothing was sent.
    #[error("the link to {0} is down")]
    Down(String),
    /// The link to the owner, named here, went down after the call was sent: it may have run
    /// there, and what it changed shows once the link is back.
    #[error("the link to {0} went down before it answered; the call may have run there")]
    Lost(String),
    #[error("{0} sent an answer that cannot be read; the call may have run there")]
    Unread(String),
    /// The owner refused the link, or this machine cannot make the call; the reason says why.
    #[error("{0}")]
    Refused(String),
}

/// The newest protocol among one machine's open record links.
fn newest(open: &BTreeMap<u64, super::Link>) -> Option<u16> {
    open.values().map(|link| link.speak).max()
}

impl Peers {
    /// This machine's id.
    pub fn me(&self) -> MachineId {
        self.inner.me
    }

    /// Makes calls carried to this machine against its API at `api`, a loopback address. Until
    /// this is called, a carried call is answered `503`.
    pub fn serve_calls(&self, api: SocketAddr, carries: Carries) {
        *lock(&self.inner.calls) = Some((api, carries));
    }

    /// Fires `stop` after a carried call's answer that asks for one ([`STOP_AFTER`]) has left
    /// on its link. Until this is called, such an answer stops nothing here: the route that
    /// asked stops by itself [`STOP_WITHIN`] later.
    pub fn stop_after_calls(&self, stop: Stop) {
        *lock(&self.inner.stop) = Some(stop);
    }

    /// Carries a `POST` of `body` to `path`, with `content_type`, to machine `owner`'s API, and
    /// gives back its answer once this machine holds what the call wrote, as the module says. A
    /// store of a host's token goes only to a machine that speaks the host's protocol and whose
    /// held record reports the host's token flag ([`MachineHeld::token`](foundry_proto::factory::MachineHeld::token)); any other is
    /// [`CallError::Older`], with nothing dialled.
    pub async fn call(
        &self,
        owner: MachineId,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<Answer, CallError> {
        let settings = on_store(&self.inner.store, |store| store.settings())
            .await
            .map_err(|e| CallError::Refused(format!("cannot read the machine list: {e}")))?;
        let Some(peer) = settings.machine(owner).cloned() else {
            return Err(CallError::NotListed(owner));
        };
        if !self.online().contains(&owner) {
            return Err(CallError::Offline(peer.name));
        }
        match self.speaks(owner) {
            Some(speak) if speak >= needs(path, body) => {}
            Some(_) => return Err(CallError::Older(peer.name)),
            // Nothing says the machine can take a call until a record link agrees a protocol.
            None => return Err(CallError::Down(peer.name)),
        }
        // A machine at a host's protocol may be a build that still refuses the token's name: its
        // own record must say it holds the token's flag (set or not) before the token is sent.
        let tokens = tokens_in(path, body);
        let service = names_a_service_token(path, body);
        if service || !tokens.is_empty() {
            let held = on_store(&self.inner.store, move |store| store.held(owner))
                .await
                .map_err(|e| {
                    CallError::Refused(format!("cannot read the machine's record: {e}"))
                })?;
            let takes = |kind| held.as_ref().and_then(|held| held.token(kind)).is_some();
            let lists = held
                .as_ref()
                .is_some_and(|held| held.service_tokens.is_some());
            if !tokens.into_iter().all(takes) || (service && !lists) {
                return Err(CallError::Older(peer.name));
            }
        }
        let open = PeerMessage::Call {
            protocol: PROTOCOL,
            machine: self.inner.me,
            call: Call {
                path: path.to_owned(),
                content_type: content_type.map(str::to_owned),
                body: Hex::of(body),
            },
        };
        let Conn { send, mut recv } = match self.inner.open_link(&peer, &open).await {
            Ok(conn) => conn,
            Err(Unopened::Refused(reason)) => return Err(CallError::Refused(reason)),
            Err(Unopened::Down) => return Err(CallError::Down(peer.name)),
        };
        let (status, body, version) = loop {
            let Ok(Some(text)) = timeout(OFFLINE_AFTER, recv.recv()).await else {
                return Err(CallError::Lost(peer.name));
            };
            // Anything else is a beat, or a frame this build does not know.
            if let Ok(Frame::Answer {
                status,
                body,
                version,
            }) = serde_json::from_str(&text)
            {
                break (status, body, version);
            }
        };
        drop(send);
        let Some(body) = hex::decode(&body) else {
            return Err(CallError::Unread(peer.name));
        };
        self.synced(owner, version).await;
        Ok(Answer {
            status,
            body: body.into(),
        })
    }

    /// The newest protocol an open record link to `machine` speaks, or `None` with no link open.
    fn speaks(&self, machine: MachineId) -> Option<u16> {
        lock(&self.inner.links).get(&machine).and_then(newest)
    }

    /// The protocol each machine with an open record link speaks (the newest, as [`speaks`]
    /// reads it), and this machine at [`PROTOCOL`]. A machine with no link has no entry.
    ///
    /// [`speaks`]: Self::speaks
    pub fn protocols(&self) -> BTreeMap<MachineId, u16> {
        let mut protocols: BTreeMap<MachineId, u16> = lock(&self.inner.links)
            .iter()
            .filter_map(|(machine, open)| Some((*machine, newest(open)?)))
            .collect();
        protocols.insert(self.inner.me, PROTOCOL);
        protocols
    }

    /// Waits until this machine holds `owner`'s records up to `version`, at most
    /// [`OFFLINE_AFTER`].
    async fn synced(&self, owner: MachineId, version: u64) {
        let until = Instant::now() + OFFLINE_AFTER;
        loop {
            let held = on_store(&self.inner.store, move |store| store.versions())
                .await
                .ok()
                .and_then(|versions| versions.get(&owner).copied())
                .unwrap_or(0);
            if held >= version || Instant::now() >= until {
                return;
            }
            tokio::time::sleep(SYNCED_EVERY).await;
        }
    }
}

pub type Carries = fn(&str) -> bool;

/// Serves a call that `machine` carried here, then waits, at most [`OFFLINE_AFTER`], for the
/// caller to close the link, so the answer is never lost to a link torn down under it. A
/// machine that is not a peer is answered `403`, a path that is not one of the routes the API
/// carries `400`, and a call to a `Peers` serving no calls `503`. The call runs to its end even
/// when the caller goes. An answer that asks for a stop ([`STOP_AFTER`]) fires this machine's
/// [`Stop`] once it has left ([`answer`]).
pub(super) async fn serve(inner: &Inner, machine: MachineId, call: Call, conn: Conn) {
    let Conn { send, mut recv } = conn;
    let calls = *lock(&inner.calls);
    let (status, body, stop) = if machine == inner.me || !listed(inner, machine).await {
        tracing::warn!("sync: refused a call from {machine}: not a peer of this machine");
        refusal(
            403,
            format!("machine {machine} is not a peer of this machine"),
        )
    } else if let Some((_, carries)) = calls
        && !carries(&call.path)
    {
        refusal_for(
            400,
            "the other machine does not take this request".to_owned(),
            "not_carried",
        )
    } else if let Some((api, _)) = calls {
        let _beat = beat(send.clone());
        run(
            api,
            call.path,
            call.content_type,
            Bytes::from(call.body.bytes()),
        )
        .await
    } else {
        refusal_for(503, "this machine serves no calls".to_owned(), UNANSWERED)
    };
    let me = inner.me;
    // This machine stops once the caller has the answer, before it could send the records it
    // wrote since: the caller is told to wait for none.
    let version = if stop {
        0
    } else {
        on_store(&inner.store, move |store| store.versions())
            .await
            .ok()
            .and_then(|versions| versions.get(&me).copied())
            .unwrap_or(0)
    };
    let frame = Frame::Answer {
        status,
        body: hex::encode(&body),
        version,
    };
    let stop = if stop {
        let stop = lock(&inner.stop).clone();
        if stop.is_none() {
            tracing::warn!("sync: a carried call asked for a stop, and this machine has none");
        }
        stop
    } else {
        None
    };
    answer(&send, &mut recv, &frame, stop).await;
}

/// Sends `frame`, the call's answer, as its last word ([`last_word`]), then fires `stop`, when
/// the route asked for one: once the caller has closed the link, the answer in hand, or the
/// link could not take it.
async fn answer(
    send: &Sender<String>,
    recv: &mut Receiver<String>,
    frame: &Frame,
    stop: Option<Stop>,
) {
    last_word(send, recv, frame).await;
    if let Some(stop) = stop {
        stop.fire();
    }
}

/// `builder` as the client a carried call is made to this machine's API with: no proxy,
/// whatever the environment says, and no redirect, so the call never leaves this machine, and at
/// most `limit`.
pub(crate) fn loopback(
    builder: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    limit: Duration,
) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    builder
        .http_status_as_error(false)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(limit))
}

/// Makes the call to this machine's API at `api` and gives back its status, its body and whether
/// it asked for a stop after its answer ([`STOP_AFTER`]). The request runs on the blocking pool
/// and to its end, whatever happens to the link.
async fn run(
    api: SocketAddr,
    path: String,
    content_type: Option<String>,
    body: Bytes,
) -> (u16, Bytes, bool) {
    run_within(api, path, content_type, body, CALL_LIMIT).await
}

async fn run_within(
    api: SocketAddr,
    path: String,
    content_type: Option<String>,
    body: Bytes,
    limit: Duration,
) -> (u16, Bytes, bool) {
    let made = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = loopback(ureq::Agent::config_builder(), limit)
            .build()
            .into();
        let mut request = agent
            .post(format!("http://{api}{path}"))
            .header(CARRIED, "1");
        if let Some(content_type) = content_type {
            request = request.header("content-type", content_type);
        }
        let mut response = request.send(&body[..])?;
        let status = response.status().as_u16();
        let stop = response.headers().contains_key(STOP_AFTER);
        let body = response.body_mut().read_to_vec()?;
        Ok::<_, ureq::Error>((status, Bytes::from(body), stop))
    })
    .await;
    answered(made, limit)
}

fn answered(
    made: Result<Result<(u16, Bytes, bool), ureq::Error>, tokio::task::JoinError>,
    limit: Duration,
) -> (u16, Bytes, bool) {
    match made {
        Ok(Ok(answered)) => answered,
        Ok(Err(ureq::Error::Timeout(_))) => refusal_for(
            504,
            format!("this machine's API did not answer within {limit:?}"),
            UNANSWERED,
        ),
        Ok(Err(error)) => {
            tracing::warn!("sync: a carried call could not reach this machine's API: {error}");
            refusal_for(
                502,
                format!("this machine's API could not be reached: {error}"),
                UNANSWERED,
            )
        }
        Err(_) => refusal_for(
            500,
            "the carried call stopped before it answered".to_owned(),
            UNANSWERED,
        ),
    }
}

/// An answer this end gives itself: `status` with `{"error": message}`, asking for no stop.
fn refusal(status: u16, message: String) -> (u16, Bytes, bool) {
    let body = serde_json::json!({ "error": message }).to_string();
    (status, Bytes::from(body), false)
}

/// [`refusal`] that also names the kind of refusal, `{"error": message, "reason": reason}`, for a
/// caller to act on without reading the sentence.
fn refusal_for(status: u16, message: String, reason: &str) -> (u16, Bytes, bool) {
    let body = serde_json::json!({ "error": message, "reason": reason }).to_string();
    (status, Bytes::from(body), false)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::{TerminalId, WorkspaceId};
    use foundry_proto::settings::{Machine, SharedSettings};
    use futures::future::BoxFuture;
    use tokio::sync::mpsc;

    use super::*;
    use crate::store::Store;
    use crate::sync::Dialer;

    /// Opens a link for each dial and keeps its far end, where the test answers as the owner.
    struct Opens(Arc<Mutex<Vec<Conn>>>);

    impl Dialer for Opens {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            let (near, far) = Conn::pair();
            lock(&self.0).push(far);
            Box::pin(async { Ok(near) })
        }
    }

    /// Peers of machine `me` whose machine list also holds `peer`, named `peer`, with the far
    /// end of each link they dial.
    fn listing(
        me: MachineId,
        peer: MachineId,
    ) -> (tempfile::TempDir, Peers, Arc<Mutex<Vec<Conn>>>) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let settings = SharedSettings {
            seq: 1,
            machines: [(me, "me"), (peer, "peer")]
                .into_iter()
                .map(|(id, name)| Machine {
                    id,
                    name: name.into(),
                    address: "100.64.0.9".into(),
                    key: Hex::default(),
                })
                .collect(),
            ..SharedSettings::default()
        };
        assert!(store.apply_settings(settings).unwrap());
        let dialed = Arc::new(Mutex::new(Vec::new()));
        let peers = Peers::new(
            me,
            Arc::new(std::sync::Mutex::new(store)),
            Arc::new(Opens(dialed.clone())),
        );
        (dir, peers, dialed)
    }

    #[tokio::test]
    async fn protocols_gives_what_each_open_link_speaks_and_leaves_out_a_machine_with_none() {
        let (me, five, six, none) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        let (_dir, peers, _dialed) = listing(me, five);
        let (link, _unread) = mpsc::channel(4);
        let _five = peers.inner.opened(five, 5, link.clone());
        let _older = peers.inner.opened(six, 4, link.clone());
        let _newer = peers.inner.opened(six, 6, link);
        assert_eq!(
            peers.protocols(),
            [(me, PROTOCOL), (five, 5), (six, 6)].into()
        );
        assert!(!peers.protocols().contains_key(&none));
    }

    #[tokio::test]
    async fn a_storage_read_is_never_sent_on_a_link_at_the_floor_and_a_workspace_call_still_is() {
        let (me, old) = (MachineId::random(), MachineId::random());
        let (_dir, peers, dialed) = listing(me, old);
        peers.inner.heard_from(old);
        let (link, _unread) = mpsc::channel(4);
        let _open = peers.inner.opened(old, MIN_PROTOCOL, link);

        let storage = format!("/api/machines/{old}/storage");
        assert!(needs(&storage, b"") > MIN_PROTOCOL);
        match peers.call(old, &storage, None, b"").await {
            Err(CallError::Older(name)) => assert_eq!(name, "peer"),
            other => panic!("not refused as older: {other:?}"),
        }
        assert!(lock(&dialed).is_empty(), "the storage read was sent");

        let shells = format!("/api/workspaces/{}/shells", WorkspaceId::random());
        let calling = tokio::spawn({
            let (peers, shells) = (peers.clone(), shells.clone());
            async move { peers.call(old, &shells, None, b"").await }
        });
        let mut far = loop {
            if let Some(far) = lock(&dialed).pop() {
                break far;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let opened = far.recv.recv().await.unwrap();
        match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
            PeerMessage::Call { call, .. } => assert_eq!(call.path, shells),
            other => panic!("not a call: {other:?}"),
        }
        let answer = Frame::Answer {
            status: 201,
            body: hex::encode(b"{}"),
            version: 0,
        };
        far.send
            .send(serde_json::to_string(&answer).unwrap())
            .await
            .unwrap();
        let answered = calling.await.unwrap().unwrap();
        assert_eq!(answered.status, 201);
    }

    #[test]
    fn a_route_no_later_protocol_brought_needs_only_the_floor() {
        let id = uuid::Uuid::new_v4();
        for other in [
            format!("/api/machines/{id}/update"),
            format!("/api/machines/{id}/github/default"),
            format!("/api/projects/{id}/host"),
            format!("/api/projects/{id}/factory"),
            "/api/workspaces".to_owned(),
            format!("/api/workspaces/{id}/sessions"),
            format!("/api/terminals/{id}/close"),
            format!("/api/machines/{id}/remove"),
        ] {
            assert_eq!(
                needs(&other, br#"{"name":"vims"}"#),
                MIN_PROTOCOL,
                "{other}"
            );
        }
    }

    mod director_comments {
        use super::*;
        use foundry_proto::messages::DIRECTOR_COMMENTS_SINCE;

        #[tokio::test]
        async fn a_comment_or_close_call_to_a_machine_below_the_constant_names_it_and_is_never_sent()
         {
            for route in ["director-comment", "director-close"] {
                let (me, old) = (MachineId::random(), MachineId::random());
                let (_dir, peers, dialed) = listing(me, old);
                peers.inner.heard_from(old);
                let (link, _unread) = mpsc::channel(4);
                let _open = peers.inner.opened(old, DIRECTOR_COMMENTS_SINCE - 1, link);
                let path = format!("/api/projects/{}/issues/7/{route}", uuid::Uuid::new_v4());
                match peers
                    .call(old, &path, Some("application/json"), b"{}")
                    .await
                {
                    Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                    other => panic!("{route} is not refused as older: {other:?}"),
                }
                assert!(lock(&dialed).is_empty());
            }
        }
    }

    mod director_acts {
        use super::*;
        use foundry_proto::messages::DIRECTOR_ACTS_SINCE;

        #[tokio::test]
        async fn a_state_label_call_to_a_machine_below_the_constant_names_it_and_is_never_sent() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, DIRECTOR_ACTS_SINCE - 1, link);
            let path = format!(
                "/api/projects/{}/issues/7/state-label",
                uuid::Uuid::new_v4()
            );
            assert_eq!(needs(&path, b"{}"), DIRECTOR_ACTS_SINCE);
            match peers
                .call(old, &path, Some("application/json"), b"{}")
                .await
            {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty());
        }

        const ANSWER: &str = "/api/factory/runs/rawphp__softfac__8__1/answer";

        #[tokio::test]
        async fn the_directors_answer_to_a_machine_below_the_constant_names_it_and_is_never_sent() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, DIRECTOR_ACTS_SINCE - 1, link);
            let body = br#"{"answers":[],"director":true}"#;
            match peers
                .call(old, ANSWER, Some("application/json"), body)
                .await
            {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty());
        }

        #[test]
        fn a_persons_answer_needs_no_more_than_it_did() {
            use foundry_proto::messages::RUN_ANSWER_SINCE;
            for body in [
                &br#"{"answers":[]}"#[..],
                br#"{"answers":[],"director":false}"#,
                b"",
            ] {
                assert_eq!(needs(ANSWER, body), RUN_ANSWER_SINCE);
            }
        }
    }

    #[test]
    fn a_projects_factory_config_read_and_proposal_need_factory_config_since() {
        use foundry_proto::messages::FACTORY_CONFIG_SINCE;
        let id = uuid::Uuid::new_v4();
        for path in [
            format!("/api/projects/{id}/factory-config"),
            format!("/api/projects/{id}/factory-config/read"),
        ] {
            assert_eq!(needs(&path, b"{}"), FACTORY_CONFIG_SINCE, "{path}");
        }
    }

    #[tokio::test]
    async fn a_factory_config_call_to_a_coordinator_below_factory_config_since_is_older_and_never_dialled()
     {
        use foundry_proto::messages::FACTORY_CONFIG_SINCE;
        let (me, old) = (MachineId::random(), MachineId::random());
        let (_dir, peers, dialed) = listing(me, old);
        peers.inner.heard_from(old);
        let (link, _unread) = mpsc::channel(4);
        let _open = peers.inner.opened(old, FACTORY_CONFIG_SINCE - 1, link);

        let id = uuid::Uuid::new_v4();
        for (path, body) in [
            (format!("/api/projects/{id}/factory-config/read"), &b""[..]),
            (
                format!("/api/projects/{id}/factory-config"),
                &br#"{"text":"factory: {}","head":"abc"}"#[..],
            ),
        ] {
            match peers.call(old, &path, Some("application/json"), body).await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer", "{path}"),
                other => panic!("{path} not refused as older: {other:?}"),
            }
        }
        assert!(lock(&dialed).is_empty(), "a factory-config call was sent");
    }

    #[tokio::test]
    async fn a_factory_config_call_to_a_coordinator_at_factory_config_since_is_sent() {
        use foundry_proto::messages::FACTORY_CONFIG_SINCE;
        let (me, new) = (MachineId::random(), MachineId::random());
        let (_dir, peers, dialed) = listing(me, new);
        peers.inner.heard_from(new);
        let (link, _unread) = mpsc::channel(4);
        let _open = peers.inner.opened(new, FACTORY_CONFIG_SINCE, link);

        let path = format!("/api/projects/{}/factory-config/read", uuid::Uuid::new_v4());
        let calling = tokio::spawn({
            let (peers, path) = (peers.clone(), path.clone());
            async move { peers.call(new, &path, None, b"").await }
        });
        let mut far = loop {
            if let Some(far) = lock(&dialed).pop() {
                break far;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let opened = far.recv.recv().await.unwrap();
        match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
            PeerMessage::Call { call, .. } => assert_eq!(call.path, path),
            other => panic!("not a call: {other:?}"),
        }
        let answer = Frame::Answer {
            status: 200,
            body: hex::encode(b"{}"),
            version: 0,
        };
        far.send
            .send(serde_json::to_string(&answer).unwrap())
            .await
            .unwrap();
        assert_eq!(calling.await.unwrap().unwrap().status, 200);
    }

    #[test]
    fn a_director_start_or_state_needs_director_since() {
        use foundry_proto::messages::DIRECTOR_SINCE;
        let id = uuid::Uuid::new_v4();
        for path in [
            format!("/api/workspaces/{id}/factory/director"),
            format!("/api/workspaces/{id}/factory/director/state"),
        ] {
            assert_eq!(needs(&path, b"{}"), DIRECTOR_SINCE, "{path}");
        }
        for other in [
            format!("/api/workspaces/{id}/factory/arbiter"),
            format!("/api/workspaces/{id}/factory/arbiter/state"),
        ] {
            assert_eq!(needs(&other, b"{}"), MIN_PROTOCOL, "{other}");
        }
    }

    #[test]
    fn each_release_manager_call_needs_release_manager_since() {
        use foundry_proto::messages::RELEASE_MANAGER_SINCE;
        let id = uuid::Uuid::new_v4();
        for path in [
            format!("/api/workspaces/{id}/factory/release-manager"),
            format!("/api/workspaces/{id}/factory/release-manager/state"),
            format!("/api/workspaces/{id}/factory/release-manager/stop"),
        ] {
            assert_eq!(needs(&path, b"{}"), RELEASE_MANAGER_SINCE, "{path}");
        }
        let other = format!("/api/workspaces/{id}/factory/council/stop");
        assert_ne!(needs(&other, b"{}"), RELEASE_MANAGER_SINCE);
    }

    mod director_thread {
        use foundry_proto::messages::{DIRECTOR_CALLS_SINCE, DIRECTOR_THREAD_SINCE};

        use super::*;

        #[test]
        fn each_call_about_a_session_with_no_project_needs_the_constant() {
            let machine = uuid::Uuid::new_v4();
            for call in ["start", "send", "read", "end"] {
                let path = format!("/api/machines/{machine}/director-thread/{call}");
                assert_eq!(needs(&path, b"{}"), DIRECTOR_CALLS_SINCE, "{path}");
            }
            let other = format!("/api/machines/{machine}/usage");
            assert_eq!(needs(&other, b"{}"), MIN_PROTOCOL);
        }

        #[test]
        fn the_last_messages_of_sessions_need_the_directors_sight() {
            let machine = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{machine}/director-thread/last-messages");
            assert_eq!(
                needs(&path, b"{}"),
                foundry_proto::messages::DIRECTOR_SIGHT_SINCE
            );
        }

        #[test]
        fn a_message_to_a_session_needs_its_own_constant() {
            let machine = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{machine}/director-thread/message");
            assert_eq!(
                needs(&path, b"{}"),
                foundry_proto::messages::DIRECTOR_MESSAGE_SINCE
            );
        }

        #[test]
        fn a_question_to_the_council_needs_its_own_constant() {
            let machine = uuid::Uuid::new_v4();
            for call in ["start", "read", "stop"] {
                let path = format!("/api/machines/{machine}/director-thread/question/{call}");
                assert_eq!(
                    needs(&path, b"{}"),
                    foundry_proto::messages::COUNCIL_ASK_SINCE
                );
            }
        }

        #[test]
        fn a_question_at_a_commit_needs_the_constant_of_a_rulings_question() {
            let machine = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{machine}/director-thread/question/start");
            assert_eq!(
                needs(&path, br#"{"commit":"abc"}"#),
                foundry_proto::messages::RULING_COUNCIL_SINCE
            );
            assert_eq!(
                needs(&path, br#"{"commit":null}"#),
                foundry_proto::messages::COUNCIL_ASK_SINCE
            );
        }

        #[tokio::test]
        async fn a_message_s_answer_that_cannot_be_read_is_not_a_lost_one() {
            let (me, owner) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, owner);
            peers.inner.heard_from(owner);
            let (link, _unread) = mpsc::channel(4);
            let since = foundry_proto::messages::DIRECTOR_MESSAGE_SINCE;
            let _open = peers.inner.opened(owner, since, link);
            let path = format!(
                "/api/machines/{}/director-thread/message",
                uuid::Uuid::new_v4()
            );
            let calling = tokio::spawn({
                let peers = peers.clone();
                async move { peers.call(owner, &path, None, b"{}").await }
            });
            let mut far = loop {
                if let Some(far) = lock(&dialed).pop() {
                    break far;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            far.recv.recv().await.unwrap();
            let answer = Frame::Answer {
                status: 200,
                body: "not hex".into(),
                version: 0,
            };
            far.send
                .send(serde_json::to_string(&answer).unwrap())
                .await
                .unwrap();

            match calling.await.unwrap() {
                Err(CallError::Unread(name)) => assert_eq!(name, "peer"),
                other => panic!("not an answer that cannot be read: {other:?}"),
            }
        }

        #[test]
        fn an_entrys_work_needs_director_thread_since() {
            let id = uuid::Uuid::new_v4();
            let work = format!("/api/machines/{id}/director/work");
            assert_eq!(needs(&work, b"{}"), DIRECTOR_THREAD_SINCE);
            let usage = format!("/api/machines/{id}/usage");
            assert_eq!(needs(&usage, b"{}"), MIN_PROTOCOL);
        }
    }

    mod settle_from_foundry {
        use foundry_proto::messages::COUNCIL_SETTLE_SINCE;

        use super::*;

        #[test]
        fn only_the_settle_of_a_runs_findings_needs_the_constant() {
            let run = "/api/factory/runs/rawphp__softfac__8__1";
            assert_eq!(needs(&format!("{run}/settle"), b"{}"), COUNCIL_SETTLE_SINCE);
            for other in ["stop", "merge", "findings"] {
                assert_eq!(needs(&format!("{run}/{other}"), b"{}"), MIN_PROTOCOL);
            }
        }
    }

    mod run_answers {
        use foundry_proto::messages::RUN_ANSWER_SINCE;

        use super::*;

        #[test]
        fn a_runs_question_and_its_answer_need_the_constant() {
            let run = "/api/factory/runs/rawphp__softfac__8__1";
            for part in ["decision", "answer"] {
                assert_eq!(needs(&format!("{run}/{part}"), b"{}"), RUN_ANSWER_SINCE);
            }
            assert_eq!(needs(&format!("{run}/stop"), b"{}"), MIN_PROTOCOL);
        }
    }

    mod queue_note {
        use foundry_proto::messages::QUEUE_NOTE_SINCE;

        use super::*;

        const NOTE: &str = "/api/projects/0b8f5a0e-5b0c-4f3e-9d43-0d0f7a6f2c11/merge-queue/note";

        #[tokio::test]
        async fn a_note_to_a_peer_below_the_constant_is_older_and_never_dialled() {
            assert_eq!(needs(NOTE, b"{}"), QUEUE_NOTE_SINCE);
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, QUEUE_NOTE_SINCE - 1, link);
            match peers.call(old, NOTE, Some("application/json"), b"{}").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty());
        }
    }

    mod merge_queue_calls {
        use foundry_proto::messages::QUEUE_RECORD_SINCE;

        use super::*;

        const QUEUE: &str = "/api/factory/runs/rawphp__softfac__8__1/queue";
        const AGAIN: &str =
            "/api/projects/0b8f5a0e-5b0c-4f3e-9d43-0d0f7a6f2c11/merge-queue/try-again";

        #[test]
        fn only_the_merge_queues_buttons_need_the_constant() {
            for path in [QUEUE, AGAIN] {
                assert_eq!(needs(path, b"{}"), QUEUE_RECORD_SINCE, "{path}");
            }
            for path in [
                QUEUE.replace("queue", "merge"),
                AGAIN.replace("try-again", "other"),
            ] {
                assert_eq!(needs(&path, b"{}"), MIN_PROTOCOL, "{path}");
            }
        }

        #[tokio::test]
        async fn a_press_to_a_peer_below_the_constant_is_older_and_never_dialled() {
            for path in [QUEUE, AGAIN] {
                let (me, old) = (MachineId::random(), MachineId::random());
                let (_dir, peers, dialed) = listing(me, old);
                peers.inner.heard_from(old);
                let (link, _unread) = mpsc::channel(4);
                let _open = peers.inner.opened(old, QUEUE_RECORD_SINCE - 1, link);
                match peers.call(old, path, None, b"{}").await {
                    Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                    other => panic!("not refused as older: {other:?}"),
                }
                assert!(lock(&dialed).is_empty(), "{path} was sent");
            }
        }
    }

    mod pull_read {
        use foundry_proto::messages::PULL_READ_SINCE;

        use super::*;

        const PATH: &str = "/api/factory/runs/rawphp__softfac__8__1/pull";

        #[test]
        fn only_the_read_of_a_ready_runs_pull_request_needs_the_constant() {
            assert_eq!(needs(PATH, b""), PULL_READ_SINCE);
            assert_eq!(needs(&PATH.replace("pull", "merge"), b""), MIN_PROTOCOL);
        }

        #[tokio::test]
        async fn a_read_to_a_peer_below_the_constant_is_older_and_never_dialled() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, PULL_READ_SINCE - 1, link);
            match peers.call(old, PATH, None, b"").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "a read was sent");
        }
    }

    #[test]
    fn a_factory_resume_needs_factory_resume_since() {
        use foundry_proto::messages::FACTORY_RESUME_SINCE;
        let id = uuid::Uuid::new_v4();
        assert_eq!(
            needs(&format!("/api/sessions/{id}/factory/resume"), b"{}"),
            FACTORY_RESUME_SINCE
        );
        for other in [
            format!("/api/sessions/{id}/factory/turn"),
            format!("/api/sessions/{id}/factory/message"),
        ] {
            assert_eq!(needs(&other, b"{}"), MIN_PROTOCOL, "{other}");
        }
    }

    #[tokio::test]
    async fn a_factory_resume_call_to_a_peer_below_factory_resume_since_is_older_and_never_dialled()
    {
        use foundry_proto::messages::FACTORY_RESUME_SINCE;
        let (me, old) = (MachineId::random(), MachineId::random());
        let (_dir, peers, dialed) = listing(me, old);
        peers.inner.heard_from(old);
        let (link, _unread) = mpsc::channel(4);
        let _open = peers.inner.opened(old, FACTORY_RESUME_SINCE - 1, link);

        let path = format!("/api/sessions/{}/factory/resume", uuid::Uuid::new_v4());
        match peers
            .call(old, &path, Some("application/json"), b"{}")
            .await
        {
            Err(CallError::Older(name)) => assert_eq!(name, "peer"),
            other => panic!("not refused as older: {other:?}"),
        }
        assert!(lock(&dialed).is_empty(), "a resume call was sent");
    }

    mod resume_by_comment {
        use foundry_proto::messages::{FACTORY_RESUME_SINCE, RESUME_COMMENTS_SINCE};

        use super::*;

        fn path() -> String {
            format!("/api/sessions/{}/factory/resume", uuid::Uuid::new_v4())
        }

        #[test]
        fn only_a_resume_that_names_a_comment_needs_resume_comments_since() {
            for (body, since) in [
                (&br#"{"comment":31}"#[..], RESUME_COMMENTS_SINCE),
                (&br#"{"comment":null}"#[..], FACTORY_RESUME_SINCE),
                (
                    &br#"{"run":"rawphp__softfac__8__2"}"#[..],
                    FACTORY_RESUME_SINCE,
                ),
                (&b"not json"[..], FACTORY_RESUME_SINCE),
            ] {
                assert_eq!(
                    needs(&path(), body),
                    since,
                    "{}",
                    String::from_utf8_lossy(body)
                );
            }
        }

        #[test]
        fn asking_whether_a_resume_started_needs_resume_comments_since() {
            assert_eq!(
                needs(
                    &format!("{}d", path()),
                    br#"{"run":"rawphp__softfac__8__2"}"#
                ),
                RESUME_COMMENTS_SINCE
            );
        }

        #[tokio::test]
        async fn a_peer_below_resume_comments_since_is_older_and_never_dialled() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, RESUME_COMMENTS_SINCE - 1, link);
            let body = br#"{"comment":31}"#;
            match peers
                .call(old, &path(), Some("application/json"), body)
                .await
            {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "a resume call was sent");
        }
    }

    mod resume_route {
        use super::*;

        #[test]
        fn a_factory_run_resume_needs_factory_resume_since() {
            use foundry_proto::messages::FACTORY_RESUME_SINCE;
            assert_eq!(
                needs("/api/factory/runs/rawphp__softfac__8__1/resume", b"{}"),
                FACTORY_RESUME_SINCE
            );
            assert_eq!(
                needs("/api/factory/runs/rawphp__softfac__8__1/stop", b"{}"),
                MIN_PROTOCOL
            );
        }

        #[tokio::test]
        async fn an_older_peer_is_not_sent_the_resume() {
            use foundry_proto::messages::FACTORY_RESUME_SINCE;
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, FACTORY_RESUME_SINCE - 1, link);
            let path = "/api/factory/runs/rawphp__softfac__8__1/resume";
            match peers.call(old, path, Some("application/json"), b"{}").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "a resume call was sent");
        }
    }

    #[test]
    fn no_skill_route_needs_more_than_the_minimum_protocol() {
        let id = uuid::Uuid::new_v4();
        for other in [
            "/api/skills/bundle".to_owned(),
            "/api/skills".to_owned(),
            format!("/api/skills/{id}/remove"),
        ] {
            assert_eq!(needs(&other, b"{}"), MIN_PROTOCOL, "{other}");
        }
    }

    #[test]
    fn a_secret_needs_only_the_floor_whether_or_not_it_is_a_hosts_token() {
        let path = format!("/api/machines/{}/secrets", uuid::Uuid::new_v4());
        for body in [
            br#"{"name":"vims","value":"tok"}"#.as_slice(),
            br#"{"value":"tok","name":"vims"}"#,
            br#"{"name":"gateway","value":"tok"}"#,
            br#"{"name":"gateway-management","value":"tok"}"#,
            br#"{"name":"github:octocat","value":"tok"}"#,
            br#"{"name":"Vims","value":"tok"}"#,
            br#"{"name":7}"#,
            br#"{"value":"tok"}"#,
            br#"{"name":"gateway","name":"vims","value":"tok"}"#,
            b"not json",
            b"",
        ] {
            assert_eq!(
                needs(&path, body),
                MIN_PROTOCOL,
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    /// Records `held` as the one `owner` wrote, in `peers`' store.
    fn holds(peers: &Peers, owner: MachineId, held: Option<foundry_proto::factory::MachineHeld>) {
        use foundry_proto::factory::{FactoryBody, FactoryRecord};
        let Some(held) = held else { return };
        let record = FactoryRecord {
            owner,
            version: 1,
            body: FactoryBody::Held(held),
        };
        lock(&peers.inner.store)
            .apply_factory(&record, owner)
            .unwrap();
    }

    #[tokio::test]
    async fn a_store_of_the_vims_token_for_a_peer_at_the_floor_that_does_not_hold_the_flag_is_refused_and_never_dialled()
     {
        use foundry_proto::factory::MachineHeld;
        for held in [
            None,
            Some(MachineHeld {
                vims: None,
                ..MachineHeld::default()
            }),
        ] {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            holds(&peers, old, held.clone());
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, MIN_PROTOCOL, link);
            let path = format!("/api/machines/{old}/secrets");
            for body in [
                br#"{"name":"vims","value":"vims-tok-1"}"#.as_slice(),
                br#"{"value":"vims-tok-1","name":"vims"}"#,
                br#"{"name":7,"value":"vims-tok-1"}"#,
                br#"{"value":"vims-tok-1"}"#,
                br#"{"name":"gateway","name":"vims","value":"vims-tok-1"}"#,
                b"not json",
                b"",
            ] {
                let shown = String::from_utf8_lossy(body);
                let sent = tokio::time::timeout(
                    Duration::from_millis(200),
                    peers.call(old, &path, Some("application/json"), body),
                )
                .await;
                match sent {
                    Ok(Err(CallError::Older(name))) => {
                        assert_eq!(name, "peer", "{held:?}: {shown}");
                    }
                    other => panic!("{held:?}: {shown}: not refused as older: {other:?}"),
                }
                assert!(
                    lock(&dialed).is_empty(),
                    "{held:?}: {shown}: the store was sent"
                );
            }
            // A secret that is no host's token needs no such flag.
            let other = br#"{"name":"gateway","value":"gw-tok-1"}"#;
            let sent = tokio::time::timeout(
                Duration::from_millis(200),
                peers.call(old, &path, Some("application/json"), other),
            )
            .await;
            assert!(sent.is_err(), "{held:?}: still waiting on the answer");
            assert_eq!(lock(&dialed).len(), 1, "{held:?}: not carried");
        }
    }

    #[tokio::test]
    async fn a_store_of_the_vims_token_for_a_peer_at_the_floor_that_holds_the_flag_is_carried() {
        use foundry_proto::factory::MachineHeld;
        let (me, new) = (MachineId::random(), MachineId::random());
        let (_dir, peers, dialed) = listing(me, new);
        holds(
            &peers,
            new,
            Some(MachineHeld {
                vims: Some(false),
                ..MachineHeld::default()
            }),
        );
        peers.inner.heard_from(new);
        let (link, _unread) = mpsc::channel(4);
        let _open = peers.inner.opened(new, MIN_PROTOCOL, link);
        let path = format!("/api/machines/{new}/secrets");
        let body = br#"{"name":"vims","value":"vims-tok-1"}"#;
        let sent = tokio::time::timeout(
            Duration::from_millis(200),
            peers.call(new, &path, Some("application/json"), body),
        )
        .await;
        assert!(sent.is_err(), "refused: {sent:?}");
        assert_eq!(lock(&dialed).len(), 1, "the store was not sent");
    }

    #[test]
    fn a_frames_debug_leaves_out_its_body() {
        let frame = Frame::Answer {
            status: 200,
            body: "736563726574".to_owned(),
            version: 4,
        };
        let shown = format!("{frame:?}");
        assert!(!shown.contains("736563726574"), "{shown}");
        assert!(shown.contains("200") && shown.contains("Answer"), "{shown}");
        assert_eq!(format!("{:?}", Frame::Beat), "Beat");
    }

    /// A stop that counts how many times it acted.
    fn counted() -> (Stop, Arc<AtomicUsize>) {
        let stops = Arc::new(AtomicUsize::new(0));
        let counting = stops.clone();
        let stop = Stop::new(move || {
            counting.fetch_add(1, Ordering::SeqCst);
        });
        (stop, stops)
    }

    fn accepted() -> Frame {
        Frame::Answer {
            status: 202,
            body: String::new(),
            version: 3,
        }
    }

    #[tokio::test]
    async fn the_stop_a_carried_answer_asked_for_fires_only_once_the_answer_is_on_the_link() {
        let (stop, stops) = counted();
        let (owner, mut caller) = Conn::pair();
        let answering = tokio::spawn(async move {
            let Conn { send, mut recv } = owner;
            answer(&send, &mut recv, &accepted(), Some(stop)).await;
        });

        let text = caller.recv.recv().await.unwrap();
        assert!(
            matches!(
                serde_json::from_str(&text),
                Ok(Frame::Answer { status: 202, .. })
            ),
            "{text}"
        );
        assert_eq!(stops.load(Ordering::SeqCst), 0, "stopped before the answer");
        drop(caller);
        answering.await.unwrap();
        assert_eq!(stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_answer_that_asked_for_no_stop_stops_nothing() {
        let (stop, stops) = counted();
        let (owner, caller) = Conn::pair();
        drop(caller);
        let Conn { send, mut recv } = owner;
        answer(&send, &mut recv, &accepted(), None).await;
        drop(stop);
        assert_eq!(stops.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_the_link_cannot_take_still_stops_within_the_limit_and_once() {
        let (stop, stops) = counted();
        // As the route does once the install is made.
        stop.fire_within(STOP_WITHIN);
        // A link whose buffer is full and never read: the answer cannot be sent.
        let (send, _unread) = mpsc::channel(1);
        send.send("full".to_owned()).await.unwrap();
        let (_open, mut recv) = mpsc::channel(1);
        let started = Instant::now();
        let answering = tokio::spawn(async move {
            answer(&send, &mut recv, &accepted(), Some(stop)).await;
        });

        tokio::time::sleep_until(started + STOP_WITHIN + Duration::from_millis(1)).await;
        assert_eq!(
            stops.load(Ordering::SeqCst),
            1,
            "not stopped within the limit"
        );
        answering.await.unwrap();
        assert_eq!(stops.load(Ordering::SeqCst), 1, "stopped twice");
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_already_gone_stops_at_once_and_the_fallback_does_not_stop_again() {
        let (stop, stops) = counted();
        stop.fire_within(STOP_WITHIN);
        let (owner, caller) = Conn::pair();
        drop(caller);
        let Conn { send, mut recv } = owner;
        let started = Instant::now();

        answer(&send, &mut recv, &accepted(), Some(stop.clone())).await;

        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < STOP_WITHIN, "{:?}", started.elapsed());
        tokio::time::sleep(STOP_WITHIN * 2).await;
        assert_eq!(stops.load(Ordering::SeqCst), 1, "stopped twice");
        assert!(stop.fired());
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_asked_for_by_nobody_fires_by_itself_within_its_limit() {
        let (stop, stops) = counted();
        stop.fire_within(STOP_WITHIN);
        tokio::time::sleep(STOP_WITHIN - Duration::from_millis(1)).await;
        assert_eq!(stops.load(Ordering::SeqCst), 0, "fired early");
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        stop.fire();
        assert_eq!(stops.load(Ordering::SeqCst), 1, "fired twice");
    }

    #[tokio::test]
    async fn the_owners_api_asks_for_a_stop_only_with_its_header() {
        let app = axum::Router::new()
            .route(
                "/stops",
                axum::routing::post(|| async {
                    (axum::http::StatusCode::ACCEPTED, [(STOP_AFTER, "1")])
                }),
            )
            .route(
                "/goes-on",
                axum::routing::post(|| async { axum::http::StatusCode::ACCEPTED }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let stops = run(api, "/stops".into(), None, Bytes::new()).await;
        let goes_on = run(api, "/goes-on".into(), None, Bytes::new()).await;

        server.abort();
        assert_eq!((stops.0, stops.1.is_empty(), stops.2), (202, true, true));
        assert_eq!((goes_on.0, goes_on.2), (202, false));
    }

    /// An owner's API: the install answers `202` and asks for a stop, a create `201` and a
    /// terminal's close `409`, neither asking.
    async fn owners_api() -> (SocketAddr, tokio::task::JoinHandle<()>) {
        use axum::http::StatusCode;
        use axum::routing::post;
        let app = axum::Router::new()
            .route(
                "/api/machines/{id}/update",
                post(|| async { (StatusCode::ACCEPTED, [(STOP_AFTER, "1")]) }),
            )
            .route("/api/workspaces", post(|| async { StatusCode::CREATED }))
            .route(
                "/api/terminals/{id}/close",
                post(|| async { StatusCode::CONFLICT }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (api, server)
    }

    /// Opens a call link from `caller` to `owner` that carries a `POST` to `path`, and gives
    /// back the caller's end of the link once the owner's answer arrived, with its status and
    /// version.
    async fn carried(owner: &Peers, caller: MachineId, path: &str) -> (Conn, u16, u64) {
        let (mut near, far) = Conn::pair();
        let accepting = owner.clone();
        tokio::spawn(async move { accepting.accept(far).await });
        let open = PeerMessage::Call {
            protocol: PROTOCOL,
            machine: caller,
            call: Call {
                path: path.to_owned(),
                content_type: None,
                body: Hex::of(b""),
            },
        };
        near.send
            .send(serde_json::to_string(&open).unwrap())
            .await
            .unwrap();
        loop {
            let text = near.recv.recv().await.expect("an answer");
            if let Ok(Frame::Answer {
                status, version, ..
            }) = serde_json::from_str(&text)
            {
                return (near, status, version);
            }
        }
    }

    #[tokio::test]
    async fn a_peers_serving_no_calls_answers_every_call_503() {
        let (me, caller) = (MachineId::random(), MachineId::random());
        let (_dir, owner, _) = listing(me, caller);
        for path in ["/api/nothing", "/api/workspaces"] {
            let (mut near, far) = Conn::pair();
            let accepting = owner.clone();
            tokio::spawn(async move { accepting.accept(far).await });
            let open = PeerMessage::Call {
                protocol: PROTOCOL,
                machine: caller,
                call: Call {
                    path: path.to_owned(),
                    content_type: None,
                    body: Hex::of(b""),
                },
            };
            near.send
                .send(serde_json::to_string(&open).unwrap())
                .await
                .unwrap();
            let status = loop {
                let text = near.recv.recv().await.expect("an answer");
                if let Ok(Frame::Answer { status, .. }) = serde_json::from_str(&text) {
                    break status;
                }
            };
            assert_eq!(status, 503, "{path}");
        }
    }

    mod an_answer_no_route_gave {
        use super::*;

        async fn asked(owner: &Peers, caller: MachineId) -> (u16, serde_json::Value) {
            let (mut near, far) = Conn::pair();
            let accepting = owner.clone();
            tokio::spawn(async move { accepting.accept(far).await });
            let open = PeerMessage::Call {
                protocol: PROTOCOL,
                machine: caller,
                call: Call {
                    path: "/api/nothing".to_owned(),
                    content_type: None,
                    body: Hex::of(b""),
                },
            };
            near.send
                .send(serde_json::to_string(&open).unwrap())
                .await
                .unwrap();
            loop {
                let text = near.recv.recv().await.expect("an answer");
                if let Ok(Frame::Answer { status, body, .. }) = serde_json::from_str(&text) {
                    let json = serde_json::from_slice(&hex::decode(&body).unwrap()).unwrap();
                    return (status, json);
                }
            }
        }

        #[tokio::test]
        async fn a_machine_that_serves_no_calls_says_so_in_its_reason() {
            let (me, caller) = (MachineId::random(), MachineId::random());
            let (_dir, owner, _) = listing(me, caller);

            let (status, json) = asked(&owner, caller).await;

            assert_eq!(status, 503, "{json}");
            assert_eq!(json["reason"], "unanswered", "{json}");
        }

        #[tokio::test]
        async fn a_machine_whose_api_cannot_be_reached_says_so_in_its_reason() {
            let (me, caller) = (MachineId::random(), MachineId::random());
            let (_dir, owner, _) = listing(me, caller);
            owner.serve_calls("127.0.0.1:9".parse().unwrap(), |_| true);

            let (status, json) = asked(&owner, caller).await;

            assert_eq!(status, 502, "{json}");
            assert_eq!(json["reason"], "unanswered", "{json}");
        }
    }

    #[tokio::test]
    async fn a_carried_call_to_a_route_that_is_not_carried_is_400_with_the_sentence_and_a_reason() {
        let (me, caller) = (MachineId::random(), MachineId::random());
        let (_dir, owner, _) = listing(me, caller);
        owner.serve_calls("127.0.0.1:9".parse().unwrap(), |path| {
            path == "/api/carried"
        });
        let (mut near, far) = Conn::pair();
        let accepting = owner.clone();
        tokio::spawn(async move { accepting.accept(far).await });
        let open = PeerMessage::Call {
            protocol: PROTOCOL,
            machine: caller,
            call: Call {
                path: "/api/nothing".to_owned(),
                content_type: None,
                body: Hex::of(b""),
            },
        };
        near.send
            .send(serde_json::to_string(&open).unwrap())
            .await
            .unwrap();
        let (status, body) = loop {
            let text = near.recv.recv().await.expect("an answer");
            if let Ok(Frame::Answer { status, body, .. }) = serde_json::from_str(&text) {
                break (status, body);
            }
        };
        assert_eq!(status, 400);
        let json: serde_json::Value = serde_json::from_slice(&hex::decode(&body).unwrap()).unwrap();
        assert_eq!(
            json["error"], "the other machine does not take this request",
            "{json}"
        );
        assert_eq!(json["reason"], "not_carried", "{json}");
    }

    #[tokio::test]
    async fn a_carried_call_stops_its_owner_once_the_caller_has_the_answer_that_asked_and_only_then()
     {
        let (me, caller) = (MachineId::random(), MachineId::random());
        let (_dir, owner, _) = listing(me, caller);
        {
            let mut store = lock(&owner.inner.store);
            let version = store.own_next_version().unwrap();
            let sample =
                foundry_proto::record::AnyRecord::MachineSample(foundry_proto::record::Record {
                    owner: me,
                    version,
                    deleted: false,
                    body: foundry_proto::record::MachineSample {
                        load_per_core: 0.5,
                        free_memory: foundry_proto::units::Bytes(1),
                        free_data_volume: foundry_proto::units::Bytes(1),
                        ..foundry_proto::record::MachineSample::fixture()
                    },
                });
            store.apply(&sample, me).unwrap();
        }
        let (api, server) = owners_api().await;
        owner.serve_calls(api, crate::api::carries);
        let (stop, stops) = counted();
        owner.stop_after_calls(stop);

        for path in [
            "/api/workspaces".to_owned(),
            format!("/api/terminals/{}/close", TerminalId::random()),
        ] {
            let (link, status, version) = carried(&owner, caller, &path).await;
            assert!([201, 409].contains(&status), "{path}: {status}");
            assert!(version > 0, "{path}: the answer names no records");
            drop(link);
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(stops.load(Ordering::SeqCst), 0, "{path} stopped the owner");
        }

        let install = format!("/api/machines/{me}/update");
        let (link, status, version) = carried(&owner, caller, &install).await;
        assert_eq!(status, 202);
        // The owner stops before it could send what it wrote since: the caller waits for none.
        assert_eq!(
            version, 0,
            "the caller would wait for records that never come"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            stops.load(Ordering::SeqCst),
            0,
            "stopped before the caller closed the link"
        );
        drop(link);
        let until = Instant::now() + Duration::from_secs(5);
        while stops.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < until, "the owner never stopped");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(stops.load(Ordering::SeqCst), 1, "stopped twice");
        server.abort();
    }

    /// Two daemons for one machine in one process, as tests run them: the stop one was given
    /// is never fired by a carried call the other answers.
    #[tokio::test]
    async fn a_stop_given_to_one_peers_is_not_fired_by_another_for_the_same_machine() {
        let (me, caller) = (MachineId::random(), MachineId::random());
        let (_given_dir, given, _) = listing(me, caller);
        let (_other_dir, other, _) = listing(me, caller);
        let (stop, stops) = counted();
        given.stop_after_calls(stop);
        let (api, server) = owners_api().await;
        other.serve_calls(api, crate::api::carries);

        let install = format!("/api/machines/{me}/update");
        let (link, status, _) = carried(&other, caller, &install).await;
        assert_eq!(status, 202);
        drop(link);
        tokio::time::sleep(Duration::from_millis(200)).await;
        server.abort();
        assert_eq!(
            stops.load(Ordering::SeqCst),
            0,
            "another Peers for the same machine fired this stop"
        );
    }

    #[tokio::test]
    async fn the_beat_the_owner_sends_reads_as_a_call_links_beat() {
        let (send, mut recv) = tokio::sync::mpsc::channel(4);
        let _beat = beat(send);
        let text = recv.recv().await.unwrap();
        assert!(
            matches!(serde_json::from_str(&text), Ok(Frame::Beat)),
            "{text}"
        );
    }

    fn unanswered(answer: (u16, Bytes, bool), status: u16) -> String {
        assert_eq!((answer.0, answer.2), (status, false));
        let body: serde_json::Value = serde_json::from_slice(&answer.1).unwrap();
        assert_eq!(body["reason"], UNANSWERED, "{body}");
        body["error"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn an_api_that_takes_the_call_and_never_replies_is_an_unanswered_504() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let taken = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
            drop(stream);
        });
        let limit = Duration::from_millis(300);
        let answer = run_within(api, "/slow".into(), None, Bytes::new(), limit).await;
        let said = unanswered(answer, 504);
        assert!(said.contains("did not answer within 300ms"), "{said}");
        assert!(!taken.is_finished(), "the call was taken");
        taken.abort();
    }

    #[tokio::test]
    async fn a_call_whose_task_stops_is_an_unanswered_500() {
        let made = tokio::task::spawn_blocking(|| -> Result<(u16, Bytes, bool), ureq::Error> {
            panic!("stopped by the test")
        })
        .await;
        let said = unanswered(answered(made, CALL_LIMIT), 500);
        assert!(said.contains("stopped before it answered"), "{said}");
    }

    /// A proxy in the daemon's environment, or a redirect, would take a carried call off
    /// this machine. The builder starts with a proxy, as one read from the environment would.
    #[test]
    fn the_loopback_call_uses_no_proxy_follows_no_redirect_and_has_a_limit() {
        let proxy = ureq::Proxy::new("http://127.0.0.1:9").unwrap();
        let config = loopback(ureq::Agent::config_builder().proxy(Some(proxy)), CALL_LIMIT).build();
        assert!(config.proxy().is_none());
        assert_eq!(config.max_redirects(), 0);
        assert_eq!(config.timeouts().global, Some(CALL_LIMIT));
    }

    #[test]
    fn an_answer_reads_from_its_wire_form() {
        let text = r#"{"type":"answer","status":201,"body":"7b7d","version":9}"#;
        let Frame::Answer {
            status,
            body,
            version,
        } = serde_json::from_str(text).unwrap()
        else {
            panic!("not an answer");
        };
        assert_eq!(
            (status, hex::decode(&body).as_deref(), version),
            (201, Some(&b"{}"[..]), 9)
        );
    }

    mod cli_update {
        use super::*;

        #[test]
        fn an_agent_clis_update_needs_cli_update_since_and_its_neighbours_do_not() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{id}/cli-update");
            assert_eq!(needs(&path, br#"{"provider":"codex"}"#), CLI_UPDATE_SINCE);
            assert_eq!(needs(&format!("{path}/more"), b""), MIN_PROTOCOL);
            let release = format!("/api/machines/{id}/update");
            assert_eq!(needs(&release, b""), MIN_PROTOCOL);
        }
    }

    mod account_sign_in {
        use foundry_proto::messages::ACCOUNTS_SINCE;

        use super::*;

        #[test]
        fn a_cancel_needs_accounts_since_as_its_sign_in_does() {
            let path = format!(
                "/api/machines/{}/accounts/sign-in/{}/cancel",
                uuid::Uuid::new_v4(),
                uuid::Uuid::new_v4()
            );
            assert_eq!(needs(&path, b""), ACCOUNTS_SINCE);
        }

        #[test]
        fn a_machines_sign_in_and_its_outcome_need_accounts_since() {
            let id = uuid::Uuid::new_v4();
            let sign_in = uuid::Uuid::new_v4();
            for path in [
                format!("/api/machines/{id}/accounts/sign-in"),
                format!("/api/machines/{id}/accounts/sign-in/{sign_in}"),
            ] {
                assert_eq!(
                    needs(&path, br#"{"provider":"claude"}"#),
                    ACCOUNTS_SINCE,
                    "{path}"
                );
            }
            assert_eq!(
                needs(&format!("/api/machines/{id}/accounts"), b""),
                MIN_PROTOCOL
            );
        }
    }

    mod key_accounts {
        use foundry_proto::messages::AGENT_PROVIDERS_SINCE;

        use super::*;

        #[test]
        fn a_key_for_a_machine_needs_agent_providers_since_whatever_its_body_says() {
            let id = uuid::Uuid::new_v4();
            for body in [&br#"{"provider":"claude"}"#[..], b"", b"not json"] {
                assert_eq!(
                    needs(&format!("/api/machines/{id}/accounts/key"), body),
                    AGENT_PROVIDERS_SINCE
                );
            }
        }
    }

    mod grok_accounts {
        use foundry_proto::messages::GROK_SINCE;

        use super::*;

        #[test]
        fn a_remove_on_a_machine_needs_grok_since() {
            let (id, account) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
            assert_eq!(
                needs(
                    &format!("/api/machines/{id}/accounts/{account}/remove"),
                    b""
                ),
                GROK_SINCE
            );
            assert_eq!(needs("/api/accounts/remove", b""), MIN_PROTOCOL);
        }
    }

    mod host_tokens {
        use foundry_proto::factory::MachineHeld;

        use super::*;

        const ROUTES: [&str; 2] = ["secrets", "secrets/clear"];

        fn held(record: &str) -> MachineHeld {
            serde_json::from_str(record).unwrap()
        }

        async fn sent(record: Option<&str>, route: &str, body: &[u8]) -> bool {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            holds(&peers, old, record.map(held));
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers
                .inner
                .opened(old, foundry_proto::messages::PROTOCOL, link);
            let path = format!("/api/machines/{old}/{route}");
            let answer = peers.call(old, &path, None, body).await;
            let dialed = !lock(&dialed).is_empty();
            match answer {
                Err(CallError::Older(name)) => {
                    assert_eq!(name, "peer");
                    assert!(!dialed, "refused, yet dialled");
                }
                other => assert!(dialed, "neither refused nor dialled: {other:?}"),
            }
            dialed
        }

        #[tokio::test(start_paused = true)]
        async fn none_is_sent_to_a_machine_whose_record_has_no_list_of_them() {
            let older = r#"{"logins":[],"skill":true,"vims":false}"#;
            for name in ["gitlab:alice", "bitbucket:acme", "service:git.test"] {
                let body = serde_json::json!({"name": name, "value": "glpat"}).to_string();
                for route in ROUTES {
                    for record in [None, Some(older)] {
                        assert!(
                            !sent(record, route, body.as_bytes()).await,
                            "{name} {route}"
                        );
                    }
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn one_is_sent_to_a_machine_that_lists_them_and_other_names_need_no_list() {
            let lists = r#"{"logins":[],"skill":true,"service_tokens":[]}"#;
            let older = r#"{"logins":[],"skill":true}"#;
            let body = br#"{"name":"gitlab:alice","value":"glpat"}"#;
            for route in ROUTES {
                assert!(sent(Some(lists), route, body).await, "{route}");
                let gateway = br#"{"name":"gateway","value":"sk"}"#;
                assert!(sent(Some(older), route, gateway).await, "{route}");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_store_whose_body_does_not_read_is_taken_for_one_of_them() {
            let older = r#"{"logins":[],"skill":true,"vims":false}"#;
            assert!(!sent(Some(older), "secrets", b"{").await);
            assert!(sent(Some(older), "secrets/clear", b"{").await);
        }
    }

    mod gateway_url_clear {
        use foundry_proto::messages::ACCOUNTS_SINCE;

        use super::*;

        #[test]
        fn a_clear_of_the_gateway_url_needs_accounts_since() {
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                needs(
                    &format!("/api/machines/{id}/secrets/clear"),
                    br#"{"name":"gateway-url"}"#
                ),
                ACCOUNTS_SINCE
            );
        }
    }

    mod storage {
        use foundry_proto::messages::STORAGE_SINCE;

        use super::*;

        fn paths() -> [String; 2] {
            let id = uuid::Uuid::new_v4();
            ["storage", "cleanups"].map(|route| format!("/api/machines/{id}/{route}"))
        }

        #[test]
        fn only_a_machines_storage_and_cleanups_need_the_constant() {
            for path in paths() {
                assert_eq!(needs(&path, b""), STORAGE_SINCE, "{path}");
                assert_eq!(needs(&path, br#"{"before":7}"#), STORAGE_SINCE, "{path}");
                assert_eq!(needs(&format!("{path}/more"), b""), MIN_PROTOCOL, "{path}");
            }
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                needs(&format!("/api/machines/{id}/usage"), b"{}"),
                MIN_PROTOCOL
            );
        }

        #[tokio::test]
        async fn neither_call_is_sent_to_a_machine_below_the_constant() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, STORAGE_SINCE - 1, link);
            for path in paths() {
                match peers.call(old, &path, None, b"").await {
                    Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                    other => panic!("{path} not refused as older: {other:?}"),
                }
            }
            assert!(lock(&dialed).is_empty(), "a storage call was sent");
        }
    }

    mod unsettle {
        use foundry_proto::messages::SETTLE_SINCE;

        use super::*;

        fn unsettle_path() -> String {
            format!("/api/sessions/{}/unsettle", uuid::Uuid::new_v4())
        }

        #[test]
        fn an_unsettle_needs_settle_since_and_a_sessions_other_calls_do_not() {
            assert_eq!(needs(&unsettle_path(), b""), SETTLE_SINCE);
            let id = uuid::Uuid::new_v4();
            for other in ["rename", "trail", "stop"] {
                let path = format!("/api/sessions/{id}/{other}");
                assert_eq!(needs(&path, b"{}"), MIN_PROTOCOL, "{path}");
            }
        }

        #[tokio::test]
        async fn an_unsettle_to_a_peer_below_settle_since_is_older_and_a_rename_on_that_link_still_goes()
         {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, SETTLE_SINCE - 1, link);

            match peers.call(old, &unsettle_path(), None, b"").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("unsettle not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "an unsettle call was sent");

            let path = format!("/api/sessions/{}/rename", uuid::Uuid::new_v4());
            let calling = tokio::spawn({
                let (peers, path) = (peers.clone(), path.clone());
                async move {
                    peers
                        .call(old, &path, Some("application/json"), br#"{"name":"n"}"#)
                        .await
                }
            });
            let mut far = loop {
                if let Some(far) = lock(&dialed).pop() {
                    break far;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let opened = far.recv.recv().await.unwrap();
            match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
                PeerMessage::Call { call, .. } => assert_eq!(call.path, path),
                other => panic!("not a call: {other:?}"),
            }
            let answer = Frame::Answer {
                status: 200,
                body: hex::encode(b"{}"),
                version: 0,
            };
            far.send
                .send(serde_json::to_string(&answer).unwrap())
                .await
                .unwrap();
            assert_eq!(calling.await.unwrap().unwrap().status, 200);
        }

        #[tokio::test]
        async fn an_unsettle_to_a_peer_at_settle_since_is_sent() {
            let (me, new) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, new);
            peers.inner.heard_from(new);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(new, SETTLE_SINCE, link);

            let path = unsettle_path();
            let calling = tokio::spawn({
                let (peers, path) = (peers.clone(), path.clone());
                async move { peers.call(new, &path, None, b"").await }
            });
            let mut far = loop {
                if let Some(far) = lock(&dialed).pop() {
                    break far;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let opened = far.recv.recv().await.unwrap();
            match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
                PeerMessage::Call { call, .. } => assert_eq!(call.path, path),
                other => panic!("not a call: {other:?}"),
            }
            let answer = Frame::Answer {
                status: 200,
                body: hex::encode(br#"{"terminal":"t"}"#),
                version: 0,
            };
            far.send
                .send(serde_json::to_string(&answer).unwrap())
                .await
                .unwrap();
            assert_eq!(calling.await.unwrap().unwrap().status, 200);
        }
    }

    mod forget {
        use foundry_proto::messages::{FORGET_SINCE, SETTLE_SINCE};

        use super::*;

        fn forget_path() -> String {
            format!("/api/sessions/{}/forget", uuid::Uuid::new_v4())
        }

        #[test]
        fn a_forget_needs_forget_since_and_a_sessions_other_calls_do_not() {
            assert_eq!(needs(&forget_path(), b""), FORGET_SINCE);
            let id = uuid::Uuid::new_v4();
            for other in ["rename", "trail", "stop"] {
                let path = format!("/api/sessions/{id}/{other}");
                assert_eq!(needs(&path, b"{}"), MIN_PROTOCOL, "{path}");
            }
            let unsettle = format!("/api/sessions/{id}/unsettle");
            assert_eq!(needs(&unsettle, b""), SETTLE_SINCE);
        }

        #[tokio::test]
        async fn a_forget_to_a_peer_below_forget_since_is_older_and_a_rename_on_that_link_still_goes()
         {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, FORGET_SINCE - 1, link);

            match peers.call(old, &forget_path(), None, b"").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("forget not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "a forget call was sent");

            let path = format!("/api/sessions/{}/rename", uuid::Uuid::new_v4());
            let calling = tokio::spawn({
                let (peers, path) = (peers.clone(), path.clone());
                async move {
                    peers
                        .call(old, &path, Some("application/json"), br#"{"name":"n"}"#)
                        .await
                }
            });
            let mut far = loop {
                if let Some(far) = lock(&dialed).pop() {
                    break far;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let opened = far.recv.recv().await.unwrap();
            match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
                PeerMessage::Call { call, .. } => assert_eq!(call.path, path),
                other => panic!("not a call: {other:?}"),
            }
            let answer = Frame::Answer {
                status: 200,
                body: hex::encode(b"{}"),
                version: 0,
            };
            far.send
                .send(serde_json::to_string(&answer).unwrap())
                .await
                .unwrap();
            assert_eq!(calling.await.unwrap().unwrap().status, 200);
        }

        #[tokio::test]
        async fn a_forget_to_a_peer_at_forget_since_is_sent() {
            let (me, new) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, new);
            peers.inner.heard_from(new);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(new, FORGET_SINCE, link);

            let path = forget_path();
            let calling = tokio::spawn({
                let (peers, path) = (peers.clone(), path.clone());
                async move { peers.call(new, &path, None, b"").await }
            });
            let mut far = loop {
                if let Some(far) = lock(&dialed).pop() {
                    break far;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let opened = far.recv.recv().await.unwrap();
            match serde_json::from_str::<PeerMessage>(&opened).unwrap() {
                PeerMessage::Call { call, .. } => assert_eq!(call.path, path),
                other => panic!("not a call: {other:?}"),
            }
            let answer = Frame::Answer {
                status: 204,
                body: hex::encode(b""),
                version: 0,
            };
            far.send
                .send(serde_json::to_string(&answer).unwrap())
                .await
                .unwrap();
            assert_eq!(calling.await.unwrap().unwrap().status, 204);
        }
    }

    mod issue_search {
        use foundry_proto::messages::ISSUE_SEARCH_SINCE;

        use super::*;

        #[test]
        fn an_issue_search_needs_issue_search_since() {
            assert_eq!(
                needs("/api/issues/search", br#"{"q":"palette"}"#),
                ISSUE_SEARCH_SINCE
            );
        }

        #[tokio::test]
        async fn an_issue_search_to_a_coordinator_below_issue_search_since_is_older_and_not_sent() {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, ISSUE_SEARCH_SINCE - 1, link);
            match peers
                .call(
                    old,
                    "/api/issues/search",
                    Some("application/json"),
                    br#"{"q":"palette"}"#,
                )
                .await
            {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("issue search not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "an issue search was sent");
        }
    }

    mod director_save {
        use foundry_proto::messages::DIRECTOR_SAVE_SINCE;

        use super::*;

        const SAVE: &str =
            "/api/director/summaries/42/0b7e4c1e-5d0f-4a53-9a30-2f4d1c8f6a11/learnings/0/save";

        #[test]
        fn a_proposal_save_needs_director_save_since_and_its_neighbours_do_not() {
            assert_eq!(needs(SAVE, b""), DIRECTOR_SAVE_SINCE);
            assert_eq!(needs(&format!("{SAVE}/more"), b""), MIN_PROTOCOL);
            assert_eq!(needs("/api/director/summaries", b""), MIN_PROTOCOL);
        }

        #[tokio::test]
        async fn a_proposal_save_to_a_coordinator_below_director_save_since_is_older_and_not_sent()
        {
            let (me, old) = (MachineId::random(), MachineId::random());
            let (_dir, peers, dialed) = listing(me, old);
            peers.inner.heard_from(old);
            let (link, _unread) = mpsc::channel(4);
            let _open = peers.inner.opened(old, DIRECTOR_SAVE_SINCE - 1, link);
            match peers.call(old, SAVE, None, b"").await {
                Err(CallError::Older(name)) => assert_eq!(name, "peer"),
                other => panic!("a proposal save not refused as older: {other:?}"),
            }
            assert!(lock(&dialed).is_empty(), "a proposal save was sent");
        }
    }
}
