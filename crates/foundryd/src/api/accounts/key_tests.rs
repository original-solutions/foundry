use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::AGENT_PROVIDERS_SINCE;
use foundry_proto::settings::Machine;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::accounts::key_name;
use crate::coordinator::codex_behind;
use crate::secrets::MemorySecrets;
use crate::store::Store;
use crate::test_log::Logged;

const MARKER: &str = "sk-marker-1d90c7be5a224f63";
const PROXY: &str = "https://proxy-marker.test/v1";
const ID: &str = "0d3c2f0e-6f8a-4c55-9a53-6a6f0a5f3c11";
const OTHER: &str = "7be1c7a4-1b0c-4a5f-8f43-0f6f6f1c9a22";
const CLAUDE_URL: &str =
    "Claude's endpoint is the machine's gateway. Set it in that machine's settings.";
const NOT_A_URL: &str = "the endpoint must be an http or https URL with a host, on one line";

struct Serving {
    _data: tempfile::TempDir,
    me: MachineId,
    peer: MachineId,
    store: Arc<Mutex<Store>>,
    secrets: Arc<MemorySecrets>,
    addr: SocketAddr,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn machine(id: MachineId, name: &str) -> Machine {
    Machine {
        id,
        name: name.to_owned(),
        address: "100.64.0.1".to_owned(),
        key: Default::default(),
    }
}

impl Serving {
    async fn new(open: bool) -> Self {
        let data = tempfile::tempdir().unwrap();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines = vec![machine(me, "studio"), machine(peer, "laptop")];
        store.apply_settings(settings).unwrap();
        store
            .note_factory_link(peer, AGENT_PROVIDERS_SINCE)
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let secrets = Arc::new(MemorySecrets::default());
        let keys = Arc::new(Keys::new(
            me,
            data.path(),
            store.clone(),
            secrets.clone(),
            codex_behind,
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, key_bare(keys, open)).await.unwrap();
        });
        Self {
            _data: data,
            me,
            peer,
            store,
            secrets,
            addr,
            server,
        }
    }

    async fn post(&self, to: MachineId, body: &str) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "POST /api/machines/{to}/accounts/key HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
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

    async fn add(&self, body: &Value) -> (u16, String) {
        self.post(self.me, &body.to_string()).await
    }

    async fn added(&self, body: &Value) -> AccountRecord {
        let (status, answer) = self.add(body).await;
        assert_eq!(status, 200, "{answer}");
        serde_json::from_str(&answer).unwrap()
    }

    async fn refuses(&self, body: &Value) -> String {
        let (status, answer) = self.add(body).await;
        assert!((400..500).contains(&status), "{status}: {answer}");
        assert!(!answer.contains(MARKER), "{answer}");
        assert!(!answer.contains("proxy-marker"), "{answer}");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer.as_object().unwrap().len(), 1, "{answer}");
        answer["error"].as_str().unwrap().to_owned()
    }

    fn records(&self) -> Vec<AccountRecord> {
        self.store.lock().unwrap().accounts().unwrap()
    }

    fn holds_nothing(&self) {
        assert_eq!(self.records(), vec![]);
        assert_eq!(self.secrets.names().unwrap(), Vec::<String>::new());
        assert!(
            std::fs::read_dir(self._data.path().join("accounts"))
                .map_or(true, |mut entries| entries.next().is_none())
        );
    }
}

fn claude() -> Value {
    json!({"provider": "claude", "id": ID, "label": "Work key", "key": MARKER})
}

fn codex() -> Value {
    json!({"provider": "codex", "id": ID, "label": "Work key", "key": MARKER})
}

fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}

fn without(mut body: Value, field: &str) -> Value {
    body.as_object_mut().unwrap().remove(field);
    body
}

#[tokio::test]
async fn a_claude_key_answers_its_record_and_is_kept_under_its_local_id() {
    let on = Serving::new(true).await;
    let record = on.added(&claude()).await;
    assert_eq!(record.identity.as_str(), format!("key/{ID}"));
    assert_eq!(record.email, "Work key");
    assert_eq!(record.kind, AccountKind::ApiKey);
    assert_eq!(record.status, AccountStatus::Failed);
    assert_eq!(on.records(), vec![record.clone()]);
    assert_eq!(
        on.secrets.get(&key_name(record.id)).unwrap().as_deref(),
        Some(MARKER)
    );
}

#[tokio::test]
async fn a_codex_key_is_a_ready_key_and_with_a_url_a_ready_endpoint() {
    let on = Serving::new(true).await;
    let key = on.added(&codex()).await;
    assert_eq!(key.kind, AccountKind::ApiKey);
    assert_eq!(key.status, AccountStatus::Ready);
    let body = with(with(codex(), "url", json!(PROXY)), "id", json!(OTHER));
    let (status, answer) = on.add(&body).await;
    assert_eq!(status, 200, "{answer}");
    assert!(!answer.contains("proxy-marker"), "{answer}");
    let endpoint: AccountRecord = serde_json::from_str(&answer).unwrap();
    assert_eq!(endpoint.kind, AccountKind::Endpoint);
    assert_eq!(endpoint.status, AccountStatus::Ready);
    assert_eq!(
        on.secrets
            .get(&format!("provider-url:{}", endpoint.id))
            .unwrap()
            .as_deref(),
        Some(PROXY)
    );
}

#[tokio::test]
async fn an_identity_already_held_or_removed_is_refused_in_the_specs_words() {
    let on = Serving::new(true).await;
    let record = on.added(&claude()).await;
    let again = with(claude(), "key", json!("sk-another-key"));
    assert_eq!(
        on.refuses(&again).await,
        "Work key is already on studio. Remove it to use another key."
    );
    assert_eq!(on.records(), vec![record.clone()]);
    {
        let mut store = on.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .removed
            .insert(IdentityKey::new("key", OTHER));
        store.apply_settings(settings).unwrap();
    }
    let removed = with(
        with(claude(), "id", json!(OTHER)),
        "label",
        json!("Old key"),
    );
    assert_eq!(
        on.refuses(&removed).await,
        "Old key was removed. Add the key as a new account."
    );
    assert_eq!(on.secrets.names().unwrap(), vec![key_name(record.id)]);
    assert_eq!(
        on.secrets.get(&key_name(record.id)).unwrap().as_deref(),
        Some(MARKER)
    );
}

#[tokio::test]
async fn a_machine_below_the_protocol_refuses_the_add_and_nothing_is_kept() {
    let on = Serving::new(true).await;
    on.store
        .lock()
        .unwrap()
        .note_factory_link(on.peer, AGENT_PROVIDERS_SINCE - 1)
        .unwrap();
    let said = on.refuses(&claude()).await;
    assert!(said.contains("laptop"), "{said}");
    on.holds_nothing();
}

#[tokio::test]
async fn a_url_with_claude_or_no_key_or_that_is_no_web_url_is_refused() {
    let on = Serving::new(true).await;
    assert_eq!(
        on.refuses(&with(claude(), "url", json!(PROXY))).await,
        CLAUDE_URL
    );
    let endpoint = with(codex(), "url", json!(PROXY));
    assert_eq!(
        on.refuses(&without(endpoint.clone(), "key")).await,
        on.refuses(&with(endpoint, "key", json!(""))).await
    );
    for url in [
        "",
        "proxy-marker.test/v1",
        "ftp://proxy-marker.test",
        "https://",
        "https://proxy-marker.test/v1\nhttps://b.test",
    ] {
        assert_eq!(
            on.refuses(&with(codex(), "url", json!(url))).await,
            NOT_A_URL,
            "{url:?}"
        );
    }
    on.holds_nothing();
}

#[tokio::test]
async fn a_label_is_trimmed_and_holds_1_to_64_characters() {
    let on = Serving::new(true).await;
    for label in [String::new(), "  \t ".to_owned(), "é".repeat(65)] {
        assert_eq!(
            on.refuses(&with(claude(), "label", json!(label))).await,
            "the label must be 1 to 64 characters"
        );
    }
    on.holds_nothing();
    let longest = "é".repeat(64);
    let body = with(claude(), "label", json!(format!("  {longest} ")));
    assert_eq!(on.added(&body).await.email, longest);
}

#[tokio::test]
async fn a_body_of_another_shape_is_refused_in_one_text_that_quotes_none_of_it() {
    let on = Serving::new(true).await;
    let mut said = Vec::new();
    for body in [
        String::new(),
        MARKER.to_owned(),
        json!(MARKER).to_string(),
        without(claude(), "provider").to_string(),
        without(claude(), "id").to_string(),
        without(claude(), "label").to_string(),
        with(claude(), "id", json!(MARKER)).to_string(),
        with(claude(), "key", json!([MARKER])).to_string(),
        with(claude(), MARKER, json!(MARKER)).to_string(),
    ] {
        let (status, answer) = on.post(on.me, &body).await;
        assert_eq!(status, 400, "{answer}");
        said.push(answer);
    }
    assert!(said.iter().all(|text| text == &said[0]), "{said:?}");
    assert!(!said[0].contains(MARKER), "{}", said[0]);
    on.refuses(&with(claude(), "provider", json!(MARKER))).await;
    on.refuses(&with(claude(), "key", json!(format!("{MARKER}\nmore"))))
        .await;
    on.holds_nothing();
}

#[tokio::test]
async fn an_add_naming_another_machine_is_421_and_keeps_nothing() {
    let on = Serving::new(true).await;
    let (status, answer) = on.post(on.peer, &claude().to_string()).await;
    assert_eq!(status, 421, "{answer}");
    assert!(!answer.contains(MARKER), "{answer}");
    on.holds_nothing();
}

#[tokio::test]
async fn the_route_is_not_there_while_codex_sessions_are_not_open() {
    let on = Serving::new(false).await;
    let (status, _) = on.add(&claude()).await;
    assert_eq!(status, 404);
    on.holds_nothing();
}

#[tokio::test]
async fn an_added_key_and_its_url_are_in_no_log_line_record_or_answer() {
    let log = Logged::everywhere();
    let on = Serving::new(true).await;
    let body = with(codex(), "url", json!(PROXY));
    let (status, answer) = on.add(&body).await;
    assert_eq!(status, 200);
    let (_, refused) = on.add(&body).await;
    let (_, unread) = on.post(on.me, &format!("{body}}}")).await;
    let records = serde_json::to_string(&on.records()).unwrap();
    for text in [answer, refused, unread, records, log.text()] {
        assert!(!text.contains(MARKER), "a key was shown");
        assert!(!text.contains("proxy-marker"), "a URL was shown");
    }
}

mod grok {
    use super::*;

    #[tokio::test]
    async fn a_key_for_grok_is_refused_as_a_plan_only_and_nothing_is_kept() {
        let on = Serving::new(true).await;
        for body in [claude(), codex()] {
            let body = with(body, "provider", json!("grok"));
            let (status, answer) = on.add(&body).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(
                serde_json::from_str::<Value>(&answer).unwrap(),
                json!({ "error": "Foundry runs Grok on a plan only." })
            );
            on.holds_nothing();
        }
    }
}

mod antigravity {
    use super::*;

    #[tokio::test]
    async fn a_key_for_antigravity_is_refused_in_its_own_sentence_and_nothing_is_kept() {
        let on = Serving::new(true).await;
        for body in [claude(), codex()] {
            let body = with(body, "provider", json!("antigravity"));
            let (status, answer) = on.add(&body).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(
                serde_json::from_str::<Value>(&answer).unwrap(),
                json!({ "error": "Antigravity uses the Google account signed in on each machine." })
            );
            on.holds_nothing();
        }
    }
}
