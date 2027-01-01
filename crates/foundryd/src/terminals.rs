use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

mod clear_lines;
mod draft;

use bytes::Bytes;
use foundry_holder::protocol::{self, ChildStatus, Reply, Request, UNKNOWN_EXIT};
use foundry_holder::pty;
use foundry_holder::scrollback::Scrollback;
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::TerminalSize;
use foundry_proto::record::{AnyRecord, Record, Terminal};
use foundry_proto::state::TerminalState;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;

use crate::lock::lock;
use crate::redraw;
use crate::removal::gone;
use crate::store::{SharedStore, Store, StoreError};
use clear_lines::LastBuild;
use draft::Draft;
pub(crate) use draft::Held;

/// How long the watcher waits before it attaches again to a holder that dropped it, and the
/// most it waits after repeated failures.
const RECONNECT_AFTER: Duration = Duration::from_millis(200);
const RECONNECT_AT_MOST: Duration = Duration::from_secs(30);

/// How long a holder has to answer a request before the request fails.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

pub(crate) const HELD: &str = "held";

/// How long a holder has to serve its socket before the process started for it is killed.
/// Unless a holder serves the socket by then, the start fails.
const START_WITHIN: Duration = Duration::from_secs(30);

/// How many times a refused connection is tried while the holder's lock is held or missing, and
/// how long apart. A running holder refuses only while its queue of new connections is full,
/// which empties in moments.
const BUSY_TRIES: u32 = 3;
const BUSY_RETRY: Duration = Duration::from_millis(100);

#[cfg(not(test))]
const QUEUE_TAKEN_WITHIN: Duration = Duration::from_secs(10);
#[cfg(test)]
const QUEUE_TAKEN_WITHIN: Duration = Duration::from_millis(250);

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("terminal {0} is not a live terminal of this machine")]
    Unknown(TerminalId),
    #[error("terminal {id}: the holder could not be started: {reason}")]
    Start { id: TerminalId, reason: String },
    #[error("terminal {id}: the holder refused the request: {reason}")]
    Refused { id: TerminalId, reason: String },
    #[error(
        "terminal {0}: this client's output ended before the child exited, because the client \
         fell behind or the terminal was closed; attach again"
    )]
    Detached(TerminalId),
    #[error("terminal {0}: the holder is gone")]
    Gone(TerminalId),
    #[error("terminal {id}: the holder could not be connected to: {source}")]
    NotConnected { id: TerminalId, source: io::Error },
    #[error("terminal {id}: {source}")]
    Holder {
        id: TerminalId,
        source: protocol::Error,
        connected: bool,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("terminals: a step run apart from its caller did not finish: {0}")]
    Interrupted(#[from] tokio::task::JoinError),
}

impl TerminalError {
    fn holder(id: TerminalId, source: impl Into<protocol::Error>) -> Self {
        Self::Holder {
            id,
            source: source.into(),
            connected: true,
        }
    }

    pub(crate) fn may_have_reached_the_holder(&self) -> bool {
        !matches!(
            self,
            Self::Start { .. }
                | Self::Refused { .. }
                | Self::NotConnected { .. }
                | Self::Holder {
                    connected: false,
                    ..
                }
        )
    }

    fn for_a_waiter(&self) -> Option<Self> {
        Some(match self {
            Self::Unknown(id) => Self::Unknown(*id),
            Self::Start { id, reason } => Self::Start {
                id: *id,
                reason: reason.clone(),
            },
            Self::Refused { id, reason } => Self::Refused {
                id: *id,
                reason: reason.clone(),
            },
            Self::Detached(id) => Self::Detached(*id),
            Self::Gone(id) => Self::Gone(*id),
            Self::NotConnected { id, source } => Self::NotConnected {
                id: *id,
                source: io::Error::new(source.kind(), source.to_string()),
            },
            Self::Holder {
                id,
                source,
                connected,
            } => Self::Holder {
                id: *id,
                source: copy_protocol_error(source),
                connected: *connected,
            },
            Self::Store(_) | Self::Interrupted(_) => return None,
        })
    }
}

/// What a terminal holds when a client attaches: the kept screen and scrollback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// The offset of the first byte of `bytes` in everything the child has written. The live
    /// bytes that follow start at `start + bytes.len()`, so a client that attaches again skips
    /// what it already has.
    pub start: u64,
    pub bytes: Bytes,
}

/// A terminal's live bytes after its [`Snapshot`]. It ends after the child exits. Any other end is
/// an error first: [`TerminalError::Detached`] when the holder or the shared hub drops this client.
pub type Output = BoxStream<'static, Result<Bytes, TerminalError>>;

#[derive(Debug)]
pub enum Typed {
    Input(Bytes),
    Resize { cols: u16, rows: u16 },
}

pub struct Relayed {
    pub snapshot: Snapshot,
    pub output: Output,
    pub typed: tokio::sync::mpsc::Sender<Typed>,
}

pub trait RelaySessions: Send + Sync + 'static {
    fn owns(&self, session: SessionId) -> bool;

    fn terminal(
        self: Arc<Self>,
        terminals: Arc<Terminals>,
        session: SessionId,
    ) -> BoxFuture<'static, Result<Relayed, TerminalError>> {
        let _ = terminals;
        Box::pin(futures::future::ready(Err(TerminalError::Unknown(
            TerminalId(session.0),
        ))))
    }
}

pub struct Open {
    pub snapshot: Snapshot,
    pub output: Output,
    pub typed: Option<tokio::sync::mpsc::Sender<Typed>>,
}

impl Open {
    pub async fn redrawn(mut self, size: Option<TerminalSize>) -> Self {
        self.snapshot.bytes = redraw::redrawn(self.snapshot.bytes, size).await;
        self
    }
}

/// This machine's terminals.
pub struct Terminals {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    dir: PathBuf,
    holder: PathBuf,
    live: Mutex<HashMap<TerminalId, Arc<Entry>>>,
    held: Mutex<HashMap<TerminalId, Arc<Wire>>>,
}

/// A terminal whose record is not deleted: its holder runs, or it ended and the terminal is not
/// closed yet.
struct Entry {
    wire: Arc<Wire>,
    /// The body of the terminal's newest record. Held across each write of the record, so one
    /// terminal's writes never cross.
    body: tokio::sync::Mutex<Terminal>,
    watcher: Mutex<Option<AbortHandle>>,
    draft: Arc<tokio::sync::Mutex<Draft>>,
}

pub struct Claim {
    inner: Arc<Inner>,
    entry: Arc<Entry>,
    draft: tokio::sync::OwnedMutexGuard<Draft>,
}

impl Claim {
    pub async fn send(mut self, keys: Bytes) -> Result<(), TerminalError> {
        self.inner
            .note_draft(&self.entry, &mut self.draft, Draft::sent)
            .await;
        self.entry.send(&Request::Input(keys)).await
    }
}

impl std::ops::Deref for Entry {
    type Target = Wire;

    fn deref(&self) -> &Wire {
        &self.wire
    }
}

const HUB_SUBSCRIBER_BACKLOG: usize = 4 * 1024 * 1024;
const STREAM_BUF_BYTES: usize = 64 * 1024;

type ConnectingRx = watch::Receiver<Option<Result<Arc<Hub>, Arc<TerminalError>>>>;

#[derive(Default)]
struct HubSlot {
    live: Option<Weak<Hub>>,
    connecting: Option<ConnectingRx>,
}

impl HubSlot {
    fn stop_connecting(&mut self, own: &ConnectingRx) {
        if self
            .connecting
            .as_ref()
            .is_some_and(|rx| rx.same_channel(own))
        {
            self.connecting = None;
        }
    }
}

struct Connecting<'a> {
    slot: &'a Mutex<HubSlot>,
    own: ConnectingRx,
}

impl Drop for Connecting<'_> {
    fn drop(&mut self) {
        lock(self.slot).stop_connecting(&self.own);
    }
}

struct Wire {
    id: TerminalId,
    socket: PathBuf,
    /// The connection input and resize are sent on, so they reach the holder in order.
    control: tokio::sync::Mutex<Option<UnixStream>>,
    hub: Mutex<HubSlot>,
    exit: OnceLock<i32>,
}

#[derive(Clone)]
enum HubEnd {
    Exited,
    Detached,
    Refused(String),
    Holder(Arc<protocol::Error>),
}

#[derive(Default)]
struct SubscriberQueue {
    chunks: VecDeque<Bytes>,
    bytes: usize,
    detached: bool,
    ended: Option<HubEnd>,
}

struct Subscriber {
    queue: Mutex<SubscriberQueue>,
    ready: Notify,
}

impl Subscriber {
    fn new() -> Self {
        Self {
            queue: Mutex::default(),
            ready: Notify::new(),
        }
    }
}

enum HubBuffer {
    Initial {
        start: u64,
        bytes: Bytes,
    },
    Live {
        scrollback: Scrollback,
        cached_snapshot: Option<Bytes>,
    },
}

impl HubBuffer {
    fn snapshot(&mut self) -> Snapshot {
        match self {
            Self::Initial { start, bytes } => Snapshot {
                start: *start,
                bytes: bytes.clone(),
            },
            Self::Live {
                scrollback,
                cached_snapshot,
            } => {
                let bytes = match cached_snapshot {
                    Some(cached) => cached.clone(),
                    None => {
                        let built = Bytes::from(scrollback.snapshot());
                        *cached_snapshot = Some(built.clone());
                        built
                    }
                };
                Snapshot {
                    start: scrollback.start(),
                    bytes,
                }
            }
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        if let Self::Initial { start, bytes } = self {
            let mut scrollback = Scrollback::from_snapshot(*start, bytes);
            scrollback.push(chunk);
            *self = Self::Live {
                scrollback,
                cached_snapshot: None,
            };
            return;
        }
        if let Self::Live {
            scrollback,
            cached_snapshot,
        } = self
        {
            scrollback.push(chunk);
            *cached_snapshot = None;
        }
    }
}

struct HubState {
    buffer: HubBuffer,
    subscribers: Vec<Weak<Subscriber>>,
    ended: Option<HubEnd>,
}

struct Hub {
    id: TerminalId,
    state: Mutex<HubState>,
    reader: Mutex<Option<AbortHandle>>,
}

impl Hub {
    fn new(id: TerminalId, start: u64, bytes: Bytes, first: Weak<Subscriber>) -> Self {
        Self {
            id,
            state: Mutex::new(HubState {
                buffer: HubBuffer::Initial { start, bytes },
                subscribers: vec![first],
                ended: None,
            }),
            reader: Mutex::new(None),
        }
    }

    fn subscribe(self: &Arc<Self>) -> Option<(Snapshot, Output)> {
        let sub = Arc::new(Subscriber::new());
        let snapshot = {
            let mut state = lock(&self.state);
            if state.ended.is_some() {
                return None;
            }
            let snap = state.buffer.snapshot();
            state.subscribers.push(Arc::downgrade(&sub));
            snap
        };
        Some((snapshot, subscriber_stream(self.id, self.clone(), sub)))
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if let Some(reader) = lock(&self.reader).take() {
            reader.abort();
        }
    }
}

fn subscriber_stream(id: TerminalId, hub: Arc<Hub>, sub: Arc<Subscriber>) -> Output {
    futures::stream::unfold(Some((hub, sub)), move |state| async move {
        let (hub, sub) = state?;
        loop {
            let next = {
                let mut q = lock(&sub.queue);
                if let Some(chunk) = q.chunks.pop_front() {
                    q.bytes -= chunk.len();
                    Some(Some(Ok(chunk)))
                } else if q.detached {
                    Some(Some(Err(TerminalError::Detached(id))))
                } else if let Some(end) = q.ended.take() {
                    let mapped = match end {
                        HubEnd::Exited => None,
                        HubEnd::Detached => Some(Err(TerminalError::Detached(id))),
                        HubEnd::Refused(reason) => Some(Err(TerminalError::Refused { id, reason })),
                        HubEnd::Holder(err) => {
                            Some(Err(TerminalError::holder(id, copy_protocol_error(&err))))
                        }
                    };
                    Some(mapped)
                } else {
                    None
                }
            };
            match next {
                Some(Some(Ok(chunk))) => return Some((Ok(chunk), Some((hub, sub)))),
                Some(Some(Err(err))) => return Some((Err(err), None)),
                Some(None) => return None,
                None => sub.ready.notified().await,
            }
        }
    })
    .boxed()
}

async fn drive_hub(hub_weak: Weak<Hub>, wire_weak: Weak<Wire>, mut stream: BufReader<UnixStream>) {
    loop {
        let reply = protocol::read_reply(&mut stream).await;
        match reply {
            Ok(Some(Reply::Output(first))) => {
                let (chunk, frame_ends) = coalesce_buffered_output(first, &mut stream);
                let Some(hub) = hub_weak.upgrade() else {
                    clear_hub_slot(&wire_weak, &hub_weak);
                    return;
                };
                let mut state = lock(&hub.state);
                let mut frame_start = 0;
                for &frame_end in &frame_ends {
                    state.buffer.push(&chunk[frame_start..frame_end]);
                    frame_start = frame_end;
                }
                state.subscribers.retain(|weak| {
                    let Some(sub) = weak.upgrade() else {
                        return false;
                    };
                    let mut q = lock(&sub.queue);
                    if q.bytes + chunk.len() > HUB_SUBSCRIBER_BACKLOG {
                        q.detached = true;
                        drop(q);
                        sub.ready.notify_one();
                        return false;
                    }
                    let wake = q.chunks.is_empty();
                    q.bytes += chunk.len();
                    q.chunks.push_back(chunk.clone());
                    drop(q);
                    if wake {
                        sub.ready.notify_one();
                    }
                    true
                });
                let empty = state.subscribers.is_empty();
                if empty {
                    state.ended = Some(HubEnd::Detached);
                }
                drop(state);
                if empty {
                    clear_hub_slot(&wire_weak, &hub_weak);
                    return;
                }
            }
            Ok(Some(Reply::Status(ChildStatus::Running) | Reply::Snapshot { .. })) => {}
            Ok(Some(Reply::Status(ChildStatus::Exited(code)))) => {
                if code != UNKNOWN_EXIT
                    && let Some(wire) = wire_weak.upgrade()
                {
                    let _ = wire.exit.set(code);
                }
                finish_hub(&hub_weak, &wire_weak, HubEnd::Exited);
                return;
            }
            Ok(Some(Reply::Refused(reason))) => {
                finish_hub(&hub_weak, &wire_weak, HubEnd::Refused(reason));
                return;
            }
            Ok(None) => {
                finish_hub(&hub_weak, &wire_weak, HubEnd::Detached);
                return;
            }
            Err(e) => {
                finish_hub(&hub_weak, &wire_weak, HubEnd::Holder(Arc::new(e)));
                return;
            }
        }
    }
}

fn coalesce_buffered_output(
    first: Bytes,
    stream: &mut BufReader<UnixStream>,
) -> (Bytes, Vec<usize>) {
    let mut frame_ends = vec![first.len()];
    if protocol::try_parse_output_frame(stream.buffer()).is_none() {
        return (first, frame_ends);
    }
    let mut merged = Vec::with_capacity(first.len() + stream.buffer().len());
    merged.extend_from_slice(&first);
    while let Some((consumed, payload)) = protocol::try_parse_output_frame(stream.buffer()) {
        merged.extend_from_slice(payload);
        frame_ends.push(merged.len());
        stream.consume(consumed);
        if merged.len() >= STREAM_BUF_BYTES {
            break;
        }
    }
    (Bytes::from(merged), frame_ends)
}

fn copy_protocol_error(err: &protocol::Error) -> protocol::Error {
    match err {
        protocol::Error::Version(v) => protocol::Error::Version(*v),
        protocol::Error::Kind(k) => protocol::Error::Kind(*k),
        protocol::Error::Malformed(m) => protocol::Error::Malformed(m),
        protocol::Error::TooLarge(n) => protocol::Error::TooLarge(*n),
        protocol::Error::Io(e) => protocol::Error::Io(io::Error::new(e.kind(), e.to_string())),
    }
}

fn clear_hub_slot(wire_weak: &Weak<Wire>, hub_weak: &Weak<Hub>) {
    if let Some(wire) = wire_weak.upgrade() {
        let mut slot = lock(&wire.hub);
        if slot
            .live
            .as_ref()
            .is_some_and(|current| current.ptr_eq(hub_weak))
        {
            slot.live = None;
        }
    }
}

fn finish_hub(hub_weak: &Weak<Hub>, wire_weak: &Weak<Wire>, end: HubEnd) {
    clear_hub_slot(wire_weak, hub_weak);
    let Some(hub) = hub_weak.upgrade() else {
        return;
    };
    let subs = {
        let mut state = lock(&hub.state);
        state.ended = Some(end.clone());
        std::mem::take(&mut state.subscribers)
    };
    for weak in subs {
        if let Some(sub) = weak.upgrade() {
            lock(&sub.queue).ended = Some(end.clone());
            sub.ready.notify_one();
        }
    }
}

impl Terminals {
    /// The terminals of machine `me`, whose sockets live under `data_dir`, started with the
    /// `foundry-holder` binary at `holder`. None is live until [`Self::reattach_all`].
    pub fn new(me: MachineId, store: Arc<Mutex<Store>>, data_dir: &Path, holder: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                store,
                dir: data_dir.join("terminals"),
                holder,
                live: Mutex::default(),
                held: Mutex::default(),
            }),
        }
    }

    /// Starts `argv` in `cwd` with `env`, plus a colour `TERM` and `COLORTERM` each where `env`
    /// does not name it, set over the daemon's own environment, in a new terminal of
    /// `workspace`. The start finishes even when the caller stops waiting.
    pub async fn start(
        &self,
        workspace: WorkspaceId,
        cwd: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<TerminalId, TerminalError> {
        let inner = self.inner.clone();
        let (cwd, argv, env) = (cwd.to_path_buf(), argv.to_vec(), env.to_vec());
        tokio::spawn(async move { inner.start(workspace, &cwd, &argv, &env).await }).await?
    }

    pub async fn hold(
        &self,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<TerminalId, TerminalError> {
        let inner = self.inner.clone();
        let (argv, env) = (argv.to_vec(), env.to_vec());
        tokio::spawn(async move { inner.hold(&argv, &env).await }).await?
    }

    pub async fn open(
        self: &Arc<Self>,
        relay: Option<Arc<dyn RelaySessions>>,
        id: TerminalId,
    ) -> Result<Open, TerminalError> {
        match self.attach(id).await {
            Ok((snapshot, output)) => Ok(Open {
                snapshot,
                output,
                typed: None,
            }),
            Err(TerminalError::Unknown(_)) => {
                let session = SessionId(id.0);
                let Some(relay) = relay.filter(|relay| relay.owns(session)) else {
                    return Err(TerminalError::Unknown(id));
                };
                let Relayed {
                    snapshot,
                    output,
                    typed,
                } = relay.terminal(self.clone(), session).await?;
                Ok(Open {
                    snapshot,
                    output,
                    typed: Some(typed),
                })
            }
            Err(error) => Err(error),
        }
    }

    pub async fn type_into(
        &self,
        id: TerminalId,
        typed: Option<&tokio::sync::mpsc::Sender<Typed>>,
        what: Typed,
    ) -> Result<(), TerminalError> {
        match (typed, what) {
            (Some(sender), what) => sender.send(what).await.map_err(|_| TerminalError::Gone(id)),
            (None, Typed::Input(bytes)) => {
                self.with_draft(id, |draft| draft.typed(&bytes), Some(bytes.clone()))
                    .await
            }
            (None, Typed::Resize { cols, rows }) => self.resize(id, cols, rows).await,
        }
    }

    pub async fn prompt(&self, id: TerminalId, keys: Bytes) -> Result<(), TerminalError> {
        self.with_draft(id, Draft::sent, Some(keys)).await
    }

    pub async fn claim(&self, id: TerminalId) -> Result<Option<Claim>, TerminalError> {
        let entry = self.inner.entry(id)?;
        let draft = entry.draft.clone().lock_owned().await;
        Ok(draft.is_clear().then(|| Claim {
            inner: self.inner.clone(),
            entry,
            draft,
        }))
    }

    pub async fn prompted(&self, id: TerminalId) {
        self.with_draft(id, Draft::prompted, None).await.ok();
    }

    pub async fn handled(&self, id: TerminalId) {
        self.with_draft(id, Draft::handled, None).await.ok();
    }

    pub(crate) async fn held_by(&self, id: TerminalId) -> Result<Option<Held>, TerminalError> {
        let entry = self.inner.entry(id)?;
        let draft = entry.draft.lock().await;
        Ok((!draft.is_clear()).then(|| draft.held()))
    }

    pub async fn asking(&self, id: TerminalId) {
        self.with_draft(id, Draft::asking, None).await.ok();
    }

    pub async fn answered(&self, id: TerminalId) {
        self.with_draft(id, Draft::answered, None).await.ok();
    }

    pub async fn settled(&self, id: TerminalId) {
        let Ok(entry) = self.inner.entry(id) else {
            return;
        };
        let Some(rest) = entry.draft.lock().await.settled() else {
            return;
        };
        let (inner, entry) = (Arc::downgrade(&self.inner), Arc::downgrade(&entry));
        tokio::spawn(async move {
            tokio::time::sleep(QUEUE_TAKEN_WITHIN).await;
            if let (Some(inner), Some(entry)) = (inner.upgrade(), entry.upgrade()) {
                let mut draft = entry.draft.lock().await;
                inner
                    .note_draft(&entry, &mut draft, |draft| draft.rested(rest))
                    .await;
            }
        });
    }

    pub async fn roused(&self, id: TerminalId) {
        self.with_draft(id, Draft::roused, None).await.ok();
    }

    async fn with_draft(
        &self,
        id: TerminalId,
        change: impl FnOnce(&mut Draft),
        keys: Option<Bytes>,
    ) -> Result<(), TerminalError> {
        let Ok(entry) = self.inner.entry(id) else {
            return match keys {
                Some(keys) => self.input(id, keys).await,
                None => Ok(()),
            };
        };
        let mut draft = entry.draft.lock().await;
        self.inner.note_draft(&entry, &mut draft, change).await;
        match keys {
            Some(keys) => entry.send(&Request::Input(keys)).await,
            None => Ok(()),
        }
    }

    /// The terminal's kept screen and scrollback, then its live bytes. A holder that does not
    /// send the snapshot within [`ANSWER_WITHIN`] fails the attach.
    pub async fn attach(&self, id: TerminalId) -> Result<(Snapshot, Output), TerminalError> {
        let wire = self.inner.wire(id)?;
        wire.attach().await
    }

    /// The end of the terminal's kept scrollback and screen as plain text: the output as the
    /// child wrote it, with escape sequences and control characters removed (see [`plain_tail`]),
    /// at most `max_bytes` bytes, cut on a character boundary. It answers for a terminal whose
    /// child has exited as for a running one, since the holder keeps both until the close; a
    /// holder that is gone is [`TerminalError::Gone`].
    pub async fn tail(&self, id: TerminalId, max_bytes: usize) -> Result<String, TerminalError> {
        let (snapshot, _) = self.attach(id).await?;
        Ok(tokio::task::spawn_blocking(move || plain_tail(&snapshot.bytes, max_bytes)).await?)
    }

    /// Bytes typed into the terminal. Input the holder refuses, because the child has left too
    /// much unread, is [`TerminalError::Refused`]; none of it reaches the child. Input to a
    /// child that has exited is dropped with no error, as typing into a finished terminal is.
    pub async fn input(&self, id: TerminalId, bytes: Bytes) -> Result<(), TerminalError> {
        self.inner.wire(id)?.send(&Request::Input(bytes)).await
    }

    pub async fn resize(&self, id: TerminalId, cols: u16, rows: u16) -> Result<(), TerminalError> {
        self.inner
            .wire(id)?
            .send(&Request::Resize { cols, rows })
            .await
    }

    /// The machine whose terminals these are.
    pub fn me(&self) -> MachineId {
        self.inner.me
    }

    /// The folder that keeps the files sent to live terminal `id`, such as a screenshot pasted
    /// into a session, so a path to one can be typed in. It is not made here; [`Self::close`]
    /// removes it with the terminal.
    pub fn files(&self, id: TerminalId) -> Result<PathBuf, TerminalError> {
        let entry = self.inner.entry(id)?;
        Ok(self.inner.files(entry.id))
    }

    /// Runs `write` on live terminal `id`'s files folder (see [`Self::files`]) and gives back
    /// what it returns. A close waits for a write under way, then removes the folder with what
    /// was written; a write that comes after the close is refused, so it never makes the folder
    /// again with nothing left to remove it. The write finishes, and the close goes on waiting
    /// for it, even when the caller stops waiting.
    pub async fn keep_file<F, W>(
        &self,
        id: TerminalId,
        write: F,
    ) -> Result<io::Result<PathBuf>, TerminalError>
    where
        F: FnOnce(PathBuf) -> W + Send + 'static,
        W: Future<Output = io::Result<PathBuf>> + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let entry = inner.entry(id)?;
            // A close holds the body from before it lets the entry go until the folder is
            // removed.
            let _body = entry.body.lock().await;
            if !inner.is_live(&entry) {
                return Err(TerminalError::Unknown(id));
            }
            Ok(write(inner.files(id)).await)
        })
        .await?
    }

    pub fn exit_code(&self, id: TerminalId) -> Option<i32> {
        self.inner.wire(id).ok()?.exit.get().copied()
    }

    pub async fn close(&self, id: TerminalId) -> Result<(), TerminalError> {
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.close(id).await }).await?
    }

    pub async fn reattach_all(&self) -> Result<(), TerminalError> {
        self.inner.remove_env_files().await?;
        self.inner.hang_up_held().await?;
        let (store, me) = (self.inner.store.clone(), self.inner.me);
        let (held, last) = SharedStore::from(store)
            .run(
                move |store| -> Result<(Vec<Terminal>, LastBuild), StoreError> {
                    let (mut terminals, mut last) = (Vec::new(), LastBuild::NeverRan);
                    for record in store.since(me, 0)? {
                        match record {
                            AnyRecord::Terminal(r) if !r.deleted => terminals.push(r.body),
                            AnyRecord::MachineSample(r) => last = LastBuild::Ran(r.body.version),
                            _ => {}
                        }
                    }
                    Ok((terminals, last))
                },
            )
            .await?;
        let folder = self.inner.clear_lines();
        let trusted =
            tokio::task::spawn_blocking(move || clear_lines::take_up(&folder, &last)).await?;
        for body in held {
            if self.inner.entry(body.id).is_ok() {
                continue;
            }
            let socket = self.inner.socket(body.id);
            let draft = if trusted {
                self.inner.draft(body.id)
            } else {
                Draft::unknown()
            };
            match connect(&socket).await {
                Err(Unreachable::Gone { .. }) => {
                    let body = if body.state == TerminalState::Running {
                        let ended = Terminal {
                            state: TerminalState::Exited,
                            exit_code: None,
                            ..body
                        };
                        self.inner.write(ended.clone(), false).await?;
                        ended
                    } else {
                        body
                    };
                    self.inner.insert(body, socket, draft);
                }
                // A holder that answers, or may yet: the watcher finds out which.
                Ok(_) | Err(Unreachable::Failed(_)) => self.inner.adopt(body, socket, draft),
            }
        }
        Ok(())
    }
}

impl Drop for Terminals {
    /// Stops watching. The holders keep running.
    fn drop(&mut self) {
        for entry in lock(&self.inner.live).values() {
            if let Some(watcher) = lock(&entry.watcher).take() {
                watcher.abort();
            }
        }
    }
}

impl Inner {
    async fn start(
        self: Arc<Self>,
        workspace: WorkspaceId,
        cwd: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<TerminalId, TerminalError> {
        let id = TerminalId::random();
        let body = Terminal {
            id,
            workspace,
            state: TerminalState::Running,
            exit_code: None,
        };
        // Written first, so a daemon that stops before the holder is up leaves a record that
        // `reattach_all` finds with no socket.
        self.write(body.clone(), false).await?;
        let socket = self.socket(id);
        let env_file = self.dir.join(format!("{id}.env"));
        let started = self
            .run_holder(&socket, &self.dir, cwd, &env_file, argv, env)
            .await;
        if let Err(reason) = started {
            let ended = Terminal {
                state: TerminalState::Exited,
                ..body.clone()
            };
            if let Err(error) = self.write(ended, true).await {
                // Its record still says running. It stays live for a close to delete, and its
                // watcher finds no socket and records the exit once the store takes it.
                tracing::warn!(terminal = %id, %error, "failed terminal start not recorded");
                self.adopt(body, socket, self.draft(id));
            }
            return Err(TerminalError::Start { id, reason });
        }
        if let Err(error) = self.mark_clear(id).await {
            tracing::warn!(terminal = %id, %error, "that no line is half typed was not kept");
        }
        self.adopt(body, socket, self.draft(id));
        Ok(id)
    }

    async fn hold(
        self: Arc<Self>,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<TerminalId, TerminalError> {
        let id = TerminalId::random();
        let dir = self.dir.join(HELD);
        let socket = dir.join(format!("{id}.sock"));
        let env_file = dir.join(format!("{id}.env"));
        self.run_holder(&socket, &dir, &dir, &env_file, argv, env)
            .await
            .map_err(|reason| TerminalError::Start { id, reason })?;
        lock(&self.held).insert(id, Arc::new(Wire::new(id, socket)));
        Ok(id)
    }

    async fn hang_up_held(&self) -> Result<(), TerminalError> {
        let dir = self.dir.join(HELD);
        tokio::task::spawn_blocking(move || {
            use std::io::Write as _;
            let Ok(files) = std::fs::read_dir(dir) else {
                return;
            };
            for file in files.flatten() {
                let path = file.path();
                match path.extension().and_then(|e| e.to_str()) {
                    Some("sock") => {
                        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&path) {
                            let _ = stream.write_all(&Request::Close.encode());
                        }
                    }
                    Some("env") => {
                        let _ = std::fs::remove_file(&path);
                    }
                    _ => {}
                }
            }
        })
        .await?;
        Ok(())
    }

    async fn close_held(&self, id: TerminalId) -> Result<(), TerminalError> {
        let wire = lock(&self.held)
            .get(&id)
            .cloned()
            .ok_or(TerminalError::Unknown(id))?;
        {
            let _control = wire.control.lock().await;
            wire.hang_up().await?;
        }
        let mut held = lock(&self.held);
        match held.get(&id) {
            Some(now) if Arc::ptr_eq(now, &wire) => {
                held.remove(&id);
                Ok(())
            }
            _ => Err(TerminalError::Unknown(id)),
        }
    }

    async fn close(self: Arc<Self>, id: TerminalId) -> Result<(), TerminalError> {
        if lock(&self.held).contains_key(&id) {
            return self.close_held(id).await;
        }
        let entry = self.entry(id)?;
        {
            // No input or resize goes to the holder while it is hung up.
            let _control = entry.control.lock().await;
            entry.hang_up().await?;
        }
        // Taken before the entry is let go, so an exit write already under way finishes first
        // and the deleted record is the newest. A write that fails leaves the terminal live, so
        // the close can be tried again.
        let mut body = entry.body.lock().await;
        if !self.is_live(&entry) {
            // Another close got here first.
            return Err(TerminalError::Unknown(id));
        }
        let ended = Terminal {
            state: TerminalState::Exited,
            ..body.clone()
        };
        self.write(ended.clone(), true).await?;
        *body = ended;
        lock(&self.live).remove(&id);
        if let Some(watcher) = lock(&entry.watcher).take() {
            watcher.abort();
        }
        let _draft = entry.draft.lock().await;
        tokio::fs::remove_file(self.clear(id)).await.ok();
        let files = self.files(id);
        tokio::task::spawn_blocking(move || std::fs::remove_dir_all(files))
            .await?
            .ok();
        Ok(())
    }

    fn socket(&self, id: TerminalId) -> PathBuf {
        self.dir.join(format!("{id}.sock"))
    }

    fn files(&self, id: TerminalId) -> PathBuf {
        self.dir.join(format!("{id}.files"))
    }

    fn clear(&self, id: TerminalId) -> PathBuf {
        self.clear_lines().join(id.to_string())
    }

    fn clear_lines(&self) -> PathBuf {
        self.dir.with_file_name("clear-lines")
    }

    fn draft(&self, id: TerminalId) -> Draft {
        if self.clear(id).exists() {
            Draft::default()
        } else {
            Draft::unknown()
        }
    }

    async fn mark_clear(&self, id: TerminalId) -> std::io::Result<()> {
        let file = self.clear(id);
        if let Some(folder) = file.parent() {
            tokio::fs::create_dir_all(folder).await?;
        }
        tokio::fs::write(file, b"").await
    }

    async fn note_draft(&self, entry: &Entry, draft: &mut Draft, change: impl FnOnce(&mut Draft)) {
        let was_clear = draft.is_clear();
        change(draft);
        if draft.is_clear() == was_clear || !self.is_entry(entry) {
            return;
        }
        let kept = if was_clear {
            gone(tokio::fs::remove_file(self.clear(entry.id)).await)
        } else {
            self.mark_clear(entry.id).await
        };
        if let Err(error) = kept {
            tracing::warn!(terminal = %entry.id, %error, "whether a line is half typed was not kept");
        }
    }

    fn is_entry(&self, entry: &Entry) -> bool {
        lock(&self.live)
            .get(&entry.id)
            .is_some_and(|held| std::ptr::eq(held.as_ref(), entry))
    }

    fn entry(&self, id: TerminalId) -> Result<Arc<Entry>, TerminalError> {
        lock(&self.live)
            .get(&id)
            .cloned()
            .ok_or(TerminalError::Unknown(id))
    }

    fn wire(&self, id: TerminalId) -> Result<Arc<Wire>, TerminalError> {
        if let Some(entry) = lock(&self.live).get(&id) {
            return Ok(entry.wire.clone());
        }
        lock(&self.held)
            .get(&id)
            .cloned()
            .ok_or(TerminalError::Unknown(id))
    }

    fn is_live(&self, entry: &Arc<Entry>) -> bool {
        self.is_entry(entry)
    }

    /// Makes `body`'s terminal live with no watcher.
    fn insert(&self, body: Terminal, socket: PathBuf, draft: Draft) -> Arc<Entry> {
        let entry = Arc::new(Entry {
            draft: Arc::new(tokio::sync::Mutex::new(draft)),
            wire: Arc::new(Wire::new(body.id, socket)),
            body: tokio::sync::Mutex::new(body),
            watcher: Mutex::new(None),
        });
        lock(&self.live).insert(entry.id, entry.clone());
        entry
    }

    /// Makes `body`'s terminal live and watches its holder for the child's exit.
    fn adopt(self: &Arc<Self>, body: Terminal, socket: PathBuf, draft: Draft) {
        let entry = self.insert(body, socket, draft);
        let watcher = tokio::spawn(watch(self.clone(), entry.clone()));
        *lock(&entry.watcher) = Some(watcher.abort_handle());
    }

    /// Writes `body` as this machine's newest record of its terminal, on the blocking pool so a
    /// busy store never stalls an async worker.
    async fn write(&self, body: Terminal, deleted: bool) -> Result<(), TerminalError> {
        let (store, me) = (self.store.clone(), self.me);
        SharedStore::from(store)
            .run(move |store| -> Result<(), StoreError> {
                store.write_own(|version| {
                    AnyRecord::Terminal(Record {
                        owner: me,
                        version,
                        deleted,
                        body,
                    })
                })?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Records that a live terminal's child has exited, once. A terminal closed meanwhile keeps
    /// its deleted record.
    async fn exited(&self, entry: &Arc<Entry>, code: Option<i32>) -> Result<(), TerminalError> {
        let mut body = entry.body.lock().await;
        if body.state == TerminalState::Exited || !self.is_live(entry) {
            return Ok(());
        }
        let ended = Terminal {
            state: TerminalState::Exited,
            exit_code: code,
            ..body.clone()
        };
        self.write(ended.clone(), false).await?;
        *body = ended;
        Ok(())
    }

    /// Removes every env file in the terminals directory. Only a `start` in progress has one.
    /// Runs on the blocking pool, as every other file step here does.
    async fn remove_env_files(&self) -> Result<(), TerminalError> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(files) = std::fs::read_dir(dir) else {
                return;
            };
            for file in files.flatten() {
                if file.path().extension().is_some_and(|e| e == "env") {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        })
        .await?;
        Ok(())
    }

    async fn run_holder(
        &self,
        socket: &Path,
        folder: &Path,
        cwd: &Path,
        env_file: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<(), String> {
        let env = colour_env(env);
        let launched = self.launch(socket, folder, cwd, env_file, argv, &env);
        let started = match tokio::time::timeout(START_WITHIN, launched).await {
            Ok(started) => started,
            Err(_) if connect(socket).await.is_ok() => Ok(()),
            Err(_) => Err(format!(
                "the holder did not start within {} seconds",
                START_WITHIN.as_secs()
            )),
        };
        let _ = tokio::fs::remove_file(env_file).await;
        started
    }

    /// Runs the holder, which returns once its socket is served. Dropping this kills the process
    /// it runs. The error is the holder's own reason, which never quotes the env file's contents.
    async fn launch(
        &self,
        socket: &Path,
        folder: &Path,
        cwd: &Path,
        env_file: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<(), String> {
        let (dir, file, vars) = (folder.to_path_buf(), env_file.to_path_buf(), env.to_vec());
        tokio::task::spawn_blocking(move || {
            crate::private_folder::make(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            pty::write_env_file(&file, &vars).map_err(|e| format!("env file: {e}"))
        })
        .await
        .map_err(|e| e.to_string())??;
        let output = tokio::process::Command::new(&self.holder)
            .arg("--socket")
            .arg(socket)
            .arg("--cwd")
            .arg(cwd)
            .arg("--env-file")
            .arg(env_file)
            .arg("--")
            .args(argv)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("cannot run {}: {e}", self.holder.display()))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        Err(match said.strip_prefix("foundry-holder: ") {
            Some(reason) => reason.to_string(),
            None if said.is_empty() => format!("the holder exited with {}", output.status),
            None => said.to_string(),
        })
    }
}

impl Wire {
    fn new(id: TerminalId, socket: PathBuf) -> Self {
        Self {
            id,
            socket,
            control: tokio::sync::Mutex::new(None),
            hub: Mutex::default(),
            exit: OnceLock::new(),
        }
    }

    async fn attach(self: &Arc<Self>) -> Result<(Snapshot, Output), TerminalError> {
        loop {
            let waiter = {
                let mut slot = lock(&self.hub);
                if let Some(existing) = slot.live.as_ref().and_then(Weak::upgrade)
                    && let Some(pair) = existing.subscribe()
                {
                    return Ok(pair);
                }
                if let Some(rx) = slot.connecting.clone() {
                    Ok(rx)
                } else {
                    let (tx, rx) = watch::channel(None);
                    slot.connecting = Some(rx.clone());
                    Err((tx, rx))
                }
            };
            match waiter {
                Ok(mut rx) => {
                    let attempt = match rx.wait_for(|v| v.is_some()).await {
                        Ok(guard) => guard.clone(),
                        Err(_) => None,
                    };
                    match attempt {
                        Some(Ok(hub)) => {
                            if let Some(pair) = hub.subscribe() {
                                return Ok(pair);
                            }
                        }
                        Some(Err(err)) => {
                            if let Some(err) = err.for_a_waiter() {
                                return Err(err);
                            }
                        }
                        None => {}
                    }
                }
                Err((tx, own)) => {
                    let connecting = Connecting {
                        slot: &self.hub,
                        own,
                    };
                    let connected = self.connect_hub().await;
                    match connected {
                        Ok((hub, snapshot, output)) => {
                            {
                                let mut slot = lock(&self.hub);
                                slot.live = Some(Arc::downgrade(&hub));
                                slot.stop_connecting(&connecting.own);
                            }
                            let _ = tx.send(Some(Ok(hub)));
                            return Ok((snapshot, output));
                        }
                        Err(err) => {
                            drop(connecting);
                            if let Some(shared) = err.for_a_waiter() {
                                let _ = tx.send(Some(Err(Arc::new(shared))));
                            }
                            return Err(err);
                        }
                    }
                }
            }
        }
    }

    async fn connect_hub(self: &Arc<Self>) -> Result<(Arc<Hub>, Snapshot, Output), TerminalError> {
        let stream = self.connect().await?;
        let mut stream = BufReader::with_capacity(STREAM_BUF_BYTES, stream);
        let answered = tokio::time::timeout(ANSWER_WITHIN, async {
            protocol::write_request(stream.get_mut(), &Request::Attach).await?;
            protocol::read_reply(&mut stream).await
        })
        .await;
        let (start, bytes) = match answered {
            Ok(Ok(Some(Reply::Snapshot { start, bytes }))) => (start, bytes),
            Ok(Ok(Some(Reply::Refused(reason)))) => {
                return Err(TerminalError::Refused {
                    id: self.id,
                    reason,
                });
            }
            Ok(Ok(_)) => return Err(TerminalError::Detached(self.id)),
            Ok(Err(e)) => return Err(TerminalError::holder(self.id, e)),
            Err(_) => return Err(TerminalError::holder(self.id, no_answer())),
        };
        let first_sub = Arc::new(Subscriber::new());
        let hub = Arc::new(Hub::new(
            self.id,
            start,
            bytes.clone(),
            Arc::downgrade(&first_sub),
        ));
        let reader = tokio::spawn(drive_hub(
            Arc::downgrade(&hub),
            Arc::downgrade(self),
            stream,
        ));
        *lock(&hub.reader) = Some(reader.abort_handle());
        let output = subscriber_stream(self.id, hub.clone(), first_sub);
        Ok((hub, Snapshot { start, bytes }, output))
    }

    async fn connect(&self) -> Result<UnixStream, TerminalError> {
        match connect(&self.socket).await {
            Ok(stream) => Ok(stream),
            Err(Unreachable::Gone { .. }) => Err(TerminalError::Gone(self.id)),
            Err(Unreachable::Failed(source)) => Err(TerminalError::NotConnected {
                id: self.id,
                source,
            }),
        }
    }

    /// Sends `request` on the control connection, then asks for the status, so a request the
    /// holder refuses is an error here rather than lost. A connection that fails is dropped,
    /// and the next request opens a new one.
    async fn send(&self, request: &Request) -> Result<(), TerminalError> {
        let mut control = self.control.lock().await;
        let mut stream = match control.take() {
            Some(stream) => stream,
            None => self.connect().await?,
        };
        self.ask(&mut stream, &[request, &Request::Status], Answer::Status)
            .await?;
        *control = Some(stream);
        Ok(())
    }

    /// Sends `Close` and waits for the holder to end the connection as it exits. A holder that
    /// is gone is done; a stale socket it left is removed, with its lock file, which `connect`
    /// found free.
    async fn hang_up(&self) -> Result<(), TerminalError> {
        let mut stream = match connect(&self.socket).await {
            Ok(stream) => stream,
            Err(Unreachable::Gone { stale }) => {
                if stale {
                    let _ = tokio::fs::remove_file(&self.socket).await;
                    let _ = tokio::fs::remove_file(lock_file(&self.socket)).await;
                }
                return Ok(());
            }
            Err(Unreachable::Failed(e)) => {
                return Err(TerminalError::Holder {
                    id: self.id,
                    source: e.into(),
                    connected: false,
                });
            }
        };
        self.ask(&mut stream, &[&Request::Close], Answer::End).await
    }

    /// Writes `requests` and reads until the holder gives `answer`. A refusal, a broken
    /// connection or no answer within [`ANSWER_WITHIN`] is an error. A holder that refuses one
    /// request closes the connection, maybe before the rest are written; its refusal, still
    /// there to read, is then the error, not the failed write.
    async fn ask(
        &self,
        stream: &mut UnixStream,
        requests: &[&Request],
        answer: Answer,
    ) -> Result<(), TerminalError> {
        let answered = tokio::time::timeout(ANSWER_WITHIN, async {
            for request in requests {
                if let Err(e) = protocol::write_request(stream, request).await {
                    return match refusal_left(stream).await {
                        Some(reason) => Ok(Some(reason)),
                        None => Err(e),
                    };
                }
            }
            loop {
                match (protocol::read_reply(stream).await?, answer) {
                    (Some(Reply::Refused(reason)), _) => return Ok(Some(reason)),
                    (Some(Reply::Status(_)), Answer::Status) | (None, Answer::End) => {
                        return Ok(None);
                    }
                    (Some(_), _) => {}
                    (None, Answer::Status) => {
                        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                    }
                }
            }
        })
        .await;
        match answered {
            Ok(Ok(None)) => Ok(()),
            Ok(Ok(Some(reason))) => Err(TerminalError::Refused {
                id: self.id,
                reason,
            }),
            Ok(Err(source)) => Err(TerminalError::holder(self.id, source)),
            Err(_) => Err(TerminalError::holder(self.id, no_answer())),
        }
    }
}

/// The refusal among the replies left on a connection whose write failed, read until it ends.
async fn refusal_left(stream: &mut UnixStream) -> Option<String> {
    loop {
        match protocol::read_reply(stream).await {
            Ok(Some(Reply::Refused(reason))) => return Some(reason),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return None,
        }
    }
}

/// What ends a request to a holder.
#[derive(Clone, Copy)]
enum Answer {
    /// A status reply.
    Status,
    /// The holder ending the connection.
    End,
}

fn no_answer() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "the holder did not answer within {} seconds",
            ANSWER_WITHIN.as_secs()
        ),
    )
}

/// `env` with each of a colour terminal's `TERM` and `COLORTERM` that it does not name. The
/// daemon under launchd has no `TERM`, and the browser side, xterm.js, shows truecolor.
fn colour_env(env: &[(String, String)]) -> Vec<(String, String)> {
    [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]
        .into_iter()
        .filter(|(name, _)| !env.iter().any(|(named, _)| named == name))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .chain(env.iter().cloned())
        .collect()
}

/// Why a holder's socket could not be connected to.
enum Unreachable {
    /// No holder serves it: the socket is missing, or `stale`, a file that refuses connections
    /// and whose lock no holder holds, or that has no lock file and refused every try.
    Gone { stale: bool },
    /// Something else, which may pass, such as a busy holder that refuses.
    Failed(io::Error),
}

/// Connects to the holder serving `socket`. A refusal while the holder's lock is held is a busy
/// holder, tried [`BUSY_TRIES`] times in all. A free lock makes a refusal a gone holder at once;
/// with no lock file, a refusal is gone only once every try is refused.
async fn connect(socket: &Path) -> Result<UnixStream, Unreachable> {
    let mut tries = 1;
    loop {
        let e = match UnixStream::connect(socket).await {
            Ok(stream) => return Ok(stream),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(Unreachable::Gone { stale: false });
            }
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => e,
            Err(e) => return Err(Unreachable::Failed(e)),
        };
        let lock = lock_file(socket);
        match tokio::task::spawn_blocking(move || holder_lock(&lock)).await {
            Ok(Ok(HolderLock::Free)) => return Err(Unreachable::Gone { stale: true }),
            Ok(Ok(HolderLock::Held | HolderLock::Missing)) if tries < BUSY_TRIES => {
                tries += 1;
                tokio::time::sleep(BUSY_RETRY).await;
            }
            Ok(Ok(HolderLock::Missing)) => return Err(Unreachable::Gone { stale: true }),
            Ok(Ok(HolderLock::Held)) => {
                return Err(Unreachable::Failed(io::Error::new(
                    e.kind(),
                    "the holder refused the connection while it runs: it is busy",
                )));
            }
            Ok(Err(e)) => return Err(Unreachable::Failed(e)),
            Err(e) => return Err(Unreachable::Failed(io::Error::other(e))),
        }
    }
}

/// The file the holder serving `socket` keeps locked for as long as it runs.
fn lock_file(socket: &Path) -> PathBuf {
    socket.with_extension("lock")
}

/// What a holder's lock file says about it.
#[derive(Debug, PartialEq)]
enum HolderLock {
    /// A holder runs and holds it.
    Held,
    /// No holder holds it.
    Free,
    /// There is no lock file, as for a holder started before holders kept one.
    Missing,
}

/// Reads the lock at `path` without waiting. The check asks for the lock shared, which only a
/// holder's exclusive lock refuses, so two checks at once never see each other.
fn holder_lock(path: &Path) -> io::Result<HolderLock> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HolderLock::Missing),
        Err(e) => return Err(e),
    };
    match Flock::lock(file, FlockArg::LockSharedNonblock) {
        Ok(_free) => Ok(HolderLock::Free),
        Err((_, Errno::EWOULDBLOCK)) => Ok(HolderLock::Held),
        Err((_, e)) => Err(e.into()),
    }
}

/// What one attached connection to a holder ended with.
enum Followed {
    Exited(Option<i32>),
    /// The holder ended the connection with the child still running: it cut this client off.
    Ended,
    Trouble(String),
}

/// Stays attached to a terminal's holder until it reports the child's exit or its socket is
/// gone, and records which. A holder that drops the connection is attached to again; one that
/// refuses or cannot be reached is tried again less and less often, and said so once. So is an
/// exit the store could not take.
async fn watch(inner: Arc<Inner>, entry: Arc<Entry>) {
    let mut wait = RECONNECT_AFTER;
    let mut warned = false;
    let mut exit = None;
    loop {
        if let Some(code) = exit {
            let Err(error) = inner.exited(&entry, code).await else {
                return;
            };
            if !warned {
                tracing::warn!(terminal = %entry.id, %error, "terminal exit not recorded yet; trying again");
                warned = true;
            }
            wait = (wait * 2).min(RECONNECT_AT_MOST);
            tokio::time::sleep(wait).await;
            continue;
        }
        let trouble = match connect(&entry.socket).await {
            Err(Unreachable::Gone { .. }) => {
                exit = Some(None);
                continue;
            }
            Err(Unreachable::Failed(e)) => Some(e.to_string()),
            Ok(stream) => match follow(stream).await {
                Followed::Exited(code) => {
                    exit = Some(code);
                    continue;
                }
                Followed::Ended => None,
                Followed::Trouble(trouble) => Some(trouble),
            },
        };
        match trouble {
            None => wait = RECONNECT_AFTER,
            Some(trouble) => {
                if !warned {
                    tracing::warn!(terminal = %entry.id, %trouble, "terminal holder not watched; trying again");
                    warned = true;
                }
                wait = (wait * 2).min(RECONNECT_AT_MOST);
            }
        }
        tokio::time::sleep(wait).await;
    }
}

async fn follow(stream: UnixStream) -> Followed {
    let mut stream = BufReader::with_capacity(STREAM_BUF_BYTES, stream);
    if let Err(e) = protocol::write_request(stream.get_mut(), &Request::Attach).await {
        return Followed::Trouble(e.to_string());
    }
    let mut scratch = vec![0u8; 16 * 1024];
    loop {
        match protocol::read_reply_discarding_data(&mut stream, &mut scratch).await {
            Ok(Some(Reply::Status(ChildStatus::Exited(code)))) => {
                return Followed::Exited((code != UNKNOWN_EXIT).then_some(code));
            }
            Ok(Some(Reply::Refused(reason))) => return Followed::Trouble(reason),
            Ok(Some(_)) => {}
            Ok(None) => return Followed::Ended,
            Err(e) => return Followed::Trouble(e.to_string()),
        }
    }
}

/// Where [`plain_tail`] is in an escape sequence.
#[derive(Clone, Copy)]
enum Escape {
    /// In text.
    None,
    /// After `ESC`.
    Esc,
    /// After `ESC` and one or more intermediate bytes, until a final byte.
    EscIntermediate,
    /// In a control sequence (`ESC [` or C1 CSI), until a final byte.
    Csi,
    /// In a string (OSC, DCS, SOS, PM or APC), until BEL, ST or a newline. `ESC` in a string
    /// starts a sequence, and `ESC \`, ST, is one.
    Str,
}

/// The terminal output `bytes` as plain text, then its last `max_bytes` bytes cut forward to a
/// character boundary. Bytes that are not UTF-8 become U+FFFD. Escape sequences, NUL and every
/// other control character but tab and newline are removed, carriage returns among them. Nothing
/// is rendered: what a sequence or a carriage return would have moved or erased on a screen is
/// kept, so a line redrawn in place gives each of its versions.
///
/// A string sequence, such as a window title, also ends at a newline, so one left unterminated
/// cannot hide the output after it.
fn plain_tail(bytes: &[u8], max_bytes: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut state = Escape::None;
    for c in text.chars() {
        // A byte that cannot continue the sequence it is in ends that sequence and is read
        // again as text.
        state = match (state, c) {
            (Escape::Esc, '[') => Escape::Csi,
            (Escape::Esc, ']' | 'P' | 'X' | '^' | '_') => Escape::Str,
            (Escape::Esc | Escape::EscIntermediate, ' '..='/') => Escape::EscIntermediate,
            (Escape::Esc | Escape::EscIntermediate, '0'..='~') => Escape::None,
            (Escape::Csi, ' '..='?') => Escape::Csi,
            (Escape::Csi, '@'..='~') => Escape::None,
            (Escape::Str, '\u{7}' | '\u{9c}') => Escape::None,
            (Escape::Str, c) if c != '\n' && c != '\u{1b}' => Escape::Str,
            (_, '\u{1b}') => Escape::Esc,
            (_, '\u{9b}') => Escape::Csi,
            (_, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}') => Escape::Str,
            (_, c) if c.is_control() && c != '\t' && c != '\n' => Escape::None,
            (_, c) => {
                out.push(c);
                Escape::None
            }
        };
    }
    crate::tail::tail_bytes(&out, max_bytes).to_owned()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    use foundry_holder::protocol::MAX_PENDING_INPUT;
    use foundry_proto::record::{AnyRecord, Record};
    use foundry_proto::state::TerminalState;
    use tempfile::TempDir;

    use super::*;
    use crate::api::files::blocking;

    const WAIT: Duration = Duration::from_secs(20);

    /// `cargo test --workspace` builds the holder beside the test binary's `deps` folder.
    fn holder() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("foundry-holder");
        assert!(
            path.exists(),
            "{} is not built: run `cargo build -p foundry-holder` first",
            path.display()
        );
        path
    }

    /// A data directory and a working directory. Dropping it closes every holder left under
    /// the data directory, so no test leaves a process behind.
    struct Setup {
        data: TempDir,
        cwd: TempDir,
        me: MachineId,
    }

    impl Setup {
        fn new() -> Self {
            // A Unix socket path is at most about 100 bytes, which the system's own temporary
            // folder on macOS would take most of.
            let data = tempfile::Builder::new()
                .prefix("ft")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            Setup {
                data,
                cwd: tempfile::tempdir().unwrap(),
                me: MachineId::random(),
            }
        }

        /// A daemon's terminals over its own connection to the store, as after a restart.
        fn daemon(&self) -> (Terminals, Arc<Mutex<Store>>) {
            self.daemon_with(holder())
        }

        fn daemon_with(&self, holder: PathBuf) -> (Terminals, Arc<Mutex<Store>>) {
            let store = Arc::new(Mutex::new(
                Store::open(self.data.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Terminals::new(self.me, store.clone(), self.data.path(), holder);
            (terminals, store)
        }

        fn dir(&self) -> PathBuf {
            self.data.path().join("terminals")
        }

        fn socket(&self, id: TerminalId) -> PathBuf {
            self.dir().join(format!("{id}.sock"))
        }

        fn left(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.dir())
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        async fn start(&self, terminals: &Terminals, script: &str) -> TerminalId {
            terminals
                .start(WorkspaceId::random(), self.cwd.path(), &argv(script), &[])
                .await
                .unwrap()
        }

        /// Ends a holder behind the daemon's back and waits for its socket to go.
        async fn end_holder(&self, id: TerminalId) {
            let mut stream = UnixStream::connect(self.socket(id)).await.unwrap();
            protocol::write_request(&mut stream, &Request::Close)
                .await
                .unwrap();
            until("the holder's socket to go", || !self.socket(id).exists()).await;
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            use std::io::Write as _;
            for folder in [self.dir(), self.dir().join(HELD)] {
                let Ok(entries) = std::fs::read_dir(folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                        let _ = stream.write_all(&Request::Close.encode());
                    }
                }
            }
        }
    }

    fn set_mode(path: &Path, mode: u32) {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }

    /// Writes a running record for a terminal no `Terminals` started, as a holder from an
    /// earlier daemon would have.
    fn put_running(store: &Mutex<Store>, me: MachineId) -> TerminalId {
        let id = TerminalId::random();
        let mut store = store.lock().unwrap();
        let record = Record {
            owner: me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Terminal {
                id,
                workspace: WorkspaceId::random(),
                state: TerminalState::Running,
                exit_code: None,
            },
        };
        store.apply(&AnyRecord::Terminal(record), me).unwrap();
        id
    }

    /// A stand-in holder serving `socket`. Each connection that sends a request gets the next
    /// of `answers`: its replies, then the connection is closed when the flag says so. Once
    /// the answers run out, connections are held open and never answered. A connection that
    /// sends nothing, such as a probe, takes no answer.
    fn stand_in(socket: PathBuf, answers: Vec<(Vec<Reply>, bool)>) -> tokio::task::JoinHandle<()> {
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let mut answers = answers.into_iter();
            let mut held = Vec::new();
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                if !matches!(protocol::read_request(&mut stream).await, Ok(Some(_))) {
                    continue;
                }
                let Some((replies, close)) = answers.next() else {
                    held.push(stream);
                    continue;
                };
                for reply in replies {
                    tokio::io::AsyncWriteExt::write_all(&mut stream, &reply.encode())
                        .await
                        .unwrap();
                }
                if !close {
                    held.push(stream);
                }
            }
        })
    }

    fn argv(script: &str) -> Vec<String> {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }

    /// The newest record held for terminal `id`.
    fn held(store: &Mutex<Store>, me: MachineId, id: TerminalId) -> Option<Record<Terminal>> {
        let store = store.lock().unwrap();
        store
            .since(me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Terminal(r) if r.body.id == id => Some(r),
                _ => None,
            })
            .next_back()
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Reads the stream into `seen` until `done` holds for what has been seen.
    async fn read_until(stream: &mut Output, seen: &mut Vec<u8>, done: impl Fn(&[u8]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(seen) {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, stream.next()).await {
                Ok(Some(Ok(bytes))) => seen.extend_from_slice(&bytes),
                Ok(Some(Err(e))) => panic!("{e}; seen: {:?}", String::from_utf8_lossy(seen)),
                Ok(None) => panic!(
                    "the stream ended; seen: {:?}",
                    String::from_utf8_lossy(seen)
                ),
                Err(_) => panic!(
                    "timed out reading; seen: {:?}",
                    String::from_utf8_lossy(seen)
                ),
            }
        }
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    /// The numbers on every complete line.
    fn counts(bytes: &[u8]) -> Vec<u32> {
        let text = String::from_utf8_lossy(bytes);
        let complete = &text[..text.rfind('\n').map_or(0, |at| at + 1)];
        complete
            .lines()
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.parse()
                    .unwrap_or_else(|_| panic!("not a count: {line:?}"))
            })
            .collect()
    }

    const COUNT_TO: u32 = 300;

    /// Prints 0 to `COUNT_TO - 1`, one a line, pausing after every tenth, then waits.
    fn counter() -> Vec<String> {
        argv(&format!(
            "i=0; while [ $i -lt {COUNT_TO} ]; do echo $i; i=$((i+1)); [ $((i % 10)) -eq 0 ] && sleep 0.02; done; sleep 60"
        ))
    }

    #[test]
    fn a_new_daemon_task_continues_the_stream_with_no_byte_lost_or_repeated() {
        let setup = Setup::new();

        // The first daemon starts the counter and reads part of it. Dropping its runtime drops
        // every task it had, as a daemon that stops does.
        let first = tokio::runtime::Runtime::new().unwrap();
        let (id, start, mut seen) = first.block_on(async {
            let (terminals, _store) = setup.daemon();
            let id = terminals
                .start(WorkspaceId::random(), setup.cwd.path(), &counter(), &[])
                .await
                .unwrap();
            let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
            let mut seen = snapshot.bytes.to_vec();
            read_until(&mut stream, &mut seen, |seen| counts(seen).len() >= 30).await;
            (id, snapshot.start, seen)
        });
        drop(first);
        assert_eq!(
            start, 0,
            "a new terminal's snapshot starts at its first byte"
        );
        let first_count = counts(&seen).len() as u32;
        assert!(first_count < COUNT_TO, "the counter must still be running");

        // The counter keeps writing with no daemon attached.
        std::thread::sleep(Duration::from_millis(300));

        let second = tokio::runtime::Runtime::new().unwrap();
        second.block_on(async {
            let (terminals, store) = setup.daemon();
            terminals.reattach_all().await.unwrap();
            let record = held(&store, setup.me, id).unwrap();
            assert_eq!(record.body.state, TerminalState::Running);

            let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
            let had = start + seen.len() as u64;
            assert!(
                snapshot.start <= had,
                "the snapshot starts at {} after the {had} bytes already seen",
                snapshot.start
            );
            let skip = usize::try_from(had - snapshot.start).unwrap();
            assert!(
                skip <= snapshot.bytes.len(),
                "the snapshot ends before the bytes seen"
            );
            seen.extend_from_slice(&snapshot.bytes[skip..]);
            let last = format!("{}\r\n", COUNT_TO - 1);
            read_until(&mut stream, &mut seen, |seen| {
                contains(seen, last.as_bytes())
            })
            .await;
            assert_eq!(counts(&seen), (0..COUNT_TO).collect::<Vec<_>>());
            terminals.close(id).await.unwrap();
        });
    }

    /// Once the scrollback has dropped its oldest lines, the snapshot's start is the offset of
    /// its first kept byte, so a client can line it up with what it already has.
    #[tokio::test]
    async fn a_snapshot_after_the_scrollback_dropped_lines_starts_at_its_first_kept_byte() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let last = 10_499;
        // The child waits for a line, so the first attach sees its output from the start.
        let id = setup
            .start(
                &terminals,
                &format!("stty -echo; read go; seq 0 {last}; sleep 60"),
            )
            .await;
        let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
        assert_eq!(snapshot.start, 0);
        let mut seen = snapshot.bytes.to_vec();
        terminals
            .input(id, Bytes::from_static(b"\n"))
            .await
            .unwrap();
        let tail = format!("\n{last}\r\n");
        read_until(&mut stream, &mut seen, |seen| {
            contains(seen, tail.as_bytes())
        })
        .await;

        let (snapshot, _) = terminals.attach(id).await.unwrap();
        let kept = counts(&snapshot.bytes);
        let first = kept[0];
        assert!(first > 0, "the scrollback kept every line");
        assert_eq!(kept, (first..=last).collect::<Vec<_>>());
        let start = usize::try_from(snapshot.start).unwrap();
        assert_eq!(
            seen.get(start..start + snapshot.bytes.len()),
            Some(&snapshot.bytes[..]),
            "the snapshot is the stream's bytes from its start"
        );
        terminals.close(id).await.unwrap();
    }

    #[tokio::test]
    async fn a_terminal_record_follows_running_to_exited_with_its_code() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let workspace = WorkspaceId::random();
        let id = terminals
            .start(
                workspace,
                setup.cwd.path(),
                &argv("echo last words; sleep 0.5; exit 3"),
                &[],
            )
            .await
            .unwrap();
        let running = held(&store, setup.me, id).unwrap();
        assert_eq!(running.owner, setup.me);
        assert!(!running.deleted);
        assert_eq!(
            running.body,
            Terminal {
                id,
                workspace,
                state: TerminalState::Running,
                exit_code: None,
            }
        );

        let (_, stream) = terminals.attach(id).await.unwrap();
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        let exited = held(&store, setup.me, id).unwrap();
        assert_eq!(exited.body.exit_code, Some(3));
        assert!(exited.version > running.version);
        assert!(
            !exited.deleted,
            "an exited terminal is kept until it is closed"
        );
        let rest: Vec<_> = tokio::time::timeout(WAIT, stream.collect())
            .await
            .expect("the stream ends once the child has exited");
        assert!(
            rest.iter().all(Result::is_ok),
            "an exit ends the stream with no error: {rest:?}"
        );

        // A daemon started again still shows the final screen, and writes no new record.
        drop(terminals);
        let (terminals, store) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        let (snapshot, _) = terminals.attach(id).await.unwrap();
        assert!(contains(&snapshot.bytes, b"last words"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(held(&store, setup.me, id).unwrap(), exited);

        // Its holder gone too, a daemon started again keeps the exit code it had.
        drop(terminals);
        setup.end_holder(id).await;
        let (terminals, store) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        assert_eq!(held(&store, setup.me, id).unwrap(), exited);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_holder_whose_socket_is_gone_at_restart_is_recorded_exited_and_can_be_closed() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let gone = setup.start(&terminals, "sleep 60").await;
        let stale = setup.start(&terminals, "sleep 60").await;
        drop(terminals);

        // While no daemon runs, one holder ends and takes its socket with it, and the other
        // dies without removing its socket, which no one is then listening on.
        setup.end_holder(gone).await;
        setup.end_holder(stale).await;
        drop(std::os::unix::net::UnixListener::bind(setup.socket(stale)).unwrap());
        assert!(setup.socket(stale).exists());

        let (terminals, _) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        for id in [gone, stale] {
            let record = held(&store, setup.me, id).unwrap();
            assert_eq!(record.body.state, TerminalState::Exited, "{id}");
            assert_eq!(record.body.exit_code, None, "{id}");
            assert!(!record.deleted, "{id}");
        }
        for id in [gone, stale] {
            terminals.close(id).await.unwrap();
            assert!(held(&store, setup.me, id).unwrap().deleted, "{id}");
        }
        assert!(!setup.socket(stale).exists(), "the stale socket is removed");
    }

    /// A running record whose holder left a socket nothing listens on, with a lock file beside
    /// it that no one holds. Gives the terminal, its socket and its lock file.
    fn refusing_terminal(setup: &Setup, store: &Mutex<Store>) -> (TerminalId, PathBuf, PathBuf) {
        let id = put_running(store, setup.me);
        std::fs::create_dir_all(setup.dir()).unwrap();
        let socket = setup.socket(id);
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let lock = lock_file(&socket);
        std::fs::File::create(&lock).unwrap();
        (id, socket, lock)
    }

    fn take_lock(path: &Path, arg: FlockArg) -> Flock<std::fs::File> {
        Flock::lock(std::fs::File::open(path).unwrap(), arg)
            .map_err(|(_, e)| e)
            .unwrap()
    }

    /// A socket that refuses connections while its lock is held is a busy holder, not a gone
    /// one: nothing lets go of it or records an exit until the lock is free.
    #[tokio::test]
    async fn a_refusing_socket_whose_lock_is_held_is_not_taken_for_gone() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let (id, socket, lock_path) = refusing_terminal(&setup, &store);
        let lock = take_lock(&lock_path, FlockArg::LockExclusiveNonblock);

        terminals.reattach_all().await.unwrap();
        let error = terminals.close(id).await.unwrap_err();
        assert!(matches!(error, TerminalError::Holder { .. }), "{error:?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(socket.exists(), "the socket is left");
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
        let record = held(&store, setup.me, id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.state, TerminalState::Running);

        drop(lock);
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(held(&store, setup.me, id).unwrap().body.exit_code, None);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
        assert!(!socket.exists(), "the stale socket is removed");
        assert!(!lock_path.exists(), "its lock file is removed");
    }

    #[tokio::test]
    async fn an_input_a_busy_holder_refuses_to_connect_to_is_not_connected() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let (id, _socket, lock_path) = refusing_terminal(&setup, &store);
        let _lock = take_lock(&lock_path, FlockArg::LockExclusiveNonblock);

        terminals.reattach_all().await.unwrap();
        let error = terminals
            .input(id, Bytes::from_static(b"x"))
            .await
            .unwrap_err();
        assert!(
            matches!(&error, TerminalError::NotConnected { id: h, .. } if *h == id),
            "{error:?}"
        );
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
    }

    /// A lock file that cannot be checked says nothing about its holder, so the refusal is a
    /// failure that is tried again, never a gone holder.
    #[tokio::test]
    async fn a_refusing_socket_whose_lock_cannot_be_checked_is_not_taken_for_gone() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let (id, socket, lock) = refusing_terminal(&setup, &store);
        set_mode(&lock, 0o000);

        terminals.reattach_all().await.unwrap();
        let error = terminals.close(id).await.unwrap_err();
        assert!(matches!(error, TerminalError::Holder { .. }), "{error:?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(socket.exists(), "the socket is left");
        assert!(lock.exists(), "the lock file is left");
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
        let record = held(&store, setup.me, id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.state, TerminalState::Running);

        set_mode(&lock, 0o600);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
        assert!(!socket.exists(), "the stale socket is removed");
        assert!(!lock.exists(), "its lock file is removed");
    }

    /// Only a holder takes its lock exclusively. A shared lock, such as another check of the
    /// same file at the same moment, is no holder.
    #[tokio::test]
    async fn a_shared_lock_beside_a_refusing_socket_is_no_holder() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let (id, socket, lock) = refusing_terminal(&setup, &store);
        let _check = take_lock(&lock, FlockArg::LockSharedNonblock);

        terminals.reattach_all().await.unwrap();
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Exited
        );
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
        assert!(!socket.exists(), "the stale socket is removed");
        assert!(!lock.exists(), "its lock file is removed");
    }

    /// Connects to `socket`, which refuses now, and has a holder serve it again after the first
    /// refusal and before the first retry. The clock is paused, so that order holds however
    /// loaded the machine is.
    async fn connect_as_it_serves_again(
        dir: &Path,
        socket: &Path,
    ) -> Result<UnixStream, Unreachable> {
        let path = socket.to_path_buf();
        let connecting = tokio::spawn(async move { connect(&path).await });
        tokio::time::sleep(BUSY_RETRY / 2).await;
        // Bound beside the socket and renamed over it, so a connect never finds it missing.
        let serving = dir.join("serving.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&serving).unwrap();
        std::fs::rename(&serving, socket).unwrap();
        connecting.await.unwrap()
    }

    /// A running holder whose queue of new connections is full refuses for a moment. The
    /// connection is tried again while its lock is held, so it gets through once the queue
    /// empties rather than failing the request.
    #[tokio::test(start_paused = true)]
    async fn a_busy_holder_that_refuses_is_connected_to_when_it_serves_again() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("t.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let lock_path = lock_file(&socket);
        std::fs::File::create(&lock_path).unwrap();
        let _lock = take_lock(&lock_path, FlockArg::LockExclusiveNonblock);

        let connected = connect_as_it_serves_again(dir.path(), &socket).await;
        assert!(connected.is_ok(), "a busy holder's refusal is tried again");
    }

    /// A holder started before holders kept a lock file has none, so a refusal cannot be told
    /// from a gone holder at once. It is tried again like a busy one before it counts as gone.
    #[tokio::test(start_paused = true)]
    async fn a_holder_with_no_lock_file_that_refuses_is_connected_to_when_it_serves_again() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("t.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());

        let connected = connect_as_it_serves_again(dir.path(), &socket).await;
        assert!(
            connected.is_ok(),
            "a refusal with no lock file is tried again"
        );
    }

    /// The holder and foundryd each name the lock file, so a real holder must hold the file
    /// `lock_file` names. A holder that kept its lock anywhere else would read as gone.
    #[tokio::test]
    async fn a_running_holder_holds_the_lock_file_foundryd_checks() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let lock = lock_file(&setup.socket(id));
        assert_eq!(
            holder_lock(&lock).unwrap(),
            HolderLock::Held,
            "{}",
            lock.display()
        );
    }

    #[tokio::test]
    async fn a_holder_that_ends_while_the_daemon_runs_is_recorded_exited_and_can_be_closed() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        setup.end_holder(id).await;
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        let record = held(&store, setup.me, id).unwrap();
        assert_eq!(record.body.exit_code, None);
        assert!(!record.deleted);
        assert!(
            matches!(terminals.attach(id).await, Err(TerminalError::Gone(gone)) if gone == id),
            "attaching to a terminal whose holder is gone says so"
        );
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    /// A holder that refuses an attach, or refuses part way through the stream, gives the
    /// client its refusal, not an end that reads as an exit or a cut-off to attach again after.
    #[tokio::test]
    async fn a_holder_that_refuses_an_attach_gives_the_refusal() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let id = TerminalId::random();
        // Live with no watcher, so every connection to the stand-in is one of these attaches.
        terminals.inner.insert(
            Terminal {
                id,
                workspace: WorkspaceId::random(),
                state: TerminalState::Running,
                exit_code: None,
            },
            setup.socket(id),
            Draft::unknown(),
        );
        let holder = stand_in(
            setup.socket(id),
            vec![
                (
                    vec![Reply::Refused("version 9 is not supported".into())],
                    true,
                ),
                (
                    vec![
                        Reply::Snapshot {
                            start: 0,
                            bytes: Bytes::from_static(b"kept"),
                        },
                        Reply::Output(Bytes::from_static(b"live")),
                        Reply::Refused("input too large".into()),
                    ],
                    true,
                ),
            ],
        );

        let refused = terminals.attach(id).await.err();
        assert!(
            matches!(
                &refused,
                Some(TerminalError::Refused { id: r, reason }) if *r == id && reason == "version 9 is not supported"
            ),
            "{refused:?}"
        );

        let (snapshot, stream) = terminals.attach(id).await.unwrap();
        assert_eq!(&snapshot.bytes[..], b"kept");
        let items: Vec<_> = tokio::time::timeout(WAIT, stream.collect())
            .await
            .expect("the stream ends after the refusal");
        let [Ok(live), Err(TerminalError::Refused { id: r, reason })] = items.as_slice() else {
            panic!("expected the live bytes then the refusal, got {items:?}");
        };
        assert_eq!(&live[..], b"live");
        assert_eq!((*r, reason.as_str()), (id, "input too large"));
        holder.abort();
    }

    /// A live terminal with no watcher, served by a stand-in bound to its socket, so every
    /// connection to the listener is one the test makes.
    fn live_on_a_stand_in(
        setup: &Setup,
        terminals: &Terminals,
    ) -> (TerminalId, tokio::net::UnixListener) {
        let id = TerminalId::random();
        terminals.inner.insert(
            Terminal {
                id,
                workspace: WorkspaceId::random(),
                state: TerminalState::Running,
                exit_code: None,
            },
            setup.socket(id),
            Draft::unknown(),
        );
        let socket = setup.socket(id);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        (id, tokio::net::UnixListener::bind(&socket).unwrap())
    }

    /// A holder that refuses and closes the connection while the client is still writing its
    /// input gives the client its refusal, not the broken pipe the write ended with.
    #[tokio::test]
    async fn a_refusal_the_holder_sends_as_it_hangs_up_mid_write_is_the_error() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let (id, listener) = live_on_a_stand_in(&setup, &terminals);
        // Refuses once the client has started writing, and closes the connection with the rest
        // of the input unread, so the client's write cannot finish.
        let holder = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut len = [0u8; 4];
            tokio::io::AsyncReadExt::read_exact(&mut stream, &mut len)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                &Reply::Refused("input refused".into()).encode(),
            )
            .await
            .unwrap();
        });

        let flood = Bytes::from(vec![b'x'; MAX_PENDING_INPUT + 1]);
        let error = terminals.input(id, flood).await.unwrap_err();
        assert!(
            matches!(
                &error,
                TerminalError::Refused { id: r, reason } if *r == id && reason == "input refused"
            ),
            "{error:?}"
        );
        holder.await.unwrap();
    }

    /// The real holder reads a whole request before it refuses it, so the write that breaks is
    /// a later one, as the status request after refused input is. The refusal is still the
    /// error, read past the replies the holder sent before it.
    #[tokio::test]
    async fn a_refusal_read_past_earlier_replies_is_the_error_when_a_later_write_breaks() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let (id, listener) = live_on_a_stand_in(&setup, &terminals);
        // Reads the first request whole, answers a status, refuses, and closes with the second
        // request, too large for the socket's buffers, unread.
        let holder = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert!(matches!(
                protocol::read_request(&mut stream).await,
                Ok(Some(Request::Input(_)))
            ));
            for reply in [
                Reply::Status(ChildStatus::Running),
                Reply::Refused("input refused".into()),
            ] {
                tokio::io::AsyncWriteExt::write_all(&mut stream, &reply.encode())
                    .await
                    .unwrap();
            }
        });

        let entry = terminals.inner.entry(id).unwrap();
        let mut stream = entry.connect().await.unwrap();
        let small = Request::Input(Bytes::from_static(b"a"));
        let flood = Request::Input(Bytes::from(vec![b'x'; MAX_PENDING_INPUT]));
        let error = entry
            .ask(&mut stream, &[&small, &flood], Answer::Status)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &error,
                TerminalError::Refused { id: r, reason } if *r == id && reason == "input refused"
            ),
            "{error:?}"
        );
        holder.await.unwrap();
    }

    /// A holder that closes the connection mid-write with no refusal leaves the input an
    /// error, not taken; the next input opens a new connection and reaches the holder.
    #[tokio::test]
    async fn a_holder_that_hangs_up_mid_write_with_no_refusal_is_an_error_and_the_next_input_reconnects()
     {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let (id, listener) = live_on_a_stand_in(&setup, &terminals);
        let holder = tokio::spawn(async move {
            // Closes once the client has started writing, with nothing sent.
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut len = [0u8; 4];
            tokio::io::AsyncReadExt::read_exact(&mut stream, &mut len)
                .await
                .unwrap();
            drop(stream);
            // Takes the next input and its status request, and answers the status.
            let (mut stream, _) = listener.accept().await.unwrap();
            let input = protocol::read_request(&mut stream).await.unwrap();
            assert_eq!(input, Some(Request::Input(Bytes::from_static(b"abc"))));
            let status = protocol::read_request(&mut stream).await.unwrap();
            assert_eq!(status, Some(Request::Status));
            tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                &Reply::Status(ChildStatus::Running).encode(),
            )
            .await
            .unwrap();
            stream
        });

        let flood = Bytes::from(vec![b'x'; MAX_PENDING_INPUT + 1]);
        let error = terminals.input(id, flood).await.unwrap_err();
        assert!(
            matches!(
                &error,
                TerminalError::Holder { id: h, source: protocol::Error::Io(_), .. } if *h == id
            ),
            "{error:?}"
        );
        terminals
            .input(id, Bytes::from_static(b"abc"))
            .await
            .unwrap();
        holder.await.unwrap();
    }

    /// A holder that reports it could not learn the child's exit code (`UNKNOWN_EXIT`) leaves
    /// the record with no exit code, not a made-up one.
    #[tokio::test]
    async fn an_exit_whose_code_the_holder_does_not_know_is_recorded_with_none() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = put_running(&store, setup.me);
        let holder = stand_in(
            setup.socket(id),
            vec![(
                vec![
                    Reply::Snapshot {
                        start: 0,
                        bytes: Bytes::new(),
                    },
                    Reply::Status(ChildStatus::Exited(UNKNOWN_EXIT)),
                ],
                false,
            )],
        );
        terminals.reattach_all().await.unwrap();
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(held(&store, setup.me, id).unwrap().body.exit_code, None);
        holder.abort();
    }

    /// A store that fails part way through `reattach_all` stops it with that error. Run again
    /// once the store takes writes, it finishes the rest, leaves alone what it already made
    /// live, and a further run writes nothing new.
    #[tokio::test]
    async fn reattach_all_stopped_by_the_store_finishes_when_run_again() {
        let setup = Setup::new();
        let (first, store) = setup.daemon();
        let live = setup.start(&first, "sleep 60").await;
        drop(first);
        // Running records with no holder, written after the live one, so they come after it.
        let gone = [put_running(&store, setup.me), put_running(&store, setup.me)];
        let running = held(&store, setup.me, live).unwrap();

        let (terminals, store) = setup.daemon();
        store.lock().unwrap().refuse_writes(true);
        let error = terminals.reattach_all().await.unwrap_err();
        assert!(matches!(error, TerminalError::Store(_)), "{error:?}");
        let watched = terminals
            .inner
            .entry(live)
            .expect("the terminal before the failure is live");
        // A run again skips a terminal already live, so it keeps one entry and one watcher.
        let kept = |id, entry: &Arc<Entry>| {
            let now = terminals.inner.entry(id).unwrap();
            assert!(Arc::ptr_eq(&now, entry), "{id} was made live again");
        };
        for id in gone {
            assert!(terminals.inner.entry(id).is_err(), "{id} was made live");
            assert_eq!(
                held(&store, setup.me, id).unwrap().body.state,
                TerminalState::Running,
                "{id}"
            );
        }

        store.lock().unwrap().refuse_writes(false);
        terminals.reattach_all().await.unwrap();
        let exited = gone.map(|id| {
            let record = held(&store, setup.me, id).unwrap();
            assert_eq!(record.body.state, TerminalState::Exited, "{id}");
            assert_eq!(record.body.exit_code, None, "{id}");
            assert!(!record.deleted, "{id}");
            record
        });
        assert_eq!(held(&store, setup.me, live).unwrap(), running);
        kept(live, &watched);
        let ended = gone.map(|id| terminals.inner.entry(id).unwrap());

        terminals.reattach_all().await.unwrap();
        for (id, record) in gone.into_iter().zip(exited) {
            assert_eq!(held(&store, setup.me, id).unwrap(), record, "{id}");
        }
        assert_eq!(held(&store, setup.me, live).unwrap(), running);
        kept(live, &watched);
        for (id, entry) in gone.into_iter().zip(&ended) {
            kept(id, entry);
        }

        for id in [live, gone[0], gone[1]] {
            terminals.close(id).await.unwrap();
            assert!(held(&store, setup.me, id).unwrap().deleted, "{id}");
        }
    }

    #[tokio::test]
    async fn input_and_resize_reach_the_child_in_order() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let id = setup
            .start(
                &terminals,
                "stty -echo; read a; read b; echo \"got $a $b\"; stty size; sleep 60",
            )
            .await;
        let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
        let mut seen = snapshot.bytes.to_vec();
        terminals.resize(id, 101, 41).await.unwrap();
        for part in ["on", "e\n", "two", "\n"] {
            terminals
                .input(id, Bytes::copy_from_slice(part.as_bytes()))
                .await
                .unwrap();
        }
        read_until(&mut stream, &mut seen, |seen| contains(seen, b"41 101")).await;
        assert!(
            contains(&seen, b"got one two"),
            "{:?}",
            String::from_utf8_lossy(&seen)
        );
        terminals.close(id).await.unwrap();
    }

    /// The holder refuses input that would take what the child has not read over its limit.
    /// That input is an error here, not lost in silence, and later input still reaches it.
    #[tokio::test]
    async fn input_the_holder_refuses_is_an_error_and_later_input_still_arrives() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let id = setup
            .start(
                &terminals,
                "stty -echo; sleep 1; read -r line; echo \"read ${#line}\"; sleep 60",
            )
            .await;
        let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
        let mut seen = snapshot.bytes.to_vec();
        let flood = Bytes::from(vec![b'x'; MAX_PENDING_INPUT + 1]);
        let error = terminals.input(id, flood).await.unwrap_err();
        assert!(
            matches!(error, TerminalError::Refused { id: refused, .. } if refused == id),
            "{error:?}"
        );
        terminals
            .input(id, Bytes::from_static(b"abc\n"))
            .await
            .unwrap();
        read_until(&mut stream, &mut seen, |seen| contains(seen, b"read 3")).await;
        terminals.close(id).await.unwrap();
        until("the holder's socket to go", || !setup.socket(id).exists()).await;
    }

    /// A client too slow for the output is cut off by the holder. Its stream says so with an
    /// error, which an exit never gives, so the caller knows to attach again.
    #[tokio::test]
    async fn a_client_cut_off_for_falling_behind_gets_an_error_not_an_end() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup
            .start(
                &terminals,
                "head -c 30000000 /dev/zero | tr '\\0' x; sleep 60",
            )
            .await;
        let (_, stream) = terminals.attach(id).await.unwrap();
        // Not reading lets this client's backlog in the holder pass its limit.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let items: Vec<_> = tokio::time::timeout(WAIT, stream.collect())
            .await
            .expect("the stream ends once the holder cuts the client off");
        let (last, before) = items.split_last().expect("some output arrived");
        assert!(before.iter().all(Result::is_ok));
        assert!(
            matches!(last, Err(TerminalError::Detached(cut)) if *cut == id),
            "{last:?}"
        );
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Running
        );
        terminals.close(id).await.unwrap();
    }

    /// What the child of a terminal started with `env` sees in `TERM` and `COLORTERM`.
    async fn colour_vars(env: &[(String, String)]) -> String {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let id = terminals
            .start(
                WorkspaceId::random(),
                setup.cwd.path(),
                &argv("echo \"[TERM=$TERM] [COLORTERM=$COLORTERM] [end]\"; sleep 60"),
                env,
            )
            .await
            .unwrap();
        let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
        let mut seen = snapshot.bytes.to_vec();
        read_until(&mut stream, &mut seen, |seen| contains(seen, b"[end]")).await;
        terminals.close(id).await.unwrap();
        String::from_utf8_lossy(&seen).into_owned()
    }

    /// The daemon under launchd has no `TERM`, so the terminal names a colour one itself.
    #[tokio::test]
    async fn a_terminal_starts_as_a_colour_terminal() {
        let seen = colour_vars(&[]).await;
        assert!(seen.contains("[TERM=xterm-256color]"), "{seen:?}");
        assert!(seen.contains("[COLORTERM=truecolor]"), "{seen:?}");
    }

    #[tokio::test]
    async fn the_callers_term_wins_over_the_colour_default() {
        let seen = colour_vars(&[("TERM".to_string(), "vt100".to_string())]).await;
        assert!(seen.contains("[TERM=vt100]"), "{seen:?}");
        assert!(seen.contains("[COLORTERM=truecolor]"), "{seen:?}");
    }

    /// Whatever the test process's own `TERM`, a caller's variable replaces its default rather
    /// than sitting beside it.
    #[test]
    fn colour_env_adds_only_the_defaults_the_caller_does_not_name() {
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            colour_env(&[]),
            vec![
                pair("TERM", "xterm-256color"),
                pair("COLORTERM", "truecolor")
            ]
        );
        assert_eq!(
            colour_env(&[pair("TERM", "vt100"), pair("FOUNDRY_TEST_VALUE", "kept")]),
            vec![
                pair("COLORTERM", "truecolor"),
                pair("TERM", "vt100"),
                pair("FOUNDRY_TEST_VALUE", "kept"),
            ]
        );
    }

    #[tokio::test]
    async fn the_child_gets_the_env_and_the_env_file_is_gone() {
        let setup = Setup::new();
        let (terminals, _) = setup.daemon();
        let env = [("FOUNDRY_TEST_VALUE".to_string(), "from the env".to_string())];
        let id = terminals
            .start(
                WorkspaceId::random(),
                setup.cwd.path(),
                &argv("echo \"[$FOUNDRY_TEST_VALUE] $(pwd)\"; sleep 60"),
                &env,
            )
            .await
            .unwrap();
        let (snapshot, mut stream) = terminals.attach(id).await.unwrap();
        let mut seen = snapshot.bytes.to_vec();
        let cwd = setup.cwd.path().canonicalize().unwrap();
        read_until(&mut stream, &mut seen, |seen| {
            contains(seen, cwd.to_string_lossy().as_bytes())
        })
        .await;
        assert!(
            contains(&seen, b"[from the env]"),
            "{:?}",
            String::from_utf8_lossy(&seen)
        );
        assert_eq!(
            setup.left(),
            vec![format!("{id}.lock"), format!("{id}.sock")],
            "only the socket and its holder's lock are left"
        );
        let mode = std::fs::metadata(setup.dir()).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o777,
            0o700,
            "the terminals directory is this user's only"
        );
        terminals.close(id).await.unwrap();
    }

    #[tokio::test]
    async fn close_ends_the_holder_and_deletes_the_record() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        terminals.close(id).await.unwrap();
        let record = held(&store, setup.me, id).unwrap();
        assert!(record.deleted);
        assert!(
            !setup.socket(id).exists(),
            "close waits for the holder to end"
        );
        assert!(matches!(
            terminals.attach(id).await,
            Err(TerminalError::Unknown(gone)) if gone == id
        ));
        assert!(matches!(
            terminals.input(id, Bytes::from_static(b"x")).await,
            Err(TerminalError::Unknown(_))
        ));
        assert!(matches!(
            terminals.close(id).await,
            Err(TerminalError::Unknown(_))
        ));

        // A daemon started again does not bring a closed terminal back.
        drop(terminals);
        let (terminals, store) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        assert_eq!(held(&store, setup.me, id).unwrap(), record);
        assert!(matches!(
            terminals.attach(id).await,
            Err(TerminalError::Unknown(_))
        ));
    }

    #[tokio::test]
    async fn a_live_terminal_has_a_files_folder_that_goes_with_its_close() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let files = terminals.files(id).unwrap();
        assert_eq!(files, setup.dir().join(format!("{id}.files")));
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("shot.png"), b"png").unwrap();

        terminals.close(id).await.unwrap();
        assert!(!files.exists(), "the files are removed with the terminal");
        assert!(matches!(
            terminals.files(id),
            Err(TerminalError::Unknown(gone)) if gone == id
        ));
    }

    #[tokio::test]
    async fn a_file_kept_after_its_terminal_closed_is_refused_and_leaves_no_folder() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        // Looked up while the terminal is live, as an upload does before its body arrives.
        let files = terminals.files(id).unwrap();
        terminals.close(id).await.unwrap();

        let kept = terminals
            .keep_file(
                id,
                blocking(|folder| {
                    std::fs::create_dir_all(folder)?;
                    std::fs::write(folder.join("shot.png"), b"png")?;
                    Ok(folder.join("shot.png"))
                }),
            )
            .await;
        assert!(matches!(kept, Err(TerminalError::Unknown(gone)) if gone == id));
        assert!(
            !files.exists(),
            "a closed terminal's folder is not made again"
        );
    }

    #[tokio::test]
    async fn a_close_waits_for_a_file_being_kept_and_removes_it_with_the_folder() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let terminals = Arc::new(terminals);
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let keeping = tokio::spawn({
            let terminals = terminals.clone();
            async move {
                terminals
                    .keep_file(
                        id,
                        blocking(move |folder| {
                            started_tx.send(()).unwrap();
                            go_rx.recv().unwrap();
                            std::fs::create_dir_all(folder)?;
                            std::fs::write(folder.join("shot.png"), b"png")?;
                            Ok(folder.join("shot.png"))
                        }),
                    )
                    .await
            }
        });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        let closing = tokio::spawn({
            let terminals = terminals.clone();
            async move { terminals.close(id).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!closing.is_finished(), "the close waits for the file");

        go_tx.send(()).unwrap();
        let kept = keeping.await.unwrap().unwrap().unwrap();
        closing.await.unwrap().unwrap();
        assert!(!kept.exists(), "the file goes with the terminal");
        assert!(!terminals.inner.files(id).exists());
    }

    #[tokio::test]
    async fn a_close_waits_for_a_file_whose_caller_went_away_and_removes_it_with_the_folder() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let terminals = Arc::new(terminals);
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (wrote_tx, wrote_rx) = std::sync::mpsc::channel::<PathBuf>();
        let keeping = tokio::spawn({
            let terminals = terminals.clone();
            async move {
                terminals
                    .keep_file(
                        id,
                        blocking(move |folder| {
                            started_tx.send(()).unwrap();
                            go_rx.recv().unwrap();
                            std::fs::create_dir_all(folder)?;
                            std::fs::write(folder.join("shot.png"), b"png")?;
                            wrote_tx.send(folder.join("shot.png")).unwrap();
                            Ok(folder.join("shot.png"))
                        }),
                    )
                    .await
            }
        });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        // The upload's client hangs up: its handler is dropped while the write goes on.
        keeping.abort();
        let closing = tokio::spawn({
            let terminals = terminals.clone();
            async move { terminals.close(id).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!closing.is_finished(), "the close waits for the write");

        go_tx.send(()).unwrap();
        closing.await.unwrap().unwrap();
        let written = tokio::task::spawn_blocking(move || wrote_rx.recv().unwrap())
            .await
            .unwrap();
        assert!(!written.exists(), "the file goes with the terminal");
        assert!(!terminals.inner.files(id).exists());
    }

    #[tokio::test]
    async fn a_file_that_waited_behind_a_close_is_refused_and_leaves_no_folder() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let terminals = Arc::new(terminals);
        // Held here so the close and then the write queue up behind it, in that order.
        let entry = terminals.inner.entry(id).unwrap();
        let held = entry.body.lock().await;
        let closing = tokio::spawn({
            let terminals = terminals.clone();
            async move { terminals.close(id).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let keeping = tokio::spawn({
            let terminals = terminals.clone();
            async move {
                terminals
                    .keep_file(
                        id,
                        blocking(|folder| {
                            std::fs::create_dir_all(folder)?;
                            Ok(folder.join("late.png"))
                        }),
                    )
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!closing.is_finished() && !keeping.is_finished());

        drop(held);
        closing.await.unwrap().unwrap();
        let kept = keeping.await.unwrap();
        assert!(matches!(kept, Err(TerminalError::Unknown(gone)) if gone == id));
        assert!(!terminals.inner.files(id).exists());
    }

    /// The caller of `start` going away, as an HTTP handler does when its client hangs up,
    /// leaves the terminal started and live, not running with nothing attached to it.
    #[tokio::test]
    async fn a_start_whose_caller_goes_away_still_finishes() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let sleep = argv("sleep 60");
        let started = terminals.start(WorkspaceId::random(), setup.cwd.path(), &sleep, &[]);
        // Polled until the holder is being started, then dropped.
        let _ = tokio::time::timeout(Duration::from_millis(5), started).await;
        let mut records = Vec::new();
        until("the start's record", || {
            records = store.lock().unwrap().since(setup.me, 0).unwrap();
            !records.is_empty()
        })
        .await;
        let [AnyRecord::Terminal(record)] = records.as_slice() else {
            panic!("expected one terminal record, got {records:?}");
        };
        let id = record.body.id;
        until("the holder's socket", || setup.socket(id).exists()).await;
        until("the terminal to be live", || {
            terminals.inner.entry(id).is_ok()
        })
        .await;
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_command_that_cannot_start_is_an_error_and_leaves_no_live_record() {
        let setup = Setup::new();
        let secret = "sk-not-for-any-message";
        let env = [("ANTHROPIC_AUTH_TOKEN".to_string(), secret.to_string())];
        for (holder, argv, says) in [
            (
                holder(),
                vec!["/no/such/program".to_string()],
                "/no/such/program",
            ),
            (
                PathBuf::from("/no/such/foundry-holder"),
                argv("true"),
                "/no/such/foundry-holder",
            ),
        ] {
            let (terminals, store) = setup.daemon_with(holder);
            let error = terminals
                .start(WorkspaceId::random(), setup.cwd.path(), &argv, &env)
                .await
                .unwrap_err();
            let TerminalError::Start { id, ref reason } = error else {
                panic!("expected a start error, got {error:?}");
            };
            assert!(reason.contains(says), "{reason}");
            assert!(!error.to_string().contains(secret), "{error}");
            assert!(held(&store, setup.me, id).unwrap().deleted);
            assert!(terminals.inner.entry(id).is_err(), "nothing is left live");
            assert!(setup.left().is_empty(), "left behind: {:?}", setup.left());
        }
    }

    /// An env file a daemon that stopped part way through `start` left behind may hold
    /// secrets. The next daemon removes it before it starts anything.
    #[tokio::test]
    async fn reattach_all_removes_env_files_left_behind() {
        let setup = Setup::new();
        std::fs::create_dir_all(setup.dir()).unwrap();
        let left = setup.dir().join(format!("{}.env", TerminalId::random()));
        std::fs::write(&left, br#"{"ANTHROPIC_AUTH_TOKEN":"sk-left"}"#).unwrap();
        let (terminals, _) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        assert!(!left.exists());
    }

    /// The holder cuts the watcher off, then refuses it, then reports the exit. The watcher
    /// attaches again after each and records the exit code, not an exit at the first drop.
    #[tokio::test]
    async fn the_watcher_attaches_again_after_the_holder_drops_or_refuses_it() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = put_running(&store, setup.me);
        let snapshot = || Reply::Snapshot {
            start: 0,
            bytes: Bytes::new(),
        };
        let holder = stand_in(
            setup.socket(id),
            vec![
                (vec![snapshot()], true),
                (
                    vec![Reply::Refused("version 9 is not supported".into())],
                    true,
                ),
                (
                    vec![snapshot(), Reply::Status(ChildStatus::Exited(5))],
                    false,
                ),
            ],
        );
        terminals.reattach_all().await.unwrap();
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(held(&store, setup.me, id).unwrap().body.exit_code, Some(5));
        holder.abort();
    }

    #[tokio::test]
    async fn a_close_that_never_connected_or_was_refused_did_not_reach_the_holder() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let (unconnected, _socket, lock_path) = refusing_terminal(&setup, &store);
        let _lock = take_lock(&lock_path, FlockArg::LockExclusiveNonblock);
        let refused = put_running(&store, setup.me);
        let holder = stand_in(
            setup.socket(refused),
            vec![(vec![Reply::Refused("not now".into())], true); 8],
        );
        terminals.reattach_all().await.unwrap();
        for id in [unconnected, refused] {
            let error = terminals.close(id).await.unwrap_err();
            assert!(!error.may_have_reached_the_holder(), "{error:?}");
        }
        holder.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_close_that_is_not_answered_in_time_may_have_reached_the_holder() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = put_running(&store, setup.me);
        let holder = stand_in(setup.socket(id), vec![]);
        terminals.reattach_all().await.unwrap();
        let error = terminals.close(id).await.unwrap_err();
        assert!(error.may_have_reached_the_holder(), "{error:?}");
        holder.abort();
    }

    /// A holder that takes a request and never answers fails it in bounded time, rather than
    /// holding the caller or the terminal's control connection for ever.
    #[tokio::test(start_paused = true)]
    async fn a_holder_that_does_not_answer_fails_attach_input_and_close_in_time() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = put_running(&store, setup.me);
        let holder = stand_in(setup.socket(id), vec![]);
        terminals.reattach_all().await.unwrap();
        let attached = tokio::time::timeout(WAIT, terminals.attach(id))
            .await
            .expect("attach gives up before the test does");
        let Err(TerminalError::Holder {
            source: protocol::Error::Io(e),
            ..
        }) = attached
        else {
            panic!("expected attach to time out, got {:?}", attached.err());
        };
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        for result in [
            terminals.input(id, Bytes::from_static(b"x")).await,
            terminals.close(id).await,
        ] {
            let Err(TerminalError::Holder {
                source: protocol::Error::Io(e),
                ..
            }) = result
            else {
                panic!("expected the holder to time out, got {result:?}");
            };
            assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        }
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
        holder.abort();
    }

    /// The caller of `close` going away leaves the terminal closed, not half closed.
    #[tokio::test]
    async fn a_close_whose_caller_goes_away_still_finishes() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let _ = tokio::time::timeout(Duration::from_millis(1), terminals.close(id)).await;
        until("the record to be deleted and the terminal let go", || {
            held(&store, setup.me, id).unwrap().deleted && terminals.inner.entry(id).is_err()
        })
        .await;
    }

    /// The watcher's exit write waits for a busy store while the terminal is closed. Close
    /// waits for that write, so its deleted record is the newest and the terminal stays closed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[expect(
        clippy::await_holding_lock,
        reason = "the test holds the store to keep the exit write waiting"
    )]
    async fn close_waits_for_an_exit_write_in_flight_so_its_deleted_record_is_newest() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "stty -echo; read x; exit 2").await;
        let busy = store.lock().unwrap();
        terminals
            .input(id, Bytes::from_static(b"\n"))
            .await
            .unwrap();
        // The child exits and the watcher's write of it waits for the store.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let closing = tokio::spawn(terminals.inner.clone().close(id));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            terminals.inner.entry(id).is_ok(),
            "close lets the terminal go before the exit write in flight is done"
        );
        drop(busy);
        closing.await.unwrap().unwrap();
        let newest = held(&store, setup.me, id).unwrap();
        assert!(newest.deleted, "{newest:?}");
        assert_eq!(newest.body.exit_code, Some(2));
    }

    /// An exit the store could not take is written once it can, not dropped.
    #[tokio::test]
    async fn an_exit_the_store_could_not_record_is_recorded_once_it_can() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "stty -echo; read x; exit 4").await;
        // The store refuses every write.
        store.lock().unwrap().refuse_writes(true);
        terminals
            .input(id, Bytes::from_static(b"\n"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Running
        );
        store.lock().unwrap().refuse_writes(false);
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(held(&store, setup.me, id).unwrap().body.exit_code, Some(4));
        terminals.close(id).await.unwrap();
    }

    /// A close whose record the store could not take leaves the terminal live, so the close
    /// can be tried again.
    #[tokio::test]
    async fn a_close_the_store_could_not_record_can_be_tried_again() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        store.lock().unwrap().refuse_writes(true);
        let error = terminals.close(id).await.unwrap_err();
        assert!(matches!(error, TerminalError::Store(_)), "{error:?}");
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
        store.lock().unwrap().refuse_writes(false);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    /// A start that fails while the store cannot take the failure still says why it failed,
    /// and leaves a terminal that can be closed rather than a running record nothing reaches.
    #[tokio::test]
    async fn a_failed_start_the_store_could_not_record_can_still_be_closed() {
        let setup = Setup::new();
        // A holder that says it is up, waits while the store is made to refuse writes, then
        // fails.
        let marks = tempfile::tempdir().unwrap();
        let (forked, go) = (marks.path().join("forked"), marks.path().join("go"));
        let fake = setup.cwd.path().join("fake-holder");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\n\
                 echo 'foundry-holder: no pty' >&2\nexit 1\n",
                forked.display(),
                go.display()
            ),
        )
        .unwrap();
        set_mode(&fake, 0o755);
        let (terminals, store) = setup.daemon_with(fake);
        let refuse = async {
            until("the holder to start", || forked.exists()).await;
            store.lock().unwrap().refuse_writes(true);
            std::fs::write(&go, "").unwrap();
        };
        let command = argv("true");
        let (started, ()) = tokio::join!(
            terminals.start(WorkspaceId::random(), setup.cwd.path(), &command, &[]),
            refuse,
        );
        let error = started.unwrap_err();
        let TerminalError::Start { id, ref reason } = error else {
            panic!("expected a start error, got {error:?}");
        };
        assert_eq!(reason, "no pty");
        store.lock().unwrap().refuse_writes(false);
        // Once the store takes writes again, the record says what happened.
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        let record = held(&store, setup.me, id).unwrap();
        assert_eq!(record.body.exit_code, None);
        assert!(!record.deleted);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    /// Writes a fake holder that runs `script` and then hangs, as a starter that never exits
    /// would. It touches `forked` once `script` is done. `$2` in the script is the socket.
    fn hanging_holder(setup: &Setup, script: &str, forked: &Path) -> PathBuf {
        let fake = setup.cwd.path().join("fake-holder");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\n{script}\ntouch '{}'\nsleep 600\n",
                forked.display()
            ),
        )
        .unwrap();
        set_mode(&fake, 0o755);
        fake
    }

    /// Starts a terminal whose fake holder is `fake`, running a paused clock forward only once
    /// `forked` exists: paused time jumps ahead whenever the runtime is idle, so this lets the
    /// start's time limit run out only after the fake has done its part. Real time resumes
    /// after, so a real holder answers in time.
    async fn start_past_the_limit(
        terminals: &Terminals,
        setup: &Setup,
        forked: PathBuf,
        env: &[(String, String)],
    ) -> Result<TerminalId, TerminalError> {
        let busy = tokio::spawn(async move {
            while !forked.exists() {
                tokio::task::yield_now().await;
            }
        });
        let started = tokio::time::timeout(
            WAIT * 10,
            terminals.start(WorkspaceId::random(), setup.cwd.path(), &argv("true"), env),
        )
        .await
        .expect("start gives up before the test does");
        busy.abort();
        tokio::time::resume();
        started
    }

    /// A start whose holder does not serve its socket in time fails in bounded time, and the
    /// process it ran is killed. The env file goes, and no record or live terminal is left.
    #[tokio::test(start_paused = true)]
    async fn a_holder_not_serving_when_the_time_limit_runs_out_fails_the_start_and_is_killed() {
        let setup = Setup::new();
        let (forked, late) = (
            setup.cwd.path().join("forked"),
            setup.cwd.path().join("late"),
        );
        let fake = hanging_holder(&setup, "", &forked);
        // The fake makes `late` a second after it is ready to hang, unless it is killed.
        std::fs::write(
            &fake,
            std::fs::read_to_string(&fake).unwrap().replace(
                "sleep 600",
                &format!("sleep 1\ntouch '{}'\nsleep 600", late.display()),
            ),
        )
        .unwrap();
        let (terminals, store) = setup.daemon_with(fake);
        let env = [("ANTHROPIC_AUTH_TOKEN".to_string(), "sk-hung".to_string())];
        let error = start_past_the_limit(&terminals, &setup, forked, &env)
            .await
            .unwrap_err();
        let TerminalError::Start { id, ref reason } = error else {
            panic!("expected a start error, got {error:?}");
        };
        assert!(reason.contains("did not start within"), "{reason}");
        assert!(!error.to_string().contains("sk-hung"), "{error}");
        let record = held(&store, setup.me, id).unwrap();
        assert!(record.deleted, "{record:?}");
        assert!(terminals.inner.entry(id).is_err(), "nothing is left live");
        assert!(setup.left().is_empty(), "left behind: {:?}", setup.left());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!late.exists(), "the process run was left running");
    }

    /// A holder already serving its socket when the time limit runs out, with the process that
    /// started it not yet done, is a started terminal: the start says so, and it is watched.
    #[tokio::test(start_paused = true)]
    async fn a_holder_serving_when_the_time_limit_runs_out_is_a_started_terminal() {
        let setup = Setup::new();
        let forked = setup.cwd.path().join("forked");
        let fake = hanging_holder(
            &setup,
            &format!(
                "echo '{{}}' > \"$2.own-env\"\n\
                 '{}' --socket \"$2\" --cwd /tmp --env-file \"$2.own-env\" -- sleep 60",
                holder().display()
            ),
            &forked,
        );
        let (terminals, store) = setup.daemon_with(fake);
        let id = start_past_the_limit(&terminals, &setup, forked, &[])
            .await
            .unwrap();
        let record = held(&store, setup.me, id).unwrap();
        assert_eq!(record.body.state, TerminalState::Running);
        assert!(!record.deleted);
        assert_eq!(
            setup.left(),
            vec![format!("{id}.lock"), format!("{id}.sock")],
            "only the socket and its holder's lock are left"
        );
        let (snapshot, _) = terminals.attach(id).await.unwrap();
        assert_eq!(snapshot.start, 0, "the holder that came up is attached to");
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
        assert!(!setup.socket(id).exists(), "the close ended the holder");
    }

    /// A close that cannot reach a holder whose socket is there, for a reason other than the
    /// holder being gone, fails and keeps the terminal, rather than letting go of a holder
    /// that still runs.
    #[tokio::test]
    async fn a_close_that_cannot_reach_a_running_holder_keeps_the_terminal() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        // Connecting needs write permission on the socket, so this is refused, not gone.
        set_mode(&setup.socket(id), 0o000);
        let error = terminals.close(id).await.unwrap_err();
        assert!(matches!(error, TerminalError::Holder { .. }), "{error:?}");
        assert!(terminals.inner.entry(id).is_ok(), "the terminal stays live");
        let record = held(&store, setup.me, id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.state, TerminalState::Running);
        set_mode(&setup.socket(id), 0o600);
        terminals.close(id).await.unwrap();
        assert!(held(&store, setup.me, id).unwrap().deleted);
        assert!(!setup.socket(id).exists());
    }

    /// A start whose first record the store cannot take launches nothing, so no holder runs
    /// that no record points to.
    #[tokio::test]
    async fn a_start_the_store_cannot_record_launches_nothing() {
        let setup = Setup::new();
        std::fs::create_dir_all(setup.dir()).unwrap();
        let (terminals, store) = setup.daemon();
        store.lock().unwrap().refuse_writes(true);
        let error = terminals
            .start(
                WorkspaceId::random(),
                setup.cwd.path(),
                &argv("sleep 60"),
                &[],
            )
            .await
            .unwrap_err();
        assert!(matches!(error, TerminalError::Store(_)), "{error:?}");
        store.lock().unwrap().refuse_writes(false);
        assert!(setup.left().is_empty(), "left behind: {:?}", setup.left());
        assert!(store.lock().unwrap().since(setup.me, 0).unwrap().is_empty());
        assert!(lock(&terminals.inner.live).is_empty());
    }

    /// Dropping a `Terminals` while its runtime runs on, as a daemon replaced in process would,
    /// stops its watchers: an exit after the drop is left for the next `reattach_all`.
    #[tokio::test]
    async fn dropping_terminals_stops_its_watchers() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        drop(terminals);
        setup.end_holder(id).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Running
        );
        let (terminals, store) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Exited
        );
    }

    /// Typing into a terminal whose child has exited is no error: the holder drops the input,
    /// as a finished terminal does.
    #[tokio::test]
    async fn input_to_a_child_that_has_exited_is_dropped_with_no_error() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "exit 0").await;
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        terminals.input(id, Bytes::from_static(b"x")).await.unwrap();
        terminals.resize(id, 100, 30).await.unwrap();
        terminals.close(id).await.unwrap();
    }

    /// A socket the watcher cannot connect to for a reason other than the holder being gone
    /// is tried again, not taken for an exit.
    #[tokio::test]
    async fn a_watcher_that_cannot_connect_for_now_tries_again() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = put_running(&store, setup.me);
        let holder = stand_in(
            setup.socket(id),
            vec![(
                vec![
                    Reply::Snapshot {
                        start: 0,
                        bytes: Bytes::new(),
                    },
                    Reply::Status(ChildStatus::Exited(6)),
                ],
                false,
            )],
        );
        // Connecting needs write permission on the socket, so this is refused, not gone.
        set_mode(&setup.socket(id), 0o000);
        terminals.reattach_all().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            held(&store, setup.me, id).unwrap().body.state,
            TerminalState::Running
        );
        set_mode(&setup.socket(id), 0o600);
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(held(&store, setup.me, id).unwrap().body.exit_code, Some(6));
        holder.abort();
    }

    /// Two closes at once: one closes the terminal and the other finds it already closed.
    #[tokio::test]
    async fn of_two_closes_at_once_one_closes_and_the_other_is_unknown() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup.start(&terminals, "sleep 60").await;
        let (first, second) = tokio::join!(terminals.close(id), terminals.close(id));
        let results = [first, second];
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        assert!(
            results
                .iter()
                .any(|r| matches!(r, Err(TerminalError::Unknown(gone)) if *gone == id)),
            "{results:?}"
        );
        assert!(held(&store, setup.me, id).unwrap().deleted);
    }

    /// The terminal's tail once `done` holds for it.
    async fn tail_until(
        terminals: &Terminals,
        id: TerminalId,
        max_bytes: usize,
        done: impl Fn(&str) -> bool,
    ) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let tail = terminals.tail(id, max_bytes).await.unwrap();
            if done(&tail) {
                return tail;
            }
            assert!(Instant::now() < deadline, "timed out; tail: {tail:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn the_tail_of_coloured_output_has_no_escape_byte() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup
            .start(
                &terminals,
                r"printf '\033[1;31mred\033[0m \033]0;title\007plain\000text\n'; sleep 60",
            )
            .await;
        let tail = tail_until(&terminals, id, 64 * 1024, |tail| tail.contains("plaintext")).await;
        assert!(tail.contains("red plaintext"), "{tail:?}");
        assert!(!tail.contains('\u{1b}'), "an escape byte is left: {tail:?}");
        assert!(!tail.contains('\0'), "a NUL byte is left: {tail:?}");
        assert!(!tail.contains("title"), "a window title is left: {tail:?}");
    }

    #[tokio::test]
    async fn two_megabytes_of_output_give_at_most_64_kb_ending_with_the_last_line() {
        const MAX: usize = 64 * 1024;
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let line = "0123456789".repeat(10);
        let id = setup
            .start(
                &terminals,
                &format!("yes {line} | head -n 21000; echo the last line; sleep 60"),
            )
            .await;
        let tail = tail_until(&terminals, id, MAX, |tail| {
            tail.trim_end().ends_with("the last line")
        })
        .await;
        assert!(tail.len() <= MAX, "{} bytes", tail.len());
        assert!(
            tail.len() > MAX - line.len() - 2,
            "the tail is cut short: {} bytes",
            tail.len()
        );
        assert!(!tail.contains('\r'), "a carriage return is left");
    }

    #[tokio::test]
    async fn a_multi_byte_character_at_the_cut_is_not_split() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = setup.start(&terminals, "printf '€€€€\\n'; sleep 60").await;
        tail_until(&terminals, id, 64, |tail| tail == "€€€€\n").await;
        // "€€€€\n" is 13 bytes, a character starting at each of 0, 3, 6 and 9: the last 8 start
        // inside the second, which is left out whole.
        assert_eq!(terminals.tail(id, 8).await.unwrap(), "€€\n");
        assert_eq!(terminals.tail(id, 9).await.unwrap(), "€€\n");
        assert_eq!(terminals.tail(id, 10).await.unwrap(), "€€€\n");
        assert_eq!(terminals.tail(id, 3).await.unwrap(), "\n");
        assert_eq!(terminals.tail(id, 0).await.unwrap(), "");
    }

    #[tokio::test]
    async fn an_exited_terminal_still_answers_with_its_tail() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        let id = setup
            .start(&terminals, "echo first; echo final words; exit 4")
            .await;
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        assert_eq!(
            terminals.tail(id, 1024).await.unwrap(),
            "first\nfinal words\n"
        );

        // And after a restart of the daemon.
        drop(terminals);
        let (terminals, _store) = setup.daemon();
        terminals.reattach_all().await.unwrap();
        assert_eq!(
            terminals.tail(id, 1024).await.unwrap(),
            "first\nfinal words\n"
        );
    }

    /// A gate's setup, `SETUP_LIMITED`, started in a real holder's terminal as `sh()` in
    /// `workspaces/mod.rs` starts it, prints no job-control notice of its own shell, whichever
    /// shell that is: macOS's `/bin/sh` is bash, which stands in for it where there is one.
    #[tokio::test]
    async fn a_setup_that_fails_leaves_the_commands_lines_and_no_shell_notice_in_the_tail() {
        for shell in ["/bin/sh", "bash"] {
            if shell == "bash"
                && std::process::Command::new("bash")
                    .arg("-c")
                    .arg(":")
                    .output()
                    .is_err()
            {
                continue;
            }
            let setup = Setup::new();
            let (terminals, store) = setup.daemon();
            let command =
                "echo one; echo 'test tests::example ... FAILED'; echo to-stderr >&2; exit 100";
            let argv = vec![
                shell.to_string(),
                "-c".into(),
                crate::workspaces::setup_limited().into(),
                "setup".into(),
                "1800".into(),
                command.into(),
            ];
            let id = terminals
                .start(WorkspaceId::random(), setup.cwd.path(), &argv, &[])
                .await
                .unwrap();
            until("the record to say exited", || {
                held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
            })
            .await;
            let tail = terminals.tail(id, 64 * 1024).await.unwrap();
            assert!(
                tail.contains("test tests::example ... FAILED\n"),
                "{shell}: {tail:?}"
            );
            assert!(tail.contains("to-stderr\n"), "{shell}: {tail:?}");
            assert!(
                tail.contains(&format!("setup failed: {command} exited 100\n")),
                "{shell}: {tail:?}"
            );
            assert!(!tail.contains("Killed"), "{shell}: {tail:?}");
            assert!(!tail.contains("sleep \"$limit\""), "{shell}: {tail:?}");
        }
    }

    /// A failed setup's tail keeps the end of a command's output that is longer than the
    /// holder keeps and has no newline, as `cargo nextest run` writes on a terminal: it draws
    /// every line with cursor moves, megabytes of them, and names the failed tests at the end.
    #[tokio::test]
    async fn a_setup_whose_command_writes_more_than_the_holder_keeps_on_one_line_keeps_its_end() {
        let setup = Setup::new();
        let (terminals, store) = setup.daemon();
        // The name is put together as it is printed, so the `$` and `setup failed:` lines,
        // which repeat the command, do not hold it.
        let command = "head -c 9000000 /dev/zero | tr '\\0' ' '; \
                       printf 'test tests::exa%sple ... FAILED' m; \
                       printf '\\nerror: test run failed\\n'; exit 100";
        let argv = vec![
            "/bin/sh".to_string(),
            "-c".into(),
            crate::workspaces::setup_limited().into(),
            "setup".into(),
            "1800".into(),
            command.into(),
        ];
        let id = terminals
            .start(WorkspaceId::random(), setup.cwd.path(), &argv, &[])
            .await
            .unwrap();
        until("the record to say exited", || {
            held(&store, setup.me, id).unwrap().body.state == TerminalState::Exited
        })
        .await;
        let tail = terminals.tail(id, 64 * 1024).await.unwrap();
        let end = format!(
            "test tests::example ... FAILED\nerror: test run failed\n\
             setup failed: {command} exited 100\n"
        );
        assert!(
            tail.ends_with(&end),
            "{:?}",
            &tail[tail.len().saturating_sub(300)..]
        );
    }

    #[tokio::test]
    async fn the_tail_of_a_terminal_that_is_not_live_is_unknown() {
        let setup = Setup::new();
        let (terminals, _store) = setup.daemon();
        let id = TerminalId::random();
        assert!(matches!(
            terminals.tail(id, 1024).await,
            Err(TerminalError::Unknown(unknown)) if unknown == id
        ));
    }

    #[test]
    fn plain_tail_removes_every_kind_of_escape_sequence() {
        let cases: &[(&[u8], &str)] = &[
            (b"\x1b[1;31mred\x1b[0m", "red"),
            (b"\x1b[?25lhidden cursor\x1b[?25h", "hidden cursor"),
            (b"\x1b[2 qcursor shape", "cursor shape"),
            (b"\x1b]0;title\x07text", "text"),
            (b"\x1b]8;;https://x.test\x1b\\link\x1b]8;;\x1b\\", "link"),
            (b"\x1bPq#0;2;0;0;0\x1b\\after dcs", "after dcs"),
            (b"\x1b_kitty\x1b\\after apc", "after apc"),
            (b"\x1b(Bcharset\x1b=keypad\x1b>", "charsetkeypad"),
            ("\u{9b}31mc1 csi".as_bytes(), "c1 csi"),
            ("\u{9d}0;title\u{9c}c1 osc".as_bytes(), "c1 osc"),
            (b"n\0u\0l", "nul"),
            (b"bell\x07 back\x08space", "bell backspace"),
            (b"a\tb", "a\tb"),
            (b"one\r\ntwo\r\n", "one\ntwo\n"),
            (
                b"progress 10%\rprogress 100%\r\ndone",
                "progress 10%progress 100%\ndone",
            ),
            (
                b"frame 1\n\x1b[2K\x1b[1A\x1b[2K\x1b[Gframe 2\n",
                "frame 1\nframe 2\n",
            ),
            (b"\x1bXsos\x1b\\a", "a"),
            (b"\x1b^pm\x07b", "b"),
            ("\u{90}dcs\u{9c}c".as_bytes(), "c"),
            ("\u{98}sos\u{9c}d".as_bytes(), "d"),
            ("\u{9e}pm\u{9c}e".as_bytes(), "e"),
            ("\u{9f}apc\u{9c}f".as_bytes(), "f"),
            (b"\x1b[31", ""),
            (b"\x1b]0;never ended\nnext line", "\nnext line"),
            (b"\x1b[3\x1b[0mkept", "kept"),
            (b"bad \xff byte", "bad \u{fffd} byte"),
        ];
        for (bytes, plain) in cases {
            assert_eq!(
                plain_tail(bytes, usize::MAX),
                *plain,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn plain_tail_cuts_on_a_character_boundary_after_removing_escapes() {
        assert_eq!(plain_tail("aé".as_bytes(), 2), "é");
        assert_eq!(plain_tail("aé".as_bytes(), 1), "");
        assert_eq!(plain_tail("a🙂".as_bytes(), 3), "");
        assert_eq!(plain_tail("a🙂".as_bytes(), 4), "🙂");
        assert_eq!(plain_tail(b"ab\x1b[31mcd", 3), "bcd");
        assert_eq!(plain_tail(b"short", 64), "short");
        assert_eq!(plain_tail(b"", 64), "");
    }

    mod relay_terminal {
        use super::*;
        use foundry_proto::ids::SessionId;
        use futures::future::BoxFuture;

        struct Owning {
            session: SessionId,
            typed: Mutex<Option<tokio::sync::mpsc::Receiver<Typed>>>,
        }

        impl Owning {
            fn of(id: TerminalId) -> Arc<Self> {
                Arc::new(Self {
                    session: SessionId(id.0),
                    typed: Mutex::default(),
                })
            }
        }

        impl RelaySessions for Owning {
            fn owns(&self, session: SessionId) -> bool {
                session == self.session
            }

            fn terminal(
                self: Arc<Self>,
                _: Arc<Terminals>,
                _: SessionId,
            ) -> BoxFuture<'static, Result<Relayed, TerminalError>> {
                let (typed, receiver) = tokio::sync::mpsc::channel(4);
                *self.typed.lock().unwrap() = Some(receiver);
                Box::pin(async move {
                    Ok(Relayed {
                        snapshot: Snapshot {
                            start: 3,
                            bytes: Bytes::from_static(b"relayed"),
                        },
                        output: futures::stream::pending().boxed(),
                        typed,
                    })
                })
            }
        }

        #[tokio::test]
        async fn open_attaches_a_live_terminal_here_before_asking_the_relay() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let terminals = Arc::new(terminals);
            let id = setup.start(&terminals, "printf here; sleep 30").await;
            let relay: Arc<dyn RelaySessions> = Owning::of(id);

            let open = terminals.open(Some(relay), id).await.unwrap();

            assert!(open.typed.is_none());
        }

        #[tokio::test]
        async fn open_asks_the_relay_for_a_terminal_that_is_not_live_here_but_is_a_relay_session() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let terminals = Arc::new(terminals);
            let id = TerminalId::random();
            let owning = Owning::of(id);
            let relay: Arc<dyn RelaySessions> = owning.clone();

            let open = terminals.open(Some(relay), id).await.unwrap();

            assert_eq!(&open.snapshot.bytes[..], b"relayed");
            assert!(open.typed.is_some());
        }

        #[tokio::test]
        async fn open_of_a_terminal_nothing_here_holds_is_unknown() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let terminals = Arc::new(terminals);
            let id = TerminalId::random();
            let other: Arc<dyn RelaySessions> = Owning::of(TerminalId::random());

            for relay in [None, Some(other)] {
                assert!(matches!(
                    terminals.open(relay, id).await,
                    Err(TerminalError::Unknown(_))
                ));
            }
        }

        struct OwnsOnly(SessionId);

        impl RelaySessions for OwnsOnly {
            fn owns(&self, session: SessionId) -> bool {
                session == self.0
            }
        }

        #[tokio::test]
        async fn a_relay_that_owns_a_session_but_opens_no_terminal_names_the_terminal_asked() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let terminals = Arc::new(terminals);
            let id = TerminalId::random();
            let relay: Arc<dyn RelaySessions> = Arc::new(OwnsOnly(SessionId(id.0)));

            assert!(matches!(
                terminals.open(Some(relay), id).await,
                Err(TerminalError::Unknown(unknown)) if unknown == id
            ));
        }

        #[tokio::test]
        async fn type_into_sends_through_the_relay_sender_and_a_closed_one_is_gone() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let id = TerminalId::random();
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);

            terminals
                .type_into(id, Some(&sender), Typed::Input(Bytes::from_static(b"ls")))
                .await
                .unwrap();
            terminals
                .type_into(id, Some(&sender), Typed::Resize { cols: 80, rows: 24 })
                .await
                .unwrap();
            assert!(matches!(receiver.recv().await, Some(Typed::Input(b)) if &b[..] == b"ls"));
            assert!(matches!(
                receiver.recv().await,
                Some(Typed::Resize { cols: 80, rows: 24 })
            ));

            drop(receiver);
            assert!(matches!(
                terminals
                    .type_into(id, Some(&sender), Typed::Input(Bytes::new()))
                    .await,
                Err(TerminalError::Gone(gone)) if gone == id
            ));
        }

        #[tokio::test]
        async fn type_into_with_no_sender_types_into_the_terminal_here() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let id = setup.start(&terminals, "cat").await;
            let (_, mut output) = terminals.attach(id).await.unwrap();

            terminals
                .type_into(id, None, Typed::Input(Bytes::from_static(b"typed\n")))
                .await
                .unwrap();
            terminals
                .type_into(
                    id,
                    None,
                    Typed::Resize {
                        cols: 100,
                        rows: 40,
                    },
                )
                .await
                .unwrap();

            let mut seen = Vec::new();
            read_until(&mut output, &mut seen, |s| {
                String::from_utf8_lossy(s).contains("typed")
            })
            .await;
        }

        #[tokio::test]
        async fn a_half_typed_line_keeps_a_claim_away_until_its_prompt_is_taken() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let id = setup.start(&terminals, "cat").await;
            let typed = |keys: &'static [u8]| Typed::Input(Bytes::from_static(keys));

            assert!(terminals.claim(id).await.unwrap().is_some());
            terminals.type_into(id, None, typed(b"half")).await.unwrap();
            assert!(terminals.claim(id).await.unwrap().is_none());
            terminals
                .type_into(id, None, typed(b" a line\r"))
                .await
                .unwrap();
            assert!(terminals.claim(id).await.unwrap().is_none());
            terminals.prompted(id).await;
            assert!(terminals.claim(id).await.unwrap().is_some());
        }

        #[tokio::test]
        async fn a_line_still_queued_keeps_a_claim_away_until_the_session_has_rested() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let id = setup.start(&terminals, "cat").await;
            let lines = Typed::Input(Bytes::from_static(b"one\rtwo\r"));
            terminals.type_into(id, None, lines).await.unwrap();
            terminals.prompted(id).await;
            assert!(terminals.claim(id).await.unwrap().is_none());

            terminals.settled(id).await;
            terminals.roused(id).await;
            tokio::time::sleep(QUEUE_TAKEN_WITHIN * 2).await;
            assert!(terminals.claim(id).await.unwrap().is_none());
            assert!(!terminals.inner.clear(id).exists());

            terminals.settled(id).await;
            let deadline = Instant::now() + Duration::from_secs(10);
            while terminals.claim(id).await.unwrap().is_none() {
                assert!(
                    Instant::now() < deadline,
                    "the queued line is never dropped"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(terminals.inner.clear(id).exists());
        }

        #[tokio::test]
        async fn keys_typed_while_a_claim_is_held_come_after_what_it_sends() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let terminals = Arc::new(terminals);
            let id = setup.start(&terminals, "cat").await;
            let (_, mut output) = terminals.attach(id).await.unwrap();

            let claim = terminals.claim(id).await.unwrap().unwrap();
            let person = tokio::spawn({
                let terminals = terminals.clone();
                async move {
                    let keys = Typed::Input(Bytes::from_static(b"mine\n"));
                    terminals.type_into(id, None, keys).await
                }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(!person.is_finished());
            claim.send(Bytes::from_static(b"sent\n")).await.unwrap();
            person.await.unwrap().unwrap();

            let mut seen = Vec::new();
            read_until(&mut output, &mut seen, |s| {
                String::from_utf8_lossy(s).contains("mine")
            })
            .await;
            let seen = String::from_utf8_lossy(&seen).into_owned();
            assert!(seen.find("sent") < seen.find("mine"), "{seen}");
            assert!(terminals.claim(id).await.unwrap().is_none());
        }

        #[tokio::test]
        async fn a_daemon_that_takes_a_terminal_up_still_knows_a_line_is_half_typed() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (half, clear) = (
                setup.start(&terminals, "cat").await,
                setup.start(&terminals, "cat").await,
            );
            let keys = Typed::Input(Bytes::from_static(b"half"));
            terminals.type_into(half, None, keys).await.unwrap();
            drop(terminals);

            let (terminals, _) = setup.daemon();
            terminals.reattach_all().await.unwrap();
            assert!(terminals.claim(half).await.unwrap().is_none());
            assert!(terminals.claim(clear).await.unwrap().is_some());

            assert!(!terminals.inner.clear(half).exists());
            let file = terminals.inner.clear(clear);
            assert!(file.exists());
            terminals.close(clear).await.unwrap();
            assert!(!file.exists());
        }

        #[tokio::test]
        async fn a_terminal_with_no_mark_is_held_until_a_line_typed_in_it_is_taken() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let id = setup.start(&terminals, "cat").await;
            std::fs::remove_file(terminals.inner.clear(id)).unwrap();
            drop(terminals);

            let (terminals, _) = setup.daemon();
            terminals.reattach_all().await.unwrap();
            assert!(terminals.claim(id).await.unwrap().is_none());
            terminals.prompted(id).await;
            assert_eq!(terminals.held_by(id).await.unwrap(), Some(Held::Unseen));
            let line = Typed::Input(Bytes::from_static(b"a line\r"));
            terminals.type_into(id, None, line).await.unwrap();
            terminals.prompted(id).await;
            assert!(terminals.claim(id).await.unwrap().is_some());
            drop(terminals);

            let (terminals, _) = setup.daemon();
            terminals.reattach_all().await.unwrap();
            assert!(terminals.claim(id).await.unwrap().is_some());
        }

        #[tokio::test]
        async fn a_mark_from_before_another_build_ran_does_not_say_the_line_is_empty() {
            let setup = Setup::new();
            let (terminals, store) = setup.daemon();
            terminals.reattach_all().await.unwrap();
            let id = setup.start(&terminals, "cat").await;
            assert!(terminals.inner.clear(id).exists());
            drop(terminals);
            let sample = foundry_proto::record::MachineSample {
                load_per_core: 0.0,
                free_memory: foundry_proto::units::Bytes(0),
                free_data_volume: foundry_proto::units::Bytes(0),
                sessions: 1,
                update_refused: None,
                version: Some("0.0.1".into()),
                update_ready: None,
                archive_refused: Vec::new(),
                cleanup_failed: 0,
                compiles_waiting: 0,
                longest_wait_secs: 0,
            };
            lock(&store)
                .write_own(|version| {
                    AnyRecord::MachineSample(Record {
                        owner: setup.me,
                        version,
                        deleted: false,
                        body: sample,
                    })
                })
                .unwrap();

            let (terminals, _) = setup.daemon();
            terminals.reattach_all().await.unwrap();

            assert_eq!(terminals.held_by(id).await.unwrap(), Some(Held::Unseen));
            assert!(!terminals.inner.clear(id).exists());
        }

        fn records(store: &Mutex<Store>, me: MachineId) -> usize {
            store.lock().unwrap().since(me, 0).unwrap().len()
        }

        #[tokio::test]
        async fn a_held_terminal_streams_its_output_and_writes_no_record() {
            let setup = Setup::new();
            let (terminals, store) = setup.daemon();
            let before = records(&store, setup.me);

            let id = terminals
                .hold(&argv("printf shown; sleep 30"), &[])
                .await
                .unwrap();
            let (snapshot, mut output) = terminals.attach(id).await.unwrap();
            let mut seen = snapshot.bytes.to_vec();
            read_until(&mut output, &mut seen, |s| s.ends_with(b"shown")).await;

            assert_eq!(records(&store, setup.me), before);
            assert!(held(&store, setup.me, id).is_none());
            assert!(setup.dir().join(HELD).join(format!("{id}.sock")).exists());
        }

        #[tokio::test]
        async fn a_held_terminal_has_no_files_folder_and_is_not_a_recorded_terminal() {
            let setup = Setup::new();
            let (terminals, _store) = setup.daemon();
            let id = terminals.hold(&argv("sleep 30"), &[]).await.unwrap();

            assert!(matches!(
                terminals.files(id),
                Err(TerminalError::Unknown(_))
            ));
            assert!(matches!(
                terminals
                    .keep_file(id, |path| async move { Ok(path) })
                    .await,
                Err(TerminalError::Unknown(_))
            ));
            terminals.input(id, Bytes::from_static(b"x")).await.unwrap();
            terminals.resize(id, 90, 30).await.unwrap();
        }

        #[tokio::test]
        async fn closing_a_held_terminal_ends_its_holder_and_forgets_it() {
            let setup = Setup::new();
            let (terminals, store) = setup.daemon();
            let id = terminals.hold(&argv("sleep 30"), &[]).await.unwrap();
            let socket = setup.dir().join(HELD).join(format!("{id}.sock"));
            let before = records(&store, setup.me);

            terminals.close(id).await.unwrap();

            until("the holder's socket to go", || !socket.exists()).await;
            assert!(matches!(
                terminals.attach(id).await,
                Err(TerminalError::Unknown(_))
            ));
            assert_eq!(records(&store, setup.me), before);
        }

        #[tokio::test]
        async fn a_restart_removes_an_env_file_a_held_terminal_left_behind() {
            let setup = Setup::new();
            let held = setup.dir().join(HELD);
            std::fs::create_dir_all(&held).unwrap();
            let left = held.join(format!("{}.env", TerminalId::random()));
            std::fs::write(&left, br#"{"FOUNDRY_VIMS_TOKEN":"vims-left"}"#).unwrap();

            let (terminals, _) = setup.daemon();
            terminals.reattach_all().await.unwrap();

            assert!(!left.exists());
        }

        #[tokio::test]
        async fn a_restart_hangs_up_a_held_terminal_and_does_not_adopt_it() {
            let setup = Setup::new();
            let (first, _) = setup.daemon();
            let id = first.hold(&argv("sleep 30"), &[]).await.unwrap();
            let socket = setup.dir().join(HELD).join(format!("{id}.sock"));
            assert!(socket.exists());

            let (second, _) = setup.daemon();
            second.reattach_all().await.unwrap();

            until("the held holder's socket to go", || !socket.exists()).await;
            assert!(matches!(
                second.attach(id).await,
                Err(TerminalError::Unknown(_))
            ));
        }
    }

    mod exit_code {
        use super::*;

        async fn drained(terminals: &Terminals, id: TerminalId) {
            let (_, mut output) = terminals.attach(id).await.unwrap();
            while let Some(read) = tokio::time::timeout(WAIT, output.next()).await.unwrap() {
                read.unwrap();
            }
        }

        #[tokio::test]
        async fn a_held_terminal_followed_to_its_end_has_its_childs_exit_code_until_it_is_closed() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            for code in [0, 3] {
                let id = terminals
                    .hold(&argv(&format!("read line; exit {code}")), &[])
                    .await
                    .unwrap();
                assert_eq!(terminals.exit_code(id), None);

                terminals
                    .input(id, Bytes::from_static(b"go\n"))
                    .await
                    .unwrap();
                drained(&terminals, id).await;

                assert_eq!(terminals.exit_code(id), Some(code));
                terminals.close(id).await.unwrap();
                assert_eq!(terminals.exit_code(id), None);
            }
        }

        #[tokio::test]
        async fn a_wire_keeps_the_code_its_holder_reports_and_none_the_holder_could_not_learn() {
            use tokio::io::AsyncWriteExt as _;
            for (reported, kept) in [(0, Some(0)), (3, Some(3)), (UNKNOWN_EXIT, None)] {
                let id = TerminalId::random();
                let wire = Arc::new(Wire::new(id, PathBuf::new()));
                let hub = Arc::new(Hub::new(id, 0, Bytes::new(), Weak::new()));
                let (mut holder, stream) = UnixStream::pair().unwrap();
                let status = Reply::Status(ChildStatus::Exited(reported)).encode();
                holder.write_all(&status).await.unwrap();

                drive_hub(
                    Arc::downgrade(&hub),
                    Arc::downgrade(&wire),
                    BufReader::with_capacity(STREAM_BUF_BYTES, stream),
                )
                .await;

                assert_eq!(wire.exit.get().copied(), kept, "{reported}");
            }
        }

        #[tokio::test]
        async fn a_code_the_holder_could_not_learn_is_no_code() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            tokio::spawn(async move {
                use tokio::io::AsyncWriteExt as _;
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = protocol::read_request(&mut stream).await;
                let mut replies = Reply::Snapshot {
                    start: 0,
                    bytes: Bytes::new(),
                }
                .encode()
                .to_vec();
                replies.extend(Reply::Status(ChildStatus::Exited(UNKNOWN_EXIT)).encode());
                stream.write_all(&replies).await.unwrap();
            });

            drained(&terminals, id).await;

            assert_eq!(terminals.exit_code(id), None);
        }
    }

    mod shared_hub {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use tokio::io::AsyncWriteExt as _;

        use super::*;

        #[tokio::test]
        async fn multiple_viewers_share_one_holder_attach_and_tear_down_when_all_drop() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let connections = Arc::new(AtomicUsize::new(0));
            let (push_tx, mut push_rx) = tokio::sync::mpsc::channel::<Bytes>(8);
            let holder_conns = connections.clone();

            let holder = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    let n = holder_conns.fetch_add(1, Ordering::SeqCst);
                    let _ = protocol::read_request(&mut stream).await;
                    let snap = Reply::Snapshot {
                        start: 10,
                        bytes: Bytes::from(format!("snap-{n}:")),
                    };
                    if stream.write_all(&snap.encode()).await.is_err() {
                        continue;
                    }
                    if n == 0 {
                        while let Some(chunk) = push_rx.recv().await {
                            let frame = Reply::Output(chunk).encode();
                            if stream.write_all(&frame).await.is_err() {
                                break;
                            }
                        }
                    } else {
                        let _ = stream
                            .write_all(&Reply::Status(ChildStatus::Exited(0)).encode())
                            .await;
                    }
                }
            });

            let (s1, mut o1) = terminals.attach(id).await.unwrap();
            let (s2, mut o2) = terminals.attach(id).await.unwrap();
            let (s3, mut o3) = terminals.attach(id).await.unwrap();
            assert_eq!(s1.start, 10);
            assert_eq!(&s1.bytes[..], b"snap-0:");
            assert_eq!(s2, s1);
            assert_eq!(s3, s1);
            assert_eq!(connections.load(Ordering::SeqCst), 1);

            push_tx.send(Bytes::from_static(b"hello")).await.unwrap();
            assert_eq!(
                tokio::time::timeout(WAIT, o1.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
                Bytes::from_static(b"hello")
            );
            assert_eq!(
                tokio::time::timeout(WAIT, o2.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
                Bytes::from_static(b"hello")
            );
            assert_eq!(
                tokio::time::timeout(WAIT, o3.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
                Bytes::from_static(b"hello")
            );

            let (s4, o4) = terminals.attach(id).await.unwrap();
            assert_eq!(&s4.bytes[..], b"snap-0:hello");
            assert_eq!(connections.load(Ordering::SeqCst), 1);

            drop((o1, o2, o3, o4));
            drop(push_tx);

            let (s5, mut o5) = terminals.attach(id).await.unwrap();
            assert_eq!(&s5.bytes[..], b"snap-1:");
            assert!(
                tokio::time::timeout(WAIT, o5.next())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(connections.load(Ordering::SeqCst), 2);
            holder.abort();
        }

        struct StandIn {
            connections: Arc<AtomicUsize>,
            frames: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
            task: tokio::task::JoinHandle<()>,
        }

        impl Drop for StandIn {
            fn drop(&mut self) {
                self.task.abort();
            }
        }

        fn stand_in(
            listener: tokio::net::UnixListener,
            delay: Duration,
            refuse_first: bool,
        ) -> StandIn {
            let connections = Arc::new(AtomicUsize::new(0));
            let (frames, frames_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
            let counted = connections.clone();
            let task = tokio::spawn(async move {
                let mut frames_rx = Some(frames_rx);
                let mut served = tokio::task::JoinSet::new();
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    let n = counted.fetch_add(1, Ordering::SeqCst);
                    let frames_rx = if n == 0 { frames_rx.take() } else { None };
                    served.spawn(async move {
                        let _ = protocol::read_request(&mut stream).await;
                        tokio::time::sleep(delay).await;
                        if refuse_first && n == 0 {
                            let _ = stream
                                .write_all(&Reply::Refused("busy".into()).encode())
                                .await;
                            return;
                        }
                        let snap = Reply::Snapshot {
                            start: 10,
                            bytes: Bytes::from(format!("snap-{n}:")),
                        };
                        if stream.write_all(&snap.encode()).await.is_err() {
                            return;
                        }
                        match frames_rx {
                            Some(mut frames_rx) => {
                                while let Some(frame) = frames_rx.recv().await {
                                    if stream.write_all(&frame).await.is_err() {
                                        return;
                                    }
                                }
                            }
                            None => {
                                let _ = protocol::read_request(&mut stream).await;
                            }
                        }
                    });
                }
            });
            StandIn {
                connections,
                frames,
                task,
            }
        }

        fn output_frames(data: &[u8], piece: usize) -> Vec<u8> {
            data.chunks(piece)
                .flat_map(|c| Reply::Output(Bytes::copy_from_slice(c)).encode())
                .collect()
        }

        fn pattern(len: usize) -> Vec<u8> {
            (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
        }

        async fn read_bytes(output: &mut Output, len: usize) -> Vec<u8> {
            let mut got = Vec::new();
            while got.len() < len {
                let chunk = tokio::time::timeout(WAIT, output.next())
                    .await
                    .expect("no output in time")
                    .expect("the output ended")
                    .expect("the output failed");
                got.extend_from_slice(&chunk);
            }
            got
        }

        async fn wait_until_unlisted(terminals: &Terminals, id: TerminalId) {
            let wire = terminals.inner.wire(id).unwrap();
            let deadline = Instant::now() + WAIT;
            while lock(&wire.hub).live.is_some() {
                assert!(Instant::now() < deadline, "the hub was never let go");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        #[tokio::test]
        async fn a_viewer_that_stops_reading_is_detached_and_the_others_keep_every_byte() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::ZERO, false);
            let (_, mut stalled) = terminals.attach(id).await.unwrap();
            let (_, mut reading) = terminals.attach(id).await.unwrap();

            let sent = pattern(HUB_SUBSCRIBER_BACKLOG + 1024 * 1024);
            let reader = tokio::spawn(async move {
                let got = read_bytes(&mut reading, sent.len()).await;
                (got, reading)
            });
            let sent = pattern(HUB_SUBSCRIBER_BACKLOG + 1024 * 1024);
            holder.frames.send(output_frames(&sent, 32 * 1024)).unwrap();
            let (got, mut reading) = reader.await.unwrap();
            assert!(got == sent, "the reading viewer's bytes differ");

            let mut queued = Vec::new();
            let end = loop {
                match tokio::time::timeout(WAIT, stalled.next()).await.unwrap() {
                    Some(Ok(chunk)) => queued.extend_from_slice(&chunk),
                    other => break other,
                }
            };
            assert!(
                matches!(end, Some(Err(TerminalError::Detached(_)))),
                "{end:?}"
            );
            assert!(queued.len() <= HUB_SUBSCRIBER_BACKLOG);
            assert!(
                queued[..] == sent[..queued.len()],
                "the stalled viewer's bytes differ"
            );

            holder.frames.send(output_frames(b"more", 4)).unwrap();
            assert_eq!(read_bytes(&mut reading, 4).await, b"more");
            assert_eq!(holder.connections.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn a_last_viewer_detached_for_falling_behind_lets_the_next_attach_connect_afresh() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::ZERO, false);
            let (_, _stalled) = terminals.attach(id).await.unwrap();
            holder
                .frames
                .send(output_frames(
                    &pattern(HUB_SUBSCRIBER_BACKLOG + 1),
                    32 * 1024,
                ))
                .unwrap();
            wait_until_unlisted(&terminals, id).await;

            let (snapshot, _) = terminals.attach(id).await.unwrap();
            assert_eq!(&snapshot.bytes[..], b"snap-1:");
            assert_eq!(holder.connections.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn a_hub_whose_viewers_all_left_takes_no_new_viewer_even_while_it_is_held() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::ZERO, false);
            let (_, only) = terminals.attach(id).await.unwrap();
            let wire = terminals.inner.wire(id).unwrap();
            let held = lock(&wire.hub)
                .live
                .as_ref()
                .and_then(Weak::upgrade)
                .unwrap();
            drop(only);
            holder.frames.send(output_frames(b"x", 1)).unwrap();
            wait_until_unlisted(&terminals, id).await;

            assert!(held.subscribe().is_none());
            let (snapshot, _) = terminals.attach(id).await.unwrap();
            assert_eq!(&snapshot.bytes[..], b"snap-1:");
        }

        #[tokio::test]
        async fn output_frames_that_arrive_together_reach_viewers_and_scrollback_whole_and_in_order()
         {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::ZERO, false);
            let (_, mut first) = terminals.attach(id).await.unwrap();

            let sent = pattern(200 * 1024);
            holder.frames.send(output_frames(&sent, 777)).unwrap();
            assert!(read_bytes(&mut first, sent.len()).await == sent);

            let (snapshot, mut second) = terminals.attach(id).await.unwrap();
            assert!(snapshot.bytes[..] == [&b"snap-0:"[..], &sent].concat()[..]);
            assert_eq!(holder.connections.load(Ordering::SeqCst), 1);

            let mut last = output_frames(b"tail", 1);
            last.extend(Reply::Status(ChildStatus::Exited(0)).encode());
            holder.frames.send(last).unwrap();
            for output in [&mut first, &mut second] {
                assert_eq!(read_bytes(output, 4).await, b"tail");
                assert!(
                    tokio::time::timeout(WAIT, output.next())
                        .await
                        .unwrap()
                        .is_none()
                );
            }
        }

        #[tokio::test]
        async fn viewers_attaching_at_once_share_one_connection() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::from_millis(200), false);
            let (a, b, c) = tokio::join!(
                terminals.attach(id),
                terminals.attach(id),
                terminals.attach(id)
            );
            let (a, b, c) = (a.unwrap().0, b.unwrap().0, c.unwrap().0);
            assert_eq!(&a.bytes[..], b"snap-0:");
            assert_eq!(b, a);
            assert_eq!(c, a);
            assert_eq!(holder.connections.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn an_attach_that_finishes_leaves_a_later_attach_in_flight_alone() {
            let (_earlier_tx, earlier) = watch::channel(None);
            let (_later_tx, later) = watch::channel(None);
            let mut slot = HubSlot {
                live: None,
                connecting: Some(later.clone()),
            };
            slot.stop_connecting(&earlier);
            assert!(slot.connecting.as_ref().unwrap().same_channel(&later));
            slot.stop_connecting(&later);
            assert!(slot.connecting.is_none());
        }

        #[tokio::test]
        async fn viewers_waiting_on_an_attach_whose_caller_gave_up_connect_on_their_own() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let terminals = Arc::new(terminals);
            let holder = stand_in(listener, Duration::from_millis(300), false);
            let leader = tokio::spawn({
                let terminals = terminals.clone();
                async move { terminals.attach(id).await.map(|(snapshot, _)| snapshot) }
            });
            let wire = terminals.inner.wire(id).unwrap();
            let deadline = Instant::now() + WAIT;
            while lock(&wire.hub).connecting.is_none() {
                assert!(Instant::now() < deadline, "the first attach never started");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let waiters: Vec<_> = (0..2)
                .map(|_| {
                    let terminals = terminals.clone();
                    tokio::spawn(
                        async move { terminals.attach(id).await.map(|(snapshot, _)| snapshot) },
                    )
                })
                .collect();
            tokio::time::sleep(Duration::from_millis(50)).await;
            leader.abort();
            assert!(leader.await.unwrap_err().is_cancelled());

            for waiter in waiters {
                let snapshot = tokio::time::timeout(WAIT, waiter)
                    .await
                    .expect("a waiter hung")
                    .unwrap()
                    .unwrap();
                assert_eq!(&snapshot.bytes[..], b"snap-1:");
            }
            assert_eq!(holder.connections.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn viewers_waiting_on_an_attach_the_holder_refuses_get_its_refusal() {
            let setup = Setup::new();
            let (terminals, _) = setup.daemon();
            let (id, listener) = live_on_a_stand_in(&setup, &terminals);
            let holder = stand_in(listener, Duration::from_millis(200), true);
            let (a, b, c) = tokio::join!(
                terminals.attach(id),
                terminals.attach(id),
                terminals.attach(id)
            );
            for result in [a, b, c] {
                assert!(
                    matches!(&result, Err(TerminalError::Refused { reason, .. }) if reason == "busy"),
                    "{:?}",
                    result.map(|(snapshot, _)| snapshot)
                );
            }
            assert_eq!(holder.connections.load(Ordering::SeqCst), 1);

            let (snapshot, _) = terminals.attach(id).await.unwrap();
            assert_eq!(&snapshot.bytes[..], b"snap-1:");
        }
    }
}
