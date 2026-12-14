use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::factory::{IdentityKey, Provider};
use foundry_proto::settings::{Edit, SessionDefaults};
use serde::Deserialize;

use super::{ApiError, Body, edit_status};
use crate::coordinator::{Coordinator, CoordinatorError};

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

struct Accounts {
    coordinator: Arc<Coordinator>,
}

pub fn router(coordinator: Arc<Coordinator>) -> Router {
    Router::new()
        .route("/api/accounts/order", post(order))
        .route("/api/accounts/disable", post(disable))
        .route("/api/accounts/enable", post(enable))
        .route("/api/accounts/remove", post(remove))
        .route("/api/accounts/defaults", post(defaults))
        .with_state(Arc::new(Accounts { coordinator }))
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

fn known(provider: Provider) -> Result<Provider, ApiError> {
    if provider == Provider::Unknown {
        return Err(bad("no provider this build knows is named".to_owned()));
    }
    Ok(provider)
}

fn still_disabled(identity: &IdentityKey, e: CoordinatorError) -> ApiError {
    ApiError::MayHaveRun(
        edit_status(&e),
        format!(
            "{} is removed, but taking it out of the disabled accounts may not have happened: \
             {e}; send remove again",
            identity.as_str()
        ),
    )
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
            .map_err(|e| ApiError::Rejected(edit_status(&e), e.to_string()))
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
    let provider = known(wanted.provider)?;
    accounts
        .send(Edit::RemoveAccount {
            provider,
            identity: wanted.identity.clone(),
            removed: true,
        })
        .await?;
    accounts
        .coordinator
        .edit(Edit::DisableAccount {
            provider,
            identity: wanted.identity.clone(),
            disabled: false,
        })
        .await
        .map_err(|e| still_disabled(&wanted.identity, e))?;
    Ok(done())
}

async fn defaults(
    State(accounts): State<Arc<Accounts>>,
    Body(wanted): Body<SessionDefaults>,
) -> Result<Response, ApiError> {
    known(wanted.known_provider().unwrap_or(Provider::Unknown))?;
    if wanted.model.trim().is_empty() {
        return Err(bad("the model is empty".to_owned()));
    }
    if !EFFORTS.contains(&wanted.effort.as_str()) {
        return Err(bad(format!("the effort is none of {}", EFFORTS.join(", "))));
    }
    accounts
        .send(Edit::SetAccountDefaults { defaults: wanted })
        .await?;
    Ok(done())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io;
    use std::time::Duration;

    use foundry_proto::factory::{IdentityKey, Provider};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::messages::{ACCOUNTS_SINCE, PROTOCOL, PeerMessage};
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
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(machine(me, "studio", "100.64.0.1"));
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let app = router(coordinator.clone());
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
                    &json!({ "provider": "codex", "order": [who(1)] }),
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
                    .post(path, &json!({ "provider": "codex", "identity": who(1) }))
                    .await;
                assert_eq!(status, 400, "{path}: {body}");
            }

            assert_eq!(served.settings(), before);
        }
    }

    mod defaults {
        use super::*;

        fn wanted(provider: &str, model: &str, effort: &str) -> Value {
            json!({ "provider": provider, "model": model, "effort": effort })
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
                .post("/api/accounts/defaults", &wanted("codex", "opus", "high"))
                .await;

            assert_eq!(status, 400, "{body}");
            assert_eq!(served.settings(), before);
        }
    }

    mod half_removed {
        use axum::body::to_bytes;

        use super::*;

        #[tokio::test]
        async fn a_failed_disabled_edit_after_remove_says_the_identity_is_removed_and_may_have_run()
        {
            let acting = MachineId::random();

            let response =
                still_disabled(&who(1), CoordinatorError::NotLinked(acting)).into_response();

            assert_eq!(response.status(), 503);
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["reason"], "may_have_run", "{json}");
            let error = json["error"].as_str().unwrap();
            assert!(error.contains(who(1).as_str()), "{error}");
            assert!(error.contains("is removed"), "{error}");
            assert!(
                error.contains("taking it out of the disabled accounts may not have happened"),
                "{error}"
            );
            assert!(!error.contains("still disabled"), "{error}");
            assert!(error.contains("send remove again"), "{error}");
            assert!(error.contains(&acting.to_string()), "{error}");
        }

        #[tokio::test]
        async fn a_remove_numbered_whose_disabled_edit_then_fails_answers_may_have_run_through_the_route()
         {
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
                while let Some(text) = recv.recv().await {
                    let Ok(PeerMessage::Edit {
                        id: Some(id), edit, ..
                    }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    assert!(matches!(edit, Edit::RemoveAccount { .. }), "{edit:?}");
                    let mut copy = held;
                    copy.seq += 1;
                    let stamp = Stamp {
                        seq: copy.seq,
                        by: peer,
                    };
                    copy.numbered.insert(id, stamp);
                    copy.accounts
                        .providers
                        .get_mut(&Provider::Claude)
                        .unwrap()
                        .removed = set_of(&[1]);
                    let copy = PeerMessage::Settings {
                        protocol: PROTOCOL,
                        settings: Box::new(copy),
                    };
                    send.send(serde_json::to_string(&copy).unwrap())
                        .await
                        .unwrap();
                    return;
                }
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

            numbering.await.unwrap();
            assert_eq!(status, 503, "{body}");
            let json: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["reason"], "may_have_run", "{json}");
            let error = json["error"].as_str().unwrap();
            assert!(error.contains(who(1).as_str()), "{error}");
            assert!(error.contains("send remove again"), "{error}");
            assert_eq!(served.claude().removed, set_of(&[1]));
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
