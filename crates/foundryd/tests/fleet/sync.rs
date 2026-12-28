//! Fleet tests of sync: every record reaches every peer, a returning machine catches up, and a
//! silent machine reads as offline with its sessions unreachable.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryBody, FactoryRecord, HostRun, HostRunBody, RunEvent, RunId, VimsRun, VimsWorkspace,
    WorkspaceRole,
};
use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, WorkspaceId};
use foundry_proto::messages::{HOSTS_SINCE, PROTOCOL, PeerMessage};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::Machine;
use foundry_proto::state::{SessionState, TerminalState};
use foundryd::sync::factory::FACTORY_BATCH_BYTES;
use foundryd::sync::ws::{WsDialer, router};
use foundryd::sync::{BATCH, Check, Conn, Dialer, OFFLINE_AFTER, Peers, RETRY_REFUSED};
use futures::future::BoxFuture;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::time::{Instant, timeout};

use crate::*;

/// Opens a link to `peers` that the test speaks on as another machine.
fn raw_link(peers: &Peers) -> Conn {
    let (mine, theirs) = Conn::pair();
    let peers = peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    mine
}

async fn send(conn: &Conn, message: &PeerMessage) {
    let text = serde_json::to_string(message).unwrap();
    conn.send.send(text).await.expect("the link is open");
}

/// The next message on `conn`, or `None` when the link closed.
async fn next(conn: &mut Conn) -> Option<serde_json::Value> {
    let text = timeout(OFFLINE_AFTER * 2, next_whole(conn))
        .await
        .expect("a message or a close within the offline limit")?;
    Some(serde_json::from_str(&text).unwrap())
}

#[derive(Default)]
pub(crate) struct Whole(Vec<u8>);

impl Whole {
    pub(crate) fn take(&mut self, text: String) -> Option<String> {
        let Ok(PeerMessage::Piece { bytes, last, .. }) = serde_json::from_str(&text) else {
            return Some(text);
        };
        self.0.extend(bytes.bytes());
        last.then(|| {
            let inflated = miniz_oxide::inflate::decompress_to_vec(&std::mem::take(&mut self.0));
            String::from_utf8(inflated.unwrap()).unwrap()
        })
    }
}

pub(crate) fn piece(bytes: &[u8], last: bool) -> PeerMessage {
    PeerMessage::Piece {
        protocol: PROTOCOL,
        bytes: Hex::of(bytes),
        last,
    }
}

pub(crate) fn in_pieces(message: &PeerMessage, count: usize) -> Vec<PeerMessage> {
    let text = serde_json::to_string(message).unwrap();
    let deflated = miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6);
    let chunks: Vec<_> = deflated.chunks(deflated.len().div_ceil(count)).collect();
    chunks
        .iter()
        .enumerate()
        .map(|(n, bytes)| piece(bytes, n + 1 == chunks.len()))
        .collect()
}

async fn next_whole(conn: &mut Conn) -> Option<String> {
    let mut whole = Whole::default();
    loop {
        if let Some(text) = whole.take(conn.recv.recv().await?) {
            return Some(text);
        }
        let _ = conn.send.try_send(heartbeat());
    }
}

fn hello(protocol: u16, machine: MachineId) -> PeerMessage {
    hello_holding(protocol, machine, BTreeMap::new())
}

fn hello_holding(
    protocol: u16,
    machine: MachineId,
    versions: BTreeMap<MachineId, u64>,
) -> PeerMessage {
    PeerMessage::Hello {
        protocol,
        machine,
        versions,
        factory_versions: Default::default(),
        newer_kinds: None,
    }
}

/// An empty records message: a peer's heartbeat.
fn heartbeat() -> String {
    serde_json::to_string(&PeerMessage::Records {
        protocol: PROTOCOL,
        records: Vec::new(),
    })
    .unwrap()
}

/// The versions of the records in the next `messages` messages on `conn`, in the order sent.
async fn versions_sent(conn: &mut Conn, messages: usize) -> Vec<u64> {
    let mut versions = Vec::new();
    for _ in 0..messages {
        let message = next(conn).await.expect("the link stays open");
        if message["type"] == "records" {
            let records: Vec<AnyRecord> =
                serde_json::from_value(message["records"].clone()).unwrap();
            versions.extend(records.iter().map(AnyRecord::version));
        }
    }
    versions
}

/// Talks on `conn` every second for `long`, reading whatever arrives, and says whether the
/// link stayed open the whole time.
async fn keep_talking(conn: &mut Conn, long: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < long {
        if conn.send.send(heartbeat()).await.is_err() {
            return false;
        }
        loop {
            match conn.recv.try_recv() {
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    true
}

fn populated(fleet: &Fleet, state: SessionState) -> Vec<Ids> {
    fleet
        .daemons
        .iter()
        .map(|daemon| {
            let ids = Ids::random();
            populate(daemon, ids, state);
            ids
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn three_daemons_converge_on_the_same_state() {
    let fleet = Fleet::start(3);
    let ids = populated(&fleet, SessionState::Idle);

    until(Duration::from_secs(10), "catch-up", || fleet.converged()).await;
    assert_eq!(fleet.daemons[0].dump().len(), 12, "four records from each");

    // A change made once the links are up reaches every peer.
    let a = &fleet.daemons[0];
    let changed = a.write(session(
        ids[0].session,
        ids[0].workspace,
        ids[0].terminal,
        SessionState::Working,
    ));
    let changed = serde_json::to_string(&changed).unwrap();
    until(Duration::from_secs(5), "live send", || {
        fleet.daemons.iter().all(|d| d.dump().contains(&changed))
    })
    .await;
    assert!(fleet.converged());
}

#[tokio::test(start_paused = true)]
async fn a_daemon_cut_off_for_two_hours_has_the_full_state_within_30_seconds_of_healing() {
    let fleet = Fleet::start(3);
    let ids = populated(&fleet, SessionState::Idle);
    until(Duration::from_secs(10), "first sync", || fleet.converged()).await;

    fleet.cut(2);
    let states = [
        SessionState::Working,
        SessionState::WaitingForYou,
        SessionState::Idle,
    ];
    let away = Instant::now();
    let mut minute = 0;
    while away.elapsed() < Duration::from_secs(2 * 60 * 60) {
        for (daemon, ids) in fleet.daemons.iter().zip(&ids) {
            let state = states[minute % states.len()];
            daemon.write(session(ids.session, ids.workspace, ids.terminal, state));
            daemon.write(sample(minute as u32));
        }
        if minute % 10 == 0 {
            for daemon in &fleet.daemons {
                populate(daemon, Ids::random(), SessionState::Working);
            }
        }
        minute += 1;
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
    assert!(
        !fleet.converged(),
        "the cut-off daemon heard nothing while it was away"
    );

    fleet.heal(2);
    until(Duration::from_secs(30), "catch-up after two hours", || {
        fleet.converged()
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_cut_off_machine_shows_offline_on_the_others_within_15_seconds_with_its_sessions_unreachable()
 {
    let fleet = Fleet::start(3);
    populated(&fleet, SessionState::Working);
    until(Duration::from_secs(10), "first sync", || fleet.converged()).await;
    until(Duration::from_secs(10), "every machine online", || {
        fleet.daemons.iter().all(|d| d.peers.online().len() == 3)
    })
    .await;

    let gone = fleet.daemons[2].id;
    fleet.cut(2);
    until(OFFLINE_AFTER, "offline on the others", || {
        fleet.daemons[..2]
            .iter()
            .all(|d| !d.peers.online().contains(&gone))
    })
    .await;

    for daemon in &fleet.daemons[..2] {
        let state = daemon.peers.state().await.unwrap();
        let mut seen = 0;
        for record in &state {
            match record {
                AnyRecord::Session(r) if r.owner == gone => {
                    assert_eq!(r.body.state, SessionState::Unreachable);
                    seen += 1;
                }
                AnyRecord::Terminal(r) if r.owner == gone => {
                    assert_eq!(r.body.state, TerminalState::Unreachable);
                    seen += 1;
                }
                AnyRecord::Workspace(r) if r.owner == gone => seen += 1,
                AnyRecord::Session(r) => assert_eq!(r.body.state, SessionState::Working),
                AnyRecord::Terminal(r) => assert_eq!(r.body.state, TerminalState::Running),
                _ => {}
            }
        }
        assert_eq!(
            seen, 3,
            "the offline machine's records are shown, not hidden"
        );
    }
    let cut_off = &fleet.daemons[2];
    assert_eq!(
        cut_off.peers.online(),
        [gone].into(),
        "it sees itself alone"
    );

    fleet.heal(2);
    until(Duration::from_secs(5), "back online", || {
        fleet.daemons.iter().all(|d| d.peers.online().len() == 3)
    })
    .await;
    let state = fleet.daemons[0].peers.state().await.unwrap();
    assert!(state.iter().all(|record| match record {
        AnyRecord::Session(r) => r.body.state == SessionState::Working,
        _ => true,
    }));
}

#[tokio::test(start_paused = true)]
async fn a_workspace_archived_while_a_returning_peer_holds_its_old_copy_stays_archived() {
    let fleet = Fleet::start(3);
    let a = &fleet.daemons[0];
    let ids = Ids::random();
    let live = a.write(workspace(ids.workspace, false));
    let is_it = |record: &AnyRecord| matches!(record, AnyRecord::Workspace(w) if w.body.id == ids.workspace);
    until(Duration::from_secs(10), "first sync", || fleet.converged()).await;

    fleet.cut(2);
    let archived = a.write(workspace(ids.workspace, true));
    tokio::time::sleep(Duration::from_secs(2 * 60 * 60)).await;
    assert_eq!(fleet.daemons[2].held(is_it), Some(live.clone()));

    fleet.heal(2);
    until(Duration::from_secs(30), "catch-up", || fleet.converged()).await;
    for daemon in &fleet.daemons {
        assert_eq!(daemon.held(is_it), Some(archived.clone()));
    }

    // The old copy, sent again by its own owner to the returning peer, changes nothing.
    let returned = &fleet.daemons[2];
    let mut conn = raw_link(&returned.peers);
    send(&conn, &hello(PROTOCOL, a.id)).await;
    next(&mut conn).await.expect("a hello back");
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![live],
        },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    for daemon in &fleet.daemons {
        assert_eq!(daemon.held(is_it), Some(archived.clone()));
    }
}

#[tokio::test(start_paused = true)]
async fn a_peer_speaking_an_older_protocol_is_sent_the_older_message_form() {
    let old = MachineId::random();
    let fleet = Fleet::start_with(1, &[old]);
    let a = &fleet.daemons[0];
    populate(a, Ids::random(), SessionState::Idle);
    let older = PROTOCOL - 1;

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(older, old)).await;
    let mut records = 0;
    for _ in 0..5 {
        let message = next(&mut conn).await.expect("the link stays open");
        assert_eq!(message["protocol"], older, "{message}");
        if message["type"] == "records" {
            records += message["records"].as_array().unwrap().len();
        }
    }
    assert_eq!(records, 4, "the catch-up arrived in the older form");
}

#[tokio::test(start_paused = true)]
async fn a_peer_speaking_a_newer_protocol_is_sent_this_builds_form() {
    let new = MachineId::random();
    let fleet = Fleet::start_with(1, &[new]);
    let a = &fleet.daemons[0];
    populate(a, Ids::random(), SessionState::Idle);

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL + 1, new)).await;
    for _ in 0..3 {
        let message = next(&mut conn).await.expect("the link stays open");
        assert_eq!(message["protocol"], PROTOCOL, "{message}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_hello_from_a_machine_not_in_the_list_is_refused() {
    // The list holds another machine, so it is a list to follow: a machine alone in its list
    // takes a link from any machine whose key it holds.
    let fleet = Fleet::start_with(1, &[MachineId::random()]);
    let a = &fleet.daemons[0];
    populate(a, Ids::random(), SessionState::Idle);

    let stranger = MachineId::random();
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, stranger)).await;
    assert_eq!(next(&mut conn).await, None, "closed with nothing sent");
    assert!(!a.peers.online().contains(&stranger));
}

#[tokio::test(start_paused = true)]
async fn a_record_a_peer_does_not_own_is_not_taken_from_it() {
    let liar = MachineId::random();
    let fleet = Fleet::start_with(2, &[liar]);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let ids = Ids::random();
    // A record b owns, but that a has not been sent yet: the liar claims to relay it.
    let forged = workspace(ids.workspace, false)(b.id, 1);

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, liar)).await;
    next(&mut conn).await.expect("a hello back");
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![forged],
        },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let is_it = |record: &AnyRecord| matches!(record, AnyRecord::Workspace(w) if w.body.id == ids.workspace);
    assert_eq!(a.held(is_it), None);
}

#[tokio::test]
async fn two_daemons_linked_over_websockets_converge() {
    let listeners = [
        tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
        tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
    ];
    let ports: Vec<u16> = listeners
        .iter()
        .map(|l| l.local_addr().unwrap().port())
        .collect();
    let ids = [MachineId::random(), MachineId::random()];
    let mut settings = settings_for(&ids);
    for machine in &mut settings.machines {
        machine.address = "127.0.0.1".into();
    }

    let mut daemons = Vec::new();
    for (i, listener) in listeners.into_iter().enumerate() {
        // Each daemon dials the port the other one serves on.
        let dialer = WsDialer { port: ports[1 - i] };
        let daemon = Daemon::start(ids[i], &settings, Arc::new(dialer));
        tokio::spawn(axum::serve(listener, router(daemon.peers.clone())).into_future());
        daemons.push(daemon);
    }
    for daemon in &daemons {
        populate(daemon, Ids::random(), SessionState::Idle);
    }

    until(Duration::from_secs(10), "sync over websockets", || {
        let first = daemons[0].dump();
        first.len() == 8 && daemons[1].dump() == first
    })
    .await;
    until(Duration::from_secs(10), "both online", || {
        daemons.iter().all(|d| d.peers.online().len() == 2)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_link_to_a_peer_silent_for_15_seconds_is_closed() {
    let quiet = MachineId::random();
    let fleet = Fleet::start_with(1, &[quiet]);
    let a = &fleet.daemons[0];

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, quiet)).await;
    let start = Instant::now();
    while next(&mut conn).await.is_some() {
        assert!(
            start.elapsed() <= OFFLINE_AFTER + Duration::from_secs(1),
            "the link is still open after {:?} of silence",
            start.elapsed()
        );
    }
    assert!(start.elapsed() >= OFFLINE_AFTER - Duration::from_secs(1));
}

/// A dialer that hands the test the far end of every link it dials, so the test can answer as
/// the dialed machine. With `hang_first`, its first dial never finishes.
struct TapDialer {
    dials: mpsc::UnboundedSender<(Machine, Conn)>,
    hang_first: AtomicBool,
}

impl Dialer for TapDialer {
    fn dial(&self, peer: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        if self.hang_first.swap(false, Ordering::SeqCst) {
            return Box::pin(futures::future::pending());
        }
        let (mine, theirs) = Conn::pair();
        let _ = self.dials.send((peer.clone(), theirs));
        Box::pin(async move { Ok(mine) })
    }
}

/// A daemon for the first of `ids` that dials the others through a [`TapDialer`].
fn tapped(
    ids: &[MachineId],
    hang_first: bool,
) -> (Daemon, mpsc::UnboundedReceiver<(Machine, Conn)>) {
    let (dials, tap) = mpsc::unbounded_channel();
    let dialer = TapDialer {
        dials,
        hang_first: AtomicBool::new(hang_first),
    };
    let daemon = Daemon::start(ids[0], &settings_for(ids), Arc::new(dialer));
    (daemon, tap)
}

/// The next link the daemon dials, within `limit`.
async fn dialed(
    tap: &mut mpsc::UnboundedReceiver<(Machine, Conn)>,
    limit: Duration,
) -> (Machine, Conn) {
    timeout(limit, tap.recv())
        .await
        .expect("a dial within the limit")
        .expect("the daemon is running")
}

#[tokio::test(start_paused = true)]
async fn a_dialed_peer_speaking_an_older_protocol_is_sent_the_older_message_form() {
    let (me, old) = (MachineId::random(), MachineId::random());
    let (daemon, mut tap) = tapped(&[me, old], false);
    populate(&daemon, Ids::random(), SessionState::Idle);
    let older = PROTOCOL - 1;

    let (_, mut conn) = dialed(&mut tap, Duration::from_secs(5)).await;
    let first = next(&mut conn).await.expect("the dialer says hello first");
    assert_eq!(first["type"], "hello");
    send(&conn, &hello(older, old)).await;
    let mut records = 0;
    for _ in 0..4 {
        let message = next(&mut conn).await.expect("the link stays open");
        assert_eq!(message["protocol"], older, "{message}");
        if message["type"] == "records" {
            records += message["records"].as_array().unwrap().len();
        }
    }
    assert_eq!(records, 4, "the catch-up arrived in the older form");
}

#[tokio::test(start_paused = true)]
async fn a_dialed_address_that_answers_as_another_machine_is_refused() {
    let (me, dialed_one, other) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    let (daemon, mut tap) = tapped(&[me, dialed_one, other], false);
    populate(&daemon, Ids::random(), SessionState::Idle);

    loop {
        let (machine, mut conn) = dialed(&mut tap, Duration::from_secs(5)).await;
        if machine.id != dialed_one {
            continue;
        }
        next(&mut conn).await.expect("the dialer says hello first");
        send(&conn, &hello(PROTOCOL, other)).await;
        assert_eq!(next(&mut conn).await, None, "closed with nothing sent");
        break;
    }
    assert!(!daemon.peers.online().contains(&other));
}

#[tokio::test(start_paused = true)]
async fn a_dial_that_never_finishes_is_given_up_and_tried_again() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let (_daemon, mut tap) = tapped(&[me, peer], true);

    let (machine, _conn) = dialed(&mut tap, Duration::from_secs(10)).await;
    assert_eq!(machine.id, peer);
}

#[tokio::test(start_paused = true)]
async fn machines_added_to_or_changed_in_the_list_are_dialed_and_old_entries_are_not() {
    let (me, x, y) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    let (daemon, mut tap) = tapped(&[me, x], false);
    let (first, _) = dialed(&mut tap, Duration::from_secs(5)).await;
    assert_eq!(first.id, x);
    let old_address = first.address.clone();

    let mut settings = settings_for(&[me, x, y]);
    settings.seq = 2;
    settings.machines[1].address = "100.64.9.9".into();
    daemon.set_settings(settings);
    tokio::time::sleep(Duration::from_secs(3)).await;
    while tap.try_recv().is_ok() {}

    let mut seen = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Ok(Some((machine, _))) = timeout(Duration::from_secs(1), tap.recv()).await {
            seen.push(machine);
        }
    }
    assert!(
        seen.iter().any(|m| m.id == y),
        "the added machine is dialed"
    );
    assert!(
        seen.iter().any(|m| m.id == x && m.address == "100.64.9.9"),
        "the changed machine is dialed at its new address"
    );
    assert!(
        seen.iter().all(|m| m.address != old_address),
        "the old address is not dialed again: {seen:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_machine_removed_from_the_list_is_dropped_on_every_link() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    populated(&fleet, SessionState::Idle);
    until(Duration::from_secs(10), "first sync", || fleet.converged()).await;

    // `a` keeps another machine in its list: alone in it, it would take any link its keys admit.
    let mut settings = settings_for(&[a.id, MachineId::random()]);
    settings.seq = 2;
    a.set_settings(settings);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let later = b.write(sample(9));
    tokio::time::sleep(Duration::from_secs(20)).await;

    let later = serde_json::to_string(&later).unwrap();
    assert!(
        !a.dump().contains(&later),
        "a removed machine's records are not taken"
    );
    assert!(!a.peers.online().contains(&b.id));
}

#[tokio::test(start_paused = true)]
async fn a_machine_with_an_unreadable_record_of_its_own_stays_online() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let ids = populated(&fleet, SessionState::Idle);
    until(Duration::from_secs(10), "first sync", || fleet.converged()).await;

    // A row a newer build wrote, in a state this build does not know, then rolled back.
    let version = lock(&a.store).own_next_version().unwrap();
    let mut row = serde_json::to_value(session(
        ids[0].session,
        ids[0].workspace,
        ids[0].terminal,
        SessionState::Idle,
    )(a.id, version))
    .unwrap();
    row["body"]["state"] = serde_json::json!("dreaming");
    let db = rusqlite::Connection::open(&a.db).unwrap();
    db.execute(
        "UPDATE records SET version = ?1, record = ?2 WHERE kind = 'session' AND id = ?3",
        rusqlite::params![version as i64, row.to_string(), ids[0].session.to_string()],
    )
    .unwrap();

    let start = Instant::now();
    while start.elapsed() < OFFLINE_AFTER * 4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            b.peers.online().contains(&a.id),
            "a is offline on b {:?} after its row became unreadable",
            start.elapsed()
        );
    }
    let state = a.peers.state().await.expect("the other owners still show");
    assert!(state.iter().any(|record| record.owner() == b.id));
}

#[tokio::test(start_paused = true)]
async fn after_a_batch_it_cannot_read_a_link_takes_nothing_more_and_the_peer_shows_offline() {
    let newer = MachineId::random();
    let fleet = Fleet::start_with(1, &[newer]);
    let a = &fleet.daemons[0];
    let ids = Ids::random();

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, newer)).await;
    next(&mut conn).await.expect("a hello back");
    assert!(keep_talking(&mut conn, Duration::from_secs(2)).await);
    assert!(
        a.peers.online().contains(&newer),
        "online while its messages are taken"
    );

    let mut unreadable = serde_json::to_value(session(
        ids.session,
        ids.workspace,
        ids.terminal,
        SessionState::Idle,
    )(newer, 1))
    .unwrap();
    unreadable["body"]["state"] = serde_json::json!("dreaming");
    let batch =
        serde_json::json!({ "type": "records", "protocol": PROTOCOL, "records": [unreadable] });
    conn.send.send(batch.to_string()).await.unwrap();
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(ids.workspace, false)(newer, 2)],
        },
    )
    .await;

    // The peer keeps talking. The link stays open, so it is not dialed again and its catch-up
    // is not sent again, but nothing it says counts as hearing from it.
    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "the link stays open"
    );
    assert!(
        !a.peers.online().contains(&newer),
        "a peer whose records are refused shows offline"
    );
    let is_newer = |record: &AnyRecord| record.owner() == newer;
    assert_eq!(
        a.held(is_newer),
        None,
        "nothing past the unreadable batch is taken"
    );

    // The refusing link ends a while later, so the next link's hello asks again from what is
    // stored, and a record that can be stored now is taken.
    assert!(
        !keep_talking(&mut conn, RETRY_REFUSED).await,
        "the refusing link ends"
    );
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, newer)).await;
    next(&mut conn).await.expect("a hello back");
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(ids.workspace, false)(newer, 1)],
        },
    )
    .await;
    assert!(keep_talking(&mut conn, Duration::from_secs(2)).await);
    assert!(
        a.held(is_newer).is_some(),
        "the next link takes what can be stored"
    );
    assert!(a.peers.online().contains(&newer));
}

#[tokio::test(start_paused = true)]
async fn a_large_catch_up_is_sent_in_batches() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let total = BATCH * 2 + 1;
    for _ in 0..total {
        a.write(workspace(WorkspaceId::random(), false));
    }

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let mut received = 0;
    while received < total {
        let message = next(&mut conn).await.expect("the link stays open");
        if message["type"] == "records" {
            let n = message["records"].as_array().unwrap().len();
            assert!(n <= BATCH, "a message of {n} records");
            received += n;
        }
    }
    assert_eq!(received, total);
}

#[tokio::test(start_paused = true)]
async fn a_hello_naming_this_machine_or_no_hello_at_all_is_refused() {
    let fleet = Fleet::start(1);
    let a = &fleet.daemons[0];
    populate(a, Ids::random(), SessionState::Idle);

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, a.id)).await;
    assert_eq!(next(&mut conn).await, None, "a hello as this machine");

    let mut conn = raw_link(&a.peers);
    conn.send.send("{}".into()).await.unwrap();
    assert_eq!(
        next(&mut conn).await,
        None,
        "a first message that is not a hello"
    );

    let mut conn = raw_link(&a.peers);
    assert_eq!(
        next(&mut conn).await,
        None,
        "no hello within the offline limit"
    );
}

#[tokio::test(start_paused = true)]
async fn after_a_record_the_store_cannot_take_a_link_takes_nothing_more_and_the_peer_shows_offline()
{
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let (first, refused, after) = (
        WorkspaceId::random(),
        WorkspaceId::random(),
        WorkspaceId::random(),
    );

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");
    // The store holds versions only up to i64::MAX, so the middle record cannot be stored.
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![
                workspace(first, false)(peer, 1),
                workspace(refused, false)(peer, u64::MAX),
                workspace(after, false)(peer, 2),
            ],
        },
    )
    .await;
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(after, false)(peer, 3)],
        },
    )
    .await;

    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "the link stays open"
    );
    assert!(
        !a.peers.online().contains(&peer),
        "a peer whose records are refused shows offline"
    );
    let held =
        |id| move |record: &AnyRecord| matches!(record, AnyRecord::Workspace(w) if w.body.id == id);
    assert!(
        a.held(held(first)).is_some(),
        "the records before it are kept"
    );
    assert_eq!(a.held(held(after)), None, "nothing after it is taken");
}

#[tokio::test(start_paused = true)]
async fn a_link_to_a_peer_that_stops_reading_is_closed() {
    let deaf = MachineId::random();
    let fleet = Fleet::start_with(1, &[deaf]);
    let a = &fleet.daemons[0];

    let conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, deaf)).await;
    let empty = PeerMessage::Records {
        protocol: PROTOCOL,
        records: Vec::new(),
    };
    let start = Instant::now();
    // The peer keeps talking, so it is never silent, but it never reads what a sends.
    while !conn.send.is_closed() {
        assert!(
            start.elapsed() < OFFLINE_AFTER + Duration::from_secs(64 + 2),
            "the link is still open"
        );
        let _ = conn.send.send(serde_json::to_string(&empty).unwrap()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn catch_up_sends_only_the_versions_above_the_one_the_peer_holds() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let written: Vec<u64> = (0..4)
        .map(|_| a.write(workspace(WorkspaceId::random(), false)).version())
        .collect();

    let mut conn = raw_link(&a.peers);
    send(
        &conn,
        &hello_holding(PROTOCOL, peer, [(a.id, written[1])].into()),
    )
    .await;
    assert_eq!(versions_sent(&mut conn, 4).await, written[2..]);
}

#[tokio::test(start_paused = true)]
async fn a_dialed_peer_is_sent_only_the_versions_above_the_one_it_holds() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let (daemon, mut tap) = tapped(&[me, peer], false);
    let written: Vec<u64> = (0..4)
        .map(|_| {
            daemon
                .write(workspace(WorkspaceId::random(), false))
                .version()
        })
        .collect();

    let (_, mut conn) = dialed(&mut tap, Duration::from_secs(5)).await;
    next(&mut conn).await.expect("the dialer says hello first");
    send(
        &conn,
        &hello_holding(PROTOCOL, peer, [(me, written[1])].into()),
    )
    .await;
    assert_eq!(versions_sent(&mut conn, 4).await, written[2..]);
}

#[tokio::test(start_paused = true)]
async fn a_slow_catch_up_keeps_hearing_the_peer() {
    let slow = MachineId::random();
    let fleet = Fleet::start_with(1, &[slow]);
    let a = &fleet.daemons[0];

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, slow)).await;
    // The peer talks every second but reads nothing for a minute, so the link's buffer toward
    // it fills with a's heartbeats.
    for _ in 0..60 {
        let _ = conn.send.try_send(heartbeat());
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    // Then a has six batches to send and the peer takes one message every 10 seconds, so the
    // catch-up spends far longer than the offline limit waiting on the peer.
    for _ in 0..BATCH * 6 {
        a.write(workspace(WorkspaceId::random(), false));
    }
    for second in 0..60 {
        let _ = conn.send.try_send(heartbeat());
        if second % 10 == 0 {
            let _ = conn.recv.try_recv();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            a.peers.online().contains(&slow),
            "the peer shows offline {second} s into a slow catch-up"
        );
    }
}

/// Runs on real time: a store held by another thread must not stop the runtime's timers.
#[tokio::test]
async fn a_busy_store_never_stalls_the_async_workers() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");

    // Held past several ticks of every loop that reads the store, so a call made on an async
    // worker would stall it for two seconds or more.
    let store = a.store.clone();
    let held = std::thread::spawn(move || {
        let _store = lock(&store);
        std::thread::sleep(Duration::from_millis(3000));
    });
    let start = std::time::Instant::now();
    let mut worst = Duration::ZERO;
    while start.elapsed() < Duration::from_millis(3500) {
        let before = std::time::Instant::now();
        tokio::time::sleep(Duration::from_millis(20)).await;
        worst = worst.max(before.elapsed());
    }
    held.join().unwrap();
    assert!(
        worst < Duration::from_secs(1),
        "a 20 ms sleep took {worst:?} while the store was busy"
    );
}

/// A run event of `run` written under lease generation 1.
pub(crate) fn run_event(run: &RunId, event: &str) -> FactoryBody {
    FactoryBody::RunEvent(RunEvent {
        run: run.clone(),
        generation: 1,
        ts: "2026-11-24T05:16:30.000Z".into(),
        ms: 1_795_497_390_000,
        event: event.into(),
        data: serde_json::json!({ "step": event }),
        cause: None,
    })
}

/// Writes one of `daemon`'s own factory records under its next factory version, as a writer
/// must: the version taken and the record stored under the store's lock held once.
pub(crate) fn write_factory(daemon: &Daemon, body: FactoryBody) -> FactoryRecord {
    let mut store = lock(&daemon.store);
    let version = store.own_next_factory_version().unwrap();
    let record = FactoryRecord {
        owner: daemon.id,
        version,
        body,
    };
    assert_eq!(
        store.apply_factory(&record, daemon.id).unwrap(),
        Applied::Stored
    );
    record
}

fn hello_factory(
    protocol: u16,
    machine: MachineId,
    versions: BTreeMap<MachineId, u64>,
    factory_versions: BTreeMap<MachineId, u64>,
) -> PeerMessage {
    PeerMessage::Hello {
        protocol,
        machine,
        versions,
        factory_versions,
        newer_kinds: None,
    }
}

/// Every message `conn` receives for `long`, while the test sends a heartbeat each second so
/// the link stays open.
async fn messages_for(conn: &mut Conn, long: Duration) -> Vec<serde_json::Value> {
    let mut messages = Vec::new();
    let mut whole = Whole::default();
    let start = Instant::now();
    while start.elapsed() < long {
        let _ = conn.send.try_send(heartbeat());
        loop {
            match conn.recv.try_recv() {
                Ok(text) => messages.extend(
                    whole
                        .take(text)
                        .map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap()),
                ),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => panic!("the link closed"),
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    messages
}

/// The factory records in `messages`, in the order sent.
fn factory_records_in(messages: &[serde_json::Value]) -> Vec<FactoryRecord> {
    messages
        .iter()
        .filter(|m| m["type"] == "factory_records")
        .flat_map(|m| serde_json::from_value::<Vec<FactoryRecord>>(m["records"].clone()).unwrap())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn three_daemons_converge_on_a_run_event() {
    let fleet = Fleet::start(3);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    // Each writes an event of its own before the links are up, so each is sent in a catch-up.
    for (i, daemon) in fleet.daemons.iter().enumerate() {
        write_factory(daemon, run_event(&run, &format!("claimed-{i}")));
    }
    let events_of = |daemon: &Daemon| lock(&daemon.store).run_events(&run).unwrap();
    let names = |daemon: &Daemon| -> Vec<String> {
        let mut names: Vec<String> = events_of(daemon).into_iter().map(|e| e.event).collect();
        names.sort();
        names
    };
    until(Duration::from_secs(10), "factory catch-up", || {
        fleet
            .daemons
            .iter()
            .all(|d| names(d) == ["claimed-0", "claimed-1", "claimed-2"])
    })
    .await;

    // One written once the links are up reaches every peer by a live send.
    write_factory(&fleet.daemons[1], run_event(&run, "launched"));
    until(Duration::from_secs(5), "live factory send", || {
        fleet
            .daemons
            .iter()
            .all(|d| names(d).contains(&"launched".to_owned()))
    })
    .await;
    let first = events_of(&fleet.daemons[0]);
    let versions = lock(&fleet.daemons[0].store).factory_versions().unwrap();
    assert_eq!(first.len(), 4);
    assert_eq!(
        versions,
        fleet
            .daemons
            .iter()
            .map(|d| (d.id, if d.id == fleet.daemons[1].id { 2 } else { 1 }))
            .collect::<BTreeMap<_, _>>()
    );
    for daemon in &fleet.daemons {
        assert_eq!(events_of(daemon), first);
        assert_eq!(lock(&daemon.store).factory_versions().unwrap(), versions);
    }
    // P1's records carry none of it.
    assert!(fleet.daemons.iter().all(|d| d.dump().is_empty()));
}

#[tokio::test(start_paused = true)]
async fn a_peer_with_no_factory_version_in_its_hello_receives_every_factory_record() {
    let old = MachineId::random();
    let fleet = Fleet::start_with(1, &[old]);
    let a = &fleet.daemons[0];
    populate(a, Ids::random(), SessionState::Idle);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let written: Vec<FactoryRecord> = ["claimed", "launched", "gated"]
        .into_iter()
        .map(|event| write_factory(a, run_event(&run, event)))
        .collect();

    let mut conn = raw_link(&a.peers);
    send(
        &conn,
        &hello_factory(PROTOCOL, old, [(a.id, 4)].into(), BTreeMap::new()),
    )
    .await;
    let messages = messages_for(&mut conn, Duration::from_secs(10)).await;
    assert_eq!(factory_records_in(&messages), written);
    assert!(
        messages
            .iter()
            .filter(|m| m["type"] == "records")
            .all(|m| m["records"].as_array().unwrap().is_empty()),
        "P1 records it holds were sent again"
    );
}

#[tokio::test(start_paused = true)]
async fn the_factory_catch_up_starts_from_the_factory_versions_in_the_hello() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let p1: Vec<u64> = (0..3)
        .map(|_| a.write(workspace(WorkspaceId::random(), false)).version())
        .collect();
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let written: Vec<FactoryRecord> = (0..4)
        .map(|i| write_factory(a, run_event(&run, &format!("step-{i}"))))
        .collect();

    // The two cursors are apart: holding P1 version 1 says nothing of factory version 1.
    let mut conn = raw_link(&a.peers);
    send(
        &conn,
        &hello_factory(
            PROTOCOL,
            peer,
            [(a.id, p1[0])].into(),
            [(a.id, written[1].version)].into(),
        ),
    )
    .await;
    let messages = messages_for(&mut conn, Duration::from_secs(5)).await;
    assert_eq!(factory_records_in(&messages), written[2..]);
    let p1_sent: Vec<u64> = messages
        .iter()
        .filter(|m| m["type"] == "records")
        .flat_map(|m| serde_json::from_value::<Vec<AnyRecord>>(m["records"].clone()).unwrap())
        .map(|r| r.version())
        .collect();
    assert_eq!(p1_sent, p1[1..]);

    // The cursor moves past what was sent: a record written next goes alone.
    let later = write_factory(a, run_event(&run, "later"));
    let messages = messages_for(&mut conn, Duration::from_secs(5)).await;
    assert_eq!(factory_records_in(&messages), [later]);
}

#[tokio::test(start_paused = true)]
async fn a_factory_record_from_a_machine_that_is_not_its_owner_is_refused() {
    let liar = MachineId::random();
    let fleet = Fleet::start_with(2, &[liar]);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    // A record b owns, that a has not been sent: the liar claims to relay it, beside one of
    // its own.
    let forged = FactoryRecord {
        owner: b.id,
        version: 1,
        body: run_event(&run, "forged"),
    };
    let own = FactoryRecord {
        owner: liar,
        version: 1,
        body: run_event(&run, "own"),
    };

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, liar)).await;
    next(&mut conn).await.expect("a hello back");
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![forged, own.clone()],
        },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let FactoryBody::RunEvent(own_event) = own.body else {
        unreachable!()
    };
    assert_eq!(
        lock(&a.store).run_events(&run).unwrap(),
        [own_event],
        "the forged record was taken, or the liar's own was not"
    );
    assert_eq!(
        lock(&a.store).factory_versions().unwrap(),
        BTreeMap::from([(liar, 1)])
    );
}

#[tokio::test(start_paused = true)]
async fn factory_changes_rises_for_a_record_from_a_peer_and_for_one_this_machine_writes() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let mut changes = a.peers.factory_changes();
    // Let the links come up and anything they find at the start pass.
    tokio::time::sleep(Duration::from_secs(5)).await;
    changes.borrow_and_update();

    let from_b = write_factory(b, run_event(&run, "from a peer"));
    timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("no change within 5 s of a peer's record")
        .unwrap();
    assert_eq!(lock(&a.store).run_events(&run).unwrap().len(), 1);

    // The same record sent again stores nothing, so nothing is told.
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, b.id)).await;
    next(&mut conn).await.expect("a hello back");
    changes.borrow_and_update();
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![from_b],
        },
    )
    .await;
    assert!(
        timeout(Duration::from_secs(3), changes.changed())
            .await
            .is_err(),
        "a change was told for a record already held"
    );
    drop(conn);

    // Nothing more happens, so nothing more is told.
    tokio::time::sleep(Duration::from_secs(5)).await;
    changes.borrow_and_update();
    assert!(
        timeout(Duration::from_secs(5), changes.changed())
            .await
            .is_err(),
        "a change was told with nothing written"
    );

    write_factory(a, run_event(&run, "its own"));
    timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("no change within 5 s of its own record")
        .unwrap();
}

/// A run event of `run` whose output takes `bytes`.
fn large_event(run: &RunId, event: &str, bytes: usize) -> FactoryBody {
    let mut body = run_event(run, event);
    if let FactoryBody::RunEvent(event) = &mut body {
        event.data = serde_json::json!({ "output": "x".repeat(bytes) });
    }
    body
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_of_large_run_events_goes_in_messages_a_link_can_carry() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    // Each event keeps a gate's 64 KB of output: a batch of them is far past what a WebSocket
    // end takes in one message.
    let total = 200;
    for i in 0..total {
        write_factory(a, large_event(&run, &format!("gate-{i}"), 64 * 1024));
    }

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let mut received = Vec::new();
    while received.len() < total {
        let text = timeout(OFFLINE_AFTER * 2, next_whole(&mut conn))
            .await
            .expect("a message within the offline limit")
            .expect("the link stays open");
        let _ = conn.send.try_send(heartbeat());
        let message: serde_json::Value = serde_json::from_str(&text).unwrap();
        if message["type"] == "factory_records" {
            assert!(
                text.len() <= FACTORY_BATCH_BYTES + 1024,
                "a message of {} bytes",
                text.len()
            );
            // One message being written and one queued behind it cross a 70 KB a second path
            // that a pair's two links share before the other end's silence limit ends them.
            assert!(
                2 * text.len() as u64 <= 70_000 * OFFLINE_AFTER.as_secs() / 2,
                "two messages of {} bytes do not cross a shared slow path within {OFFLINE_AFTER:?}",
                text.len()
            );
            received.extend(
                factory_records_in(&[message])
                    .into_iter()
                    .map(|r| r.version),
            );
        }
    }
    assert_eq!(received, (1..=total as u64).collect::<Vec<_>>());
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_goes_one_message_a_round_so_p1_records_go_between() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let total = BATCH * 2 + 1;
    for i in 0..total {
        write_factory(a, run_event(&run, &format!("step-{i}")));
    }

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let mut received = 0;
    let mut last = String::new();
    while received < total {
        let message = next(&mut conn).await.expect("the link stays open");
        let _ = conn.send.try_send(heartbeat());
        let kind = message["type"].as_str().unwrap().to_owned();
        if kind == "factory_records" {
            assert_ne!(
                last, "factory_records",
                "two factory messages in one round, with no P1 send between them"
            );
            received += message["records"].as_array().unwrap().len();
        }
        last = kind;
    }
    assert_eq!(received, total);
}

#[tokio::test(start_paused = true)]
async fn after_a_factory_record_the_store_cannot_take_a_link_takes_no_more_factory_records_and_still_takes_p1_ones()
 {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let record = |version: u64, event: &str| FactoryRecord {
        owner: peer,
        version,
        body: run_event(&run, event),
    };
    let ws = WorkspaceId::random();
    // The daemon caught up on the peer's factory records from zero before, so its hellos ask
    // from its cursor.
    lock(&a.store).factory_caught_up(peer, PROTOCOL).unwrap();

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");
    // The store holds versions only up to i64::MAX, so the middle record cannot be stored.
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![
                record(1, "first"),
                record(u64::MAX, "refused"),
                record(2, "after"),
            ],
        },
    )
    .await;
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![record(3, "later")],
        },
    )
    .await;
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(ws, false)(peer, 1)],
        },
    )
    .await;

    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "the link stays open"
    );
    assert!(
        a.peers.online().contains(&peer),
        "a peer whose factory records are refused still shows online"
    );
    assert!(
        a.held(|record: &AnyRecord| record.owner() == peer)
            .is_some(),
        "its P1 records are still taken"
    );
    let held: Vec<String> = lock(&a.store)
        .run_events(&run)
        .unwrap()
        .into_iter()
        .map(|e| e.event)
        .collect();
    assert_eq!(
        held,
        ["first"],
        "only the factory records before it are kept"
    );

    // The link ends a while later, so the next link's hello asks again from the factory record
    // refused.
    assert!(
        !keep_talking(&mut conn, RETRY_REFUSED).await,
        "the link ends to ask again"
    );
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let back = next(&mut conn).await.expect("a hello back");
    assert_eq!(
        back["factory_versions"][peer.to_string()],
        serde_json::json!(1),
        "the next hello asks again from the factory record refused"
    );
}

#[tokio::test(start_paused = true)]
async fn after_a_factory_message_this_build_cannot_read_a_link_takes_no_more_factory_records_and_still_takes_p1_ones()
 {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let record = |version: u64, event: &str| FactoryRecord {
        owner: peer,
        version,
        body: run_event(&run, event),
    };

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![record(1, "first")],
        },
    )
    .await;
    // A newer build that still speaks this protocol sends a factory record of a kind this build
    // does not know, so the message cannot be read.
    let mut unreadable = serde_json::to_value(PeerMessage::FactoryRecords {
        protocol: PROTOCOL,
        records: vec![record(2, "unknown")],
    })
    .unwrap();
    unreadable["records"][0]["kind"] = serde_json::json!("lease_note");
    conn.send.send(unreadable.to_string()).await.unwrap();
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![record(3, "later")],
        },
    )
    .await;
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(WorkspaceId::random(), false)(peer, 1)],
        },
    )
    .await;

    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "the link stays open"
    );
    assert!(
        a.peers.online().contains(&peer),
        "a peer whose factory message cannot be read still shows online"
    );
    assert!(
        a.held(|record: &AnyRecord| record.owner() == peer)
            .is_some(),
        "its P1 records are still taken"
    );
    assert_eq!(
        lock(&a.store).factory_versions().unwrap(),
        BTreeMap::from([(peer, 1)]),
        "no factory record after the unreadable message is taken"
    );
    assert!(
        !keep_talking(&mut conn, RETRY_REFUSED).await,
        "the link ends to ask again"
    );
}

#[tokio::test(start_paused = true)]
async fn after_a_p1_record_the_store_cannot_take_a_link_takes_no_factory_record_either_and_the_peer_shows_offline()
 {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");
    // The store holds versions only up to i64::MAX, so the P1 record cannot be stored.
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(WorkspaceId::random(), false)(peer, u64::MAX)],
        },
    )
    .await;
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![FactoryRecord {
                owner: peer,
                version: 1,
                body: run_event(&run, "after"),
            }],
        },
    )
    .await;

    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "the link stays open"
    );
    assert!(
        !a.peers.online().contains(&peer),
        "a peer whose P1 records are refused shows offline"
    );
    assert_eq!(
        lock(&a.store).factory_versions().unwrap(),
        BTreeMap::new(),
        "no factory record is taken after a refused P1 record"
    );
    assert!(
        !keep_talking(&mut conn, RETRY_REFUSED).await,
        "the refusing link ends"
    );
}

#[tokio::test(start_paused = true)]
async fn a_machine_with_an_unreadable_factory_record_of_its_own_stays_online_and_sends_p1_records()
{
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    write_factory(a, run_event(&run, "claimed"));
    until(Duration::from_secs(10), "first factory sync", || {
        lock(&b.store).run_events(&run).unwrap().len() == 1
    })
    .await;

    // A row a newer build wrote, of a kind this build does not know, then rolled back.
    let written = write_factory(a, run_event(&run, "launched"));
    let mut row = serde_json::to_value(&written).unwrap();
    row["kind"] = serde_json::json!("dream");
    let db = rusqlite::Connection::open(&a.db).unwrap();
    let changed = db
        .execute(
            "UPDATE factory_records SET record = ?1 WHERE owner = ?2 AND version = ?3",
            rusqlite::params![row.to_string(), a.id.to_string(), written.version as i64],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let mut changes = a.peers.factory_changes();
    tokio::time::sleep(Duration::from_secs(2)).await;
    changes.borrow_and_update();

    // A link opened now stays open: the unreadable row closes nothing.
    let watcher = MachineId::random();
    let mut fleet_settings = a.settings();
    fleet_settings.seq += 1;
    fleet_settings.machines.push(Machine {
        id: watcher,
        name: "watcher".into(),
        address: "100.64.0.9".into(),
        key: Hex::default(),
    });
    a.set_settings(fleet_settings);
    let mut conn = raw_link(&a.peers);
    let p1_held = lock(&a.store).versions().unwrap();
    send(
        &conn,
        &hello_factory(PROTOCOL, watcher, p1_held, [(a.id, 1)].into()),
    )
    .await;

    let ids = Ids::random();
    let start = Instant::now();
    let mut wrote = false;
    let mut messages = Vec::new();
    while start.elapsed() < OFFLINE_AFTER * 4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = conn.send.try_send(heartbeat());
        while let Ok(text) = conn.recv.try_recv() {
            messages.push(serde_json::from_str::<serde_json::Value>(&text).unwrap());
        }
        assert!(
            !conn.recv.is_closed(),
            "a link of a's closed over its unreadable factory row"
        );
        assert!(
            b.peers.online().contains(&a.id),
            "a is offline on b {:?} after its factory row became unreadable",
            start.elapsed()
        );
        if !wrote && start.elapsed() > OFFLINE_AFTER {
            a.write(workspace(ids.workspace, false));
            wrote = true;
        }
    }
    let is_it = |record: &AnyRecord| matches!(record, AnyRecord::Workspace(w) if w.body.id == ids.workspace);
    assert!(
        b.held(is_it).is_some(),
        "a's P1 record did not reach b past its unreadable factory row"
    );
    messages.extend(messages_for(&mut conn, Duration::from_secs(3)).await);
    assert!(
        messages.iter().any(|m| m["type"] == "records"
            && m["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["body"]["id"] == ids.workspace.to_string())),
        "a's P1 record did not reach a link opened past its unreadable factory row"
    );
    assert!(
        factory_records_in(&messages).is_empty(),
        "the unreadable row, or one above it, was sent"
    );
    assert!(
        keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
        "a link of a's closed over its unreadable factory row"
    );

    // Its own factory writes are still told past the unreadable row.
    changes.borrow_and_update();
    write_factory(a, run_event(&run, "gated"));
    timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("an own factory write past an unreadable row was not told")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_p1_record_written_during_a_factory_catch_up_waits_behind_at_most_one_factory_message() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    // About a dozen messages of gate output.
    for i in 0..200 {
        write_factory(a, large_event(&run, &format!("gate-{i}"), 64 * 1024));
    }

    // The peer takes a message every 200 ms: slower than a can queue them.
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let ids = Ids::random();
    let mut written = false;
    let mut ahead = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let text = timeout(OFFLINE_AFTER, next_whole(&mut conn))
            .await
            .expect("a message within the offline limit")
            .expect("the link stays open");
        let _ = conn.send.try_send(heartbeat());
        let message: serde_json::Value = serde_json::from_str(&text).unwrap();
        match message["type"].as_str().unwrap() {
            "factory_records" if written => ahead += 1,
            "factory_records" => {
                a.write(workspace(ids.workspace, false));
                written = true;
            }
            "records"
                if message["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["body"]["id"] == ids.workspace.to_string()) =>
            {
                break;
            }
            _ => {}
        }
    }
    assert!(
        ahead <= 1,
        "the P1 record waited behind {ahead} factory messages"
    );
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_of_several_batches_goes_without_waiting_a_tick_between_messages() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    // Two batches, the first too large for one message.
    let total = BATCH + 100;
    for i in 0..total {
        write_factory(a, large_event(&run, &format!("step-{i}"), 4 * 1024));
    }

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let mut received = 0;
    let mut started = None;
    while received < total {
        let message = next(&mut conn).await.expect("the link stays open");
        let _ = conn.send.try_send(heartbeat());
        if message["type"] == "factory_records" {
            started.get_or_insert_with(Instant::now);
            received += message["records"].as_array().unwrap().len();
        }
    }
    let took = started.unwrap().elapsed();
    assert!(
        took < Duration::from_secs(1),
        "the catch-up waited between messages: {took:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn over_a_slow_link_a_factory_catch_up_keeps_p1_records_behind_at_most_one_factory_message() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let total = 40;
    for i in 0..total {
        write_factory(a, large_event(&run, &format!("gate-{i}"), 64 * 1024));
    }

    // The peer's end works as a socket writer does: it takes each message off the link's queue
    // at once, then spends the message's time on a 70 KB a second wire before it takes another.
    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let ids = Ids::random();
    let (mut written, mut arrived) = (false, false);
    let (mut ahead, mut received) = (0, 0);
    let (mut others, mut factory_messages) = (0, 0);
    let start = Instant::now();
    while received < total || !arrived {
        let text = timeout(OFFLINE_AFTER, next_whole(&mut conn))
            .await
            .expect("a message within the offline limit")
            .expect("the link stays open");
        let _ = conn.send.try_send(heartbeat());
        let message: serde_json::Value = serde_json::from_str(&text).unwrap();
        let wire = Duration::from_secs_f64(text.len() as f64 / 70_000.0);
        if message["type"] == "factory_records" {
            factory_messages += 1;
            received += message["records"].as_array().unwrap().len();
            if written && !arrived {
                ahead += 1;
            } else if factory_messages == 2 {
                // Written while the writer is busy with a message and rounds run on the tick.
                tokio::time::sleep(wire / 2).await;
                a.write(workspace(ids.workspace, false));
                written = true;
                tokio::time::sleep(wire / 2).await;
                continue;
            }
        } else {
            others += 1;
            arrived |= message["type"] == "records"
                && message["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["body"]["id"] == ids.workspace.to_string());
        }
        tokio::time::sleep(wire).await;
    }
    assert_eq!(received, total, "every factory record arrived");
    // A round a tick, and one more each time the writer takes a factory message: not a round
    // each time the queue empties.
    assert!(
        others as u64 <= start.elapsed().as_secs() + factory_messages + 5,
        "{others} other messages with {factory_messages} factory messages in {:?}",
        start.elapsed()
    );
    assert!(
        ahead <= 1,
        "the P1 record waited behind {ahead} factory messages besides the one being written"
    );
}

/// Makes the factory row of `owner`'s `version` on `daemon` one this build cannot read back:
/// its owner is not a machine id.
fn spoil_owner(daemon: &Daemon, owner: MachineId, version: u64) {
    let db = rusqlite::Connection::open(&daemon.db).unwrap();
    let changed = db
        .execute(
            "UPDATE factory_records SET owner = 'not a machine' WHERE owner = ?1 AND version = ?2",
            rusqlite::params![owner.to_string(), version as i64],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test(start_paused = true)]
async fn a_factory_row_of_another_owner_that_cannot_be_read_does_not_stop_factory_changes_for_own_writes()
 {
    let mut fleet = Fleet::start(2);
    let run = RunId::new("original-solutions/foundry", 132, 1).unwrap();
    let (a_id, b_id) = (fleet.daemons[0].id, fleet.daemons[1].id);
    let from_b = write_factory(&fleet.daemons[1], run_event(&run, "from b"));
    until(Duration::from_secs(10), "factory sync", || {
        lock(&fleet.daemons[0].store)
            .run_events(&run)
            .unwrap()
            .len()
            == 1
    })
    .await;
    spoil_owner(&fleet.daemons[0], b_id, from_b.version);

    let a = &fleet.daemons[0];
    let mut changes = a.peers.factory_changes();
    tokio::time::sleep(Duration::from_secs(2)).await;
    changes.borrow_and_update();
    write_factory(a, run_event(&run, "own, while running"));
    timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("an own write was not told past another owner's unreadable row")
        .unwrap();

    // So too after a restart, with the row there from the start.
    fleet.restart(0).await;
    let a = &fleet.daemons[0];
    assert_eq!(a.id, a_id);
    let mut changes = a.peers.factory_changes();
    changes.borrow_and_update();
    // What it held when it started is not told.
    assert!(
        timeout(Duration::from_secs(3), changes.changed())
            .await
            .is_err(),
        "after a restart, records already held were told"
    );
    write_factory(a, run_event(&run, "own, after a restart"));
    timeout(Duration::from_secs(5), changes.changed())
        .await
        .expect("after a restart, an own write was not told past another owner's unreadable row")
        .unwrap();
}

/// A dialer whose every dial fails, for a daemon that only accepts links.
struct NoDial;

impl Dialer for NoDial {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        Box::pin(async { Err(io::Error::other("this daemon dials no one")) })
    }
}

#[tokio::test(start_paused = true)]
async fn a_machine_holding_a_factory_row_it_cannot_read_says_hello_with_its_real_factory_versions_and_a_level_peer_sends_it_none()
 {
    let (x_id, y_id, third) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    let ids = [x_id, y_id];
    let (x, mut tap) = tapped(&ids, false);
    let y = Daemon::start(y_id, &settings_for(&ids), Arc::new(NoDial));
    let run = RunId::new("original-solutions/foundry", 192, 1).unwrap();
    // Each holds the other's factory records, so the two are level, and x also holds a row of a
    // third machine's whose owner it cannot read.
    let from_x = write_factory(&x, run_event(&run, "from x"));
    let from_y: Vec<FactoryRecord> = ["one", "two"]
        .into_iter()
        .map(|event| write_factory(&y, run_event(&run, event)))
        .collect();
    assert_eq!(
        lock(&y.store).apply_factory(&from_x, x_id).unwrap(),
        Applied::Stored
    );
    for record in &from_y {
        assert_eq!(
            lock(&x.store).apply_factory(record, y_id).unwrap(),
            Applied::Stored
        );
    }
    let of_third = FactoryRecord {
        owner: third,
        version: 7,
        body: run_event(&run, "from a third machine"),
    };
    assert_eq!(
        lock(&x.store).apply_factory(&of_third, third).unwrap(),
        Applied::Stored
    );
    spoil_owner(&x, third, of_third.version);
    // Each caught up on the other from zero before, so their hellos ask from the cursor.
    lock(&x.store).factory_caught_up(y_id, PROTOCOL).unwrap();
    lock(&y.store).factory_caught_up(x_id, PROTOCOL).unwrap();

    // x dials y through the test, which passes every message on and reads both ways.
    let mut x_end = loop {
        let (machine, conn) = dialed(&mut tap, Duration::from_secs(5)).await;
        if machine.id == y_id {
            break conn;
        }
    };
    let (mut y_end, theirs) = Conn::pair();
    let accepting = y.peers.clone();
    tokio::spawn(async move { accepting.accept(theirs).await });

    let text = timeout(OFFLINE_AFTER, x_end.recv.recv())
        .await
        .expect("x says hello first")
        .expect("the link is open");
    let hello: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(hello["type"], "hello", "{hello}");
    let told: BTreeMap<MachineId, u64> =
        serde_json::from_value(hello["factory_versions"].clone()).unwrap();
    y_end.send.send(text).await.expect("y's end is open");

    let mut sent_by_y = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        tokio::select! {
            Some(text) = x_end.recv.recv() => {
                y_end.send.send(text).await.expect("y's end is open");
            }
            Some(text) = y_end.recv.recv() => {
                sent_by_y.push(serde_json::from_str::<serde_json::Value>(&text).unwrap());
                x_end.send.send(text).await.expect("x's end is open");
            }
            () = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
    assert!(
        sent_by_y.iter().any(|m| m["type"] == "hello"),
        "y answered: {sent_by_y:?}"
    );
    assert!(
        y.peers.online().contains(&x_id) && x.peers.online().contains(&y_id),
        "the link stayed up"
    );
    assert_eq!(
        factory_records_in(&sent_by_y),
        [],
        "y sent x factory records it already holds"
    );
    assert_eq!(
        told,
        BTreeMap::from([(x_id, from_x.version), (y_id, from_y[1].version)]),
        "x's hello names the factory versions it holds"
    );
}

// --- the catch-up from zero on a link that first speaks protocol 8 ---

/// The protocol before `host_run` records.
const BEFORE_HOSTS: u16 = HOSTS_SINCE - 1;

/// A `host_run` record's body for `run`.
fn host_run(run: &RunId) -> FactoryBody {
    FactoryBody::HostRun(HostRun {
        run: run.clone(),
        generation: 1,
        body: HostRunBody::Vims(VimsRun {
            workspaces: vec![VimsWorkspace {
                role: WorkspaceRole::Build,
                source: "golden:sha256:aa".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                setup: vec!["npm ci".into()],
                attempts: [("create".to_owned(), 1)].into(),
                vims_id: Some("wsp_1".into()),
                session: None,
                model: None,
                effort: None,
                launch: None,
                sleep_starts: Default::default(),
                gate_source: None,
                provisions: None,
                gate_path: None,
                grant_connection: None,
                rederived: false,
                vcpu: None,
            }],
            excused: Vec::new(),
            turn_mode: Default::default(),
            placed_by: None,
        }),
    })
}

/// `peer`'s run events at versions 1 to `n`.
fn events_of(peer: MachineId, n: u64) -> Vec<FactoryRecord> {
    let run = RunId::new("original-solutions/foundry", 358, 1).unwrap();
    (1..=n)
        .map(|version| FactoryRecord {
            owner: peer,
            version,
            body: run_event(&run, &format!("step-{version}")),
        })
        .collect()
}

/// Stores `records`, each owned by `from`, in `daemon`'s store, as a link would have.
fn hold(daemon: &Daemon, from: MachineId, records: &[FactoryRecord]) {
    for record in records {
        assert_eq!(
            lock(&daemon.store).apply_factory(record, from).unwrap(),
            Applied::Stored
        );
    }
}

/// The factory version of `peer`'s that `hello` says its sender holds, so the one `peer` is
/// asked to send above: 0 when it names none.
fn asked_above(hello: &serde_json::Value, peer: MachineId) -> u64 {
    assert_eq!(hello["type"], "hello", "{hello}");
    hello["factory_versions"]
        .get(peer.to_string())
        .map_or(0, |version| version.as_u64().unwrap())
}

/// Opens a link to `daemon` as `peer` on protocol 8, saying that `peer` holds its own factory
/// records up to `newest`, and gives the daemon's hello with the link.
async fn link_as(daemon: &Daemon, peer: MachineId, newest: u64) -> (Conn, serde_json::Value) {
    let mut conn = raw_link(&daemon.peers);
    send(
        &conn,
        &hello_factory(PROTOCOL, peer, BTreeMap::new(), [(peer, newest)].into()),
    )
    .await;
    let hello = next(&mut conn).await.expect("the daemon's hello");
    (conn, hello)
}

/// Sends `records` on `conn` as one factory message on protocol 8, then keeps the link open for
/// a few seconds, so the daemon has taken them before the link drops.
async fn send_factory(conn: &mut Conn, records: &[FactoryRecord]) {
    send(
        conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: records.to_vec(),
        },
    )
    .await;
    messages_for(conn, Duration::from_secs(3)).await;
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_moves_from_protocol_7_to_8_receives_every_host_run_record_it_was_not_sent() {
    let fleet = Fleet::start(2);
    // b runs a protocol 7 build at first: the test speaks for it, and the daemon is cut off.
    fleet.cut(1);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let run = RunId::new("original-solutions/foundry", 358, 1).unwrap();
    let held_back = write_factory(a, host_run(&run));
    let later = write_factory(a, run_event(&run, "launched"));

    // On protocol 7 b is sent the run event and not the `host_run` record, and its build keeps
    // what it is sent: it now holds a's factory records up to a version above the one held back.
    let mut conn = raw_link(&a.peers);
    send(
        &conn,
        &hello_factory(BEFORE_HOSTS, b.id, BTreeMap::new(), BTreeMap::new()),
    )
    .await;
    let sent = factory_records_in(&messages_for(&mut conn, Duration::from_secs(5)).await);
    assert_eq!(sent, std::slice::from_ref(&later));
    hold(b, a.id, &sent);
    drop(conn);
    assert_eq!(
        lock(&b.store).factory_versions().unwrap()[&a.id],
        later.version
    );

    // b moves to protocol 8 and links with a again.
    let mut changes = b.peers.factory_changes();
    let before = *changes.borrow_and_update();
    fleet.heal(1);
    until(
        Duration::from_secs(20),
        "b holds the host_run record",
        || {
            lock(&b.store)
                .factory_since(a.id, 0, BATCH)
                .unwrap()
                .contains(&held_back)
        },
    )
    .await;
    assert_eq!(
        lock(&b.store).factory_since(a.id, 0, BATCH).unwrap(),
        [held_back, later]
    );

    // The record b already held is taken again and changes nothing: only the `host_run` record
    // was stored.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(*changes.borrow(), before.wrapping_add(1));
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_from_zero_cut_off_part_way_asks_from_zero_again_on_the_next_link() {
    let peer = MachineId::random();
    let mut fleet = Fleet::start_with(1, &[peer]);
    let theirs = events_of(peer, 4);
    // The daemon holds the peer's first three, as a link on protocol 7 left them.
    hold(&fleet.daemons[0], peer, &theirs[..3]);

    // The first link on protocol 8 asks from zero, and drops after two records.
    let (mut conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    send_factory(&mut conn, &theirs[..2]).await;
    drop(conn);

    // The next link asks from zero again, and drops after three.
    let (mut conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    send_factory(&mut conn, &theirs[..3]).await;
    drop(conn);

    // So does the first link after a restart.
    fleet.restart(0).await;
    let (_conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_from_zero_that_ran_to_its_end_asks_from_the_cursor_after() {
    let peer = MachineId::random();
    let mut fleet = Fleet::start_with(1, &[peer]);
    let theirs = events_of(peer, 4);
    hold(&fleet.daemons[0], peer, &theirs[..3]);

    // The first link on protocol 8 asks from zero, and the peer sends every record it holds.
    let (mut conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    send_factory(&mut conn, &theirs).await;
    drop(conn);
    assert_eq!(
        lock(&fleet.daemons[0].store).factory_versions().unwrap()[&peer],
        4
    );

    // The next link asks from the cursor.
    let (conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    drop(conn);

    // And so does the first link after a restart.
    fleet.restart(0).await;
    let (_conn, hello) = link_as(&fleet.daemons[0], peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 4, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_from_zero_sent_in_several_messages_ends_with_the_one_holding_the_end() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let theirs = events_of(peer, 6);

    // A first message short of the end the peer's hello named does not end the catch-up.
    let (mut conn, hello) = link_as(a, peer, 6).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    send_factory(&mut conn, &theirs[..3]).await;
    drop(conn);
    let (mut conn, hello) = link_as(a, peer, 6).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");

    // On one link, that message and then a second that holds the record at the end, with
    // another of the peer's after it, end it.
    send_factory(&mut conn, &theirs[..3]).await;
    let (end, after) = (theirs[5].clone(), theirs[4].clone());
    send_factory(&mut conn, &[theirs[3].clone(), end, after]).await;
    drop(conn);
    assert_eq!(lock(&a.store).factory_versions().unwrap()[&peer], 6);
    let (_conn, hello) = link_as(a, peer, 6).await;
    assert_eq!(asked_above(&hello, peer), 6, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn a_peer_whose_hello_names_no_factory_record_of_its_own_is_asked_from_zero_again() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    hold(a, peer, &events_of(peer, 2));

    // A peer whose hello names none of its own, as one whose store it cannot read says it, is
    // sent for everything, and no catch-up of it can be seen to run to its end.
    let mut conn = raw_link(&a.peers);
    send(
        &conn,
        &hello_factory(PROTOCOL, peer, BTreeMap::new(), BTreeMap::new()),
    )
    .await;
    let hello = next(&mut conn).await.expect("the daemon's hello");
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    send_factory(&mut conn, &events_of(peer, 2)).await;
    drop(conn);

    let (_conn, hello) = link_as(a, peer, 0).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
}

/// The next link the daemon dials to `peer`, and the hello it says first on it.
async fn dialed_hello(
    tap: &mut mpsc::UnboundedReceiver<(Machine, Conn)>,
    peer: MachineId,
) -> (Conn, serde_json::Value) {
    loop {
        let (machine, mut conn) = dialed(tap, Duration::from_secs(60)).await;
        if machine.id == peer {
            let hello = next(&mut conn).await.expect("the dialer says hello first");
            return (conn, hello);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_dialing_end_asks_from_zero_unless_the_last_link_to_the_peer_spoke_below_8_until_a_catch_up_ends()
 {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let (daemon, mut tap) = tapped(&[me, peer], false);
    let theirs = events_of(peer, 4);
    hold(&daemon, peer, &theirs[..3]);
    let answer = |protocol: u16| {
        let newest = if protocol >= HOSTS_SINCE { 4 } else { 3 };
        hello_factory(protocol, peer, BTreeMap::new(), [(peer, newest)].into())
    };

    // The dialer says hello before it hears the peer's protocol. No link to the peer has been
    // noted, so the first asks from zero, whether or not the peer ever dials this machine.
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    // The peer is still on 7, so the link catches up nothing, and the next asks from the cursor:
    // a peer on an older build is not sent for everything on each link.
    send(&conn, &answer(BEFORE_HOSTS)).await;
    messages_for(&mut conn, Duration::from_secs(3)).await;
    drop(conn);
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 3, "{hello}");

    // That link speaks 8, but it asked from the cursor: even its record at the end the peer
    // named does not end a catch-up, so the next link asks from zero.
    send(&conn, &answer(PROTOCOL)).await;
    send_factory(&mut conn, &theirs[3..]).await;
    drop(conn);
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");

    // Cut off part way, it asks from zero again.
    send(&conn, &answer(PROTOCOL)).await;
    send_factory(&mut conn, &theirs[..2]).await;
    drop(conn);
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");

    // The peer goes back to 7: the next link asks from the cursor, and the one after a link on 8
    // from zero again.
    send(&conn, &answer(BEFORE_HOSTS)).await;
    messages_for(&mut conn, Duration::from_secs(3)).await;
    drop(conn);
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    send(&conn, &answer(PROTOCOL)).await;
    messages_for(&mut conn, Duration::from_secs(3)).await;
    drop(conn);
    let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");

    // That one runs to its end, so the next asks from the cursor.
    send(&conn, &answer(PROTOCOL)).await;
    send_factory(&mut conn, &theirs).await;
    drop(conn);
    let (_conn, hello) = dialed_hello(&mut tap, peer).await;
    assert_eq!(asked_above(&hello, peer), 4, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn a_link_is_open_once_its_hello_is_said_while_noting_its_protocol_waits_on_the_store() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    // Another connection holds the store's write lock, so noting the link's protocol waits.
    let busy = rusqlite::Connection::open(&a.db).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    let hello = next(&mut conn).await.expect("the daemon's hello");
    assert_eq!(hello["type"], "hello", "{hello}");
    // A peer that has the hello may be sent to at once: an edit sent to it now finds the link.
    assert!(
        a.peers.linked().contains(&peer),
        "not linked after the hello"
    );
    busy.execute_batch("COMMIT").unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_accepting_end_on_a_link_before_protocol_8_asks_from_the_cursor() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    hold(a, peer, &events_of(peer, 3));

    for _ in 0..2 {
        let mut conn = raw_link(&a.peers);
        send(
            &conn,
            &hello_factory(BEFORE_HOSTS, peer, BTreeMap::new(), [(peer, 3)].into()),
        )
        .await;
        let hello = next(&mut conn).await.expect("the daemon's hello");
        assert_eq!(asked_above(&hello, peer), 3, "{hello}");
        messages_for(&mut conn, Duration::from_secs(3)).await;
        drop(conn);
    }

    // The first link on 8 after them asks from zero: the accepting end goes by the link's own
    // protocol, not the last one noted.
    let (_conn, hello) = link_as(a, peer, 3).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn a_record_of_another_owners_at_the_end_does_not_end_a_factory_catch_up_from_zero() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let theirs = events_of(peer, 4);
    hold(a, peer, &theirs[..3]);

    // A record the peer does not own is refused, and the link goes on, but it is not the
    // peer's record at the end its hello named.
    let (mut conn, hello) = link_as(a, peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    let others = FactoryRecord {
        owner: MachineId::random(),
        ..theirs[3].clone()
    };
    send_factory(&mut conn, &[theirs[0].clone(), others]).await;
    drop(conn);

    let (_conn, hello) = link_as(a, peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
}

#[tokio::test(start_paused = true)]
async fn while_the_catch_up_state_cannot_be_read_a_hello_asks_from_the_cursor() {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    hold(a, peer, &events_of(peer, 3));
    rusqlite::Connection::open(&a.db)
        .unwrap()
        .execute_batch("DROP TABLE factory_catch_up")
        .unwrap();

    // The store cannot say whether the peer was caught up, so the hello asks from the cursor
    // rather than for everything, on each link.
    for _ in 0..2 {
        let (conn, hello) = link_as(a, peer, 3).await;
        assert_eq!(asked_above(&hello, peer), 3, "{hello}");
        drop(conn);
    }
}

#[tokio::test(start_paused = true)]
async fn a_factory_catch_up_from_zero_whose_end_comes_in_a_message_the_store_refuses_asks_from_zero_again()
 {
    let peer = MachineId::random();
    let fleet = Fleet::start_with(1, &[peer]);
    let a = &fleet.daemons[0];
    let theirs = events_of(peer, 4);
    hold(a, peer, &theirs[..3]);

    // The store holds versions only up to i64::MAX, so the first record is refused, and the one
    // at the end the peer named, which comes after it in the same message, is not taken.
    let (mut conn, hello) = link_as(a, peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    let refused = FactoryRecord {
        version: u64::MAX,
        ..theirs[0].clone()
    };
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![refused, theirs[3].clone()],
        },
    )
    .await;
    assert!(
        !keep_talking(&mut conn, RETRY_REFUSED + OFFLINE_AFTER).await,
        "the link ends to ask again"
    );

    let (_conn, hello) = link_as(a, peer, 4).await;
    assert_eq!(asked_above(&hello, peer), 0, "{hello}");
}

// --- why a peer is offline ---

/// A dialer whose every dial never finishes.
struct Hang;

impl Dialer for Hang {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        Box::pin(futures::future::pending())
    }
}

/// The last trouble `daemon` noted with `peer`, as its reason, or `None`.
fn why(daemon: &Daemon, peer: MachineId) -> Option<String> {
    daemon.peers.trouble(peer).map(|trouble| trouble.why)
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_cannot_be_dialed_says_why() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let daemon = Daemon::start(me, &settings_for(&[me, peer]), Arc::new(NoDial));

    until(Duration::from_secs(3), "a reason", || {
        why(&daemon, peer).is_some()
    })
    .await;
    let trouble = daemon.peers.trouble(peer).unwrap();
    assert!(
        trouble.why.contains("this daemon dials no one"),
        "{}",
        trouble.why
    );
    assert!(trouble.ago <= Duration::from_secs(2), "{:?}", trouble.ago);
}

#[tokio::test(start_paused = true)]
async fn a_dial_that_never_finishes_says_it_had_no_answer() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let (daemon, _tap) = tapped(&[me, peer], true);

    until(Duration::from_secs(7), "a reason", || {
        why(&daemon, peer).is_some()
    })
    .await;
    assert_eq!(why(&daemon, peer).unwrap(), "no answer within 5 s");
}

#[tokio::test(start_paused = true)]
async fn a_dialed_peer_that_goes_silent_says_so() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    let (daemon, mut tap) = tapped(&[me, peer], false);

    let (_, mut conn) = dialed(&mut tap, Duration::from_secs(5)).await;
    next(&mut conn).await.expect("the dialer says hello first");
    send(&conn, &hello(PROTOCOL, peer)).await;
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: Vec::new(),
        },
    )
    .await;
    until(Duration::from_secs(3), "online", || {
        daemon.peers.online().contains(&peer)
    })
    .await;
    assert_eq!(why(&daemon, peer), None, "no trouble while it talks");

    // It goes silent but keeps the link open.
    until(OFFLINE_AFTER * 2, "a reason", || {
        why(&daemon, peer).is_some()
    })
    .await;
    assert_eq!(why(&daemon, peer).unwrap(), "it sent nothing for 15 s");
    drop(conn);
}

#[tokio::test(start_paused = true)]
async fn a_dialed_address_that_answers_as_another_machine_says_so() {
    let (me, wanted, other) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    let (daemon, mut tap) = tapped(&[me, wanted, other], false);

    loop {
        let (machine, mut conn) = dialed(&mut tap, Duration::from_secs(5)).await;
        if machine.id != wanted {
            continue;
        }
        next(&mut conn).await.expect("the dialer says hello first");
        send(&conn, &hello(PROTOCOL, other)).await;
        assert_eq!(next(&mut conn).await, None, "closed with nothing sent");
        break;
    }
    let reason = why(&daemon, wanted).expect("a reason");
    assert!(reason.contains("answered as another machine"), "{reason}");
    assert!(reason.contains(&other.to_string()), "{reason}");
}

#[tokio::test(start_paused = true)]
async fn a_peer_whose_record_is_refused_says_why_at_once() {
    let (me, peer) = (MachineId::random(), MachineId::random());
    // Its own dials never finish, so for 5 s nothing but the refusal is noted.
    let a = &Daemon::start(me, &settings_for(&[me, peer]), Arc::new(Hang));

    let mut conn = raw_link(&a.peers);
    send(&conn, &hello(PROTOCOL, peer)).await;
    next(&mut conn).await.expect("a hello back");
    // The store holds versions only up to i64::MAX, so this record cannot be stored.
    send(
        &conn,
        &PeerMessage::Records {
            protocol: PROTOCOL,
            records: vec![workspace(WorkspaceId::random(), false)(peer, u64::MAX)],
        },
    )
    .await;

    until(Duration::from_secs(3), "a reason", || {
        why(a, peer).is_some()
    })
    .await;
    let reason = why(a, peer).unwrap();
    assert!(
        reason.starts_with("this machine refused its records"),
        "{reason}"
    );
}

#[tokio::test(start_paused = true)]
async fn checking_a_peer_dials_it_now_and_says_whether_it_answered() {
    let (me, peer, stranger) = (
        MachineId::random(),
        MachineId::random(),
        MachineId::random(),
    );
    let refusing = Daemon::start(me, &settings_for(&[me, peer]), Arc::new(NoDial));
    match refusing.peers.check(peer).await {
        Check::Unreached(reason) => {
            assert!(reason.contains("this daemon dials no one"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        why(&refusing, peer)
            .unwrap()
            .contains("this daemon dials no one"),
        "a failed check is noted as the latest trouble"
    );
    assert_eq!(refusing.peers.check(stranger).await, Check::NotListed);

    let (answering, mut tap) = tapped(&[me, peer], false);
    // The dial loop's own dial goes first; the check makes one more.
    dialed(&mut tap, Duration::from_secs(5)).await;
    assert_eq!(answering.peers.check(peer).await, Check::Reached);
    let (machine, _) = dialed(&mut tap, Duration::from_secs(1)).await;
    assert_eq!(machine.id, peer, "the check dialed the peer");
}

mod host_sessions {
    use foundry_proto::factory::{
        HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
    };
    use foundry_proto::ids::{ProjectId, SessionId};
    use foundry_proto::messages::HOST_SESSIONS_SINCE;

    use super::*;

    const BEFORE_SESSIONS: u16 = HOST_SESSIONS_SINCE - 1;

    fn session(owner: MachineId) -> HostSession {
        HostSession {
            session: SessionId::random(),
            generation: 1,
            owner,
            workspace: WorkspaceId::random(),
            project: ProjectId::random(),
            task: SessionTask::Manual,
            state: SessionState::Working,
            since: None,
            offset: 120,
            prompts: 1,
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
        }
    }

    fn manual(owner: MachineId) -> ManualWorkspace {
        ManualWorkspace {
            workspace: WorkspaceId::random(),
            owner,
            vims_id: Some("wsp_9".into()),
            name: "foundry-manual-cd34".into(),
            project: ProjectId::random(),
            branch: "tom/relay-check".into(),
            source: "tpl_foundry@sha256:aa".into(),
            vcpu: Some(4),
            power: Power::Running,
            created: None,
            setup_failed: false,
            removal_asked: false,
            removed: false,
        }
    }

    async fn link_on(
        daemon: &Daemon,
        peer: MachineId,
        protocol: u16,
        newest: u64,
    ) -> (Conn, serde_json::Value) {
        let mut conn = raw_link(&daemon.peers);
        send(
            &conn,
            &hello_factory(protocol, peer, BTreeMap::new(), [(peer, newest)].into()),
        )
        .await;
        let hello = next(&mut conn).await.expect("the daemon's hello");
        (conn, hello)
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_first_speaks_host_sessions_since_receives_every_session_record_it_was_not_sent()
     {
        let fleet = Fleet::start(2);
        fleet.cut(1);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let run = RunId::new("original-solutions/foundry", 785, 1).unwrap();
        let held_session = write_factory(a, FactoryBody::HostSession(session(a.id)));
        let held_workspace = write_factory(a, FactoryBody::ManualWorkspace(manual(a.id)));
        let later = write_factory(a, run_event(&run, "launched"));

        let mut conn = raw_link(&a.peers);
        send(
            &conn,
            &hello_factory(BEFORE_SESSIONS, b.id, BTreeMap::new(), BTreeMap::new()),
        )
        .await;
        let sent = factory_records_in(&messages_for(&mut conn, Duration::from_secs(5)).await);
        assert_eq!(sent, std::slice::from_ref(&later));
        hold(b, a.id, &sent);
        drop(conn);
        lock(&b.store)
            .factory_caught_up(a.id, BEFORE_SESSIONS)
            .unwrap();

        fleet.heal(1);
        until(
            Duration::from_secs(20),
            "b holds the host_session and host_workspace records",
            || {
                let held = lock(&b.store).factory_since(a.id, 0, BATCH).unwrap();
                held.contains(&held_session) && held.contains(&held_workspace)
            },
        )
        .await;
        assert_eq!(
            lock(&b.store).factory_since(a.id, 0, BATCH).unwrap(),
            [held_session, held_workspace, later]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepting_end_caught_up_below_host_sessions_since_asks_from_zero_once_on_a_link_at_it()
     {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let theirs = events_of(peer, 4);
        hold(a, peer, &theirs[..3]);
        lock(&a.store)
            .factory_caught_up(peer, BEFORE_SESSIONS)
            .unwrap();

        let (conn, hello) = link_on(a, peer, BEFORE_SESSIONS, 3).await;
        assert_eq!(asked_above(&hello, peer), 3, "{hello}");
        drop(conn);

        let (mut conn, hello) = link_on(a, peer, HOST_SESSIONS_SINCE, 4).await;
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
        send_factory(&mut conn, &theirs).await;
        drop(conn);

        let (conn, hello) = link_on(a, peer, HOST_SESSIONS_SINCE, 4).await;
        assert_eq!(asked_above(&hello, peer), 4, "{hello}");
        drop(conn);
        let (_conn, hello) = link_on(a, peer, BEFORE_SESSIONS, 4).await;
        assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepting_end_never_caught_up_asks_from_zero_on_a_link_below_host_sessions_since() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        hold(a, peer, &events_of(peer, 3));

        let (_conn, hello) = link_on(a, peer, BEFORE_SESSIONS, 3).await;
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_asks_from_zero_once_its_last_link_spoke_host_sessions_since() {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        let theirs = events_of(peer, 4);
        hold(&daemon, peer, &theirs[..3]);
        lock(&daemon.store)
            .factory_caught_up(peer, BEFORE_SESSIONS)
            .unwrap();
        let answer = |protocol: u16, newest: u64| {
            hello_factory(protocol, peer, BTreeMap::new(), [(peer, newest)].into())
        };

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, peer), 3, "{hello}");
        send(&conn, &answer(HOST_SESSIONS_SINCE, 4)).await;
        send_factory(&mut conn, &theirs[3..]).await;
        drop(conn);

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
        send(&conn, &answer(HOST_SESSIONS_SINCE, 4)).await;
        send_factory(&mut conn, &theirs).await;
        drop(conn);

        let (_conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_names_its_newest_record_the_last_link_to_the_peer_carried() {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        let run = RunId::new("original-solutions/foundry", 785, 1).unwrap();
        let carried = write_factory(&daemon, run_event(&run, "launched"));
        let held_back = write_factory(&daemon, FactoryBody::HostSession(session(me)));
        lock(&daemon.store)
            .note_factory_link(peer, BEFORE_SESSIONS)
            .unwrap();
        let answer =
            |protocol: u16| hello_factory(protocol, peer, BTreeMap::new(), BTreeMap::new());

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, me), carried.version, "{hello}");
        send(&conn, &answer(HOST_SESSIONS_SINCE)).await;
        messages_for(&mut conn, Duration::from_secs(3)).await;
        drop(conn);

        let (_conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, me), held_back.version, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_whose_peer_went_back_below_host_sessions_since_names_its_carried_record_on_the_next_link()
     {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        let run = RunId::new("original-solutions/foundry", 785, 1).unwrap();
        let carried = write_factory(&daemon, run_event(&run, "launched"));
        let held_back = write_factory(&daemon, FactoryBody::HostSession(session(me)));
        lock(&daemon.store)
            .note_factory_link(peer, HOST_SESSIONS_SINCE)
            .unwrap();
        let answer =
            |protocol: u16| hello_factory(protocol, peer, BTreeMap::new(), BTreeMap::new());

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, me), held_back.version, "{hello}");
        send(&conn, &answer(BEFORE_SESSIONS)).await;
        let sent = factory_records_in(&messages_for(&mut conn, Duration::from_secs(3)).await);
        assert_eq!(sent, std::slice::from_ref(&carried));
        drop(conn);

        let (_conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, me), carried.version, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_with_no_link_noted_names_its_newest_record_of_any_kind() {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        let run = RunId::new("original-solutions/foundry", 785, 1).unwrap();
        write_factory(&daemon, run_event(&run, "launched"));
        let held_back = write_factory(&daemon, FactoryBody::HostSession(session(me)));

        let (_conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(asked_above(&hello, me), held_back.version, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepting_end_names_its_newest_record_the_link_carries() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let run = RunId::new("original-solutions/foundry", 785, 1).unwrap();
        let carried = write_factory(a, run_event(&run, "launched"));
        let held_back = write_factory(a, FactoryBody::ManualWorkspace(manual(a.id)));

        let (conn, hello) = link_on(a, peer, BEFORE_SESSIONS, 0).await;
        assert_eq!(asked_above(&hello, a.id), carried.version, "{hello}");
        drop(conn);
        let (_conn, hello) = link_on(a, peer, HOST_SESSIONS_SINCE, 0).await;
        assert_eq!(asked_above(&hello, a.id), held_back.version, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_record_from_a_machine_that_is_not_its_owner_is_refused() {
        let liar = MachineId::random();
        let fleet = Fleet::start_with(2, &[liar]);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let relayed = FactoryRecord {
            owner: b.id,
            version: 1,
            body: FactoryBody::HostSession(session(b.id)),
        };
        let naming_b = FactoryRecord {
            owner: liar,
            version: 1,
            body: FactoryBody::HostSession(session(b.id)),
        };
        let relayed_workspace = FactoryRecord {
            owner: b.id,
            version: 2,
            body: FactoryBody::ManualWorkspace(manual(b.id)),
        };
        let own = manual(liar);
        let own_record = FactoryRecord {
            owner: liar,
            version: 2,
            body: FactoryBody::ManualWorkspace(own.clone()),
        };

        let mut conn = raw_link(&a.peers);
        send(&conn, &hello(PROTOCOL, liar)).await;
        next(&mut conn).await.expect("a hello back");
        send(
            &conn,
            &PeerMessage::FactoryRecords {
                protocol: PROTOCOL,
                records: vec![relayed, naming_b, relayed_workspace, own_record],
            },
        )
        .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(lock(&a.store).host_sessions().unwrap().is_empty());
        assert_eq!(lock(&a.store).manual_workspaces().unwrap(), [own]);
        assert_eq!(
            lock(&a.store).factory_versions().unwrap(),
            BTreeMap::from([(liar, 2)])
        );
    }
}

mod newer_kinds {
    use foundry_proto::factory::RunAnswerRecord;
    use foundry_proto::messages::{NEWER_KINDS_SINCE, NewerKinds, RUN_ANSWER_SINCE};

    use super::*;

    const BEFORE_ANSWERS: u16 = RUN_ANSWER_SINCE - 1;
    const OLDER: u16 = NEWER_KINDS_SINCE - 1;

    fn answer(issue: u64) -> FactoryBody {
        FactoryBody::RunAnswer(RunAnswerRecord {
            run: RunId::new("original-solutions/foundry", issue, 1).unwrap(),
            generation: 1,
            answers: Vec::new(),
            logins: Vec::new(),
            posted: None,
            resumed: false,
            failed: None,
        })
    }

    fn event(step: u64) -> FactoryBody {
        let run = RunId::new("original-solutions/foundry", 358, 1).unwrap();
        run_event(&run, &format!("step-{step}"))
    }

    fn by(owner: MachineId, version: u64, body: FactoryBody) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body,
        }
    }

    fn asking(
        protocol: u16,
        peer: MachineId,
        held: BTreeMap<MachineId, u64>,
        asked: Option<NewerKinds>,
    ) -> PeerMessage {
        PeerMessage::Hello {
            protocol,
            machine: peer,
            versions: BTreeMap::new(),
            factory_versions: held,
            newer_kinds: asked,
        }
    }

    async fn link(daemon: &Daemon, hello: &PeerMessage) -> (Conn, serde_json::Value) {
        let mut conn = raw_link(&daemon.peers);
        send(&conn, hello).await;
        let hello = next(&mut conn).await.expect("the daemon's hello");
        (conn, hello)
    }

    fn messages_of_none(messages: &[serde_json::Value]) -> usize {
        messages
            .iter()
            .filter(|m| m["type"] == "factory_records" && m["records"] == serde_json::json!([]))
            .count()
    }

    fn asked_newer(done: u16, held: u64) -> serde_json::Value {
        serde_json::json!({ "done": done, "held": held })
    }

    fn done(daemon: &Daemon, peer: MachineId) -> Option<u16> {
        lock(&daemon.store).factory_catch_up(peer).unwrap().done
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_caught_up_before_a_kind_is_sent_only_that_kind_below_the_version_it_holds() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        write_factory(a, event(1));
        let newer = write_factory(a, answer(2));
        let mut held = 0;
        for step in 3..=(BATCH as u64 + 50) {
            held = write_factory(a, event(step)).version;
        }
        let above = [write_factory(a, event(9_001)), write_factory(a, answer(3))];

        for versions in [BTreeMap::new(), BTreeMap::from([(a.id, held)])] {
            let asked = NewerKinds {
                done: BEFORE_ANSWERS,
                held,
            };
            let (mut conn, _) = link(a, &asking(PROTOCOL, peer, versions, Some(asked))).await;
            let messages = messages_for(&mut conn, Duration::from_secs(10)).await;
            assert_eq!(
                factory_records_in(&messages),
                [above[0].clone(), above[1].clone(), newer.clone()]
            );
            assert_eq!(messages_of_none(&messages), 1);
            let last = messages
                .iter()
                .rfind(|m| m["type"] == "factory_records")
                .unwrap();
            assert_eq!(last["records"], serde_json::json!([]));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_record_written_while_newer_kinds_are_sent_again_goes_before_the_rest_of_them() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let again = 3 * BATCH as u64;
        for issue in 1..=again {
            write_factory(a, answer(issue));
        }
        let held = write_factory(a, event(1)).version;

        let asked = NewerKinds {
            done: BEFORE_ANSWERS,
            held,
        };
        let (mut conn, _) = link(a, &asking(PROTOCOL, peer, BTreeMap::new(), Some(asked))).await;
        let first = loop {
            let message = next(&mut conn).await.expect("the link stays open");
            if message["type"] == "factory_records" {
                break message;
            }
        };
        let written = write_factory(a, event(2));
        let rest = messages_for(&mut conn, Duration::from_secs(20)).await;

        let mut sent = factory_records_in(&[first]);
        assert!(sent.len() < again as usize, "{}", sent.len());
        let before = sent.len();
        sent.extend(factory_records_in(&rest));
        assert_eq!(sent[before], written);
        sent.remove(before);
        let versions: Vec<u64> = sent.iter().map(|record| record.version).collect();
        assert_eq!(versions, (1..=again).collect::<Vec<_>>());
        assert_eq!(messages_of_none(&rest), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_with_no_record_of_the_newer_kinds_still_ends_the_catch_up() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        write_factory(a, answer(1));
        let held = write_factory(a, event(2)).version;

        let asked = NewerKinds {
            done: RUN_ANSWER_SINCE,
            held,
        };
        let (mut conn, _) = link(a, &asking(PROTOCOL, peer, BTreeMap::new(), Some(asked))).await;
        let messages = messages_for(&mut conn, Duration::from_secs(5)).await;
        assert_eq!(factory_records_in(&messages), []);
        assert_eq!(messages_of_none(&messages), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_below_newer_kinds_since_or_that_names_none_is_sent_records_as_before() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let all = [
            write_factory(a, event(1)),
            write_factory(a, answer(2)),
            write_factory(a, event(3)),
        ];
        let asked = NewerKinds {
            done: BEFORE_ANSWERS,
            held: 3,
        };

        for (protocol, asked) in [(OLDER, Some(asked)), (OLDER, None), (PROTOCOL, None)] {
            for held in [0, 2] {
                let versions = BTreeMap::from([(a.id, held)]);
                let (mut conn, _) = link(a, &asking(protocol, peer, versions, asked)).await;
                let messages = messages_for(&mut conn, Duration::from_secs(5)).await;
                assert_eq!(factory_records_in(&messages), all[held as usize..]);
                assert_eq!(messages_of_none(&messages), 0, "{protocol} {asked:?}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepting_end_asks_only_for_newer_kinds_until_a_message_of_no_records_ends_it() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let held = [by(peer, 1, event(1)), by(peer, 3, event(3))];
        hold(a, peer, &held);
        lock(&a.store)
            .factory_caught_up(peer, BEFORE_ANSWERS)
            .unwrap();
        let (missed, written) = (by(peer, 2, answer(2)), by(peer, 4, event(4)));

        let (mut conn, hello) = link_as(a, peer, 3).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 3));
        send_factory(&mut conn, std::slice::from_ref(&written)).await;
        assert!(
            lock(&a.store)
                .factory_since(peer, 0, BATCH)
                .unwrap()
                .contains(&written)
        );
        drop(conn);
        assert_eq!(done(a, peer), Some(BEFORE_ANSWERS));

        let (mut conn, hello) = link_as(a, peer, 4).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 4));
        send_factory(&mut conn, std::slice::from_ref(&missed)).await;
        assert_eq!(done(a, peer), Some(BEFORE_ANSWERS));
        send_factory(&mut conn, &[]).await;
        assert_eq!(done(a, peer), Some(PROTOCOL));
        drop(conn);
        let [one, three] = held;
        assert_eq!(
            lock(&a.store).factory_since(peer, 0, BATCH).unwrap(),
            [one, missed, three, written]
        );

        let (_conn, hello) = link_as(a, peer, 4).await;
        assert_eq!(hello.get("newer_kinds"), None, "{hello}");
        assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_catch_up_whose_link_refused_a_factory_message_is_asked_for_again() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        hold(a, peer, &events_of(peer, 3));
        lock(&a.store)
            .factory_caught_up(peer, BEFORE_ANSWERS)
            .unwrap();

        let (mut conn, _) = link_as(a, peer, 3).await;
        let unreadable = serde_json::json!({
            "type": "factory_records", "protocol": PROTOCOL, "records": [{ "kind": "run_answer" }],
        });
        conn.send.send(unreadable.to_string()).await.unwrap();
        send_factory(&mut conn, &[]).await;
        drop(conn);

        let (_conn, hello) = link_as(a, peer, 3).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepting_end_asks_a_peer_below_newer_kinds_since_for_every_record_as_before() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        hold(a, peer, &events_of(peer, 3));
        lock(&a.store)
            .factory_caught_up(peer, BEFORE_ANSWERS)
            .unwrap();

        let older = hello_factory(OLDER, peer, BTreeMap::new(), [(peer, 3)].into());
        let (mut conn, hello) = link(a, &older).await;
        assert_eq!(hello.get("newer_kinds"), None, "{hello}");
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
        send_factory(&mut conn, &[]).await;
        assert_eq!(done(a, peer), Some(BEFORE_ANSWERS));
        send_factory(&mut conn, &events_of(peer, 3)).await;
        assert_eq!(done(a, peer), Some(OLDER));
    }

    #[tokio::test(start_paused = true)]
    async fn an_end_with_no_catch_up_noted_asks_for_every_record_and_names_no_newer_kinds() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        hold(a, peer, &events_of(peer, 3));

        let (mut conn, hello) = link_as(a, peer, 3).await;
        assert_eq!(hello.get("newer_kinds"), None, "{hello}");
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
        send_factory(&mut conn, &[]).await;
        assert_eq!(done(a, peer), None);
        send_factory(&mut conn, &events_of(peer, 3)).await;
        assert_eq!(done(a, peer), Some(PROTOCOL));
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_asks_only_for_newer_kinds_until_a_message_of_no_records_ends_it() {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        hold(&daemon, peer, &events_of(peer, 3));
        lock(&daemon.store)
            .factory_caught_up(peer, BEFORE_ANSWERS)
            .unwrap();
        let reply = hello_factory(PROTOCOL, peer, BTreeMap::new(), [(peer, 4)].into());

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 3));
        send(&conn, &reply).await;
        send_factory(&mut conn, &[by(peer, 4, event(4))]).await;
        drop(conn);
        assert_eq!(done(&daemon, peer), Some(BEFORE_ANSWERS));

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 4));
        send(&conn, &reply).await;
        send_factory(&mut conn, &[]).await;
        drop(conn);

        let (_conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(hello.get("newer_kinds"), None, "{hello}");
        assert_eq!(asked_above(&hello, peer), 4, "{hello}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dialing_end_asks_a_peer_below_newer_kinds_since_for_every_record_as_before() {
        let (me, peer) = (MachineId::random(), MachineId::random());
        let (daemon, mut tap) = tapped(&[me, peer], false);
        hold(&daemon, peer, &events_of(peer, 3));
        lock(&daemon.store)
            .factory_caught_up(peer, BEFORE_ANSWERS)
            .unwrap();
        lock(&daemon.store).note_factory_link(peer, OLDER).unwrap();
        let reply = hello_factory(OLDER, peer, BTreeMap::new(), [(peer, 3)].into());

        let (mut conn, hello) = dialed_hello(&mut tap, peer).await;
        assert_eq!(hello["newer_kinds"], asked_newer(BEFORE_ANSWERS, 3));
        assert_eq!(asked_above(&hello, peer), 0, "{hello}");
        send(&conn, &reply).await;
        send_factory(&mut conn, &[]).await;
        assert_eq!(done(&daemon, peer), Some(BEFORE_ANSWERS));
        send_factory(&mut conn, &events_of(peer, 3)).await;
        assert_eq!(done(&daemon, peer), Some(OLDER));
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_updates_receives_the_newer_kind_and_notes_the_catch_up_done() {
        let fleet = Fleet::start(2);
        fleet.cut(1);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let newer = write_factory(a, answer(1));
        let held: Vec<_> = (2..=40).map(|step| write_factory(a, event(step))).collect();
        hold(b, a.id, &held);
        for (daemon, peer) in [(a, b.id), (b, a.id)] {
            lock(&daemon.store)
                .factory_caught_up(peer, BEFORE_ANSWERS)
                .unwrap();
        }

        fleet.heal(1);
        until(Duration::from_secs(20), "both ends are caught up", || {
            done(b, a.id) == Some(PROTOCOL) && done(a, b.id) == Some(PROTOCOL)
        })
        .await;
        let records = lock(&b.store).factory_since(a.id, 0, BATCH).unwrap();
        assert_eq!(records[0], newer);
        assert_eq!(records[1..], held);
    }
}

mod messages_in_pieces {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn after_pieces_it_cannot_read_a_link_takes_nothing_more_and_the_peer_shows_offline() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let a = &fleet.daemons[0];
        let mut conn = raw_link(&a.peers);
        send(&conn, &hello(PROTOCOL, peer)).await;
        next(&mut conn).await.expect("a hello back");
        assert!(keep_talking(&mut conn, Duration::from_secs(2)).await);
        assert!(a.peers.online().contains(&peer));

        until(Duration::from_secs(5), "the latest dial is noted", || {
            a.peers
                .trouble(peer)
                .is_some_and(|dial| dial.ago < Duration::from_millis(500))
        })
        .await;
        send(&conn, &piece(b"not deflated", true)).await;
        until(Duration::from_secs(5), "the refusal is noted", || {
            a.peers
                .trouble(peer)
                .is_some_and(|trouble| trouble.why.contains("in pieces"))
        })
        .await;
        send(
            &conn,
            &PeerMessage::Records {
                protocol: PROTOCOL,
                records: vec![workspace(WorkspaceId::random(), false)(peer, 2)],
            },
        )
        .await;

        assert!(
            keep_talking(&mut conn, OFFLINE_AFTER * 2).await,
            "the link stays open"
        );
        assert_eq!(a.held(|record| record.owner() == peer), None);
        assert!(!a.peers.online().contains(&peer));
        assert!(
            !keep_talking(&mut conn, RETRY_REFUSED).await,
            "the refusing link ends"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_whose_pieces_never_end_after_an_unreadable_one_does_not_hold_a_link_open() {
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let mut conn = raw_link(&fleet.daemons[0].peers);
        send(&conn, &hello(PROTOCOL, peer)).await;
        next(&mut conn).await.expect("a hello back");
        let unreadable = format!(r#"{{"type":"piece","protocol":{PROTOCOL},"bytes":"0"}}"#);
        conn.send.send(unreadable).await.unwrap();

        let start = Instant::now();
        while conn
            .send
            .send(serde_json::to_string(&piece(b"more", false)).unwrap())
            .await
            .is_ok()
        {
            assert!(
                start.elapsed() < RETRY_REFUSED + OFFLINE_AFTER,
                "the link stays open"
            );
            while conn.recv.try_recv().is_ok() {}
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert!(start.elapsed() >= RETRY_REFUSED);
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_closed_for_silence_is_a_warning_that_names_the_peer() {
        let logged = Logged::everywhere();
        let peer = MachineId::random();
        let fleet = Fleet::start_with(1, &[peer]);
        let mut conn = raw_link(&fleet.daemons[0].peers);
        send(&conn, &hello(PROTOCOL, peer)).await;
        while conn.recv.recv().await.is_some() {}

        let text = logged.text();
        assert!(
            text.lines().any(|line| line.contains("WARN")
                && line.contains(&format!("a link to {peer} closed: silent for"))),
            "no warning names {peer}"
        );
    }
}
