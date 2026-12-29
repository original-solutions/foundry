use std::path::Path as FolderPath;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::factory::{ANTIGRAVITY_OPEN, CODEX_OPEN, GROK_OPEN, IdentityKey, Provider};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::settings::{EFFORTS, Edit, SessionDefaults, is_effort};
use serde::Deserialize;
use uuid::Uuid;

use super::{Api, ApiError, Body, carry, error, on_store, parse_id, unprocessable};
use crate::accounts::{
    Cancelled, GrokRemoval, Hidden, KeyError, Keys, NewKey, NotOrdered, SignInError, SignIns,
};
use crate::coordinator::{
    ANTIGRAVITY_HAS_NO_ACCOUNTS, Coordinator, GROK_ACCOUNT_IS_ONE_MACHINES, codex_behind,
};
use crate::secrets::{Secrets, check_value, is_web_url};
use crate::store::Store;

const CLAUDE: &str = "claude";

struct Accounts {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/accounts/order", post(order))
        .route("/api/accounts/disable", post(disable))
        .route("/api/accounts/enable", post(enable))
        .route("/api/accounts/remove", post(remove))
        .route("/api/accounts/defaults", post(defaults))
        .with_state(Arc::new(Accounts { coordinator, store }))
}

#[derive(Deserialize)]
struct Order {
    provider: Provider,
    order: Vec<IdentityKey>,
}

#[derive(Deserialize)]
struct One {
    provider: Provider,
    identity: IdentityKey,
}

fn bad(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::BAD_REQUEST, message)
}

const NO_KNOWN_PROVIDER: &str = "no provider this build knows is named";

fn known(provider: Provider) -> Result<Provider, ApiError> {
    match provider {
        Provider::Claude | Provider::Codex => Ok(provider),
        Provider::Antigravity => Err(bad(ANTIGRAVITY_HAS_NO_ACCOUNTS.to_owned())),
        Provider::Grok => Err(bad(GROK_ACCOUNT_IS_ONE_MACHINES.to_owned())),
        Provider::Unknown => Err(bad(NO_KNOWN_PROVIDER.to_owned())),
    }
}

pub(super) fn can_run(provider: Provider, codex_open: bool) -> Result<(), ApiError> {
    match provider {
        Provider::Claude => Ok(()),
        Provider::Codex if codex_open => Ok(()),
        Provider::Codex => Err(unprocessable("This build cannot run Codex yet.".to_owned())),
        Provider::Antigravity => Err(antigravity_shut()),
        Provider::Grok => Err(grok_shut()),
        Provider::Unknown => Err(unprocessable(NO_KNOWN_PROVIDER.to_owned())),
    }
}

fn antigravity_shut() -> ApiError {
    unprocessable("This build cannot run Antigravity yet.".to_owned())
}

pub(super) fn grok_shut() -> ApiError {
    unprocessable("This build cannot run Grok yet.".to_owned())
}

pub(super) fn can_start(
    provider: Provider,
    codex_open: bool,
    antigravity_open: bool,
    grok_open: bool,
) -> Result<(), ApiError> {
    if (provider == Provider::Antigravity && antigravity_open)
        || (provider == Provider::Grok && grok_open)
    {
        return Ok(());
    }
    can_run(provider, codex_open)
}

fn done() -> Response {
    StatusCode::OK.into_response()
}

impl Accounts {
    async fn send(&self, edit: Edit) -> Result<(), ApiError> {
        self.coordinator
            .edit(edit)
            .await
            .map(|_| ())
            .map_err(ApiError::from)
    }
}

async fn order(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<Order>,
) -> Result<Response, ApiError> {
    let provider = known(wanted.provider)?;
    for (at, identity) in wanted.order.iter().enumerate() {
        if wanted.order[..at].contains(identity) {
            return Err(bad(format!("{} is in the order twice", identity.as_str())));
        }
    }
    accounts
        .send(Edit::SetAccountOrder {
            provider,
            order: wanted.order,
        })
        .await?;
    Ok(done())
}

async fn disable(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<One>,
) -> Result<Response, ApiError> {
    accounts
        .send(Edit::DisableAccount {
            provider: known(wanted.provider)?,
            identity: wanted.identity,
            disabled: true,
        })
        .await?;
    Ok(done())
}

async fn enable(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<One>,
) -> Result<Response, ApiError> {
    accounts
        .send(Edit::DisableAccount {
            provider: known(wanted.provider)?,
            identity: wanted.identity,
            disabled: false,
        })
        .await?;
    Ok(done())
}

async fn remove(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<One>,
) -> Result<Response, ApiError> {
    accounts
        .send(Edit::RemoveAccount {
            provider: known(wanted.provider)?,
            identity: wanted.identity,
            removed: true,
            re_add: None,
        })
        .await?;
    Ok(done())
}

async fn defaults(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<SessionDefaults>,
) -> Result<Response, ApiError> {
    if known(wanted.known_provider().unwrap_or(Provider::Unknown))? == Provider::Codex {
        return Err(bad(
            "The defaults are for Claude. Choose Codex when you start a session.".to_owned(),
        ));
    }
    if wanted.model.trim().is_empty() {
        return Err(bad("the model is empty".to_owned()));
    }
    if !is_effort(&wanted.effort) {
        let held = on_store(&accounts.store, |store| {
            Ok(store.settings()?.accounts.defaults)
        })
        .await?;
        if held.is_none_or(|held| held.effort != wanted.effort) {
            return Err(bad(format!("the effort is none of {}", EFFORTS.join(", "))));
        }
    }
    accounts
        .send(Edit::SetAccountDefaults { defaults: wanted })
        .await?;
    Ok(done())
}

pub fn sign_in_router(api: Api, sign_ins: SignIns) -> Router {
    sign_in_bare(sign_ins, GROK_OPEN).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn sign_in_bare(sign_ins: SignIns, grok_open: bool) -> Router {
    let routes = Router::new()
        .route(
            "/api/machines/{id}/accounts/sign-in",
            post(move |sign_ins, id, body| start(sign_ins, id, body, grok_open)),
        )
        .route(
            "/api/machines/{id}/accounts/sign-in/{sign_in}",
            post(outcome),
        )
        .route(
            "/api/machines/{id}/accounts/sign-in/{sign_in}/cancel",
            post(cancel),
        );
    let routes = if grok_open {
        routes.route(
            "/api/machines/{id}/accounts/{account}/remove",
            post(remove_grok),
        )
    } else {
        routes
    };
    routes.with_state(Arc::new(sign_ins))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    provider: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    device_auth: bool,
}

const MOST_LABEL: usize = 64;

#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Claude,
    Codex { label: String, device_auth: bool },
    Antigravity,
    Grok { label: String, device_auth: bool },
}

fn typed_label(label: Option<&str>) -> Result<String, ApiError> {
    let label = label.map(str::trim).unwrap_or_default();
    if label.is_empty() || label.chars().count() > MOST_LABEL {
        return Err(bad(format!(
            "Type a name for this account, up to {MOST_LABEL} characters."
        )));
    }
    Ok(label.to_owned())
}

fn sign_in_asked(
    body: &[u8],
    codex_open: bool,
    antigravity_open: bool,
    grok_open: bool,
) -> Result<Asked, ApiError> {
    let start = serde_json::from_slice::<Start>(body).ok();
    match start {
        Some(start) if start.provider == Provider::Codex.as_str() => {
            let label = typed_label(start.label.as_deref())?;
            can_run(Provider::Codex, codex_open)?;
            Ok(Asked::Codex {
                label,
                device_auth: start.device_auth,
            })
        }
        Some(start) if start.provider == Provider::Antigravity.as_str() => {
            can_start(
                Provider::Antigravity,
                codex_open,
                antigravity_open,
                grok_open,
            )?;
            if start.label.is_some() || start.device_auth {
                return Err(bad(
                    r#"the body must be exactly {"provider": "antigravity"}"#.to_owned(),
                ));
            }
            Ok(Asked::Antigravity)
        }
        Some(start) if start.provider == Provider::Grok.as_str() => {
            can_start(Provider::Grok, codex_open, antigravity_open, grok_open)?;
            Ok(Asked::Grok {
                label: typed_label(start.label.as_deref())?,
                device_auth: start.device_auth,
            })
        }
        Some(Start {
            provider,
            label: None,
            device_auth: false,
        }) if provider == CLAUDE => Ok(Asked::Claude),
        _ => Err(bad(format!(
            r#"the body must be exactly {{"provider": "{CLAUDE}"}}"#
        ))),
    }
}

pub(super) fn refused(me: MachineId, id: &str) -> Option<Response> {
    let id = match parse_id(id, "machine", MachineId) {
        Ok(id) => id,
        Err(not_found) => return Some(not_found.into_response()),
    };
    if id != me {
        return Some(carry::misdirected(id));
    }
    None
}

async fn start(
    State(sign_ins): State<Arc<SignIns>>,
    Path(id): Path<String>,
    body: Bytes,
    grok_open: bool,
) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    started(
        &sign_ins,
        &body,
        CODEX_OPEN.sessions,
        ANTIGRAVITY_OPEN,
        grok_open,
    )
    .await
}

async fn started(
    sign_ins: &SignIns,
    body: &[u8],
    codex_open: bool,
    antigravity_open: bool,
    grok_open: bool,
) -> Response {
    let asked = match sign_in_asked(body, codex_open, antigravity_open, grok_open) {
        Ok(asked) => asked,
        Err(refused) => return refused.into_response(),
    };
    let started = match asked {
        Asked::Claude => sign_ins.start().await,
        Asked::Codex { label, device_auth } => sign_ins.start_codex(&label, device_auth).await,
        Asked::Antigravity => sign_ins.start_antigravity().await,
        Asked::Grok { label, device_auth } => sign_ins.start_grok(&label, device_auth).await,
    };
    match started {
        Ok((sign_in, terminal)) => Json(serde_json::json!({
            "sign_in": sign_in,
            "terminal": terminal,
        }))
        .into_response(),
        Err(SignInError::GrokUnset) => grok_shut().into_response(),
        Err(cause @ SignInError::Order(NotOrdered::Refused(_))) => {
            error(StatusCode::BAD_GATEWAY, cause.to_string())
        }
        Err(cause @ SignInError::Order(NotOrdered::Older(_))) => {
            error(StatusCode::SERVICE_UNAVAILABLE, cause.to_string())
        }
        Err(cause @ (SignInError::Order(NotOrdered::Passing(_)) | SignInError::Unreached)) => {
            error(StatusCode::GATEWAY_TIMEOUT, cause.to_string())
        }
        Err(cause) => {
            tracing::warn!(error = %cause, "a sign-in could not start");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the sign-in could not start; see the daemon log".to_owned(),
            )
        }
    }
}

async fn outcome(
    State(sign_ins): State<Arc<SignIns>>,
    Path((id, sign_in)): Path<(String, String)>,
) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    let sign_in = match parse_id(&sign_in, "sign-in", AccountId) {
        Ok(sign_in) => sign_in,
        Err(not_found) => return not_found.into_response(),
    };
    match sign_ins.outcome(sign_in) {
        Some(outcome) => Json(outcome).into_response(),
        None => unknown_sign_in(sign_in),
    }
}

async fn cancel(
    State(sign_ins): State<Arc<SignIns>>,
    Path((id, sign_in)): Path<(String, String)>,
) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    let sign_in = match parse_id(&sign_in, "sign-in", AccountId) {
        Ok(sign_in) => sign_in,
        Err(not_found) => return not_found.into_response(),
    };
    match sign_ins.cancel(sign_in).await {
        Cancelled::Unknown => unknown_sign_in(sign_in),
        Cancelled::Ended => StatusCode::OK.into_response(),
        Cancelled::StillOpen => still_open(),
        Cancelled::TooLate => error(
            StatusCode::CONFLICT,
            "it is too late to cancel this sign-in: its account signed in, and this machine is adding it or has added it".to_owned(),
        ),
    }
}

async fn remove_grok(
    State(sign_ins): State<Arc<SignIns>>,
    Path((id, account)): Path<(String, String)>,
) -> Response {
    if let Some(answer) = refused(sign_ins.me(), &id) {
        return answer;
    }
    let account = match parse_id(&account, "account", AccountId) {
        Ok(account) => account,
        Err(not_found) => return not_found.into_response(),
    };
    match sign_ins.remove_grok(account).await {
        Ok(GrokRemoval::Removed) => StatusCode::OK.into_response(),
        Ok(GrokRemoval::Unknown) => error(
            StatusCode::NOT_FOUND,
            format!("this machine holds no account {account}"),
        ),
        Ok(GrokRemoval::NotGrok) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Only a Grok account is removed on its own machine.".to_owned(),
        ),
        Err(cause) => {
            tracing::warn!(error = %cause, "a Grok account could not be removed");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the account was not removed; see the daemon log".to_owned(),
            )
        }
    }
}

pub(super) fn still_open() -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the sign-in's terminal could not be closed; cancel it again".to_owned(),
    )
}

fn unknown_sign_in(sign_in: AccountId) -> Response {
    error(
        StatusCode::NOT_FOUND,
        format!("no sign-in {sign_in} was started on this machine"),
    )
}

pub fn provider_keys(
    me: MachineId,
    home: &FolderPath,
    store: Arc<Mutex<Store>>,
    secrets: Arc<dyn Secrets>,
) -> Arc<Keys> {
    Arc::new(Keys::new(me, home, store, secrets, codex_behind))
}

pub fn key_router(api: Api, keys: Arc<Keys>, open: bool) -> Router {
    key_bare(keys, open).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn key_bare(keys: Arc<Keys>, open: bool) -> Router {
    if !open {
        return Router::new();
    }
    Router::new()
        .route("/api/machines/{id}/accounts/key", post(add_key))
        .with_state(keys)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBody {
    provider: String,
    id: Uuid,
    label: String,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

const NOT_A_KEY_BODY: &str =
    "the body must name a provider, an id, a label and a key, and for a Codex endpoint a url";

fn key_asked(body: &[u8]) -> Result<NewKey, ApiError> {
    let asked =
        serde_json::from_slice::<KeyBody>(body).map_err(|_| bad(NOT_A_KEY_BODY.to_owned()))?;
    if asked.provider == Provider::Antigravity.as_str() {
        return Err(unprocessable(ANTIGRAVITY_HAS_NO_ACCOUNTS.to_owned()));
    }
    if asked.provider == Provider::Grok.as_str() {
        return Err(unprocessable(
            "Foundry runs Grok on a plan only.".to_owned(),
        ));
    }
    let provider = [Provider::Claude, Provider::Codex]
        .into_iter()
        .find(|provider| provider.as_str() == asked.provider)
        .ok_or_else(|| unprocessable(NO_KNOWN_PROVIDER.to_owned()))?;
    let label = asked.label.trim();
    if label.is_empty() || label.chars().count() > MOST_LABEL {
        return Err(bad(format!(
            "the label must be 1 to {MOST_LABEL} characters"
        )));
    }
    if asked.url.is_some() && provider.is_claude() {
        return Err(bad(
            "Claude's endpoint is the machine's gateway. Set it in that machine's settings."
                .to_owned(),
        ));
    }
    let key = asked.key.unwrap_or_default();
    check_value(&key).map_err(|refused| bad(format!("the key was not stored: {refused}")))?;
    if let Some(url) = &asked.url
        && (check_value(url).is_err() || !is_web_url(url))
    {
        return Err(bad(
            "the endpoint must be an http or https URL with a host, on one line".to_owned(),
        ));
    }
    Ok(NewKey {
        provider,
        identity: IdentityKey::new("key", &asked.id.to_string()),
        label: label.to_owned(),
        key: Hidden::new(key),
        url: asked.url.map(Hidden::new),
    })
}

async fn add_key(State(keys): State<Arc<Keys>>, Path(id): Path<String>, body: Bytes) -> Response {
    if let Some(answer) = refused(keys.me(), &id) {
        return answer;
    }
    let asked = match key_asked(&body) {
        Ok(asked) => asked,
        Err(refused) => return refused.into_response(),
    };
    match keys.add(asked).await {
        Ok(record) => Json(record).into_response(),
        Err(refused @ (KeyError::Behind(_) | KeyError::Held { .. } | KeyError::Removed(_))) => {
            error(StatusCode::CONFLICT, refused.to_string())
        }
        Err(cause) => {
            tracing::warn!(error = %cause, "a key could not be added");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the key was not added; see the daemon log".to_owned(),
            )
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io;
    use std::time::Duration;

    use foundry_proto::factory::{IdentityKey, Provider};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::messages::{ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, PROTOCOL, PeerMessage};
    use foundry_proto::settings::{
        Machine, ProviderAccounts, SessionDefaults, SettingKey, SharedSettings, Stamp, StampKey,
    };
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use std::sync::Mutex;

    use super::*;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            Self::linked(settings, &[]).await
        }

        async fn linked(
            settings: impl FnOnce(MachineId, &mut SharedSettings),
            links: &[(MachineId, u16)],
        ) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(machine(me, "studio", "100.64.0.1"));
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            for (peer, protocol) in links {
                store.note_factory_link(*peer, *protocol).unwrap();
            }
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let app = router(coordinator.clone(), store.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                store,
                peers,
                coordinator,
                addr,
                _server: server,
            }
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        fn claude(&self) -> ProviderAccounts {
            self.settings()
                .accounts
                .providers
                .get(&Provider::Claude)
                .cloned()
                .unwrap_or_default()
        }

        async fn hear(&self, peer: MachineId) {
            let (ours, theirs) = Conn::pair();
            let accepting = tokio::spawn({
                let peers = self.peers.clone();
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
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            drop(theirs);
            accepting.await.unwrap();
        }

        async fn post(&self, path: &str, body: &Value) -> (u16, String) {
            let body = body.to_string();
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the route answers in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                body.to_owned(),
            )
        }
    }

    fn machine(id: MachineId, name: &str, address: &str) -> Machine {
        Machine {
            id,
            name: name.into(),
            address: address.into(),
            key: Hex::default(),
        }
    }

    fn who(n: u8) -> IdentityKey {
        IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
    }

    fn set_of(ns: &[u8]) -> BTreeSet<IdentityKey> {
        ns.iter().map(|n| who(*n)).collect()
    }

    fn holding(accounts: ProviderAccounts) -> impl FnOnce(MachineId, &mut SharedSettings) {
        move |_, settings| {
            settings
                .accounts
                .providers
                .insert(Provider::Claude, accounts);
        }
    }

    fn one(n: u8) -> Value {
        json!({ "provider": "claude", "identity": who(n) })
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    mod order {
        use super::*;

        #[tokio::test]
        async fn an_order_replaces_the_held_one_and_answers_200() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                ..ProviderAccounts::default()
            }))
            .await;
            let seq = served.settings().seq;

            let (status, body) = served
                .post(
                    "/api/accounts/order",
                    &json!({ "provider": "claude", "order": [who(3), who(1)] }),
                )
                .await;

            assert_eq!(status, 200, "{body}");
            assert_eq!(served.claude().order, vec![who(3), who(1)]);
            assert!(served.settings().seq > seq);
        }

        #[tokio::test]
        async fn an_identity_listed_twice_is_400_and_nothing_is_sent() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1)],
                ..ProviderAccounts::default()
            }))
            .await;
            let before = served.settings();

            let (status, body) = served
                .post(
                    "/api/accounts/order",
                    &json!({ "provider": "claude", "order": [who(2), who(1), who(2)] }),
                )
                .await;

            assert_eq!(status, 400, "{body}");
            assert!(error_of(&body).contains(who(2).as_str()), "{body}");
            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn a_provider_this_build_does_not_know_is_400_and_nothing_is_sent() {
            let served = Served::new(|_, _| {}).await;
            let before = served.settings();

            let (status, body) = served
                .post(
                    "/api/accounts/order",
                    &json!({ "provider": "gemini", "order": [who(1)] }),
                )
                .await;

            assert_eq!(status, 400, "{body}");
            assert_eq!(served.settings(), before);
        }
    }

    mod sets {
        use super::*;

        #[tokio::test]
        async fn disable_adds_the_identity_to_disabled_and_answers_200() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                disabled: set_of(&[1]),
                ..ProviderAccounts::default()
            }))
            .await;

            let (status, body) = served.post("/api/accounts/disable", &one(2)).await;

            assert_eq!(status, 200, "{body}");
            let held = served.claude();
            assert_eq!(held.disabled, set_of(&[1, 2]));
            assert_eq!(held.order, vec![who(1), who(2)]);
            assert!(held.removed.is_empty());
        }

        #[tokio::test]
        async fn enable_takes_the_identity_out_of_disabled_and_answers_200() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                disabled: set_of(&[1, 2]),
                ..ProviderAccounts::default()
            }))
            .await;

            let (status, body) = served.post("/api/accounts/enable", &one(1)).await;

            assert_eq!(status, 200, "{body}");
            assert_eq!(served.claude().disabled, set_of(&[2]));
        }

        #[tokio::test]
        async fn enable_of_an_identity_that_is_not_disabled_is_a_no_op_answered_200() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                disabled: set_of(&[2]),
                ..ProviderAccounts::default()
            }))
            .await;
            let before = served.settings();

            for n in [1, 9] {
                let (status, body) = served.post("/api/accounts/enable", &one(n)).await;
                assert_eq!(status, 200, "{n}: {body}");
            }

            let after = served.settings();
            assert_eq!(after.accounts, before.accounts);
            assert_eq!(after.machines, before.machines);
        }

        #[tokio::test]
        async fn remove_sent_again_after_a_half_applied_one_takes_the_identity_out_of_disabled() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                disabled: set_of(&[1, 2]),
                removed: set_of(&[1]),
                ..ProviderAccounts::default()
            }))
            .await;

            let (status, body) = served.post("/api/accounts/remove", &one(1)).await;

            assert_eq!(status, 200, "{body}");
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1]));
            assert_eq!(held.disabled, set_of(&[2]));
        }

        #[tokio::test]
        async fn remove_of_an_identity_this_copy_holds_enabled_sends_no_second_edit() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1)],
                ..ProviderAccounts::default()
            }))
            .await;
            let disabled_key = StampKey::Setting(SettingKey::AccountDisabled(Provider::Claude));
            let before = served.settings();
            assert!(!before.stamps.contains_key(&disabled_key));

            let (status, body) = served.post("/api/accounts/remove", &one(1)).await;

            assert_eq!(status, 200, "{body}");
            let after = served.settings();
            assert_eq!(after.seq, before.seq + 1);
            assert!(!after.stamps.contains_key(&disabled_key));
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1]));
            assert!(held.disabled.is_empty());
        }

        #[tokio::test]
        async fn remove_adds_the_identity_to_removed_and_takes_it_out_of_disabled() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                disabled: set_of(&[1, 2]),
                ..ProviderAccounts::default()
            }))
            .await;
            let before = served.settings();

            let (status, body) = served.post("/api/accounts/remove", &one(1)).await;

            assert_eq!(status, 200, "{body}");
            assert_eq!(served.settings().seq, before.seq + 1);
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1]));
            assert_eq!(held.disabled, set_of(&[2]));
        }

        #[tokio::test]
        async fn remove_of_an_identity_that_is_not_disabled_adds_it_to_removed() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1)],
                removed: set_of(&[3]),
                ..ProviderAccounts::default()
            }))
            .await;

            let (status, body) = served.post("/api/accounts/remove", &one(1)).await;

            assert_eq!(status, 200, "{body}");
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1, 3]));
            assert!(held.disabled.is_empty());
        }

        #[tokio::test]
        async fn a_provider_this_build_does_not_know_is_400_on_each_and_nothing_is_sent() {
            let served = Served::new(holding(ProviderAccounts {
                order: vec![who(1)],
                disabled: set_of(&[1]),
                ..ProviderAccounts::default()
            }))
            .await;
            let before = served.settings();

            for path in [
                "/api/accounts/disable",
                "/api/accounts/enable",
                "/api/accounts/remove",
            ] {
                let (status, body) = served
                    .post(path, &json!({ "provider": "gemini", "identity": who(1) }))
                    .await;
                assert_eq!(status, 400, "{path}: {body}");
            }

            assert_eq!(served.settings(), before);
        }
    }

    mod codex {
        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, FactoryBody, FactoryRecord, Plan,
        };

        use super::*;

        async fn beside_a_laptop_at(protocol: u16) -> Served {
            let laptop = MachineId::random();
            let settings = |_, settings: &mut SharedSettings| {
                settings
                    .machines
                    .push(machine(laptop, "laptop", "100.64.0.2"));
                settings.accounts.providers.insert(
                    Provider::Codex,
                    ProviderAccounts {
                        order: vec![who(1), who(2)],
                        disabled: set_of(&[1]),
                        ..ProviderAccounts::default()
                    },
                );
            };
            Served::linked(settings, &[(laptop, protocol)]).await
        }

        fn held(served: &Served) -> ProviderAccounts {
            served.settings().accounts.providers[&Provider::Codex].clone()
        }

        fn hold_account(served: &Served, n: u8, provider: Provider) {
            let mut store = served.store.lock().unwrap();
            let owner = store.settings().unwrap().machines[0].id;
            let version = store.own_next_factory_version().unwrap();
            let body = FactoryBody::Account(AccountRecord {
                id: AccountId(uuid::Uuid::from_u128(n.into())),
                owner,
                provider,
                kind: AccountKind::Subscription,
                identity: who(n),
                email: format!("{n}@example.com"),
                plan: Plan::default(),
                directory: format!("/accounts/{n}"),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            });
            let record = FactoryRecord {
                owner,
                version,
                body,
            };
            store.apply_factory(&record, owner).unwrap();
        }

        fn order() -> Value {
            json!({ "provider": "codex", "order": [who(2), who(1)] })
        }

        fn account(n: u8) -> Value {
            json!({ "provider": "codex", "identity": who(n) })
        }

        #[tokio::test]
        async fn an_order_or_enable_is_refused_beside_an_older_machine_and_changes_nothing() {
            let served = beside_a_laptop_at(AGENT_PROVIDERS_SINCE - 1).await;
            for (n, provider) in [(1, Provider::Codex), (2, Provider::Claude)] {
                hold_account(&served, n, provider);
            }
            let accounts = || served.store.lock().unwrap().accounts().unwrap();
            let before = (served.settings(), accounts());
            assert_eq!(before.1.len(), 2);
            for (path, wanted) in [
                ("/api/accounts/order", order()),
                ("/api/accounts/enable", account(1)),
            ] {
                let (status, body) = served.post(path, &wanted).await;
                assert_eq!(status, 409, "{path}: {body}");
                assert_eq!(
                    error_of(&body),
                    "laptop runs an older Foundry, which cannot run Codex. Update it, or remove \
                     it from the fleet, then try again.",
                    "{path}"
                );
                assert_eq!((served.settings(), accounts()), before, "{path}");
            }
        }

        #[tokio::test]
        async fn a_disable_and_a_remove_are_stored_beside_an_older_machine() {
            let served = beside_a_laptop_at(AGENT_PROVIDERS_SINCE - 1).await;

            let (status, body) = served.post("/api/accounts/disable", &account(2)).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(held(&served).disabled, set_of(&[1, 2]));

            let (status, body) = served.post("/api/accounts/remove", &account(1)).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(held(&served).removed, set_of(&[1]));
            assert_eq!(served.claude(), ProviderAccounts::default());
        }

        #[tokio::test]
        async fn an_order_and_an_enable_are_stored_when_every_machine_speaks_the_constant() {
            let served = beside_a_laptop_at(AGENT_PROVIDERS_SINCE).await;

            let (status, body) = served.post("/api/accounts/order", &order()).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(held(&served).order, vec![who(2), who(1)]);

            let (status, body) = served.post("/api/accounts/enable", &account(1)).await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(held(&served).disabled, set_of(&[]));
            assert_eq!(served.claude(), ProviderAccounts::default());
        }
    }

    mod defaults {
        use super::*;

        fn wanted(provider: &str, model: &str, effort: &str) -> Value {
            json!({ "provider": provider, "model": model, "effort": effort })
        }

        #[tokio::test]
        async fn defaults_on_codex_are_refused_and_the_stored_ones_stay() {
            let served = Served::new(|_, _| {}).await;
            let before = served.settings();
            let (status, body) = served
                .post(
                    "/api/accounts/defaults",
                    &wanted("codex", "gpt-5.5", "high"),
                )
                .await;
            assert_eq!(status, 400, "{body}");
            assert_eq!(
                error_of(&body),
                "The defaults are for Claude. Choose Codex when you start a session."
            );
            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn defaults_are_set_with_any_model_text_and_answer_200() {
            let served = Served::new(|_, _| {}).await;

            for effort in ["low", "medium", "high", "xhigh", "max"] {
                let (status, body) = served
                    .post(
                        "/api/accounts/defaults",
                        &wanted("claude", "claude-sonnet-5-5[1m]", effort),
                    )
                    .await;
                assert_eq!(status, 200, "{effort}: {body}");
                assert_eq!(
                    served.settings().accounts.defaults,
                    Some(SessionDefaults {
                        provider: "claude".into(),
                        model: "claude-sonnet-5-5[1m]".into(),
                        effort: effort.into(),
                    })
                );
            }
        }

        #[tokio::test]
        async fn an_effort_outside_the_five_is_400_and_nothing_is_sent() {
            let served = Served::new(|_, _| {}).await;
            let before = served.settings();

            for effort in ["", "High", "ultra", " high"] {
                let (status, body) = served
                    .post("/api/accounts/defaults", &wanted("claude", "opus", effort))
                    .await;
                assert_eq!(status, 400, "{effort:?}: {body}");
            }

            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn an_empty_model_is_400_and_nothing_is_sent() {
            let served = Served::new(|_, _| {}).await;
            let before = served.settings();

            for model in ["", "   "] {
                let (status, body) = served
                    .post("/api/accounts/defaults", &wanted("claude", model, "high"))
                    .await;
                assert_eq!(status, 400, "{model:?}: {body}");
            }

            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn a_provider_this_build_does_not_know_is_400_and_nothing_is_sent() {
            let served = Served::new(|_, _| {}).await;
            let before = served.settings();

            let (status, body) = served
                .post("/api/accounts/defaults", &wanted("gemini", "opus", "high"))
                .await;

            assert_eq!(status, 400, "{body}");
            assert_eq!(served.settings(), before);
        }
    }

    mod grok {
        use foundry_proto::settings::SessionDefaults;

        use super::*;
        use crate::coordinator::CoordinatorError;

        const ITS_OWN: &str = "A Grok account belongs to one machine.";
        const IT: Provider = Provider::Grok;

        async fn served() -> Served {
            Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                ..Default::default()
            }))
            .await
        }

        #[tokio::test]
        async fn every_account_route_refuses_it_and_the_settings_stay() {
            let served = served().await;
            let before = served.settings();
            let one = json!({ "provider": IT, "identity": who(1) });
            for (path, body) in [
                (
                    "/api/accounts/order",
                    json!({ "provider": IT, "order": [who(1)] }),
                ),
                ("/api/accounts/disable", one.clone()),
                ("/api/accounts/enable", one.clone()),
                ("/api/accounts/remove", one),
                (
                    "/api/accounts/defaults",
                    json!({ "provider": IT, "model": "grok-4.5", "effort": "high" }),
                ),
            ] {
                let (status, answer) = served.post(path, &body).await;
                assert_eq!(status, 400, "{path}: {answer}");
                assert_eq!(error_of(&answer), ITS_OWN, "{path}");
                assert_eq!(served.settings(), before, "{path}");
            }
        }

        #[tokio::test]
        async fn the_coordinator_refuses_the_same_edits_and_the_settings_stay() {
            let served = served().await;
            let before = served.settings();
            for edit in [
                Edit::SetAccountOrder {
                    provider: IT,
                    order: vec![who(1)],
                },
                Edit::AppendAccount {
                    provider: IT,
                    identity: who(1),
                },
                Edit::SetDisabledAccounts {
                    provider: IT,
                    disabled: set_of(&[1]),
                },
                Edit::DisableAccount {
                    provider: IT,
                    identity: who(1),
                    disabled: true,
                },
                Edit::DisableAccount {
                    provider: IT,
                    identity: who(1),
                    disabled: false,
                },
                Edit::SetRemovedAccounts {
                    provider: IT,
                    removed: set_of(&[1]),
                },
                Edit::RemoveAccount {
                    provider: IT,
                    identity: who(1),
                    removed: true,
                    re_add: None,
                },
                Edit::SetAccountDefaults {
                    defaults: SessionDefaults {
                        provider: IT.as_str().into(),
                        model: "grok-4.5".into(),
                        effort: "high".into(),
                    },
                },
            ] {
                let named = format!("{edit:?}");
                match served.coordinator.edit(edit).await {
                    Err(CoordinatorError::RefusedInFull { sentence, .. }) => {
                        assert_eq!(sentence, ITS_OWN, "{named}");
                    }
                    other => panic!("{named}: {other:?}"),
                }
                assert_eq!(served.settings(), before, "{named}");
            }
        }
    }

    mod antigravity {
        use foundry_proto::settings::SessionDefaults;

        use super::*;
        use crate::coordinator::CoordinatorError;

        const ITS_OWN: &str = "Antigravity uses the Google account signed in on each machine.";
        const IT: Provider = Provider::Antigravity;

        async fn served() -> Served {
            Served::new(holding(ProviderAccounts {
                order: vec![who(1), who(2)],
                ..Default::default()
            }))
            .await
        }

        #[tokio::test]
        async fn every_account_route_refuses_it_and_the_settings_stay() {
            let served = served().await;
            let before = served.settings();
            let one = json!({ "provider": IT, "identity": who(1) });
            for (path, body) in [
                (
                    "/api/accounts/order",
                    json!({ "provider": IT, "order": [who(1)] }),
                ),
                ("/api/accounts/disable", one.clone()),
                ("/api/accounts/enable", one.clone()),
                ("/api/accounts/remove", one),
                (
                    "/api/accounts/defaults",
                    json!({ "provider": IT, "model": "gemini", "effort": "high" }),
                ),
            ] {
                let (status, answer) = served.post(path, &body).await;
                assert_eq!(status, 400, "{path}: {answer}");
                assert_eq!(error_of(&answer), ITS_OWN, "{path}");
                assert_eq!(served.settings(), before, "{path}");
            }
        }

        #[tokio::test]
        async fn the_coordinator_refuses_the_same_edits_and_the_settings_stay() {
            let served = served().await;
            let before = served.settings();
            for edit in [
                Edit::SetAccountOrder {
                    provider: IT,
                    order: vec![who(1)],
                },
                Edit::AppendAccount {
                    provider: IT,
                    identity: who(1),
                },
                Edit::SetDisabledAccounts {
                    provider: IT,
                    disabled: set_of(&[1]),
                },
                Edit::DisableAccount {
                    provider: IT,
                    identity: who(1),
                    disabled: true,
                },
                Edit::DisableAccount {
                    provider: IT,
                    identity: who(1),
                    disabled: false,
                },
                Edit::SetRemovedAccounts {
                    provider: IT,
                    removed: set_of(&[1]),
                },
                Edit::RemoveAccount {
                    provider: IT,
                    identity: who(1),
                    removed: true,
                    re_add: None,
                },
                Edit::SetAccountDefaults {
                    defaults: SessionDefaults {
                        provider: IT.as_str().into(),
                        model: "gemini".into(),
                        effort: "high".into(),
                    },
                },
            ] {
                let named = format!("{edit:?}");
                match served.coordinator.edit(edit).await {
                    Err(CoordinatorError::RefusedInFull { sentence, .. }) => {
                        assert_eq!(sentence, ITS_OWN, "{named}");
                    }
                    other => panic!("{named}: {other:?}"),
                }
                assert_eq!(served.settings(), before, "{named}");
            }
        }
    }

    mod effort_on_change {
        use super::*;

        fn stored(effort: &str) -> SessionDefaults {
            SessionDefaults {
                provider: "claude".into(),
                model: "opus".into(),
                effort: effort.into(),
            }
        }

        async fn holding(effort: &str) -> Served {
            let held = stored(effort);
            Served::new(move |_, settings| settings.accounts.defaults = Some(held)).await
        }

        #[tokio::test]
        async fn a_stored_legacy_effort_sent_back_unchanged_saves_the_new_model() {
            let served = holding("hihg").await;

            let (status, body) = served
                .post(
                    "/api/accounts/defaults",
                    &json!({ "provider": "claude", "model": "sonnet", "effort": "hihg" }),
                )
                .await;

            assert_eq!(status, 200, "{body}");
            assert_eq!(
                served.settings().accounts.defaults,
                Some(SessionDefaults {
                    model: "sonnet".into(),
                    ..stored("hihg")
                })
            );
        }

        #[tokio::test]
        async fn a_changed_effort_outside_the_list_is_400_naming_the_list_over_a_legacy_one() {
            let served = holding("hihg").await;
            let before = served.settings();

            let (status, body) = served
                .post(
                    "/api/accounts/defaults",
                    &json!({ "provider": "claude", "model": "opus", "effort": "ultra" }),
                )
                .await;

            assert_eq!(status, 400, "{body}");
            assert!(body.contains("low, medium, high, xhigh, max"), "{body}");
            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn a_stored_legacy_effort_changed_to_a_listed_one_saves() {
            let served = holding("hihg").await;

            let (status, body) = served
                .post(
                    "/api/accounts/defaults",
                    &json!({ "provider": "claude", "model": "opus", "effort": "high" }),
                )
                .await;

            assert_eq!(status, 200, "{body}");
            assert_eq!(served.settings().accounts.defaults, Some(stored("high")));
        }
    }

    mod remove_in_one_edit {
        use super::*;

        async fn removed_by_an_acting_peer_that_then_closes(
            takes_out_of_disabled: bool,
        ) -> (u16, String, Served) {
            let peer = MachineId::random();
            let served = Served::new(move |me, settings| {
                settings
                    .machines
                    .push(machine(peer, "trilogy-mac", "100.64.0.2"));
                settings.priority = vec![peer, me];
                settings.accounts.providers.insert(
                    Provider::Claude,
                    ProviderAccounts {
                        order: vec![who(1), who(2)],
                        disabled: set_of(&[1]),
                        ..ProviderAccounts::default()
                    },
                );
            })
            .await;
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = served.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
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
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let held = served.settings();
            let numbering = tokio::spawn(async move {
                let mut edits = 0;
                while let Some(text) = recv.recv().await {
                    let Ok(PeerMessage::Edit {
                        id: Some(id), edit, ..
                    }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    edits += 1;
                    assert!(matches!(edit, Edit::RemoveAccount { .. }), "{edit:?}");
                    let mut copy = held;
                    copy.seq += 1;
                    let stamp = Stamp {
                        seq: copy.seq,
                        by: peer,
                    };
                    copy.numbered.insert(id, stamp);
                    copy.seen.insert(peer, copy.seq);
                    copy.account_seen.insert(peer, copy.seq);
                    let claude = copy.accounts.providers.get_mut(&Provider::Claude).unwrap();
                    claude.removed = set_of(&[1]);
                    copy.stamps.insert(
                        StampKey::Setting(SettingKey::AccountRemoved(Provider::Claude)),
                        stamp,
                    );
                    if takes_out_of_disabled {
                        claude.disabled.remove(&who(1));
                        copy.stamps.insert(
                            StampKey::Setting(SettingKey::AccountDisabled(Provider::Claude)),
                            stamp,
                        );
                    }
                    let copy = PeerMessage::Settings {
                        protocol: PROTOCOL,
                        settings: Box::new(copy),
                    };
                    send.send(serde_json::to_string(&copy).unwrap())
                        .await
                        .unwrap();
                    return edits;
                }
                edits
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !served.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }

            let (status, body) = served.post("/api/accounts/remove", &one(1)).await;

            assert_eq!(numbering.await.unwrap(), 1);
            (status, body, served)
        }

        fn no_reason(body: &str) {
            if let Ok(json) = serde_json::from_str::<Value>(body) {
                assert!(json.get("reason").is_none(), "{json}");
            }
        }

        #[tokio::test]
        async fn an_acting_peer_that_closes_its_link_after_numbering_the_remove_leaves_a_200_and_the_identity_enabled()
         {
            let (status, body, served) = removed_by_an_acting_peer_that_then_closes(true).await;

            assert_eq!(status, 200, "{body}");
            no_reason(&body);
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1]));
            assert!(held.disabled.is_empty(), "{held:?}");
        }

        #[tokio::test]
        async fn an_older_acting_peer_that_numbers_removed_only_leaves_a_200_and_the_identity_disabled()
         {
            let (status, body, served) = removed_by_an_acting_peer_that_then_closes(false).await;

            assert_eq!(status, 200, "{body}");
            no_reason(&body);
            let held = served.claude();
            assert_eq!(held.removed, set_of(&[1]));
            assert_eq!(held.disabled, set_of(&[1]));
        }
    }

    mod coordinator {
        use super::*;

        fn every_route() -> Vec<(&'static str, Value)> {
            vec![
                (
                    "/api/accounts/order",
                    json!({ "provider": "claude", "order": [who(2), who(1)] }),
                ),
                ("/api/accounts/disable", one(2)),
                ("/api/accounts/enable", one(1)),
                ("/api/accounts/remove", one(1)),
                (
                    "/api/accounts/defaults",
                    json!({ "provider": "claude", "model": "opus", "effort": "max" }),
                ),
            ]
        }

        fn assert_nothing_may_have_run(path: &str, body: &str) {
            let json: Value = serde_json::from_str(body).unwrap();
            assert!(json.get("reason").is_none(), "{path}: {json}");
        }

        async fn acted_by(peer: MachineId) -> Served {
            Served::new(move |me, settings| {
                settings
                    .machines
                    .push(machine(peer, "trilogy-mac", "100.64.0.2"));
                settings.priority = vec![peer, me];
                settings.accounts.providers.insert(
                    Provider::Claude,
                    ProviderAccounts {
                        order: vec![who(1), who(2)],
                        disabled: set_of(&[1]),
                        ..ProviderAccounts::default()
                    },
                );
            })
            .await
        }

        #[tokio::test]
        async fn each_route_answers_503_when_the_acting_machine_is_older_and_stores_nothing() {
            let peer = MachineId::random();
            let served = acted_by(peer).await;
            served.hear(peer).await;
            served
                .coordinator
                .take_settings(peer, ACCOUNTS_SINCE - 1, served.settings())
                .await
                .unwrap();
            let before = served.settings();

            for (path, request) in every_route() {
                let (status, body) = served.post(path, &request).await;
                assert_eq!(status, 503, "{path}: {body}");
                let error = error_of(&body);
                assert!(error.contains(&peer.to_string()), "{path}: {error}");
                assert!(
                    error.contains(&format!("protocol {}", ACCOUNTS_SINCE - 1)),
                    "{path}: {error}"
                );
                assert_nothing_may_have_run(path, &body);
            }

            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn enable_goes_to_the_acting_machine_even_when_this_copy_holds_the_identity_enabled()
        {
            let peer = MachineId::random();
            let served = acted_by(peer).await;
            served.hear(peer).await;
            let before = served.settings();

            let (status, body) = served.post("/api/accounts/enable", &one(2)).await;

            assert_eq!(status, 503, "{body}");
            assert!(error_of(&body).contains(&peer.to_string()), "{body}");
            assert_eq!(served.settings(), before);
        }

        #[tokio::test]
        async fn each_route_answers_503_when_the_acting_machine_is_unreachable() {
            let peer = MachineId::random();
            let served = acted_by(peer).await;
            served.hear(peer).await;
            let before = served.settings();

            for (path, request) in every_route() {
                let (status, body) = served.post(path, &request).await;
                assert_eq!(status, 503, "{path}: {body}");
                assert!(
                    error_of(&body).contains(&peer.to_string()),
                    "{path}: {body}"
                );
                assert_nothing_may_have_run(path, &body);
            }

            assert_eq!(served.settings(), before);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod agent_providers {
    use super::*;

    fn said<T>(refused: Result<T, ApiError>) -> (StatusCode, String) {
        match refused {
            Err(ApiError::Rejected(status, message)) => (status, message),
            Err(_) => panic!("not a refusal with a sentence"),
            Ok(_) => panic!("it was taken"),
        }
    }

    #[test]
    fn a_codex_sign_in_needs_a_label_of_at_most_64_characters() {
        let long = "x".repeat(65);
        for label in [
            serde_json::Value::Null,
            "".into(),
            "  ".into(),
            long.as_str().into(),
        ] {
            let body = serde_json::json!({ "provider": "codex", "label": label }).to_string();
            for open in [false, true] {
                assert_eq!(
                    said(sign_in_asked(body.as_bytes(), open, false, false)),
                    (
                        StatusCode::BAD_REQUEST,
                        "Type a name for this account, up to 64 characters.".to_owned()
                    ),
                    "{body}"
                );
            }
        }
        let missing = sign_in_asked(br#"{"provider":"codex"}"#, true, false, false);
        assert_eq!(said(missing).0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn a_codex_sign_in_with_a_label_is_taken_only_once_sessions_are_open() {
        let label = "é".repeat(64);
        let body = serde_json::json!({ "provider": "codex", "label": label }).to_string();
        assert_eq!(
            said(sign_in_asked(body.as_bytes(), false, false, false)),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "This build cannot run Codex yet.".to_owned()
            )
        );
        assert_eq!(
            sign_in_asked(body.as_bytes(), true, false, false).ok(),
            Some(Asked::Codex {
                label,
                device_auth: false
            })
        );
    }

    #[test]
    fn a_claude_sign_in_is_taken_open_or_not() {
        for open in [false, true] {
            assert_eq!(
                sign_in_asked(br#"{"provider":"claude"}"#, open, false, false).ok(),
                Some(Asked::Claude)
            );
        }
    }

    mod antigravity_route {
        use foundry_proto::ids::TerminalId;

        use super::*;
        use crate::accounts::antigravity_sign_in::{EMAIL, Rig};
        use crate::accounts::{ANTIGRAVITY_NOT_SIGNED_IN, Outcome};
        use crate::factory::held::tests::antigravity_agent::{Machine, signed_in, signed_out};
        use crate::test_log::Logged;

        async fn answered(rig: &Rig, body: &[u8]) -> (StatusCode, serde_json::Value) {
            let response = started(&rig.sign_ins, body, false, true, false).await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, serde_json::from_slice(&body).unwrap())
        }

        async fn opened(rig: &Rig) -> (AccountId, TerminalId, String) {
            let (status, body) = answered(rig, br#"{"provider":"antigravity"}"#).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body.as_object().unwrap().len(), 2, "{body}");
            let id = |name: &str| body[name].as_str().unwrap().parse().unwrap();
            rig.agy.is_up().await;
            (
                AccountId(id("sign_in")),
                TerminalId(id("terminal")),
                body.to_string(),
            )
        }

        fn machine(rig: &Rig) -> Machine {
            Machine::new(
                rig.store.clone(),
                rig.me,
                rig.agy.command(),
                rig.sign_ins.agy_changed(),
            )
        }

        #[tokio::test]
        async fn a_person_signs_in_and_the_machine_says_so() {
            let rig = Rig::new();
            let machine = machine(&rig);
            machine.holds(&[signed_out()]).await;
            let (sign_in, terminal, _) = opened(&rig).await;

            rig.agy.signs_in();
            machine.holds(&[signed_in()]).await;
            assert_eq!(rig.sign_ins.outcome(sign_in), Some(Outcome::Pending));
            rig.desk.types_exit(terminal).await;

            assert_eq!(
                serde_json::to_value(rig.outcome(sign_in).await).unwrap(),
                serde_json::json!({ "state": "machine_signed_in" })
            );
            machine.holds(&[signed_in()]).await;
            rig.assert_nothing_kept();
        }

        async fn cancelled(rig: &Rig, sign_in: AccountId) -> StatusCode {
            let path = Path((rig.me.to_string(), sign_in.to_string()));
            cancel(State(Arc::new(rig.sign_ins.clone())), path)
                .await
                .status()
        }

        #[tokio::test]
        async fn a_person_who_cancels_changes_nothing() {
            let rig = Rig::new();
            let machine = machine(&rig);
            let (sign_in, terminal, _) = opened(&rig).await;

            assert_eq!(cancelled(&rig, sign_in).await, StatusCode::OK);

            assert!(!rig.desk.holds_open(terminal));
            assert_eq!(
                rig.outcome(sign_in).await,
                Outcome::Failed {
                    reason: ANTIGRAVITY_NOT_SIGNED_IN.to_owned()
                }
            );
            machine.holds(&[signed_out()]).await;
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn a_person_who_closes_the_dialog_after_signing_in_is_signed_in() {
            let rig = Rig::new();
            let machine = machine(&rig);
            let (sign_in, terminal, _) = opened(&rig).await;
            rig.agy.signs_in();

            assert_eq!(cancelled(&rig, sign_in).await, StatusCode::OK);

            assert!(!rig.desk.holds_open(terminal));
            assert_eq!(rig.outcome(sign_in).await, Outcome::MachineSignedIn);
            assert_eq!(cancelled(&rig, sign_in).await, StatusCode::OK);
            machine.holds(&[signed_in()]).await;
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn no_email_address_is_in_a_record_an_answer_or_a_log_line() {
            let logged = Logged::everywhere();
            let rig = Rig::new();
            let machine = machine(&rig);
            let (sign_in, terminal, answer) = opened(&rig).await;
            rig.agy.signs_in();
            rig.agy.is_asked_again().await;
            rig.desk.types_exit(terminal).await;
            let outcome = serde_json::to_string(&rig.outcome(sign_in).await).unwrap();
            machine.holds(&[signed_in()]).await;

            for said in [answer, outcome, machine.record(), logged.text()] {
                assert!(!said.contains(EMAIL), "{said}");
            }
            rig.assert_nothing_kept();
        }

        #[tokio::test]
        async fn a_machine_without_agy_opens_the_terminal_that_installs_it() {
            let rig = Rig::new();
            rig.agy.is_removed();

            let (status, answer) = answered(&rig, br#"{"provider":"antigravity"}"#).await;

            assert_eq!(status, StatusCode::OK, "{answer}");
            assert!(!rig.desk.opened_nothing());
        }

        #[tokio::test]
        async fn a_label_or_a_device_auth_is_refused_and_opens_nothing() {
            for body in [
                br#"{"provider":"antigravity","label":"Work"}"#.as_slice(),
                br#"{"provider":"antigravity","device_auth":true}"#,
            ] {
                let rig = Rig::new();

                let (status, answer) = answered(&rig, body).await;

                assert!(status.is_client_error(), "{status} {answer}");
                assert!(answer["error"].is_string(), "{answer}");
                assert!(rig.desk.opened_nothing());
                rig.assert_nothing_kept();
            }
        }
    }

    mod cancel_route {
        use super::*;
        use crate::accounts::Outcome;
        use crate::accounts::codex_sign_in::Rig;

        async fn cancelled(
            rig: &Rig,
            machine: MachineId,
            sign_in: &str,
        ) -> (StatusCode, axum::body::Bytes) {
            let path = Path((machine.to_string(), sign_in.to_owned()));
            let response = cancel(State(Arc::new(rig.sign_ins.clone())), path).await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, body)
        }

        fn said(body: &[u8]) -> String {
            let body: serde_json::Value = serde_json::from_slice(body).unwrap();
            body["error"].as_str().unwrap().to_owned()
        }

        #[tokio::test]
        async fn a_running_sign_in_is_ended_with_an_empty_200_as_often_as_it_is_asked() {
            let rig = Rig::new();
            let me = rig.sign_ins.me();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

            for _ in 0..2 {
                let (status, body) = cancelled(&rig, me, &id.to_string()).await;
                assert_eq!((status, body.len()), (StatusCode::OK, 0));
            }
            let outcome = rig.outcome(id).await;
            assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
            let (status, body) = cancelled(&rig, me, &id.to_string()).await;
            assert_eq!((status, body.len()), (StatusCode::OK, 0));
        }

        #[tokio::test]
        async fn a_finished_sign_in_is_409_and_stays_signed_in() {
            let rig = Rig::new();
            rig.finishes();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            let signed_in = rig.outcome(id).await;
            assert!(
                matches!(signed_in, Outcome::SignedIn { .. }),
                "{signed_in:?}"
            );
            let records = rig.records();

            let (status, body) = cancelled(&rig, rig.sign_ins.me(), &id.to_string()).await;

            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(
                said(&body),
                "it is too late to cancel this sign-in: its account signed in, and this machine is adding it or has added it"
            );
            assert_eq!(rig.sign_ins.outcome(id), Some(signed_in));
            assert_eq!(rig.records(), records);
        }

        #[tokio::test]
        async fn a_terminal_that_stays_open_is_a_500_and_the_next_cancel_ends_it() {
            let rig = Rig::new();
            let me = rig.sign_ins.me();
            let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.plain.sticks(true);

            let (status, body) = cancelled(&rig, me, &id.to_string()).await;

            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(
                said(&body),
                "the sign-in's terminal could not be closed; cancel it again"
            );
            assert!(rig.plain.holds_open(terminal));
            rig.plain.sticks(false);

            let (status, body) = cancelled(&rig, me, &id.to_string()).await;
            assert_eq!((status, body.len()), (StatusCode::OK, 0));
            assert!(!rig.plain.holds_open(terminal));
        }

        #[tokio::test]
        async fn another_machines_sign_in_is_421_and_an_unknown_one_404() {
            let rig = Rig::new();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

            let (status, _) = cancelled(&rig, MachineId::random(), &id.to_string()).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST);
            let unknown = AccountId::random().to_string();
            let (status, body) = cancelled(&rig, rig.sign_ins.me(), &unknown).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(
                said(&body),
                format!("no sign-in {unknown} was started on this machine")
            );
            let (status, _) = cancelled(&rig, rig.sign_ins.me(), "not-an-id").await;
            assert_eq!(status, StatusCode::NOT_FOUND);

            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        }
    }

    mod codex_route {
        use super::*;
        use crate::accounts::Outcome;
        use crate::accounts::codex_sign_in::{Answer, REFUSAL, Rig};

        const WORK: &[u8] = br#"{"provider":"codex","label":"  Work ","device_auth":true}"#;

        async fn answered(rig: &Rig, open: bool) -> (StatusCode, serde_json::Value) {
            let response = started(&rig.sign_ins, WORK, open, false, false).await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, serde_json::from_slice(&body).unwrap())
        }

        fn opened(rig: &Rig) -> Vec<Vec<String>> {
            let opened = rig.plain.opened.lock().unwrap();
            opened.iter().map(|one| one.argv.clone()).collect()
        }

        #[tokio::test]
        async fn a_shut_route_starts_nothing() {
            let rig = Rig::new();

            let (status, body) = answered(&rig, false).await;

            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(
                body,
                serde_json::json!({ "error": "This build cannot run Codex yet." })
            );
            assert!(opened(&rig).is_empty());
        }

        #[tokio::test]
        async fn an_open_route_starts_codex_with_the_trimmed_label_and_its_device_auth() {
            let rig = Rig::new();
            rig.finishes();
            rig.go();

            let (status, body) = answered(&rig, true).await;

            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body["terminal"].is_string(), "{body}");
            assert_eq!(opened(&rig)[0][1..], ["login", "--device-auth"]);
            let sign_in = AccountId(body["sign_in"].as_str().unwrap().parse().unwrap());
            let outcome = rig.outcome(sign_in).await;
            assert_eq!(
                serde_json::to_value(&outcome).unwrap(),
                serde_json::json!({ "state": "signed_in", "email": "Work", "plan": {} })
            );
            assert!(matches!(outcome, Outcome::SignedIn { .. }));
        }

        #[tokio::test]
        async fn a_refused_append_answers_with_its_own_sentence() {
            for (answer, code, said) in [
                (Answer::Refuses, StatusCode::BAD_GATEWAY, REFUSAL),
                (
                    Answer::Older,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the hub is older",
                ),
            ] {
                let rig = Rig::new();
                rig.answers(answer);

                let (status, body) = answered(&rig, true).await;

                assert_eq!((status, body["error"].as_str()), (code, Some(said)));
                assert!(opened(&rig).is_empty());
                assert!(rig.records().is_empty());
            }
        }

        mod not_installed {
            use super::*;
            use crate::test_log::Logged;

            async fn asked(rig: &Rig, body: &[u8]) -> (StatusCode, serde_json::Value) {
                let response = started(&rig.sign_ins, body, true, false, false).await;
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                (status, serde_json::from_slice(&body).unwrap())
            }

            #[tokio::test]
            async fn both_kinds_of_sign_in_open_a_terminal_when_codex_is_missing() {
                for body in [
                    br#"{"provider":"codex","label":"Work"}"#.as_slice(),
                    br#"{"provider":"codex","label":"Work","device_auth":true}"#,
                ] {
                    let rig = Rig::new();
                    rig.uninstalls_codex();

                    let (status, said) = asked(&rig, body).await;

                    assert_eq!(status, StatusCode::OK, "{said}");
                    assert_eq!(opened(&rig).len(), 1);
                    assert!(rig.records().is_empty());
                }
            }

            #[tokio::test]
            async fn any_other_failure_to_open_the_terminal_is_500_and_is_logged() {
                let rig = Rig::new();
                rig.opens_no_terminal();
                let logged = Logged::default();
                let guard = logged.capture();

                let (status, said) = asked(&rig, WORK).await;

                drop(guard);
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
                assert_eq!(
                    said,
                    serde_json::json!({ "error": "the sign-in could not start; see the daemon log" })
                );
                let text = logged.text();
                assert!(text.contains("a sign-in could not start"), "{text}");
                assert!(text.contains("no room"), "{text}");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn an_unanswered_append_says_the_fleet_was_not_reached() {
            let rig = Rig::new();
            rig.answers(Answer::Hangs);

            let (status, body) = answered(&rig, true).await;

            assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
            assert_eq!(
                body["error"],
                "Foundry could not reach the rest of the fleet. Try again."
            );
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "accounts/key_tests.rs"]
mod key_accounts;

#[cfg(test)]
#[cfg(not(macos_check))]
mod grok_accounts {
    use foundry_proto::factory::{AccountRecord, AccountStatus};
    use foundry_proto::ids::TerminalId;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::accounts::grok_sign_in::{Rig, SECRET};

    struct Serving {
        rig: Rig,
        addr: std::net::SocketAddr,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Serving {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    impl Serving {
        async fn new(open: bool) -> Self {
            let rig = Rig::new();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let routes = sign_in_bare(rig.sign_ins.clone(), open);
            let server = tokio::spawn(async move {
                axum::serve(listener, routes).await.unwrap();
            });
            Self { rig, addr, server }
        }

        async fn post(&self, path: &str, body: &str) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST /api/machines/{path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            assert!(!response.contains(SECRET), "{response}");
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                body.to_owned(),
            )
        }

        async fn begins(&self) -> AccountId {
            let me = self.rig.me;
            let (status, body) = self
                .post(
                    &format!("{me}/accounts/sign-in"),
                    r#"{"provider":"grok","label":"work"}"#,
                )
                .await;
            assert_eq!(status, 200, "{body}");
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let _: TerminalId = body["terminal"]
                .as_str()
                .unwrap()
                .parse()
                .map(TerminalId)
                .unwrap();
            AccountId(body["sign_in"].as_str().unwrap().parse().unwrap())
        }

        async fn ends(&self, sign_in: AccountId) -> serde_json::Value {
            self.rig.outcome(sign_in).await;
            let me = self.rig.me;
            let (status, body) = self
                .post(&format!("{me}/accounts/sign-in/{sign_in}"), "")
                .await;
            assert_eq!(status, 200, "{body}");
            serde_json::from_str(&body).unwrap()
        }

        async fn cancels(&self, sign_in: AccountId) {
            let me = self.rig.me;
            let answer = self
                .post(&format!("{me}/accounts/sign-in/{sign_in}/cancel"), "")
                .await;
            assert_eq!(answer.0, 200, "{}", answer.1);
            self.rig.outcome(sign_in).await;
        }

        async fn removes(&self, account: AccountId) -> (u16, String) {
            let me = self.rig.me;
            self.post(&format!("{me}/accounts/{account}/remove"), "")
                .await
        }

        fn only(&self) -> AccountRecord {
            let records = self.rig.records();
            assert_eq!(records.len(), 1, "{records:?}");
            records[0].clone()
        }
    }

    #[tokio::test]
    async fn a_machine_without_grok_installs_it_and_signs_in_or_says_why_not() {
        let served = Serving::new(true).await;
        served.rig.has_no_grok();
        served.rig.installs("exit 5");
        served.rig.finishes();

        let sign_in = served.begins().await;
        let outcome = served.ends(sign_in).await;

        assert_eq!(
            outcome,
            serde_json::json!({
                "state": "failed",
                "reason": "Grok could not be installed on this machine, so no account was added. Its terminal says why.",
            })
        );
        assert_eq!(served.rig.records(), []);
        assert_eq!(served.rig.folders(), Vec::<std::path::PathBuf>::new());

        served.rig.installs_grok();
        let sign_in = served.begins().await;
        let outcome = served.ends(sign_in).await;

        assert_eq!(outcome["state"], "signed_in", "{outcome}");
        assert_eq!(served.only().status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn an_account_lives_from_its_sign_in_to_its_remove_and_comes_back() {
        let served = Serving::new(true).await;

        let cancelled = served.begins().await;
        assert_eq!(served.rig.folders().len(), 1);
        served.cancels(cancelled).await;
        assert_eq!(served.rig.records(), []);
        assert_eq!(served.rig.folders(), Vec::<std::path::PathBuf>::new());

        let first = served.begins().await;
        assert_eq!(served.rig.records(), []);
        served.rig.finishes();
        let outcome = served.ends(first).await;
        assert_eq!(outcome["state"], "signed_in", "{outcome}");
        let added = served.only();
        assert_eq!(
            (added.email.as_str(), added.status, added.removed),
            ("work", AccountStatus::Ready, false)
        );
        let folder = std::path::PathBuf::from(&added.directory);
        assert_eq!(served.rig.folders(), std::slice::from_ref(&folder));
        assert!(folder.join("auth.json").exists());

        served.rig.waits();
        let again = served.begins().await;
        served.cancels(again).await;
        assert_eq!(served.only(), added);
        assert!(folder.join("auth.json").exists());

        assert_eq!(served.removes(added.id).await.0, 200);
        let removed = served.only();
        assert_eq!(
            removed,
            AccountRecord {
                removed: true,
                ..added.clone()
            }
        );
        assert_eq!(served.rig.folders(), std::slice::from_ref(&folder));
        assert!(folder.join("auth.json").exists());
        assert_eq!(served.removes(added.id).await.0, 200);
        assert_eq!(served.only(), removed);

        let back = served.begins().await;
        assert!(served.only().removed);
        served.rig.finishes();
        let outcome = served.ends(back).await;
        assert_eq!(outcome["state"], "signed_in", "{outcome}");
        let returned = served.only();
        assert_eq!(
            (returned.id, returned.directory, returned.removed),
            (added.id, added.directory, false)
        );
        assert_eq!(served.rig.folders(), [folder]);
    }

    #[tokio::test]
    async fn an_account_this_machine_does_not_hold_is_not_found() {
        let served = Serving::new(true).await;
        let unknown = AccountId::random();
        let (status, body) = served.removes(unknown).await;
        assert_eq!(status, 404);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "error": format!("this machine holds no account {unknown}") })
        );
        let me = served.rig.me;
        assert_eq!(
            served
                .post(&format!("{me}/accounts/work/remove"), "")
                .await
                .0,
            404
        );
        let other = MachineId::random();
        assert_eq!(
            served
                .post(&format!("{other}/accounts/{unknown}/remove"), "")
                .await
                .0,
            421
        );
    }

    #[tokio::test]
    async fn an_account_of_another_provider_is_refused_and_stays() {
        for provider in [Provider::Claude, Provider::Codex] {
            let served = Serving::new(true).await;
            served.rig.has(provider, AccountStatus::Ready);
            let before = served.only();
            let (status, body) = served.removes(before.id).await;
            assert_eq!(status, 422, "{provider:?}: {body}");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({ "error": "Only a Grok account is removed on its own machine." })
            );
            assert_eq!(served.only(), before, "{provider:?}");
        }
    }

    #[tokio::test]
    async fn the_remove_route_is_not_served_while_grok_is_shut() {
        let served = Serving::new(false).await;
        served.rig.has(Provider::Grok, AccountStatus::Ready);
        let before = served.only();
        let folders = served.rig.folders();
        assert_eq!(served.removes(before.id).await, (404, String::new()));
        assert_eq!(served.only(), before);
        let me = served.rig.me;
        let sign_in = r#"{"provider":"grok","label":"work"}"#;
        let (status, _) = served
            .post(&format!("{me}/accounts/sign-in"), sign_in)
            .await;
        assert_eq!(status, 422);
        assert_eq!(served.rig.folders(), folders);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod grok {
    use super::*;

    const SHUT: &str = "This build cannot run Grok yet.";
    const WORK: &[u8] = br#"{"provider":"grok","label":" work "}"#;

    fn said<T>(refused: Result<T, ApiError>) -> (StatusCode, String) {
        match refused {
            Err(ApiError::Rejected(status, message)) => (status, message),
            Err(_) => panic!("not a refusal with a sentence"),
            Ok(_) => panic!("it was taken"),
        }
    }

    #[test]
    fn a_shut_sign_in_is_refused_whatever_else_its_body_says() {
        for body in [
            WORK,
            br#"{"provider":"grok"}"#,
            br#"{"provider":"grok","label":"work","device_auth":true}"#,
        ] {
            for others_open in [false, true] {
                assert_eq!(
                    said(sign_in_asked(body, others_open, others_open, false)),
                    (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
                );
            }
        }
    }

    #[test]
    fn an_open_sign_in_takes_a_label_and_says_which_way_it_signs_in() {
        for (body, device_auth) in [
            (WORK, false),
            (
                br#"{"provider":"grok","label":"work","device_auth":true}"#.as_slice(),
                true,
            ),
        ] {
            assert_eq!(
                sign_in_asked(body, false, false, true).ok(),
                Some(Asked::Grok {
                    label: "work".into(),
                    device_auth
                })
            );
        }
    }

    #[test]
    fn an_open_sign_in_with_no_label_or_one_too_long_is_refused() {
        let long = json(&"x".repeat(MOST_LABEL + 1));
        for body in [
            br#"{"provider":"grok"}"#.as_slice(),
            br#"{"provider":"grok","label":"  "}"#,
            long.as_bytes(),
        ] {
            assert_eq!(
                said(sign_in_asked(body, false, false, true)),
                (
                    StatusCode::BAD_REQUEST,
                    format!("Type a name for this account, up to {MOST_LABEL} characters.")
                )
            );
        }
        let most = json(&"x".repeat(MOST_LABEL));
        assert!(sign_in_asked(most.as_bytes(), false, false, true).is_ok());
    }

    fn json(label: &str) -> String {
        serde_json::json!({ "provider": "grok", "label": label }).to_string()
    }

    #[test]
    fn opening_grok_opens_no_other_sign_in() {
        for (body, name) in [
            (
                br#"{"provider":"codex","label":"work"}"#.as_slice(),
                "Codex",
            ),
            (br#"{"provider":"antigravity"}"#, "Antigravity"),
        ] {
            assert_eq!(
                said(sign_in_asked(body, false, false, true)),
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("This build cannot run {name} yet.")
                )
            );
        }
        assert_eq!(
            sign_in_asked(br#"{"provider":"claude"}"#, false, false, true).ok(),
            Some(Asked::Claude)
        );
    }

    #[test]
    fn a_build_never_runs_on_grok_and_a_start_waits_for_the_switch() {
        for others_open in [false, true] {
            assert_eq!(
                said(can_run(Provider::Grok, others_open)),
                (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
            );
            assert_eq!(
                said(can_start(Provider::Grok, others_open, others_open, false)),
                (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
            );
            assert!(can_start(Provider::Grok, others_open, others_open, true).is_ok());
        }
    }

    #[tokio::test]
    async fn a_shut_route_starts_no_terminal() {
        use crate::accounts::codex_sign_in::Rig;

        for grok_open in [false, true] {
            let rig = Rig::new();
            let response = started(&rig.sign_ins, WORK, true, true, grok_open).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({ "error": SHUT })
            );
            assert!(rig.plain.opened.lock().unwrap().is_empty());
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod antigravity {
    use super::*;

    const SHUT: &str = "This build cannot run Antigravity yet.";
    const BARE: &[u8] = br#"{"provider":"antigravity"}"#;

    fn said<T>(refused: Result<T, ApiError>) -> (StatusCode, String) {
        match refused {
            Err(ApiError::Rejected(status, message)) => (status, message),
            Err(_) => panic!("not a refusal with a sentence"),
            Ok(_) => panic!("it was taken"),
        }
    }

    #[test]
    fn a_shut_sign_in_is_refused_whatever_else_its_body_says() {
        for body in [
            BARE,
            br#"{"provider":"antigravity","label":"work"}"#,
            br#"{"provider":"antigravity","device_auth":true}"#,
        ] {
            for codex_open in [false, true] {
                assert_eq!(
                    said(sign_in_asked(body, codex_open, false, false)),
                    (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
                );
            }
        }
    }

    #[test]
    fn an_open_sign_in_takes_the_provider_alone() {
        assert_eq!(
            sign_in_asked(BARE, false, true, false).ok(),
            Some(Asked::Antigravity)
        );
        for body in [
            br#"{"provider":"antigravity","label":"work"}"#.as_slice(),
            br#"{"provider":"antigravity","device_auth":true}"#,
        ] {
            assert_eq!(
                said(sign_in_asked(body, true, true, false)),
                (
                    StatusCode::BAD_REQUEST,
                    r#"the body must be exactly {"provider": "antigravity"}"#.to_owned()
                )
            );
        }
    }

    #[test]
    fn opening_antigravity_changes_no_other_sign_in() {
        for open in [false, true] {
            assert_eq!(
                sign_in_asked(br#"{"provider":"claude"}"#, false, open, false).ok(),
                Some(Asked::Claude)
            );
            assert_eq!(
                said(sign_in_asked(
                    br#"{"provider":"codex","label":"work"}"#,
                    false,
                    open,
                    false
                )),
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "This build cannot run Codex yet.".to_owned()
                )
            );
        }
    }

    #[test]
    fn a_build_never_runs_on_antigravity_and_a_start_waits_for_the_switch() {
        for codex_open in [false, true] {
            assert_eq!(
                said(can_run(Provider::Antigravity, codex_open)),
                (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
            );
            assert_eq!(
                said(can_start(Provider::Antigravity, codex_open, false, false)),
                (StatusCode::UNPROCESSABLE_ENTITY, SHUT.to_owned())
            );
            assert!(can_start(Provider::Antigravity, codex_open, true, false).is_ok());
        }
    }

    #[tokio::test]
    async fn a_shut_route_starts_no_terminal() {
        use crate::accounts::codex_sign_in::Rig;

        let rig = Rig::new();
        let response = started(&rig.sign_ins, BARE, true, false, false).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "error": SHUT })
        );
        assert!(rig.plain.opened.lock().unwrap().is_empty());
    }
}
