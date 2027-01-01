use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{self, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use foundry_proto::factory::{
    AccountRecord, FactoryStatus, HostSession, MachineHeld, ManualWorkspace,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::messages::{Capabilities, PROTOCOL, UiMessage};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::SharedSettings;
use serde::Serialize;

use crate::lock::lock;
use crate::secrets::redact;
use crate::store::factory::relay_read;
use crate::store::{Store, StoreError};
use crate::sync::{at_one_revision, store_revision};

use super::{Api, ApiError, factory, hidden, on_store, shown};

pub(super) struct CachedState {
    revision: Option<(u64, i64)>,
    online: BTreeSet<MachineId>,
    protocols: BTreeMap<MachineId, u16>,
    json: Bytes,
    versions: BTreeMap<MachineId, u64>,
    held_at: BTreeMap<MachineId, u64>,
    seq: u64,
    held: BTreeMap<MachineId, MachineHeld>,
    accounts: Arc<Vec<AccountRecord>>,
}

type SinceFrames = Arc<Vec<(u64, Arc<String>)>>;
type BelievedMap = Arc<BTreeMap<ProjectId, (MachineId, FactoryStatus)>>;

pub(super) struct SharedEvents {
    revision: Option<(u64, i64)>,
    versions: BTreeMap<MachineId, u64>,
    settings: Arc<SharedSettings>,
    factory_at: BTreeMap<MachineId, u64>,
    relay_at: BTreeMap<MachineId, u64>,
    helds: Arc<HeldRead>,
    accounts: Arc<Vec<AccountRecord>>,
    since_frames: BTreeMap<(MachineId, u64), SinceFrames>,
    believed: BTreeMap<BTreeSet<MachineId>, BelievedMap>,
}

async fn cached_state_for(
    api: &Api,
    online: &BTreeSet<MachineId>,
) -> Result<Arc<CachedState>, StoreError> {
    let protocols = api.peers.protocols();
    let revision = store_revision(&api.store).await?;
    if let Some(cached) = lock(&api.state_cache)
        .as_ref()
        .filter(|c| c.revision == Some(revision) && c.online == *online && c.protocols == protocols)
        .cloned()
    {
        return Ok(cached);
    }
    let ((state, versions, held_at), revision) =
        at_one_revision(&api.store, revision, full_state_for(api, online)).await?;
    let (seq, held, state_protocols, accounts) = match &state {
        UiMessage::State {
            settings,
            held,
            protocols,
            accounts,
            ..
        } => (
            settings.seq,
            held.clone(),
            protocols.clone(),
            Arc::new(accounts.clone()),
        ),
        _ => Default::default(),
    };
    let json = Bytes::from(serde_json::to_vec(&state)?);
    let entry = Arc::new(CachedState {
        revision,
        online: online.clone(),
        protocols: state_protocols,
        json,
        versions,
        held_at,
        seq,
        held,
        accounts,
    });
    if entry.revision.is_some() {
        *lock(&api.state_cache) = Some(Arc::clone(&entry));
    }
    Ok(entry)
}

pub(super) type HeldRead = (BTreeMap<MachineId, u64>, BTreeMap<MachineId, MachineHeld>);

pub(super) fn read_helds(store: &mut Store) -> Result<HeldRead, StoreError> {
    let versions = store.factory_versions()?;
    Ok((versions, store.helds()?))
}

fn snapshot_records(mut records: Vec<AnyRecord>) -> Vec<AnyRecord> {
    let mut live_workspaces = HashSet::new();
    let mut live_terminals = HashSet::new();
    for record in &records {
        match record {
            AnyRecord::Workspace(r) if !r.deleted => {
                live_workspaces.insert(r.body.id);
            }
            AnyRecord::Terminal(r) if !r.deleted => {
                live_terminals.insert(r.body.id);
            }
            _ => {}
        }
    }
    records.retain(|record| match record {
        AnyRecord::Session(r) => {
            let left_behind = r.body.state.is_ended()
                && r.body.conversation.is_none()
                && !live_workspaces.contains(&r.body.workspace)
                && !live_terminals.contains(&r.body.terminal);
            !r.deleted && !left_behind
        }
        _ => true,
    });
    let mut named_workspaces = HashSet::new();
    let mut named_terminals = HashSet::new();
    for record in &records {
        if let AnyRecord::Session(r) = record {
            named_workspaces.insert(r.body.workspace);
            named_terminals.insert(r.body.terminal);
        }
    }
    records.retain(|record| match record {
        AnyRecord::Workspace(r) => !r.deleted || named_workspaces.contains(&r.body.id),
        AnyRecord::Terminal(r) => !r.deleted || named_terminals.contains(&r.body.id),
        AnyRecord::Session(_) | AnyRecord::MachineSample(_) => true,
    });
    records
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
    let accounts = on_store(&api.store, |store| store.accounts()).await?;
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
        records: snapshot_records(records),
        settings: shown(settings),
        online: Some(heard),
        held,
        protocols,
        capabilities,
        status,
        acting,
        accounts,
        hosts_withheld: false,
    };
    Ok((state, versions, held_at))
}

pub(super) async fn state(State(api): State<Api>) -> Result<Response, ApiError> {
    let online = api.peers.online();
    let cached = cached_state_for(&api, &online).await?;
    Ok(([(CONTENT_TYPE, "application/json")], cached.json.clone()).into_response())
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
    accounts: Arc<Vec<AccountRecord>>,
    factory: Believed,
    hosts: HostsSent,
}

#[derive(Default)]
struct HostsSent {
    read_at: Option<BTreeMap<MachineId, u64>>,
    sessions: Vec<HostSession>,
    workspaces: Vec<ManualWorkspace>,
    withheld: bool,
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
    statuses: BTreeMap<ProjectId, SentStatus>,
    before: BTreeMap<ProjectId, SentStatus>,
    unreadable: HideRetry,
}

struct SentStatus {
    status: foundry_proto::factory::FactoryStatus,
    text: Utf8Bytes,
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
    revision: Option<(u64, i64)>,
) -> Result<Factory, StoreError> {
    if believed.unreadable.waiting() {
        return Ok(Factory::Sent);
    }
    let now = (versions.clone(), seq, online.clone());
    if believed.read_at.as_ref() == Some(&now) {
        return Ok(Factory::Sent);
    }
    let cached_read =
        events_at(api, revision, |shared| shared.believed.get(online).cloned()).flatten();
    let read = match cached_read {
        Some(read) => read,
        None => {
            let heard = online.clone();
            let loaded = Arc::new(
                on_store(&api.store, move |store| {
                    let settings = store.settings()?;
                    factory::believed_statuses(store, &settings, &heard)
                })
                .await?,
            );
            events_at(api, revision, |shared| {
                shared.believed.insert(online.clone(), Arc::clone(&loaded))
            });
            loaded
        }
    };
    if believed
        .statuses
        .keys()
        .any(|project| !read.contains_key(project))
    {
        return Ok(Factory::Gone);
    }
    believed.read_at = Some(now);
    let mut before = std::mem::take(&mut believed.before);
    let mut hidden_all = true;
    for (project, (_, status)) in read.iter() {
        if believed.statuses.get(project).map(|sent| &sent.status) == Some(status) {
            continue;
        }
        let message = UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: status.clone(),
        };
        let next = match hidden_text(api, &message).await {
            Some(text) => SentStatus {
                status: status.clone(),
                text: text.into(),
            },
            None => {
                let known = before.remove(project);
                hidden_all &= known.as_ref().is_some_and(|known| known.status == *status);
                let Some(known) = known else { continue };
                known
            }
        };
        if socket
            .send(ws::Message::Text(next.text.clone()))
            .await
            .is_err()
        {
            return Ok(Factory::Closed);
        }
        believed.statuses.insert(*project, next);
    }
    if hidden_all {
        believed.unreadable.hidden("factory statuses");
    } else {
        believed.read_at = None;
        believed.unreadable.failed("factory statuses");
    }
    Ok(Factory::Sent)
}

async fn hosts_text(
    api: &Api,
    hosts: &mut HostsSent,
    versions: &BTreeMap<MachineId, u64>,
) -> Result<Option<String>, StoreError> {
    if hosts.unreadable.waiting() || hosts.read_at.as_ref() == Some(versions) {
        return Ok(None);
    }
    let read = on_store(&api.store, |store| {
        Ok((
            relay_read("events", store.host_sessions())?,
            relay_read("events", store.manual_workspaces())?,
        ))
    })
    .await?;
    let (Some(sessions), Some(workspaces)) = read else {
        hosts.withheld = true;
        hosts.read_at = Some(versions.clone());
        return Ok(None);
    };
    if !hosts.withheld && sessions == hosts.sessions && workspaces == hosts.workspaces {
        hosts.read_at = Some(versions.clone());
        return Ok(None);
    }
    let message = UiMessage::HostRecords {
        protocol: PROTOCOL,
        sessions,
        workspaces,
    };
    let Some(text) = hidden_text(api, &message).await else {
        hosts.withheld = true;
        hosts.unreadable.failed("relay sessions");
        return Ok(None);
    };
    hosts.unreadable.hidden("relay sessions");
    if let UiMessage::HostRecords {
        sessions,
        workspaces,
        ..
    } = message
    {
        hosts.sessions = sessions;
        hosts.workspaces = workspaces;
    }
    hosts.withheld = false;
    hosts.read_at = Some(versions.clone());
    Ok(Some(text))
}

fn saying_hosts_are_withheld(state: &[u8]) -> Result<String, StoreError> {
    let mut state: serde_json::Value = serde_json::from_slice(state)?;
    state["hosts_withheld"] = true.into();
    Ok(state.to_string())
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
            Some(secrets) => hidden::hide_known(&mut value, &**secrets),
            None => hidden::hide_strings(&mut value, &|text| redact(text)),
        };
        hidden.map(|()| value.to_string())
    })
    .await;
    match hidden {
        Ok(Ok(text)) => Some(text),
        Ok(Err(hidden::Unreadable)) => None,
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            None
        }
    }
}

struct EventsMeta {
    revision: Option<(u64, i64)>,
    versions: BTreeMap<MachineId, u64>,
    settings: Arc<SharedSettings>,
    factory_at: BTreeMap<MachineId, u64>,
    relay_at: BTreeMap<MachineId, u64>,
    helds: Arc<HeldRead>,
    accounts: Arc<Vec<AccountRecord>>,
}

async fn load_events_meta(api: &Api) -> Result<EventsMeta, StoreError> {
    let revision = store_revision(&api.store).await?;
    if let Some(meta) = events_at(api, Some(revision), |shared| EventsMeta {
        revision: Some(revision),
        versions: shared.versions.clone(),
        settings: Arc::clone(&shared.settings),
        factory_at: shared.factory_at.clone(),
        relay_at: shared.relay_at.clone(),
        helds: Arc::clone(&shared.helds),
        accounts: Arc::clone(&shared.accounts),
    }) {
        return Ok(meta);
    }
    let last = lock(&api.events_cache).as_ref().map(|s| {
        (
            Arc::clone(&s.settings),
            Arc::clone(&s.helds),
            (s.factory_at.clone(), Arc::clone(&s.accounts)),
        )
    });
    let load = on_store(&api.store, |store| {
        let versions = store.versions()?;
        let (last_settings, last_helds, last_accounts) = match last {
            Some((settings, helds, accounts)) => (Some(settings), Some(helds), Some(accounts)),
            None => (None, None, None),
        };
        let settings = match last_settings {
            Some(last) => match store.settings_since(Some(last.seq))? {
                Some(newer) => Arc::new(newer),
                None => last,
            },
            None => Arc::new(store.settings()?),
        };
        let factory_at = store.factory_versions()?;
        let relay_at = store.relay_versions()?;
        let helds = match last_helds {
            Some(last) if last.0 == factory_at => last,
            _ => Arc::new(read_helds(store)?),
        };
        let accounts = match last_accounts {
            Some((at, last)) if at == factory_at => last,
            _ => Arc::new(store.accounts()?),
        };
        Ok((versions, settings, factory_at, relay_at, helds, accounts))
    });
    let ((versions, settings, factory_at, relay_at, helds, accounts), cached_rev) =
        at_one_revision(&api.store, revision, load).await?;
    *lock(&api.events_cache) = Some(SharedEvents {
        revision: cached_rev,
        versions: versions.clone(),
        settings: Arc::clone(&settings),
        factory_at: factory_at.clone(),
        relay_at: relay_at.clone(),
        helds: Arc::clone(&helds),
        accounts: Arc::clone(&accounts),
        since_frames: BTreeMap::new(),
        believed: BTreeMap::new(),
    });
    Ok(EventsMeta {
        revision: cached_rev,
        versions,
        settings,
        factory_at,
        relay_at,
        helds,
        accounts,
    })
}

async fn cached_since_frames(
    api: &Api,
    revision: Option<(u64, i64)>,
    owner: MachineId,
    from: u64,
) -> Result<Arc<Vec<(u64, Arc<String>)>>, StoreError> {
    if let Some(frames) = events_at(api, revision, |shared| {
        shared.since_frames.get(&(owner, from)).cloned()
    })
    .flatten()
    {
        return Ok(frames);
    }
    let records = on_store(&api.store, move |store| store.since(owner, from)).await?;
    let mut frames = Vec::with_capacity(records.len());
    for record in records {
        let version = record.version();
        let message = UiMessage::Record {
            protocol: PROTOCOL,
            record,
        };
        match serde_json::to_string(&message) {
            Ok(text) => frames.push((version, Arc::new(text))),
            Err(error) => tracing::warn!("api: an event cannot be sent: {error}"),
        }
    }
    let frames = Arc::new(frames);
    events_at(api, revision, |shared| {
        shared
            .since_frames
            .insert((owner, from), Arc::clone(&frames))
    });
    Ok(frames)
}

fn events_at<T>(
    api: &Api,
    revision: Option<(u64, i64)>,
    use_shared: impl FnOnce(&mut SharedEvents) -> T,
) -> Option<T> {
    let revision = revision?;
    lock(&api.events_cache)
        .as_mut()
        .filter(|shared| shared.revision == Some(revision))
        .map(use_shared)
}

async fn send_events(api: &Api, mut socket: WebSocket) -> Result<(), StoreError> {
    let mut changes = api.store_changes.clone();
    changes.borrow_and_update();
    let Some(mut sent) = send_state(api, &mut socket).await? else {
        return Ok(());
    };
    let mut every = tokio::time::interval(api.events_every);
    loop {
        tokio::select! {
            _ = every.tick() => {}
            changed = changes.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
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
        let meta = load_events_meta(api).await?;
        if *meta.accounts != *sent.accounts {
            match send_state(api, &mut socket).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            }
            continue;
        }
        for (owner, version) in meta.versions {
            let from = sent.versions.get(&owner).copied().unwrap_or(0);
            if version <= from {
                continue;
            }
            let frames = match cached_since_frames(api, meta.revision, owner, from).await {
                Ok(frames) => frames,
                Err(error @ StoreError::Json(_)) => {
                    tracing::warn!("api: records of {owner} not sent: {error}");
                    sent.versions.insert(owner, version);
                    continue;
                }
                Err(error) => return Err(error),
            };
            for (version, text) in frames.iter() {
                if socket
                    .send(ws::Message::Text(text.as_str().into()))
                    .await
                    .is_err()
                {
                    return Ok(());
                }
                sent.versions.insert(owner, *version);
            }
        }
        if meta.settings.seq > sent.seq {
            let settings = meta.settings.as_ref().clone();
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
        if meta.factory_at != sent.held_at {
            let (at, helds) = meta.helds.as_ref();
            if sent.held.keys().any(|machine| !helds.contains_key(machine)) {
                match send_state(api, &mut socket).await? {
                    Some(again) => sent = again,
                    None => return Ok(()),
                }
                continue;
            }
            sent.held_at = at.clone();
            for (machine, held) in helds {
                if sent.held.get(machine) == Some(held) {
                    continue;
                }
                let message = UiMessage::Held {
                    protocol: PROTOCOL,
                    machine: *machine,
                    held: held.clone(),
                };
                if !send(&mut socket, &message).await {
                    return Ok(());
                }
                sent.held.insert(*machine, held.clone());
            }
        }
        match send_factory(
            api,
            &mut socket,
            &mut sent.factory,
            &meta.factory_at,
            sent.seq,
            &sent.online,
            meta.revision,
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
        let already_withheld = sent.hosts.withheld;
        if let Some(text) = hosts_text(api, &mut sent.hosts, &meta.relay_at).await?
            && socket.send(ws::Message::Text(text.into())).await.is_err()
        {
            return Ok(());
        }
        if sent.hosts.withheld && !already_withheld {
            match send_state_again(api, &mut socket, sent.factory.statuses).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            }
        }
    }
}

async fn send_state(api: &Api, socket: &mut WebSocket) -> Result<Option<Sent>, StoreError> {
    send_state_again(api, socket, BTreeMap::new()).await
}

async fn send_state_again(
    api: &Api,
    socket: &mut WebSocket,
    before: BTreeMap<ProjectId, SentStatus>,
) -> Result<Option<Sent>, StoreError> {
    let online = api.peers.online();
    let cached = cached_state_for(api, &online).await?;
    let relay_at = on_store(&api.store, |store| store.relay_versions()).await?;
    let mut hosts = HostsSent::default();
    let hosts_after = hosts_text(api, &mut hosts, &relay_at).await?;
    let text = if hosts.withheld {
        saying_hosts_are_withheld(&cached.json)?.into()
    } else {
        Utf8Bytes::try_from(cached.json.clone()).expect("serde_json emits valid utf-8")
    };
    if socket.send(ws::Message::Text(text)).await.is_err() {
        return Ok(None);
    }
    let mut factory = Believed {
        before,
        ..Believed::default()
    };
    if send_factory(
        api,
        socket,
        &mut factory,
        &cached.held_at,
        cached.seq,
        &online,
        cached.revision,
    )
    .await?
        == Factory::Closed
    {
        return Ok(None);
    }
    if let Some(text) = hosts_after
        && socket.send(ws::Message::Text(text.into())).await.is_err()
    {
        return Ok(None);
    }
    Ok(Some(Sent {
        versions: cached.versions.clone(),
        seq: cached.seq,
        online,
        protocols: cached.protocols.clone(),
        held: cached.held.clone(),
        held_at: cached.held_at.clone(),
        accounts: Arc::clone(&cached.accounts),
        factory,
        hosts,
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
#[cfg(not(macos_check))]
mod factory_events {
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, FactoryRecord, FactoryStatus, RunId};
    use foundry_proto::ids::{SessionId, WorkspaceId};
    use foundry_proto::messages::UiMessage;
    use futures::StreamExt as _;
    use futures::future::BoxFuture;
    use tempfile::TempDir;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::api::test_secrets::Switch;
    use crate::api::{EVENTS_EVERY, bind, router};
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
        peers: Peers,
        api: Api,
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
        serve_every(EVENTS_EVERY).await
    }

    async fn serve_every(every: Duration) -> Served {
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
                login: None,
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
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: dir.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let mut api = Api::new(
            store.clone(),
            peers.clone(),
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let secrets = Arc::new(Switch::default());
        secrets.set("github:softfac-bot", TOKEN).unwrap();
        api.secrets = Some(secrets.clone());
        api.events_every = every;
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let served_api = api.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(served_api)).await.unwrap();
        });
        Served {
            me,
            secrets,
            store,
            peers,
            api,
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
            typical_minutes: None,
            typical_build_minutes: None,
            typical_ready_minutes: None,
            unreadable: vec![],
            gate_infra_detail: vec![],
            director_token_missing: vec![],
            app_to_install: None,
            council: None,
            config_unread: false,
            runs_unlisted: false,
            config_missing: false,
            queue: None,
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
                since: None,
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
            withheld::only_says_so(&texts);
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
            withheld::only_says_so(&texts);
            served.secrets.readable(true);
            let (text, sessions, _) = next_hosts(&mut socket).await;
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(sessions.len(), 1);
        }

        mod withheld {
            use super::*;

            async fn opened(served: &Served) -> (Socket, String) {
                let url = format!("ws://{}/api/events", served.addr);
                let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
                let first = next_text(&mut socket).await;
                (socket, first)
            }

            fn withheld(text: &str) -> Option<bool> {
                match serde_json::from_str::<UiMessage>(text).unwrap() {
                    UiMessage::State { hosts_withheld, .. } => {
                        assert_eq!(text.contains("hosts_withheld"), hosts_withheld, "{text}");
                        Some(hosts_withheld)
                    }
                    _ => None,
                }
            }

            pub(super) fn only_says_so(texts: &[String]) {
                let said: Vec<_> = texts.iter().map(|text| withheld(text)).collect();
                assert_eq!(said, [Some(true)], "{texts:?}");
                assert!(!texts[0].contains(TOKEN), "{texts:?}");
            }

            fn unread_relay_row(served: &Served) {
                let conn =
                    rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                    [],
                )
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_state_sent_while_relay_records_cannot_be_hidden_says_they_are_withheld() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                served.secrets.readable(false);
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(true), "{first}");
                assert!(!first.contains(TOKEN), "{first}");
                served.secrets.readable(true);
                let (text, sessions, _) = next_hosts(&mut socket).await;
                assert!(!text.contains(TOKEN), "{text}");
                assert_eq!(sessions.len(), 1);

                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
                assert_eq!(next_hosts(&mut socket).await.1, sessions);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_state_with_no_relay_records_says_none_are_withheld() {
                let served = serve().await;
                served.secrets.readable(false);
                let (_socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_row_this_build_cannot_read_is_withheld_until_every_row_reads() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                unread_relay_row(&served);
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(true), "{first}");
                rusqlite::Connection::open(served._dir.path().join("foundry.db"))
                    .unwrap()
                    .execute(
                        "DELETE FROM factory_records WHERE kind = 'host_session'",
                        [],
                    )
                    .unwrap();
                served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
                let (_, sessions, workspaces) = next_hosts(&mut socket).await;
                assert_eq!(sessions, []);
                assert_eq!(workspaces, [manual(served.me)]);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn withheld_relay_records_that_are_gone_are_followed_by_an_empty_message_once() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                served.secrets.readable(false);
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(true), "{first}");
                rusqlite::Connection::open(served._dir.path().join("foundry.db"))
                    .unwrap()
                    .execute(
                        "DELETE FROM factory_records WHERE kind = 'host_session'",
                        [],
                    )
                    .unwrap();
                served.secrets.readable(true);
                let (_, sessions, workspaces) = next_hosts(&mut socket).await;
                assert_eq!((sessions, workspaces), (vec![], vec![]));
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                assert!(texts.is_empty(), "{texts:?}");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_state_sent_again_mid_stream_says_relay_records_are_withheld_since() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
                next_hosts(&mut socket).await;
                served.write_status(served.me, holding(1, None));
                next_status(&mut socket).await;
                served.secrets.readable(false);
                {
                    let mut store = served.store.lock().unwrap();
                    let mut settings = store.settings().unwrap();
                    settings.seq += 1;
                    settings.projects.clear();
                    store.apply_settings(settings).unwrap();
                }
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                let said: Vec<bool> = texts.iter().filter_map(|text| withheld(text)).collect();
                assert_eq!(said, [true], "{texts:?}");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_row_that_stops_reading_on_an_open_socket_is_told_of_once() {
                let served = serve().await;
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
                {
                    let mut store = served.store.lock().unwrap();
                    let record = FactoryRecord {
                        owner: served.me,
                        version: store.own_next_factory_version().unwrap(),
                        body: FactoryBody::HostSession(relay_session(served.me, 1)),
                    };
                    store.apply_factory(&record, served.me).unwrap();
                    unread_relay_row(&served);
                }
                only_says_so(&texts_within(&mut socket, Duration::from_secs(1)).await);
                served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                assert!(texts.is_empty(), "{texts:?}");
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 2)),
                );
                let (text, sessions, workspaces) = next_hosts(&mut socket).await;
                assert!(!text.contains(TOKEN), "{text}");
                assert_eq!(sessions.len(), 1);
                assert_eq!(sessions[0].generation, 2);
                assert_eq!(workspaces, [manual(served.me)]);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn relay_records_that_can_no_longer_be_hidden_are_told_of_once_each_time() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
                next_hosts(&mut socket).await;
                for generation in [2, 3] {
                    served.secrets.readable(false);
                    served.write_host(
                        served.me,
                        FactoryBody::HostSession(relay_session(served.me, generation)),
                    );
                    only_says_so(&texts_within(&mut socket, Duration::from_millis(1500)).await);
                    served.secrets.readable(true);
                    let (text, sessions, _) = next_hosts(&mut socket).await;
                    assert!(!text.contains(TOKEN), "{text}");
                    assert_eq!(sessions.len(), 1);
                    assert_eq!(sessions[0].generation, generation);
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_status_already_sent_follows_the_state_that_says_records_are_withheld() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let (mut socket, first) = opened(&served).await;
                assert_eq!(withheld(&first), Some(false), "{first}");
                next_hosts(&mut socket).await;
                served.write_status(served.me, holding(1, Some(format!("gh said {TOKEN}"))));
                let (known, _) = next_status(&mut socket).await;
                assert!(!known.contains(TOKEN), "{known}");

                served.secrets.readable(false);
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 2)),
                );
                let texts = texts_within(&mut socket, Duration::from_millis(500)).await;
                assert_eq!(texts.len(), 2, "{texts:?}");
                assert_eq!(withheld(&texts[0]), Some(true), "{texts:?}");
                assert_eq!(texts[1], known);

                served.secrets.readable(true);
                let (_, sessions, _) = next_hosts(&mut socket).await;
                assert_eq!(sessions[0].generation, 2);
                let texts = texts_within(&mut socket, Duration::from_millis(1500)).await;
                assert!(texts.is_empty(), "the status is not sent again: {texts:?}");

                {
                    let mut store = served.store.lock().unwrap();
                    let mut settings = store.settings().unwrap();
                    settings.seq += 1;
                    settings.projects.clear();
                    store.apply_settings(settings).unwrap();
                }
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                let states = texts.iter().filter_map(|text| withheld(text)).count();
                assert_eq!(states, 1, "a state clears it once unbelieved: {texts:?}");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_status_that_changed_unhidden_follows_as_last_sent_and_then_as_it_is() {
                let served = serve().await;
                let (mut socket, _) = opened(&served).await;
                served.write_status(served.me, holding(1, None));
                let (known, _) = next_status(&mut socket).await;

                served.secrets.readable(false);
                {
                    let mut store = served.store.lock().unwrap();
                    for body in [
                        FactoryBody::Status(holding(2, Some(format!("gh said {TOKEN}")))),
                        FactoryBody::HostSession(relay_session(served.me, 1)),
                    ] {
                        let record = FactoryRecord {
                            owner: served.me,
                            version: store.own_next_factory_version().unwrap(),
                            body,
                        };
                        store.apply_factory(&record, served.me).unwrap();
                    }
                }
                let texts = texts_within(&mut socket, Duration::from_millis(1500)).await;
                assert_eq!(texts.len(), 2, "{texts:?}");
                assert_eq!(withheld(&texts[0]), Some(true), "{texts:?}");
                assert_eq!(texts[1], known);

                served.secrets.readable(true);
                let texts = texts_within(&mut socket, Duration::from_secs(3)).await;
                assert!(!texts.concat().contains(TOKEN), "{texts:?}");
                let passes: Vec<u64> = texts
                    .iter()
                    .filter_map(|text| match serde_json::from_str(text).unwrap() {
                        UiMessage::FactoryStatus { status, .. } => Some(status.pass),
                        _ => None,
                    })
                    .collect();
                assert_eq!(passes, [2], "{texts:?}");
            }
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

    fn write_workspace(served: &Served) -> WorkspaceId {
        let id = WorkspaceId::random();
        let mut store = crate::lock::lock(&served.store);
        let version = store.own_next_version().unwrap();
        let record = foundry_proto::record::AnyRecord::Workspace(foundry_proto::record::Record {
            owner: served.me,
            version,
            deleted: false,
            body: foundry_proto::record::Workspace {
                id,
                project: ProjectId::random(),
                name: "pushed".into(),
                base: "main".into(),
                branch: "main".into(),
                setup: None,
            },
        });
        store.apply(&record, served.me).unwrap();
        id
    }

    async fn next_workspace(socket: &mut Socket, id: WorkspaceId) {
        loop {
            let text = next_text(socket).await;
            if let Ok(UiMessage::Record {
                record: foundry_proto::record::AnyRecord::Workspace(w),
                ..
            }) = serde_json::from_str(&text)
                && w.body.id == id
            {
                return;
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_wakes_the_events_socket_with_no_poll_due() {
        let served = serve_every(Duration::from_secs(3600)).await;
        let mut socket = served.events().await;
        let first = write_workspace(&served);
        next_workspace(&mut socket, first).await;
        let second = write_workspace(&served);
        next_workspace(&mut socket, second).await;
    }

    async fn next_record(socket: &mut Socket) -> WorkspaceId {
        loop {
            let text = next_text(socket).await;
            if let Ok(UiMessage::Record {
                record: foundry_proto::record::AnyRecord::Workspace(w),
                ..
            }) = serde_json::from_str(&text)
            {
                return w.body.id;
            }
        }
    }

    fn records_in(texts: &[String]) -> usize {
        texts
            .iter()
            .filter(|text| {
                matches!(
                    serde_json::from_str::<UiMessage>(text),
                    Ok(UiMessage::Record { .. })
                )
            })
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_sockets_each_get_every_record_after_their_own_version_once() {
        let served = serve().await;
        let mut ahead = served.events().await;
        for _ in 0..2 {
            let id = write_workspace(&served);
            assert_eq!(next_record(&mut ahead).await, id);
        }
        let mut joined = served.events().await;
        let third = write_workspace(&served);
        assert_eq!(next_record(&mut ahead).await, third);
        assert_eq!(next_record(&mut joined).await, third);

        let fourth = write_workspace(&served);
        assert_eq!(next_record(&mut joined).await, fourth);
        let fifth = write_workspace(&served);
        assert_eq!(next_record(&mut joined).await, fifth);
        assert_eq!(next_record(&mut ahead).await, fourth);
        assert_eq!(next_record(&mut ahead).await, fifth);
        for socket in [&mut ahead, &mut joined] {
            let more = texts_within(socket, 4 * EVENTS_EVERY).await;
            assert_eq!(records_in(&more), 0, "{more:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn record_frames_cached_at_one_revision_are_kept_apart_by_the_version_read_from() {
        let served = serve().await;
        let written: Vec<WorkspaceId> = (0..3).map(|_| write_workspace(&served)).collect();
        let meta = load_events_meta(&served.api).await.unwrap();
        assert!(meta.revision.is_some());
        let from_start = cached_since_frames(&served.api, meta.revision, served.me, 0)
            .await
            .unwrap();
        let after_two = from_start[1].0;
        let from_two = cached_since_frames(&served.api, meta.revision, served.me, after_two)
            .await
            .unwrap();
        assert_eq!(from_start.len(), written.len());
        assert_eq!(from_two.len(), 1);
        assert_eq!(from_two[0], from_start[2]);
        let again = cached_since_frames(&served.api, meta.revision, served.me, 0)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&again, &from_start));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_state_read_at_an_unchanged_revision_shares_the_cached_state() {
        let served = serve().await;
        write_workspace(&served);
        let online = served.api.peers.online();
        let first = cached_state_for(&served.api, &online).await.unwrap();
        let again = cached_state_for(&served.api, &online).await.unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        write_workspace(&served);
        let after = cached_state_for(&served.api, &online).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &after));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_uncached_events_read_reuses_settings_and_helds_that_did_not_change() {
        let served = serve().await;
        let first = load_events_meta(&served.api).await.unwrap();
        write_workspace(&served);
        let second = load_events_meta(&served.api).await.unwrap();
        assert_ne!(first.revision, second.revision);
        assert!(Arc::ptr_eq(&first.settings, &second.settings));
        assert!(Arc::ptr_eq(&first.helds, &second.helds));
        served.write_status(served.me, holding(1, None));
        let third = load_events_meta(&served.api).await.unwrap();
        assert!(Arc::ptr_eq(&second.settings, &third.settings));
        assert!(!Arc::ptr_eq(&second.helds, &third.helds));
        {
            let mut store = crate::lock::lock(&served.store);
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            store.apply_settings(settings).unwrap();
        }
        let fourth = load_events_meta(&served.api).await.unwrap();
        assert!(!Arc::ptr_eq(&third.settings, &fourth.settings));
        assert_eq!(fourth.settings.seq, third.settings.seq + 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_events_read_that_notes_a_warning_memo_moves_no_revision_and_wakes_nobody() {
        let logged = crate::test_log::Logged::everywhere();
        let served = serve().await;
        let machine = MachineId::random().to_string();
        rusqlite::Connection::open(served._dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('machine_held', ?1, ?1, 1, '{}')",
                [&machine],
            )
            .unwrap();
        let mut changes = crate::lock::lock(&served.store).changes();
        changes.borrow_and_update();
        let before = crate::lock::lock(&served.store).revision().unwrap();
        for _ in 0..2 {
            load_events_meta(&served.api).await.unwrap();
        }
        let warned = logged
            .warnings()
            .iter()
            .filter(|warning| warning.contains(&format!("what {machine} holds is left out")))
            .count();
        assert_eq!(warned, 1, "{:?}", logged.warnings());
        assert_eq!(crate::lock::lock(&served.store).revision().unwrap(), before);
        assert!(!changes.has_changed().unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_load_keeps_its_revision_only_when_no_write_lands_during_it() {
        let served = serve().await;
        let before = store_revision(&served.store).await.unwrap();
        let ((), kept) = at_one_revision(&served.store, before, async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(kept, Some(before));
        let ((), kept) = at_one_revision(&served.store, before, async {
            write_workspace(&served);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(kept, None);
    }

    mod heard_without_a_write {
        use foundry_proto::messages::PeerMessage;

        use super::*;

        async fn get_state(served: &Served) -> serde_json::Value {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let mut stream = tokio::net::TcpStream::connect(served.addr).await.unwrap();
            let request = format!(
                "GET /api/state HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                served.addr
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                .await
                .expect("the state in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (_, body) = response.split_once("\r\n\r\n").unwrap();
            serde_json::from_str(body).unwrap()
        }

        async fn hear(served: &Served, peer: MachineId) -> Conn {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = served.peers.clone();
                async move { peers.accept(ours).await }
            });
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                theirs
                    .send
                    .send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let deadline = tokio::time::Instant::now() + WAIT;
            while !served.peers.online().contains(&peer)
                || !served.peers.protocols().contains_key(&peer)
            {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            theirs
        }

        fn online(state: &serde_json::Value) -> Vec<String> {
            state["online"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap().to_owned())
                .collect()
        }

        fn held_by(pass: u64, generation: u64) -> FactoryStatus {
            FactoryStatus {
                generation,
                ..holding(pass, None)
            }
        }

        async fn status_after_state(socket: &mut Socket) -> FactoryStatus {
            loop {
                let text = next_text(socket).await;
                if let UiMessage::FactoryStatus { status, .. } =
                    serde_json::from_str::<UiMessage>(&text).unwrap()
                {
                    return status;
                }
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_state_shows_a_peer_heard_since_it_was_last_read() {
            let served = serve().await;
            let peer = MachineId::random();
            let before = get_state(&served).await;
            assert_eq!(online(&before), [served.me.to_string()]);
            let _link = hear(&served, peer).await;
            let after = get_state(&served).await;
            assert!(online(&after).contains(&peer.to_string()), "{after}");
            assert!(
                after["protocols"].get(peer.to_string()).is_some(),
                "{after}"
            );
            assert!(
                after["capabilities"].get(peer.to_string()).is_some(),
                "{after}"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn each_socket_is_sent_the_status_believed_for_the_machines_it_knows_online() {
            let served = serve().await;
            let peer = MachineId::random();
            served.write_status(served.me, held_by(1, 1));
            served.write_status(peer, held_by(7, 2));
            let mut alone = served.events().await;
            assert_eq!(status_after_state(&mut alone).await.pass, 1);
            let _link = hear(&served, peer).await;
            while status_after_state(&mut alone).await.pass != 7 {}
            let mut joined = served.events().await;
            assert_eq!(status_after_state(&mut joined).await.pass, 7);
        }
    }

    mod accounts {
        use foundry_proto::factory::{AccountRecord, AccountStatus, IdentityKey, Plan, Provider};
        use foundry_proto::ids::AccountId;

        use super::*;

        fn account(owner: MachineId, id: AccountId, email: &str) -> AccountRecord {
            AccountRecord {
                kind: foundry_proto::factory::AccountKind::Subscription,
                id,
                owner,
                provider: Provider::Claude,
                identity: IdentityKey::new("org-1", email),
                email: email.into(),
                plan: Plan::default(),
                directory: "/home/tom/.foundry/accounts/a".into(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            }
        }

        impl Served {
            fn write_account(&self, owner: MachineId, account: AccountRecord) {
                let mut store = self.store.lock().unwrap();
                let version = if owner == self.me {
                    store.own_next_factory_version().unwrap()
                } else {
                    store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
                };
                let record = FactoryRecord {
                    owner,
                    version,
                    body: FactoryBody::Account(account),
                };
                store.apply_factory(&record, owner).unwrap();
            }

            pub(super) async fn state_over_http(&self) -> UiMessage {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let request = format!(
                    "GET /api/state HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                    self.addr
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                    .await
                    .expect("the state in time")
                    .unwrap();
                let response = String::from_utf8(response).unwrap();
                let (_, body) = response.split_once("\r\n\r\n").unwrap();
                serde_json::from_str(body).unwrap()
            }
        }

        fn listed(message: UiMessage) -> Vec<AccountRecord> {
            match message {
                UiMessage::State { accounts, .. } => accounts,
                other => panic!("not a state: {other:?}"),
            }
        }

        async fn next_state(socket: &mut Socket) -> Vec<AccountRecord> {
            loop {
                let text = next_text(socket).await;
                let message = serde_json::from_str::<UiMessage>(&text).unwrap();
                if matches!(message, UiMessage::State { .. }) {
                    return listed(message);
                }
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_state_lists_the_account_records_of_this_machine_and_of_another() {
            let served = serve().await;
            let other = MachineId::random();
            let mine = account(served.me, AccountId::random(), "me@x.io");
            let theirs = account(other, AccountId::random(), "them@x.io");
            served.write_account(served.me, mine.clone());
            served.write_account(other, theirs.clone());

            let mut expected = vec![mine, theirs];
            expected.sort_by_key(|account| (account.owner, account.id));
            assert_eq!(listed(served.state_over_http().await), expected);

            let url = format!("ws://{}/api/events", served.addr);
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let first = next_text(&mut socket).await;
            assert_eq!(listed(serde_json::from_str(&first).unwrap()), expected);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_state_with_no_account_records_has_no_accounts_key() {
            let served = serve().await;
            let message = served.state_over_http().await;
            assert!(listed(message).is_empty());
            let url = format!("ws://{}/api/events", served.addr);
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let first = next_text(&mut socket).await;
            assert!(!first.contains("\"accounts\""), "{first}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_newer_version_and_a_new_record_show_in_the_state_and_reach_an_open_socket() {
            let served = serve().await;
            let other = MachineId::random();
            let id = AccountId::random();
            served.write_account(other, account(other, id, "one@x.io"));
            let mut socket = served.events().await;

            served.write_account(other, account(other, id, "two@x.io"));
            let seen = loop {
                let accounts = next_state(&mut socket).await;
                if accounts.iter().any(|account| account.email == "two@x.io") {
                    break accounts;
                }
            };
            assert_eq!(seen.len(), 1, "{seen:?}");
            let over_http = listed(served.state_over_http().await);
            assert_eq!(over_http, seen);

            let fresh = AccountId::random();
            served.write_account(served.me, account(served.me, fresh, "three@x.io"));
            let seen = loop {
                let accounts = next_state(&mut socket).await;
                if accounts.iter().any(|account| account.id == fresh) {
                    break accounts;
                }
            };
            assert_eq!(seen.len(), 2, "{seen:?}");
            assert_eq!(listed(served.state_over_http().await), seen);
            let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
            assert!(texts.is_empty(), "sent once: {texts:?}");
        }

        fn spoil_account(served: &Served, id: AccountId, record: &str) {
            let conn = rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
            let changed = conn
                .execute(
                    "UPDATE factory_records SET record = ?1 WHERE kind = 'account' AND id = ?2",
                    rusqlite::params![record, id.to_string()],
                )
                .unwrap();
            assert_eq!(changed, 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_account_row_this_build_cannot_read_leaves_the_state_and_the_socket_serving_the_rest()
         {
            let served = serve().await;
            let other = MachineId::random();
            let kept = account(other, AccountId::random(), "kept@x.io");
            let spoiled = AccountId::random();
            served.write_account(other, kept.clone());
            served.write_account(other, account(other, spoiled, "gone@x.io"));
            spoil_account(&served, spoiled, "{}");

            assert_eq!(listed(served.state_over_http().await), vec![kept.clone()]);
            let mut socket = served.events().await;
            let fresh = account(served.me, AccountId::random(), "fresh@x.io");
            served.write_account(served.me, fresh.clone());
            let seen = loop {
                let accounts = next_state(&mut socket).await;
                if accounts.iter().any(|account| account.id == fresh.id) {
                    break accounts;
                }
            };
            let mut expected = vec![kept, fresh];
            expected.sort_by_key(|account| (account.owner, account.id));
            assert_eq!(seen, expected);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_uncached_events_read_reuses_accounts_until_a_factory_record_changes() {
            let served = serve().await;
            let id = AccountId::random();
            served.write_account(served.me, account(served.me, id, "a@x.io"));
            let first = load_events_meta(&served.api).await.unwrap();
            spoil_account(&served, id, "{}");
            write_workspace(&served);
            let second = load_events_meta(&served.api).await.unwrap();
            assert_ne!(first.revision, second.revision);
            assert!(Arc::ptr_eq(&first.accounts, &second.accounts));
            assert_eq!(second.accounts.len(), 1);
            let newer = account(served.me, AccountId::random(), "b@x.io");
            served.write_account(served.me, newer.clone());
            let third = load_events_meta(&served.api).await.unwrap();
            assert!(!Arc::ptr_eq(&second.accounts, &third.accounts));
            assert_eq!(*third.accounts, vec![newer]);
        }
    }

    mod state_snapshot_filter {
        use foundry_proto::record::{AnyRecord, Record};

        use super::*;

        #[derive(serde::Deserialize)]
        struct Case {
            about: String,
            kept: bool,
            record: AnyRecord,
        }

        fn cases() -> Vec<Case> {
            #[derive(serde::Deserialize)]
            struct Shared {
                cases: Vec<Case>,
            }
            let shared: Shared = serde_json::from_str(include_str!(
                "../../../../web/src/state_snapshot_cases.json"
            ))
            .unwrap();
            shared.cases
        }

        fn records(cases: &[Case]) -> Vec<AnyRecord> {
            cases.iter().map(|case| case.record.clone()).collect()
        }

        fn first_machine() -> MachineId {
            cases()[0].record.owner()
        }

        fn owned_by(record: AnyRecord, owner: MachineId) -> AnyRecord {
            match record {
                AnyRecord::Workspace(r) => AnyRecord::Workspace(Record { owner, ..r }),
                AnyRecord::Terminal(r) => AnyRecord::Terminal(Record { owner, ..r }),
                AnyRecord::Session(r) => AnyRecord::Session(Record { owner, ..r }),
                AnyRecord::MachineSample(r) => AnyRecord::MachineSample(Record { owner, ..r }),
            }
        }

        fn abouts(cases: &[Case], sent: &[AnyRecord]) -> Vec<String> {
            let sent: BTreeSet<_> = sent.iter().map(|r| (r.owner(), r.version())).collect();
            cases
                .iter()
                .filter(|case| sent.contains(&(case.record.owner(), case.record.version())))
                .map(|case| case.about.clone())
                .collect()
        }

        fn kept_abouts(cases: &[Case]) -> Vec<String> {
            cases
                .iter()
                .filter(|case| case.kept)
                .map(|case| case.about.clone())
                .collect()
        }

        impl Served {
            fn seed(&self) -> Vec<Case> {
                let mut cases = cases();
                let mut store = self.store.lock().unwrap();
                for case in &mut cases {
                    if case.record.owner() == first_machine() {
                        case.record = owned_by(case.record.clone(), self.me);
                    }
                    store.apply(&case.record, case.record.owner()).unwrap();
                }
                cases
            }

            async fn first_frame(&self) -> UiMessage {
                let url = format!("ws://{}/api/events", self.addr);
                let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
                serde_json::from_str(&next_text(&mut socket).await).unwrap()
            }
        }

        type Sent = (
            Vec<AnyRecord>,
            SharedSettings,
            Option<Vec<MachineId>>,
            BTreeMap<MachineId, foundry_proto::messages::MachineStatus>,
        );

        fn state(message: UiMessage) -> Sent {
            match message {
                UiMessage::State {
                    records,
                    settings,
                    online,
                    status,
                    ..
                } => (records, settings, online, status),
                other => panic!("not a state: {other:?}"),
            }
        }

        #[test]
        fn keeps_exactly_the_records_the_cases_mark_kept_in_their_order() {
            let cases = cases();
            let kept = snapshot_records(records(&cases));
            assert_eq!(abouts(&cases, &kept), kept_abouts(&cases));
            let expected: Vec<AnyRecord> = cases
                .iter()
                .filter(|case| case.kept)
                .map(|case| case.record.clone())
                .collect();
            assert_eq!(kept, expected);
        }

        #[test]
        fn the_order_the_records_arrive_in_changes_nothing() {
            let cases = cases();
            let mut backwards = records(&cases);
            backwards.reverse();
            assert_eq!(
                abouts(&cases, &snapshot_records(backwards)),
                kept_abouts(&cases)
            );
        }

        #[test]
        fn the_machines_statuses_read_the_same_from_the_filtered_records() {
            let all = records(&cases());
            let kept = snapshot_records(all.clone());
            assert!(kept.len() < all.len());
            let settings = SharedSettings::default();
            for online in [None, Some(vec![]), Some(vec![first_machine()])] {
                assert_eq!(
                    crate::status::statuses(&kept, &settings, online.as_deref()),
                    crate::status::statuses(&all, &settings, online.as_deref()),
                    "{online:?}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_state_and_the_first_frame_carry_only_the_kept_records() {
            let served = serve().await;
            let cases = served.seed();
            for message in [served.state_over_http().await, served.first_frame().await] {
                let (sent, settings, online, status) = state(message);
                assert_eq!(abouts(&cases, &sent), kept_abouts(&cases));
                assert_eq!(sent.len(), kept_abouts(&cases).len());

                let held = served.peers.state().await.unwrap();
                assert_eq!(held.len(), cases.len());
                assert_eq!(
                    status,
                    crate::status::statuses(&held, &settings, online.as_deref())
                );
                assert_eq!(
                    crate::status::render(&sent, &settings, online.as_deref()),
                    crate::status::render(&held, &settings, online.as_deref())
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_machine_with_only_dropped_records_keeps_its_status() {
            let served = serve().await;
            let gone = MachineId::random();
            let dropped = cases()
                .into_iter()
                .find(|case| !case.kept && matches!(case.record, AnyRecord::Workspace(_)))
                .unwrap();
            served
                .store
                .lock()
                .unwrap()
                .apply(&owned_by(dropped.record, gone), gone)
                .unwrap();
            let (sent, _, _, status) = state(served.state_over_http().await);
            assert_eq!(sent, vec![]);
            assert_eq!(
                status.get(&gone),
                Some(&foundry_proto::messages::MachineStatus::Offline)
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_machine_out_of_contact_keeps_its_ended_session_and_this_one_does_not() {
            let served = serve().await;
            let peer = MachineId::random();
            let left_behind = |owner: MachineId| {
                let workspace = foundry_proto::ids::WorkspaceId::random();
                let terminal = foundry_proto::ids::TerminalId::random();
                let session = foundry_proto::ids::SessionId::random();
                let at = |version: u64, deleted: bool, kind: &str, body: serde_json::Value| {
                    serde_json::from_value::<AnyRecord>(serde_json::json!({
                        "kind": kind, "owner": owner, "version": version, "deleted": deleted, "body": body,
                    }))
                    .unwrap()
                };
                [
                    at(
                        1,
                        true,
                        "workspace",
                        serde_json::json!({
                            "id": workspace, "project": foundry_proto::ids::ProjectId::random(), "name": "fix login",
                            "branch": "fix-login", "base": "main", "setup": null,
                        }),
                    ),
                    at(
                        2,
                        true,
                        "terminal",
                        serde_json::json!({
                            "id": terminal, "workspace": workspace, "state": "exited", "exit_code": 0,
                        }),
                    ),
                    at(
                        3,
                        false,
                        "session",
                        serde_json::json!({
                            "id": session, "workspace": workspace, "terminal": terminal, "model": "opus",
                            "state": "finished", "name": null, "since": null,
                        }),
                    ),
                ]
            };
            {
                let mut store = served.store.lock().unwrap();
                for owner in [peer, served.me] {
                    for record in left_behind(owner) {
                        store.apply(&record, owner).unwrap();
                    }
                }
            }
            let (sent, ..) = state(served.state_over_http().await);
            let sent_as: Vec<_> = sent.iter().map(|r| (r.owner(), r.version())).collect();
            assert_eq!(sent_as, [(peer, 1), (peer, 2), (peer, 3)]);
            let states: Vec<_> = sent
                .iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(r) => Some(r.body.state),
                    _ => None,
                })
                .collect();
            assert_eq!(states, [foundry_proto::state::SessionState::Unreachable]);
        }
    }
}
