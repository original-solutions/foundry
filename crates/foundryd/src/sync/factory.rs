//! Factory records on links.
//!
//! A link carries factory records beside P1's, under the same rules. Each hello names the highest factory version
//! it holds per owner (`factory_versions`), of its own the newest the link carries. Past the hellos
//! each end sends the factory records it owns above the version the other holds, then keeps sending
//! its own as they are written. A machine sends only factory records it owns, and takes one only
//! from its owner and only when newer, so one relayed by anyone else is
//! refused.
//!
//! A record of a kind that came with a later protocol, such as a
//! `host_session` from [`HOST_SESSIONS_SINCE`] ([`FactoryBody::since`]), goes only on a link in
//! that protocol or later: a link in an older one is sent every other record, and the cursor moves
//! past the ones held back, and one that arrives on it is dropped.
//!
//! Sending stops at the highest factory version sent, so a machine's own factory records must
//! be stored in the order of their versions: a writer takes
//! [`Store::own_next_factory_version`] and applies the record while holding the store's lock
//! once.
//!
//! A run event may carry 64 KB of output, so a factory message is cut by size as well as by
//! count ([`FACTORY_BATCH_BYTES`]): a link refuses a WebSocket message far smaller than
//! [`BATCH`] such events.
//!
//! Each factory status taken from a peer is also told to the [`Freshness`] that
//! [`Peers::hear_statuses`](super::Peers::hear_statuses) was given, which is what counts it as
//! word from the lease's holder.
//!
//! [`Peers::factory_changes`](super::Peers::factory_changes) tells readers that a factory
//! record was stored: at once for one taken from a peer, and within a [`TICK`] for one this
//! machine wrote, which [`watch_own`] looks for while [`Peers::run`](super::Peers::run) runs.
//!
//! [`Freshness`]: crate::factory::status::Freshness
//! [`Store::own_next_factory_version`]: crate::store::Store::own_next_factory_version

use std::collections::BTreeMap;

use foundry_proto::factory::{FactoryBody, FactoryRecord};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::{
    ACCOUNTS_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE, AWAY_SINCE, COUNCIL_ASK_SINCE,
    COUNCIL_SETTLE_SINCE, DIRECTOR_ACTS_SINCE, DIRECTOR_COMMENTS_SINCE, DIRECTOR_MESSAGE_SINCE,
    DIRECTOR_SINCE, DIRECTOR_THREAD_SINCE, FACTORY_RESUME_SINCE, HOST_SESSIONS_SINCE,
    NEWER_KINDS_SINCE, NewerKinds, PROTOCOL, PeerMessage, QUEUE_RECORD_SINCE, RULING_COUNCIL_SINCE,
    RUN_ANSWER_SINCE,
};
use tokio::sync::mpsc::Sender;
use tokio::time::Instant;

use super::{BATCH, Inner, TICK, WARN_EVERY, lock, on_store};
use super::{delivery, pieces};
#[cfg(test)]
use crate::store::Applied;
use crate::store::factory::ToStore;
use crate::store::{Store, StoreError};

/// The most bytes of records, as JSON, one factory message carries, past its first record. A
/// record larger than this goes in a message of its own.
pub const FACTORY_BATCH_BYTES: usize = 256 << 10;

pub(super) fn is_message(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|message| message["type"] == "factory_records")
}

pub(super) async fn versions(inner: &Inner, carries: u16) -> BTreeMap<MachineId, u64> {
    match on_store(&inner.store, |store| store.factory_versions()).await {
        Ok(mut versions) => {
            let held_back = held_back(carries);
            if held_back.is_empty() || !versions.contains_key(&inner.me) {
                return versions;
            }
            let me = inner.me;
            match on_store(&inner.store, move |store| {
                store.highest_factory_version_but(me, &held_back)
            })
            .await
            {
                Ok(Some(carried)) => {
                    versions.insert(me, carried);
                }
                Ok(None) => {
                    versions.remove(&me);
                }
                Err(error) => {
                    tracing::warn!(
                        "sync: cannot read this machine's newest factory record a protocol \
                         {carries} link carries, so its hello names none of its own: {error}"
                    );
                    versions.remove(&me);
                }
            }
            versions
        }
        Err(error) => {
            tracing::warn!("sync: cannot read the factory versions held: {error}");
            BTreeMap::new()
        }
    }
}

fn held_back(carries: u16) -> Vec<&'static str> {
    let mut kinds: Vec<_> = kinds_since()
        .filter(|&(_, since)| since > carries)
        .map(|(kind, _)| kind)
        .collect();
    kinds.dedup();
    kinds
}

#[derive(Default)]
pub(super) struct Carried {
    newest: u64,
    by_protocol: BTreeMap<u16, u64>,
}

pub(super) async fn watch(
    inner: &Inner,
    newest: u64,
    carried: &mut Carried,
) -> Result<(), StoreError> {
    let me = inner.me;
    if carried.newest != newest {
        carried.newest = newest;
        carried.by_protocol.clear();
    }
    for speak in delivery::online_protocols(inner) {
        if carried.by_protocol.contains_key(&speak) {
            continue;
        }
        let held_back = held_back(speak);
        let highest = if held_back.is_empty() {
            newest
        } else {
            on_store(&inner.store, move |store| {
                store.highest_factory_version_but(me, &held_back)
            })
            .await?
            .unwrap_or(0)
        };
        carried.by_protocol.insert(speak, highest);
    }
    delivery::watch(inner, newest, &carried.by_protocol);
    Ok(())
}

const HELD_BACK: [(&str, u16); 16] = [
    ("host_session", HOST_SESSIONS_SINCE),
    ("host_workspace", HOST_SESSIONS_SINCE),
    ("account", ACCOUNTS_SINCE),
    ("director", DIRECTOR_SINCE),
    ("resume_ask", FACTORY_RESUME_SINCE),
    ("schedule_event", AWAY_SINCE),
    ("away_post", AWAY_SINCE),
    ("council_settle", COUNCIL_SETTLE_SINCE),
    ("director_event", DIRECTOR_THREAD_SINCE),
    ("director_message", DIRECTOR_THREAD_SINCE),
    ("director_reply", DIRECTOR_THREAD_SINCE),
    ("director_summary", DIRECTOR_THREAD_SINCE),
    ("director_saved", DIRECTOR_THREAD_SINCE),
    ("queue", QUEUE_RECORD_SINCE),
    ("run_answer", RUN_ANSWER_SINCE),
    ("director_action", DIRECTOR_ACTS_SINCE),
];

const NEWER_OF_A_KIND: [(&str, u16); 7] = [
    ("director_action", DIRECTOR_COMMENTS_SINCE),
    ("director_action", DIRECTOR_MESSAGE_SINCE),
    ("account", ANTIGRAVITY_ACCOUNTS_SINCE),
    ("director_action", COUNCIL_ASK_SINCE),
    ("director_reply", COUNCIL_ASK_SINCE),
    ("director_event", RULING_COUNCIL_SINCE),
    ("director_action", RULING_COUNCIL_SINCE),
];

fn kinds_since() -> impl Iterator<Item = (&'static str, u16)> {
    HELD_BACK.into_iter().chain(NEWER_OF_A_KIND)
}

fn owed(speak: u16) -> Option<u16> {
    kinds_since()
        .map(|(_, since)| since)
        .filter(|&since| since <= speak)
        .max()
}

fn owes(done: u16, speak: u16) -> bool {
    owed(speak).is_some_and(|owed| done < owed)
}

pub(super) struct Asks {
    peer: MachineId,
    from_zero: bool,
    newer_than: Option<u16>,
    pub(super) carries: u16,
}

impl Asks {
    pub(super) fn of(&self, versions: &mut BTreeMap<MachineId, u64>) -> Option<NewerKinds> {
        let held = if self.from_zero {
            versions.remove(&self.peer)
        } else {
            versions.get(&self.peer).copied()
        };
        self.newer_than.map(|done| NewerKinds {
            done,
            held: held.unwrap_or(0),
        })
    }
}

pub(super) async fn from_zero(inner: &Inner, peer: MachineId, speak: Option<u16>) -> Asks {
    match on_store(&inner.store, move |store| store.factory_catch_up(peer)).await {
        Ok(held) => {
            let carries = speak.or(held.spoke).unwrap_or(PROTOCOL);
            let newest = speak.unwrap_or(PROTOCOL);
            Asks {
                peer,
                from_zero: match held.done {
                    Some(done) => owes(done, carries),
                    None => owed(carries).is_some(),
                },
                newer_than: held
                    .done
                    .filter(|&done| newest >= NEWER_KINDS_SINCE && owes(done, newest)),
                carries,
            }
        }
        Err(error) => {
            let carries = speak.unwrap_or(PROTOCOL);
            tracing::warn!(
                "sync: cannot read whether {peer}'s factory records were caught up from zero or \
                 what the last link to it spoke, so this link asks for them from its cursor and \
                 its hello names this machine's newest record a protocol {carries} link \
                 carries: {error}"
            );
            Asks {
                peer,
                from_zero: false,
                newer_than: None,
                carries,
            }
        }
    }
}

/// Notes that the link to `peer` speaks `speak`, so the next link this machine dials to it knows
/// whether to ask from zero ([`from_zero`]). The store is written only when that changes what
/// it holds. A note that cannot be written is a warning: the next dialed link then goes by the
/// last link noted.
pub(super) async fn spoke(inner: &Inner, peer: MachineId, speak: u16) {
    let noted = on_store(&inner.store, move |store| {
        if store.factory_catch_up(peer)?.spoke == Some(speak) {
            return Ok(());
        }
        store.note_factory_link(peer, speak)
    })
    .await;
    if let Err(error) = noted {
        tracing::warn!("sync: cannot note that the link to {peer} speaks {speak}: {error}");
    }
}

/// A catch-up from zero of a peer's factory records that has not yet run to its end on this
/// link.
pub(super) enum Catching {
    EveryKind { end: u64 },
    NewerKinds,
}

impl Catching {
    pub(super) fn new(asks: &Asks, speak: u16, end: Option<u64>) -> Option<Self> {
        if speak >= NEWER_KINDS_SINCE && asks.newer_than.is_some() {
            return Some(Self::NewerKinds);
        }
        let end = end.filter(|&end| end > 0)?;
        asks.from_zero.then_some(Self::EveryKind { end })
    }

    /// Whether a factory message from `peer` that was taken in full, holding `records`, ends
    /// the catch-up: it held the peer's record at the end or, for newer kinds alone, none.
    pub(super) fn ends_with<R: ToStore>(&self, peer: MachineId, records: &[R]) -> bool {
        match self {
            Self::EveryKind { end } => records
                .iter()
                .map(ToStore::record)
                .any(|record| record.owner == peer && record.version >= *end),
            Self::NewerKinds => records.is_empty(),
        }
    }
}

/// Notes that a catch-up of `peer`'s factory records from zero ran to its end on a link in
/// `speak`. A note that cannot be written is a warning, and the next link asks from zero again.
pub(super) async fn caught_up(inner: &Inner, peer: MachineId, speak: u16) {
    match on_store(&inner.store, move |store| {
        store.factory_caught_up(peer, speak)
    })
    .await
    {
        Ok(()) => tracing::info!("sync: caught up on {peer}'s factory records from zero"),
        Err(error) => tracing::warn!(
            "sync: cannot note that {peer}'s factory records were caught up from zero, so the \
             next link asks for them from zero again: {error}"
        ),
    }
}

/// Where a link is in sending this machine's factory records.
pub(super) struct Cursor {
    /// The highest version of this machine's factory records the peer has been sent, or held
    /// back from it because its link's protocol does not carry them.
    sent: u64,
    /// The highest version read into `pending` so far, held back or not.
    read: u64,
    messages: u64,
    /// Records read above `sent`, in version order, that did not fit in the last message.
    pending: Vec<FactoryRecord>,
    /// Whether the batch `pending` came from was full, so more may wait above it.
    more: bool,
    /// When the warning that they cannot be read last went.
    warned: Option<Instant>,
    only: Option<Only>,
}

#[derive(Clone)]
struct Only {
    kinds: Vec<&'static str>,
    upto: u64,
}

impl Cursor {
    /// A cursor for a peer that holds this machine's factory records up to `held`.
    pub(super) fn new(held: u64) -> Self {
        Self {
            sent: held,
            read: held,
            messages: 0,
            pending: Vec::new(),
            more: false,
            warned: None,
            only: None,
        }
    }

    pub(super) fn sent(&self) -> u64 {
        self.sent
    }

    fn again(asked: NewerKinds, speak: u16) -> Self {
        let mut kinds: Vec<_> = kinds_since()
            .filter(|&(_, since)| asked.done < since && since <= speak)
            .map(|(kind, _)| kind)
            .collect();
        kinds.dedup();
        Self {
            more: true,
            only: Some(Only {
                kinds,
                upto: asked.held,
            }),
            ..Self::new(0)
        }
    }

    fn waits(&self) -> bool {
        self.more || !self.pending.is_empty()
    }
}

pub(super) struct Feed {
    own: Cursor,
    again: Option<Cursor>,
    ended: u64,
}

impl Feed {
    pub(super) fn new(held: u64, newer_kinds: Option<NewerKinds>, speak: u16) -> Self {
        let asked = newer_kinds.filter(|_| speak >= NEWER_KINDS_SINCE);
        Self {
            own: Cursor::new(asked.map_or(held, |asked| asked.held)),
            again: asked.map(|asked| Cursor::again(asked, speak)),
            ended: 0,
        }
    }

    pub(super) fn own(&self) -> &Cursor {
        &self.own
    }

    pub(super) fn resends(&self) -> bool {
        self.again.is_some()
    }

    pub(super) async fn owes(&self, inner: &Inner) -> bool {
        let Some(only) = self.again.as_ref().and_then(|again| again.only.clone()) else {
            return false;
        };
        let me = inner.me;
        on_store(&inner.store, move |store| {
            store.factory_of_kinds_since(me, &only.kinds, 0, only.upto, 1)
        })
        .await
        .map_or(true, |records| !records.is_empty())
    }

    pub(super) fn messages(&self) -> u64 {
        self.own.messages + self.again.as_ref().map_or(0, |again| again.messages) + self.ended
    }
}

pub(super) async fn feed(
    inner: &Inner,
    send: &Sender<String>,
    peer: MachineId,
    speak: u16,
    feed: &mut Feed,
    room: bool,
) -> Sent {
    let before = feed.own.sent;
    let own = send_own(inner, send, peer, speak, &mut feed.own, room).await;
    let Some(again) = &mut feed.again else {
        return own;
    };
    if own != Sent::Done {
        return own;
    }
    if feed.own.sent != before {
        return Sent::More;
    }
    let messages = again.messages;
    let sent = send_own(inner, send, peer, speak, again, room).await;
    if sent != Sent::Done || again.waits() {
        return sent;
    }
    if !room || again.messages != messages {
        return Sent::More;
    }
    let ended = match encode_fitting(speak, &[], FACTORY_BATCH_BYTES) {
        Ok((_, text)) => text,
        Err(error) => {
            tracing::warn!("sync: {peer} is not told its catch-up ended: {error}");
            return Sent::Done;
        }
    };
    if !pieces::send(send, speak, ended).await {
        return Sent::Closed;
    }
    feed.ended = again.messages + 1;
    feed.again = None;
    Sent::Done
}

/// What one round of [`send_own`] did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Sent {
    /// The link closed.
    Closed,
    /// Every factory record of this machine's that could be read has been sent.
    Done,
    /// More wait: the next round should come as soon as the message just sent has left the
    /// link's queue, not a [`TICK`] later.
    More,
}

/// Sends one message of this machine's factory records above the cursor to `peer`, on a link
/// in protocol `speak`: as many as fit in [`FACTORY_BATCH_BYTES`], from a batch of at most
/// [`BATCH`] read and kept on the cursor until all of it is sent. One message a round, and only
/// when the last one has left the link's queue (`room`), so a long catch-up leaves room
/// for the link's settings, its check of the machine list and P1's records, and none of them
/// waits behind more than one factory message. It says [`Sent::More`] while more wait, so the
/// round comes again once that message has left. Nothing goes when nothing is new: the P1 heartbeat keeps the link alive. A record
/// of a kind the link's protocol does not carry ([`FactoryBody::since`]) is not sent, and the
/// cursor moves past it, so a batch of only such records sends no message.
///
/// A factory record of this machine's own that cannot be read stops the send at the batch that
/// holds it, as it does for P1's records, with a warning once a minute.
pub(super) async fn send_own(
    inner: &Inner,
    send: &Sender<String>,
    peer: MachineId,
    speak: u16,
    cursor: &mut Cursor,
    room: bool,
) -> Sent {
    if !room {
        return if cursor.waits() {
            Sent::More
        } else {
            Sent::Done
        };
    }
    if cursor.pending.is_empty() {
        let (me, above, only) = (inner.me, cursor.sent, cursor.only.clone());
        match on_store(&inner.store, move |store| match only {
            None => store.factory_since(me, above, BATCH),
            Some(Only { kinds, upto }) => {
                store.factory_of_kinds_since(me, &kinds, above, upto, BATCH)
            }
        })
        .await
        {
            Ok(batch) => {
                cursor.more = batch.len() == BATCH;
                if let Some(last) = batch.last() {
                    cursor.read = last.version;
                }
                cursor.pending = batch;
            }
            Err(error) => {
                if cursor.warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
                    tracing::warn!(
                        "sync: this machine's factory records above version {above} cannot be \
                         read, so {peer} is not sent them: {error}"
                    );
                    cursor.warned = Some(Instant::now());
                }
                return Sent::Done;
            }
        }
    }
    // A record the link's protocol does not carry is held back before the cut, so a message is
    // never cut short by records it does not hold; the cursor still moves past them.
    cursor.pending.retain(|record| record.body.since() <= speak);
    let (count, text) = if cursor.pending.is_empty() {
        (0, String::new())
    } else {
        match encode_fitting(speak, &cursor.pending, FACTORY_BATCH_BYTES) {
            Ok(encoded) => encoded,
            Err(error) => {
                if cursor.warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
                    tracing::warn!(
                        "sync: this machine's factory records above version {} cannot be \
                         written, so {peer} is not sent them: {error}",
                        cursor.sent
                    );
                    cursor.warned = Some(Instant::now());
                }
                return Sent::Done;
            }
        }
    };
    let rest = cursor.pending.split_off(count);
    let records = std::mem::replace(&mut cursor.pending, rest);
    // With the rest of the batch still to send, the cursor stops at the last record sent;
    // with none left, at the last record read, held back or not.
    let newest = match records.last() {
        Some(record) if !cursor.pending.is_empty() => record.version,
        _ => cursor.read,
    };
    if !records.is_empty() && !pieces::send(send, speak, text).await {
        return Sent::Closed;
    }
    if !records.is_empty() {
        cursor.messages += 1;
    }
    cursor.sent = cursor.sent.max(newest);
    if cursor.waits() {
        Sent::More
    } else {
        Sent::Done
    }
}

fn encode_fitting(
    protocol: u16,
    records: &[FactoryRecord],
    budget: usize,
) -> serde_json::Result<(usize, String)> {
    const NO_RECORDS: &[u8] = br#""records":[]"#;
    let envelope = serde_json::to_vec(&PeerMessage::FactoryRecords {
        protocol,
        records: Vec::new(),
    })?;
    let at = envelope
        .windows(NO_RECORDS.len())
        .position(|window| window == NO_RECORDS)
        .map(|start| start + NO_RECORDS.len() - 1)
        .ok_or_else(|| <serde_json::Error as serde::ser::Error>::custom("no records array"))?;
    let mut buf = Vec::with_capacity((records.len() * 384).min(budget + 1024));
    buf.extend_from_slice(&envelope[..at]);
    let mut used = 0usize;
    let mut count = 0usize;
    for (i, record) in records.iter().enumerate() {
        let mark = buf.len();
        if i > 0 {
            buf.push(b',');
        }
        let start = buf.len();
        serde_json::to_writer(&mut buf, record)?;
        let len = buf.len() - start;
        used += len;
        if used > budget && i > 0 {
            buf.truncate(mark);
            break;
        }
        count = i + 1;
        if used > budget {
            break;
        }
    }
    buf.extend_from_slice(&envelope[at..]);
    let text = String::from_utf8(buf).expect("serde_json emits valid utf-8");
    Ok((count, text))
}

const TAKE_CHUNK: usize = 250;

/// Takes the factory records in a message from `peer`, which sent it on a link in protocol
/// `speak`, each only if `peer` owns it and it is newer, and tells
/// [`Peers::factory_changes`](super::Peers::factory_changes) when any was stored. A record
/// `peer` does not own, or whose key another machine holds, is refused with a warning, as a P1
/// record is. A record that cannot be stored is an error, and nothing after it is taken: the
/// store then holds a prefix of the peer's factory records, and the next link's hello asks
/// again for the rest.
///
/// Each factory status stored is told to the [`Freshness`](crate::factory::status::Freshness)
/// [`Peers::hear_statuses`](super::Peers::hear_statuses) was given, under the store's lock
/// beside the tell of [`Peers::factory_changes`](super::Peers::factory_changes), so a take a
/// closing link drops still tells of every status it stored. A status refused or stale tells
/// it nothing, so only a status that is stored counts as word from its holder.
///
/// A record of a kind the link's protocol does not carry ([`FactoryBody::since`]) is dropped.
pub(super) async fn take<R: ToStore + Send + 'static>(
    inner: &Inner,
    peer: MachineId,
    speak: u16,
    records: Vec<R>,
) -> Result<(), String> {
    let mut kept = Vec::with_capacity(records.len());
    for record in records {
        let body = &record.record().body;
        if body.since() > speak {
            tracing::debug!(
                "sync: {peer} sent a {} factory record on a protocol {speak} link; dropped",
                body.kind()
            );
            continue;
        }
        kept.push(record);
    }
    if kept.is_empty() {
        return Ok(());
    }
    let mut remaining = kept;
    while !remaining.is_empty() {
        let rest = if remaining.len() > TAKE_CHUNK {
            remaining.split_off(TAKE_CHUNK)
        } else {
            Vec::new()
        };
        let chunk = std::mem::replace(&mut remaining, rest);
        let changed = inner.factory_changed.clone();
        let freshness = lock(&inner.freshness).clone();
        let applied = on_store(&inner.store, move |store| {
            let mut any_stored = false;
            let result = store.apply_factory_batch(
                &chunk,
                peer,
                |record| {
                    any_stored = true;
                    if let (Some(freshness), FactoryBody::Status(status)) =
                        (&freshness, &record.body)
                    {
                        freshness.received(status);
                    }
                },
                |record| {
                    if record.owner == peer {
                        tracing::warn!(
                            "sync: {peer} sent a {} factory record whose key another machine holds; refused",
                            record.body.kind()
                        );
                    } else {
                        tracing::warn!(
                            "sync: {peer} sent a {} factory record owned by {}; refused",
                            record.body.kind(),
                            record.owner
                        );
                    }
                },
            );
            if any_stored {
                super::tell(&changed);
            }
            result
        })
        .await;
        applied.map_err(|error| format!("a factory record from {peer} not stored: {error}"))?;
    }
    Ok(())
}

/// Tells [`Peers::factory_changes`](super::Peers::factory_changes) within a [`TICK`] each time
/// this machine has stored factory records of its own, until the returned future is dropped.
/// What is held when it starts is not told. It reads the records above the newest it has seen,
/// through the owner's index, and reads the highest version held per owner, which parses no
/// record, only at the start and when that read fails: a factory record of its own that this
/// build cannot read does not stop it.
pub(super) async fn watch_own(inner: &Inner) {
    let me = inner.me;
    let mut seen: Option<u64> = None;
    let mut carried = Carried::default();
    let mut warned: Option<Instant> = None;
    let mut every = tokio::time::interval(TICK);
    loop {
        every.tick().await;
        let above = seen;
        let newest = on_store(&inner.store, move |store| newest_own(store, me, above)).await;
        let read = match newest {
            Ok(newest) => {
                if seen.is_some_and(|seen| seen != newest) {
                    super::tell(&inner.factory_changed);
                }
                seen = Some(newest);
                watch(inner, newest, &mut carried).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = read
            && warned.is_none_or(|at| at.elapsed() >= WARN_EVERY)
        {
            tracing::warn!(
                "sync: cannot read this machine's factory versions, to tell of changes or to name \
                 the peers left behind: {error}"
            );
            warned = Some(Instant::now());
        }
    }
}

/// The highest version of `me`'s own factory records: the newest of at most [`BATCH`] above
/// `seen`, so a burst is read a batch a tick, or, with nothing seen yet or a record above `seen`
/// that cannot be read, the highest version held, which parses no record. When that cannot be
/// read either, which a row of another owner's whose version is not a whole number can cause
/// (an owner that cannot be read is left out of it instead), `me`'s own records above `seen` are
/// read to the last.
fn newest_own(store: &mut Store, me: MachineId, seen: Option<u64>) -> Result<u64, StoreError> {
    if let Some(seen) = seen
        && let Ok(batch) = store.factory_since(me, seen, BATCH)
    {
        return Ok(batch.last().map_or(seen, |record| record.version));
    }
    if let Ok(versions) = store.factory_versions() {
        return Ok(versions.get(&me).copied().unwrap_or(0));
    }
    let mut newest = seen.unwrap_or(0);
    loop {
        let batch = store.factory_since(me, newest, BATCH)?;
        let Some(last) = batch.last() else {
            return Ok(newest);
        };
        newest = last.version;
        if batch.len() < BATCH {
            return Ok(newest);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, ProjectFactory, RunEvent, RunId};
    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use foundry_proto::messages::MIN_PROTOCOL;
    use foundry_proto::settings::{Machine, Project};
    use futures::future::BoxFuture;

    use super::*;
    use crate::attention::{Attention, Marks};
    use crate::clock::{Clock, FakeClock};
    use crate::coordinator::Coordinator;
    use crate::factory::status::{self, Freshness, PassResults};
    use crate::lock::lock;
    use crate::raise::Kind;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn records_a_take_stored_before_it_was_cancelled_still_tell_factory_changes() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let peers = Peers::new(
            MachineId::random(),
            Arc::new(Mutex::new(store)),
            Arc::new(NoDial),
        );
        let peer = MachineId::random();
        let records: Vec<FactoryRecord> = (1..=2000)
            .map(|version| FactoryRecord {
                owner: peer,
                ..event(version, 10)
            })
            .collect();
        let mut changes = peers.factory_changes();
        changes.borrow_and_update();

        let taking = {
            let peers = peers.clone();
            tokio::spawn(async move { take(&peers.inner, peer, MIN_PROTOCOL, records).await })
        };
        // Cancel the take, as a link that ends drops it, once it has stored a record and while
        // it waits on the store.
        loop {
            let aborted = {
                let store = lock(&peers.inner.store);
                let stored = store.factory_versions().unwrap().contains_key(&peer);
                if stored {
                    taking.abort();
                }
                stored
            };
            if aborted {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(
            taking.await.is_err_and(|e| e.is_cancelled()),
            "the take ended first"
        );
        assert!(
            changes.has_changed().unwrap(),
            "records stored before the cancel were never told"
        );
    }

    fn taking_peer() -> (tempfile::TempDir, Peers, MachineId) {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let peers = Peers::new(
            MachineId::random(),
            Arc::new(Mutex::new(store)),
            Arc::new(NoDial),
        );
        (data, peers, MachineId::random())
    }

    fn versions_held(peers: &Peers, peer: MachineId) -> Vec<u64> {
        let store = lock(&peers.inner.store);
        let mut versions = Vec::new();
        let mut above = 0;
        loop {
            let batch = store.factory_since(peer, above, BATCH).unwrap();
            let Some(last) = batch.last() else {
                return versions;
            };
            above = last.version;
            versions.extend(batch.iter().map(|record| record.version));
        }
    }

    #[tokio::test]
    async fn a_take_across_several_chunks_stores_every_record_and_tells_factory_changes() {
        let (_data, peers, peer) = taking_peer();
        let last = u64::try_from(2 * TAKE_CHUNK + 1).unwrap();
        let records: Vec<FactoryRecord> = (1..=last)
            .map(|version| FactoryRecord {
                owner: peer,
                ..event(version, 10)
            })
            .collect();
        let mut changes = peers.factory_changes();
        changes.borrow_and_update();

        take(&peers.inner, peer, MIN_PROTOCOL, records)
            .await
            .unwrap();

        assert_eq!(versions_held(&peers, peer), (1..=last).collect::<Vec<_>>());
        assert!(changes.has_changed().unwrap(), "the take was never told");
    }

    #[tokio::test]
    async fn a_take_that_fails_in_a_later_chunk_keeps_what_it_stored_before_and_errs() {
        let (_data, peers, peer) = taking_peer();
        let bad = TAKE_CHUNK + 50;
        let records: Vec<FactoryRecord> = (1..=u64::try_from(2 * TAKE_CHUNK + 1).unwrap())
            .map(|version| FactoryRecord {
                owner: peer,
                ..event(version, 10)
            })
            .enumerate()
            .map(|(i, record)| {
                if i == bad {
                    FactoryRecord {
                        version: u64::MAX,
                        ..record
                    }
                } else {
                    record
                }
            })
            .collect();
        let mut changes = peers.factory_changes();
        changes.borrow_and_update();

        let taken = take(&peers.inner, peer, MIN_PROTOCOL, records).await;

        assert!(taken.is_err(), "a record that cannot be stored was taken");
        let stored = u64::try_from(bad).unwrap();
        assert_eq!(
            versions_held(&peers, peer),
            (1..=stored).collect::<Vec<_>>()
        );
        assert!(
            changes.has_changed().unwrap(),
            "the stored prefix was never told"
        );
    }

    /// Marks nothing: every session and workspace is a person's.
    struct NoMarks;

    impl Marks for NoMarks {
        fn factory_session(&self, _: SessionId) -> Option<ProjectId> {
            None
        }

        fn factory_workspace(&self, _: WorkspaceId) -> Option<ProjectId> {
            None
        }
    }

    const MINUTE: Duration = Duration::from_secs(60);

    /// This machine, its store and peers told of statuses, a project whose factory is on with
    /// this machine acting, and an attention list over them on a clock the test moves.
    struct Heard {
        _data: tempfile::TempDir,
        peers: Peers,
        clock: Arc<FakeClock>,
        freshness: Arc<Freshness>,
        attention: Attention,
        project: ProjectId,
    }

    impl Heard {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let project = Project {
                id: ProjectId::random(),
                name: "foundry".into(),
                repo: "https://github.com/o/foundry.git".into(),
                login: None,
            };
            let mut settings = store.settings().unwrap();
            settings.projects.push(project.clone());
            settings.project_factory.insert(
                project.id,
                ProjectFactory {
                    on: true,
                    logins: vec!["octocat".into()],
                    paused: false,
                    ..Default::default()
                },
            );
            settings.priority = vec![me];
            settings.seq += 1;
            assert!(store.apply_settings(settings).unwrap());
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            let clock = Arc::new(FakeClock::new());
            let dyn_clock: Arc<dyn Clock> = clock.clone();
            let freshness = Arc::new(Freshness::new(dyn_clock.clone()));
            peers.hear_statuses(freshness.clone());
            let attention = Attention::new(me, store, peers.clone(), coordinator).with_factory(
                dyn_clock,
                freshness.clone(),
                Arc::new(NoMarks),
            );
            Self {
                _data: data,
                peers,
                clock,
                freshness,
                attention,
                project: project.id,
            }
        }

        fn status(&self, owner: MachineId, version: u64, pass: u64) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::Status(status::build(PassResults {
                    generation: 1,
                    pass,
                    ..PassResults::new(self.project)
                })),
            }
        }

        async fn idle(&self) -> bool {
            let items = self.attention.items().await.unwrap();
            items.iter().any(|item| item.kind == Kind::FactoryIdle)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_taken_at_9_minutes_keeps_factory_idle_away_at_10() {
        let heard = Heard::new();
        let peer = MachineId::random();
        heard.clock.advance(9 * MINUTE);

        take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(peer, 1, 1)],
        )
        .await
        .unwrap();
        heard.clock.advance(MINUTE);

        assert!(!heard.idle().await, "idle 1 minute after the holder's word");
        heard.clock.advance(10 * MINUTE);
        assert!(heard.idle().await, "the list never raises it");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_refused_or_stale_tells_freshness_nothing() {
        let heard = Heard::new();
        let (peer, other) = (MachineId::random(), MachineId::random());
        heard.clock.advance(5 * MINUTE);

        // Owned by another machine than the one that sent it.
        take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(other, 1, 1)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), 5 * MINUTE);

        // Stored: heard now. Then the same version again with a higher pass: stale.
        take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(peer, 3, 1)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), Duration::ZERO);
        heard.clock.advance(3 * MINUTE);
        take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(peer, 3, 2)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), 3 * MINUTE);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_take_that_fails_part_way_through_a_chunk_tells_of_the_records_it_stored_before() {
        let heard = Heard::new();
        let peer = MachineId::random();
        heard.clock.advance(5 * MINUTE);
        let mut changes = heard.peers.factory_changes();
        changes.borrow_and_update();
        let unstorable = FactoryRecord {
            owner: peer,
            version: u64::MAX,
            ..event(2, 10)
        };
        let after = FactoryRecord {
            owner: peer,
            ..event(3, 10)
        };

        let taken = take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(peer, 1, 1), unstorable, after],
        )
        .await;

        assert!(taken.is_err(), "a record that cannot be stored was taken");
        assert_eq!(versions_held(&heard.peers, peer), vec![1]);
        assert!(
            changes.has_changed().unwrap(),
            "the stored status was never told"
        );
        assert_eq!(heard.freshness.since_holding(heard.project), Duration::ZERO);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_take_of_stored_refused_and_stale_records_together_stores_and_tells_only_the_new() {
        let heard = Heard::new();
        let (peer, other) = (MachineId::random(), MachineId::random());
        heard.clock.advance(5 * MINUTE);
        let own = |version| FactoryRecord {
            owner: peer,
            ..event(version, 10)
        };
        let relayed = FactoryRecord {
            owner: other,
            ..event(2, 10)
        };
        let mut changes = heard.peers.factory_changes();
        changes.borrow_and_update();

        take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![
                own(1),
                heard.status(other, 2, 1),
                relayed,
                heard.status(peer, 3, 1),
                own(1),
            ],
        )
        .await
        .unwrap();

        assert_eq!(versions_held(&heard.peers, peer), vec![1, 3]);
        assert!(versions_held(&heard.peers, other).is_empty());
        assert!(changes.has_changed().unwrap(), "the take was never told");
        assert_eq!(heard.freshness.since_holding(heard.project), Duration::ZERO);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_a_take_stored_before_it_was_dropped_still_tells_freshness() {
        use std::future::Future as _;
        use std::task::{Context, Poll, Waker};

        let heard = Heard::new();
        let peer = MachineId::random();
        heard.clock.advance(5 * MINUTE);

        // Polled once by hand, which hands the record to the store's thread, and never
        // again: a take a closing link drops while it waits on the store.
        let mut taking = Box::pin(take(
            &heard.peers.inner,
            peer,
            MIN_PROTOCOL,
            vec![heard.status(peer, 1, 1)],
        ));
        let mut cx = Context::from_waker(Waker::noop());
        // The store held across the poll: the store's thread cannot end the write, and the
        // take its wait, before the poll returns, however loaded the machine is.
        let held = lock(&heard.peers.inner.store);
        assert!(matches!(taking.as_mut().poll(&mut cx), Poll::Pending));
        drop(held);
        let end = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let stored = lock(&heard.peers.inner.store)
                .factory_versions()
                .unwrap()
                .get(&peer)
                == Some(&1);
            if stored {
                break;
            }
            assert!(
                std::time::Instant::now() < end,
                "the status was never stored"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(taking);

        assert_eq!(
            heard.freshness.since_holding(heard.project),
            Duration::ZERO,
            "a stored status was never told to freshness"
        );
    }

    fn fitting(records: &[FactoryRecord], budget: usize) -> usize {
        let (count, text) = encode_fitting(MIN_PROTOCOL, records, budget).unwrap();
        let expected = PeerMessage::FactoryRecords {
            protocol: MIN_PROTOCOL,
            records: records[..count].to_vec(),
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::to_value(&expected).unwrap(),
            "the encoded message is not the one serde makes of the same records"
        );
        match serde_json::from_str::<PeerMessage>(&text).unwrap() {
            PeerMessage::FactoryRecords {
                protocol,
                records: sent,
            } => {
                assert_eq!(protocol, MIN_PROTOCOL);
                assert_eq!(sent, records[..count]);
            }
            other => panic!("encoded as {other:?}"),
        }
        count
    }

    fn event(version: u64, output: usize) -> FactoryRecord {
        FactoryRecord {
            owner: MachineId::random(),
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: RunId::new("original-solutions/foundry", 132, 1).unwrap(),
                generation: 1,
                ts: "2026-11-24T05:16:30.000Z".into(),
                ms: 1_795_497_390_000,
                event: "gate_failed".into(),
                data: serde_json::json!({ "output": "x".repeat(output) }),
                cause: None,
            }),
        }
    }

    #[test]
    fn records_that_fit_the_budget_go_in_one_message() {
        let records: Vec<FactoryRecord> = (1..=3).map(|v| event(v, 10)).collect();
        assert_eq!(fitting(&records, FACTORY_BATCH_BYTES), 3);
        assert_eq!(fitting(&[], FACTORY_BATCH_BYTES), 0);
    }

    #[test]
    fn a_message_stops_before_the_record_that_passes_the_budget() {
        let records: Vec<FactoryRecord> = (1..=4).map(|v| event(v, 1000)).collect();
        let one = serde_json::to_vec(&records[0]).unwrap().len();
        assert_eq!(fitting(&records, one * 2 + 1), 2);
        assert_eq!(fitting(&records, one * 2), 2);
    }

    #[test]
    fn newest_own_reads_its_own_records_to_the_last_when_another_owners_row_stops_the_versions_held()
     {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("foundry.db");
        let mut store = Store::open(&path).unwrap();
        let (me, other) = (MachineId::random(), MachineId::random());
        let own = u64::try_from(BATCH).unwrap() + 1;
        for version in 1..=own {
            let record = FactoryRecord {
                owner: me,
                ..event(version, 10)
            };
            assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
        }
        let record = FactoryRecord {
            owner: other,
            ..event(7, 10)
        };
        assert_eq!(
            store.apply_factory(&record, other).unwrap(),
            Applied::Stored
        );
        // A version that is not a whole number, which only a corrupt file leaves, on the other
        // owner's row: the highest version held per owner cannot be read, `me`'s records can.
        let changed = rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE factory_records SET version = 'seven' WHERE owner = ?1",
                rusqlite::params![other.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert!(store.factory_versions().is_err());

        assert_eq!(newest_own(&mut store, me, None).unwrap(), own);
    }

    #[test]
    fn a_record_larger_than_the_budget_goes_alone() {
        let records = vec![event(1, 5000), event(2, 10)];
        assert_eq!(fitting(&records, 100), 1);
    }

    #[test]
    fn a_batch_of_run_events_with_64_kb_of_output_each_is_cut_under_the_budget() {
        let records: Vec<FactoryRecord> = (1..=200).map(|v| event(v, 64 * 1024)).collect();
        let n = fitting(&records, FACTORY_BATCH_BYTES);
        assert!(n > 1 && n < records.len(), "{n} of them in one message");
        let message = PeerMessage::FactoryRecords {
            protocol: MIN_PROTOCOL,
            records: records[..n].to_vec(),
        };
        let size = serde_json::to_vec(&message).unwrap().len();
        assert!(
            size <= FACTORY_BATCH_BYTES + 1024,
            "a message of {size} bytes"
        );
    }

    fn host_run(version: u64) -> FactoryRecord {
        use foundry_proto::factory::{HostRun, HostRunBody, VimsRun};

        FactoryRecord {
            owner: MachineId::random(),
            version,
            body: FactoryBody::HostRun(HostRun {
                run: RunId::new("Trilogy-Care/tc-supplier-portal-v2", 1680, 1).unwrap(),
                generation: version,
                body: HostRunBody::Vims(VimsRun::default()),
            }),
        }
    }

    /// Peers over a fresh store holding `records` as this machine's own.
    fn holding_own(records: Vec<FactoryRecord>) -> (tempfile::TempDir, Peers) {
        let data = tempfile::tempdir().unwrap();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let me = MachineId::random();
        for record in records {
            let record = FactoryRecord {
                owner: me,
                ..record
            };
            assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
        }
        let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
        (data, peers)
    }

    /// Every round of [`send_own`] to a peer on `speak` from a cursor at nothing, until it is
    /// done: the versions of the records sent, and where the cursor ends.
    async fn sent_to(peers: &Peers, speak: u16) -> (Vec<u64>, u64) {
        let (send, mut recv) = tokio::sync::mpsc::channel::<String>(64);
        let mut cursor = Cursor::new(0);
        while send_own(
            &peers.inner,
            &send,
            MachineId::random(),
            speak,
            &mut cursor,
            true,
        )
        .await
            == Sent::More
        {}
        drop(send);
        let mut versions = Vec::new();
        while let Some(text) = recv.recv().await {
            let message: PeerMessage = serde_json::from_str(&text).unwrap();
            let PeerMessage::FactoryRecords { protocol, records } = message else {
                panic!("{text}");
            };
            assert_eq!(protocol, speak);
            assert!(!records.is_empty(), "an empty message was sent: {text}");
            versions.extend(records.iter().map(|record| record.version));
        }
        (versions, cursor.sent)
    }

    mod host_session_links {
        use foundry_proto::factory::{
            HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
        };
        use foundry_proto::messages::HOST_SESSIONS_SINCE;
        use foundry_proto::state::SessionState;

        use super::*;

        fn host_session(version: u64) -> FactoryRecord {
            let owner = MachineId::random();
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::HostSession(HostSession {
                    session: SessionId::random(),
                    generation: 1,
                    owner,
                    workspace: WorkspaceId::random(),
                    project: ProjectId::random(),
                    task: SessionTask::Manual,
                    state: SessionState::Starting,
                    since: None,
                    offset: 0,
                    prompts: 0,
                    steps: SessionSteps::default(),
                    sent: None,
                    acted: None,
                    keyboard: Keyboard::Factory,
                    open: None,
                    power: Power::Running,
                    pane: None,
                    stop_pending: false,
                    prompt_unconfirmed: false,
                    fresh_resume: false,
                    failure: None,
                    attempts: Default::default(),
                }),
            }
        }

        fn host_workspace(version: u64) -> FactoryRecord {
            let owner = MachineId::random();
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::ManualWorkspace(ManualWorkspace {
                    workspace: WorkspaceId::random(),
                    owner,
                    vims_id: None,
                    name: "foundry-manual-ab12".into(),
                    project: ProjectId::random(),
                    branch: "tom/relay-check".into(),
                    source: "tpl_foundry@sha256:aa".into(),
                    vcpu: Some(4),
                    power: Power::Unknown,
                    created: None,
                    setup_failed: false,
                    removal_asked: false,
                    removed: false,
                }),
            }
        }

        fn owned_by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            let body = match record.body {
                FactoryBody::HostSession(session) => {
                    FactoryBody::HostSession(HostSession { owner, ..session })
                }
                FactoryBody::ManualWorkspace(workspace) => {
                    FactoryBody::ManualWorkspace(ManualWorkspace { owner, ..workspace })
                }
                body => body,
            };
            FactoryRecord {
                owner,
                body,
                ..record
            }
        }

        fn mine(records: Vec<FactoryRecord>) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records {
                let record = owned_by(me, record);
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        #[tokio::test]
        async fn a_batch_of_only_held_back_records_sends_nothing_and_moves_on() {
            let count = u64::try_from(BATCH).unwrap() + 5;
            let mut records: Vec<FactoryRecord> = (1..=count).map(host_session).collect();
            records.push(event(count + 1, 10));
            let (_data, peers) = mine(records);
            assert_eq!(
                sent_to(&peers, MIN_PROTOCOL).await,
                (vec![count + 1], count + 1)
            );
        }

        #[tokio::test]
        async fn a_hello_names_for_this_machine_its_newest_record_of_a_kind_the_link_carries() {
            let (_data, peers) = mine(vec![
                event(1, 10),
                host_run(2),
                host_session(3),
                host_workspace(4),
            ]);
            let me = peers.inner.me;
            let other = MachineId::random();
            let theirs = owned_by(other, host_session(7));
            assert_eq!(
                lock(&peers.inner.store)
                    .apply_factory(&theirs, other)
                    .unwrap(),
                Applied::Stored
            );
            for (speak, own) in [
                (HOST_SESSIONS_SINCE, 4),
                (HOST_SESSIONS_SINCE - 1, 2),
                (MIN_PROTOCOL, 2),
            ] {
                let named = versions(&peers.inner, speak).await;
                assert_eq!(
                    named,
                    BTreeMap::from([(me, own), (other, 7)]),
                    "protocol {speak}"
                );
            }
        }

        #[tokio::test]
        async fn a_hello_on_a_link_that_carries_none_of_this_machines_records_names_none_of_its_own()
         {
            let (_data, peers) = mine(vec![host_session(1), host_workspace(2)]);
            let me = peers.inner.me;
            assert!(
                versions(&peers.inner, HOST_SESSIONS_SINCE - 1)
                    .await
                    .is_empty()
            );
            assert_eq!(
                versions(&peers.inner, HOST_SESSIONS_SINCE).await,
                BTreeMap::from([(me, 2)])
            );
        }

        #[test]
        fn every_kind_a_link_holds_back_is_held_back_and_owed_a_catch_up_from_zero() {
            let mut samples = vec![
                event(1, 10).body,
                FactoryBody::Status(status::build(PassResults::new(ProjectId::random()))),
                FactoryBody::Held(foundry_proto::factory::MachineHeld::default()),
                FactoryBody::Turn(foundry_proto::factory::SessionTurn {
                    session: SessionId::random(),
                    workspace: WorkspaceId::random(),
                    project: ProjectId::random(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                }),
                host_run(2).body,
                host_session(3).body,
                host_workspace(4).body,
                super::accounts::account(5).body,
                super::director::director(6).body,
                FactoryBody::ResumeAsk(foundry_proto::factory::ResumeAsk {
                    run: foundry_proto::factory::RunId::new("acme/widgets", 7, 1).unwrap(),
                    generation: 1,
                    session: SessionId::random(),
                    asked_by: foundry_proto::factory::ResumeAsker::Card {
                        machine: MachineId::random(),
                    },
                    message: None,
                    state: foundry_proto::factory::ResumeState::Starting,
                    used: Vec::new(),
                    public_reason: false,
                }),
                super::away::schedule_event(7).body,
                super::away::away_post(8).body,
                super::settle_from_foundry::settle(MachineId::random(), 9).body,
                super::merge_queue::queue(10).body,
                super::run_answers::answer(MachineId::random(), 11).body,
                super::director_acts::action(MachineId::random(), 12).body,
            ];
            let thread = super::director_thread::thread(MachineId::random(), 7);
            samples.extend(thread.into_iter().map(|record| record.body));
            let refused =
                serde_json::from_value::<FactoryBody>(serde_json::json!({"kind": "", "body": {}}))
                    .unwrap_err()
                    .to_string();
            let (_, listed) = refused.split_once("expected one of ").expect(&refused);
            let every: std::collections::BTreeSet<&str> = listed
                .split(", ")
                .map(|kind| kind.trim_matches('`'))
                .collect();
            let mut kinds = std::collections::BTreeSet::new();
            for body in &samples {
                kinds.insert(body.kind());
                let held = HELD_BACK.contains(&(body.kind(), body.since()));
                assert_eq!(held, body.since() > MIN_PROTOCOL, "{}", body.kind());
                if held {
                    assert_eq!(owed(body.since()), Some(body.since()), "{}", body.kind());
                }
            }
            assert_eq!(kinds.len(), samples.len());
            assert_eq!(kinds, every, "one sample of each kind FactoryBody reads");
            assert_eq!(
                HELD_BACK.len(),
                samples
                    .iter()
                    .filter(|body| body.since() > MIN_PROTOCOL)
                    .count()
            );
            assert_eq!(owed(MIN_PROTOCOL), None);
        }

        #[tokio::test]
        async fn a_link_below_host_sessions_since_is_sent_no_host_session_or_host_workspace_record()
        {
            let (_data, peers) = mine(vec![
                event(1, 10),
                host_session(2),
                host_run(3),
                host_workspace(4),
                event(5, 10),
            ]);
            assert_eq!(
                sent_to(&peers, HOST_SESSIONS_SINCE - 1).await,
                (vec![1, 3, 5], 5)
            );
            assert_eq!(
                sent_to(&peers, HOST_SESSIONS_SINCE).await,
                (vec![1, 2, 3, 4, 5], 5)
            );
        }

        #[tokio::test]
        async fn a_host_session_or_host_workspace_record_from_a_link_below_host_sessions_since_is_dropped()
         {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            let held = || {
                lock(&peers.inner.store)
                    .factory_since(peer, 0, BATCH)
                    .unwrap()
                    .iter()
                    .map(|record| record.version)
                    .collect::<Vec<_>>()
            };
            take(
                &peers.inner,
                peer,
                HOST_SESSIONS_SINCE - 1,
                vec![
                    owned_by(peer, host_session(1)),
                    owned_by(peer, host_workspace(2)),
                    owned_by(peer, host_run(3)),
                ],
            )
            .await
            .unwrap();
            assert_eq!(held(), vec![3]);
            take(
                &peers.inner,
                peer,
                HOST_SESSIONS_SINCE,
                vec![
                    owned_by(peer, host_session(4)),
                    owned_by(peer, host_workspace(5)),
                ],
            )
            .await
            .unwrap();
            assert_eq!(held(), vec![3, 4, 5]);
        }

        #[tokio::test]
        async fn a_host_session_or_host_workspace_relayed_by_a_peer_that_does_not_own_it_is_not_taken()
         {
            let (_data, peers) = mine(vec![]);
            let (peer, owner) = (MachineId::random(), MachineId::random());
            let naming_another = |record: FactoryRecord| {
                let record = owned_by(owner, record);
                FactoryRecord {
                    owner: peer,
                    ..record
                }
            };
            take(
                &peers.inner,
                peer,
                HOST_SESSIONS_SINCE,
                vec![
                    owned_by(owner, host_session(1)),
                    owned_by(owner, host_workspace(2)),
                    naming_another(host_session(3)),
                    naming_another(host_workspace(4)),
                ],
            )
            .await
            .unwrap();
            assert!(
                lock(&peers.inner.store)
                    .factory_versions()
                    .unwrap()
                    .is_empty()
            );
        }
    }
    mod accounts {
        use foundry_proto::factory::{AccountRecord, AccountStatus, IdentityKey, Plan, Provider};
        use foundry_proto::ids::AccountId;
        use foundry_proto::messages::ACCOUNTS_SINCE;

        use super::*;

        pub(super) fn account(version: u64) -> FactoryRecord {
            let owner = MachineId::random();
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::Account(AccountRecord {
                    kind: foundry_proto::factory::AccountKind::Subscription,
                    id: AccountId::random(),
                    owner,
                    provider: Provider::Claude,
                    identity: IdentityKey::new("org-1", "tom@example.com"),
                    email: "tom@example.com".into(),
                    plan: Plan::default(),
                    directory: "/home/tom/.foundry/accounts/a".into(),
                    default_login: false,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                }),
            }
        }

        fn owned_by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            let body = match record.body {
                FactoryBody::Account(account) => {
                    FactoryBody::Account(AccountRecord { owner, ..account })
                }
                body => body,
            };
            FactoryRecord {
                owner,
                body,
                ..record
            }
        }

        fn same_key(of: &FactoryRecord, version: u64) -> FactoryRecord {
            FactoryRecord {
                version,
                ..of.clone()
            }
        }

        fn held(peers: &Peers, peer: MachineId) -> Vec<u64> {
            lock(&peers.inner.store)
                .factory_since(peer, 0, BATCH)
                .unwrap()
                .iter()
                .map(|record| record.version)
                .collect()
        }

        #[tokio::test]
        async fn a_link_below_the_constant_is_sent_every_account_but_an_antigravity_one() {
            let of = |provider, version| {
                let mut record = account(version);
                if let FactoryBody::Account(account) = &mut record.body {
                    account.provider = provider;
                }
                record
            };
            let (_data, peers) = mine(vec![
                of(Provider::Claude, 1),
                of(Provider::Antigravity, 2),
                of(Provider::Codex, 3),
                of(Provider::Grok, 4),
            ]);
            assert_eq!(
                sent_to(&peers, ANTIGRAVITY_ACCOUNTS_SINCE - 1).await,
                (vec![1, 3, 4], 4)
            );
            assert_eq!(
                sent_to(&peers, ANTIGRAVITY_ACCOUNTS_SINCE).await,
                (vec![1, 2, 3, 4], 4)
            );
        }

        fn mine(records: Vec<FactoryRecord>) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records {
                let record = owned_by(me, record);
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        #[tokio::test]
        async fn an_account_is_taken_from_its_owner_when_newer_and_a_newer_one_replaces_it() {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            let first = owned_by(peer, account(2));
            take(&peers.inner, peer, ACCOUNTS_SINCE, vec![first.clone()])
                .await
                .unwrap();
            assert_eq!(held(&peers, peer), vec![2]);
            take(
                &peers.inner,
                peer,
                ACCOUNTS_SINCE,
                vec![same_key(&first, 5)],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![5]);
            let stored = lock(&peers.inner.store).accounts().unwrap();
            assert_eq!(stored.len(), 1);
        }

        #[tokio::test]
        async fn an_account_relayed_by_a_peer_that_does_not_own_it_is_not_taken() {
            let (_data, peers) = mine(vec![]);
            let (peer, owner) = (MachineId::random(), MachineId::random());
            let naming_another = FactoryRecord {
                owner: peer,
                ..owned_by(owner, account(1))
            };
            take(
                &peers.inner,
                peer,
                ACCOUNTS_SINCE,
                vec![owned_by(owner, account(2)), naming_another],
            )
            .await
            .unwrap();
            assert!(
                lock(&peers.inner.store)
                    .factory_versions()
                    .unwrap()
                    .is_empty()
            );
        }

        #[tokio::test]
        async fn an_account_older_than_the_version_held_is_refused() {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            let newer = owned_by(peer, account(7));
            take(&peers.inner, peer, ACCOUNTS_SINCE, vec![newer.clone()])
                .await
                .unwrap();
            take(
                &peers.inner,
                peer,
                ACCOUNTS_SINCE,
                vec![same_key(&newer, 3)],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![7]);
            let stored = lock(&peers.inner.store).accounts().unwrap();
            assert_eq!(stored.len(), 1);
        }

        #[tokio::test]
        async fn a_link_below_accounts_since_is_sent_no_account_record_but_the_others_and_the_cursor_moves_past()
         {
            let (_data, peers) = mine(vec![event(1, 10), account(2), event(3, 10)]);
            assert_eq!(sent_to(&peers, ACCOUNTS_SINCE - 1).await, (vec![1, 3], 3));
            assert_eq!(sent_to(&peers, ACCOUNTS_SINCE).await, (vec![1, 2, 3], 3));
        }

        #[tokio::test]
        async fn an_account_that_arrives_on_a_link_below_accounts_since_is_dropped() {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            take(
                &peers.inner,
                peer,
                ACCOUNTS_SINCE - 1,
                vec![
                    owned_by(peer, account(1)),
                    FactoryRecord {
                        owner: peer,
                        ..event(2, 10)
                    },
                ],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![2]);
            take(
                &peers.inner,
                peer,
                ACCOUNTS_SINCE,
                vec![owned_by(peer, account(3))],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![2, 3]);
        }
    }

    mod director {
        use foundry_proto::factory::{DirectorRecord, DirectorState, DirectorStop, RunId};
        use foundry_proto::messages::{DIRECTOR_SETTINGS_SINCE, DIRECTOR_SINCE};
        use foundry_proto::settings::NeedsInfoMode;

        use super::*;

        pub(super) fn director(version: u64) -> FactoryRecord {
            FactoryRecord {
                owner: MachineId::random(),
                version,
                body: FactoryBody::Director(DirectorRecord {
                    run: RunId::new("acme/app", version, 1).unwrap(),
                    generation: 1,
                    stop: DirectorStop::NeedsInfo {
                        mode: NeedsInfoMode::Draft,
                    },
                    title_digest: "a".repeat(64),
                    body_digest: "b".repeat(64),
                    approved_at: "2026-12-18T09:00:00Z".into(),
                    approved_by: "tomkaczocha".into(),
                    state: DirectorState::Waiting,
                    reason: None,
                    draft: None,
                    comment: None,
                    decision: None,
                    decided: None,
                    posted_by: None,
                    apps: Vec::new(),
                    refused_label: None,
                }),
            }
        }

        fn owned_by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            FactoryRecord { owner, ..record }
        }

        fn held(peers: &Peers, peer: MachineId) -> Vec<u64> {
            lock(&peers.inner.store)
                .factory_since(peer, 0, BATCH)
                .unwrap()
                .iter()
                .map(|record| record.version)
                .collect()
        }

        fn mine(records: Vec<FactoryRecord>) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records {
                let record = owned_by(me, record);
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        #[tokio::test]
        async fn a_link_below_director_since_is_sent_no_director_record_but_the_others_and_the_cursor_moves_past()
         {
            let (_data, peers) = mine(vec![event(1, 10), director(2), event(3, 10)]);
            assert_eq!(
                sent_to(&peers, DIRECTOR_SETTINGS_SINCE).await,
                (vec![1, 3], 3)
            );
            assert_eq!(sent_to(&peers, DIRECTOR_SINCE - 1).await, (vec![1, 3], 3));
            assert_eq!(sent_to(&peers, DIRECTOR_SINCE).await, (vec![1, 2, 3], 3));
        }

        #[tokio::test]
        async fn a_director_record_that_arrives_on_a_link_below_director_since_is_dropped() {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            take(
                &peers.inner,
                peer,
                DIRECTOR_SINCE - 1,
                vec![
                    owned_by(peer, director(1)),
                    FactoryRecord {
                        owner: peer,
                        ..event(2, 10)
                    },
                ],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![2]);
            take(
                &peers.inner,
                peer,
                DIRECTOR_SINCE,
                vec![owned_by(peer, director(3))],
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), vec![2, 3]);
        }
    }

    mod merge_queue {
        use foundry_proto::factory::QueueRecord;

        use super::*;

        pub(super) fn queue(version: u64) -> FactoryRecord {
            FactoryRecord {
                owner: MachineId::random(),
                version,
                body: FactoryBody::Queue(QueueRecord::new(ProjectId::random(), 7)),
            }
        }

        #[tokio::test]
        async fn a_link_below_queue_record_since_is_sent_no_queue_record_but_the_others_and_the_cursor_moves_past()
         {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in [event(1, 10), queue(2), event(3, 10)] {
                let record = FactoryRecord {
                    owner: me,
                    ..record
                };
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            assert_eq!(
                sent_to(&peers, QUEUE_RECORD_SINCE - 1).await,
                (vec![1, 3], 3)
            );
            assert_eq!(
                sent_to(&peers, QUEUE_RECORD_SINCE).await,
                (vec![1, 2, 3], 3)
            );
        }
    }

    mod away {
        use foundry_proto::away::{AwayPost, Posted, ScheduleEvent, TrailEvent};
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::messages::AWAY_SINCE;
        use foundry_proto::units::EpochMs;

        use super::*;

        fn record(version: u64, body: FactoryBody) -> FactoryRecord {
            FactoryRecord {
                owner: MachineId::random(),
                version,
                body,
            }
        }

        pub(super) fn schedule_event(version: u64) -> FactoryRecord {
            record(
                version,
                FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule: ScheduleId::random(),
                    slot: EpochMs(1_000),
                    at: EpochMs(1_500),
                    event: TrailEvent::Fired {
                        name: "nightly".into(),
                    },
                }),
            )
        }

        pub(super) fn away_post(version: u64) -> FactoryRecord {
            record(
                version,
                FactoryBody::AwayPost(AwayPost {
                    at: EpochMs(2_000),
                    post: Posted::Digest {
                        slot: EpochMs(1_000),
                    },
                    delivered: false,
                    retry_at: Some(EpochMs(3_000)),
                }),
            )
        }

        fn owned_by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            FactoryRecord { owner, ..record }
        }

        fn stored(peers: &Peers, owner: MachineId) -> Vec<FactoryRecord> {
            lock(&peers.inner.store)
                .factory_since(owner, 0, BATCH)
                .unwrap()
        }

        fn mine(records: Vec<FactoryRecord>) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records {
                let record = owned_by(me, record);
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        #[test]
        fn a_record_this_machine_writes_is_stored_beside_the_earlier_ones_of_its_kind() {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            let bodies = [
                schedule_event(1).body,
                away_post(2).body,
                schedule_event(3).body,
                away_post(4).body,
            ];
            for body in &bodies {
                store.write_own_factory(me, body.clone()).unwrap();
            }
            let held: Vec<FactoryBody> = store
                .factory_since(me, 0, BATCH)
                .unwrap()
                .into_iter()
                .map(|record| record.body)
                .collect();
            assert_eq!(held, bodies);
        }

        #[tokio::test]
        async fn a_link_below_away_since_is_sent_neither_kind_and_the_cursor_moves_past() {
            let (_data, peers) = mine(vec![
                event(1, 10),
                schedule_event(2),
                away_post(3),
                event(4, 10),
            ]);
            assert_eq!(sent_to(&peers, AWAY_SINCE - 1).await, (vec![1, 4], 4));
            assert_eq!(sent_to(&peers, AWAY_SINCE).await, (vec![1, 2, 3, 4], 4));
        }

        #[tokio::test]
        async fn a_hello_below_away_since_names_the_newest_record_before_either_kind() {
            for newest in [schedule_event(2), away_post(2)] {
                let (_data, peers) = mine(vec![event(1, 10), newest]);
                let me = peers.inner.me;
                for (speak, own) in [(AWAY_SINCE - 1, 1), (AWAY_SINCE, 2)] {
                    assert_eq!(
                        versions(&peers.inner, speak).await,
                        BTreeMap::from([(me, own)]),
                        "protocol {speak}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn either_kind_that_arrives_on_a_link_below_away_since_is_dropped() {
            let (_data, peers) = mine(vec![]);
            let peer = MachineId::random();
            let sent = vec![
                owned_by(peer, schedule_event(1)),
                owned_by(peer, away_post(2)),
            ];
            take(&peers.inner, peer, AWAY_SINCE - 1, sent.clone())
                .await
                .unwrap();
            assert!(stored(&peers, peer).is_empty());
            take(&peers.inner, peer, AWAY_SINCE, sent.clone())
                .await
                .unwrap();
            assert_eq!(stored(&peers, peer), sent);
        }

        #[tokio::test]
        async fn either_kind_relayed_by_a_peer_that_does_not_own_it_is_refused() {
            let (_data, peers) = mine(vec![]);
            let (peer, owner) = (MachineId::random(), MachineId::random());
            take(
                &peers.inner,
                peer,
                AWAY_SINCE,
                vec![
                    owned_by(owner, schedule_event(1)),
                    owned_by(owner, away_post(2)),
                    owned_by(peer, away_post(3)),
                ],
            )
            .await
            .unwrap();
            assert!(stored(&peers, owner).is_empty());
            assert_eq!(stored(&peers, peer).len(), 1);
        }
    }

    mod run_answers {
        use foundry_proto::factory::{RunAnswerRecord, RunId};

        use super::*;

        pub(super) fn answer(owner: MachineId, version: u64) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::RunAnswer(RunAnswerRecord {
                    run: RunId::new("acme/app", 7, 1).unwrap(),
                    generation: 1,
                    answers: Vec::new(),
                    logins: Vec::new(),
                    posted: None,
                    resumed: false,
                    failed: None,
                }),
            }
        }

        fn peers(
            records: impl FnOnce(MachineId) -> Vec<FactoryRecord>,
        ) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records(me) {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        fn by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            FactoryRecord { owner, ..record }
        }

        #[tokio::test]
        async fn a_link_below_the_constant_is_sent_no_answer_and_its_cursor_moves_past() {
            let (_data, peers) =
                peers(|me| vec![by(me, event(1, 10)), answer(me, 2), by(me, event(3, 10))]);
            assert_eq!(sent_to(&peers, RUN_ANSWER_SINCE - 1).await, (vec![1, 3], 3));
            assert_eq!(sent_to(&peers, RUN_ANSWER_SINCE).await, (vec![1, 2, 3], 3));
        }
    }

    mod director_acts {
        use foundry_proto::director_thread::{
            DirectorAct, DirectorAction, DirectorActionState, DirectorMessageId,
        };
        use foundry_proto::settings::Stamp;

        use super::*;

        pub(super) fn action(owner: MachineId, version: u64) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::DirectorAction(DirectorAction {
                    message: DirectorMessageId(uuid::Uuid::from_u128(7)),
                    reply: Stamp { seq: 3, by: owner },
                    index: 0,
                    at: "2026-12-31T09:00:00.000Z".into(),
                    act: DirectorAct::Unknown,
                    before: None,
                    releases: Vec::new(),
                    result: None,
                    state: DirectorActionState::Asked,
                    council: None,
                }),
            }
        }

        fn comment(owner: MachineId, version: u64) -> FactoryRecord {
            let mut record = action(owner, version);
            if let FactoryBody::DirectorAction(action) = &mut record.body {
                action.index = 1;
                action.act = DirectorAct::Comment {
                    repo: "original-solutions/foundry".into(),
                    issue: 12.into(),
                    text: "Keep the old name.".into(),
                };
            }
            record
        }

        #[tokio::test]
        async fn a_link_that_knows_the_first_actions_only_is_sent_no_comment() {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in [action(me, 1), comment(me, 2)] {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            assert_eq!(sent_to(&peers, DIRECTOR_ACTS_SINCE).await, (vec![1], 2));
            assert_eq!(
                sent_to(&peers, DIRECTOR_COMMENTS_SINCE).await,
                (vec![1, 2], 2)
            );
        }

        #[tokio::test]
        async fn a_link_that_knows_comments_but_not_messages_is_sent_no_message() {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            let mut message = action(me, 2);
            if let FactoryBody::DirectorAction(action) = &mut message.body {
                action.index = 1;
                action.act = DirectorAct::Message {
                    session: SessionId(uuid::Uuid::from_u128(70)),
                    text: "Is the branch done?".into(),
                    answer: true,
                };
            }
            for record in [action(me, 1), message] {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            assert_eq!(sent_to(&peers, DIRECTOR_COMMENTS_SINCE).await, (vec![1], 2));
            assert_eq!(
                sent_to(&peers, DIRECTOR_MESSAGE_SINCE).await,
                (vec![1, 2], 2)
            );
        }

        #[tokio::test]
        async fn a_link_below_the_constant_is_sent_no_action_and_its_cursor_moves_past() {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in [
                FactoryRecord {
                    owner: me,
                    ..event(1, 10)
                },
                action(me, 2),
                FactoryRecord {
                    owner: me,
                    ..event(3, 10)
                },
            ] {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            assert_eq!(
                sent_to(&peers, DIRECTOR_ACTS_SINCE - 1).await,
                (vec![1, 3], 3)
            );
            assert_eq!(
                sent_to(&peers, DIRECTOR_ACTS_SINCE).await,
                (vec![1, 2, 3], 3)
            );
        }
    }

    mod carried_versions {
        use futures::FutureExt as _;

        use super::*;
        use crate::sync::OFFLINE_AFTER;

        fn reads_the_store(peers: &Peers, newest: u64, carried: &mut Carried) -> bool {
            let _held = lock(&peers.inner.store);
            watch(&peers.inner, newest, carried)
                .now_or_never()
                .is_none()
        }

        #[tokio::test]
        async fn each_protocol_is_read_again_only_after_a_new_record() {
            let (_data, peers) = holding_own(vec![event(1, 8)]);
            let inner = &peers.inner;
            let (send, _recv) = tokio::sync::mpsc::channel(1);
            let mut carried = Carried::default();
            let mut links = Vec::new();
            for speak in [MIN_PROTOCOL, HOST_SESSIONS_SINCE] {
                let peer = MachineId::random();
                inner.heard_from(peer);
                let link = inner.opened(peer, speak, send.clone());
                delivery::opened(inner, peer, link.number, speak, 1, None);
                links.push(link);

                assert!(reads_the_store(&peers, 1, &mut carried), "{speak} is new");
                watch(inner, 1, &mut carried).await.unwrap();
                assert!(!reads_the_store(&peers, 1, &mut carried), "nothing is new");
            }

            assert!(reads_the_store(&peers, 2, &mut carried), "a record is new");
        }

        #[tokio::test(start_paused = true)]
        async fn an_offline_peers_protocol_is_not_read_until_it_is_back() {
            let (_data, peers) = holding_own(vec![event(1, 8)]);
            let inner = &peers.inner;
            let (send, _recv) = tokio::sync::mpsc::channel(1);
            let mut carried = Carried::default();
            let peer = MachineId::random();
            inner.heard_from(peer);
            let link = inner.opened(peer, MIN_PROTOCOL, send);
            delivery::opened(inner, peer, link.number, MIN_PROTOCOL, 0, None);
            drop(link);

            tokio::time::advance(OFFLINE_AFTER).await;
            assert!(!reads_the_store(&peers, 1, &mut carried), "offline");

            inner.heard_from(peer);
            assert!(reads_the_store(&peers, 1, &mut carried), "back");
        }
    }

    mod newer_kinds {
        use super::run_answers::answer;
        use super::settle_from_foundry::settle;
        use super::*;

        fn rewrite(data: &tempfile::TempDir, version: i64, from: &str, to: &str) {
            let changed = rusqlite::Connection::open(data.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "UPDATE factory_records SET record = replace(record, ?2, ?3)
                     WHERE version = ?1",
                    rusqlite::params![version, from, to],
                )
                .unwrap();
            assert_eq!(changed, 1);
        }

        async fn fed(peers: &Peers, asked: &mut Feed) -> Vec<Vec<u64>> {
            let (send, mut recv) = tokio::sync::mpsc::channel::<String>(64);
            let peer = MachineId::random();
            while feed(&peers.inner, &send, peer, PROTOCOL, asked, true).await == Sent::More {}
            drop(send);
            let mut messages = Vec::new();
            while let Some(text) = recv.recv().await {
                let message: PeerMessage = serde_json::from_str(&text).unwrap();
                let PeerMessage::FactoryRecords { records, .. } = message else {
                    panic!("{text}");
                };
                messages.push(records.iter().map(|record| record.version).collect());
            }
            messages
        }

        #[test]
        fn the_kinds_asked_for_came_after_the_noted_protocol_and_up_to_the_links() {
            let kinds = |done, speak| {
                Cursor::again(NewerKinds { done, held: 9 }, speak)
                    .only
                    .unwrap()
                    .kinds
            };
            assert_eq!(
                kinds(QUEUE_RECORD_SINCE - 1, RUN_ANSWER_SINCE),
                ["queue", "run_answer"]
            );
            assert_eq!(kinds(QUEUE_RECORD_SINCE, RUN_ANSWER_SINCE), ["run_answer"]);
            assert_eq!(
                kinds(QUEUE_RECORD_SINCE - 1, RUN_ANSWER_SINCE - 1),
                ["queue"]
            );
            assert_eq!(
                kinds(RUN_ANSWER_SINCE, DIRECTOR_MESSAGE_SINCE),
                ["director_action"]
            );
            assert_eq!(
                kinds(DIRECTOR_ACTS_SINCE, DIRECTOR_MESSAGE_SINCE),
                ["director_action"]
            );
            assert_eq!(
                kinds(DIRECTOR_COMMENTS_SINCE, DIRECTOR_MESSAGE_SINCE),
                ["director_action"]
            );
            assert_eq!(
                kinds(DIRECTOR_COMMENTS_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE),
                ["director_action", "account"]
            );
            assert!(kinds(DIRECTOR_MESSAGE_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE - 1).is_empty());
            assert_eq!(
                kinds(DIRECTOR_MESSAGE_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE),
                ["account"]
            );
            assert_eq!(
                kinds(ANTIGRAVITY_ACCOUNTS_SINCE, COUNCIL_ASK_SINCE),
                ["director_action", "director_reply"]
            );
            assert_eq!(
                kinds(COUNCIL_ASK_SINCE, PROTOCOL),
                ["director_event", "director_action"]
            );
            assert!(kinds(RULING_COUNCIL_SINCE, PROTOCOL).is_empty());
        }

        #[tokio::test]
        async fn a_catch_up_noted_at_the_newest_kind_asks_for_nothing_from_zero() {
            let (_data, peers) = holding_own(Vec::new());
            for (done, newer) in [
                (RULING_COUNCIL_SINCE - 1, true),
                (RULING_COUNCIL_SINCE, false),
            ] {
                let peer = MachineId::random();
                lock(&peers.inner.store)
                    .factory_caught_up(peer, done)
                    .unwrap();
                for speak in [None, Some(PROTOCOL)] {
                    let mut versions = BTreeMap::from([(peer, 7)]);
                    let asked = from_zero(&peers.inner, peer, speak).await.of(&mut versions);
                    assert_eq!(asked, newer.then_some(NewerKinds { done, held: 7 }));
                    assert!(newer || versions == BTreeMap::from([(peer, 7)]));
                }
            }
        }

        #[tokio::test]
        async fn a_round_that_sent_a_new_record_sends_none_again() {
            let owner = MachineId::random();
            let (_data, peers) = holding_own(vec![answer(owner, 1), event(2, 10)]);
            let asked = NewerKinds {
                done: RUN_ANSWER_SINCE - 1,
                held: 1,
            };
            let mut asked = Feed::new(0, Some(asked), PROTOCOL);
            let (send, mut recv) = tokio::sync::mpsc::channel::<String>(64);
            let sent = feed(&peers.inner, &send, owner, PROTOCOL, &mut asked, true).await;
            assert!(sent == Sent::More);
            assert!(recv.try_recv().is_ok());
            assert!(recv.try_recv().is_err());
            assert_eq!(fed(&peers, &mut asked).await, [vec![1], vec![]]);
        }

        #[tokio::test]
        async fn a_record_that_cannot_be_read_keeps_the_catch_up_open_until_it_can() {
            let owner = MachineId::random();
            let (data, peers) = holding_own(vec![
                event(1, 10),
                settle(owner, 2),
                answer(owner, 3),
                event(4, 10),
                event(5, 10),
            ]);
            let asked = NewerKinds {
                done: RUN_ANSWER_SINCE - 1,
                held: 4,
            };
            let mut feed = Feed::new(0, Some(asked), PROTOCOL);
            rewrite(&data, 3, "\"run_answer\"", "\"not_a_kind\"");
            assert_eq!(fed(&peers, &mut feed).await, [vec![5]]);
            assert_eq!(fed(&peers, &mut feed).await, [[0; 0]; 0]);

            rewrite(&data, 3, "\"not_a_kind\"", "\"run_answer\"");
            assert_eq!(fed(&peers, &mut feed).await, [vec![3], vec![]]);
            assert_eq!(fed(&peers, &mut feed).await, [[0; 0]; 0]);
        }
    }

    mod settle_from_foundry {
        use foundry_proto::factory::{CouncilSettleRecord, RunId};
        use foundry_proto::messages::COUNCIL_SETTLE_SINCE;

        use super::*;

        pub(super) fn settle(owner: MachineId, version: u64) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::CouncilSettle(CouncilSettleRecord {
                    run: RunId::new("acme/app", 7, 1).unwrap(),
                    repo: "acme/app".into(),
                    pr: 41,
                    finding: format!("c{version}"),
                    reason: "out of scope".into(),
                    ms: 1,
                }),
            }
        }

        fn peers(
            records: impl FnOnce(MachineId) -> Vec<FactoryRecord>,
        ) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records(me) {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        fn by(owner: MachineId, record: FactoryRecord) -> FactoryRecord {
            FactoryRecord { owner, ..record }
        }

        #[tokio::test]
        async fn a_link_below_the_constant_is_sent_no_settle_and_its_cursor_moves_past() {
            let (_data, peers) =
                peers(|me| vec![by(me, event(1, 10)), settle(me, 2), by(me, event(3, 10))]);
            assert_eq!(
                sent_to(&peers, COUNCIL_SETTLE_SINCE - 1).await,
                (vec![1, 3], 3)
            );
            assert_eq!(
                sent_to(&peers, COUNCIL_SETTLE_SINCE).await,
                (vec![1, 2, 3], 3)
            );
        }

        #[tokio::test]
        async fn a_settle_that_arrives_on_a_link_below_the_constant_is_dropped() {
            let (_data, peers) = peers(|_| Vec::new());
            let peer = MachineId::random();
            let held = || {
                lock(&peers.inner.store)
                    .council_settles_of_issue("acme/app", 7.into())
                    .unwrap()
                    .into_iter()
                    .map(|settle| settle.finding)
                    .collect::<Vec<_>>()
            };
            for (speak, version, expected) in [
                (COUNCIL_SETTLE_SINCE - 1, 1, vec![]),
                (COUNCIL_SETTLE_SINCE, 2, vec!["c2"]),
            ] {
                take(&peers.inner, peer, speak, vec![settle(peer, version)])
                    .await
                    .unwrap();
                assert_eq!(held(), expected, "{speak}");
            }
        }
    }

    mod hand_off {
        use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind, DirectorSummary};
        use foundry_proto::messages::DIRECTOR_THREAD_SINCE;
        use foundry_proto::settings::Stamp;

        use super::*;

        const AT: &str = "2026-12-22T09:00:00.000Z";

        fn draft(place: Stamp) -> FactoryBody {
            FactoryBody::DirectorEvent(DirectorEvent {
                place,
                at: AT.into(),
                project: None,
                issue: None,
                run: None,
                event: DirectorEventKind::DraftMade,
                text: "Use the lease generation.".into(),
                work: None,
                actions: Vec::new(),
            })
        }

        #[tokio::test]
        async fn a_listed_event_from_a_machine_that_comes_back_is_refused_and_a_later_one_is_kept()
        {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            let (writer, away) = (MachineId::random(), MachineId::random());
            let place = |seq| Stamp { seq, by: away };
            let summary = Stamp { seq: 9, by: writer };
            let record = |owner, version, body| FactoryRecord {
                owner,
                version,
                body,
            };
            take(
                &peers.inner,
                writer,
                DIRECTOR_THREAD_SINCE,
                vec![record(
                    writer,
                    1,
                    FactoryBody::DirectorSummary(DirectorSummary {
                        place: summary,
                        at: AT.into(),
                        text: "One draft.".into(),
                        learnings: vec![],
                        covers: vec![place(1), place(2)],
                    }),
                )],
            )
            .await
            .unwrap();
            take(
                &peers.inner,
                away,
                DIRECTOR_THREAD_SINCE,
                (1..=3)
                    .map(|seq| record(away, seq, draft(place(seq))))
                    .collect(),
            )
            .await
            .unwrap();
            let store = lock(&peers.inner.store);
            let held: Vec<Stamp> = store
                .director_thread()
                .unwrap()
                .iter()
                .filter_map(FactoryBody::place)
                .collect();
            assert_eq!(held, [place(3), summary]);
            assert_eq!(store.factory_versions().unwrap()[&away], 3);
        }

        #[tokio::test]
        async fn a_machine_whose_every_record_is_listed_is_not_asked_for_them_again() {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            let (writer, away) = (MachineId::random(), MachineId::random());
            let place = |seq| Stamp { seq, by: away };
            let summary = FactoryRecord {
                owner: writer,
                version: 1,
                body: FactoryBody::DirectorSummary(DirectorSummary {
                    place: Stamp { seq: 9, by: writer },
                    at: AT.into(),
                    text: "Two drafts.".into(),
                    learnings: vec![],
                    covers: vec![place(1), place(2)],
                }),
            };
            let drafts = (1..=2)
                .map(|seq| FactoryRecord {
                    owner: away,
                    version: seq,
                    body: draft(place(seq)),
                })
                .collect();
            take(&peers.inner, writer, DIRECTOR_THREAD_SINCE, vec![summary])
                .await
                .unwrap();
            take(&peers.inner, away, DIRECTOR_THREAD_SINCE, drafts)
                .await
                .unwrap();
            let store = lock(&peers.inner.store);
            assert_eq!(store.factory_versions().unwrap()[&away], 2);
            assert_eq!(store.director_thread().unwrap().len(), 1);
        }
    }

    mod director_thread {
        use foundry_proto::director_thread::{
            DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId,
            DirectorReply, DirectorSaved, DirectorSummary,
        };
        use foundry_proto::messages::DIRECTOR_THREAD_SINCE;
        use foundry_proto::settings::Stamp;

        use super::*;

        const AT: &str = "2026-12-22T09:00:00.000Z";

        pub(super) fn thread(owner: MachineId, from: u64) -> Vec<FactoryRecord> {
            let place = |seq| Stamp { seq, by: owner };
            let message = DirectorMessageId(uuid::Uuid::from_u128(7));
            let bodies = [
                FactoryBody::DirectorEvent(DirectorEvent {
                    place: place(1),
                    at: AT.into(),
                    project: None,
                    issue: None,
                    run: None,
                    event: DirectorEventKind::DraftMade,
                    text: "Use the lease generation.".into(),
                    work: None,
                    actions: Vec::new(),
                }),
                FactoryBody::DirectorMessage(DirectorMessage {
                    id: message,
                    place: place(2),
                    at: AT.into(),
                    text: "Why?".into(),
                }),
                FactoryBody::DirectorReply(DirectorReply {
                    message,
                    place: place(3),
                    at: AT.into(),
                    answer: DirectorAnswer::Failed {
                        reason: "The session ended.".into(),
                    },
                    work: None,
                    actions: Vec::new(),
                    left: 0,
                    follow_up: false,
                    decision: None,
                }),
                FactoryBody::DirectorSummary(DirectorSummary {
                    place: place(4),
                    at: AT.into(),
                    text: "One draft.".into(),
                    learnings: vec![],
                    covers: vec![],
                }),
                FactoryBody::DirectorSaved(DirectorSaved {
                    summary: place(4),
                    proposal: 0,
                }),
            ];
            (from..)
                .zip(bodies)
                .map(|(version, body)| FactoryRecord {
                    owner,
                    version,
                    body,
                })
                .collect()
        }

        fn held(peers: &Peers, peer: MachineId) -> Vec<u64> {
            lock(&peers.inner.store)
                .factory_since(peer, 0, BATCH)
                .unwrap()
                .iter()
                .map(|record| record.version)
                .collect()
        }

        fn peers_holding(
            records: impl FnOnce(MachineId) -> Vec<FactoryRecord>,
        ) -> (tempfile::TempDir, Peers) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let me = MachineId::random();
            for record in records(me) {
                assert_eq!(store.apply_factory(&record, me).unwrap(), Applied::Stored);
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            (data, peers)
        }

        #[tokio::test]
        async fn a_link_below_director_thread_since_is_sent_none_of_the_kinds_and_the_cursor_moves_past()
         {
            let (_data, peers) = peers_holding(|me| {
                let mut records = thread(me, 1);
                records.push(FactoryRecord {
                    owner: me,
                    ..event(6, 10)
                });
                records
            });
            assert_eq!(
                sent_to(&peers, DIRECTOR_THREAD_SINCE - 1).await,
                (vec![6], 6)
            );
            assert_eq!(
                sent_to(&peers, DIRECTOR_THREAD_SINCE).await,
                (vec![1, 2, 3, 4, 5, 6], 6)
            );
        }

        #[tokio::test]
        async fn an_entry_that_arrives_on_a_link_below_director_thread_since_is_dropped() {
            let (_data, peers) = peers_holding(|_| vec![]);
            let peer = MachineId::random();
            take(
                &peers.inner,
                peer,
                DIRECTOR_THREAD_SINCE - 1,
                thread(peer, 1),
            )
            .await
            .unwrap();
            assert_eq!(held(&peers, peer), Vec::<u64>::new());
            take(&peers.inner, peer, DIRECTOR_THREAD_SINCE, thread(peer, 6))
                .await
                .unwrap();
            assert_eq!(held(&peers, peer), vec![6, 7, 8, 9, 10]);
        }
    }

    mod arrived_as_sent {
        use crate::store::factory::Arrived;
        use foundry_proto::factory::AccountStatus;
        use foundry_proto::messages::{ACCOUNTS_SINCE, PROTOCOL, PeerMessage, PeerMessageOf};
        use serde_json::{Value, json};

        use super::*;

        fn frame(records: Vec<Value>) -> String {
            json!({"type": "factory_records", "protocol": PROTOCOL, "records": records}).to_string()
        }

        #[tokio::test]
        async fn a_factory_message_is_stored_as_its_records_arrived() {
            let data = tempfile::tempdir().unwrap();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let peers = Peers::new(
                MachineId::random(),
                Arc::new(Mutex::new(store)),
                Arc::new(NoDial),
            );
            let peer = MachineId::random();
            let mut record = serde_json::to_value(super::accounts::account(1)).unwrap();
            record["owner"] = json!(peer);
            record["body"]["owner"] = json!(peer);
            record["body"]["status"] = json!("disabled");

            let Ok(PeerMessageOf::<Arrived>::FactoryRecords { records, .. }) =
                serde_json::from_str(&frame(vec![record.clone()]))
            else {
                panic!("a factory message was not read");
            };
            take(&peers.inner, peer, ACCOUNTS_SINCE, records)
                .await
                .unwrap();

            let raw: String = rusqlite::Connection::open(data.path().join("foundry.db"))
                .unwrap()
                .query_row(
                    "SELECT record FROM factory_records WHERE kind = 'account'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), record);
            let accounts = lock(&peers.inner.store).accounts().unwrap();
            assert_eq!(accounts.len(), 1);
            assert_eq!(accounts[0].status, AccountStatus::Unknown);
        }

        #[test]
        fn a_factory_message_is_read_in_the_one_pass_that_reads_every_message() {
            let read = |text: &str| serde_json::from_str::<PeerMessageOf<Arrived>>(text);
            let records = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            assert!(matches!(
                read(&serde_json::to_string(&records).unwrap()),
                Ok(PeerMessageOf::Records { .. })
            ));
            assert!(matches!(
                read(&frame(Vec::new())),
                Ok(PeerMessageOf::FactoryRecords { records, .. }) if records.is_empty()
            ));
            for unreadable in [
                frame(vec![json!({"owner": "not a machine"})]),
                r#"{"type": "factory_records", "records": "none"}"#.to_owned(),
            ] {
                assert!(read(&unreadable).is_err(), "{unreadable}");
                assert!(is_message(&unreadable), "{unreadable}");
            }
            assert!(!is_message("not a message"));
            assert!(!is_message(&serde_json::to_string(&records).unwrap()));
        }
    }
}
