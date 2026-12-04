//! Factory records on protocol 5 links.
//!
//! A link whose two ends speak [`FACTORY_SINCE`] or later carries factory records beside P1's,
//! under the same rules and on a cursor of their own. Each hello names the highest factory
//! version it holds per owner (`factory_versions`), apart from the P1 versions. Past the hellos
//! each end sends the factory records it owns above the version the other holds, then keeps
//! sending its own as they are written. A machine sends only factory records it owns, and takes
//! one only from its owner and only when newer ([`Store::apply_factory`]), so one relayed by
//! anyone else is refused. A link in an older protocol carries no factory record either way:
//! nothing is sent on it and anything that arrives on it is dropped. A machine that updates
//! later says hello on 5 holding none, and is sent every one.
//!
//! A record of a kind that came with a later protocol, a `host_run` from [`HOSTS_SINCE`]
//! ([`FactoryBody::since`]), goes only on a link in that protocol or later: a link in an older
//! one is sent every other record, and the cursor moves past the ones held back, and one that
//! arrives on it is dropped. Factory records share one version per owner, so a record held back
//! is below the version the peer holds once a later one went through, and a cursor never sends
//! it. So the peer asks for them again ([`from_zero`]): on a link in [`CATCH_UP_SINCE`] or later,
//! and on the first link a machine dials to a peer, before it knows the peer's protocol, its
//! hello names no factory version of that peer's, and is sent every factory record the peer
//! owns, until one catch-up from zero on a link in [`CATCH_UP_SINCE`] or later has run to its
//! end ([`Catching`]). The store keeps, per peer, whether one has and the protocol of the last
//! link ([`Store::factory_catch_up`]), so a link that drops part way, or a restart, loses
//! nothing, and after one has it asks from its cursor again. A record it already holds is
//! stale, and taking it again writes nothing.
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
//! [`Store::apply_factory`]: crate::store::Store::apply_factory
//! [`Store::own_next_factory_version`]: crate::store::Store::own_next_factory_version
//! [`Store::factory_catch_up`]: crate::store::Store::factory_catch_up

use std::collections::BTreeMap;

use foundry_proto::factory::{FactoryBody, FactoryRecord};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::{
    FACTORY_SINCE, HOST_SESSIONS_SINCE, HOSTS_SINCE, PROTOCOL, PeerMessage,
};
use tokio::sync::mpsc::Sender;
use tokio::time::Instant;

use super::link::send_message;
use super::{BATCH, Inner, TICK, WARN_EVERY, lock, on_store};
use crate::store::{Applied, Store, StoreError};

/// The most bytes of records, as JSON, one factory message carries, past its first record. A
/// record larger than this goes in a message of its own.
///
/// A link queues a factory message only when its queue is empty ([`send_own`]), and the link's
/// writer takes a message off the queue before it writes it, so anything sent after a factory
/// message waits behind at most two: one being written and one queued. The other end ends a
/// link it hears nothing on for [`OFFLINE_AFTER`](super::OFFLINE_AFTER), and a message is heard
/// only once it has all arrived, so those two cross a path of 70 KB a second in under 8 s:
/// within that limit even when the two links of a pair share the path. A socket's own send
/// buffer comes on top of that.
pub const FACTORY_BATCH_BYTES: usize = 256 << 10;

/// Whether a link in protocol `speak` carries factory records.
pub(super) fn carried(speak: u16) -> bool {
    speak >= FACTORY_SINCE
}

/// Whether `text`, a message from a peer that could not be read, is a factory message: only
/// its `type` is read.
pub(super) fn is_message(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|message| message["type"] == "factory_records")
}

/// The highest factory version this machine holds per owner, for its hello in protocol
/// `speak`. None for a protocol that carries no factory record. A store that cannot be read
/// gives none, with a warning: the peer then sends every factory record it owns again, and
/// each copy already held changes nothing, but P1's records still sync. With `ask_all_of`,
/// a hello that asks that peer for its factory records from zero ([`from_zero`]), it names none
/// of that peer's.
pub(super) async fn versions(
    inner: &Inner,
    speak: u16,
    ask_all_of: Option<MachineId>,
) -> BTreeMap<MachineId, u64> {
    if !carried(speak) {
        return BTreeMap::new();
    }
    match on_store(&inner.store, |store| store.factory_versions()).await {
        Ok(mut versions) => {
            if let Some(peer) = ask_all_of {
                versions.remove(&peer);
            }
            versions
        }
        Err(error) => {
            tracing::warn!("sync: cannot read the factory versions held: {error}");
            BTreeMap::new()
        }
    }
}

/// The first protocol from which a link asks a peer for its factory records from zero: once
/// for each protocol in [`CATCH_UPS`], each of which brought a kind an older link holds back.
///
/// A catch-up ends at the version the peer's hello names for itself, the highest it holds of
/// any kind. A protocol that brings a later such kind must also say when a catch-up on a link
/// that holds the peer's newest record back has ended, or that catch-up never ends.
pub(super) const CATCH_UP_SINCE: u16 = HOSTS_SINCE;

const CATCH_UPS: [u16; 2] = [CATCH_UP_SINCE, HOST_SESSIONS_SINCE];

fn owed(speak: u16) -> Option<u16> {
    CATCH_UPS.into_iter().filter(|&since| since <= speak).max()
}

/// Whether this machine's hello to `peer` asks it for its factory records from zero, on a link
/// in protocol `speak`, or with `None` on a link this machine dialed, whose hello goes before
/// the peer's protocol is known.
///
/// It does until a catch-up from zero has run to its end on a link in the highest protocol of
/// [`CATCH_UPS`] the link speaks, or later. Until then such a link always asks. A dialing end
/// goes by the last link noted ([`spoke`]), and asks when none has been, so the first link
/// catches up whichever end dialed it: a peer on an older build is sent for everything at most
/// once, on the first link, and not on each. When the store cannot say, the hello asks from the
/// cursor, with a warning, and the next link asks again.
pub(super) async fn from_zero(inner: &Inner, peer: MachineId, speak: Option<u16>) -> bool {
    match on_store(&inner.store, move |store| store.factory_catch_up(peer)).await {
        Ok(held) => owed(speak.or(held.spoke).unwrap_or(PROTOCOL))
            .is_some_and(|owed| held.done.is_none_or(|done| done < owed)),
        Err(error) => {
            tracing::warn!(
                "sync: cannot read whether {peer}'s factory records were caught up from zero, so \
                 this link asks for them from its cursor: {error}"
            );
            false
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
pub(super) struct Catching {
    /// The highest factory version of its own the peer's hello named: the catch-up has run to
    /// its end once a record of the peer's at that version or above has been taken.
    end: u64,
}

impl Catching {
    /// The catch-up a link in protocol `speak` runs, when this machine's hello asked `peer`
    /// from zero (`asked`) and the peer's hello named `end`, the highest factory version of its
    /// own it holds. None on a link in a protocol before [`CATCH_UP_SINCE`], whose catch-up
    /// holds records back, or when the peer named none of its own: it then has nothing to
    /// send, or its hello could not read its store, and the next link asks from zero again.
    pub(super) fn new(asked: bool, speak: u16, end: Option<u64>) -> Option<Self> {
        let end = end.filter(|&end| end > 0)?;
        (asked && speak >= CATCH_UP_SINCE).then_some(Self { end })
    }

    /// Whether a factory message from `peer` that was taken in full, holding `records`, ends
    /// the catch-up: a record of the peer's at or above the end was in it.
    pub(super) fn ends_with(&self, peer: MachineId, records: &[FactoryRecord]) -> bool {
        records
            .iter()
            .any(|record| record.owner == peer && record.version >= self.end)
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
    /// Records read above `sent`, in version order, that did not fit in the last message.
    pending: Vec<FactoryRecord>,
    /// Whether the batch `pending` came from was full, so more may wait above it.
    more: bool,
    /// When the warning that they cannot be read last went.
    warned: Option<Instant>,
}

impl Cursor {
    /// A cursor for a peer that holds this machine's factory records up to `held`.
    pub(super) fn new(held: u64) -> Self {
        Self {
            sent: held,
            read: held,
            pending: Vec::new(),
            more: false,
            warned: None,
        }
    }
}

/// What one round of [`send_own`] did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Sent {
    /// The link closed.
    Closed,
    /// Every factory record of this machine's that could be read has been sent.
    Done,
    /// More wait: the next round should come as soon as the link's queue is empty, not a
    /// [`TICK`] later.
    More,
}

/// Sends one message of this machine's factory records above the cursor to `peer`, on a link
/// in protocol `speak`: as many as fit in [`FACTORY_BATCH_BYTES`], from a batch of at most
/// [`BATCH`] read and kept on the cursor until all of it is sent. One message a round, and only
/// when the link's queue was empty as the round began (`room`), so a long catch-up leaves room
/// for the link's settings, its check of the machine list and P1's records, and none of them
/// waits behind more than one factory message. It says [`Sent::More`] while more wait, so the
/// round comes again once the queue is empty. Nothing goes on a link that carries no factory
/// record, and nothing goes when nothing is new: the P1 heartbeat keeps the link alive. A record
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
    if !carried(speak) {
        return Sent::Done;
    }
    if !room {
        return if cursor.more || !cursor.pending.is_empty() {
            Sent::More
        } else {
            Sent::Done
        };
    }
    if cursor.pending.is_empty() {
        let (me, above) = (inner.me, cursor.sent);
        match on_store(&inner.store, move |store| {
            store.factory_since(me, above, BATCH)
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
    let rest = cursor
        .pending
        .split_off(fitting(&cursor.pending, FACTORY_BATCH_BYTES));
    let records = std::mem::replace(&mut cursor.pending, rest);
    // With the rest of the batch still to send, the cursor stops at the last record sent;
    // with none left, at the last record read, held back or not.
    let newest = match records.last() {
        Some(record) if !cursor.pending.is_empty() => record.version,
        _ => cursor.read,
    };
    if !records.is_empty() {
        let message = PeerMessage::FactoryRecords {
            protocol: speak,
            records,
        };
        if !send_message(send, &message).await {
            return Sent::Closed;
        }
    }
    cursor.sent = cursor.sent.max(newest);
    if cursor.more || !cursor.pending.is_empty() {
        Sent::More
    } else {
        Sent::Done
    }
}

/// How many of `records`, from the first, go in one message: as many as fit in `budget` bytes
/// of JSON, and never fewer than one while any are left.
fn fitting(records: &[FactoryRecord], budget: usize) -> usize {
    let mut used = 0;
    for (i, record) in records.iter().enumerate() {
        used += serde_json::to_vec(record).map_or(0, |json| json.len());
        if used > budget {
            return i.max(1);
        }
    }
    records.len()
}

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
/// Each record is stored under the store's lock taken for it alone, since each commits on its
/// own, so a catch-up never holds the store from its other users for a whole message. Each is
/// told where it is stored, so a take that a closing link drops part way still tells of every
/// record it stored.
///
/// A link in a protocol before [`FACTORY_SINCE`] carries no factory record, so one that
/// arrives on it is dropped, and a record of a kind the link's protocol does not carry
/// ([`FactoryBody::since`]) is dropped the same way.
pub(super) async fn take(
    inner: &Inner,
    peer: MachineId,
    speak: u16,
    records: Vec<FactoryRecord>,
) -> Result<(), String> {
    if !carried(speak) {
        tracing::debug!("sync: {peer} sent factory records on a protocol {speak} link; dropped");
        return Ok(());
    }
    for record in records {
        if record.body.since() > speak {
            tracing::debug!(
                "sync: {peer} sent a {} factory record on a protocol {speak} link; dropped",
                record.body.kind()
            );
            continue;
        }
        let changed = inner.factory_changed.clone();
        let freshness = lock(&inner.freshness).clone();
        let (applied, record) = on_store(&inner.store, move |store| {
            let applied = store.apply_factory(&record, peer);
            if matches!(applied, Ok(Applied::Stored)) {
                super::tell(&changed);
                // Told here, not after the await: a take a closing link drops still ends this
                // closure, and a resend of a stored status comes back stale.
                if let (Some(freshness), FactoryBody::Status(status)) = (&freshness, &record.body) {
                    freshness.received(status);
                }
            }
            (applied, record)
        })
        .await;
        match applied {
            Ok(Applied::Stored | Applied::Stale) => {}
            Ok(Applied::NotOwner) if record.owner == peer => tracing::warn!(
                "sync: {peer} sent a {} factory record whose key another machine holds; refused",
                record.body.kind()
            ),
            Ok(Applied::NotOwner) => tracing::warn!(
                "sync: {peer} sent a {} factory record owned by {}; refused",
                record.body.kind(),
                record.owner
            ),
            Err(error) => return Err(format!("a factory record from {peer} not stored: {error}")),
        }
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
    let mut warned: Option<Instant> = None;
    let mut every = tokio::time::interval(TICK);
    loop {
        every.tick().await;
        let above = seen;
        let newest = on_store(&inner.store, move |store| newest_own(store, me, above)).await;
        match newest {
            Ok(newest) => {
                if seen.is_some_and(|seen| seen != newest) {
                    super::tell(&inner.factory_changed);
                }
                seen = Some(newest);
            }
            Err(error) => {
                if warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
                    tracing::warn!(
                        "sync: cannot read this machine's factory versions to tell of changes: \
                         {error}"
                    );
                    warned = Some(Instant::now());
                }
            }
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
    use foundry_proto::messages::HOSTS_SINCE;
    use foundry_proto::settings::{Machine, Project};
    use futures::future::BoxFuture;

    use super::*;
    use crate::attention::{Attention, Kind, Marks};
    use crate::clock::{Clock, FakeClock};
    use crate::coordinator::Coordinator;
    use crate::factory::status::{self, Freshness, PassResults};
    use crate::sync::{Conn, Dialer, Peers, lock};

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
            tokio::spawn(async move { take(&peers.inner, peer, FACTORY_SINCE, records).await })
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
            FACTORY_SINCE,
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
            FACTORY_SINCE,
            vec![heard.status(other, 1, 1)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), 5 * MINUTE);

        // Stored: heard now. Then the same version again with a higher pass: stale.
        take(
            &heard.peers.inner,
            peer,
            FACTORY_SINCE,
            vec![heard.status(peer, 3, 1)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), Duration::ZERO);
        heard.clock.advance(3 * MINUTE);
        take(
            &heard.peers.inner,
            peer,
            FACTORY_SINCE,
            vec![heard.status(peer, 3, 2)],
        )
        .await
        .unwrap();
        assert_eq!(heard.freshness.since_holding(heard.project), 3 * MINUTE);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_taken_on_a_link_that_carries_no_factory_record_tells_freshness_nothing() {
        let heard = Heard::new();
        let peer = MachineId::random();
        heard.clock.advance(5 * MINUTE);

        take(
            &heard.peers.inner,
            peer,
            FACTORY_SINCE - 1,
            vec![heard.status(peer, 1, 1)],
        )
        .await
        .unwrap();

        assert_eq!(heard.freshness.since_holding(heard.project), 5 * MINUTE);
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
            FACTORY_SINCE,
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
            protocol: FACTORY_SINCE,
            records: records[..n].to_vec(),
        };
        let size = serde_json::to_vec(&message).unwrap().len();
        assert!(
            size <= FACTORY_BATCH_BYTES + 1024,
            "a message of {size} bytes"
        );
    }
    // --- host_run records, carried only from protocol 8 ---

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

    #[tokio::test]
    async fn a_link_before_protocol_8_is_sent_every_factory_record_but_host_run_records() {
        let (_data, peers) =
            holding_own(vec![event(1, 10), host_run(2), event(3, 10), host_run(4)]);
        for speak in [FACTORY_SINCE, HOSTS_SINCE - 1] {
            assert_eq!(
                sent_to(&peers, speak).await,
                (vec![1, 3], 4),
                "protocol {speak}"
            );
        }
        assert_eq!(sent_to(&peers, HOSTS_SINCE).await, (vec![1, 2, 3, 4], 4));
    }

    #[tokio::test]
    async fn a_batch_of_only_host_run_records_sends_nothing_to_a_link_before_protocol_8_and_moves_on()
     {
        let count = u64::try_from(BATCH).unwrap() + 5;
        let mut records: Vec<FactoryRecord> = (1..=count).map(host_run).collect();
        records.push(event(count + 1, 10));
        let (_data, peers) = holding_own(records);
        assert_eq!(
            sent_to(&peers, HOSTS_SINCE - 1).await,
            (vec![count + 1], count + 1)
        );
    }

    #[tokio::test]
    async fn a_host_run_record_from_a_link_before_protocol_8_is_dropped() {
        let (_data, peers) = holding_own(vec![]);
        let peer = MachineId::random();
        let mine = |record: FactoryRecord| FactoryRecord {
            owner: peer,
            ..record
        };
        take(
            &peers.inner,
            peer,
            HOSTS_SINCE - 1,
            vec![mine(host_run(1)), mine(event(2, 10))],
        )
        .await
        .unwrap();
        let held = lock(&peers.inner.store)
            .factory_since(peer, 0, BATCH)
            .unwrap();
        assert_eq!(
            held.iter().map(|record| record.version).collect::<Vec<_>>(),
            vec![2]
        );
        take(&peers.inner, peer, HOSTS_SINCE, vec![mine(host_run(3))])
            .await
            .unwrap();
        let held = lock(&peers.inner.store)
            .factory_since(peer, 0, BATCH)
            .unwrap();
        assert_eq!(
            held.iter().map(|record| record.version).collect::<Vec<_>>(),
            vec![2, 3]
        );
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
                (HOSTS_SINCE, 2),
                (HOSTS_SINCE - 1, 1),
                (FACTORY_SINCE, 1),
            ] {
                let named = versions(&peers.inner, speak, None).await;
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
                versions(&peers.inner, HOST_SESSIONS_SINCE - 1, None)
                    .await
                    .is_empty()
            );
            assert_eq!(
                versions(&peers.inner, HOST_SESSIONS_SINCE, None).await,
                BTreeMap::from([(me, 2)])
            );
        }

        #[test]
        fn every_kind_a_link_holds_back_is_held_back_and_owed_a_catch_up_from_zero() {
            let samples = [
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
            ];
            let mut kinds = std::collections::BTreeSet::new();
            for body in &samples {
                match body {
                    FactoryBody::RunEvent(_)
                    | FactoryBody::Status(_)
                    | FactoryBody::Held(_)
                    | FactoryBody::Turn(_)
                    | FactoryBody::HostRun(_)
                    | FactoryBody::HostSession(_)
                    | FactoryBody::ManualWorkspace(_) => {}
                }
                kinds.insert(body.kind());
                let held = HELD_BACK.contains(&(body.kind(), body.since()));
                assert_eq!(held, body.since() > FACTORY_SINCE, "{}", body.kind());
                if held {
                    assert_eq!(owed(body.since()), Some(body.since()), "{}", body.kind());
                }
            }
            assert_eq!(kinds.len(), samples.len());
            assert_eq!(HELD_BACK.len(), 3);
            assert_eq!(owed(HOSTS_SINCE - 1), None);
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
            assert_eq!(sent_to(&peers, HOSTS_SINCE - 1).await, (vec![1, 5], 5));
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
}
