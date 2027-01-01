use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundryd::api::{self, Api};
use foundryd::github_http::{Http, Reply, Request};
use foundryd::github_sign_in::SignIns;
use foundryd::secrets::{FileSecrets, Secrets as _};
use foundryd::sessions::{self, Sessions};
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;
use serde_json::Value;
use tempfile::TempDir;
use tokio::task::JoinHandle;

use crate::test_holders::{built, close_holders};
use crate::*;

const WAIT: Duration = Duration::from_secs(20);

pub(crate) const TOKEN: &str = "gho_FleetGithubSignInFixture0123456789abcd";

const STUB: &str = r#"#!/bin/sh
case "$*" in *--help*) exit 0 ;; esac
cat > "$GH_CONFIG_DIR/hosts.yml" <<'HOSTS'
github.com:
    git_protocol: https
    users:
        octo-cat:
            oauth_token: TOKEN
    oauth_token: TOKEN
    user: octo-cat
HOSTS
"#;

struct Github;

impl Http for Github {
    fn send(&self, request: &Request) -> Result<Reply, String> {
        assert_eq!(request.bearer, TOKEN);
        let body = match request.path.as_str() {
            "/user" => r#"{"login":"Octo-Cat"}"#,
            path => return Err(format!("this test has no {path}")),
        };
        Ok(Reply {
            status: 200,
            body: body.to_owned(),
            more: false,
        })
    }

    fn api(&self) -> &str {
        "http://github.test"
    }
}

pub(crate) struct Served {
    addr: SocketAddr,
    data: TempDir,
    server: JoinHandle<()>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.abort();
        close_holders(&self.data, "terminals/held");
    }
}

impl Served {
    async fn of(daemon: &Daemon, carries: fn(&str) -> bool) -> Self {
        Self::with(daemon, carries, Arc::new(Github)).await
    }

    pub(crate) async fn with(
        daemon: &Daemon,
        carries: fn(&str) -> bool,
        github: Arc<dyn Http>,
    ) -> Self {
        let data = tempfile::Builder::new()
            .prefix("fs")
            .tempdir_in("/tmp")
            .unwrap();
        let gh = data.path().join("gh");
        std::fs::write(&gh, STUB.replace("TOKEN", TOKEN)).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (me, store, peers) = (daemon.id, daemon.store.clone(), daemon.peers.clone());
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            data.path(),
            built("foundry-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(
            me,
            store.clone(),
            data.path(),
            terminals.clone(),
        ));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            data.path(),
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["false".into()],
                claude_json: data.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let secrets = Arc::new(FileSecrets::new(data.path().join("secrets.json")));
        let sign_ins = SignIns::new(
            me,
            &data.path().join("home"),
            gh,
            store.clone(),
            terminals.clone(),
            secrets.clone(),
            github.clone(),
        );
        let api = Api::new(
            store,
            peers.clone(),
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let app = api::github_sign_in::router(api.clone(), sign_ins)
            .merge(api::github_repos::router(api, me, secrets, github));
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        peers.serve_calls(addr, carries);
        Self { addr, data, server }
    }

    fn stored(&self) -> Option<String> {
        FileSecrets::new(self.data.path().join("secrets.json"))
            .get("github:Octo-Cat")
            .unwrap()
    }

    fn folders(&self) -> usize {
        std::fs::read_dir(self.data.path().join("home").join("github-sign-ins"))
            .map_or(0, |entries| entries.flatten().count())
    }

    pub(crate) fn hold(&self, login: &str) {
        FileSecrets::new(self.data.path().join("secrets.json"))
            .set(&format!("github:{login}"), TOKEN)
            .unwrap();
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> (u16, String) {
        let (url, body) = (format!("http://{}{path}", self.addr), body.to_string());
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let mut answer = agent
                .post(url)
                .header("Content-Type", "application/json")
                .send(body.as_str())
                .unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (answer.status().as_u16(), text)
        })
        .await
        .unwrap()
    }

    async fn call(&self, method: &'static str, path: &str) -> (u16, String) {
        let url = format!("http://{}{path}", self.addr);
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let answer = match method {
                "GET" => agent.get(url).call(),
                _ => agent.post(url).send_empty(),
            };
            let mut answer = answer.unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (answer.status().as_u16(), text)
        })
        .await
        .unwrap()
    }

    async fn sign_in(&self, machine: MachineId) -> String {
        let start = format!("/api/machines/{machine}/github/sign-in");
        let (status, text) = self.call("POST", &start).await;
        assert_eq!(status, 200, "{text}");
        assert!(!text.contains(TOKEN));
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["terminal"].is_string(), "{text}");
        format!("{start}/{}", answer["sign_in"].as_str().unwrap())
    }

    async fn ended(&self, path: &str) -> Value {
        let started = tokio::time::Instant::now();
        loop {
            let (status, text) = self.call("GET", path).await;
            assert_eq!(status, 200, "{text}");
            assert!(!text.contains(TOKEN));
            let answer: Value = serde_json::from_str(&text).unwrap();
            if answer["state"] != "pending" {
                return answer;
            }
            assert!(started.elapsed() < WAIT, "the sign-in is still pending");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

pub(crate) async fn linked(a: &Daemon, b: &Daemon) {
    until(WAIT, "A links to B", || {
        a.peers.linked().contains(&b.id) && a.peers.online().contains(&b.id)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_github_sign_in_naming_another_machine_keeps_its_token_there_and_nowhere_else() {
    let logged = Logged::everywhere();
    let fleet = Fleet::start_coordinated(3);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, api::carries).await;
    let on_b = Served::of(b, api::carries).await;
    linked(a, b).await;

    let path = on_a.sign_in(b.id).await;
    assert_eq!(
        on_a.ended(&path).await,
        serde_json::json!({
            "state": "signed_in",
            "login": "Octo-Cat",
            "no_push": [],
            "unchecked": [],
        })
    );

    assert_eq!(on_b.stored().as_deref(), Some(TOKEN));
    assert_eq!(on_a.stored(), None);
    assert_eq!((on_a.folders(), on_b.folders()), (0, 0));
    let (status, text) = on_a.call("POST", &format!("{path}/cancel")).await;
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("too late to cancel"), "{text}");
    assert!(!text.contains(TOKEN));
    assert_eq!(on_b.stored().as_deref(), Some(TOKEN));
    let unknown = format!(
        "/api/machines/{}/github/sign-in/{}",
        b.id,
        uuid::Uuid::new_v4()
    );
    assert_eq!(on_a.call("GET", &unknown).await.0, 404);
    for (i, daemon) in fleet.daemons.iter().enumerate() {
        for record in daemon.dump() {
            assert!(!record.contains(TOKEN), "machine {i} holds the token");
        }
    }
    assert!(!logged.text().contains(TOKEN), "the log holds the token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_github_sign_in_naming_a_machine_that_is_cut_off_is_503_with_the_cause() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, api::carries).await;
    linked(a, b).await;
    fleet.cut(1);
    until(WAIT, "A sees B's link down", || {
        !a.peers.linked().contains(&b.id)
    })
    .await;

    let start = format!("/api/machines/{}/github/sign-in", b.id);
    let outcome = format!("{start}/{}", uuid::Uuid::new_v4());
    for (method, path) in [("POST", &start), ("GET", &outcome)] {
        let (status, text) = on_a.call(method, path).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
    }
}

fn before_github_sign_in(path: &str) -> bool {
    !path.contains("/github/sign-in") && api::carries(path)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_github_sign_in_naming_a_machine_without_the_routes_says_to_update_it() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, api::carries).await;
    let _on_b = Served::of(b, before_github_sign_in).await;
    linked(a, b).await;
    let name = a
        .settings()
        .machines
        .iter()
        .find(|machine| machine.id == b.id)
        .unwrap()
        .name
        .clone();

    let start = format!("/api/machines/{}/github/sign-in", b.id);
    let outcome = format!("{start}/{}", uuid::Uuid::new_v4());
    for (method, path) in [("POST", &start), ("GET", &outcome)] {
        let (status, text) = on_a.call(method, path).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            answer["error"],
            format!(
                "{name} runs an older Foundry, which cannot sign in with GitHub: update {name}"
            )
        );
    }
}
