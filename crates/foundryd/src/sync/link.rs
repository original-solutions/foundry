//! One link to a peer: hello, catch-up, then live sends and heartbeats until it ends.
//!
//! The dialing end says hello first. The accepting end waits for that hello and answers in
//! the lower of the two protocol numbers, and from then on each end sends in that protocol, so
//! a newer machine speaks the older form to an older peer. A later protocol that changes a
//! message's shape converts it to the older shape where [`records_message`] builds it.
//!
//! Past the hellos, sending and reading run side by side, so a send that waits on a slow peer
//! never stops this end hearing it.
//!
//! The heartbeat is an empty records message. A round that sends none of this machine's records
//! sends one, and on each tick that passes while a round is still running, because it waits on
//! the store or on anything else, the link sends one without waiting for room in the queue. On
//! an open link past its first settings, a slow store therefore never makes this machine look
//! offline. The hello, which reads the store, and the first settings still wait on the store
//! with no heartbeat beside them. The heartbeat shows that the link and the daemon are alive,
//! not the store, so a store call that never returns leaves this machine online to its peers
//! while its records stop. The receiving end hears an empty message without touching its store.
//!
//! Once a coordinator is set ([`super::Peers::coordinate`]), each end of a link sends the shared
//! settings it holds first after the hellos, before any record, and again whenever their `seq` changes; a machine is therefore never heard from
//! on such a link before its settings are taken. Settings and edits a link receives go to the
//! coordinator, which merges them or numbers the edit, and an answer to an edit this machine
//! sent goes to the coordinator that waits for it; with none set they are ignored.
//!
//! A link also carries factory records ([`super::factory`]): each hello names the factory versions
//! it holds, of its own the newest the link carries, and each round sends this machine's
//! factory records after its P1 records.

use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundry_proto::messages::{MIN_PROTOCOL, NewerKinds, PROTOCOL, PeerMessage, PeerMessageOf};
use foundry_proto::record::AnyRecord;
use serde::Serialize;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{Instant, timeout, timeout_at};

use super::factory::{self, Feed, Sent};
use super::pieces::{self, Assembling};
use super::{
    BATCH, Conn, Inner, OFFLINE_AFTER, Opened, RETRY_REFUSED, TICK, WARN_EVERY, delivery, on_store,
};
use crate::store::factory::Arrived;

/// Runs a link until it closes, the peer is silent for [`OFFLINE_AFTER`], the peer is not (or
/// is no longer) one this machine links with ([`links_with`]: it is listed, or this machine's
/// list holds no machine but itself), or the peer takes nothing for [`OFFLINE_AFTER`].
/// `dialed` is the machine this end dialed, or `None` for a link a peer opened. `first` is the
/// peer's first message when the caller has already read and parsed it, so the hello is
/// neither read nor parsed again. Gives back why the link ended, in words for a person.
pub(super) async fn run(
    inner: &Inner,
    conn: Conn,
    dialed: Option<MachineId>,
    first: Option<PeerMessage>,
) -> String {
    let Conn { send, mut recv } = conn;
    let (open, catching) = match hello(inner, &send, &mut recv, dialed, first).await {
        Ok(opened) => opened,
        Err(why) => return why,
    };
    let opened = inner.opened(open.peer, open.speak, send.clone());
    let feed = Feed::new(open.factory_sent, open.newer_kinds, open.speak);
    delivery::opened(
        inner,
        open.peer,
        opened.number,
        open.speak,
        feed.own().sent(),
        open.newer_kinds
            .filter(|_| feed.resends())
            .map(|asked| asked.done),
    );
    if feed.resends() {
        let owes = feed.owes(inner).await;
        delivery::owes(inner, open.peer, owes);
    }
    // The link counts as open before this waits on the store: a peer that has this machine's
    // hello may be sent to at once, and an edit sent before then would find no link.
    factory::spoke(inner, open.peer, open.speak).await;
    tokio::select! {
        why = sending(inner, &send, &open, &opened, feed) => why,
        why = reading(inner, &mut recv, open.peer, open.speak, catching) => why,
    }
}

/// Why a link ended when it closed under it.
const CLOSED: &str = "the link closed";

const ASKS_AGAIN: &str = "the link closed to ask again for the records this machine refused";

/// Sends this machine's new records every [`TICK`] until the peer is no longer one this machine
/// links with ([`links_with`]: it is listed, or this machine's list holds no machine but
/// itself) or stops taking them. Changed settings go first in each round, so a peer just removed
/// from the list is sent the copy that removed it before its link closes, and holds its own
/// removal. New factory records go last, on a link that carries them, one message a round and
/// only once the last one has left the queue, whatever else is queued behind it; while more of
/// them wait, the next round starts as soon as it has.
///
/// The settings go once before the first tick, so no heartbeat precedes them. A round that
/// is still running when a tick passes, because it waits on the store or on anything else, is
/// covered by a heartbeat on that tick ([`beat`]), so a slow round never makes this machine
/// look offline.
async fn sending(
    inner: &Inner,
    send: &Sender<String>,
    open: &Open,
    opened: &Opened<'_>,
    feed: Feed,
) -> String {
    let mut cursors = Cursors {
        sent: open.sent,
        factory: feed,
        settings_sent: None,
        warned: None,
        behind: usize::MAX,
    };
    if !send_settings(inner, send, open, &mut cursors).await {
        return CLOSED.to_owned();
    }
    let mut every = tokio::time::interval(TICK);
    loop {
        every.tick().await;
        let round = round(inner, send, open, opened, &mut cursors);
        tokio::pin!(round);
        let next = loop {
            tokio::select! {
                biased;
                next = &mut round => break next,
                _ = every.tick() => {
                    if !beat(send, open) {
                        return CLOSED.to_owned();
                    }
                }
            }
        };
        match next {
            Next::Closed => return CLOSED.to_owned(),
            Next::Left => return "it left the machine list".to_owned(),
            Next::Now => every.reset_immediately(),
            Next::Tick => {}
        }
    }
}

/// Where a link's sending stands between one round and the next.
struct Cursors {
    /// The highest version of this machine's records sent on the link.
    sent: u64,
    factory: Feed,
    /// The `seq` of the shared settings last sent.
    settings_sent: Option<u64>,
    /// When the warning about an unreadable record of this machine's own last went out.
    warned: Option<Instant>,
    behind: usize,
}

impl Cursors {
    fn queued(&mut self, messages: usize) {
        self.behind = self.behind.saturating_add(messages);
    }
}

/// What follows a round.
enum Next {
    /// The link is closed.
    Closed,
    /// The peer is no longer one this machine links with.
    Left,
    /// The next round starts at the next tick.
    Tick,
    /// The next round starts now.
    Now,
}

/// One round of [`sending`]: the changed settings, the check that the peer is still linked with,
/// this machine's new records, then its new factory records.
async fn round(
    inner: &Inner,
    send: &Sender<String>,
    open: &Open,
    opened: &Opened<'_>,
    cursors: &mut Cursors,
) -> Next {
    if !send_settings(inner, send, open, cursors).await {
        return Next::Closed;
    }
    if !links_with(inner, open.peer).await {
        tracing::info!("sync: {} left the machine list; link closed", open.peer);
        return Next::Left;
    }
    if !send_own(inner, send, open, cursors).await {
        return Next::Closed;
    }
    let room = at_most(send, cursors.behind);
    let sent = cursors.factory.own().sent();
    let messages = cursors.factory.messages();
    let resends = cursors.factory.resends();
    if room {
        delivery::written(inner, open.peer, opened.number, sent);
    }
    let round = factory::feed(
        inner,
        send,
        open.peer,
        open.speak,
        &mut cursors.factory,
        room,
    )
    .await;
    if cursors.factory.messages() != messages {
        cursors.behind = 0;
    }
    if resends && !cursors.factory.resends() {
        delivery::took(inner, open.peer, opened.number);
    }
    if cursors.factory.own().sent() != sent {
        delivery::handed(inner, open.peer, cursors.factory.own().sent());
    }
    match round {
        Sent::Closed => Next::Closed,
        Sent::More if drained(send, cursors.behind).await => Next::Now,
        Sent::More | Sent::Done => Next::Tick,
    }
}

/// Queues an empty records message for the peer without waiting for room, and says whether the
/// link is still open. When the queue is full the messages already in it go first and count as
/// hearing from this machine, so the heartbeat is skipped rather than waited for, and it never
/// takes a slot a slow catch-up waits for.
fn beat(send: &Sender<String>, open: &Open) -> bool {
    let Ok(text) = serde_json::to_string(&records_message(open, Vec::new())) else {
        return true;
    };
    !matches!(
        send.try_send(text),
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_))
    )
}

/// Whether this end's writer has taken all but the last `behind` messages queued on `send`. It
/// may still be writing the last message it took.
fn at_most(send: &Sender<String>, behind: usize) -> bool {
    send.max_capacity() - send.capacity() <= behind
}

/// Waits until this end's writer has taken all but the last `behind` messages queued on `send`
/// ([`at_most`]), for at most a [`TICK`], and says whether it did.
async fn drained(send: &Sender<String>, behind: usize) -> bool {
    let start = Instant::now();
    let mut step = 0u32;
    loop {
        if send.is_closed() {
            return false;
        }
        if at_most(send, behind) {
            return true;
        }
        if start.elapsed() >= TICK {
            return false;
        }
        if step < 4 {
            tokio::task::yield_now().await;
        } else {
            let delay = match step {
                4 => Duration::from_micros(200),
                5 => Duration::from_millis(1),
                6 => Duration::from_millis(4),
                _ => DRAIN_POLL,
            };
            tokio::time::sleep(delay).await;
        }
        step = step.saturating_add(1);
    }
}

const DRAIN_POLL: Duration = Duration::from_millis(10);

/// Sends the shared settings this machine holds when a coordinator is set and their `seq` is not
/// the one last sent on this link, and says whether the link is still open. The copy is
/// the one for the link's protocol ([`foundry_proto::settings::SharedSettings::for_protocol`]).
async fn send_settings(
    inner: &Inner,
    send: &Sender<String>,
    open: &Open,
    cursors: &mut Cursors,
) -> bool {
    if inner.coordinator().is_none() {
        return true;
    }
    let prev = cursors.settings_sent;
    let settings = match on_store(&inner.store, move |store| store.settings_since(prev)).await {
        Ok(Some(settings)) => settings,
        Ok(None) => return true,
        Err(error) => {
            tracing::warn!("sync: cannot read the shared settings to send: {error}");
            return true;
        }
    };
    let seq = settings.seq;
    let message = PeerMessage::Settings {
        protocol: open.speak,
        settings: Box::new(settings.for_protocol(open.speak)),
    };
    let Some(queued) = send_in_pieces(send, open.speak, &message).await else {
        return false;
    };
    cursors.queued(queued);
    cursors.settings_sent = Some(seq);
    true
}

/// Takes the peer's messages until the link closes or the peer is silent for
/// [`OFFLINE_AFTER`].
///
/// After a message this machine cannot take (one it cannot read, or a record the store
/// refuses), the link takes no more records from the peer and no longer counts it as heard, so
/// the peer shows offline and its sessions unreachable within [`OFFLINE_AFTER`]. Records
/// arrive in version order, so the store keeps a prefix and loses nothing. The link stays open
/// for [`RETRY_REFUSED`], then ends, so the next link's hello asks again for everything past
/// that prefix: a passing store error clears then, and a record this build can never take is
/// resent once per link rather than once a second. Shared settings, edits and answers do not
/// depend on records, so a refused link still takes them: an edit sent on it is still numbered,
/// and the answer to one still arrives.
///
/// Factory records are refused apart ([`factory::take`]): after a factory record the store
/// refuses, or a factory message this build cannot read, the link takes no more factory records
/// from the peer, so the store keeps a prefix of them, but it goes on taking everything else
/// and counting the peer as heard. It ends [`RETRY_REFUSED`] later all the same, so the next
/// link's hello asks again for the factory records past that prefix, or, while a catch-up from
/// zero has not run to its end ([`factory::from_zero`]), for all that it asked for.
///
/// On a link whose hello asked the peer for its factory records from zero (`catching`), the
/// first factory message taken in full that marks its end ([`factory::Catching::ends_with`])
/// ends the catch-up, and the store notes it ([`factory::caught_up`]).
async fn reading(
    inner: &Inner,
    recv: &mut Receiver<String>,
    peer: MachineId,
    speak: u16,
    mut catching: Option<factory::Catching>,
) -> String {
    let mut refused: Option<Instant> = None;
    let mut factory_refused: Option<Instant> = None;
    let mut assembling = Assembling::default();
    let mut met = false;
    loop {
        let text = match timeout(OFFLINE_AFTER, recv.recv()).await {
            Ok(Some(text)) => text,
            Ok(None) => return CLOSED.to_owned(),
            Err(_) => {
                tracing::warn!("sync: a link to {peer} closed: silent for {OFFLINE_AFTER:?}");
                return format!("it sent nothing for {} s", OFFLINE_AFTER.as_secs());
            }
        };
        let text = match assembling.take(text) {
            Ok(Some(whole)) => whole,
            Ok(None) => {
                if met && refused.is_none() {
                    inner.heard_from(peer);
                }
                if assembling.skipping() && refused.is_some_and(|at| at.elapsed() >= RETRY_REFUSED)
                {
                    tracing::info!("sync: link to {peer} closed to ask again for what it refused");
                    return ASKS_AGAIN.to_owned();
                }
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    "sync: a message in pieces from {peer} could not be read: {error}; nothing \
                     more is taken from it on this link"
                );
                inner.note(
                    peer,
                    format!("a message in pieces could not be read: {error}"),
                );
                refused.get_or_insert_with(Instant::now);
                continue;
            }
        };
        if let Some(at) = refused {
            // Taken before the link closes, so the message that closes it is not lost.
            if let Ok(
                message @ (PeerMessage::Settings { .. }
                | PeerMessage::Edit { .. }
                | PeerMessage::Answer { .. }),
            ) = serde_json::from_str::<PeerMessage>(&text)
                && let Err(error) = take(inner, peer, speak, message).await
            {
                tracing::warn!("sync: {error}");
            }
            if at.elapsed() >= RETRY_REFUSED {
                tracing::info!("sync: link to {peer} closed to ask again for what it refused");
                return ASKS_AGAIN.to_owned();
            }
            continue;
        }
        let mut between_pieces = false;
        let taken = match serde_json::from_str::<PeerMessageOf<Arrived>>(&text) {
            Ok(PeerMessageOf::FactoryRecords { records, .. }) => {
                if factory_refused.is_none() {
                    let ends = catching
                        .as_ref()
                        .is_some_and(|catching| catching.ends_with(peer, &records));
                    match factory::take(inner, peer, speak, records).await {
                        Ok(()) if ends => {
                            factory::caught_up(inner, peer, speak).await;
                            catching = None;
                        }
                        Ok(()) => {}
                        Err(error) => factory_refused = Some(refuse_factory(peer, &error)),
                    }
                }
                Ok(())
            }
            Ok(message) => {
                between_pieces = matches!(
                    message,
                    PeerMessageOf::Edit { .. } | PeerMessageOf::Answer { .. }
                );
                take(inner, peer, speak, message).await
            }
            Err(error) if factory::is_message(&text) => {
                factory_refused.get_or_insert_with(|| {
                    refuse_factory(
                        peer,
                        &format!("a factory message from {peer} could not be read: {error}"),
                    )
                });
                Ok(())
            }
            Err(error) => Err(format!("a message from {peer} could not be read: {error}")),
        };
        match taken {
            Ok(()) => {
                met |= !between_pieces;
                if met {
                    inner.heard_from(peer);
                }
            }
            Err(error) => {
                tracing::warn!(
                    "sync: {error}; nothing more is taken from {peer} on this link, which \
                     closes in {RETRY_REFUSED:?} to ask again, and it shows offline until a link \
                     takes its records"
                );
                inner.note(peer, format!("this machine refused its records: {error}"));
                refused = Some(Instant::now());
            }
        }
        if refused.is_none() && factory_refused.is_some_and(|at| at.elapsed() >= RETRY_REFUSED) {
            tracing::info!(
                "sync: link to {peer} closed to ask again for the factory records it refused"
            );
            return "the link closed to ask again for the factory records this machine refused"
                .to_owned();
        }
    }
}

/// Says that no more factory records are taken from `peer` on this link after `error`, and
/// gives the moment they stopped.
fn refuse_factory(peer: MachineId, error: &str) -> Instant {
    tracing::warn!(
        "sync: {error}; no more factory records are taken from {peer} on this link, which \
         closes in {RETRY_REFUSED:?} to ask again"
    );
    Instant::now()
}

/// Sends this machine's records above the link's cursor, reading and sending one message of at most
/// [`BATCH`] at a time and moving the cursor past each one sent, and says whether the link is
/// still open. When nothing was sent, it sends one empty message, the heartbeat, so a read
/// error never makes this machine look offline. While a round waits, [`sending`] sends the
/// heartbeat itself.
///
/// A record of this machine's own that cannot be read (one a newer build wrote before a
/// rollback) stops the send at the batch that holds it: the batches below it go, and nothing
/// from that batch on goes to this peer, which then shows this machine online with the records
/// it had before. The warning says so once a minute until the row is fixed; reading around
/// such a row belongs with rollback (task 18).
async fn send_own(
    inner: &Inner,
    send: &Sender<String>,
    open: &Open,
    cursors: &mut Cursors,
) -> bool {
    let mut sent_any = false;
    loop {
        let (me, above) = (inner.me, cursors.sent);
        let batch = match on_store(&inner.store, move |store| {
            store.since_limited(me, above, BATCH)
        })
        .await
        {
            Ok(batch) => batch,
            Err(error) => {
                if cursors.warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
                    tracing::warn!(
                        "sync: this machine's records above version {above} cannot be read, \
                         so {} is not sent them: {error}",
                        open.peer
                    );
                    cursors.warned = Some(Instant::now());
                }
                break;
            }
        };
        let Some(newest) = batch.last().map(AnyRecord::version) else {
            break;
        };
        let full = batch.len() == BATCH;
        let message = records_message(open, batch);
        let Some(queued) = send_in_pieces(send, open.speak, &message).await else {
            return false;
        };
        cursors.queued(queued);
        cursors.sent = newest;
        sent_any = true;
        if !full {
            break;
        }
    }
    if sent_any {
        return true;
    }
    cursors.queued(1);
    send_message(send, &records_message(open, Vec::new())).await
}

fn records_message(open: &Open, records: Vec<AnyRecord>) -> PeerMessage {
    PeerMessage::Records {
        protocol: open.speak,
        records,
    }
}

/// A link past its hellos.
struct Open {
    peer: MachineId,
    /// The protocol both ends speak: the lower of the two.
    speak: u16,
    /// The highest version of this machine's records the peer holds.
    sent: u64,
    /// The highest version of this machine's factory records the peer holds: none on a link
    /// that carries no factory record.
    factory_sent: u64,
    newer_kinds: Option<NewerKinds>,
}

/// Exchanges hellos, and refuses a peer that is not in the machine list ([`links_with`]), is
/// this machine, or is not the machine that was dialed. A hello does not count as hearing from
/// the peer: that waits for a message this machine takes. Gives the link, with the catch-up of
/// the peer's factory records from zero it runs if this machine's hello asked for one.
///
/// A machine whose list holds no machine but itself takes a record link from any machine. A
/// link reaches `hello` only after `Keys::accept` has proved a key this machine holds, so
/// after `foundryd join` the only machine it lets in is the one that admitted it. The joined
/// machine then takes that machine's settings through the normal merge, and the current rule,
/// the machine list, applies from then on. A machine whose list is later cut down to itself
/// takes a record link again from any machine whose key it still holds.
async fn hello(
    inner: &Inner,
    send: &Sender<String>,
    recv: &mut Receiver<String>,
    dialed: Option<MachineId>,
    first: Option<PeerMessage>,
) -> Result<(Open, Option<factory::Catching>), String> {
    const UNREADABLE: &str = "this machine cannot read the versions it holds";
    let mut asked = None;
    if let Some(expected) = dialed {
        let asks = factory::from_zero(inner, expected, None).await;
        let own = own_hello(inner, PROTOCOL, &asks).await.ok_or(UNREADABLE)?;
        if !send_message(send, &own).await {
            return Err(CLOSED.to_owned());
        }
        asked = Some(asks);
    }
    let first = match first {
        Some(message) => Some(message),
        None => {
            let text = timeout_at(Instant::now() + OFFLINE_AFTER, recv.recv())
                .await
                .map_err(|_| {
                    format!(
                        "it said no hello within {} s of the link opening",
                        OFFLINE_AFTER.as_secs()
                    )
                })?
                .ok_or(CLOSED)?;
            serde_json::from_str(&text).ok()
        }
    };
    let Some(PeerMessage::Hello {
        protocol,
        machine,
        versions,
        factory_versions,
        newer_kinds,
    }) = first
    else {
        tracing::warn!("sync: a link opened without a hello");
        return Err("it opened the link without a hello".to_owned());
    };
    let allowed = match dialed {
        Some(expected) => machine == expected,
        None => machine != inner.me && links_with(inner, machine).await,
    };
    if !allowed {
        tracing::warn!("sync: refused a link from {machine}: not a peer of this machine");
        return Err(match dialed {
            Some(_) => format!("its address answered as another machine, {machine}"),
            None => format!("{machine} is not a peer of this machine"),
        });
    }
    let speak = protocol.min(PROTOCOL);
    if protocol < MIN_PROTOCOL {
        tracing::warn!("sync: refused a link from {machine}: it speaks protocol {protocol}");
        return Err(format!(
            "it speaks protocol {protocol}, below {MIN_PROTOCOL}, the oldest this build links with: update that machine to this build"
        ));
    }
    let mut open = Open {
        peer: machine,
        speak,
        sent: versions.get(&inner.me).copied().unwrap_or(0),
        factory_sent: factory_versions.get(&inner.me).copied().unwrap_or(0),
        newer_kinds,
    };
    raise_own_versions(inner, &mut open).await?;
    let asks = match asked {
        Some(asks) => asks,
        None => {
            let asks = factory::from_zero(inner, machine, Some(speak)).await;
            let own = own_hello(inner, speak, &asks).await.ok_or(UNREADABLE)?;
            if !send_message(send, &own).await {
                return Err(CLOSED.to_owned());
            }
            asks
        }
    };
    let catching = factory::Catching::new(&asks, speak, factory_versions.get(&machine).copied());
    Ok((open, catching))
}

const UNUSABLE_VERSION: u64 = 1 << 53;

async fn raise_own_versions(inner: &Inner, open: &mut Open) -> Result<(), String> {
    let peer = open.peer;
    let mut unusable = [None, None];
    let mut usable = |kind: usize, version: &mut u64| {
        if *version >= UNUSABLE_VERSION {
            unusable[kind] = unusable[kind].max(Some(*version));
            *version = 0;
        }
        *version
    };
    let records = usable(0, &mut open.sent);
    let factory = usable(1, &mut open.factory_sent).max(
        open.newer_kinds
            .as_mut()
            .map_or(0, |newer| usable(1, &mut newer.held)),
    );
    for (kind, version) in ["records", "factory records"].into_iter().zip(unusable) {
        if let Some(version) = version {
            tracing::warn!(
                "sync: {peer} says it holds this machine's {kind} up to version {version}, which is too high to use, so this link ignores that number"
            );
        }
    }
    let me = inner.me;
    let raised = on_store(&inner.store, move |store| {
        let left = store.own_left_below(me, records, factory)?;
        let rose = store.raise_own_versions(records, factory)?;
        Ok::<_, crate::store::StoreError>(rose.then_some(left))
    })
    .await;
    match raised {
        Ok(Some((left, factory_left))) => {
            let named = |version: u64, unusable: Option<u64>| match (version, unusable) {
                (0, Some(_)) => "(ignored)".to_owned(),
                _ => version.to_string(),
            };
            let mut warning = format!(
                "sync: {peer} says it holds this machine's records up to version {}, factory records up to {}, and at least one is above what this store wrote; new records now go above them",
                named(records, unusable[0]),
                named(factory, unusable[1]),
            );
            if left + factory_left > 0 {
                warning.push_str(&format!(
                    "; {left} records and {factory_left} factory records already in this store keep lower versions: {peer} may already hold some of them, and gets the others only when they are written again"
                ));
            }
            tracing::warn!("{warning}");
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(
                "sync: cannot raise the versions this machine writes above those {peer} holds: {error}"
            );
            return Err("this machine cannot raise the versions it writes".to_owned());
        }
    }
    Ok(())
}

/// This machine's hello in `protocol`: the P1 versions it holds, the factory versions, and what
/// it `asks` the peer for from zero ([`factory::from_zero`]).
async fn own_hello(inner: &Inner, protocol: u16, asks: &factory::Asks) -> Option<PeerMessage> {
    match on_store(&inner.store, |store| store.versions()).await {
        Ok(versions) => {
            let mut factory_versions = factory::versions(inner, asks.carries).await;
            let newer_kinds = asks.of(&mut factory_versions);
            Some(PeerMessage::Hello {
                protocol,
                machine: inner.me,
                versions,
                factory_versions,
                newer_kinds,
            })
        }
        Err(error) => {
            tracing::warn!("sync: cannot read the versions held: {error}");
            None
        }
    }
}

type ListedCache = (u64, std::collections::BTreeSet<MachineId>);

/// The machine ids in `store`'s shared settings, reusing `cached` while the settings are
/// unchanged, and the ids to cache when it read them again.
fn ids_in_store(
    store: &crate::store::Store,
    cached: Option<&ListedCache>,
) -> Result<(std::collections::BTreeSet<MachineId>, Option<ListedCache>), crate::store::StoreError>
{
    Ok(match store.settings_since(cached.map(|(seq, _)| *seq))? {
        None => (cached.map(|(_, ids)| ids.clone()).unwrap_or_default(), None),
        Some(settings) => {
            let ids: std::collections::BTreeSet<MachineId> =
                settings.machines.into_iter().map(|m| m.id).collect();
            (ids.clone(), Some((settings.seq, ids)))
        }
    })
}

/// The machine ids in the machine list, through the cache, or `None` when it cannot be read.
async fn listed_ids(inner: &Inner) -> Option<std::collections::BTreeSet<MachineId>> {
    let cached = super::lock(&inner.listed_cache).clone();
    let result = on_store(&inner.store, move |store| {
        ids_in_store(store, cached.as_ref())
    })
    .await;
    match result {
        Ok((ids, updated)) => {
            if let Some(cache) = updated {
                *super::lock(&inner.listed_cache) = Some(cache);
            }
            Some(ids)
        }
        Err(error) => {
            tracing::warn!("sync: cannot read the machine list: {error}");
            None
        }
    }
}

/// Whether `machine` is in the machine list: the rule for who is a peer for calls and relays,
/// and for record links once the list holds another machine ([`links_with`]).
pub(super) async fn listed(inner: &Inner, machine: MachineId) -> bool {
    listed_ids(inner)
        .await
        .is_some_and(|ids| ids.contains(&machine))
}

/// Whether a record link with `machine` is allowed: it is in the machine list, or the list
/// holds no machine but this one (or is empty), so a machine just joined takes a link from the
/// machine that admitted it before it has that machine's settings. That holds whenever the
/// list is cut down to this machine, for any machine whose key it holds. A list that cannot be
/// read allows nothing.
async fn links_with(inner: &Inner, machine: MachineId) -> bool {
    listed_ids(inner)
        .await
        .is_some_and(|ids| ids.contains(&machine) || ids.iter().all(|id| *id == inner.me))
}

/// Sends `message`, and says whether the link is still open. A message that cannot be
/// written as JSON is skipped. A peer that takes nothing for [`OFFLINE_AFTER`] ends the link.
pub(super) async fn send_message(send: &Sender<String>, message: &impl Serialize) -> bool {
    match written(message) {
        Some(text) => send_text(send, text).await,
        None => true,
    }
}

async fn send_in_pieces(
    send: &Sender<String>,
    speak: u16,
    message: &impl Serialize,
) -> Option<usize> {
    match written(message) {
        Some(text) => pieces::send_counted(send, speak, text).await,
        None => Some(0),
    }
}

fn written(message: &impl Serialize) -> Option<String> {
    serde_json::to_string(message)
        .inspect_err(|error| tracing::warn!("sync: a message could not be written: {error}"))
        .ok()
}

/// Sends a message already written as JSON, and says whether the link is still open, as
/// [`send_message`] does.
pub(super) async fn send_text(send: &Sender<String>, text: String) -> bool {
    matches!(timeout(OFFLINE_AFTER, send.send(text)).await, Ok(Ok(())))
}

/// Takes one message from `peer`, which sent it on a link in protocol `speak`: the records in
/// it, each only if `peer` owns it and it is newer. A record that cannot be stored is an error,
/// and nothing after it is taken: the store then holds a prefix of the peer's records. A message
/// with no records is the heartbeat and does not touch the store.
///
/// Shared settings are merged by the coordinator, an edit is handed to it to number or pass
/// on, and an answer to the edit it waits on; with no coordinator set all three are ignored.
async fn take<R>(
    inner: &Inner,
    peer: MachineId,
    speak: u16,
    message: PeerMessageOf<R>,
) -> Result<(), String> {
    let records = match message {
        PeerMessageOf::Records { records, .. } => records,
        PeerMessageOf::Settings { settings, .. } => {
            if let Some(coordinator) = inner.coordinator() {
                coordinator
                    .take_settings(peer, speak, *settings)
                    .await
                    .map_err(|error| format!("settings from {peer} not stored: {error}"))?;
            }
            return Ok(());
        }
        PeerMessageOf::Edit { id, edit, .. } => {
            if let Some(coordinator) = inner.coordinator() {
                coordinator.take_edit(peer, id, edit);
            }
            return Ok(());
        }
        PeerMessageOf::Answer { id, outcome, .. } => {
            if let Some(coordinator) = inner.coordinator() {
                coordinator.take_answer(id, outcome);
            }
            return Ok(());
        }
        // A relay or a call opens a link of its own and means nothing on a record link.
        PeerMessageOf::Hello { .. }
        | PeerMessageOf::Relay { .. }
        | PeerMessageOf::Call { .. }
        | PeerMessageOf::Piece { .. } => {
            return Ok(());
        }
        // `reading` takes factory records itself, so that one refused stops only the factory
        // records on the link; none reaches this point.
        PeerMessageOf::FactoryRecords { .. } => return Ok(()),
    };
    if records.is_empty() {
        return Ok(());
    }
    on_store(&inner.store, move |store| {
        store
            .apply_batch(&records, peer, |record| {
                tracing::warn!(
                    "sync: {peer} sent a record owned by {}; refused",
                    record.owner()
                );
            })
            .map_err(|error| format!("a record from {peer} not stored: {error}"))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::settings::Machine;
    use futures::future::BoxFuture;

    use super::*;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use foundry_proto::hex::Hex;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    const WAIT: Duration = Duration::from_secs(5);

    /// A machine whose list holds `listed`, a peer dialing it, and the peer's end of the link.
    struct Dialed {
        _data: tempfile::TempDir,
        theirs: Conn,
        accepting: tokio::task::JoinHandle<()>,
    }

    impl Dialed {
        /// This machine lists `listed` (by id) and accepts a link `peer` opens with a hello.
        async fn new(listed: impl FnOnce(MachineId) -> Vec<MachineId>, peer: MachineId) -> Self {
            Self::open(listed, peer, false).await
        }

        /// As [`Dialed::new`]; when `unreadable`, the stored settings are then damaged through
        /// a second connection to the database file, so the machine list cannot be read.
        async fn open(
            listed: impl FnOnce(MachineId) -> Vec<MachineId>,
            peer: MachineId,
            unreadable: bool,
        ) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines = listed(me)
                .into_iter()
                .enumerate()
                .map(|(i, id)| Machine {
                    id,
                    name: format!("machine-{i}"),
                    address: format!("100.64.0.{}", i + 1),
                    key: Hex::default(),
                })
                .collect();
            store.apply_settings(held).unwrap();
            if unreadable {
                rusqlite::Connection::open(data.path().join("foundry.db"))
                    .unwrap()
                    .execute("UPDATE settings SET settings = 'not settings'", [])
                    .unwrap();
            }
            let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(NoDial));
            let (ours, theirs) = Conn::pair();
            let accepting = tokio::spawn(async move { peers.accept(ours).await });
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            theirs
                .send
                .send(serde_json::to_string(&hello).unwrap())
                .await
                .unwrap();
            Self {
                _data: data,
                theirs,
                accepting,
            }
        }

        /// The next message on the link, or `None` when it closed or sent nothing in time.
        async fn next(&mut self) -> Option<PeerMessage> {
            let text = timeout(WAIT, self.theirs.recv.recv()).await.ok()??;
            Some(serde_json::from_str(&text).unwrap())
        }

        /// Whether the link was accepted: a hello came back.
        async fn accepted(&mut self) -> bool {
            matches!(self.next().await, Some(PeerMessage::Hello { .. }))
        }
    }

    #[tokio::test]
    async fn a_machine_whose_list_holds_only_itself_opens_a_link_a_peer_dialed() {
        let mut link = Dialed::new(|me| vec![me], MachineId::random()).await;

        assert!(link.accepted().await, "the link was refused");
        // The link stays open past its first tick: a heartbeat arrives, not a close.
        assert!(
            matches!(link.next().await, Some(PeerMessage::Records { .. })),
            "the link closed instead of sending"
        );
        assert!(!link.accepting.is_finished());
    }

    #[tokio::test]
    async fn a_machine_whose_list_is_empty_opens_a_link_a_peer_dialed() {
        let mut link = Dialed::new(|_| Vec::new(), MachineId::random()).await;

        assert!(link.accepted().await, "the link was refused");
    }

    #[tokio::test]
    async fn a_machine_whose_list_holds_another_machine_refuses_a_link_from_one_not_in_it() {
        let mut link = Dialed::new(|me| vec![me, MachineId::random()], MachineId::random()).await;

        assert!(!link.accepted().await, "the link was accepted");
        link.accepting.await.unwrap();
    }

    #[tokio::test]
    async fn a_machine_whose_list_holds_one_other_machine_refuses_a_link_from_a_third() {
        let mut link = Dialed::new(|_| vec![MachineId::random()], MachineId::random()).await;

        assert!(!link.accepted().await, "the link was accepted");
        link.accepting.await.unwrap();
    }

    #[tokio::test]
    async fn a_machine_removed_from_the_list_is_sent_the_copy_that_removed_it_before_its_link_closes()
     {
        use foundry_proto::settings::Edit;

        use crate::coordinator::{Coordinator, numbered};

        let data = tempfile::tempdir().unwrap();
        let (me, peer, third) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.machines = [me, peer, third]
            .iter()
            .enumerate()
            .map(|(i, id)| Machine {
                id: *id,
                name: format!("machine-{i}"),
                address: format!("100.64.0.{}", i + 1),
                key: Hex::default(),
            })
            .collect();
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let (ours, mut theirs) = Conn::pair();
        let accepting = tokio::spawn(async move { peers.accept(ours).await });
        let hello = PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: peer,
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        };
        theirs
            .send
            .send(serde_json::to_string(&hello).unwrap())
            .await
            .unwrap();
        let next = |recv: &mut tokio::sync::mpsc::Receiver<String>| {
            let text = recv.try_recv().ok()?;
            Some(serde_json::from_str::<PeerMessage>(&text).unwrap())
        };
        // The link is up: the peer has been sent this machine's settings.
        let deadline = Instant::now() + WAIT;
        let mut settled = false;
        while !settled {
            assert!(Instant::now() < deadline, "no settings on the open link");
            while let Some(message) = next(&mut theirs.recv) {
                settled |= matches!(message, PeerMessage::Settings { .. });
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        {
            let mut store = store.lock().unwrap();
            let held = store.settings().unwrap();
            let removal = numbered(&held, &Edit::RemoveMachine { id: peer }, me);
            store.apply_settings(removal).unwrap();
        }

        // Read to the close: the copy that removed the peer comes first.
        let mut sent_removal = false;
        while let Ok(Some(text)) = timeout(WAIT, theirs.recv.recv()).await {
            if let PeerMessage::Settings { settings, .. } = serde_json::from_str(&text).unwrap() {
                sent_removal |= settings.is_removed(peer);
            }
        }
        assert!(
            timeout(WAIT, accepting).await.is_ok(),
            "the link did not close"
        );
        assert!(sent_removal, "the link closed without sending the removal");
    }

    #[tokio::test]
    async fn a_machine_whose_list_cannot_be_read_refuses_a_link() {
        let mut link = Dialed::open(|me| vec![me], MachineId::random(), true).await;

        assert!(!link.accepted().await, "the link was accepted");
        link.accepting.await.unwrap();
    }

    /// A machine with a store of its own whose list holds only itself.
    fn node() -> (tempfile::TempDir, MachineId, Arc<Mutex<Store>>, Peers) {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.machines = vec![Machine {
            id: me,
            name: "me".into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        }];
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        (data, me, store, peers)
    }

    /// Locks `store` on a thread of its own, runs `held` under the lock, then keeps the lock
    /// for `hold` more. Returns once the lock is taken and `held` has run.
    async fn hold_store(
        store: &Arc<Mutex<Store>>,
        hold: Duration,
        held: impl FnOnce(&mut Store) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let store = store.clone();
        let (ready, locked) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut guard = store.lock().unwrap();
            held(&mut guard);
            ready.send(()).unwrap();
            std::thread::sleep(hold);
        });
        tokio::task::spawn_blocking(move || locked.recv().unwrap())
            .await
            .unwrap();
        thread
    }

    fn workspace_record(store: &mut Store, owner: MachineId) -> AnyRecord {
        use foundry_proto::ids::{ProjectId, WorkspaceId};
        use foundry_proto::record::{Record, Workspace};
        let record = AnyRecord::Workspace(Record {
            owner,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Workspace {
                id: WorkspaceId::random(),
                project: ProjectId(uuid::Uuid::from_u128(1)),
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
                setup: None,
            },
        });
        store.apply(&record, owner).unwrap();
        record
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn hello_as(peer: MachineId, protocol: u16) -> String {
        serde_json::to_string(&PeerMessage::Hello {
            protocol,
            machine: peer,
            versions: BTreeMap::new(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn a_machine_whose_store_is_held_past_offline_after_stays_online_to_its_peer() {
        let (_da, a_id, a_store, a) = node();
        let (_db, b_id, b_store, b) = node();
        let (ours, theirs) = Conn::pair();
        let dialing = a.clone();
        let dial = tokio::spawn(async move {
            run(&dialing.inner, ours, Some(b_id), None).await;
        });
        let accepting = b.clone();
        let accept = tokio::spawn(async move { accepting.accept(theirs).await });
        until("B never heard A", || b.online().contains(&a_id)).await;

        let written = Arc::new(Mutex::new(Vec::new()));
        let writing = written.clone();
        let held = hold_store(
            &a_store,
            OFFLINE_AFTER + Duration::from_secs(2),
            move |store| {
                for _ in 0..3 {
                    let record = workspace_record(store, a_id);
                    writing.lock().unwrap().push(record.version());
                }
            },
        )
        .await;
        let start = Instant::now();
        while start.elapsed() < OFFLINE_AFTER + Duration::from_secs(1) {
            assert!(
                b.online().contains(&a_id),
                "B shows A offline {:?} into the hold",
                start.elapsed()
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        tokio::task::spawn_blocking(move || held.join().unwrap())
            .await
            .unwrap();

        until("A's records did not reach B", || {
            b_store.lock().unwrap().since(a_id, 0).unwrap().len() == 3
        })
        .await;
        let versions: Vec<u64> = b_store
            .lock()
            .unwrap()
            .since(a_id, 0)
            .unwrap()
            .iter()
            .map(AnyRecord::version)
            .collect();
        let written = written.lock().unwrap().clone();
        assert_eq!(versions, written, "B holds other versions than A wrote");
        dial.abort();
        accept.abort();
    }

    #[tokio::test]
    async fn an_empty_records_message_is_heard_without_the_store() {
        let (_data, _me, store, peers) = node();
        let a_id = MachineId::random();
        let (ours, mut theirs) = Conn::pair();
        let accepting = peers.clone();
        let accept = tokio::spawn(async move { accepting.accept(ours).await });
        theirs.send.send(hello_as(a_id, PROTOCOL)).await.unwrap();
        let reply = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
        assert!(matches!(
            serde_json::from_str(&reply),
            Ok(PeerMessage::Hello { .. })
        ));
        assert!(!peers.online().contains(&a_id), "a hello was heard");
        // The link writes to the store (`factory::spoke`) before it reads, so a hold taken now
        // could land on link open, and the empty Records would wait for the hold to end. The
        // link sends only once that write is done, so its first message after the hello says
        // it is reading.
        let first = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
        assert!(
            !matches!(serde_json::from_str(&first), Ok(PeerMessage::Hello { .. })),
            "the first message after the hello: {first}"
        );

        let held = hold_store(&store, Duration::from_secs(4), |_| {}).await;
        let empty = PeerMessage::Records {
            protocol: PROTOCOL,
            records: Vec::new(),
        };
        theirs
            .send
            .send(serde_json::to_string(&empty).unwrap())
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !peers.online().contains(&a_id) {
            assert!(
                Instant::now() < deadline,
                "an empty Records was not heard while the store was held"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        accept.abort();
        tokio::task::spawn_blocking(move || held.join().unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_first_settings_go_before_any_heartbeat_when_the_store_is_slow_at_link_open() {
        use crate::coordinator::Coordinator;

        let (_data, me, store, peers) = node();
        let peer = MachineId::random();
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let (ours, mut theirs) = Conn::pair();
        let dialing = peers.clone();
        let dial = tokio::spawn(async move {
            run(&dialing.inner, ours, Some(peer), None).await;
        });
        let first = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
        assert!(matches!(
            serde_json::from_str(&first),
            Ok(PeerMessage::Hello { .. })
        ));

        let held_for = Duration::from_secs(3);
        let held = hold_store(&store, held_for, |_| {}).await;
        theirs.send.send(hello_as(peer, PROTOCOL)).await.unwrap();
        let during = timeout(held_for - Duration::from_millis(500), theirs.recv.recv()).await;
        assert!(
            during.is_err(),
            "a message arrived while the store was held: {during:?}"
        );
        tokio::task::spawn_blocking(move || held.join().unwrap())
            .await
            .unwrap();

        let next = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
        assert!(
            matches!(
                serde_json::from_str(&next),
                Ok(PeerMessage::Settings { .. })
            ),
            "the first message after the hello was not the settings: {next}"
        );
        dial.abort();
        drop(coordinator);
    }

    #[tokio::test]
    async fn a_heartbeat_skips_a_full_queue_and_ends_only_when_the_queue_is_closed() {
        let open = Open {
            peer: MachineId::random(),
            speak: PROTOCOL,
            sent: 0,
            factory_sent: 0,
            newer_kinds: None,
        };
        let (send, mut recv) = tokio::sync::mpsc::channel::<String>(1);
        send.try_send("queued".to_owned()).unwrap();
        assert!(beat(&send, &open), "a full queue ended the link");
        assert_eq!(recv.try_recv().as_deref(), Ok("queued"));
        assert!(recv.try_recv().is_err(), "the heartbeat took a slot");
        drop(recv);
        assert!(!beat(&send, &open), "a closed queue did not end the link");
    }

    mod lost_store {
        use foundry_proto::factory::{FactoryBody, RunEvent, RunId};

        use super::*;
        use crate::test_log::Logged;

        const UNUSABLE: u64 = 1 << 53;

        #[derive(Clone, Copy, Debug, Default)]
        struct Held {
            records: Option<u64>,
            factory: Option<u64>,
            newer_kinds: Option<u64>,
        }

        const HIGHER: Held = Held {
            records: Some(500),
            factory: Some(700),
            newer_kinds: None,
        };

        fn hello_holding(peer: MachineId, protocol: u16, me: MachineId, held: Held) -> String {
            let of_mine = |version: Option<u64>| version.map(|version| (me, version));
            serde_json::to_string(&PeerMessage::Hello {
                protocol,
                machine: peer,
                versions: of_mine(held.records).into_iter().collect(),
                factory_versions: of_mine(held.factory).into_iter().collect(),
                newer_kinds: held.newer_kinds.map(|held| NewerKinds { done: 0, held }),
            })
            .unwrap()
        }

        async fn opens(theirs: &mut Conn) {
            for expected in ["hello", "first message after it"] {
                timeout(WAIT, theirs.recv.recv())
                    .await
                    .unwrap_or_else(|_| panic!("no {expected}"))
                    .unwrap_or_else(|| panic!("the link closed before the {expected}"));
            }
        }

        async fn next_versions_after(held: Held) -> (MachineId, (u64, u64)) {
            let (_data, me, store, peers) = node();
            let peer = MachineId::random();
            let (ours, mut theirs) = Conn::pair();
            let accept = tokio::spawn(async move { peers.accept(ours).await });
            let hello = hello_holding(peer, PROTOCOL, me, held);
            theirs.send.send(hello).await.unwrap();
            opens(&mut theirs).await;
            let next = next_versions(&store);
            accept.abort();
            (peer, next)
        }

        fn next_versions(store: &Mutex<Store>) -> (u64, u64) {
            let mut store = store.lock().unwrap();
            (
                store.own_next_version().unwrap(),
                store.own_next_factory_version().unwrap(),
            )
        }

        fn warnings_naming(logged: &Logged, peer: MachineId) -> Vec<String> {
            let peer = peer.to_string();
            let mut warnings = logged.warnings();
            warnings.retain(|line| line.contains(&peer));
            warnings
        }

        fn run_event() -> FactoryBody {
            FactoryBody::RunEvent(RunEvent {
                run: RunId::new("original-solutions/foundry", 2667, 1).unwrap(),
                generation: 1,
                ts: "2026-12-31T10:40:00.000Z".into(),
                ms: 1_798_713_600_000,
                event: "gate_failed".into(),
                data: serde_json::json!({}),
                cause: None,
            })
        }

        fn list(store: &Mutex<Store>, machines: &[MachineId]) {
            let mut store = store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines = machines
                .iter()
                .enumerate()
                .map(|(i, &id)| Machine {
                    id,
                    name: format!("machine-{i}"),
                    address: format!("100.64.0.{}", i + 1),
                    key: Hex::default(),
                })
                .collect();
            store.apply_settings(held).unwrap();
        }

        async fn sent_of_both_kinds(theirs: &mut Conn) -> (Vec<u64>, Vec<u64>) {
            let (mut records_sent, mut factory_sent) = (Vec::new(), Vec::new());
            let deadline = Instant::now() + WAIT;
            while records_sent.is_empty() || factory_sent.is_empty() {
                let text = timeout_at(deadline, theirs.recv.recv())
                    .await
                    .unwrap_or_else(|_| {
                        panic!("sent only records {records_sent:?}, factory {factory_sent:?}")
                    })
                    .expect("the link closed");
                match serde_json::from_str(&text) {
                    Ok(PeerMessage::Records { records, .. }) => {
                        records_sent.extend(records.iter().map(AnyRecord::version));
                    }
                    Ok(PeerMessage::FactoryRecords { records, .. }) => {
                        factory_sent.extend(records.iter().map(|record| record.version));
                    }
                    _ => {}
                }
            }
            (records_sent, factory_sent)
        }

        #[tokio::test]
        async fn an_accepting_end_has_raised_and_opened_the_link_once_its_hello_is_said() {
            let (_data, me, store, peers) = node();
            let peer = MachineId::random();
            let (ours, mut theirs) = Conn::pair();
            let accepting = peers.clone();
            let accept = tokio::spawn(async move { accepting.accept(ours).await });
            let hello = hello_holding(peer, PROTOCOL, me, HIGHER);
            theirs.send.send(hello).await.unwrap();
            let said = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
            let linked = peers.linked();
            assert!(said.contains(r#""type":"hello""#), "{said}");
            assert!(linked.contains(&peer), "not linked after the hello");
            assert_eq!(next_versions(&store), (501, 701));
            accept.abort();
        }

        #[tokio::test]
        async fn a_record_written_after_a_lost_store_reaches_a_peer_that_holds_higher_versions() {
            let (_data, me, store, peers) = node();
            let (ours, mut theirs) = Conn::pair();
            let accept = tokio::spawn(async move { peers.accept(ours).await });
            let hello = hello_holding(MachineId::random(), PROTOCOL, me, HIGHER);
            theirs.send.send(hello).await.unwrap();
            opens(&mut theirs).await;

            let written = {
                let mut store = store.lock().unwrap();
                let record = workspace_record(&mut store, me);
                let (factory, _) = store.write_own_factory(me, run_event()).unwrap();
                (record.version(), factory)
            };
            assert_eq!(written, (501, 701));

            assert_eq!(
                sent_of_both_kinds(&mut theirs).await,
                (vec![501], vec![701])
            );
            accept.abort();
        }

        #[tokio::test]
        async fn a_link_this_machine_dialed_raises_its_versions_too() {
            let (_data, me, store, peers) = node();
            let peer = MachineId::random();
            let (ours, mut theirs) = Conn::pair();
            let dial = tokio::spawn(async move { run(&peers.inner, ours, Some(peer), None).await });
            let hello = hello_holding(peer, PROTOCOL, me, HIGHER);
            theirs.send.send(hello).await.unwrap();
            opens(&mut theirs).await;

            assert_eq!(next_versions(&store), (501, 701));
            dial.abort();
        }

        #[tokio::test]
        async fn the_factory_version_is_raised_to_the_higher_of_the_two_numbers_a_hello_gives() {
            let only_held = Held {
                newer_kinds: Some(700),
                ..Held::default()
            };
            assert_eq!(next_versions_after(only_held).await.1, (1, 701));
            for (factory, newer_kinds) in [(700, 650), (650, 700)] {
                let both = Held {
                    factory: Some(factory),
                    newer_kinds: Some(newer_kinds),
                    ..Held::default()
                };
                assert_eq!(next_versions_after(both).await.1, (1, 701));
            }
        }

        #[tokio::test]
        async fn a_hello_from_a_machine_that_is_not_a_peer_raises_nothing() {
            for dialed in [None, Some(MachineId::random())] {
                let (_data, me, store, peers) = node();
                let listed = dialed.unwrap_or_else(MachineId::random);
                list(&store, &[me, listed]);
                let stranger = MachineId::random();
                let (ours, theirs) = Conn::pair();
                let hello = hello_holding(stranger, PROTOCOL, me, HIGHER);
                theirs.send.send(hello).await.unwrap();

                let why = timeout(WAIT, run(&peers.inner, ours, dialed, None))
                    .await
                    .expect("the link stayed open");

                assert!(why.contains(&stranger.to_string()), "{why}");
                assert_eq!(next_versions(&store), (1, 1));
            }
        }

        #[tokio::test]
        async fn a_hello_in_a_protocol_this_build_refuses_raises_nothing() {
            let (_data, me, store, peers) = node();
            let (ours, theirs) = Conn::pair();
            let hello = hello_holding(MachineId::random(), MIN_PROTOCOL - 1, me, HIGHER);
            theirs.send.send(hello).await.unwrap();

            let why = timeout(WAIT, run(&peers.inner, ours, None, None))
                .await
                .expect("the link stayed open");

            assert!(why.contains("it speaks protocol"), "{why}");
            assert_eq!(next_versions(&store), (1, 1));
        }

        #[tokio::test]
        async fn a_version_at_or_above_the_bound_is_warned_of_and_leaves_its_counter() {
            let logged = Logged::everywhere();
            for (held, next, warned) in [
                (
                    Held {
                        records: Some(UNUSABLE),
                        ..HIGHER
                    },
                    (1, 701),
                    vec![UNUSABLE],
                ),
                (
                    Held {
                        factory: Some(UNUSABLE),
                        ..HIGHER
                    },
                    (501, 1),
                    vec![UNUSABLE],
                ),
                (
                    Held {
                        records: Some(u64::MAX),
                        factory: None,
                        newer_kinds: Some(u64::MAX - 1),
                    },
                    (1, 1),
                    vec![u64::MAX, u64::MAX - 1],
                ),
                (
                    Held {
                        records: Some(UNUSABLE - 1),
                        factory: Some(UNUSABLE - 1),
                        newer_kinds: None,
                    },
                    (UNUSABLE, UNUSABLE),
                    vec![],
                ),
            ] {
                let (peer, versions) = next_versions_after(held).await;
                assert_eq!(versions, next);
                let warnings = warnings_naming(&logged, peer);
                let raised = usize::from(next != (1, 1));
                assert_eq!(warnings.len(), warned.len() + raised, "{warnings:?}");
                for number in warned {
                    let naming = |line: &&String| line.contains(&number.to_string());
                    assert_eq!(warnings.iter().filter(naming).count(), 1, "{warnings:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_raise_is_warned_of_once_with_the_peer_and_both_numbers() {
            let logged = Logged::everywhere();
            let (_data, me, store, peers) = node();
            let peer = MachineId::random();
            for _ in 0..2 {
                let (ours, mut theirs) = Conn::pair();
                let accepting = peers.clone();
                let accept = tokio::spawn(async move { accepting.accept(ours).await });
                let hello = hello_holding(peer, PROTOCOL, me, HIGHER);
                theirs.send.send(hello).await.unwrap();
                opens(&mut theirs).await;
                accept.abort();
            }

            let warnings = warnings_naming(&logged, peer);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("500") && warnings[0].contains("700"),
                "{warnings:?}"
            );
            assert_eq!(next_versions(&store), (501, 701));
        }

        #[tokio::test]
        async fn a_raise_names_the_stored_records_it_leaves_below_what_the_peer_holds() {
            let logged = Logged::everywhere();
            let only_records = Held {
                records: Some(500),
                ..Held::default()
            };
            let only_factory = Held {
                factory: Some(700),
                ..Held::default()
            };
            for (held, left) in [
                (HIGHER, "2 records and 1 factory records already"),
                (only_records, "2 records and 0 factory records already"),
                (only_factory, "0 records and 1 factory records already"),
            ] {
                let (_data, me, store, peers) = node();
                {
                    let mut store = store.lock().unwrap();
                    workspace_record(&mut store, me);
                    workspace_record(&mut store, me);
                    store.write_own_factory(me, run_event()).unwrap();
                }
                let peer = MachineId::random();
                let (ours, mut theirs) = Conn::pair();
                let accept = tokio::spawn(async move { peers.accept(ours).await });
                let hello = hello_holding(peer, PROTOCOL, me, held);
                theirs.send.send(hello).await.unwrap();
                opens(&mut theirs).await;
                accept.abort();

                let warnings = warnings_naming(&logged, peer);
                assert_eq!(warnings.len(), 1, "{warnings:?}");
                assert!(warnings[0].contains(left), "{warnings:?}");
                assert!(
                    warnings[0].contains("may already hold some of them"),
                    "{warnings:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_raise_that_leaves_no_stored_record_below_names_none() {
            let logged = Logged::everywhere();
            let (peer, _) = next_versions_after(HIGHER).await;
            let warnings = warnings_naming(&logged, peer);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(!warnings[0].contains("already"), "{warnings:?}");
        }

        #[tokio::test]
        async fn a_raise_beside_an_unusable_number_says_that_number_is_ignored() {
            let logged = Logged::everywhere();
            let held = Held {
                records: Some(UNUSABLE),
                ..HIGHER
            };
            let (peer, _) = next_versions_after(held).await;
            let warnings = warnings_naming(&logged, peer);
            assert_eq!(warnings.len(), 2, "{warnings:?}");
            assert!(
                warnings[1].contains("records up to version (ignored)")
                    && warnings[1].contains("factory records up to 700"),
                "{warnings:?}"
            );
        }

        #[tokio::test]
        async fn a_peer_that_names_an_unusable_version_is_sent_every_record_of_that_kind() {
            for held in [
                Held {
                    records: Some(UNUSABLE),
                    ..Held::default()
                },
                Held {
                    factory: Some(UNUSABLE),
                    ..Held::default()
                },
                Held {
                    newer_kinds: Some(UNUSABLE),
                    ..Held::default()
                },
                Held {
                    records: Some(u64::MAX),
                    factory: Some(u64::MAX),
                    newer_kinds: Some(u64::MAX),
                },
            ] {
                let (_data, me, store, peers) = node();
                {
                    let mut store = store.lock().unwrap();
                    workspace_record(&mut store, me);
                    store.write_own_factory(me, run_event()).unwrap();
                }
                let (ours, mut theirs) = Conn::pair();
                let accept = tokio::spawn(async move { peers.accept(ours).await });
                let hello = hello_holding(MachineId::random(), PROTOCOL, me, held);
                theirs.send.send(hello).await.unwrap();

                assert_eq!(
                    sent_of_both_kinds(&mut theirs).await,
                    (vec![1], vec![1]),
                    "{held:?}"
                );
                accept.abort();
            }
        }

        #[tokio::test]
        async fn a_usable_factory_version_beside_an_unusable_one_still_raises() {
            for (factory, newer_kinds) in [(UNUSABLE, 700), (700, UNUSABLE)] {
                let held = Held {
                    factory: Some(factory),
                    newer_kinds: Some(newer_kinds),
                    ..Held::default()
                };
                assert_eq!(next_versions_after(held).await.1, (1, 701));
            }
        }

        #[tokio::test]
        async fn a_raise_the_store_cannot_make_ends_the_link_with_an_error() {
            let logged = Logged::everywhere();
            let (data, me, _store, peers) = node();
            rusqlite::Connection::open(data.path().join("foundry.db"))
                .unwrap()
                .execute("DROP TABLE own_version", [])
                .unwrap();
            let peer = MachineId::random();
            let (ours, theirs) = Conn::pair();
            let hello = hello_holding(peer, PROTOCOL, me, HIGHER);
            theirs.send.send(hello).await.unwrap();

            let why = timeout(WAIT, run(&peers.inner, ours, None, None))
                .await
                .expect("the link stayed open");

            assert_eq!(why, "this machine cannot raise the versions it writes");
            let warnings = warnings_naming(&logged, peer);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
        }
    }

    mod factory_delivery {
        use std::sync::atomic::{AtomicBool, Ordering};

        use foundry_proto::factory::{
            FactoryBody, FactoryRecord, ManualWorkspace, Power, RunEvent, RunId,
        };
        use foundry_proto::ids::{ProjectId, WorkspaceId};
        use foundry_proto::settings::{Edit, EditId, Outcome, SharedSettings};
        use tokio::sync::mpsc;

        use super::*;
        use crate::factory::status::{self, PassResults};
        use crate::store::{Applied, StoreError};
        use crate::sync::{BUFFER, Coordinates};
        use crate::test_log::Logged;

        const OUTPUT: &str = "what-the-gate-printed";

        struct Node {
            _data: tempfile::TempDir,
            id: MachineId,
            store: Arc<Mutex<Store>>,
            peers: Peers,
        }

        fn pair() -> (Arc<Node>, Arc<Node>) {
            pair_caught_up_in(PROTOCOL)
        }

        fn pair_caught_up_in(done: u16) -> (Arc<Node>, Arc<Node>) {
            let ids = [MachineId::random(), MachineId::random()];
            let [a, b] = ids.map(|id| {
                let data = tempfile::tempdir().unwrap();
                let mut store = Store::open(data.path().join("foundry.db")).unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.machines = ids
                    .iter()
                    .enumerate()
                    .map(|(i, &id)| Machine {
                        id,
                        name: format!("machine-{i}"),
                        address: format!("100.64.0.{}", i + 1),
                        key: Hex::default(),
                    })
                    .collect();
                store.apply_settings(held).unwrap();
                for &other in ids.iter().filter(|&&other| other != id) {
                    store.factory_caught_up(other, done).unwrap();
                }
                let store = Arc::new(Mutex::new(store));
                let peers = Peers::new(id, store.clone(), Arc::new(NoDial));
                Arc::new(Node {
                    _data: data,
                    id,
                    store,
                    peers,
                })
            });
            (a, b)
        }

        fn varied(bytes: usize) -> String {
            let mut state = 7_u32;
            (0..bytes)
                .map(|_| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    char::from(b'a' + u8::try_from((state >> 16) % 26).unwrap())
                })
                .collect()
        }

        fn write_events(node: &Node, outputs: &[String]) -> Vec<u64> {
            let mut store = node.store.lock().unwrap();
            outputs
                .iter()
                .map(|output| {
                    let version = store.own_next_factory_version().unwrap();
                    let record = FactoryRecord {
                        owner: node.id,
                        version,
                        body: FactoryBody::RunEvent(RunEvent {
                            run: RunId::new("original-solutions/foundry", 2303, 1).unwrap(),
                            generation: 1,
                            ts: "2026-12-25T10:40:00.000Z".into(),
                            ms: 1_798_195_200_000,
                            event: "gate_failed".into(),
                            data: serde_json::json!({ "output": output }),
                            cause: None,
                        }),
                    };
                    assert_eq!(
                        store.apply_factory(&record, node.id).unwrap(),
                        Applied::Stored
                    );
                    version
                })
                .collect()
        }

        fn held(node: &Node, owner: MachineId) -> u64 {
            node.store
                .lock()
                .unwrap()
                .factory_versions()
                .unwrap()
                .get(&owner)
                .copied()
                .unwrap_or(0)
        }

        fn factory_versions(text: &str) -> Vec<u64> {
            match serde_json::from_str(text) {
                Ok(PeerMessage::FactoryRecords { records, .. }) => {
                    records.iter().map(|record| record.version).collect()
                }
                _ => Vec::new(),
            }
        }

        fn factory_messages(recv: &mut mpsc::Receiver<String>) -> Vec<Vec<u64>> {
            let mut whole = Assembling::default();
            std::iter::from_fn(|| recv.try_recv().ok())
                .filter_map(|text| whole.take(text).unwrap())
                .filter(|text| {
                    matches!(
                        serde_json::from_str(text),
                        Ok(PeerMessage::FactoryRecords { .. })
                    )
                })
                .map(|text| factory_versions(&text))
                .collect()
        }

        fn is_p1(text: &str) -> bool {
            matches!(
                serde_json::from_str(text),
                Ok(PeerMessage::Records { records, .. }) if !records.is_empty()
            )
        }

        fn is_settings(text: &str) -> bool {
            matches!(serde_json::from_str(text), Ok(PeerMessage::Settings { .. }))
        }

        fn drive<F>(
            a: &Arc<Node>,
            b: &Arc<Node>,
            mut path: impl FnMut(mpsc::Receiver<String>, mpsc::Sender<String>) -> F + Send + 'static,
        ) -> tokio::task::JoinHandle<()>
        where
            F: Future<Output = ()> + Send + 'static,
        {
            let (a, b) = (a.clone(), b.clone());
            tokio::spawn(async move {
                loop {
                    let (a_send, carried) = mpsc::channel(BUFFER);
                    let (to_b, b_recv) = mpsc::channel(BUFFER);
                    let (b_send, a_recv) = mpsc::channel(BUFFER);
                    let across = tokio::spawn(path(carried, to_b));
                    let accepting = b.peers.clone();
                    let accept = tokio::spawn(async move {
                        accepting
                            .accept(Conn {
                                send: b_send,
                                recv: b_recv,
                            })
                            .await;
                    });
                    run(
                        &a.peers.inner,
                        Conn {
                            send: a_send,
                            recv: a_recv,
                        },
                        Some(b.id),
                        None,
                    )
                    .await;
                    across.abort();
                    accept.abort();
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            })
        }

        fn writing_p1(node: &Arc<Node>) -> tokio::task::JoinHandle<()> {
            let node = node.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(TICK);
                loop {
                    every.tick().await;
                    workspace_record(&mut node.store.lock().unwrap(), node.id);
                }
            })
        }

        async fn delivered(a: &Node, b: &Node, newest: u64, within: Duration) -> bool {
            let deadline = Instant::now() + within;
            while held(b, a.id) < newest {
                if Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            true
        }

        async fn never_emptying(
            mut from: mpsc::Receiver<String>,
            to: mpsc::Sender<String>,
            carried: Arc<Mutex<Vec<u64>>>,
        ) {
            let mut whole = Assembling::default();
            let mut taken = 0;
            loop {
                if taken == 0 || from.len() >= 2 {
                    let Some(text) = from.recv().await else {
                        return;
                    };
                    taken += 1;
                    if let Some(message) = whole.take(text.clone()).unwrap() {
                        carried.lock().unwrap().extend(factory_versions(&message));
                    }
                    if to.send(text).await.is_err() {
                        return;
                    }
                } else {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn records_arrive_in_order_and_none_missing_on_a_link_whose_queue_never_empties() {
            let (a, b) = pair();
            let versions = write_events(&a, &vec![varied(16_000); 40]);
            let newest = *versions.last().unwrap();
            let carried = Arc::new(Mutex::new(Vec::new()));
            let seen = carried.clone();
            let links = drive(&a, &b, move |from, to| {
                never_emptying(from, to, seen.clone())
            });
            let p1 = writing_p1(&a);

            let arrived = delivered(&a, &b, newest, Duration::from_secs(60)).await;

            p1.abort();
            links.abort();
            assert!(
                arrived,
                "with something always queued, the peer holds version {} of {newest}",
                held(&b, a.id)
            );
            assert_eq!(*carried.lock().unwrap(), versions);
        }

        #[derive(Debug, Default)]
        struct Queued {
            factory: usize,
            p1_after: Vec<usize>,
            settings_after: Vec<usize>,
        }

        async fn queues_on_a_slow_path(a: &Arc<Node>, b: &Arc<Node>, newest: u64) -> Vec<Queued> {
            let queues = Arc::new(Mutex::new(Vec::new()));
            let seen = queues.clone();
            let links = drive(a, b, move |mut from, to| {
                let seen = seen.clone();
                async move {
                    let mut whole = Assembling::default();
                    let mut unfinished = false;
                    loop {
                        let mut waiting = Vec::new();
                        while let Ok(text) = from.try_recv() {
                            waiting.push(text);
                        }
                        let mut queued = Queued::default();
                        for text in &waiting {
                            let Some(message) = whole.take(text.clone()).unwrap() else {
                                unfinished = true;
                                continue;
                            };
                            unfinished = false;
                            if !factory_versions(&message).is_empty() {
                                queued.factory += 1;
                            } else if queued.factory > 0 && is_p1(&message) {
                                queued.p1_after.push(message.len());
                            } else if queued.factory > 0 && is_settings(&message) {
                                queued.settings_after.push(message.len());
                            }
                        }
                        queued.factory += usize::from(unfinished);
                        seen.lock().unwrap().push(queued);
                        for text in waiting {
                            if to.send(text).await.is_err() {
                                return;
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(3_500)).await;
                    }
                }
            });

            let arrived = delivered(a, b, newest, Duration::from_secs(120)).await;

            links.abort();
            assert!(arrived, "the peer holds {} of {newest}", held(b, a.id));
            let queues = std::mem::take(&mut *queues.lock().unwrap());
            assert!(
                queues.iter().all(|queued| queued.factory <= 1),
                "a queue held more than one factory message: {queues:?}"
            );
            queues
        }

        #[tokio::test(start_paused = true)]
        async fn the_queue_never_holds_more_than_one_factory_message_counting_its_pieces_as_one() {
            let (a, b) = pair();
            let versions = write_events(&a, &vec![varied(8_000); 100]);
            let p1 = writing_p1(&a);

            let queues = queues_on_a_slow_path(&a, &b, *versions.last().unwrap()).await;

            p1.abort();
            assert!(
                queues.iter().any(|queued| queued.p1_after.len() > 1),
                "no P1 record was ever queued behind a factory message: {queues:?}"
            );
        }

        struct TakesNothing;

        impl Coordinates for TakesNothing {
            fn take_settings(
                &self,
                _: MachineId,
                _: u16,
                _: SharedSettings,
            ) -> BoxFuture<'_, Result<(), StoreError>> {
                Box::pin(async { Ok(()) })
            }

            fn take_edit(self: Arc<Self>, _: MachineId, _: Option<EditId>, _: Edit) {}

            fn take_answer(&self, _: EditId, _: Outcome) {}
        }

        fn change_settings(node: &Node) {
            let mut store = node.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            for machine in &mut settings.machines {
                machine.name = "a machine with a long name ".repeat(200);
            }
            store.apply_settings(settings).unwrap();
        }

        #[tokio::test(start_paused = true)]
        async fn large_p1_batches_and_settings_changes_let_no_second_factory_message_in_early() {
            let (a, b) = pair();
            let coordinator: Arc<dyn Coordinates> = Arc::new(TakesNothing);
            a.peers.coordinate(coordinator.clone());
            let versions = write_events(&a, &vec![varied(8_000); 100]);
            let node = a.clone();
            let writing = tokio::spawn(async move {
                let mut every = tokio::time::interval(TICK);
                loop {
                    every.tick().await;
                    for _ in 0..30 {
                        workspace_record(&mut node.store.lock().unwrap(), node.id);
                    }
                    change_settings(&node);
                }
            });

            let queues = queues_on_a_slow_path(&a, &b, *versions.last().unwrap()).await;

            writing.abort();
            let large = |sizes: &[usize]| sizes.iter().any(|&size| size > 4_096);
            assert!(
                queues.iter().any(|queued| large(&queued.p1_after)),
                "no large P1 message was queued behind a factory message: {queues:?}"
            );
            assert!(
                queues.iter().any(|queued| large(&queued.settings_after)),
                "no large settings message was queued behind a factory message: {queues:?}"
            );
        }

        async fn held_up(
            mut from: mpsc::Receiver<String>,
            to: mpsc::Sender<String>,
            stalled: Arc<AtomicBool>,
            takes_all: bool,
        ) {
            let mut taken = 0;
            let mut lost = false;
            while let Some(text) = from.recv().await {
                taken += 1;
                while taken > 1 && !takes_all && stalled.load(Ordering::SeqCst) {
                    if to.is_closed() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                lost |= taken > 1 && stalled.load(Ordering::SeqCst);
                if lost {
                    if to.is_closed() {
                        return;
                    }
                    continue;
                }
                if to.send(text).await.is_err() {
                    return;
                }
            }
        }

        async fn warned_while_left_behind(takes_all: bool) {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let output = format!("{OUTPUT}{}", "x".repeat(20_000));
            let newest = *write_events(&a, &vec![output; 20]).last().unwrap();
            let stalled = Arc::new(AtomicBool::new(true));
            let start = Instant::now();
            let path = stalled.clone();
            let links = drive(&a, &b, move |from, to| {
                held_up(from, to, path.clone(), takes_all)
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });
            let peer = b.id.to_string();
            let left_behind = || {
                logged
                    .warnings()
                    .into_iter()
                    .filter(|line| line.contains("undelivered") && line.contains(&peer))
                    .collect::<Vec<_>>()
            };

            tokio::time::sleep_until(start + Duration::from_secs(55)).await;
            assert_eq!(left_behind(), Vec::<String>::new());

            tokio::time::sleep_until(start + Duration::from_secs(90)).await;
            let first = left_behind();
            assert_eq!(first.len(), 1, "after 90 s of waiting: {first:?}");
            let line = &first[0];
            assert!(
                line.contains(&format!("this machine's newest is {newest}")),
                "{line}"
            );
            let sent: u64 = line
                .split("the last version sent to it is ")
                .nth(1)
                .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|digits| digits.parse().ok())
                .unwrap_or_else(|| panic!("no last version sent: {line}"));
            assert!((1..=newest).contains(&sent), "{line}");
            assert_eq!(sent == newest, takes_all, "{line}");

            tokio::time::sleep_until(start + Duration::from_secs(145)).await;
            assert_eq!(left_behind().len(), 2, "{:?}", left_behind());

            stalled.store(false, Ordering::SeqCst);
            assert!(delivered(&a, &b, newest, Duration::from_secs(30)).await);
            let by_then = left_behind().len();
            assert!(by_then <= 3, "{:?}", left_behind());
            tokio::time::sleep(Duration::from_secs(200)).await;
            assert_eq!(left_behind().len(), by_then, "warned after it caught up");
            assert!(!logged.text().contains(OUTPUT), "{}", logged.text());
            links.abort();
            watch.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_stop_taking_records_is_named_once_a_minute_until_it_catches_up()
        {
            warned_while_left_behind(false).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_take_records_that_never_arrive_is_named_until_it_catches_up() {
            warned_while_left_behind(true).await;
        }

        fn write_host_workspace(node: &Node, name: &str) -> u64 {
            let mut store = node.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            let record = FactoryRecord {
                owner: node.id,
                version,
                body: FactoryBody::ManualWorkspace(ManualWorkspace {
                    workspace: WorkspaceId::random(),
                    owner: node.id,
                    vims_id: None,
                    name: name.into(),
                    project: ProjectId::random(),
                    branch: "main".into(),
                    source: "tpl_foundry@sha256:aa".into(),
                    vcpu: None,
                    power: Power::Unknown,
                    created: None,
                    setup_failed: false,
                    removal_asked: false,
                    removed: false,
                }),
            };
            assert_eq!(
                store.apply_factory(&record, node.id).unwrap(),
                Applied::Stored
            );
            version
        }

        fn write_status(node: &Node, project: ProjectId) -> u64 {
            let mut store = node.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            let record = FactoryRecord {
                owner: node.id,
                version,
                body: FactoryBody::Status(status::build(PassResults::new(project))),
            };
            assert_eq!(
                store.apply_factory(&record, node.id).unwrap(),
                Applied::Stored
            );
            version
        }

        async fn named_while_one_record_is_replaced(takes_all: bool) {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let project = ProjectId::random();
            let writing = a.clone();
            let writer = tokio::spawn(async move {
                let mut every = tokio::time::interval(Duration::from_secs(30));
                loop {
                    every.tick().await;
                    write_status(&writing, project);
                }
            });
            let stalled = Arc::new(AtomicBool::new(true));
            let start = Instant::now();
            let path = stalled.clone();
            let links = drive(&a, &b, move |from, to| {
                held_up(from, to, path.clone(), takes_all)
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });
            let peer = b.id.to_string();
            let left_behind = || {
                logged
                    .warnings()
                    .into_iter()
                    .filter(|line| line.contains("undelivered") && line.contains(&peer))
                    .collect::<Vec<_>>()
            };

            for (second, warnings) in [(55, 0), (90, 1), (145, 2)] {
                tokio::time::sleep_until(start + Duration::from_secs(second)).await;
                let named = left_behind();
                assert_eq!(named.len(), warnings, "after {second} s: {named:?}");
            }

            stalled.store(false, Ordering::SeqCst);
            writer.abort();
            let newest = write_status(&a, project);
            assert!(delivered(&a, &b, newest, Duration::from_secs(30)).await);
            let by_then = left_behind().len();
            tokio::time::sleep(Duration::from_secs(200)).await;
            assert_eq!(left_behind().len(), by_then, "warned after it caught up");
            links.abort();
            watch.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_stop_taking_a_record_rewritten_every_30_s_is_named() {
            named_while_one_record_is_replaced(false).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_lose_a_record_rewritten_every_30_s_is_named() {
            named_while_one_record_is_replaced(true).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_record_its_link_does_not_carry_lends_no_age_to_one_lost_with_the_link() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let mut known = factory::Carried::default();
            let inner = &a.peers.inner;
            let open = Open {
                peer: b.id,
                speak: MIN_PROTOCOL,
                sent: 0,
                factory_sent: 0,
                newer_kinds: None,
            };
            let left_behind = || {
                logged
                    .warnings()
                    .iter()
                    .filter(|line| line.contains("undelivered"))
                    .count()
            };
            let mut newest = write_host_workspace(&a, "relay");
            let (send, mut recv) = mpsc::channel(BUFFER);
            let link = inner.opened(b.id, open.speak, send.clone());
            delivery::opened(inner, b.id, link.number, open.speak, 0, None);
            let mut cursors = Cursors {
                sent: 0,
                factory: Feed::new(open.factory_sent, open.newer_kinds, open.speak),
                settings_sent: None,
                warned: None,
                behind: usize::MAX,
            };
            let mut carried = Vec::new();
            for second in 0..200 {
                if second == 197 {
                    newest = write_events(&a, &["ok".to_owned()])[0];
                }
                inner.heard_from(b.id);
                factory::watch(inner, newest, &mut known).await.unwrap();
                round(inner, &send, &open, &link, &mut cursors).await;
                while let Ok(text) = recv.try_recv() {
                    carried.extend(factory_versions(&text));
                }
                tokio::time::advance(TICK).await;
            }
            assert_eq!(carried, [newest], "the versions the link carried");
            drop(link);

            let next = inner.opened(b.id, open.speak, send);
            delivery::opened(inner, b.id, next.number, open.speak, 0, None);

            assert_eq!(left_behind(), 0, "{:?}", logged.warnings());
            for (seconds, warnings) in [(55, 0), (5, 1)] {
                for _ in 0..seconds {
                    inner.heard_from(b.id);
                    factory::watch(inner, newest, &mut known).await.unwrap();
                    tokio::time::advance(TICK).await;
                }
                assert_eq!(left_behind(), warnings, "{:?}", logged.warnings());
            }
        }

        #[tokio::test(start_paused = true)]
        async fn each_peer_is_late_only_for_the_records_its_own_protocol_carries() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let mut known = factory::Carried::default();
            let inner = &a.peers.inner;
            let (older, current) = (b.id, MachineId::random());
            let held = write_events(&a, &["held".to_owned()])[0];
            let (send, _recv) = mpsc::channel(BUFFER);
            let mut links = Vec::new();
            for (peer, speak) in [(older, MIN_PROTOCOL), (current, PROTOCOL)] {
                let link = inner.opened(peer, speak, send.clone());
                delivery::opened(inner, peer, link.number, speak, held, None);
                links.push(link);
            }
            let named = |peer: MachineId| {
                logged
                    .warnings()
                    .iter()
                    .filter(|line| line.contains("undelivered") && line.contains(&peer.to_string()))
                    .count()
            };
            let mut watched = async |newest: u64, seconds: usize| {
                for _ in 0..seconds {
                    inner.heard_from(older);
                    inner.heard_from(current);
                    factory::watch(inner, newest, &mut known).await.unwrap();
                    tokio::time::advance(TICK).await;
                }
                (named(older), named(current))
            };

            let workspace = write_host_workspace(&a, "relay");
            assert_eq!(watched(workspace, 60).await, (0, 0), "under a minute");
            assert_eq!(
                watched(workspace, 1).await,
                (0, 1),
                "a minute of a workspace"
            );

            let event = write_events(&a, &["carried".to_owned()])[0];
            assert_eq!(
                watched(event, 60).await,
                (0, 2),
                "under a minute of an event"
            );
            assert_eq!(watched(event, 1).await, (1, 2), "a minute of an event");
        }

        #[tokio::test(start_paused = true)]
        async fn a_later_message_leaves_the_waits_of_the_one_before_it_as_they_were() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let mut known = factory::Carried::default();
            let inner = &a.peers.inner;
            let open = Open {
                peer: b.id,
                speak: PROTOCOL,
                sent: 0,
                factory_sent: 0,
                newer_kinds: None,
            };
            let (send, mut recv) = mpsc::channel(BUFFER);
            let link = inner.opened(b.id, open.speak, send.clone());
            delivery::opened(inner, b.id, link.number, open.speak, 0, None);
            let mut cursors = Cursors {
                sent: 0,
                factory: Feed::new(open.factory_sent, open.newer_kinds, open.speak),
                settings_sent: None,
                warned: None,
                behind: usize::MAX,
            };
            let mut newest = 0;
            let mut carried = Vec::new();
            for second in 0..32 {
                if [0, 30, 31].contains(&second) {
                    newest = write_events(&a, &["ok".to_owned()])[0];
                }
                inner.heard_from(b.id);
                factory::watch(inner, newest, &mut known).await.unwrap();
                if second >= 30 {
                    round(inner, &send, &open, &link, &mut cursors).await;
                }
                while let Ok(text) = recv.try_recv() {
                    carried.extend(Some(factory_versions(&text)).filter(|sent| !sent.is_empty()));
                }
                tokio::time::advance(TICK).await;
            }
            assert_eq!(carried, [vec![newest - 2, newest - 1], vec![newest]]);
            drop(link);

            let next = inner.opened(b.id, open.speak, send);
            delivery::opened(inner, b.id, next.number, open.speak, 0, None);
            let mut second = 32;
            while second < 120 && !logged.text().contains("undelivered") {
                inner.heard_from(b.id);
                factory::watch(inner, newest, &mut known).await.unwrap();
                tokio::time::advance(TICK).await;
                second += 1;
            }
            assert_eq!(second, 61, "{:?}", logged.warnings());
        }

        #[tokio::test(start_paused = true)]
        async fn a_catch_up_of_newer_kinds_waits_for_its_last_message_to_leave_the_queue() {
            let (a, b) = pair();
            let inner = &a.peers.inner;
            let versions: Vec<u64> = (0..=BATCH)
                .map(|n| write_host_workspace(&a, &format!("relay-{n}")))
                .collect();
            let open = Open {
                peer: b.id,
                speak: PROTOCOL,
                sent: 0,
                factory_sent: 0,
                newer_kinds: Some(NewerKinds {
                    done: MIN_PROTOCOL,
                    held: versions[BATCH],
                }),
            };
            let (send, mut recv) = mpsc::channel(BUFFER);
            let link = inner.opened(b.id, open.speak, send.clone());
            let mut cursors = Cursors {
                sent: 0,
                factory: Feed::new(open.factory_sent, open.newer_kinds, open.speak),
                settings_sent: None,
                warned: None,
                behind: usize::MAX,
            };
            let mut waiting = Vec::new();
            for _ in 0..4 {
                for _ in 0..3 {
                    round(inner, &send, &open, &link, &mut cursors).await;
                }
                waiting.push(
                    factory_messages(&mut recv)
                        .iter()
                        .map(Vec::len)
                        .collect::<Vec<_>>(),
                );
            }
            assert_eq!(waiting, [vec![BATCH], vec![1], vec![0], vec![]]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_new_record_waits_for_the_end_of_a_catch_up_to_leave_the_queue() {
            let (a, b) = pair();
            let inner = &a.peers.inner;
            let open = Open {
                peer: b.id,
                speak: PROTOCOL,
                sent: 0,
                factory_sent: 0,
                newer_kinds: Some(NewerKinds {
                    done: MIN_PROTOCOL,
                    held: 0,
                }),
            };
            let (send, mut recv) = mpsc::channel(BUFFER);
            let link = inner.opened(b.id, open.speak, send.clone());
            let mut cursors = Cursors {
                sent: 0,
                factory: Feed::new(open.factory_sent, open.newer_kinds, open.speak),
                settings_sent: None,
                warned: None,
                behind: usize::MAX,
            };
            for _ in 0..3 {
                round(inner, &send, &open, &link, &mut cursors).await;
            }
            assert!(!cursors.factory.resends(), "the catch-up has not ended");
            let new = write_events(&a, &["ok".to_owned()]);
            let mut queued = Vec::new();
            for _ in 0..2 {
                for _ in 0..3 {
                    round(inner, &send, &open, &link, &mut cursors).await;
                }
                queued.push(factory_messages(&mut recv));
            }
            assert_eq!(queued, [vec![vec![]], vec![new]]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_that_asks_only_for_newer_kinds_is_not_named_for_the_records_it_holds() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let mut known = factory::Carried::default();
            let newest = *write_events(&a, &vec!["ok".to_owned(); 3]).last().unwrap();
            let hello = serde_json::to_string(&PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: b.id,
                versions: std::collections::BTreeMap::new(),
                factory_versions: std::collections::BTreeMap::new(),
                newer_kinds: Some(NewerKinds {
                    done: MIN_PROTOCOL,
                    held: newest,
                }),
            })
            .unwrap();
            let heartbeat = serde_json::to_string(&PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            })
            .unwrap();
            for _ in 0..2 {
                let (a_send, mut carried) = mpsc::channel(BUFFER);
                let (b_send, a_recv) = mpsc::channel(BUFFER);
                b_send.send(hello.clone()).await.unwrap();
                let node = a.clone();
                let link = tokio::spawn(async move {
                    let conn = Conn {
                        send: a_send,
                        recv: a_recv,
                    };
                    run(&node.peers.inner, conn, None, None).await
                });
                for _ in 0..70 {
                    b_send.send(heartbeat.clone()).await.unwrap();
                    tokio::time::sleep(TICK).await;
                    while carried.try_recv().is_ok() {}
                    factory::watch(&a.peers.inner, newest, &mut known)
                        .await
                        .unwrap();
                }
                drop(b_send);
                link.await.unwrap();
            }
            let named: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| line.contains("undelivered"))
                .collect();
            assert_eq!(named, Vec::<String>::new());
        }

        async fn named_while_a_catch_up_is_held_up(takes_all: bool, missing: bool) {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair_caught_up_in(MIN_PROTOCOL);
            let missed = missing.then(|| write_host_workspace(&a, "relay"));
            let newest = write_events(&a, &[OUTPUT.to_owned()])[0];
            let holds = |node: &Node, version: u64| {
                node.store
                    .lock()
                    .unwrap()
                    .factory_since(a.id, 0, BATCH)
                    .unwrap()
                    .into_iter()
                    .find(|record| record.version == version)
            };
            {
                let last = holds(&a, newest).unwrap();
                let taken = b.store.lock().unwrap().apply_factory(&last, a.id).unwrap();
                assert_eq!(taken, Applied::Stored);
            }
            let stalled = Arc::new(AtomicBool::new(true));
            let start = Instant::now();
            let path = stalled.clone();
            let links = drive(&a, &b, move |from, to| {
                held_up(from, to, path.clone(), takes_all)
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });
            let peer = b.id.to_string();
            let left_behind = || {
                logged
                    .warnings()
                    .into_iter()
                    .filter(|line| line.contains("undelivered") && line.contains(&peer))
                    .collect::<Vec<_>>()
            };

            for (second, warnings) in [(55, 0), (90, 1), (145, 2)] {
                tokio::time::sleep_until(start + Duration::from_secs(second)).await;
                let expected = if missing { warnings } else { 0 };
                assert_eq!(left_behind().len(), expected, "{:?}", left_behind());
            }
            for line in left_behind() {
                assert!(
                    line.contains(&format!(
                        "the last version sent to it is {newest}, and this machine's newest is \
                         {newest}"
                    )),
                    "{line}"
                );
                assert!(line.contains("kinds new to it"), "{line}");
            }

            stalled.store(false, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(30)).await;
            assert!(missed.is_none_or(|missed| holds(&b, missed).is_some()));
            let by_then = left_behind().len();
            assert!(by_then <= 3, "{:?}", left_behind());
            tokio::time::sleep(Duration::from_secs(200)).await;
            assert_eq!(left_behind().len(), by_then, "warned after it caught up");
            assert!(!logged.text().contains(OUTPUT), "{}", logged.text());
            links.abort();
            watch.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_stop_taking_a_catch_up_of_newer_kinds_is_named_until_it_ends() {
            named_while_a_catch_up_is_held_up(false, true).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_lose_a_catch_up_of_newer_kinds_is_named_until_it_ends() {
            named_while_a_catch_up_is_held_up(true, true).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_held_up_catch_up_with_no_record_of_a_newer_kind_names_no_peer() {
            named_while_a_catch_up_is_held_up(false, false).await;
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_that_keeps_up_with_steady_writing_is_never_named() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let links = drive(&a, &b, |mut from, to| async move {
                while let Some(text) = from.recv().await {
                    if to.send(text).await.is_err() {
                        return;
                    }
                }
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });

            let mut newest = 0;
            for _ in 0..200 {
                newest = write_events(&a, &["ok".to_owned()])[0];
                tokio::time::sleep(TICK).await;
            }

            assert!(delivered(&a, &b, newest, Duration::from_secs(5)).await);
            links.abort();
            watch.abort();
            assert!(
                !logged.text().contains("undelivered"),
                "{:?}",
                logged.warnings()
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_whose_links_close_after_they_delivered_everything_is_never_named() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let newest = write_events(&a, &["ok".to_owned()])[0];
            let links = drive(&a, &b, |mut from, to| async move {
                let closes = Instant::now() + Duration::from_secs(75);
                while let Ok(Some(text)) = timeout_at(closes, from.recv()).await {
                    if to.send(text).await.is_err() {
                        return;
                    }
                }
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });

            tokio::time::sleep(Duration::from_secs(200)).await;

            links.abort();
            watch.abort();
            assert_eq!(held(&b, a.id), newest);
            assert!(
                !logged.text().contains("undelivered"),
                "{:?}",
                logged.warnings()
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_peer_that_went_offline_with_records_waiting_is_not_named() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let (a, b) = pair();
            let first = write_events(&a, &["ok".to_owned()])[0];
            let links = drive(&a, &b, |mut from, to| async move {
                while let Some(text) = from.recv().await {
                    if to.send(text).await.is_err() {
                        return;
                    }
                }
            });
            let running = a.peers.clone();
            let watch = tokio::spawn(async move { running.run().await });
            assert!(delivered(&a, &b, first, Duration::from_secs(10)).await);

            links.abort();
            let newest = write_events(&a, &["ok".to_owned()])[0];
            tokio::time::sleep(Duration::from_secs(200)).await;

            watch.abort();
            assert_eq!(held(&b, a.id), first, "the peer took {newest} offline");
            assert!(
                !logged.text().contains("undelivered"),
                "{:?}",
                logged.warnings()
            );
        }
    }

    mod protocol_floor {
        use foundry_proto::messages::MIN_PROTOCOL;

        use super::*;

        struct OneConn(Mutex<Option<Conn>>);

        impl Dialer for OneConn {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
                match self.0.lock().unwrap().take() {
                    Some(conn) => Box::pin(async move { Ok(conn) }),
                    None => Box::pin(std::future::pending()),
                }
            }
        }

        fn refusal(protocol: u16) -> String {
            format!(
                "it speaks protocol {protocol}, below {MIN_PROTOCOL}, the oldest this build links with: update that machine to this build"
            )
        }

        #[tokio::test]
        async fn a_peer_below_the_floor_that_this_machine_dials_is_refused_after_its_hello_and_the_dial_notes_why()
         {
            let (_data, me, store, _) = node();
            let (ours, mut theirs) = Conn::pair();
            let peers = Peers::new(me, store, Arc::new(OneConn(Mutex::new(Some(ours)))));
            let old = Machine {
                id: MachineId::random(),
                name: "old".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            };
            let old_id = old.id;
            let dialing = tokio::spawn(peers.clone().dial_forever(old));

            let ours_hello = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
            assert!(
                matches!(
                    serde_json::from_str(&ours_hello),
                    Ok(PeerMessage::Hello {
                        protocol: PROTOCOL,
                        ..
                    })
                ),
                "the dialing end's hello: {ours_hello}"
            );
            theirs
                .send
                .send(hello_as(old_id, MIN_PROTOCOL - 1))
                .await
                .unwrap();
            let after = timeout(WAIT, theirs.recv.recv()).await.unwrap();
            assert_eq!(after, None, "the link sent more after the peer's hello");
            until("the dial noted no trouble", || {
                peers.trouble(old_id).is_some()
            })
            .await;
            assert_eq!(
                peers.trouble(old_id).unwrap().why,
                refusal(MIN_PROTOCOL - 1)
            );
            assert!(
                !peers.online().contains(&old_id),
                "the old peer shows online"
            );
            dialing.abort();
        }

        #[tokio::test]
        async fn a_peer_below_the_floor_that_dials_this_machine_is_sent_nothing_and_its_link_ends()
        {
            let (_data, _me, _store, peers) = node();
            let old_id = MachineId::random();
            let (ours, mut theirs) = Conn::pair();
            let accepting = peers.clone();
            let accept = tokio::spawn(async move { accepting.accept(ours).await });
            theirs
                .send
                .send(hello_as(old_id, MIN_PROTOCOL - 1))
                .await
                .unwrap();
            let sent = timeout(WAIT, theirs.recv.recv()).await.unwrap();
            assert_eq!(sent, None, "the accepting end sent something");
            timeout(WAIT, accept).await.unwrap().unwrap();
            assert_eq!(peers.trouble(old_id), None);
            assert!(
                !peers.online().contains(&old_id),
                "the old peer shows online"
            );
        }

        #[tokio::test]
        async fn a_peer_at_the_floor_is_answered_in_the_floor_protocol() {
            let (_data, _me, _store, peers) = node();
            let peer = MachineId::random();
            let (ours, mut theirs) = Conn::pair();
            let accepting = peers.clone();
            let accept = tokio::spawn(async move { accepting.accept(ours).await });
            theirs
                .send
                .send(hello_as(peer, MIN_PROTOCOL))
                .await
                .unwrap();
            let reply = timeout(WAIT, theirs.recv.recv()).await.unwrap().unwrap();
            assert!(
                matches!(
                    serde_json::from_str(&reply),
                    Ok(PeerMessage::Hello {
                        protocol: MIN_PROTOCOL,
                        ..
                    })
                ),
                "the reply to a hello at the floor: {reply}"
            );
            accept.abort();
        }
    }

    mod arrived_as_sent {
        use foundry_proto::factory::{
            AccountRecord, AccountStatus, FactoryBody, FactoryRecord, IdentityKey, Plan, Provider,
        };
        use foundry_proto::ids::{AccountId, ProjectId, WorkspaceId};
        use foundry_proto::record::{Record, Workspace};
        use serde_json::{Value, json};

        use super::*;

        fn account(owner: MachineId) -> Value {
            let mut record = serde_json::to_value(FactoryRecord {
                owner,
                version: 1,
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
            })
            .unwrap();
            record["body"]["status"] = json!("disabled");
            record
        }

        fn frame(records: Vec<Value>) -> String {
            json!({"type": "factory_records", "protocol": PROTOCOL, "records": records}).to_string()
        }

        fn stored(link: &Dialed, table: &str) -> Vec<String> {
            let conn = rusqlite::Connection::open(link._data.path().join("foundry.db")).unwrap();
            let mut rows = conn
                .prepare(&format!("SELECT record FROM {table}"))
                .unwrap();
            rows.query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        }

        #[tokio::test]
        async fn a_factory_message_a_peer_sends_is_stored_as_its_records_arrived() {
            let peer = MachineId::random();
            let mut link = Dialed::new(|me| vec![me], peer).await;
            assert!(link.accepted().await, "the link was refused");
            let record = account(peer);

            link.theirs
                .send
                .send(frame(vec![record.clone()]))
                .await
                .unwrap();

            until("the account was not stored", || {
                !stored(&link, "factory_records").is_empty()
            })
            .await;
            let raw = stored(&link, "factory_records");
            assert_eq!(raw.len(), 1);
            assert_eq!(serde_json::from_str::<Value>(&raw[0]).unwrap(), record);
            assert!(raw[0].contains(r#""status":"disabled""#), "{}", raw[0]);
        }

        #[tokio::test]
        async fn a_factory_message_this_build_cannot_read_stops_only_the_factory_records() {
            let peer = MachineId::random();
            let mut link = Dialed::new(|me| vec![me], peer).await;
            assert!(link.accepted().await, "the link was refused");
            let later = json!({"owner": peer, "version": 1, "kind": "later_kind", "body": {}});
            let workspace = PeerMessage::Records {
                protocol: PROTOCOL,
                records: vec![AnyRecord::Workspace(Record {
                    owner: peer,
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId::random(),
                        project: ProjectId(uuid::Uuid::from_u128(1)),
                        name: "fix login".into(),
                        branch: "fix-login".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })],
            };

            for text in [
                frame(vec![later]),
                frame(vec![account(peer)]),
                serde_json::to_string(&workspace).unwrap(),
            ] {
                link.theirs.send.send(text).await.unwrap();
            }

            until(
                "the records after the factory message were not taken",
                || !stored(&link, "records").is_empty(),
            )
            .await;
            assert!(
                stored(&link, "factory_records").is_empty(),
                "a factory record was taken after one that could not be read"
            );
            assert!(
                link.next().await.is_some(),
                "the link closed instead of sending"
            );
            assert!(!link.accepting.is_finished());
        }
    }
}

#[cfg(test)]
mod perf_drain {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::super::TICK;
    use super::{DRAIN_POLL, drained};

    #[tokio::test(start_paused = true)]
    async fn drained_wakes_immediately_when_receiver_pops_without_waiting_a_poll_interval() {
        let (send, mut recv) = tokio::sync::mpsc::channel::<String>(4);
        send.send("batch".to_owned()).await.unwrap();
        let popper = tokio::spawn(async move {
            let _ = recv.recv().await;
            recv
        });
        let start = Instant::now();
        assert!(drained(&send, 0).await);
        let elapsed = start.elapsed();
        let _recv = popper.await.unwrap();
        assert!(
            elapsed < Duration::from_micros(200),
            "drained took {elapsed:?}, so it slept instead of yielding"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drained_wakes_on_its_backoff_steps_before_a_whole_poll_interval() {
        let (send, mut recv) = tokio::sync::mpsc::channel::<String>(4);
        send.send("batch".to_owned()).await.unwrap();
        let popper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(3)).await;
            let _ = recv.recv().await;
            recv
        });
        let start = Instant::now();
        assert!(drained(&send, 0).await);
        let elapsed = start.elapsed();
        let _recv = popper.await.unwrap();
        assert!(
            elapsed >= Duration::from_millis(3) && elapsed < DRAIN_POLL,
            "drained saw the pop at 3 ms only after {elapsed:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drained_gives_up_once_a_tick_has_passed_with_the_queue_still_full() {
        let (send, _recv) = tokio::sync::mpsc::channel::<String>(4);
        send.send("batch".to_owned()).await.unwrap();
        let start = Instant::now();
        assert!(!drained(&send, 0).await);
        let elapsed = start.elapsed();
        assert!(
            elapsed >= TICK && elapsed < TICK + DRAIN_POLL,
            "drained gave up after {elapsed:?}"
        );
    }
}
