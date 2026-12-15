//! Peer links, record exchange and catch-up.
//!
//! [`Peers::run`] keeps a link open to every other machine in the shared settings' machine
//! list, and [`Peers::accept`] serves a link a peer opened. Both ends of a link say hello with
//! the highest version they hold per owner, then each sends the records it owns that the
//! other does not have, then keeps sending its own records as they change. A machine sends
//! only records it owns, and takes a record only from its owner and only when newer (the
//! store's rule), so a record relayed by anyone else is refused.
//!
//! A machine not heard from for [`OFFLINE_AFTER`] is offline, and [`Peers::state`] shows its
//! sessions and terminals as unreachable, except an ended session with a `conversation`, which
//! keeps its state and `since`. A machine is heard from when this machine takes a message from it,
//! so one whose records this machine refuses also shows offline. An empty records message, the
//! heartbeat, is heard without touching the store; any other is heard once it is stored.
//!
//! Every store call runs on the blocking pool ([`on_store`]), so a slow disk or a busy store
//! never stalls an async worker.
//!
//! Each machine dials every peer and also serves the link each peer dials, so a pair runs two
//! links and each carries records both ways. That is deliberate: a pair stays in sync when
//! only one of them can reach the other. The second copy of a record is stale and changes
//! nothing.
//!
//! A link trusts the machine id its peer names in its first message, a hello, a relay or a call,
//! checked only against the machine list. Proving that id with a machine key belongs to
//! joining (task 13): the daemon serves every peer link through `join::Keys::accept`.
//!
//! A link that opens with a [`PeerMessage::Relay`] in place of a hello carries one of this
//! machine's terminals to the peer, not records ([`relay`]). That is shell access on this
//! machine, so a link that has not passed `join::Keys::accept` must never reach it. A link that
//! opens with a [`PeerMessage::Call`] carries one call to this machine's API and its answer
//! ([`call`]), and is kept behind the same keys.
//!
//! Sending stops at the highest version sent, so a machine's own records must be stored in
//! the order of their versions: a writer takes [`Store::own_next_version`] and applies the
//! record while holding the store's lock once.
//!
//! A link whose two ends speak protocol 5 also carries factory records, on a cursor of their
//! own and under the same owner and version rules ([`factory`]). A link in an older protocol
//! carries none. A factory record this machine refuses stops only the factory records on that
//! link: the peer's P1 records are still taken, and it still shows online.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundry_proto::messages::{ANSWERS_SINCE, EDITS_SINCE, PeerMessage};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::{Edit, EditId, Machine, Outcome, SharedSettings};
use foundry_proto::state::{SessionState, TerminalState};
use futures::future::BoxFuture;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::store::{SharedStore, Store, StoreError};
pub use crate::terminals::RelaySessions;
use crate::terminals::Terminals;

pub mod call;
pub mod factory;
mod link;
pub mod relay;
pub mod ws;

/// A machine not heard from for this long is offline.
pub const OFFLINE_AFTER: Duration = Duration::from_secs(15);

/// How often a link sends this machine's new records. An empty send is the heartbeat that
/// keeps the machine online on the other end. A round that is still running when a tick passes
/// sends one on that tick, so the heartbeat does not wait on the store.
const TICK: Duration = Duration::from_secs(1);

/// How often a link, or the watch on this machine's own factory records, repeats the warning
/// that this machine's records cannot be read.
const WARN_EVERY: Duration = Duration::from_secs(60);

/// How long a link that refused a peer's message stays open before it ends, so the next link's
/// hello asks again for everything past what is stored. A record that can never be stored
/// then costs one resend per link each time, not one a second.
pub const RETRY_REFUSED: Duration = Duration::from_secs(60);

/// How long to wait before dialing a peer again after a link ends or a dial fails, and how
/// often the machine list is read for peers added or removed.
const REDIAL: Duration = Duration::from_secs(1);

/// The most records one message carries. A larger catch-up goes out as several messages.
pub const BATCH: usize = 500;

/// How long a dial may take before it is given up and tried again.
const DIAL_TIMEOUT: Duration = Duration::from_secs(5);

/// How many messages a link buffers each way.
const BUFFER: usize = 64;

/// One open link: JSON text messages each way. A closed channel is a closed link.
pub struct Conn {
    pub send: mpsc::Sender<String>,
    pub recv: mpsc::Receiver<String>,
}

impl Conn {
    /// Two ends of a link, each sending to the other.
    pub fn pair() -> (Self, Self) {
        let (a_send, b_recv) = mpsc::channel(BUFFER);
        let (b_send, a_recv) = mpsc::channel(BUFFER);
        (
            Self {
                send: a_send,
                recv: a_recv,
            },
            Self {
                send: b_send,
                recv: b_recv,
            },
        )
    }
}

/// Opens a link to a peer: a WebSocket in the daemon ([`ws::WsDialer`]), an in-memory
/// channel in the fleet tests.
pub trait Dialer: Send + Sync + 'static {
    fn dial(&self, peer: &Machine) -> BoxFuture<'static, io::Result<Conn>>;
}

/// Why [`Peers::send_edit`] sent nothing.
#[derive(Debug)]
pub enum Unsent {
    /// No link to the machine is open.
    NotLinked,
    /// The open links to the machine speak this protocol, older than the edit needs: see
    /// [`Peers::send_edit`].
    Older(u16),
    /// The edit cannot be written as JSON.
    Unwritable(serde_json::Error),
}

/// An open record link: the protocol both ends speak, and the sender that writes to it.
#[derive(Clone)]
struct Link {
    speak: u16,
    send: mpsc::Sender<String>,
}

pub trait HearsStatuses: Send + Sync {
    fn received(&self, status: &foundry_proto::factory::FactoryStatus);
}

pub trait Coordinates: Send + Sync {
    fn take_settings(
        &self,
        peer: MachineId,
        speak: u16,
        settings: SharedSettings,
    ) -> BoxFuture<'_, Result<(), StoreError>>;
    fn take_edit(self: Arc<Self>, peer: MachineId, id: Option<EditId>, edit: Edit);
    fn take_answer(&self, id: EditId, outcome: Outcome);
}

/// This machine's links to its peers, and when each peer was last heard from.
#[derive(Clone)]
pub struct Peers {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    dialer: Arc<dyn Dialer>,
    heard: Mutex<BTreeMap<MachineId, Instant>>,
    /// The last trouble with each peer and when it happened: see [`Peers::trouble`].
    troubles: Mutex<BTreeMap<MachineId, (String, Instant)>>,
    /// Cached machine ids from the shared settings at a given `seq`, avoiding full JSON
    /// deserialization on every link tick when settings have not changed.
    listed_cache: Mutex<Option<(u64, BTreeSet<MachineId>)>>,
    /// The terminals a relay serves to peers; none until [`Peers::serve_terminals`].
    terminals: Mutex<Option<Arc<Terminals>>>,
    relay: Mutex<Option<Arc<dyn RelaySessions>>>,
    /// The loopback address of the API a carried call is made to, and the routes it carries;
    /// none until [`Peers::serve_calls`].
    calls: Mutex<Option<(SocketAddr, call::Carries)>>,
    /// What a carried call's answer that asks for a stop fires once it has left; none until
    /// [`Peers::stop_after_calls`].
    stop: Mutex<Option<call::Stop>>,
    /// The coordinator a record link hands settings and edits to; none until
    /// [`Peers::coordinate`]. Held weakly, as the coordinator holds these peers.
    coordinator: Mutex<Option<Weak<dyn Coordinates>>>,
    /// What a record link tells of each factory status it stores from a peer; none until
    /// [`Peers::hear_statuses`]. Held strongly: it holds nothing of these peers.
    freshness: Mutex<Option<Arc<dyn HearsStatuses>>>,
    /// Each open record link past its hellos, by peer and link number.
    links: Mutex<BTreeMap<MachineId, BTreeMap<u64, Link>>>,
    next_link: AtomicU64,
    /// Rises each time a factory record is stored: see [`Peers::factory_changes`].
    factory_changed: watch::Sender<u64>,
}

impl Peers {
    pub fn new(me: MachineId, store: Arc<Mutex<Store>>, dialer: Arc<dyn Dialer>) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                store,
                dialer,
                heard: Mutex::new(BTreeMap::new()),
                troubles: Mutex::new(BTreeMap::new()),
                listed_cache: Mutex::new(None),
                terminals: Mutex::new(None),
                relay: Mutex::new(None),
                calls: Mutex::new(None),
                stop: Mutex::new(None),
                coordinator: Mutex::new(None),
                freshness: Mutex::new(None),
                links: Mutex::new(BTreeMap::new()),
                next_link: AtomicU64::new(0),
                factory_changed: watch::Sender::new(0),
            }),
        }
    }

    /// Keeps a link open to every other machine in the machine list, redialing a link that
    /// ends, until the returned future is dropped. A machine added to the list is dialed
    /// within [`REDIAL`]. A machine removed from it is no longer dialed, and every link to it,
    /// dialed or served, closes within a second.
    ///
    /// While it runs, it also tells [`Peers::factory_changes`] of the factory records this
    /// machine writes itself.
    pub async fn run(&self) {
        tokio::select! {
            () = self.keep_linked() => {}
            () = factory::watch_own(&self.inner) => {}
        }
    }

    /// The link-keeping half of [`Peers::run`].
    async fn keep_linked(&self) {
        let mut links: BTreeMap<MachineId, (Machine, Task)> = BTreeMap::new();
        let mut last_seq: Option<u64> = None;
        let mut every = tokio::time::interval(REDIAL);
        loop {
            every.tick().await;
            let prev = last_seq;
            let update = on_store(&self.inner.store, move |store| {
                Ok::<_, StoreError>(store.settings_since(prev)?.map(|s| (s.seq, s.machines)))
            })
            .await;
            let (seq, machines) = match update {
                Ok(Some(changed)) => changed,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!("sync: cannot read the machine list: {error}");
                    continue;
                }
            };
            last_seq = Some(seq);
            let wanted: BTreeMap<MachineId, Machine> = machines
                .into_iter()
                .filter(|m| m.id != self.inner.me)
                .map(|m| (m.id, m))
                .collect();
            links.retain(|id, (machine, _)| wanted.get(id) == Some(machine));
            for (id, machine) in wanted {
                links.entry(id).or_insert_with(|| {
                    let task = Task(tokio::spawn(self.clone().dial_forever(machine.clone())));
                    (machine, task)
                });
            }
        }
    }

    /// Serves a link a peer opened, until it ends: reads and parses its first message, then
    /// serves it as [`Peers::accept_opened`] does.
    pub async fn accept(&self, mut conn: Conn) {
        let Ok(Some(text)) = tokio::time::timeout(OFFLINE_AFTER, conn.recv.recv()).await else {
            return;
        };
        let Ok(first) = serde_json::from_str(&text) else {
            tracing::warn!("sync: a link opened without a hello");
            return;
        };
        self.accept_opened(conn, first).await;
    }

    /// Serves a link a peer opened whose first message, `first`, has already been read from
    /// `conn`, until it ends. A link that opens with a [`PeerMessage::Relay`] goes to the
    /// relay, and one that opens with a [`PeerMessage::Call`] to [`call`]; every other link
    /// carries records, and takes `first` as its hello.
    pub(crate) async fn accept_opened(&self, conn: Conn, first: PeerMessage) {
        match first {
            PeerMessage::Relay {
                machine,
                terminal,
                size,
                ..
            } => relay::serve(&self.inner, machine, terminal, size, conn).await,
            PeerMessage::Call { machine, call, .. } => {
                call::serve(&self.inner, machine, call, conn).await;
            }
            hello => {
                // A link a peer dialed ends for reasons the peer's own dial notes.
                link::run(&self.inner, conn, None, Some(hello)).await;
            }
        }
    }

    /// Serves `terminals` to peers that open a relay to one of them. Until this is called, a
    /// relay is closed with the reason.
    pub fn serve_terminals(&self, terminals: Arc<Terminals>) {
        *lock(&self.inner.terminals) = Some(terminals);
    }

    pub fn serve_relay(&self, relay: Arc<dyn RelaySessions>) {
        *lock(&self.inner.relay) = Some(relay);
    }

    pub fn relay(&self) -> Option<Arc<dyn RelaySessions>> {
        lock(&self.inner.relay).clone()
    }

    /// Hands the shared settings and edits record links receive to `coordinator`, and has each
    /// record link send this machine's settings after the hellos and whenever their `seq`
    /// changes. Until this is called, links neither send settings nor take them.
    pub fn coordinate(&self, coordinator: Arc<dyn Coordinates>) {
        *lock(&self.inner.coordinator) = Some(Arc::downgrade(&coordinator));
    }

    /// Has each factory status a record link stores from a peer told to `freshness`, as
    /// [`HearsStatuses::received`] hears of it. Until this is called, none is.
    pub fn hear_statuses(&self, freshness: Arc<dyn HearsStatuses>) {
        *lock(&self.inner.freshness) = Some(freshness);
    }

    /// Sends `edit` to `machine` on an open record link, in that link's protocol, and returns the
    /// number of the link it went on. With an `id` it goes only on a link that speaks
    /// [`ANSWERS_SINCE`] or later, which carries the id and its answer. With none, which is how an
    /// edit that reached this machine from an older one is passed on, it goes on a link that
    /// speaks [`EDITS_SINCE`] or later, and is never answered. With `on`, it goes only on the
    /// link of that number. It says why when no link took it.
    pub async fn send_edit(
        &self,
        machine: MachineId,
        id: Option<EditId>,
        edit: &Edit,
        on: Option<u64>,
    ) -> Result<u64, Unsent> {
        let since = if id.is_some() {
            ANSWERS_SINCE
        } else {
            EDITS_SINCE
        };
        let links: Vec<(u64, Link)> = lock(&self.inner.links)
            .get(&machine)
            .map(|open| {
                open.iter()
                    .filter(|(n, _)| on.is_none_or(|on| on == **n))
                    .map(|(n, link)| (*n, link.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut unsent = Unsent::NotLinked;
        for (number, Link { speak, send }) in links {
            if speak < since {
                unsent = Unsent::Older(speak);
                continue;
            }
            let message = PeerMessage::Edit {
                protocol: speak,
                id,
                edit: edit.clone().for_protocol(speak),
            };
            let text = serde_json::to_string(&message).map_err(Unsent::Unwritable)?;
            if link::send_text(&send, text).await {
                return Ok(number);
            }
        }
        Err(unsent)
    }

    /// A value that rises each time this machine stores a factory record: at once for one
    /// taken from a peer, and within a second for one of its own while [`Peers::run`] runs.
    /// The number itself means nothing; a reader waits for it to change, then reads the store.
    pub fn factory_changes(&self) -> watch::Receiver<u64> {
        self.inner.factory_changed.subscribe()
    }

    /// Whether record link `link` to `machine`, as [`Peers::send_edit`] numbered it, is still
    /// open.
    pub fn is_open(&self, machine: MachineId, link: u64) -> bool {
        lock(&self.inner.links)
            .get(&machine)
            .is_some_and(|open| open.contains_key(&link))
    }

    /// Answers the edit `machine` sent under `id` on the first open record link to it that
    /// speaks [`ANSWERS_SINCE`] or later. False when no link took it. Each link is sent the
    /// outcome in the form its protocol reads ([`Outcome::for_protocol`]).
    pub(crate) async fn send_answer(
        &self,
        machine: MachineId,
        id: EditId,
        outcome: Outcome,
    ) -> bool {
        let links: Vec<Link> = lock(&self.inner.links)
            .get(&machine)
            .map(|open| open.values().cloned().collect())
            .unwrap_or_default();
        for Link { speak, send } in links {
            if speak < ANSWERS_SINCE {
                continue;
            }
            let message = PeerMessage::Answer {
                protocol: speak,
                id,
                outcome: outcome.clone().for_protocol(speak),
            };
            if link::send_message(&send, &message).await {
                return true;
            }
        }
        false
    }

    /// The machines with an open record link, whatever protocol it speaks.
    pub fn linked(&self) -> BTreeSet<MachineId> {
        lock(&self.inner.links).keys().copied().collect()
    }

    /// The machines with an open record link whose every open link speaks a protocol older than
    /// [`EDITS_SINCE`]: they send no shared settings and take no edits.
    pub fn older(&self) -> BTreeSet<MachineId> {
        lock(&self.inner.links)
            .iter()
            .filter(|(_, open)| open.values().all(|link| link.speak < EDITS_SINCE))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The last trouble this machine had with `peer`, and how long ago, or `None` when it has
    /// had none since it started.
    pub fn trouble(&self, peer: MachineId) -> Option<Trouble> {
        let troubles = lock(&self.inner.troubles);
        let (why, at) = troubles.get(&peer)?;
        Some(Trouble {
            why: why.clone(),
            ago: at.elapsed(),
        })
    }

    /// Dials `machine` at once, as the record links do, so in the daemon the dial proves both
    /// machines' keys, and closes the link at once. A dial that fails is noted as the latest
    /// trouble with it ([`Peers::trouble`]).
    pub async fn check(&self, machine: MachineId) -> Check {
        let peer = match on_store(&self.inner.store, |store| store.settings()).await {
            Ok(settings) => settings.machines.into_iter().find(|m| m.id == machine),
            Err(error) => {
                return Check::Unreached(format!("cannot read the machine list: {error}"));
            }
        };
        let Some(peer) = peer.filter(|m| m.id != self.inner.me) else {
            return Check::NotListed;
        };
        match self.inner.dial(&peer).await {
            Ok(_) => Check::Reached,
            Err(why) => Check::Unreached(why),
        }
    }

    /// The machines heard from within [`OFFLINE_AFTER`], and this machine.
    pub fn online(&self) -> BTreeSet<MachineId> {
        let now = Instant::now();
        let heard = lock(&self.inner.heard);
        heard
            .iter()
            .filter(|(_, at)| now.duration_since(**at) < OFFLINE_AFTER)
            .map(|(id, _)| *id)
            .chain([self.inner.me])
            .collect()
    }

    /// Every record held, from every owner, with the sessions and terminals of an offline owner
    /// shown as unreachable, except an ended session with a `conversation`, which keeps its state
    /// and `since`. An owner with a record this build cannot read, one a newer build wrote before a
    /// rollback, is left out with a warning so every other owner still shows.
    pub async fn state(&self) -> Result<Vec<AnyRecord>, StoreError> {
        let online = self.online();
        let (_, records, _) = self.state_snapshot_for(&online).await?;
        Ok(records)
    }

    /// Reads versions, all records (marked unreachable for offline owners, except an ended session
    /// with a `conversation`), and shared settings in a single blocking store pass.
    pub(crate) async fn state_snapshot_for(
        &self,
        online: &BTreeSet<MachineId>,
    ) -> Result<
        (
            BTreeMap<MachineId, u64>,
            Vec<AnyRecord>,
            foundry_proto::settings::SharedSettings,
        ),
        StoreError,
    > {
        let (versions, records, settings) = on_store(&self.inner.store, |store| {
            let versions = store.versions()?;
            let mut records = Vec::new();
            for &owner in versions.keys() {
                match store.since(owner, 0) {
                    Ok(held) => records.extend(held),
                    Err(error) => tracing::warn!("sync: records of {owner} not shown: {error}"),
                }
            }
            let settings = store.settings()?;
            Ok::<_, StoreError>((versions, records, settings))
        })
        .await?;
        let records = records
            .into_iter()
            .map(|record| as_seen(record, online))
            .collect();
        Ok((versions, records, settings))
    }

    async fn dial_forever(self, peer: Machine) {
        loop {
            if let Ok(conn) = self.inner.dial(&peer).await {
                let ended = link::run(&self.inner, conn, Some(peer.id), None).await;
                tracing::debug!("sync: the link to {} ended: {ended}", peer.name);
                self.inner.note(peer.id, ended);
            }
            tokio::time::sleep(REDIAL).await;
        }
    }
}

/// The last trouble with a peer: what went wrong, and how long ago.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub why: String,
    pub ago: Duration,
}

/// What [`Peers::check`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The machine answered the dial; in the daemon it also proved its key.
    Reached,
    /// The dial failed; the reason says why.
    Unreached(String),
    /// The machine list does not hold the machine, or it is this machine.
    NotListed,
}

/// Why a link of its own, a relay's or a call's, did not open.
enum Unopened {
    /// The peer refused this machine's key; the reason says so.
    Refused(String),
    /// The peer could not be reached, or the link closed before its first message went.
    Down,
}

impl Inner {
    /// Dials `peer` with the dialer the record links use, so the link proves both machines'
    /// keys, and opens it with `first` in place of a hello: how a relay and a call each open a
    /// link of their own.
    async fn open_link(&self, peer: &Machine, first: &PeerMessage) -> Result<Conn, Unopened> {
        let conn = match tokio::time::timeout(DIAL_TIMEOUT, self.dialer.dial(peer)).await {
            Ok(Ok(conn)) => conn,
            Ok(Err(e)) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(Unopened::Refused(e.to_string()));
            }
            Ok(Err(_)) | Err(_) => return Err(Unopened::Down),
        };
        if !link::send_message(&conn.send, first).await {
            return Err(Unopened::Down);
        }
        Ok(conn)
    }

    /// Dials `peer` within [`DIAL_TIMEOUT`], and notes a dial that fails as the latest trouble
    /// with it.
    async fn dial(&self, peer: &Machine) -> Result<Conn, String> {
        let why = match tokio::time::timeout(DIAL_TIMEOUT, self.dialer.dial(peer)).await {
            Ok(Ok(conn)) => return Ok(conn),
            Ok(Err(error)) => error.to_string(),
            Err(_) => format!("no answer within {} s", DIAL_TIMEOUT.as_secs()),
        };
        tracing::debug!("sync: cannot reach {}: {why}", peer.name);
        self.note(peer.id, why.clone());
        Err(why)
    }

    /// Notes `why` as the latest trouble with `peer`.
    fn note(&self, peer: MachineId, why: String) {
        lock(&self.troubles).insert(peer, (why, Instant::now()));
    }

    fn heard_from(&self, peer: MachineId) {
        lock(&self.heard).insert(peer, Instant::now());
    }

    fn coordinator(&self) -> Option<Arc<dyn Coordinates>> {
        lock(&self.coordinator).as_ref().and_then(Weak::upgrade)
    }

    /// Records an open link to `peer` that speaks `speak` and sends on `send`, until the
    /// returned guard drops.
    fn opened(&self, peer: MachineId, speak: u16, send: mpsc::Sender<String>) -> Opened<'_> {
        let number = self.next_link.fetch_add(1, Ordering::Relaxed);
        lock(&self.links)
            .entry(peer)
            .or_default()
            .insert(number, Link { speak, send });
        Opened {
            inner: self,
            peer,
            number,
        }
    }
}

/// An open link in [`Inner::links`], removed when this drops.
struct Opened<'a> {
    inner: &'a Inner,
    peer: MachineId,
    number: u64,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        let mut links = lock(&self.inner.links);
        if let Some(open) = links.get_mut(&self.peer) {
            open.remove(&self.number);
            if open.is_empty() {
                links.remove(&self.peer);
            }
        }
    }
}

/// Tells the readers of [`Peers::factory_changes`] that a factory record was stored.
fn tell(changed: &watch::Sender<u64>) {
    changed.send_modify(|n| *n = n.wrapping_add(1));
}

pub(crate) fn as_seen(record: AnyRecord, online: &BTreeSet<MachineId>) -> AnyRecord {
    if online.contains(&record.owner()) {
        return record;
    }
    match record {
        AnyRecord::Session(r) if r.body.state.is_ended() && r.body.conversation.is_some() => {
            AnyRecord::Session(r)
        }
        AnyRecord::Session(mut r) => {
            r.body.state = SessionState::Unreachable;
            r.body.since = None;
            AnyRecord::Session(r)
        }
        AnyRecord::Terminal(mut r) => {
            r.body.state = TerminalState::Unreachable;
            AnyRecord::Terminal(r)
        }
        other => other,
    }
}

/// A spawned task that is stopped when this is dropped.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `work` with the store on the blocking pool, as [`crate::machine::run`] does, so a
/// slow disk or a busy store never stalls an async worker. A panic in `work` is raised again
/// here.
pub(crate) async fn on_store<T: Send + 'static>(
    store: &Arc<Mutex<Store>>,
    work: impl FnOnce(&mut Store) -> T + Send + 'static,
) -> T {
    SharedStore::from(Arc::clone(store)).run(work).await
}

pub(crate) async fn store_revision(store: &Arc<Mutex<Store>>) -> Result<(u64, i64), StoreError> {
    on_store(store, |store| store.revision()).await
}

pub(crate) async fn at_one_revision<T>(
    store: &Arc<Mutex<Store>>,
    before: (u64, i64),
    load: impl Future<Output = Result<T, StoreError>>,
) -> Result<(T, Option<(u64, i64)>), StoreError> {
    let loaded = load.await?;
    let after = store_revision(store).await?;
    Ok((loaded, (after == before).then_some(before)))
}

#[cfg(test)]
pub(crate) struct Wiring {
    pub terminals: Option<Arc<Terminals>>,
    pub relay: Option<Arc<dyn RelaySessions>>,
    pub calls: Option<SocketAddr>,
    pub stop: Option<call::Stop>,
    pub coordinator: Option<Arc<dyn Coordinates>>,
    pub freshness: Option<Arc<dyn HearsStatuses>>,
}

#[cfg(test)]
impl Peers {
    pub(crate) fn wiring(&self) -> Wiring {
        Wiring {
            terminals: lock(&self.inner.terminals).clone(),
            relay: lock(&self.inner.relay).clone(),
            calls: lock(&self.inner.calls).map(|(address, _)| address),
            stop: lock(&self.inner.stop).clone(),
            coordinator: lock(&self.inner.coordinator)
                .as_ref()
                .and_then(Weak::upgrade),
            freshness: lock(&self.inner.freshness).clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::{Record, Session};

    use super::*;

    fn session(owner: MachineId) -> AnyRecord {
        AnyRecord::Session(Record {
            owner,
            version: 3,
            deleted: false,
            body: Session {
                id: SessionId(uuid::Uuid::from_u128(1)),
                workspace: WorkspaceId(uuid::Uuid::from_u128(2)),
                terminal: TerminalId(uuid::Uuid::from_u128(3)),
                model: "opus".into(),
                state: SessionState::Working,
                name: None,
                since: Some(1_764_547_200_000),
                folder: None,
                conversation: None,
                transcript: None,
                resumed_from: None,
                account: None,
            },
        })
    }

    fn body(record: AnyRecord) -> Session {
        match record {
            AnyRecord::Session(r) => r.body,
            other => panic!("not a session: {other:?}"),
        }
    }

    #[test]
    fn a_session_whose_owner_is_offline_is_unreachable_and_says_no_time_for_it() {
        let owner = MachineId(uuid::Uuid::from_u128(9));
        let seen = body(as_seen(session(owner), &BTreeSet::new()));
        assert_eq!(seen.state, SessionState::Unreachable);
        assert_eq!(seen.since, None);
        let online = body(as_seen(session(owner), &[owner].into()));
        assert_eq!(online.state, SessionState::Working);
        assert_eq!(online.since, Some(1_764_547_200_000));
    }

    mod settled_expiry {
        use super::*;

        fn offline(state: SessionState, conversation: Option<&str>) -> Record<Session> {
            let AnyRecord::Session(mut r) = session(MachineId(uuid::Uuid::from_u128(9))) else {
                unreachable!()
            };
            r.body.state = state;
            r.body.conversation = conversation.map(String::from);
            r
        }

        fn seen(record: Record<Session>) -> Record<Session> {
            match as_seen(AnyRecord::Session(record), &BTreeSet::new()) {
                AnyRecord::Session(r) => r,
                other => panic!("not a session: {other:?}"),
            }
        }

        #[test]
        fn an_offline_owners_ended_session_with_a_conversation_keeps_its_state_and_age() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let before = offline(state, Some("c-1"));
                let after = seen(before.clone());
                assert_eq!(after, before, "{state:?}");
                assert_eq!(after.body.since, Some(1_764_547_200_000));
                assert!(!after.is_live(), "{state:?}");
            }
        }

        #[test]
        fn an_offline_owners_ended_session_without_a_conversation_is_unreachable() {
            for state in [SessionState::Finished, SessionState::Failed] {
                let after = seen(offline(state, None));
                assert_eq!(after.body.state, SessionState::Unreachable, "{state:?}");
                assert_eq!(after.body.since, None);
            }
        }

        #[test]
        fn an_offline_owners_working_session_with_a_conversation_is_unreachable() {
            let after = seen(offline(SessionState::Working, Some("c-1")));
            assert_eq!(after.body.state, SessionState::Unreachable);
            assert_eq!(after.body.since, None);
        }
    }

    mod relay_service {
        use super::*;
        use crate::factory::vims::relay::Relay;

        struct NoDial;

        impl Dialer for NoDial {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
                Box::pin(async { Err(io::Error::other("no peer is dialled here")) })
            }
        }

        #[test]
        fn the_relay_served_to_peers_is_kept_beside_the_terminals() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Mutex::new(Store::open(dir.path().join("s.db")).unwrap()));
            let me = MachineId(uuid::Uuid::from_u128(1));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            assert!(peers.relay().is_none());
            let relay = Arc::new(Relay::new(
                me,
                store,
                dir.path().join("relay"),
                crate::clock::system(),
                Box::new(|| None),
                None,
                Arc::new(|text: &str| text.to_owned()),
            ));

            peers.serve_relay(relay.clone());

            let served = peers.relay().expect("the relay is served");
            assert_eq!(
                Arc::as_ptr(&served).cast::<()>(),
                Arc::as_ptr(&relay).cast::<()>()
            );
            assert!(!served.owns(foundry_proto::ids::SessionId::random()));
        }
    }
}
