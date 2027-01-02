use std::fmt;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::settings::Edit;
use serde::de::{Error as _, IgnoredAny, MapAccess, Unexpected, Visitor};
use serde::{Deserialize, Deserializer};

use super::{ApiError, Body, unprocessable};
use crate::coordinator::Coordinator;

const WANTED: &str = "send {\"on\": true} or {\"on\": false}";

pub fn router(coordinator: Arc<Coordinator>) -> Router {
    Router::new()
        .route("/api/labs/detailed-sessions", post(detailed_sessions))
        .with_state(coordinator)
}

struct Switch {
    on: bool,
}

impl<'de> Deserialize<'de> for Switch {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_map(OnlyOn)
    }
}

struct OnlyOn;

impl<'de> Visitor<'de> for OnlyOn {
    type Value = Switch;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object that holds `on` once and nothing else")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Switch, A::Error> {
        if fields.next_key::<String>()?.as_deref() == Some("on") {
            let on = fields.next_value()?;
            if fields.next_key::<IgnoredAny>()?.is_none() {
                return Ok(Switch { on });
            }
        }
        Err(A::Error::invalid_type(Unexpected::Map, &self))
    }
}

async fn detailed_sessions(
    State(coordinator): State<Arc<Coordinator>>,
    sent: Result<Body<Switch>, ApiError>,
) -> Result<Response, ApiError> {
    let Body(Switch { on }) = sent.map_err(|_| unprocessable(WANTED.to_owned()))?;
    coordinator.edit(Edit::SetDetailedSessions { on }).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::Mutex;
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::messages::{DETAILED_SESSIONS_SINCE, PeerMessage};
    use foundry_proto::settings::{Machine, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::Value;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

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
        addr: std::net::SocketAddr,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    fn machine(id: MachineId, name: &str) -> Machine {
        Machine {
            id,
            name: name.into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        }
    }

    impl Served {
        async fn new(first: Option<MachineId>) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(machine(me, "studio"));
            if let Some(peer) = first {
                held.machines.push(machine(peer, "trilogy-mac"));
                held.priority = vec![peer, me];
            }
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, router(coordinator)).await.unwrap();
            });
            Self {
                _data: data,
                store,
                peers,
                addr,
                server,
            }
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        async fn send(&self, body: &str) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST /api/labs/detailed-sessions HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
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

        async fn acting_at(&self, peer: MachineId, protocol: u16) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let messages = [
                PeerMessage::Hello {
                    protocol,
                    machine: peer,
                    versions: BTreeMap::new(),
                    factory_versions: BTreeMap::new(),
                    newer_kinds: None,
                },
                PeerMessage::Records {
                    protocol,
                    records: Vec::new(),
                },
                PeerMessage::Settings {
                    protocol,
                    settings: Box::new(self.settings().for_protocol(protocol)),
                },
            ];
            for message in messages {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            tokio::spawn(async move {
                let _open = send;
                while recv.recv().await.is_some() {}
            });
            let spoke = || {
                let store = self.store.lock().unwrap();
                store.factory_catch_up(peer).unwrap().spoke
            };
            tokio::time::timeout(Duration::from_secs(10), async {
                while spoke() != Some(protocol) || !self.peers.online().contains(&peer) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the peer's copy is taken");
        }
    }

    fn error_of(body: &str) -> String {
        let value: Value = serde_json::from_str(body).unwrap();
        value["error"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn on_and_off_answer_204_and_are_what_the_fleet_then_holds() {
        let served = Served::new(None).await;
        assert!(!served.settings().detailed_sessions);
        for (body, on) in [(r#"{"on": true}"#, true), (r#"{"on": false}"#, false)] {
            assert_eq!(served.send(body).await, (204, String::new()), "{body}");
            assert_eq!(served.settings().detailed_sessions, on, "{body}");
        }
    }

    #[tokio::test]
    async fn any_other_body_is_422_and_changes_nothing() {
        let served = Served::new(None).await;
        assert_eq!(served.send(r#"{"on": true}"#).await.0, 204);
        let seq = served.settings().seq;
        for body in [
            "",
            "{",
            "{}",
            "[]",
            "[true]",
            "[false]",
            "false",
            r#"{"on": null}"#,
            r#"{"on": "false"}"#,
            r#"{"on": 0}"#,
            r#"{"off": true}"#,
            r#"{"on": false, "machine": "studio"}"#,
            r#"{"on": true, "on": false}"#,
            r#"{"on": false, "on": false}"#,
        ] {
            let (status, answer) = served.send(body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert_eq!(error_of(&answer), WANTED, "{body}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().detailed_sessions);
    }

    #[tokio::test]
    async fn an_acting_machine_below_detailed_sessions_since_is_503_and_nothing_changes() {
        let peer = MachineId::random();
        let served = Served::new(Some(peer)).await;
        served.acting_at(peer, DETAILED_SESSIONS_SINCE - 1).await;
        let seq = served.settings().seq;

        let (status, body) = served.send(r#"{"on": true}"#).await;

        assert_eq!(status, 503, "{body}");
        let error = error_of(&body);
        for said in [
            peer.to_string(),
            "detailed sessions".to_owned(),
            format!("protocol {DETAILED_SESSIONS_SINCE}"),
        ] {
            assert!(error.contains(&said), "{said}: {error}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(!served.settings().detailed_sessions);
    }
}
