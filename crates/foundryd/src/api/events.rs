use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{self, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use foundry_proto::factory::{HostSession, MachineHeld, ManualWorkspace};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::messages::{Capabilities, PROTOCOL, UiMessage};
use serde::Serialize;

use crate::secrets::redact;
use crate::store::factory::relay_read;
use crate::store::{Store, StoreError};

use super::{Api, ApiError, EVENTS_EVERY, factory, on_store, shown};

pub(super) type HeldRead = (BTreeMap<MachineId, u64>, BTreeMap<MachineId, MachineHeld>);

pub(super) fn read_helds(store: &mut Store) -> Result<HeldRead, StoreError> {
    let versions = store.factory_versions()?;
    Ok((versions, store.helds()?))
}

async fn full_state_for(
    api: &Api,
    online: &BTreeSet<MachineId>,
) -> Result<
    (
        UiMessage,
        BTreeMap<MachineId, u64>,
        BTreeMap<MachineId, u64>,
    ),
    StoreError,
> {
    let (versions, records, settings) = api.peers.state_snapshot_for(online).await?;
    let (held_at, held) = on_store(&api.store, read_helds).await?;
    let protocols = api.peers.protocols();
    let capabilities = protocols
        .iter()
        .map(|(machine, protocol)| (*machine, Capabilities::of(*protocol)))
        .collect();
    let heard: Vec<MachineId> = online.iter().copied().collect();
    let status = crate::status::statuses(&records, &settings, Some(&heard));
    let acting = Some(crate::coordinator::acting(&settings.priority, online));
    let state = UiMessage::State {
        protocol: PROTOCOL,
        records,
        settings: shown(settings),
        online: Some(heard),
        held,
        protocols,
        capabilities,
        status,
        acting,
    };
    Ok((state, versions, held_at))
}

pub(super) async fn state(State(api): State<Api>) -> Result<Json<UiMessage>, ApiError> {
    let online = api.peers.online();
    Ok(Json(full_state_for(&api, &online).await?.0))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MachineChoice {
    id: MachineId,
    name: String,
    online: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MachineList {
    me: MachineId,
    machines: Vec<MachineChoice>,
}

pub(super) async fn machines(State(api): State<Api>) -> Result<Json<MachineList>, ApiError> {
    let settings = on_store(&api.store, |store| store.settings()).await?;
    let online = api.peers.online();
    let machines = settings
        .machines
        .iter()
        .map(|m| MachineChoice {
            id: m.id,
            name: m.name.clone(),
            online: online.contains(&m.id),
        })
        .collect();
    Ok(Json(MachineList {
        me: api.peers.me(),
        machines,
    }))
}

pub(super) async fn events(
    State(api): State<Api>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    Ok(upgrade?.on_upgrade(move |socket| async move {
        if let Err(error) = send_events(&api, socket).await {
            tracing::warn!("api: events socket ended: {}", redact(&error.to_string()));
        }
    }))
}

struct Sent {
    versions: BTreeMap<MachineId, u64>,
    seq: u64,
    online: BTreeSet<MachineId>,
    protocols: BTreeMap<MachineId, u16>,
    held: BTreeMap<MachineId, MachineHeld>,
    held_at: BTreeMap<MachineId, u64>,
    factory: Believed,
    hosts: HostsSent,
}

#[derive(Default)]
struct HostsSent {
    read_at: Option<BTreeMap<MachineId, u64>>,
    sessions: Vec<HostSession>,
    workspaces: Vec<ManualWorkspace>,
    unreadable: HideRetry,
}

#[derive(Default)]
struct HideRetry(Option<(tokio::time::Instant, Duration)>);

impl HideRetry {
    fn waiting(&self) -> bool {
        self.0
            .is_some_and(|(again, _)| tokio::time::Instant::now() < again)
    }

    fn failed(&mut self, what: &str) {
        let last = self.0.map(|(_, wait)| wait);
        if last.is_none() {
            tracing::warn!("api: {what} are not sent while they cannot be hidden");
        }
        let wait = next_wait(last);
        self.0 = Some((tokio::time::Instant::now() + wait, wait));
    }

    fn hidden(&mut self, what: &str) {
        if self.0.take().is_some() {
            tracing::info!("api: {what} are sent again: the secret store reads");
        }
    }
}

#[derive(Default)]
struct Believed {
    read_at: Option<(BTreeMap<MachineId, u64>, u64, BTreeSet<MachineId>)>,
    statuses: BTreeMap<ProjectId, foundry_proto::factory::FactoryStatus>,
    unreadable: HideRetry,
}

const UNREADABLE_WAIT: Duration = Duration::from_secs(1);

const UNREADABLE_WAIT_MOST: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
enum Factory {
    Sent,
    Gone,
    Closed,
}

async fn send_factory(
    api: &Api,
    socket: &mut WebSocket,
    believed: &mut Believed,
    versions: &BTreeMap<MachineId, u64>,
    seq: u64,
    online: &BTreeSet<MachineId>,
) -> Result<Factory, StoreError> {
    if believed.unreadable.waiting() {
        return Ok(Factory::Sent);
    }
    let now = (versions.clone(), seq, online.clone());
    if believed.read_at.as_ref() == Some(&now) {
        return Ok(Factory::Sent);
    }
    let heard = online.clone();
    let read = on_store(&api.store, move |store| {
        let settings = store.settings()?;
        factory::believed_statuses(store, &settings, &heard)
    })
    .await?;
    if believed
        .statuses
        .keys()
        .any(|project| !read.contains_key(project))
    {
        return Ok(Factory::Gone);
    }
    believed.read_at = Some(now);
    let mut hidden_all = true;
    for (project, (_, status)) in read {
        if believed.statuses.get(&project) == Some(&status) {
            continue;
        }
        let message = UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: status.clone(),
        };
        let Some(text) = hidden_text(api, &message).await else {
            hidden_all = false;
            continue;
        };
        if socket.send(ws::Message::Text(text.into())).await.is_err() {
            return Ok(Factory::Closed);
        }
        believed.statuses.insert(project, status);
    }
    if hidden_all {
        believed.unreadable.hidden("factory statuses");
    } else {
        believed.read_at = None;
        believed.unreadable.failed("factory statuses");
    }
    Ok(Factory::Sent)
}

async fn send_hosts(
    api: &Api,
    socket: &mut WebSocket,
    hosts: &mut HostsSent,
    versions: &BTreeMap<MachineId, u64>,
) -> Result<bool, StoreError> {
    if hosts.unreadable.waiting() {
        return Ok(true);
    }
    if hosts.read_at.as_ref() == Some(versions) {
        return Ok(true);
    }
    let read = on_store(&api.store, |store| {
        Ok((
            relay_read("events", store.host_sessions())?,
            relay_read("events", store.manual_workspaces())?,
        ))
    })
    .await?;
    let (Some(sessions), Some(workspaces)) = read else {
        hosts.read_at = Some(versions.clone());
        return Ok(true);
    };
    if sessions == hosts.sessions && workspaces == hosts.workspaces {
        hosts.read_at = Some(versions.clone());
        return Ok(true);
    }
    let message = UiMessage::HostRecords {
        protocol: PROTOCOL,
        sessions,
        workspaces,
    };
    let Some(text) = hidden_text(api, &message).await else {
        hosts.unreadable.failed("relay sessions");
        return Ok(true);
    };
    hosts.unreadable.hidden("relay sessions");
    if socket.send(ws::Message::Text(text.into())).await.is_err() {
        return Ok(false);
    }
    if let UiMessage::HostRecords {
        sessions,
        workspaces,
        ..
    } = message
    {
        hosts.sessions = sessions;
        hosts.workspaces = workspaces;
    }
    hosts.read_at = Some(versions.clone());
    Ok(true)
}

fn next_wait(last: Option<Duration>) -> Duration {
    last.map_or(UNREADABLE_WAIT, |last| (last * 2).min(UNREADABLE_WAIT_MOST))
}

async fn hidden_text(api: &Api, message: &UiMessage) -> Option<String> {
    let mut value = match serde_json::to_value(message) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            return None;
        }
    };
    let secrets = api.secrets.clone();
    let hidden = tokio::task::spawn_blocking(move || {
        let hidden = match &secrets {
            Some(secrets) => factory::hide_strings(&mut value, &|text| {
                crate::secrets::hide_known(text, &**secrets)
            }),
            None => factory::hide_strings(&mut value, &|text| redact(text)),
        };
        hidden.map(|()| value.to_string())
    })
    .await;
    match hidden {
        Ok(Ok(text)) => Some(text),
        Ok(Err(factory::Unreadable)) => None,
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            None
        }
    }
}

async fn send_events(api: &Api, mut socket: WebSocket) -> Result<(), StoreError> {
    let Some(mut sent) = send_state(api, &mut socket).await? else {
        return Ok(());
    };
    let mut every = tokio::time::interval(EVENTS_EVERY);
    loop {
        tokio::select! {
            _ = every.tick() => {}
            incoming = socket.recv() => match incoming {
                Some(Ok(ws::Message::Close(_))) | Some(Err(_)) | None => return Ok(()),
                Some(Ok(_)) => continue,
            },
        }
        if api.peers.online() != sent.online || api.peers.protocols() != sent.protocols {
            match send_state(api, &mut socket).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            }
            continue;
        }
        let seen = sent.seq;
        let held_at = sent.held_at.clone();
        let (versions, settings, factory_at, relay_at, helds) =
            on_store(&api.store, move |store| {
                let versions = store.versions()?;
                let settings = store.settings_since(Some(seen))?;
                let factory_at = store.factory_versions()?;
                let relay_at = store.relay_versions()?;
                let helds = if factory_at == held_at {
                    None
                } else {
                    Some(read_helds(store)?)
                };
                Ok((versions, settings, factory_at, relay_at, helds))
            })
            .await?;
        for (owner, version) in versions {
            let from = sent.versions.get(&owner).copied().unwrap_or(0);
            if version <= from {
                continue;
            }
            let records = match on_store(&api.store, move |store| store.since(owner, from)).await {
                Ok(records) => records,
                Err(error @ StoreError::Json(_)) => {
                    tracing::warn!("api: records of {owner} not sent: {error}");
                    sent.versions.insert(owner, version);
                    continue;
                }
                Err(error) => return Err(error),
            };
            for record in records {
                let version = record.version();
                let message = UiMessage::Record {
                    protocol: PROTOCOL,
                    record,
                };
                if !send(&mut socket, &message).await {
                    return Ok(());
                }
                sent.versions.insert(owner, version);
            }
        }
        if let Some(settings) = settings {
            sent.seq = settings.seq;
            let acting = Some(crate::coordinator::acting(&settings.priority, &sent.online));
            let message = UiMessage::Settings {
                protocol: PROTOCOL,
                settings: shown(settings),
                acting,
            };
            if !send(&mut socket, &message).await {
                return Ok(());
            }
        }
        if let Some((at, helds)) = helds {
            if sent.held.keys().any(|machine| !helds.contains_key(machine)) {
                match send_state(api, &mut socket).await? {
                    Some(again) => sent = again,
                    None => return Ok(()),
                }
                continue;
            }
            sent.held_at = at;
            for (machine, held) in helds {
                if sent.held.get(&machine) == Some(&held) {
                    continue;
                }
                let message = UiMessage::Held {
                    protocol: PROTOCOL,
                    machine,
                    held: held.clone(),
                };
                if !send(&mut socket, &message).await {
                    return Ok(());
                }
                sent.held.insert(machine, held);
            }
        }
        match send_factory(
            api,
            &mut socket,
            &mut sent.factory,
            &factory_at,
            sent.seq,
            &sent.online,
        )
        .await?
        {
            Factory::Sent => {}
            Factory::Closed => return Ok(()),
            Factory::Gone => match send_state(api, &mut socket).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            },
        }
        if !send_hosts(api, &mut socket, &mut sent.hosts, &relay_at).await? {
            return Ok(());
        }
    }
}

async fn send_state(api: &Api, socket: &mut WebSocket) -> Result<Option<Sent>, StoreError> {
    let online = api.peers.online();
    let (state, versions, held_at) = full_state_for(api, &online).await?;
    let (seq, protocols, held) = match &state {
        UiMessage::State {
            settings,
            protocols,
            held,
            ..
        } => (settings.seq, protocols.clone(), held.clone()),
        _ => Default::default(),
    };
    if !send(socket, &state).await {
        return Ok(None);
    }
    let mut factory = Believed::default();
    if send_factory(api, socket, &mut factory, &held_at, seq, &online).await? == Factory::Closed {
        return Ok(None);
    }
    Ok(Some(Sent {
        versions,
        seq,
        online,
        protocols,
        held,
        held_at,
        factory,
        hosts: HostsSent::default(),
    }))
}

async fn send(socket: &mut WebSocket, message: &UiMessage) -> bool {
    match serde_json::to_string(message) {
        Ok(text) => socket.send(ws::Message::Text(text.into())).await.is_ok(),
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            true
        }
    }
}

#[cfg(test)]
mod factory_events {
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, FactoryRecord, FactoryStatus, RunId};
    use foundry_proto::messages::UiMessage;
    use futures::StreamExt as _;
    use futures::future::BoxFuture;
    use tempfile::TempDir;
    use tokio_tungstenite::tungstenite::Message;

    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::{SessionId, WorkspaceId};

    use super::*;
    use crate::api::test_secrets::Switch;
    use crate::api::{bind, router};
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::secrets::Secrets;
    use crate::sessions;
    use crate::sessions::Sessions;
    use crate::sync::Peers;
    use crate::sync::{Conn, Dialer};
    use crate::terminals::Terminals;
    use crate::workspaces::Workspaces;

    const WAIT: Duration = Duration::from_secs(20);
    const TOKEN: &str = "ghp_events0test0token0that0must0never0show";

    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        me: MachineId,
        secrets: Arc<Switch>,
        store: Arc<Mutex<Store>>,
        addr: SocketAddr,
        server: tokio::task::JoinHandle<()>,
        _dir: TempDir,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    fn project() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x51))
    }

    fn run() -> RunId {
        RunId::new("rawphp/softfac", 8, 1).unwrap()
    }

    async fn serve() -> Served {
        let dir = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        {
            let mut store = store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.priority = vec![me];
            settings.projects.push(foundry_proto::settings::Project {
                id: project(),
                name: "softfac".into(),
                repo: "https://github.com/rawphp/softfac".into(),
            });
            store.apply_settings(settings).unwrap();
        }
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            dir.path(),
            dir.path().join("no-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(
            me,
            store.clone(),
            dir.path(),
            terminals.clone(),
        ));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir.path(),
            sessions::Config {
                claude: vec!["claude".into()],
                claude_json: dir.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            },
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let mut api = Api::new(
            store.clone(),
            peers,
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let secrets = Arc::new(Switch::default());
        secrets.set("github:softfac-bot", TOKEN).unwrap();
        api.secrets = Some(secrets.clone());
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(api)).await.unwrap();
        });
        Served {
            me,
            secrets,
            store,
            addr,
            server,
            _dir: dir,
        }
    }

    fn holding(pass: u64, idle: Option<String>) -> FactoryStatus {
        FactoryStatus {
            project: project(),
            pass,
            holds: true,
            generation: 1,
            not_holding: None,
            idle,
            owner_ignored: false,
            ready: Vec::new(),
            feedback_waiting: Vec::new(),
            runs: Vec::new(),
            held_up: Vec::new(),
            gate_infra: Vec::new(),
            finished: Vec::new(),
            foreign: Vec::new(),
            to_remove: Vec::new(),
            credential: None,
            pool: None,
        }
    }

    impl Served {
        fn write_status(&self, owner: MachineId, status: FactoryStatus) {
            let mut store = self.store.lock().unwrap();
            let version = if owner == self.me {
                store.own_next_factory_version().unwrap()
            } else {
                store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
            };
            let record = FactoryRecord {
                owner,
                version,
                body: FactoryBody::Status(status),
            };
            store.apply_factory(&record, owner).unwrap();
        }

        fn write_event(&self) {
            Ledger::new(
                self.store.clone(),
                self.me,
                1,
                Arc::new(|text: &str| text.to_owned()),
            )
            .write(
                &run(),
                &Event::StopRequested {
                    by: "operator".into(),
                },
                &Cause::new(CauseStep::Operator, "stop-requested"),
            )
            .unwrap();
        }

        async fn events(&self) -> Socket {
            let url = format!("ws://{}/api/events", self.addr);
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let first = next_text(&mut socket).await;
            assert!(
                matches!(
                    serde_json::from_str::<UiMessage>(&first).unwrap(),
                    UiMessage::State { .. }
                ),
                "{first}"
            );
            assert!(!first.contains(&run().to_string()), "{first}");
            socket
        }
    }

    async fn next_text(socket: &mut Socket) -> String {
        loop {
            let frame = tokio::time::timeout(WAIT, socket.next())
                .await
                .expect("a frame in time")
                .unwrap()
                .unwrap();
            if let Message::Text(text) = frame {
                return text.as_str().to_owned();
            }
        }
    }

    async fn texts_within(socket: &mut Socket, span: Duration) -> Vec<String> {
        let mut texts = Vec::new();
        let end = tokio::time::Instant::now() + span;
        while let Ok(Some(frame)) = tokio::time::timeout_at(end, socket.next()).await {
            if let Message::Text(text) = frame.unwrap() {
                texts.push(text.as_str().to_owned());
            }
        }
        texts
    }

    async fn next_status(socket: &mut Socket) -> (String, FactoryStatus) {
        let text = next_text(socket).await;
        match serde_json::from_str::<UiMessage>(&text).unwrap() {
            UiMessage::FactoryStatus { status, .. } => (text, status),
            other => panic!("not a factory status: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_events_socket_sends_a_believed_status_as_it_changes_and_never_a_run_event() {
        let served = serve().await;
        let mut socket = served.events().await;

        served.write_status(served.me, holding(1, Some(format!("gh said {TOKEN}"))));
        let (text, status) = next_status(&mut socket).await;
        assert!(!text.contains(TOKEN), "{text}");
        assert_eq!(status.pass, 1);
        assert_eq!(status.idle.as_deref(), Some("gh said ***"));

        served.write_event();
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "a run event sends nothing: {texts:?}");

        served.write_status(MachineId::random(), holding(7, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "{texts:?}");

        served.write_status(served.me, holding(2, None));
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status, holding(2, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "each change is sent once: {texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_is_not_sent_while_the_secret_store_cannot_be_read_and_follows_once_it_can() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.secrets.readable(false);
        served.write_status(served.me, holding(1, Some(format!("gh said {TOKEN}"))));
        let texts = texts_within(&mut socket, Duration::from_secs(2)).await;
        assert!(texts.is_empty(), "nothing is sent unhidden: {texts:?}");
        served.secrets.readable(true);
        let (text, status) = next_status(&mut socket).await;
        assert!(!text.contains(TOKEN), "{text}");
        assert_eq!(status.idle.as_deref(), Some("gh said ***"));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "sent once: {texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_the_store_cannot_hide_is_tried_again_after_a_wait_not_every_tick() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.secrets.readable(false);
        let before = served.secrets.reads();
        served.write_status(served.me, holding(1, None));
        let texts = texts_within(&mut socket, Duration::from_millis(2500)).await;
        assert!(texts.is_empty(), "{texts:?}");
        let reads = served.secrets.reads() - before;
        assert!((1..=3).contains(&reads), "the store was read {reads} times");
    }

    #[test]
    fn the_wait_before_a_status_is_tried_again_doubles_from_a_second_to_half_a_minute() {
        assert_eq!(next_wait(None), Duration::from_secs(1));
        assert_eq!(
            next_wait(Some(Duration::from_secs(1))),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_wait(Some(Duration::from_secs(16))),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_wait(Some(Duration::from_secs(30))),
            Duration::from_secs(30)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_no_longer_believed_sends_the_state_again_and_no_status_after_it() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.write_status(served.me, holding(1, None));
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status.pass, 1);
        {
            let mut store = served.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.clear();
            store.apply_settings(settings).unwrap();
        }
        let mut states = 0;
        for text in texts_within(&mut socket, Duration::from_secs(2)).await {
            match serde_json::from_str::<UiMessage>(&text).unwrap() {
                UiMessage::State { .. } => states += 1,
                UiMessage::Settings { .. } => {}
                other => panic!("only the settings and the state again: {other:?}"),
            }
        }
        assert_eq!(states, 1, "the state is sent again once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_socket_opened_after_a_status_was_written_is_sent_it_after_the_state() {
        let served = serve().await;
        served.write_status(served.me, holding(3, None));
        served.write_event();
        let mut socket = served.events().await;
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status, holding(3, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "{texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_state_holds_no_run_event() {
        let served = serve().await;
        served.write_event();
        served.write_status(served.me, holding(1, None));
        let mut stream = tokio::net::TcpStream::connect(served.addr).await.unwrap();
        let request = format!(
            "GET /api/state HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            served.addr
        );
        tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
            .await
            .unwrap();
        let mut response = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut response)
            .await
            .unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(!response.contains(&run().to_string()), "{response}");
        assert!(!response.contains("stop_requested"), "{response}");
    }

    mod host_records {
        use foundry_proto::factory::{
            HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
        };
        use foundry_proto::state::SessionState;

        use super::*;

        fn relay_session(owner: MachineId, generation: u64) -> HostSession {
            HostSession {
                session: SessionId(uuid::Uuid::from_u128(0x5e55)),
                generation,
                owner,
                workspace: WorkspaceId(uuid::Uuid::from_u128(0x3a11)),
                project: project(),
                task: SessionTask::Manual,
                state: SessionState::WaitingForYou,
                offset: 0,
                prompts: 1,
                steps: SessionSteps::default(),
                sent: None,
                acted: None,
                keyboard: Keyboard::Person,
                open: None,
                power: Power::Asleep,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: Some(format!("launch said {TOKEN}")),
                attempts: Default::default(),
            }
        }

        fn manual(owner: MachineId) -> ManualWorkspace {
            ManualWorkspace {
                workspace: WorkspaceId(uuid::Uuid::from_u128(0x3a11)),
                owner,
                vims_id: Some("wsp_01JRELAY".into()),
                name: "foundry-manual-ab12".into(),
                project: project(),
                branch: "tom/relay".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Asleep,
                created: None,
                setup_failed: true,
                removal_asked: false,
                removed: false,
            }
        }

        impl Served {
            fn write_host(&self, owner: MachineId, body: FactoryBody) {
                let mut store = self.store.lock().unwrap();
                let version = if owner == self.me {
                    store.own_next_factory_version().unwrap()
                } else {
                    store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
                };
                let record = FactoryRecord {
                    owner,
                    version,
                    body,
                };
                store.apply_factory(&record, owner).unwrap();
            }
        }

        async fn next_hosts(
            socket: &mut Socket,
        ) -> (String, Vec<HostSession>, Vec<ManualWorkspace>) {
            let text = next_text(socket).await;
            match serde_json::from_str::<UiMessage>(&text).unwrap() {
                UiMessage::HostRecords {
                    protocol,
                    sessions,
                    workspaces,
                } => {
                    assert_eq!(protocol, PROTOCOL);
                    (text, sessions, workspaces)
                }
                other => panic!("not host records: {other:?}"),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_newest_relay_records_follow_the_state_and_each_change_with_secrets_hidden() {
            let served = serve().await;
            let peer = MachineId::random();
            served.write_host(peer, FactoryBody::HostSession(relay_session(peer, 1)));
            let mut socket = served.events().await;
            let (text, sessions, workspaces) = next_hosts(&mut socket).await;
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].generation, 1);
            assert_eq!(sessions[0].failure.as_deref(), Some("launch said ***"));
            assert_eq!(workspaces, []);

            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 2)),
            );
            let (_, sessions, _) = next_hosts(&mut socket).await;
            assert_eq!(
                sessions.len(),
                1,
                "only the newest generation: {sessions:?}"
            );
            assert_eq!((sessions[0].generation, sessions[0].owner), (2, served.me));

            served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
            let (_, sessions, workspaces) = next_hosts(&mut socket).await;
            assert_eq!(sessions.len(), 1);
            assert_eq!(workspaces, [manual(served.me)]);

            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
            assert!(
                texts.is_empty(),
                "unchanged records are not sent again: {texts:?}"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_state_sent_again_mid_stream_is_followed_by_the_relay_records_again() {
            let served = serve().await;
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
            let mut socket = served.events().await;
            let (_, sessions, workspaces) = next_hosts(&mut socket).await;
            served.write_status(served.me, holding(1, None));
            next_status(&mut socket).await;
            {
                let mut store = served.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.projects.clear();
                store.apply_settings(settings).unwrap();
            }
            let frames: Vec<UiMessage> = texts_within(&mut socket, Duration::from_secs(2))
                .await
                .iter()
                .map(|text| serde_json::from_str(text).unwrap())
                .collect();
            let state = frames
                .iter()
                .position(|frame| matches!(frame, UiMessage::State { .. }))
                .expect("the state is sent again");
            let again = frames[state..].iter().find_map(|frame| match frame {
                UiMessage::HostRecords {
                    sessions,
                    workspaces,
                    ..
                } => Some((sessions.clone(), workspaces.clone())),
                _ => None,
            });
            assert_eq!(again, Some((sessions, workspaces)), "{frames:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_socket_with_no_relay_records_is_sent_no_host_records() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
            assert!(texts.is_empty(), "{texts:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn relay_records_the_store_cannot_hide_are_tried_again_after_a_wait_not_every_tick() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.secrets.readable(false);
            let before = served.secrets.reads();
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let texts = texts_within(&mut socket, Duration::from_millis(2500)).await;
            assert!(texts.is_empty(), "{texts:?}");
            let reads = served.secrets.reads() - before;
            assert!((1..=3).contains(&reads), "the store was read {reads} times");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_relay_row_this_build_cannot_read_leaves_the_socket_open() {
            let served = serve().await;
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let conn = rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
            conn.execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
            let mut socket = served.events().await;
            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            served.write_status(served.me, holding(2, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 2);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn relay_records_are_not_sent_while_the_secret_store_cannot_be_read() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.secrets.readable(false);
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let texts = texts_within(&mut socket, Duration::from_secs(2)).await;
            assert!(texts.is_empty(), "nothing is sent unhidden: {texts:?}");
            served.secrets.readable(true);
            let (text, sessions, _) = next_hosts(&mut socket).await;
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(sessions.len(), 1);
        }

        mod relay_reads_on_a_relay_change {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_factory_status_alone_reads_no_relay_record_and_a_relay_write_does() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let mut socket = served.events().await;
                let (_, sessions, _) = next_hosts(&mut socket).await;
                assert_eq!(sessions[0].prompts, 1);
                let conn =
                    rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = json_set(record, '$.body.prompts', 9) \
                     WHERE kind = 'host_session'",
                    [],
                )
                .unwrap();
                served.write_status(served.me, holding(1, None));
                let (_, status) = next_status(&mut socket).await;
                assert_eq!(status.pass, 1);
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                assert!(
                    texts.is_empty(),
                    "a factory status alone reads no relay record: {texts:?}"
                );

                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 2)),
                );
                let (_, sessions, _) = next_hosts(&mut socket).await;
                assert_eq!(sessions.len(), 1);
                assert_eq!((sessions[0].generation, sessions[0].prompts), (2, 1));
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_record_caught_up_below_its_owners_highest_version_is_sent() {
                let served = serve().await;
                let peer = MachineId::random();
                let status = FactoryRecord {
                    owner: peer,
                    version: 5,
                    body: FactoryBody::Status(holding(1, None)),
                };
                served
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&status, peer)
                    .unwrap();
                let mut socket = served.events().await;
                texts_within(&mut socket, Duration::from_secs(1)).await;

                let held_back = FactoryRecord {
                    owner: peer,
                    version: 3,
                    body: FactoryBody::HostSession(relay_session(peer, 1)),
                };
                served
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&held_back, peer)
                    .unwrap();
                let sent: Vec<Vec<HostSession>> = texts_within(&mut socket, Duration::from_secs(2))
                    .await
                    .iter()
                    .filter_map(|text| match serde_json::from_str(text).unwrap() {
                        UiMessage::HostRecords { sessions, .. } => Some(sessions),
                        _ => None,
                    })
                    .collect();
                assert_eq!(sent.len(), 1, "{sent:?}");
                assert_eq!(sent[0].len(), 1);
                assert_eq!(sent[0][0].owner, peer);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_row_this_build_cannot_read_is_warned_of_as_the_events_sockets() {
                let logged = crate::test_log::Logged::everywhere();
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let conn =
                    rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                    [],
                )
                .unwrap();
                let _socket = served.events().await;
                let warned = || {
                    logged.warnings().iter().any(|warning| {
                        warning
                            .contains("events: a relay record this build cannot read is left out")
                    })
                };
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while !warned() && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                assert!(warned(), "{:?}", logged.warnings());
            }
        }
    }
}
