use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::hex::Hex;
use foundry_proto::ids::MachineId;
use foundry_proto::messages::{BUILT_IN_REVIEW_SINCE, REVIEW_PERSONAS_SINCE};
use foundry_proto::settings::{Machine, SharedSettings};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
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
        crate::test_peer::hear(&self.peers, peer).await;
    }

    async fn ask(&self, method: &str, body: &str) -> (u16, Value) {
        let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "{method} /api/review-gate/settings HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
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

    async fn get(&self) -> Value {
        let (status, answer) = self.ask("GET", "").await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    async fn post(&self, body: Value) -> (u16, Value) {
        self.ask("POST", &body.to_string()).await
    }

    async fn saved(&self, body: Value) -> Value {
        let (status, answer) = self.post(body).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer, self.get().await);
        answer
    }

    async fn refused(&self, body: Value) -> (String, Value) {
        let before = self.settings();
        let (status, answer) = self.post(body).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(self.settings(), before);
        assert!(!answer.to_string().contains(SECRET), "{answer}");
        (
            answer["error"].as_str().unwrap_or_default().to_owned(),
            answer["field"].clone(),
        )
    }
}

const SECRET: &str = "Never repeat this.";

fn persona<'a>(view: &'a Value, id: &str) -> &'a Value {
    view["personas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|persona| persona["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn with_nothing_stored_every_persona_reads_as_its_default_in_order() {
    let view = Served::new().await.get().await;
    assert_eq!(view["built_in"], false);
    let rows: Vec<(&str, &str, bool)> = view["personas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_str().unwrap(),
                row["name"].as_str().unwrap(),
                row["on"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("bug-analyst", "Bug analyst", true),
            ("blind-reader", "Blind reader", true),
            ("test-coverage", "Test coverage", true),
            ("test-integrity", "Test integrity", false),
            ("design-system", "Design system", true),
            ("spec-traceability", "Spec traceability", true),
            ("technical-quality", "Technical quality", true),
            ("security", "Security", true),
            ("reliability", "Reliability", true),
            ("api-contract", "API contract", true),
            ("adversarial", "Adversarial", true),
        ]
    );
    let prompts = view["personas"].as_array().unwrap().iter();
    let mut defaults = BTreeSet::new();
    for row in prompts.chain([&view["shared"], &view["checker"]]) {
        assert_eq!(row["prompt"], row["default_prompt"]);
        assert_eq!(row["edited"], false);
        assert!(defaults.insert(row["default_prompt"].as_str().unwrap()));
    }
}

#[tokio::test]
async fn each_edit_is_stored_shown_and_reset_to_an_empty_family() {
    let served = Served::new().await;
    served
        .saved(json!({ "personas": { "security": { "on": false } } }))
        .await;
    served
        .saved(json!({ "personas": { "reliability": { "prompt": "Time out." } } }))
        .await;
    let view = served
        .saved(json!({ "shared": "Our rules.", "checker": "Doubt it." }))
        .await;
    assert_eq!(persona(&view, "security")["on"], false);
    assert_eq!(persona(&view, "security")["edited"], false);
    let reliability = persona(&view, "reliability");
    assert_eq!(reliability["on"], true);
    assert_eq!(reliability["edited"], true);
    assert_eq!(reliability["prompt"], "Time out.");
    assert_ne!(reliability["default_prompt"], "Time out.");
    for (part, text) in [("shared", "Our rules."), ("checker", "Doubt it.")] {
        assert_eq!(view[part]["prompt"], text);
        assert_eq!(view[part]["edited"], true);
        assert_ne!(view[part]["default_prompt"], text);
    }
    assert_eq!(
        serde_json::to_value(served.settings().review_gate).unwrap(),
        json!({
            "personas": {
                "security": { "on": false },
                "reliability": { "prompt": "Time out." },
            },
            "shared": "Our rules.",
            "checker": "Doubt it.",
        })
    );
    served
        .saved(json!({ "personas": { "security": { "on": true }, "reliability": { "prompt": null } } }))
        .await;
    served
        .saved(json!({ "shared": null, "checker": null }))
        .await;
    assert!(served.settings().review_gate.is_default());
}

#[tokio::test]
async fn a_text_saved_equal_to_its_default_is_stored_as_none() {
    let served = Served::new().await;
    let view = served.get().await;
    served
        .saved(json!({
            "personas": { "security": { "prompt": persona(&view, "security")["prompt"] } },
            "shared": view["shared"]["prompt"],
            "checker": view["checker"]["prompt"],
        }))
        .await;
    assert!(served.settings().review_gate.is_default());
}

#[tokio::test]
async fn each_refusal_has_its_words_names_its_field_and_saves_nothing() {
    let served = Served::new().await;
    let over = SECRET.repeat(1_000);
    let mut all_off = json!({});
    for row in served.get().await["personas"].as_array().unwrap() {
        all_off[row["id"].as_str().unwrap()] = json!({ "on": false });
    }
    for (body, error, field) in [
        (
            json!({ "personas": all_off }),
            "Keep at least one persona on.",
            json!("personas.adversarial.on"),
        ),
        (
            json!({ "personas": { "security": { "prompt": "" } } }),
            "This needs a prompt.",
            json!("personas.security.prompt"),
        ),
        (
            json!({ "shared": " \n" }),
            "This needs a prompt.",
            json!("shared"),
        ),
        (
            json!({ "checker": over }),
            "A prompt can be 16 KB at most.",
            json!("checker"),
        ),
        (json!({ "shared": [SECRET] }), NOT_A_TEXT, json!("shared")),
        (
            json!({ "personas": { "security": { "on": SECRET } } }),
            NOT_A_SWITCH,
            json!("personas.security.on"),
        ),
    ] {
        assert_eq!(served.refused(body).await, (error.to_owned(), field));
    }
    for body in [
        json!(SECRET),
        json!({ SECRET: 1 }),
        json!({ "personas": SECRET }),
        json!({ "personas": { SECRET: { "on": true } } }),
        json!({ "personas": { "security": { SECRET: 1 } } }),
    ] {
        let (error, _) = served.refused(body).await;
        assert!(!error.is_empty());
    }
}

#[tokio::test]
async fn an_acting_machine_below_the_constant_is_503_and_nothing_is_stored() {
    let peer = MachineId::random();
    let served = Served::led_by(peer).await;
    served.hear(peer).await;
    served
        .coordinator
        .take_settings(peer, REVIEW_PERSONAS_SINCE - 1, served.settings())
        .await
        .unwrap();
    let before = served.settings();
    let (status, answer) = served.post(json!({ "shared": SECRET })).await;
    assert_eq!(status, 503, "{answer}");
    let error = answer["error"].as_str().unwrap();
    assert!(
        error.contains(&format!(
            "a review gate setting can be edited once the acting coordinator speaks protocol \
             {REVIEW_PERSONAS_SINCE}"
        )),
        "{error}"
    );
    assert!(!error.contains(SECRET));
    assert_eq!(served.settings(), before);
}

mod the_built_in_switch {
    use super::*;

    const SILENT: &str = "Foundry cannot tell yet whether trilogy-mac can run the built-in review. Bring it online, or remove it from the fleet, then try again.";
    const OLDER: &str = "trilogy-mac runs an older Foundry, which cannot run the built-in review. Update it, or remove it from the fleet, then try again.";

    async fn beside(peer: MachineId) -> Served {
        Served::with(move |me, settings| {
            settings
                .machines
                .push(machine(peer, "trilogy-mac", "100.64.0.2"));
            settings.priority = vec![me, peer];
        })
        .await
    }

    async fn speaking(peer: MachineId, protocol: u16) -> Served {
        let served = beside(peer).await;
        served
            .coordinator
            .take_settings(peer, protocol, served.settings())
            .await
            .unwrap();
        served
    }

    #[tokio::test]
    async fn a_machine_alone_can_turn_it_on_and_off() {
        let served = Served::new().await;
        assert_eq!(served.get().await.get("built_in_refused"), None);
        let on = served.saved(json!({ "built_in": true })).await;
        assert_eq!(on["built_in"], true);
        assert_eq!(on.get("built_in_refused"), None);
        let off = served.saved(json!({ "built_in": false })).await;
        assert_eq!(off["built_in"], false);
        assert_eq!(off.get("built_in_refused"), None);
    }

    #[tokio::test]
    async fn the_page_reads_the_refusal_a_save_would_answer() {
        let served = speaking(MachineId::random(), BUILT_IN_REVIEW_SINCE - 1).await;
        assert_eq!(served.get().await["built_in_refused"], OLDER);
        let (status, answer) = served.post(json!({ "built_in": true })).await;
        assert!((400..500).contains(&status), "{status} {answer}");
        assert_eq!(answer["error"], OLDER);
        assert!(!served.settings().review_gate.built_in);
    }

    #[tokio::test]
    async fn a_machine_not_heard_from_is_named_and_a_save_is_refused() {
        let served = beside(MachineId::random()).await;
        assert_eq!(served.get().await["built_in_refused"], SILENT);
        let (status, answer) = served.post(json!({ "built_in": true })).await;
        assert!((400..500).contains(&status), "{status} {answer}");
        assert!(answer["error"].as_str().unwrap().contains("trilogy-mac"));
        assert!(!served.settings().review_gate.built_in);
    }

    #[tokio::test]
    async fn a_machine_that_can_run_it_refuses_nothing() {
        let served = speaking(MachineId::random(), BUILT_IN_REVIEW_SINCE).await;
        assert_eq!(served.get().await.get("built_in_refused"), None);
    }

    #[tokio::test]
    async fn another_edit_answers_with_the_refusal_and_one_already_on_has_none() {
        let peer = MachineId::random();
        let served = speaking(peer, REVIEW_PERSONAS_SINCE).await;
        let view = served.saved(json!({ "shared": "Our rules." })).await;
        assert_eq!(view["built_in_refused"], OLDER);
        let on = Served::with(move |me, settings| {
            settings
                .machines
                .push(machine(peer, "trilogy-mac", "100.64.0.2"));
            settings.priority = vec![me, peer];
            settings.review_gate.built_in = true;
        })
        .await;
        let view = on.get().await;
        assert_eq!(view["built_in"], true);
        assert_eq!(view.get("built_in_refused"), None);
    }
}
