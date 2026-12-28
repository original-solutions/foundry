use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{
    HostKind, HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::Project;
use foundryd::api::{self, Api};
use foundryd::clock;
use foundryd::factory::vims::admission::{AskKind, RoomAsk};
use foundryd::factory::vims::fake::real;
use foundryd::factory::vims::relay::Relay;
use foundryd::factory::vims::{FakeVims, Reply, Vims};
use foundryd::sessions::{self, Sessions};
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinHandle;

use crate::*;

const WAIT: Duration = Duration::from_secs(20);
const MADE: &str = "wsp_made";

struct Served {
    addr: SocketAddr,
    server: JoinHandle<()>,
    running: JoinHandle<()>,
    _dir: TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.abort();
        self.running.abort();
    }
}

impl Served {
    async fn of(daemon: &Daemon, vims: Arc<FakeVims>) -> Self {
        let me = daemon.id;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let terminals = Arc::new(Terminals::new(
            me,
            daemon.store.clone(),
            &data,
            data.join("foundry-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(
            me,
            daemon.store.clone(),
            &data,
            terminals.clone(),
        ));
        let sessions = Arc::new(Sessions::new(
            me,
            daemon.store.clone(),
            terminals.clone(),
            &data,
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["false".into()],
                claude_json: data.join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let mut api = Api::new(
            daemon.store.clone(),
            daemon.peers.clone(),
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let asker = foundryd::api::factory::room_asker(
            daemon.peers.clone(),
            daemon.coordinator(),
            tokio::runtime::Handle::current(),
        );
        let client: Arc<dyn Vims> = vims;
        let relay = Arc::new(Relay::new(
            me,
            daemon.store.clone(),
            dir.path().join("relay"),
            clock::system(),
            Box::new(move || Some(client.clone())),
            Some(asker),
            Arc::new(|text: &str| text.to_owned()),
        ));
        api.relay = Some(relay.clone());
        let running = tokio::spawn(relay.run());
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, api::router(api)).await.unwrap();
        });
        Self {
            addr,
            server,
            running,
            _dir: dir,
        }
    }

    async fn call(&self, method: &'static str, path: &str, body: &str) -> (u16, Value) {
        let url = format!("http://{}{path}", self.addr);
        let body = body.to_owned();
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let mut answer = if method == "GET" {
                agent.get(url).call().unwrap()
            } else {
                agent
                    .post(url)
                    .header("content-type", "application/json")
                    .send(body.as_bytes())
                    .unwrap()
            };
            let text = answer.body_mut().read_to_string().unwrap();
            (
                answer.status().as_u16(),
                serde_json::from_str(&text).unwrap_or(Value::Null),
            )
        })
        .await
        .unwrap()
    }
}

fn project() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(5))
}

fn with_vims_project(daemon: &Daemon) {
    let mut settings = daemon.settings();
    settings.seq += 1;
    settings.projects.push(Project {
        id: project(),
        name: "foundry".into(),
        repo: "https://github.com/original-solutions/foundry".into(),
    });
    settings
        .host
        .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
    settings.project_host.insert(
        project(),
        ProjectHost {
            on: false,
            paused: false,
            login: String::new(),
            options: HostOptions::Vims(VimsOptions {
                template: "portal".into(),
                gate_template: String::new(),
            }),
        },
    );
    daemon.set_settings(settings);
}

fn create_body() -> String {
    json!({
        "project": project(),
        "base": "",
        "name": "fix the flaky test",
        "machine": "vims",
        "model": "claude-opus-5-5",
        "prompt": "fix the flaky test",
    })
    .to_string()
}

fn scripted() -> Arc<FakeVims> {
    let fake = Arc::new(FakeVims::new());
    fake.on(
        "templates show",
        Reply::ok(real::template(
            "portal",
            Some("golden:abc"),
            &[("original-solutions/foundry", "/workspace/foundry")],
            Some(4),
        )),
    );
    fake.workspace(MADE);
    fake.on(
        "new",
        Reply::ok(json!({"id": "op_new", "status": "succeeded", "workspaceId": MADE}).to_string()),
    );
    for (step, id) in [
        ("fetch", "op_fetch"),
        ("branch", "op_branch"),
        ("config", "op_config"),
    ] {
        fake.when(
            "exec",
            &format!("foundry-manual-{step}"),
            Reply::ok(json!({"id": id, "status": "succeeded", "exitCode": 0}).to_string()),
        );
        fake.when("operation logs", id, Reply::ok(""));
    }
    fake
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_on_vims_is_refused_while_a_listed_machine_speaks_below_the_floor() {
    let ghost = MachineId::random();
    let fleet = Fleet::start_coordinated_with(1, &[ghost]);
    with_vims_project(&fleet.daemons[0]);
    let served = Served::of(&fleet.daemons[0], Arc::new(FakeVims::new())).await;

    let (status, body) = served.call("POST", "/api/workspaces", &create_body()).await;

    assert_eq!(status, 422, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|text| text.contains("HOST_SESSIONS_SINCE")),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_on_vims_waits_for_room_then_is_made_and_launched_when_the_coordinator_grants_it()
{
    let fleet = Fleet::start_coordinated(1);
    let daemon = &fleet.daemons[0];
    with_vims_project(daemon);
    let fake = scripted();
    let served = Served::of(daemon, fake.clone()).await;

    let (status, body) = served.call("POST", "/api/workspaces", &create_body()).await;
    assert_eq!(status, 202, "{body}");
    let reasons = body["reasons"].as_array().unwrap();
    assert!(reasons[0].as_str().unwrap().starts_with("Vims: "), "{body}");
    let (_, listed) = served.call("GET", "/api/placements", "").await;
    assert_eq!(listed["requests"].as_array().unwrap().len(), 1, "{listed}");
    assert!(fake.calls().iter().all(|call| call.command() != "new"));

    let coordinator = daemon.coordinator();
    let vims: Arc<dyn Vims> = fake.clone();
    until(STEP_BOUND, "the workspace is made", || {
        coordinator.grant_room(&[], Some(&*vims), 8, clock::system().now());
        fake.calls().iter().any(|call| call.command() == "new")
    })
    .await;
    until(STEP_BOUND, "the relay fences and launches", || {
        fake.calls()
            .iter()
            .any(|call| call.argv().iter().any(|arg| arg == "foundry-relay-launch"))
    })
    .await;
    let records = lock(&daemon.store).manual_workspaces().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].vims_id.as_deref(), Some(MADE));
    let (_, listed) = served.call("GET", "/api/placements", "").await;
    assert!(
        listed["requests"].as_array().unwrap().is_empty(),
        "{listed}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_on_vims_granted_at_once_answers_201_and_a_bad_create_is_422_with_its_field() {
    let fleet = Fleet::start_coordinated(1);
    let daemon = &fleet.daemons[0];
    with_vims_project(daemon);
    let fake = scripted();
    let served = Served::of(daemon, fake.clone()).await;
    let coordinator = daemon.coordinator();
    let vims: Arc<dyn Vims> = fake.clone();
    coordinator.room(RoomAsk {
        key: "prime".into(),
        kind: AskKind::Claim,
        vcpu: 1,
    });
    coordinator.grant_room(&[], Some(&*vims), 8, clock::system().now());

    let blank = create_body().replace("claude-opus-5-5", "  ");
    let (status, body) = served.call("POST", "/api/workspaces", &blank).await;
    assert_eq!(
        (status, body["field"].as_str()),
        (422, Some("model")),
        "{body}"
    );

    let (status, body) = served.call("POST", "/api/workspaces", &create_body()).await;
    assert_eq!(status, 201, "{body}");
    let records = lock(&daemon.store).manual_workspaces().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(
        body["id"].as_str(),
        Some(records[0].workspace.to_string().as_str())
    );

    let mut settings = daemon.settings();
    settings.seq += 1;
    settings.projects[0].repo = "https://example.invalid/original-solutions/foundry".into();
    daemon.set_settings(settings);
    let (status, body) = served.call("POST", "/api/workspaces", &create_body()).await;
    assert_eq!(
        (status, body["field"].as_str()),
        (422, Some("project")),
        "{body}"
    );
    assert_eq!(
        body["error"].as_str(),
        Some("cannot run a repo that is not on GitHub on vims"),
        "{body}"
    );
}
