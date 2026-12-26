use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use foundry_proto::settings::{AwayKind, AwaySettings, Edit};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ApiError, Body, edit_status, unprocessable, unprocessable_field};
use crate::coordinator::Coordinator;
use crate::schedule;
use crate::store::Store;

const KEYS: [&str; 3] = ["digest_at", "zone", "notify"];

pub fn router(coordinator: Arc<Coordinator>, _store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/away/settings", post(save))
        .with_state(coordinator)
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct AwaySaved {
    settings: AwaySettings,
}

fn whole(sent: &Value) -> Result<&Map<String, Value>, ApiError> {
    let Value::Object(body) = sent else {
        return Err(unprocessable(
            "the away settings are an object of digest_at, zone and notify".to_owned(),
        ));
    };
    if let Some(key) = KEYS.into_iter().find(|key| !body.contains_key(*key)) {
        return Err(unprocessable_field(
            format!("the away settings are sent whole; this edit leaves out {key}"),
            key,
        ));
    }
    if let Some(key) = body.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(unprocessable_field(
            format!("the away settings have no field {key:?}"),
            key,
        ));
    }
    Ok(body)
}

fn is_digest_time(text: &str) -> bool {
    let &[h1, h2, b':', m1, m2] = text.as_bytes() else {
        return false;
    };
    [h1, h2, m1, m2].iter().all(u8::is_ascii_digit) && [h1, h2] <= *b"23" && [m1, m2] <= *b"59"
}

fn read_digest(sent: &Value) -> Result<String, ApiError> {
    sent.as_str()
        .filter(|text| is_digest_time(text))
        .map(str::to_owned)
        .ok_or_else(|| {
            unprocessable_field(
                "the digest time is HH:MM, 00:00 to 23:59".to_owned(),
                "digest_at",
            )
        })
}

fn read_zone(sent: &Value) -> Result<String, ApiError> {
    sent.as_str()
        .filter(|name| schedule::zone(name).is_some())
        .map(str::to_owned)
        .ok_or_else(|| {
            unprocessable_field(
                format!("zone {sent} is not a time zone this build knows"),
                "zone",
            )
        })
}

fn read_notify(sent: &Value) -> Result<BTreeSet<AwayKind>, ApiError> {
    let Value::Array(kinds) = sent else {
        return Err(unprocessable_field(
            "the kinds the webhook sends are a list".to_owned(),
            "notify",
        ));
    };
    kinds
        .iter()
        .map(|kind| {
            AwayKind::deserialize(kind).map_err(|_| {
                unprocessable_field(
                    format!("{kind} is not a kind the webhook can send"),
                    "notify",
                )
            })
        })
        .collect()
}

async fn save(
    State(coordinator): State<Arc<Coordinator>>,
    Body(sent): Body<Value>,
) -> Result<Response, ApiError> {
    let body = whole(&sent)?;
    let settings = AwaySettings {
        digest_at: read_digest(&body["digest_at"])?,
        zone: read_zone(&body["zone"])?,
        notify: read_notify(&body["notify"])?,
    };
    match coordinator
        .edit(Edit::SetAway {
            settings: settings.clone(),
        })
        .await
    {
        Ok(_) => Ok(Json(AwaySaved { settings }).into_response()),
        Err(e) => Err(ApiError::Rejected(edit_status(&e), e.to_string())),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::messages::{AWAY_SINCE, PROTOCOL, PeerMessage};
    use foundry_proto::settings::{AwayKind, AwaySettings, Machine, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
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

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new() -> Self {
            Self::with(|_, _| {}).await
        }

        async fn led_by(peer: MachineId) -> Self {
            Self::with(move |me, settings| {
                settings
                    .machines
                    .push(machine(peer, "trilogy-mac", "100.64.0.2"));
                settings.priority = vec![peer, me];
            })
            .await
        }

        async fn with(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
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

        async fn post(&self, body: &Value) -> (u16, Value) {
            let body = body.to_string();
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST /api/away/settings HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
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
                serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
            )
        }

        async fn refused(&self, body: Value) -> (String, Value) {
            let before = self.settings();
            let (status, answer) = self.post(&body).await;
            assert_eq!(status, 422, "{body} answered {answer}");
            assert_eq!(self.settings(), before, "{body} was saved");
            (
                answer["error"].as_str().unwrap_or_default().to_owned(),
                answer["field"].clone(),
            )
        }
    }

    fn whole() -> Value {
        json!({
            "digest_at": "07:30",
            "zone": "Europe/London",
            "notify": ["session_stuck", "run_needs_info"],
        })
    }

    fn with(key: &str, value: Value) -> Value {
        let mut body = whole();
        body[key] = value;
        body
    }

    mod away {
        use super::*;

        #[tokio::test]
        async fn a_whole_save_goes_through_the_coordinator_and_answers_the_value_as_saved() {
            let served = Served::new().await;
            let before = served.settings();
            assert_eq!(before.away, None);

            let (status, answer) = served.post(&whole()).await;

            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, json!({ "settings": whole() }));
            let after = served.settings();
            assert_eq!(
                after.away,
                Some(AwaySettings {
                    digest_at: "07:30".into(),
                    zone: "Europe/London".into(),
                    notify: BTreeSet::from([AwayKind::SessionStuck, AwayKind::RunNeedsInfo]),
                })
            );
            assert!(after.seq > before.seq);
            assert!(after.stamps.keys().any(|key| key.setting().is_away()));
        }

        #[tokio::test]
        async fn every_kind_and_no_kind_at_all_can_be_saved() {
            let served = Served::new().await;
            let every = json!([
                "session_waiting",
                "session_stuck",
                "session_failed",
                "run_stuck",
                "run_needs_info",
                "scheduled_over_limit",
            ]);
            for (sent, kept) in [
                (every, BTreeSet::from(AwayKind::ALL)),
                (json!([]), BTreeSet::new()),
            ] {
                let (status, answer) = served.post(&with("notify", sent.clone())).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["settings"]["notify"], sent);
                assert_eq!(served.settings().away.unwrap().notify, kept);
            }
        }

        #[tokio::test]
        async fn a_key_left_out_is_422_and_names_it() {
            let served = Served::new().await;
            for key in ["digest_at", "zone", "notify"] {
                let mut body = whole();
                body.as_object_mut().unwrap().remove(key);
                let (error, field) = served.refused(body).await;
                assert_eq!(
                    error,
                    format!("the away settings are sent whole; this edit leaves out {key}")
                );
                assert_eq!(field, key);
            }
        }

        #[tokio::test]
        async fn a_key_the_settings_do_not_have_is_422_and_names_it() {
            let served = Served::new().await;
            let (error, field) = served.refused(with("webhook", json!("https://x"))).await;
            assert_eq!(error, "the away settings have no field \"webhook\"");
            assert_eq!(field, "webhook");
        }

        #[tokio::test]
        async fn a_body_that_is_not_an_object_is_422_with_no_field() {
            let served = Served::new().await;
            for body in [json!([]), json!("07:30"), json!(null)] {
                let (error, field) = served.refused(body).await;
                assert_eq!(
                    error,
                    "the away settings are an object of digest_at, zone and notify"
                );
                assert_eq!(field, Value::Null);
            }
        }

        #[tokio::test]
        async fn a_digest_time_outside_00_00_to_23_59_is_422_and_names_digest_at() {
            let served = Served::new().await;
            for bad in [
                json!("24:00"),
                json!("23:60"),
                json!("7:30"),
                json!("07:3"),
                json!("+7:30"),
                json!("07:+3"),
                json!("0730"),
                json!("07-30"),
                json!("07:30:00"),
                json!(" 07:30"),
                json!("\u{662}1:00"),
                json!(""),
                json!(730),
                json!(null),
            ] {
                let (error, field) = served.refused(with("digest_at", bad)).await;
                assert_eq!(error, "the digest time is HH:MM, 00:00 to 23:59");
                assert_eq!(field, "digest_at");
            }
        }

        #[tokio::test]
        async fn the_first_and_last_minute_of_a_day_can_be_saved() {
            let served = Served::new().await;
            for at in ["00:00", "23:59"] {
                let (status, answer) = served.post(&with("digest_at", json!(at))).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(served.settings().away.unwrap().digest_at, at);
            }
        }

        #[tokio::test]
        async fn a_zone_this_build_does_not_know_is_422_and_names_zone() {
            let served = Served::new().await;
            for (bad, shown) in [
                (json!("Mars/Olympus"), "\"Mars/Olympus\""),
                (json!(""), "\"\""),
                (json!(7), "7"),
            ] {
                let (error, field) = served.refused(with("zone", bad)).await;
                assert_eq!(
                    error,
                    format!("zone {shown} is not a time zone this build knows")
                );
                assert_eq!(field, "zone");
            }
        }

        #[tokio::test]
        async fn a_kind_this_build_does_not_know_is_refused_and_never_dropped() {
            let served = Served::new().await;
            for (bad, shown) in [
                (json!("run_exploded"), "\"run_exploded\""),
                (json!("Session stuck"), "\"Session stuck\""),
                (json!(3), "3"),
            ] {
                let (error, field) = served
                    .refused(with("notify", json!(["session_stuck", bad])))
                    .await;
                assert_eq!(error, format!("{shown} is not a kind the webhook can send"));
                assert_eq!(field, "notify");
            }
        }

        #[tokio::test]
        async fn kinds_that_are_not_a_list_are_422_and_name_notify() {
            let served = Served::new().await;
            for bad in [json!("session_stuck"), json!(null), json!({})] {
                let (error, field) = served.refused(with("notify", bad)).await;
                assert_eq!(error, "the kinds the webhook sends are a list");
                assert_eq!(field, "notify");
            }
        }

        #[tokio::test]
        async fn an_acting_machine_below_away_since_is_503_and_nothing_is_stored() {
            let peer = MachineId::random();
            let served = Served::led_by(peer).await;
            served.hear(peer).await;
            served
                .coordinator
                .take_settings(peer, AWAY_SINCE - 1, served.settings())
                .await
                .unwrap();
            let before = served.settings();

            let (status, answer) = served.post(&whole()).await;

            assert_eq!(status, 503, "{answer}");
            let error = answer["error"].as_str().unwrap_or_default();
            assert!(
                error.contains(&format!(
                    "a notification setting can be edited once the acting coordinator speaks \
                     protocol {AWAY_SINCE}"
                )),
                "{error}"
            );
            assert_eq!(served.settings(), before);
        }
    }
}
