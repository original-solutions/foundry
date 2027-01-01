use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{Edit, Limits};
use foundry_proto::units::Bytes;
use serde::Deserialize;

use super::{
    ApiError, Body, listed_machine, on_store, parse_id, unprocessable, unprocessable_field,
};
use crate::coordinator::Coordinator;
use crate::store::Store;

/// What the limits routes act on: the coordinator that sends the edit and the store whose
/// machine list says whether to send it.
struct Held {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

/// The limits routes. The caller guards them as it guards the rest of the API.
pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/machines/limits", post(set_fleet))
        .route("/api/machines/{id}/limits", post(set))
        .route("/api/machines/{id}/limits/clear", post(clear))
        .route("/api/machines/{id}/pause", post(pause))
        .with_state(Arc::new(Held { coordinator, store }))
}

/// A field the UI leaves blank is `null` or missing; it reaches [`checked`] as `None`.
#[derive(Deserialize)]
struct Wanted {
    #[serde(default)]
    max_sessions: Option<f64>,
    #[serde(default)]
    max_load_per_core: Option<f64>,
    #[serde(default)]
    min_free_disk_gb: Option<f64>,
}

/// `gb` gigabytes (10^9 bytes) as bytes, rounded down, read from the number's shortest decimal
/// text so no float error creeps in. `None` when it is negative, not finite or past `u64`.
fn gb_to_bytes(gb: f64) -> Option<u64> {
    if !gb.is_finite() || gb < 0.0 {
        return None;
    }
    if gb == 0.0 {
        // Also -0.0, which prints as "-0".
        return Some(0);
    }
    // Display never uses an exponent for an f64.
    let text = format!("{gb}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut digits: String = fraction.chars().take(9).collect();
    while digits.len() < 9 {
        digits.push('0');
    }
    let whole: u64 = whole.parse().ok()?;
    let fraction: u64 = digits.parse().ok()?;
    whole.checked_mul(1_000_000_000)?.checked_add(fraction)
}

/// The limits `wanted` asks for, or why they are refused.
fn checked(wanted: &Wanted) -> Result<Limits, ApiError> {
    let max_sessions = match wanted.max_sessions {
        None => Limits::NO_MAX_SESSIONS,
        Some(sessions)
            if sessions.is_finite()
                && sessions.fract() == 0.0
                && sessions >= 0.0
                && sessions <= f64::from(u32::MAX) =>
        {
            sessions as u32
        }
        Some(_) => {
            return Err(unprocessable_field(
                format!(
                    "the maximum sessions is a whole number from 0 to {}",
                    u32::MAX
                ),
                "max_sessions",
            ));
        }
    };
    let max_load_per_core = match wanted.max_load_per_core {
        None => Limits::NO_MAX_LOAD_PER_CORE,
        Some(load) if load.is_finite() && load > 0.0 => load,
        Some(_) => {
            return Err(unprocessable_field(
                "the maximum load per core is a number above 0".to_owned(),
                "max_load_per_core",
            ));
        }
    };
    let min_free_disk = match wanted.min_free_disk_gb {
        None => Limits::NO_MIN_FREE_DISK,
        Some(gb) => match gb_to_bytes(gb) {
            Some(bytes) => Bytes(bytes),
            None => {
                return Err(unprocessable_field(
                    "the minimum free disk is a number of gigabytes, 0 or more".to_owned(),
                    "min_free_disk_gb",
                ));
            }
        },
    };
    Ok(Limits {
        max_sessions,
        max_load_per_core,
        min_free_disk,
    })
}

fn turned_off(wanted: &Wanted, limits: &Limits, fleet: Option<&Limits>) -> Option<&'static str> {
    let fleet = fleet?;
    if wanted.max_sessions.is_some()
        && limits.max_sessions == Limits::NO_MAX_SESSIONS
        && fleet.max_sessions != Limits::NO_MAX_SESSIONS
    {
        return Some("max_sessions");
    }
    if wanted.max_load_per_core.is_some()
        && limits.max_load_per_core == Limits::NO_MAX_LOAD_PER_CORE
        && fleet.max_load_per_core != Limits::NO_MAX_LOAD_PER_CORE
    {
        return Some("max_load_per_core");
    }
    (wanted.min_free_disk_gb.is_some()
        && limits.min_free_disk == Limits::NO_MIN_FREE_DISK
        && fleet.min_free_disk != Limits::NO_MIN_FREE_DISK)
        .then_some("min_free_disk_gb")
}

/// `404` unless the machine list holds `id`.
async fn listed(held: &Held, id: &str) -> Result<MachineId, ApiError> {
    let id = parse_id(id, "machine", MachineId)?;
    let settings = on_store(&held.store, |store| store.settings()).await?;
    listed_machine(&settings, id)?;
    Ok(id)
}

async fn send(held: &Held, edit: Edit) -> Result<Response, ApiError> {
    match held.coordinator.edit(edit).await {
        Ok(_) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => Err(e.into()),
    }
}

async fn set(
    State(held): State<Arc<Held>>,
    Path(id): Path<String>,
    Body(wanted): Body<Wanted>,
) -> Result<Response, ApiError> {
    let machine = listed(&held, &id).await?;
    let limits = checked(&wanted)?;
    let settings = on_store(&held.store, |store| store.settings()).await?;
    if let Some(field) = turned_off(&wanted, &limits, settings.fleet_limits.as_ref()) {
        return Err(unprocessable_field(
            "a machine cannot turn a fleet limit off: give another value, or leave it blank to \
             follow the fleet"
                .to_owned(),
            field,
        ));
    }
    if limits == Limits::NONE {
        return Err(unprocessable(
            "set at least one limit, or clear the limits".to_owned(),
        ));
    }
    send(&held, Edit::SetLimits { machine, limits }).await
}

async fn set_fleet(
    State(held): State<Arc<Held>>,
    Body(wanted): Body<Wanted>,
) -> Result<Response, ApiError> {
    let limits = Some(checked(&wanted)?).filter(|limits| *limits != Limits::NONE);
    send(&held, Edit::SetFleetLimits { limits }).await
}

async fn clear(
    State(held): State<Arc<Held>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let machine = listed(&held, &id).await?;
    send(&held, Edit::RemoveLimits { machine }).await
}

#[derive(Deserialize)]
struct Pause {
    paused: bool,
}

async fn pause(
    State(held): State<Arc<Held>>,
    Path(id): Path<String>,
    Body(wanted): Body<Pause>,
) -> Result<Response, ApiError> {
    let machine = listed(&held, &id).await?;
    send(
        &held,
        Edit::SetPaused {
            machine,
            paused: wanted.paused,
        },
    )
    .await
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io;
    use std::time::Duration;

    use foundry_proto::messages::PeerMessage;
    use foundry_proto::record::{AnyRecord, MachineSample, Record};
    use foundry_proto::settings::{Machine, Project, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::sync::{Conn, Dialer, Peers};
    use foundry_proto::hex::Hex;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    /// One machine's coordinator and store, its limits routes served on a loopback port, and,
    /// when asked for, the rest of the API beside them.
    struct Served {
        _data: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        /// A machine that acts alone, holding the settings `settings` makes and listing itself
        /// as `studio`.
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            Self::start(settings, false).await
        }

        /// [`Self::new`] with the API's routes served beside the limits routes.
        async fn with_api(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            Self::start(settings, true).await
        }

        async fn start(settings: impl FnOnce(MachineId, &mut SharedSettings), api: bool) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(Machine {
                id: me,
                name: "studio".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            });
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let mut app = router(coordinator, store.clone());
            if api {
                // Nothing is started: no holder or agent runs, the paths are never used.
                let terminals = Arc::new(crate::terminals::Terminals::new(
                    me,
                    store.clone(),
                    data.path(),
                    "foundry-holder".into(),
                ));
                let workspaces = Arc::new(crate::workspaces::Workspaces::new(
                    me,
                    store.clone(),
                    data.path(),
                    terminals.clone(),
                ));
                let config = crate::sessions::Config {
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: data.path().join(".claude.json"),
                    hook_port: 9,
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                    sandbox: None,
                };
                let sessions = Arc::new(crate::sessions::Sessions::new(
                    me,
                    store.clone(),
                    terminals.clone(),
                    data.path(),
                    config,
                ));
                let api = crate::api::Api::new(
                    store.clone(),
                    peers.clone(),
                    terminals,
                    workspaces,
                    sessions,
                    vec![],
                );
                app = app.merge(crate::api::router(api));
            }
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                me,
                store,
                peers,
                addr,
                _server: server,
            }
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        /// `(status, body)` of a POST of `body` (none when `None`) to `path`.
        async fn post(&self, path: &str, body: Option<&str>) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.unwrap_or_default();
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

        /// The limits route of `id` given `body`.
        async fn limit(&self, id: impl std::fmt::Display, body: &Value) -> (u16, String) {
            self.post(
                &format!("/api/machines/{id}/limits"),
                Some(&body.to_string()),
            )
            .await
        }

        async fn clear(&self, id: impl std::fmt::Display) -> (u16, String) {
            self.post(&format!("/api/machines/{id}/limits/clear"), None)
                .await
        }

        /// `peer` says hello and sends nothing, so it is heard from, then its link drops: it
        /// acts, and an edit has nowhere to go.
        async fn hear(&self, peer: MachineId) {
            crate::test_peer::hear(&self.peers, peer).await;
        }

        /// Stores `owner`'s newest sample, as its sampler or sync would.
        fn sample(&self, owner: MachineId, sessions: u32, load: f64, free_disk: u64) {
            let mut store = self.store.lock().unwrap();
            let version = if owner == self.me {
                store.own_next_version().unwrap()
            } else {
                store.versions().unwrap().get(&owner).copied().unwrap_or(0) + 1
            };
            let record = AnyRecord::MachineSample(Record {
                owner,
                version,
                deleted: false,
                body: MachineSample {
                    load_per_core: load,
                    free_memory: Bytes(8_000_000_000),
                    free_data_volume: Bytes(free_disk),
                    sessions,
                    ..MachineSample::fixture()
                },
            });
            assert_eq!(
                store.apply(&record, owner).unwrap(),
                crate::store::Applied::Stored
            );
        }

        /// The samples of `owners` the store holds, in that order, as `place` takes them.
        fn samples(&self, owners: &[MachineId]) -> Vec<Record<MachineSample>> {
            let store = self.store.lock().unwrap();
            owners
                .iter()
                .flat_map(|owner| store.since(*owner, 0).unwrap())
                .filter_map(|r| match r {
                    AnyRecord::MachineSample(s) => Some(s),
                    _ => None,
                })
                .collect()
        }
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    fn wanted(sessions: Value, load: Value, disk: Value) -> Value {
        json!({ "max_sessions": sessions, "max_load_per_core": load, "min_free_disk_gb": disk })
    }

    #[test]
    fn gigabytes_become_exact_bytes_rounded_down() {
        assert_eq!(gb_to_bytes(20.0), Some(20_000_000_000));
        assert_eq!(gb_to_bytes(0.0), Some(0));
        assert_eq!(gb_to_bytes(-0.0), Some(0));
        assert_eq!(gb_to_bytes(4.35), Some(4_350_000_000));
        assert_eq!(gb_to_bytes(0.1), Some(100_000_000));
        assert_eq!(gb_to_bytes(0.000_000_001), Some(1));
        assert_eq!(gb_to_bytes(0.000_000_001_9), Some(1));
        assert_eq!(gb_to_bytes(0.000_000_000_9), Some(0));
        assert_eq!(
            gb_to_bytes(18_446_744_073.0),
            Some(18_446_744_073_000_000_000)
        );
    }

    #[test]
    fn gigabytes_that_are_negative_not_finite_or_past_u64_have_no_bytes() {
        for gb in [
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            18_446_744_074.0,
            1e30,
        ] {
            assert_eq!(gb_to_bytes(gb), None, "{gb}");
        }
    }

    #[tokio::test]
    async fn limits_set_are_stored_with_the_disk_in_bytes_and_answer_204() {
        let served = Served::new(|_, _| {}).await;

        let (status, body) = served
            .limit(served.me, &wanted(json!(4), json!(1.5), json!(20)))
            .await;

        assert_eq!(status, 204, "{body}");
        assert_eq!(
            served.settings().limits[&served.me],
            Limits {
                max_sessions: 4,
                max_load_per_core: 1.5,
                min_free_disk: Bytes(20_000_000_000),
            }
        );
    }

    #[tokio::test]
    async fn no_sessions_is_taken_and_pauses_the_machine_for_placement() {
        let other = MachineId::random();
        let served = Served::new(|_, _| {}).await;

        let (status, body) = served
            .limit(served.me, &wanted(json!(0), json!(1.5), json!(20)))
            .await;

        assert_eq!(status, 204, "{body}");
        assert_eq!(served.settings().limits[&served.me].max_sessions, 0);
        // Idle, and still passed over for a busier machine with no limits.
        served.sample(served.me, 0, 0.1, 100_000_000_000);
        served.sample(other, 3, 0.9, 100_000_000_000);
        let online = BTreeSet::from([served.me, other]);
        let placed = crate::placement::place(
            &served.samples(&[served.me, other]),
            &served.settings().limits,
            &online,
            &BTreeSet::new(),
            None,
            crate::placement::Work::Other,
        );
        assert_eq!(placed, Ok(other));
    }

    #[tokio::test]
    async fn the_most_sessions_a_u32_holds_is_taken() {
        let served = Served::new(|_, _| {}).await;

        let (status, body) = served
            .limit(
                served.me,
                &wanted(json!(4_294_967_295_u64), json!(1), json!(1)),
            )
            .await;

        assert_eq!(status, 204, "{body}");
        assert_eq!(served.settings().limits[&served.me].max_sessions, u32::MAX);
    }

    #[tokio::test]
    async fn a_whole_number_written_with_a_fraction_is_taken_and_a_fractional_disk_is_exact() {
        let served = Served::new(|_, _| {}).await;

        let (status, body) = served
            .limit(served.me, &wanted(json!(3.0), json!(0.25), json!(4.35)))
            .await;

        assert_eq!(status, 204, "{body}");
        let limits = &served.settings().limits[&served.me];
        assert_eq!(limits.max_sessions, 3);
        assert_eq!(limits.min_free_disk, Bytes(4_350_000_000));
    }

    #[tokio::test]
    async fn a_set_then_a_clear_leaves_the_machine_with_no_limits() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .limit(served.me, &wanted(json!(2), json!(1), json!(0)))
            .await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().limits.contains_key(&served.me));

        let (status, body) = served.clear(served.me).await;

        assert_eq!(status, 204, "{body}");
        assert!(!served.settings().limits.contains_key(&served.me));
    }

    #[tokio::test]
    async fn limits_that_are_refused_answer_422_with_an_error_and_send_nothing() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        let bad = [
            wanted(json!(2.5), json!(1), json!(1)),
            wanted(json!(-1), json!(1), json!(1)),
            wanted(json!(4_294_967_296_u64), json!(1), json!(1)),
            wanted(json!(2), json!(0), json!(1)),
            wanted(json!(2), json!(-0.5), json!(1)),
            wanted(json!(2), json!(1), json!(-1)),
            wanted(json!(2), json!(1), json!(1e30)),
            wanted(json!("two"), json!(1), json!(1)),
            json!({}),
        ];
        for body in &bad {
            let (status, answer) = served.limit(served.me, body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert!(!error_of(&answer).is_empty(), "{body}: {answer}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().limits.is_empty());
    }

    #[tokio::test]
    async fn every_refusal_names_the_field_it_refuses_by_its_key() {
        let served = Served::new(|_, _| {}).await;
        let field_of = |body: &str| {
            let json: Value = serde_json::from_str(body).unwrap();
            json["field"].as_str().map(str::to_owned)
        };
        let cases = [
            (wanted(json!(2.5), json!(1), json!(1)), "max_sessions"),
            (wanted(json!(2), json!(0), json!(1)), "max_load_per_core"),
            (wanted(json!(2), json!(1), json!(-1)), "min_free_disk_gb"),
        ];
        for (body, field) in &cases {
            let (status, answer) = served.limit(served.me, body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert_eq!(
                field_of(&answer).as_deref(),
                Some(*field),
                "{body}: {answer}"
            );
        }
    }

    #[tokio::test]
    async fn one_limit_alone_is_stored_with_the_other_two_as_no_limit() {
        let cases = [
            wanted(json!(0), json!(null), json!(null)),
            wanted(json!(null), json!(2), json!(null)),
            wanted(json!(null), json!(null), json!(5)),
            json!({ "max_sessions": 0 }),
            json!({ "max_load_per_core": 2 }),
            json!({ "min_free_disk_gb": 5 }),
        ];
        for body in &cases {
            let served = Served::new(|_, _| {}).await;

            let (status, answer) = served.limit(served.me, body).await;

            assert_eq!(status, 204, "{body}: {answer}");
            assert!(served.settings().limits.contains_key(&served.me), "{body}");
        }
    }

    #[tokio::test]
    async fn a_limit_left_blank_beside_set_ones_is_stored_as_no_limit() {
        let served = Served::new(|_, _| {}).await;
        let cases = [
            (
                wanted(json!(2), json!(null), json!(1)),
                Limits {
                    max_sessions: 2,
                    max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                    min_free_disk: Bytes(1_000_000_000),
                },
            ),
            (
                wanted(json!(2), json!(1), json!(null)),
                Limits {
                    max_sessions: 2,
                    max_load_per_core: 1.0,
                    min_free_disk: Limits::NO_MIN_FREE_DISK,
                },
            ),
            (
                json!({ "max_sessions": 2, "max_load_per_core": 1 }),
                Limits {
                    max_sessions: 2,
                    max_load_per_core: 1.0,
                    min_free_disk: Limits::NO_MIN_FREE_DISK,
                },
            ),
            (
                wanted(json!(null), json!(1), json!(1)),
                Limits {
                    max_sessions: Limits::NO_MAX_SESSIONS,
                    max_load_per_core: 1.0,
                    min_free_disk: Bytes(1_000_000_000),
                },
            ),
        ];
        for (body, stored) in &cases {
            let (status, answer) = served.limit(served.me, body).await;
            assert_eq!(status, 204, "{body}: {answer}");
            assert_eq!(&served.settings().limits[&served.me], stored, "{body}");
        }
    }

    #[tokio::test]
    async fn every_limit_blank_is_refused_without_a_field_and_sends_nothing() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        for body in [wanted(json!(null), json!(null), json!(null)), json!({})] {
            let (status, answer) = served.limit(served.me, &body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            let json: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(
                json["error"], "set at least one limit, or clear the limits",
                "{body}"
            );
            assert_eq!(json.get("field"), None, "{body}: {answer}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().limits.is_empty());
    }

    #[tokio::test]
    async fn every_limit_at_its_no_limit_value_is_refused_as_every_limit_blank_is() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        for body in [
            json!({ "min_free_disk_gb": 0 }),
            json!({ "max_sessions": 4294967295u32 }),
            json!({ "max_load_per_core": f64::MAX }),
            wanted(json!(4294967295u32), json!(f64::MAX), json!(0)),
        ] {
            let (status, answer) = served.limit(served.me, &body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            let json: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(
                json["error"], "set at least one limit, or clear the limits",
                "{body}"
            );
            assert_eq!(json.get("field"), None, "{body}: {answer}");
        }
        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().limits.is_empty());
    }

    #[tokio::test]
    async fn a_given_limit_out_of_range_beside_blank_ones_is_refused_as_before() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        let cases = [
            (
                json!({ "max_sessions": -1 }),
                "the maximum sessions is a whole number from 0 to 4294967295",
                "max_sessions",
            ),
            (
                json!({ "max_load_per_core": 0 }),
                "the maximum load per core is a number above 0",
                "max_load_per_core",
            ),
            (
                json!({ "min_free_disk_gb": -1 }),
                "the minimum free disk is a number of gigabytes, 0 or more",
                "min_free_disk_gb",
            ),
        ];
        for (body, error, field) in &cases {
            let (status, answer) = served.limit(served.me, body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            let json: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(json["error"], *error, "{body}");
            assert_eq!(json["field"], *field, "{body}");
        }
        assert_eq!(served.settings().seq, seq);
    }

    #[tokio::test]
    async fn a_pause_alone_passes_the_machine_over_and_a_load_limit_alone_takes_sessions() {
        let other = MachineId::random();
        let served = Served::new(move |_, settings| {
            settings.machines.push(Machine {
                id: other,
                name: "mini".into(),
                address: "100.64.0.3".into(),
                key: Hex::default(),
            });
        })
        .await;

        let (status, body) = served.limit(served.me, &json!({ "max_sessions": 0 })).await;
        assert_eq!(status, 204, "{body}");
        let (status, body) = served
            .limit(other, &json!({ "max_load_per_core": 2 }))
            .await;
        assert_eq!(status, 204, "{body}");

        let limits = served.settings().limits;
        assert_eq!(
            limits[&served.me],
            Limits {
                max_sessions: 0,
                max_load_per_core: f64::MAX,
                min_free_disk: Bytes(0),
            }
        );
        served.sample(served.me, 0, 0.1, 100_000_000_000);
        served.sample(other, 3, 1.0, 0);
        let online = BTreeSet::from([served.me, other]);
        let placed = crate::placement::place(
            &served.samples(&[served.me, other]),
            &limits,
            &online,
            &BTreeSet::new(),
            None,
            crate::placement::Work::Other,
        );
        assert_eq!(placed, Ok(other));
    }

    #[tokio::test]
    async fn a_session_limit_out_of_range_is_refused_with_the_range_from_0() {
        let served = Served::new(|_, _| {}).await;
        for sessions in [json!(-1), json!(4_294_967_296_u64), json!(0.5)] {
            let (status, answer) = served
                .limit(served.me, &wanted(sessions.clone(), json!(1), json!(1)))
                .await;
            assert_eq!(status, 422, "{sessions}: {answer}");
            assert_eq!(
                error_of(&answer),
                "the maximum sessions is a whole number from 0 to 4294967295",
                "{sessions}"
            );
        }
    }

    #[tokio::test]
    async fn a_machine_the_list_does_not_hold_is_404_and_nothing_is_sent() {
        let served = Served::new(|_, _| {}).await;
        let seq = served.settings().seq;
        for id in [MachineId::random().to_string(), "not-an-id".to_owned()] {
            let (status, body) = served
                .limit(&id, &wanted(json!(2), json!(1), json!(1)))
                .await;
            assert_eq!(status, 404, "{id}: {body}");
            assert!(!error_of(&body).is_empty(), "{body}");
            let (status, body) = served.clear(&id).await;
            assert_eq!(status, 404, "{id}: {body}");
            assert!(!error_of(&body).is_empty(), "{body}");
        }
        assert_eq!(served.settings().seq, seq);
    }

    #[tokio::test]
    async fn limits_the_coordinator_cannot_send_answer_503_and_change_nothing() {
        let peer = MachineId::random();
        let served = Served::new(move |me, settings| {
            settings.machines.push(Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            });
            settings.priority = vec![peer, me];
        })
        .await;
        served.hear(peer).await;
        let seq = served.settings().seq;

        let (status, body) = served
            .limit(served.me, &wanted(json!(2), json!(1), json!(1)))
            .await;
        assert_eq!(status, 503, "{body}");
        assert!(error_of(&body).contains(&peer.to_string()), "{body}");
        let (status, body) = served.clear(served.me).await;
        assert_eq!(status, 503, "{body}");

        assert_eq!(served.settings().seq, seq);
        assert!(served.settings().limits.is_empty());
    }

    #[tokio::test]
    async fn a_machine_over_the_limits_set_through_the_route_is_skipped() {
        let other = MachineId::random();
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .limit(served.me, &wanted(json!(2), json!(1), json!(20)))
            .await;
        assert_eq!(status, 204, "{body}");
        // This machine is at its session limit; the other has no limits to be over.
        served.sample(served.me, 2, 0.1, 100_000_000_000);
        served.sample(other, 9, 5.0, 1);
        let online = BTreeSet::from([served.me, other]);

        let placed = crate::placement::place(
            &served.samples(&[served.me, other]),
            &served.settings().limits,
            &online,
            &BTreeSet::new(),
            None,
            crate::placement::Work::Other,
        );

        assert_eq!(placed, Ok(other));
    }

    #[tokio::test]
    async fn a_machine_under_the_limits_set_through_the_route_is_picked() {
        let served = Served::new(|_, _| {}).await;
        let (status, body) = served
            .limit(served.me, &wanted(json!(2), json!(1), json!(20)))
            .await;
        assert_eq!(status, 204, "{body}");
        served.sample(served.me, 1, 0.1, 100_000_000_000);
        let online = BTreeSet::from([served.me]);

        let placed = crate::placement::place(
            &served.samples(&[served.me]),
            &served.settings().limits,
            &online,
            &BTreeSet::new(),
            None,
            crate::placement::Work::Other,
        );

        assert_eq!(placed, Ok(served.me));
    }

    #[tokio::test]
    async fn with_every_machine_over_its_limits_a_choose_waits_with_reasons_in_the_ui_wording() {
        let project = foundry_proto::ids::ProjectId::random();
        let served = Served::with_api(move |_, settings| {
            settings.projects.push(Project {
                id: project,
                name: "demo".into(),
                repo: "/tmp/demo.git".into(),
                login: None,
            });
        })
        .await;
        let (status, body) = served
            .limit(served.me, &wanted(json!(2), json!(1), json!(20)))
            .await;
        assert_eq!(status, 204, "{body}");
        served.sample(served.me, 2, 0.1, 100_000_000_000);

        let (status, body) = served
            .post(
                "/api/workspaces",
                Some(
                    &json!({
                        "project": project, "base": "main", "name": "x",
                        "machine": "choose", "model": "claude-sonnet-5-5",
                    })
                    .to_string(),
                ),
            )
            .await;

        assert_eq!(status, 202, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        let online = BTreeSet::from([served.me]);
        let Err(reasons) = crate::placement::place(
            &served.samples(&[served.me]),
            &served.settings().limits,
            &online,
            &BTreeSet::new(),
            None,
            crate::placement::Work::Other,
        ) else {
            panic!("a machine at its limit was placed");
        };
        let worded: Vec<String> = reasons.iter().map(|r| r.text("studio")).collect();
        assert_eq!(worded, ["studio: sessions 2 at limit 2"]);
        assert_eq!(answer["reasons"], json!(worded));
    }

    mod machine_pause {
        use foundry_proto::messages::MACHINE_PAUSE_SINCE;

        use super::*;

        fn listing(peer: MachineId) -> impl FnOnce(MachineId, &mut SharedSettings) {
            move |me, settings| {
                settings.machines.push(Machine {
                    id: peer,
                    name: "trilogy-mac".into(),
                    address: "100.64.0.2".into(),
                    key: Hex::default(),
                });
                settings.priority = vec![peer, me];
            }
        }

        impl Served {
            async fn pause(&self, id: impl std::fmt::Display, body: &Value) -> (u16, String) {
                self.post(
                    &format!("/api/machines/{id}/pause"),
                    Some(&body.to_string()),
                )
                .await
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
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let spoke = self
                        .store
                        .lock()
                        .unwrap()
                        .factory_catch_up(peer)
                        .unwrap()
                        .spoke;
                    if spoke == Some(protocol) && self.peers.online().contains(&peer) {
                        return;
                    }
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "the peer's copy was not taken"
                    );
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }

        #[tokio::test]
        async fn a_pause_and_an_unpause_answer_204_and_leave_the_limits_as_they_were() {
            let served = Served::new(|_, _| {}).await;
            let (status, body) = served
                .limit(served.me, &wanted(json!(4), json!(1.5), json!(20)))
                .await;
            assert_eq!(status, 204, "{body}");
            let limits = served.settings().limits;

            let (status, body) = served.pause(served.me, &json!({ "paused": true })).await;
            assert_eq!(status, 204, "{body}");
            assert!(body.is_empty(), "{body}");
            assert_eq!(served.settings().paused, BTreeSet::from([served.me]));
            assert_eq!(served.settings().limits, limits);

            let (status, body) = served.pause(served.me, &json!({ "paused": false })).await;
            assert_eq!(status, 204, "{body}");
            assert!(served.settings().paused.is_empty());
            assert_eq!(served.settings().limits, limits);
        }

        #[tokio::test]
        async fn a_pause_of_a_machine_the_list_does_not_hold_is_404_and_changes_nothing() {
            let served = Served::new(|_, _| {}).await;
            let seq = served.settings().seq;
            for id in [MachineId::random().to_string(), "not-an-id".to_owned()] {
                for paused in [true, false] {
                    let (status, body) = served.pause(&id, &json!({ "paused": paused })).await;
                    assert_eq!(status, 404, "{id}: {body}");
                    assert!(!error_of(&body).is_empty(), "{body}");
                }
            }
            assert_eq!(served.settings().seq, seq);
            assert!(served.settings().paused.is_empty());
        }

        #[tokio::test]
        async fn a_pause_body_without_a_paused_bool_is_refused_and_changes_nothing() {
            let served = Served::new(|_, _| {}).await;
            let seq = served.settings().seq;
            for body in [
                json!({}),
                json!({ "paused": "yes" }),
                json!({ "paused": null }),
            ] {
                let (status, answer) = served.pause(served.me, &body).await;
                assert!((400..500).contains(&status), "{body}: {status} {answer}");
            }
            assert_eq!(served.settings().seq, seq);
            assert!(served.settings().paused.is_empty());
        }

        #[tokio::test]
        async fn a_pause_while_the_acting_machine_speaks_below_machine_pause_since_is_503_and_changes_nothing()
         {
            let peer = MachineId::random();
            let served = Served::new(listing(peer)).await;
            served.acting_at(peer, MACHINE_PAUSE_SINCE - 1).await;
            let seq = served.settings().seq;

            let (status, body) = served.pause(served.me, &json!({ "paused": true })).await;
            assert_eq!(status, 503, "{body}");
            let error = error_of(&body);
            assert!(error.contains(&peer.to_string()), "{error}");
            assert!(error.contains("machine pause"), "{error}");
            assert!(
                error.contains(&format!("protocol {MACHINE_PAUSE_SINCE}")),
                "{error}"
            );

            assert_eq!(served.settings().seq, seq);
            assert!(served.settings().paused.is_empty());
        }
    }

    mod fleet_limits {
        use super::*;

        async fn fleet(served: &Served, body: Value) -> (u16, String) {
            served
                .post("/api/machines/limits", Some(&body.to_string()))
                .await
        }

        #[tokio::test]
        async fn a_fleet_limit_is_stored_once_and_no_machine_gets_its_own() {
            let served = Served::new(|_, _| {}).await;
            let (status, body) = fleet(
                &served,
                json!({ "max_sessions": 2, "max_load_per_core": 2.0, "min_free_disk_gb": 50 }),
            )
            .await;
            assert_eq!(status, 204, "{body}");
            let held = served.settings();
            let stored = Limits {
                max_sessions: 2,
                max_load_per_core: 2.0,
                min_free_disk: Bytes(50_000_000_000),
            };
            assert_eq!(held.fleet_limits.as_ref(), Some(&stored));
            assert!(held.limits.is_empty());
            assert_eq!(held.limits_in_effect()[&served.me], stored);
        }

        #[tokio::test]
        async fn a_machine_cannot_send_a_value_that_would_turn_a_fleet_limit_off() {
            let fleets = Limits {
                max_sessions: 2,
                max_load_per_core: 2.0,
                min_free_disk: Bytes(50_000_000_000),
            };
            let served = Served::new(|_, held| held.fleet_limits = Some(fleets)).await;
            let limits = format!("/api/machines/{}/limits", served.me);
            let own =
                json!({ "max_sessions": 4, "max_load_per_core": 1.5, "min_free_disk_gb": 20 });
            for (field, none) in [
                ("max_sessions", json!(Limits::NO_MAX_SESSIONS)),
                ("max_load_per_core", json!(Limits::NO_MAX_LOAD_PER_CORE)),
                ("min_free_disk_gb", json!(0)),
            ] {
                let mut sent = own.clone();
                sent[field] = none;
                let (status, body) = served.post(&limits, Some(&sent.to_string())).await;
                assert_eq!(status, 422, "{field}: {body}");
                let answer: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(answer["field"], field);
                assert!(served.settings().limits.is_empty());
            }
            for field in ["max_sessions", "max_load_per_core", "min_free_disk_gb"] {
                let mut sent = own.clone();
                sent[field] = Value::Null;
                let (status, body) = served.post(&limits, Some(&sent.to_string())).await;
                assert_eq!(status, 204, "{field}: {body}");
            }
        }

        #[tokio::test]
        async fn a_machine_may_send_no_disk_minimum_where_the_fleet_has_none() {
            let served = Served::new(|_, held| {
                held.fleet_limits = Some(Limits {
                    max_sessions: 2,
                    ..Limits::NONE
                });
            })
            .await;
            let (status, body) = served
                .post(
                    &format!("/api/machines/{}/limits", served.me),
                    Some(&json!({ "max_sessions": 4, "min_free_disk_gb": 0 }).to_string()),
                )
                .await;
            assert_eq!(status, 204, "{body}");
        }

        #[tokio::test]
        async fn every_fleet_limit_blank_clears_them() {
            let served = Served::new(|_, held| {
                held.fleet_limits = Some(Limits {
                    max_sessions: 2,
                    ..Limits::NONE
                });
            })
            .await;
            let (status, body) = fleet(
                &served,
                json!({ "max_sessions": null, "max_load_per_core": null, "min_free_disk_gb": null }),
            )
            .await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(served.settings().fleet_limits, None);
        }

        #[tokio::test]
        async fn a_refused_fleet_limit_names_its_field_and_stores_nothing() {
            let served = Served::new(|_, _| {}).await;
            let (status, body) = fleet(
                &served,
                json!({ "max_sessions": 2, "max_load_per_core": 0, "min_free_disk_gb": null }),
            )
            .await;
            assert_eq!(status, 422, "{body}");
            let answer: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(answer["field"], "max_load_per_core");
            assert_eq!(served.settings().fleet_limits, None);
        }

        #[tokio::test]
        async fn a_fleet_limit_of_no_sessions_pauses_each_machine_without_its_own() {
            let other = MachineId::random();
            let served = Served::new(|_, held| {
                held.limits.insert(
                    other,
                    Limits {
                        max_sessions: 3,
                        ..Limits::NONE
                    },
                );
            })
            .await;
            let (status, body) = fleet(
                &served,
                json!({ "max_sessions": 0, "max_load_per_core": null, "min_free_disk_gb": null }),
            )
            .await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(
                crate::factory::placing::paused(&served.settings()),
                [served.me].into()
            );
        }
    }
}
