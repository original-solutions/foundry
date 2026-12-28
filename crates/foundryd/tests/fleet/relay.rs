//! Fleet tests of a terminal opened through another machine: machine A's terminal socket
//! carries a terminal machine B owns over a relay link from A to B.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, TerminalId, WorkspaceId};
use foundry_proto::messages::{PROTOCOL, PeerMessage, TerminalSize};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::Machine;
use foundryd::api::{self, Api};
use foundryd::join::{KeyedDialer, Keys};
use foundryd::secrets::FileSecrets;
use foundryd::sessions::{self, Sessions};
use foundryd::store::Store;
use foundryd::sync::relay::{Closed, Event, RelayError, Remote};
use foundryd::sync::{Conn, Dialer, OFFLINE_AFTER, Peers};
use foundryd::terminals::{Snapshot, Terminals};
use foundryd::workspaces::Workspaces;
use futures::future::BoxFuture;
use futures::{SinkExt as _, StreamExt as _};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::*;

const WAIT: Duration = Duration::from_secs(20);

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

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
        "{} is not built: run `cargo test --workspace`",
        path.display()
    );
    path
}

/// One machine's terminals, under a data directory short enough for a socket path. Dropping
/// it closes every holder left there, so no test leaves a process behind.
struct Held {
    terminals: Arc<Terminals>,
    data: TempDir,
    cwd: TempDir,
}

impl Held {
    fn new(me: MachineId, store: Arc<Mutex<Store>>) -> Self {
        // A Unix socket path is at most about 100 bytes, which the system's own temporary
        // folder on macOS would take most of.
        let data = tempfile::Builder::new()
            .prefix("fr")
            .tempdir_in("/tmp")
            .unwrap();
        let terminals = Arc::new(Terminals::new(me, store, data.path(), holder()));
        Self {
            terminals,
            data,
            cwd: tempfile::tempdir().unwrap(),
        }
    }

    /// A terminal running `cat`.
    async fn cat(&self) -> TerminalId {
        self.start(&["cat"]).await
    }

    /// A terminal running `argv` in this machine's working directory.
    async fn start(&self, argv: &[&str]) -> TerminalId {
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
        self.terminals
            .start(WorkspaceId::random(), self.cwd.path(), &argv, &[])
            .await
            .unwrap()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        use std::io::Write as _;
        let terminals = self.data.path().join("terminals");
        for dir in [terminals.clone(), terminals.join("held")] {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }
}

/// A daemon's API served on a loopback port, over its store and peers, with terminals of its
/// own that hold nothing.
struct Served {
    addr: SocketAddr,
    server: JoinHandle<()>,
    _held: Held,
    _home: TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Served {
    async fn start(daemon: &Daemon) -> Self {
        let held = Held::new(daemon.id, daemon.store.clone());
        let home = tempfile::tempdir().unwrap();
        let workspaces = Arc::new(Workspaces::new(
            daemon.id,
            daemon.store.clone(),
            held.data.path(),
            held.terminals.clone(),
        ));
        let sessions = Arc::new(Sessions::new(
            daemon.id,
            daemon.store.clone(),
            held.terminals.clone(),
            held.data.path(),
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["true".into()],
                claude_json: home.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let api = Api::new(
            daemon.store.clone(),
            daemon.peers.clone(),
            held.terminals.clone(),
            workspaces,
            sessions,
            Vec::new(),
        );
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, api::router(api)).await.unwrap();
        });
        Self {
            addr,
            server,
            _held: held,
            _home: home,
        }
    }

    fn url(&self, id: TerminalId) -> String {
        format!("ws://{}/api/terminals/{id}", self.addr)
    }

    /// Opens terminal `id`'s socket and reads its first frame, the snapshot.
    async fn attach(&self, id: TerminalId) -> (Socket, Vec<u8>) {
        let (mut socket, _) = tokio_tungstenite::connect_async(self.url(id))
            .await
            .unwrap();
        let first = timeout(WAIT, socket.next())
            .await
            .expect("the snapshot within the wait")
            .expect("the socket is open")
            .unwrap();
        let Message::Binary(bytes) = first else {
            panic!("the first frame is not the snapshot: {first:?}");
        };
        (socket, bytes.to_vec())
    }

    /// The status and body of an attach refused before the upgrade.
    async fn refused(&self, id: TerminalId) -> (u16, String) {
        match tokio_tungstenite::connect_async(self.url(id)).await {
            Err(tungstenite::Error::Http(response)) => (
                response.status().as_u16(),
                String::from_utf8_lossy(response.body().as_deref().unwrap_or_default())
                    .into_owned(),
            ),
            Ok(_) => panic!("the attach was upgraded"),
            Err(other) => panic!("the attach failed another way: {other}"),
        }
    }
}

/// Reads binary frames until their bytes together contain `wanted` `times` times.
async fn read_until(socket: &mut Socket, wanted: &str, times: usize) -> String {
    let mut got = String::new();
    timeout(WAIT, async {
        while got.matches(wanted).count() < times {
            match socket.next().await {
                Some(Ok(Message::Binary(bytes))) => got.push_str(&String::from_utf8_lossy(&bytes)),
                Some(Ok(_)) => {}
                other => panic!("the socket ended first: {other:?}; read {got:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{wanted:?} not read {times} times; read {got:?}"));
    got
}

/// Waits until daemon `a` holds the record of terminal `id`.
async fn synced(a: &Daemon, id: TerminalId) {
    until(WAIT, "the terminal's record reaches A", || {
        a.held(|r| matches!(r, AnyRecord::Terminal(t) if t.body.id == id))
            .is_some()
    })
    .await;
}

/// The next close frame on `socket`, skipping any output still on its way.
async fn closed(socket: &mut Socket) -> (u16, String) {
    timeout(WAIT, async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Close(Some(close)))) => {
                    return (u16::from(close.code), close.reason.to_string());
                }
                Some(Ok(Message::Binary(_) | Message::Text(_))) => {}
                other => panic!("the socket ended without a close frame: {other:?}"),
            }
        }
    })
    .await
    .expect("the socket closes within the wait")
}

#[tokio::test]
async fn input_typed_through_a_reaches_cat_on_b_and_its_output_returns() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    synced(a, id).await;
    let api = Served::start(a).await;

    let (mut socket, _) = api.attach(id).await;
    socket
        .send(Message::text(r#"{"type":"resize","cols":100,"rows":30}"#))
        .await
        .unwrap();
    socket
        .send(Message::binary(&b"through a\n"[..]))
        .await
        .unwrap();
    // The PTY echoes the line as it is typed, then cat writes it back.
    read_until(&mut socket, "through a", 2).await;
}

/// Only the relay's beats cross an idle relay, so this holds only while each end counts a
/// beat as hearing from the other. Real time: the holder behind `Held` does not run on a
/// paused clock.
#[tokio::test]
async fn an_idle_relayed_terminal_stays_open_past_the_offline_limit_and_still_takes_input() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    synced(a, id).await;
    let api = Served::start(a).await;

    let (mut socket, _) = api.attach(id).await;
    let idle_until = tokio::time::Instant::now() + OFFLINE_AFTER + Duration::from_secs(5);
    while let Ok(frame) = tokio::time::timeout_at(idle_until, socket.next()).await {
        match frame {
            Some(Ok(Message::Close(close))) => panic!("the idle socket closed: {close:?}"),
            Some(Ok(_)) => {}
            other => panic!("the idle socket ended: {other:?}"),
        }
    }

    socket
        .send(Message::binary(&b"still here\n"[..]))
        .await
        .unwrap();
    read_until(&mut socket, "still here", 2).await;
}

#[tokio::test]
async fn cutting_the_link_closes_the_socket_with_1013_and_attach_is_503_until_it_heals() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    synced(a, id).await;
    let api = Served::start(a).await;

    let (mut socket, _) = api.attach(id).await;
    socket
        .send(Message::binary(&b"before the cut\n"[..]))
        .await
        .unwrap();
    read_until(&mut socket, "before the cut", 2).await;

    fleet.cut(1);
    let (code, reason) = closed(&mut socket).await;
    assert_eq!(code, 1013, "{reason}");
    assert_eq!(reason, "the link to machine-1 is down");

    let (status, body) = api.refused(id).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("the link to machine-1 is down"), "{body}");

    fleet.heal(1);
    let (_socket, snapshot) = api.attach(id).await;
    let snapshot = String::from_utf8_lossy(&snapshot);
    assert!(snapshot.contains("before the cut"), "{snapshot:?}");
}

#[tokio::test]
async fn a_relay_to_a_machine_serving_no_terminals_closes_with_a_reason() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    match a
        .peers
        .open_terminal(b.id, TerminalId::random(), None)
        .await
    {
        Err(RelayError::Refused(reason)) => {
            assert!(reason.contains("serves no terminals"), "{reason}");
        }
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened on a machine serving no terminals"),
    }
}

#[tokio::test]
async fn a_relay_for_a_terminal_b_does_not_hold_closes_with_a_reason() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let unknown = TerminalId::random();
    match a.peers.open_terminal(b.id, unknown, None).await {
        Err(RelayError::Refused(reason)) => {
            assert!(reason.contains(&unknown.to_string()), "{reason}");
        }
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened for a terminal B does not hold"),
    }
}

/// One machine with keys of its own, a store listing `listed`, and its peer links.
pub(crate) struct Keyed {
    pub(crate) keys: Keys,
    pub(crate) peers: Peers,
    pub(crate) store: Arc<Mutex<Store>>,
    _dir: TempDir,
}

pub(crate) fn keys(dir: &TempDir) -> Keys {
    Keys::open(Arc::new(FileSecrets::new(dir.path().join("secrets")))).unwrap()
}

impl Keyed {
    pub(crate) fn new(
        listed: &[MachineId],
        keys: Keys,
        dir: TempDir,
        dialer: Arc<dyn Dialer>,
    ) -> Self {
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let mut all = vec![keys.me()];
        all.extend(listed);
        assert!(store.apply_settings(settings_for(&all)).unwrap());
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(keys.me(), store.clone(), dialer);
        Self {
            keys,
            peers,
            store,
            _dir: dir,
        }
    }
}

/// `host` admits `peer` with a fresh code, as `foundryd join` does.
pub(crate) fn admit(host: &Keys, peer: &Keys) {
    let code = host.new_code().unwrap().to_string();
    // A code made with `new_code` works from any address.
    let from = std::net::Ipv4Addr::LOCALHOST.into();
    host.redeem(&code, peer.me(), &peer.public_key(), from)
        .unwrap();
}

/// Dials nobody.
pub(crate) struct Nowhere;

impl Dialer for Nowhere {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        Box::pin(async { Err(std::io::Error::other("no links in this test")) })
    }
}

/// Links served by another machine's [`Keys::accept`], as the daemon serves every peer link.
pub(crate) struct ServedBy {
    pub(crate) keys: Keys,
    pub(crate) peers: Peers,
}

impl Dialer for ServedBy {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        let (near, far) = Conn::pair();
        let (keys, peers) = (self.keys.clone(), self.peers.clone());
        tokio::spawn(async move { keys.accept(&peers, far).await });
        Box::pin(async move { Ok(near) })
    }
}

/// Machine B serving a `cat` terminal behind its keys, and a machine that dials B through a
/// [`KeyedDialer`]. `b_admits` says whether B holds the dialer's key; the dialer always holds
/// B's.
struct KeyedPair {
    b: Keyed,
    a: Keyed,
    terminal: TerminalId,
    held: Held,
}

async fn keyed_pair(b_admits: bool) -> KeyedPair {
    let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a_keys, b_keys) = (keys(&a_dir), keys(&b_dir));
    admit(&a_keys, &b_keys);
    if b_admits {
        admit(&b_keys, &a_keys);
    }
    let b = Keyed::new(&[a_keys.me()], b_keys, b_dir, Arc::new(Nowhere));
    let held = Held::new(b.keys.me(), b.store.clone());
    b.peers.serve_terminals(held.terminals.clone());
    let terminal = held.cat().await;
    let dialer = KeyedDialer::new(
        Arc::new(ServedBy {
            keys: b.keys.clone(),
            peers: b.peers.clone(),
        }),
        a_keys.clone(),
    );
    let a = Keyed::new(&[b.keys.me()], a_keys, a_dir, Arc::new(dialer));
    KeyedPair {
        b,
        a,
        terminal,
        held,
    }
}

/// The relay's output until it holds `wanted` `times` times.
async fn remote_until(remote: &mut Remote, wanted: &str, times: usize) -> String {
    let mut got = String::new();
    timeout(WAIT, async {
        while got.matches(wanted).count() < times {
            match remote.next().await {
                Event::Output(bytes) => got.push_str(&String::from_utf8_lossy(&bytes)),
                Event::Refused(reason) => panic!("input refused: {reason}"),
                Event::Closed(closed) => panic!("the relay closed: {closed:?}; read {got:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{wanted:?} not read {times} times; read {got:?}"));
    got
}

#[tokio::test]
async fn a_relay_through_keys_accept_carries_a_terminals_bytes_both_ways() {
    let pair = keyed_pair(true).await;
    let (_snapshot, mut remote): (Snapshot, Remote) = pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), pair.terminal, None)
        .await
        .unwrap();
    remote
        .input(Bytes::from_static(b"keyed relay\n"))
        .await
        .unwrap();
    remote_until(&mut remote, "keyed relay", 2).await;
}

#[tokio::test]
async fn a_relay_from_a_machine_whose_key_is_not_admitted_is_refused_before_any_byte() {
    let pair = keyed_pair(false).await;
    let opened = pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), pair.terminal, None)
        .await;
    match opened {
        Err(RelayError::Refused(reason)) => assert!(reason.contains("refused"), "{reason}"),
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened with no key admitted"),
    }
}

#[tokio::test]
async fn a_relay_from_a_revoked_machine_is_refused_and_an_open_one_closes() {
    let pair = keyed_pair(true).await;
    let (_snapshot, mut remote) = pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), pair.terminal, None)
        .await
        .unwrap();
    pair.b.keys.revoke(pair.a.keys.me()).unwrap();
    let closed = timeout(WAIT, async {
        loop {
            if let Event::Closed(closed) = remote.next().await {
                return closed;
            }
        }
    })
    .await
    .expect("the open relay closes once its machine is revoked");
    assert_eq!(closed.code, 1013, "{closed:?}");
    let opened = pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), pair.terminal, None)
        .await;
    match opened {
        Err(RelayError::Refused(reason)) => assert!(reason.contains("refused"), "{reason}"),
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened from a revoked machine"),
    }
}

/// Reads a relay to its end and returns how it closed.
async fn remote_closed(remote: &mut Remote) -> Closed {
    timeout(WAIT, async {
        loop {
            if let Event::Closed(closed) = remote.next().await {
                return closed;
            }
        }
    })
    .await
    .expect("the relay closes within the wait")
}

#[tokio::test]
async fn a_keyed_relay_for_a_terminal_b_does_not_hold_is_refused_with_bs_reason() {
    let pair = keyed_pair(true).await;
    let unknown = TerminalId::random();
    match pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), unknown, None)
        .await
    {
        Err(RelayError::Refused(reason)) => {
            assert!(reason.contains(&unknown.to_string()), "{reason}");
        }
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened for a terminal B does not hold"),
    }
}

#[tokio::test]
async fn a_keyed_relay_whose_child_exits_closes_with_1000() {
    let pair = keyed_pair(true).await;
    let id = pair.held.start(&["sh", "-c", "read x"]).await;
    let (_snapshot, mut remote) = pair
        .a
        .peers
        .open_terminal(pair.b.keys.me(), id, None)
        .await
        .unwrap();
    remote.input(Bytes::from_static(b"bye\n")).await.unwrap();
    assert_eq!(remote_closed(&mut remote).await, Closed::exited());
}

#[tokio::test]
async fn a_relay_naming_another_machine_than_the_one_proved_is_refused() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [a_keys, b_keys, c_keys] = [&dirs[0], &dirs[1], &dirs[2]].map(keys);
    admit(&a_keys, &b_keys);
    admit(&b_keys, &a_keys);
    admit(&b_keys, &c_keys);
    let [a_dir, b_dir, _] = dirs;
    let b = Keyed::new(
        &[a_keys.me(), c_keys.me()],
        b_keys,
        b_dir,
        Arc::new(Nowhere),
    );
    let held = Held::new(b.keys.me(), b.store.clone());
    b.peers.serve_terminals(held.terminals.clone());
    let terminal = held.cat().await;
    let _a_dir = a_dir;
    let dialer = KeyedDialer::new(
        Arc::new(ServedBy {
            keys: b.keys.clone(),
            peers: b.peers.clone(),
        }),
        a_keys,
    );
    let to_b = Machine {
        id: b.keys.me(),
        name: "b".into(),
        address: "127.0.0.1".into(),
        key: Hex::default(),
    };
    let mut conn = dialer.dial(&to_b).await.expect("both keys are proved");
    let relay = PeerMessage::Relay {
        protocol: PROTOCOL,
        machine: c_keys.me(),
        terminal,
        size: None,
    };
    conn.send
        .send(serde_json::to_string(&relay).unwrap())
        .await
        .unwrap();
    let ended = timeout(WAIT, async {
        while let Some(text) = conn.recv.recv().await {
            assert!(!text.contains("snapshot"), "B relayed for C: {text}");
        }
    })
    .await;
    assert!(ended.is_ok(), "the link stays open");
}

/// A link into `peers` that opens with a relay naming `machine`.
async fn raw_relay(peers: &Peers, machine: MachineId, terminal: TerminalId) -> Conn {
    let (near, far) = Conn::pair();
    let peers = peers.clone();
    tokio::spawn(async move { peers.accept(far).await });
    let relay = PeerMessage::Relay {
        protocol: PROTOCOL,
        machine,
        terminal,
        size: None,
    };
    near.send
        .send(serde_json::to_string(&relay).unwrap())
        .await
        .unwrap();
    near
}

/// The next frame on `conn`, or `None` once it is closed.
async fn frame(conn: &mut Conn, within: Duration) -> Option<serde_json::Value> {
    let text = timeout(within, conn.recv.recv())
        .await
        .expect("a frame or a close within the wait")?;
    Some(serde_json::from_str(&text).unwrap())
}

#[tokio::test]
async fn a_relay_naming_a_machine_not_listed_or_the_owner_itself_closes_with_a_reason() {
    let fleet = Fleet::start(2);
    let b = &fleet.daemons[1];
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    for machine in [MachineId::random(), b.id] {
        let mut conn = raw_relay(&b.peers, machine, id).await;
        let first = frame(&mut conn, WAIT).await.expect("a close, not silence");
        assert_eq!(first["type"], "closed", "{first}");
        assert_eq!(first["code"], 1011, "{first}");
        let reason = first["reason"].as_str().unwrap();
        assert!(reason.contains("not a peer"), "{reason}");
    }
}

#[tokio::test]
async fn the_owner_beats_on_an_idle_relay_and_ends_one_its_opener_went_silent_on() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    let mut conn = raw_relay(&b.peers, a.id, id).await;
    let first = frame(&mut conn, WAIT).await.expect("the snapshot");
    assert_eq!(first["type"], "snapshot", "{first}");
    let beat = frame(&mut conn, Duration::from_secs(3))
        .await
        .expect("a beat");
    assert_eq!(beat["type"], "beat", "{beat}");
    // This end sends nothing, so the owner takes the link as down and ends it.
    let start = tokio::time::Instant::now();
    while frame(&mut conn, OFFLINE_AFTER * 2).await.is_some() {}
    assert!(start.elapsed() >= OFFLINE_AFTER - Duration::from_secs(3));
}

/// The next frame on `conn` that is not a beat.
async fn said(conn: &mut Conn) -> serde_json::Value {
    timeout(WAIT, async {
        loop {
            let next = frame(conn, WAIT)
                .await
                .expect("a frame, not the link's end");
            if next["type"] != "beat" {
                return next;
            }
        }
    })
    .await
    .expect("a frame other than a beat within the wait")
}

#[tokio::test]
async fn a_relay_closes_once_its_opener_leaves_the_machine_list() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    let mut conn = raw_relay(&b.peers, a.id, id).await;
    let first = frame(&mut conn, WAIT).await.expect("the snapshot");
    assert_eq!(first["type"], "snapshot", "{first}");
    // Keep the relay heard from, so only the machine list can end it.
    let beats = conn.send.clone();
    let _beating = tokio::spawn(async move {
        while beats.send(r#"{"type":"beat"}"#.to_owned()).await.is_ok() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    b.set_settings(foundry_proto::settings::SharedSettings {
        seq: 2,
        ..settings_for(&[b.id])
    });
    let closed = said(&mut conn).await;
    assert_eq!(closed["type"], "closed", "{closed}");
    assert_eq!(closed["code"], 1011, "{closed}");
    let reason = closed["reason"].as_str().unwrap();
    assert!(reason.contains("no longer a peer"), "{reason}");
}

#[tokio::test]
async fn input_that_cannot_be_read_or_passes_the_holders_limit_closes_the_relay() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    let odd = vec![serde_json::json!({"type": "input", "bytes": "abc", "last": true})];
    // 17 pieces of 1 MiB, none marked last: more than the holder's 16 MiB frame.
    let piece =
        serde_json::json!({"type": "input", "bytes": "00".repeat(1024 * 1024), "last": false});
    let too_much = vec![piece; 17];
    for input in [odd, too_much] {
        let mut conn = raw_relay(&b.peers, a.id, id).await;
        let first = frame(&mut conn, WAIT).await.expect("the snapshot");
        assert_eq!(first["type"], "snapshot", "{first}");
        for frame in input {
            conn.send.send(frame.to_string()).await.unwrap();
        }
        let closed = said(&mut conn).await;
        assert_eq!(closed["type"], "closed", "{closed}");
        assert_eq!(closed["code"], 1011, "{closed}");
        let reason = closed["reason"].as_str().unwrap();
        assert!(reason.contains("cannot be read"), "{reason}");
    }
}

/// An owner that answers a relay with `answer`, each frame after its delay, then holds the
/// link open and silent, or closes it when `hold` is false. What the opener sends after its
/// relay goes to `heard`.
struct FakeOwner {
    answer: Vec<(Duration, String)>,
    hold: bool,
    heard: Option<mpsc::UnboundedSender<String>>,
}

impl FakeOwner {
    /// Answers with `frames` at once and holds the link.
    fn answering(frames: &[&str]) -> Self {
        Self {
            answer: frames
                .iter()
                .map(|f| (Duration::ZERO, (*f).to_owned()))
                .collect(),
            hold: true,
            heard: None,
        }
    }
}

impl Dialer for FakeOwner {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        let (near, mut far) = Conn::pair();
        let (answer, hold, heard) = (self.answer.clone(), self.hold, self.heard.clone());
        tokio::spawn(async move {
            let _relay = far.recv.recv().await;
            for (wait, text) in answer {
                tokio::time::sleep(wait).await;
                let _ = far.send.send(text).await;
            }
            if !hold {
                return;
            }
            while let Some(text) = far.recv.recv().await {
                if let Some(heard) = &heard {
                    let _ = heard.send(text);
                }
            }
        });
        Box::pin(async move { Ok(near) })
    }
}

/// Machine A dialing its one peer, named machine-1, through `owner`.
fn opener(owner: FakeOwner) -> (Peers, MachineId, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert!(store.apply_settings(settings_for(&[me, peer])).unwrap());
    let peers = Peers::new(me, Arc::new(Mutex::new(store)), Arc::new(owner));
    (peers, peer, dir)
}

/// Makes `peers` hear from `owner` over a record link, so it shows online, and returns the
/// link to keep it open.
async fn hear_from(peers: &Peers, owner: MachineId) -> Conn {
    let (near, far) = Conn::pair();
    let served = peers.clone();
    tokio::spawn(async move { served.accept(far).await });
    for message in [
        PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: owner,
            versions: Default::default(),
            factory_versions: Default::default(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: PROTOCOL,
            records: Vec::new(),
        },
    ] {
        near.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    until(WAIT, "A hears from the owner", || {
        peers.online().contains(&owner)
    })
    .await;
    near
}

const EMPTY_SNAPSHOT: &str = r#"{"type":"snapshot","start":0,"bytes":"","last":true}"#;

#[tokio::test(start_paused = true)]
async fn an_owner_silent_past_the_offline_limit_closes_the_relay_with_1013() {
    let (peers, owner, _dir) = opener(FakeOwner::answering(&[EMPTY_SNAPSHOT]));
    let (_snapshot, mut remote) = peers
        .open_terminal(owner, TerminalId::random(), None)
        .await
        .unwrap();
    let start = tokio::time::Instant::now();
    let closed = remote_closed(&mut remote).await;
    assert_eq!(closed.code, 1013, "{closed:?}");
    assert_eq!(closed.reason, "the link to machine-1 is down");
    assert!(start.elapsed() >= OFFLINE_AFTER);
}

#[tokio::test(start_paused = true)]
async fn the_owners_close_codes_pass_through_and_any_other_reads_as_1011() {
    for (sent, read) in [(1013, 1013), (1000, 1000), (1011, 1011), (4000, 1011)] {
        let closing = format!(r#"{{"type":"closed","code":{sent},"reason":"odd"}}"#);
        let (peers, owner, _dir) = opener(FakeOwner::answering(&[EMPTY_SNAPSHOT, &closing]));
        let (_snapshot, mut remote) = peers
            .open_terminal(owner, TerminalId::random(), None)
            .await
            .unwrap();
        let closed = remote_closed(&mut remote).await;
        assert_eq!(
            closed,
            Closed {
                code: read,
                reason: "odd".into()
            },
            "sent {sent}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_owner_heard_from_that_closes_a_relay_without_answering_has_refused_it() {
    let (peers, owner, _dir) = opener(FakeOwner {
        answer: Vec::new(),
        hold: false,
        heard: None,
    });
    let _records = hear_from(&peers, owner).await;
    match peers.open_terminal(owner, TerminalId::random(), None).await {
        Err(RelayError::Refused(reason)) => assert!(reason.contains("older build"), "{reason}"),
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened with no answer"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_relay_closed_by_an_owner_not_heard_from_is_down() {
    let (peers, owner, _dir) = opener(FakeOwner {
        answer: Vec::new(),
        hold: false,
        heard: None,
    });
    match peers.open_terminal(owner, TerminalId::random(), None).await {
        Err(RelayError::Down(name)) => assert_eq!(name, "machine-1"),
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened with no answer"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_link_that_drops_mid_snapshot_is_down() {
    let (peers, owner, _dir) = opener(FakeOwner {
        answer: vec![(
            Duration::ZERO,
            r#"{"type":"snapshot","start":0,"bytes":"61","last":false}"#.to_owned(),
        )],
        hold: false,
        heard: None,
    });
    let _records = hear_from(&peers, owner).await;
    match peers.open_terminal(owner, TerminalId::random(), None).await {
        Err(RelayError::Down(name)) => assert_eq!(name, "machine-1"),
        Err(other) => panic!("refused another way: {other}"),
        Ok(_) => panic!("a relay opened on half a snapshot"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_snapshot_in_pieces_slower_in_total_than_the_offline_limit_arrives_whole() {
    let gap = OFFLINE_AFTER * 2 / 3;
    let piece = |hex: &str, last: bool| {
        (
            gap,
            format!(r#"{{"type":"snapshot","start":4,"bytes":"{hex}","last":{last}}}"#),
        )
    };
    let (heard, mut sent) = mpsc::unbounded_channel();
    let (peers, owner, _dir) = opener(FakeOwner {
        answer: vec![piece("61", false), piece("62", false), piece("63", true)],
        hold: true,
        heard: Some(heard),
    });
    let (snapshot, _remote) = peers
        .open_terminal(owner, TerminalId::random(), None)
        .await
        .unwrap();
    assert_eq!(snapshot.start, 4);
    assert_eq!(&snapshot.bytes[..], b"abc");
    // The owner ends a relay it hears nothing on for the offline limit, so the opener beats
    // while the snapshot arrives, not only after.
    tokio::time::sleep(Duration::from_millis(1)).await;
    let mut beats = 0;
    while let Ok(text) = sent.try_recv() {
        beats += usize::from(text == r#"{"type":"beat"}"#);
    }
    assert!(
        beats >= 10,
        "{beats} beats while the snapshot took {:?}",
        gap * 3
    );
}

#[tokio::test(start_paused = true)]
async fn the_opener_beats_on_an_idle_relay() {
    let (heard, mut sent) = mpsc::unbounded_channel();
    let (peers, owner, _dir) = opener(FakeOwner {
        heard: Some(heard),
        ..FakeOwner::answering(&[EMPTY_SNAPSHOT])
    });
    let (_snapshot, _remote) = peers
        .open_terminal(owner, TerminalId::random(), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut frames = Vec::new();
    while let Ok(text) = sent.try_recv() {
        frames.push(text);
    }
    assert!(
        frames.iter().any(|f| f == r#"{"type":"beat"}"#),
        "{frames:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_input_larger_than_one_frame_goes_in_pieces_only_the_last_marked() {
    let (heard, mut sent) = mpsc::unbounded_channel();
    let (peers, owner, _dir) = opener(FakeOwner {
        heard: Some(heard),
        ..FakeOwner::answering(&[EMPTY_SNAPSHOT])
    });
    let (_snapshot, remote) = peers
        .open_terminal(owner, TerminalId::random(), None)
        .await
        .unwrap();
    remote
        .input(Bytes::from(vec![b'x'; 1_500_000]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let mut pieces = Vec::new();
    while let Ok(text) = sent.try_recv() {
        let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
        if frame["type"] == "input" {
            assert!(
                text.len() < 2 * 1024 * 1024 + 100,
                "a frame of {}",
                text.len()
            );
            pieces.push(frame);
        }
    }
    assert!(pieces.len() >= 2, "{} pieces", pieces.len());
    let lasts: Vec<bool> = pieces.iter().map(|p| p["last"] == true).collect();
    assert_eq!(lasts.iter().filter(|l| **l).count(), 1);
    assert_eq!(lasts.last(), Some(&true));
    let total: usize = pieces
        .iter()
        .map(|p| p["bytes"].as_str().unwrap().len() / 2)
        .sum();
    assert_eq!(total, 1_500_000);
}

/// Waits until the child has printed "ready", which may already be in the snapshot when it
/// printed before the attach.
async fn ready(snapshot: &Snapshot, remote: &mut Remote) {
    if !String::from_utf8_lossy(&snapshot.bytes).contains("ready") {
        remote_until(remote, "ready", 1).await;
    }
}

#[tokio::test]
async fn input_b_refuses_is_reported_and_the_relay_stays_open() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let script = "stty -echo; echo ready; read l; echo got-$l; sleep 60";
    let id = on_b.start(&["sh", "-c", script]).await;
    let (snapshot, mut remote) = a.peers.open_terminal(b.id, id, None).await.unwrap();
    ready(&snapshot, &mut remote).await;
    let too_much = foundry_holder::protocol::MAX_PENDING_INPUT + 1;
    remote
        .input(Bytes::from(vec![b'x'; too_much]))
        .await
        .unwrap();
    let event = timeout(WAIT, async {
        loop {
            match remote.next().await {
                Event::Output(_) => {}
                other => return other,
            }
        }
    })
    .await
    .expect("an answer to the input");
    assert!(matches!(event, Event::Refused(_)), "{event:?}");
    // None of the refused input reached the child, and the relay still carries the next line.
    remote.input(Bytes::from_static(b"y\n")).await.unwrap();
    remote_until(&mut remote, "got-y", 1).await;
}

#[tokio::test]
async fn a_screen_larger_than_one_frame_crosses_a_relay_in_pieces_and_arrives_whole() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let script = r#"head -c 1500000 /dev/zero | tr "\0" x; echo END; cat"#;
    let id = on_b.start(&["sh", "-c", script]).await;
    // Until the holder has all the output, a snapshot may not hold it: attach again until it does.
    let deadline = tokio::time::Instant::now() + WAIT;
    let snapshot = loop {
        let (snapshot, _remote) = a.peers.open_terminal(b.id, id, None).await.unwrap();
        if String::from_utf8_lossy(&snapshot.bytes).contains("END") {
            break snapshot;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "END never reached B's screen"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(snapshot.bytes.len() > 1_500_000, "{}", snapshot.bytes.len());

    let mut conn = raw_relay(&b.peers, a.id, id).await;
    let mut lasts = Vec::new();
    loop {
        let piece = frame(&mut conn, WAIT).await.expect("a snapshot piece");
        assert_eq!(piece["type"], "snapshot", "{piece}");
        let bytes = piece["bytes"].as_str().unwrap().len();
        assert!(bytes <= 2 * 1024 * 1024, "a piece of {bytes} hex digits");
        let last = piece["last"] == true;
        lasts.push(last);
        if last {
            break;
        }
    }
    assert!(lasts.len() >= 2, "{} pieces", lasts.len());
}

#[tokio::test]
async fn a_child_that_exits_on_b_closes_as_socket_with_1000() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.start(&["sh", "-c", "read x"]).await;
    synced(a, id).await;
    let api = Served::start(a).await;
    let (mut socket, _) = api.attach(id).await;
    socket.send(Message::binary(&b"bye\n"[..])).await.unwrap();
    assert_eq!(closed(&mut socket).await, (1000, "exited".to_owned()));
}

#[tokio::test]
async fn a_resize_through_a_reaches_the_terminal_on_b() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.start(&["sh", "-c", "read x; stty size; read y"]).await;
    synced(a, id).await;
    let api = Served::start(a).await;
    let (mut socket, _) = api.attach(id).await;
    socket
        .send(Message::text(r#"{"type":"resize","cols":100,"rows":30}"#))
        .await
        .unwrap();
    socket.send(Message::binary(&b"go\n"[..])).await.unwrap();
    read_until(&mut socket, "30 100", 1).await;
}

#[tokio::test]
async fn an_input_larger_than_one_frame_reaches_b_whole() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let script = "stty raw -echo; echo ready; head -c 2500000 > typed; echo done";
    let id = on_b.start(&["sh", "-c", script]).await;
    let (snapshot, mut remote) = a.peers.open_terminal(b.id, id, None).await.unwrap();
    ready(&snapshot, &mut remote).await;
    remote
        .input(Bytes::from(vec![b'x'; 2_500_000]))
        .await
        .unwrap();
    remote_until(&mut remote, "done", 1).await;
    let typed = std::fs::metadata(on_b.cwd.path().join("typed")).unwrap();
    assert_eq!(typed.len(), 2_500_000);
}

#[tokio::test]
async fn an_attach_b_refuses_is_502_with_bs_reason() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    let id = on_b.cat().await;
    synced(a, id).await;
    let api = Served::start(a).await;
    let (status, body) = api.refused(id).await;
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("serves no terminals"), "{body}");
}

#[tokio::test]
async fn an_attach_to_a_terminal_b_closed_is_404() {
    let fleet = Fleet::start(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_b = Held::new(b.id, b.store.clone());
    b.peers.serve_terminals(on_b.terminals.clone());
    let id = on_b.cat().await;
    synced(a, id).await;
    on_b.terminals.close(id).await.unwrap();
    until(WAIT, "the terminal's deletion reaches A", || {
        a.held(|r| matches!(r, AnyRecord::Terminal(t) if t.body.id == id && t.deleted))
            .is_some()
    })
    .await;
    let api = Served::start(a).await;
    let (status, body) = api.refused(id).await;
    assert_eq!(status, 404, "{body}");
}

#[tokio::test(start_paused = true)]
async fn a_snapshot_that_cannot_be_read_or_passes_the_holders_limit_is_refused() {
    let odd = vec![r#"{"type":"snapshot","start":0,"bytes":"abc","last":true}"#.to_owned()];
    // 17 pieces of 1 MiB, none marked last: more than the holder's 16 MiB frame.
    let piece = serde_json::json!({
        "type": "snapshot",
        "start": 0,
        "bytes": "00".repeat(1024 * 1024),
        "last": false,
    });
    let too_much = vec![piece.to_string(); 17];
    for answer in [odd, too_much] {
        let answer: Vec<&str> = answer.iter().map(String::as_str).collect();
        let (peers, owner, _dir) = opener(FakeOwner::answering(&answer));
        match peers.open_terminal(owner, TerminalId::random(), None).await {
            Err(RelayError::Refused(reason)) => {
                assert!(reason.contains("snapshot that cannot be read"), "{reason}");
            }
            Err(other) => panic!("refused another way: {other}"),
            Ok(_) => panic!("a relay opened on a snapshot that cannot be read"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn output_that_cannot_be_read_closes_the_relay_with_1011() {
    let output = r#"{"type":"output","bytes":"zz"}"#;
    let (peers, owner, _dir) = opener(FakeOwner::answering(&[EMPTY_SNAPSHOT, output]));
    let (_snapshot, mut remote) = peers
        .open_terminal(owner, TerminalId::random(), None)
        .await
        .unwrap();
    let closed = remote_closed(&mut remote).await;
    assert_eq!(closed.code, 1011, "{closed:?}");
    assert!(closed.reason.contains("cannot be read"), "{closed:?}");
}

#[tokio::test]
async fn an_attach_to_this_machines_own_terminal_that_is_not_live_here_is_404() {
    let fleet = Fleet::start(2);
    let a = &fleet.daemons[0];
    // A's own terminal, held by terminals other than the ones A's API serves.
    let elsewhere = Held::new(a.id, a.store.clone());
    let id = elsewhere.cat().await;
    let api = Served::start(a).await;
    let (status, body) = api.refused(id).await;
    assert_eq!(status, 404, "{body}");
}

#[tokio::test(start_paused = true)]
async fn a_link_whose_first_message_never_comes_is_dropped_after_the_offline_limit() {
    let (peers, _owner, _dir) = opener(FakeOwner::answering(&[]));
    let (_near, far) = Conn::pair();
    let start = tokio::time::Instant::now();
    timeout(OFFLINE_AFTER + Duration::from_secs(1), peers.accept(far))
        .await
        .expect("accept gives up on a silent link");
    assert!(start.elapsed() >= OFFLINE_AFTER);
}

mod a_viewer_that_says_its_size {
    use super::*;

    const REDRAWS: &str = r#"printf "\033[?1049h"; i=0; while [ $i -lt 60000 ]; do printf "\033[%d;1Hframe %d of many on this screen" $((i % 5 + 1)) $i; i=$((i + 1)); done; printf "\033[7;1HEND"; cat"#;
    const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

    async fn drawn(peers: &Peers, owner: MachineId, id: TerminalId) -> Snapshot {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let (snapshot, _remote) = peers.open_terminal(owner, id, None).await.unwrap();
            if String::from_utf8_lossy(&snapshot.bytes).contains("END") {
                return snapshot;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "END never reached B's screen"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[tokio::test]
    async fn gets_a_screen_redrawn_for_megabytes_in_one_small_frame() {
        let fleet = Fleet::start(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_b = Held::new(b.id, b.store.clone());
        b.peers.serve_terminals(on_b.terminals.clone());
        let id = on_b.start(&["sh", "-c", REDRAWS]).await;
        synced(a, id).await;
        let kept = drawn(&a.peers, b.id, id).await;
        assert!(kept.bytes.len() > 1_000_000, "{}", kept.bytes.len());

        let api = Served::start(a).await;
        let url = format!("{}?cols={}&rows={}", api.url(id), SIZE.cols, SIZE.rows);
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let Some(Ok(Message::Binary(screen))) = timeout(WAIT, socket.next()).await.unwrap() else {
            panic!("the first frame is not the snapshot");
        };
        assert!(screen.len() < 2_000, "{} bytes", screen.len());
        let text = String::from_utf8_lossy(&screen);
        for shown in ["frame 59999 of many", "frame 59995 of many", "END"] {
            assert!(text.contains(shown), "{shown} is not in {text:?}");
        }

        socket.send(Message::binary(&b"typed\n"[..])).await.unwrap();
        read_until(&mut socket, "typed", 2).await;

        let (near, far) = Conn::pair();
        let served = b.peers.clone();
        tokio::spawn(async move { served.accept(far).await });
        let relay = PeerMessage::Relay {
            protocol: PROTOCOL,
            machine: a.id,
            terminal: id,
            size: Some(SIZE),
        };
        near.send
            .send(serde_json::to_string(&relay).unwrap())
            .await
            .unwrap();
        let mut near = near;
        let crossed = frame(&mut near, WAIT).await.unwrap();
        assert_eq!(crossed["deflated"], true);
        assert_eq!(crossed["last"], true);
        assert!(
            crossed["bytes"].as_str().unwrap().len() < 2_000,
            "{crossed}"
        );
    }

    #[tokio::test]
    async fn gets_a_screen_redrawn_by_its_own_machine_too() {
        let fleet = Fleet::start(1);
        let a = &fleet.daemons[0];
        let api = Served::start(a).await;
        let id = api._held.start(&["sh", "-c", REDRAWS]).await;
        let deadline = tokio::time::Instant::now() + WAIT;
        while !String::from_utf8_lossy(&api.attach(id).await.1).contains("END") {
            assert!(tokio::time::Instant::now() < deadline, "END never shown");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let url = format!("{}?cols=80&rows=24", api.url(id));
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let Some(Ok(Message::Binary(screen))) = timeout(WAIT, socket.next()).await.unwrap() else {
            panic!("the first frame is not the snapshot");
        };
        assert!(screen.len() < 2_000, "{} bytes", screen.len());
    }

    #[tokio::test(start_paused = true)]
    async fn reads_the_plain_snapshot_of_an_owner_on_an_older_build() {
        let plain = r#"{"type":"snapshot","start":0,"bytes":"6162","last":true}"#;
        let (peers, owner, _dir) = opener(FakeOwner::answering(&[plain]));
        let (snapshot, _remote) = peers
            .open_terminal(owner, TerminalId::random(), Some(SIZE))
            .await
            .unwrap();
        assert_eq!(&snapshot.bytes[..], b"ab");
    }

    #[tokio::test(start_paused = true)]
    async fn reads_a_deflated_snapshot_sent_in_pieces_as_one_whole() {
        let screen = b"one screen, one screen, one screen".repeat(4);
        let deflated = Hex::of(&miniz_oxide::deflate::compress_to_vec(&screen, 6));
        let (first, second) = deflated.as_str().split_at(deflated.as_str().len() / 4 * 2);
        let pieces = [(first, false), (second, true)].map(|(bytes, last)| {
            format!(
                r#"{{"type":"snapshot","start":0,"bytes":"{bytes}","last":{last},"deflated":true}}"#
            )
        });
        let pieces = pieces.each_ref().map(String::as_str);
        let (peers, owner, _dir) = opener(FakeOwner::answering(&pieces));
        let (snapshot, _remote) = peers
            .open_terminal(owner, TerminalId::random(), Some(SIZE))
            .await
            .unwrap();
        assert_eq!(&snapshot.bytes[..], &screen[..]);
    }

    #[tokio::test(start_paused = true)]
    async fn refuses_a_deflated_snapshot_that_cannot_be_read() {
        let broken = r#"{"type":"snapshot","start":0,"bytes":"ffff","last":true,"deflated":true}"#;
        let (peers, owner, _dir) = opener(FakeOwner::answering(&[broken]));
        match peers
            .open_terminal(owner, TerminalId::random(), Some(SIZE))
            .await
        {
            Err(RelayError::Refused(reason)) => {
                assert_eq!(reason, "machine-1 sent a snapshot that cannot be read");
            }
            Err(other) => panic!("refused another way: {other}"),
            Ok(_) => panic!("a broken snapshot was read"),
        }
    }
}

mod account_sign_in {
    use super::*;

    async fn attach_url(url: String) -> Socket {
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let first = timeout(WAIT, socket.next())
            .await
            .expect("the snapshot within the wait")
            .expect("the socket is open")
            .unwrap();
        assert!(matches!(first, Message::Binary(_)), "{first:?}");
        socket
    }

    async fn refused_url(url: String) -> (u16, String) {
        match tokio_tungstenite::connect_async(url).await {
            Err(tungstenite::Error::Http(response)) => (
                response.status().as_u16(),
                String::from_utf8_lossy(response.body().as_deref().unwrap_or_default())
                    .into_owned(),
            ),
            Ok(_) => panic!("the attach was upgraded"),
            Err(other) => panic!("the attach failed another way: {other}"),
        }
    }

    #[tokio::test]
    async fn a_held_terminal_on_b_with_no_record_opens_from_a_when_the_socket_names_b() {
        let fleet = Fleet::start(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_b = Held::new(b.id, b.store.clone());
        b.peers.serve_terminals(on_b.terminals.clone());
        let id = on_b.terminals.hold(&["cat".to_owned()], &[]).await.unwrap();
        until(WAIT, "A links to B", || a.peers.online().contains(&b.id)).await;
        let api = Served::start(a).await;

        let mut socket = attach_url(format!("{}?machine={}", api.url(id), b.id)).await;
        socket
            .send(Message::binary(&b"held on b\n"[..]))
            .await
            .unwrap();
        read_until(&mut socket, "held on b", 2).await;

        let (status, body) = refused_url(api.url(id)).await;
        assert_eq!(status, 404, "{body}");
        let (status, body) = refused_url(format!("{}?machine={}", api.url(id), a.id)).await;
        assert_eq!(status, 404, "{body}");
        let (status, body) = refused_url(format!("{}?machine=not-a-machine", api.url(id))).await;
        assert_eq!(status, 404, "{body}");
    }
}
