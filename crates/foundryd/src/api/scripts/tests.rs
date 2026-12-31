use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, MachineHeld};
use foundry_proto::messages::{PROTOCOL, PeerMessage, SCRIPTS_SINCE};
use foundry_proto::settings::Machine;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::*;
use crate::factory::ledger::testing::{put, run};
use crate::lock::lock;
use crate::scripts::manifest::tests::example;
use crate::sync::{Conn, Dialer};

const NAME: &str = "preview-link";

struct Nobody;

impl Dialer for Nobody {
    fn dial(&self, _peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        Box::pin(async { Err(std::io::Error::other("offline")) })
    }
}

struct Served {
    me: MachineId,
    away: MachineId,
    first: ProjectId,
    second: ProjectId,
    home: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    coordinator: Arc<Coordinator>,
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Served {
    async fn new() -> Self {
        let served = Self::where_the_other_is_offline().await;
        served.link_away_at(PROTOCOL).await;
        served
    }

    async fn where_the_other_is_offline() -> Self {
        let (me, away) = (MachineId::random(), MachineId::random());
        let (first, second) = (ProjectId::random(), ProjectId::random());
        let home = tempfile::tempdir().unwrap();
        let mut store = Store::open(home.path().join("foundry.db")).unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        for (id, name) in [(me, "here"), (away, "studio")] {
            settings.machines.push(
                serde_json::from_value(json!({
                    "id": id, "name": name, "address": "100.64.0.1", "port": 4747
                }))
                .unwrap(),
            );
        }
        settings.priority = vec![me, away];
        for (id, repo) in [(first, "rawphp/softfac"), (second, "rawphp/other")] {
            settings.projects.push(
                serde_json::from_value(
                    json!({ "id": id, "name": repo, "repo": format!("https://github.com/{repo}") }),
                )
                .unwrap(),
            );
        }
        store.apply_settings(settings).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(Nobody));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let app = router(Parts {
            me,
            home: home.path().to_owned(),
            coordinator: coordinator.clone(),
            store: store.clone(),
            peers: peers.clone(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let served = Self {
            me,
            away,
            first,
            second,
            home,
            store,
            peers,
            coordinator,
            addr,
            task,
        };
        served.away_holds(&[("d1", example())]);
        served
    }

    fn away_holds(&self, copies: &[(&str, Value)]) {
        let scripts: Vec<Value> = copies
            .iter()
            .map(|(digest, manifest)| {
                json!({ "digest": digest, "manifest": manifest, "secrets": [] })
            })
            .collect();
        let held = MachineHeld {
            scripts: serde_json::from_value(json!(scripts)).unwrap(),
            ..MachineHeld::default()
        };
        lock(&self.store)
            .write_own_factory(self.away, FactoryBody::Held(held))
            .unwrap();
    }

    async fn link_away_at(&self, protocol: u16) {
        let (ours, theirs) = Conn::pair();
        let peers = self.peers.clone();
        tokio::spawn(async move { peers.accept(ours).await });
        let Conn { send, mut recv } = theirs;
        for message in [
            PeerMessage::Hello {
                protocol,
                machine: self.away,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            },
            PeerMessage::Records {
                protocol,
                records: Vec::new(),
            },
        ] {
            send.send(serde_json::to_string(&message).unwrap())
                .await
                .unwrap();
        }
        tokio::spawn(async move {
            let _send = send;
            while recv.recv().await.is_some() {}
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !self.peers.online().contains(&self.away) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let settings = lock(&self.store).settings().unwrap();
        self.coordinator
            .take_settings(self.away, protocol, settings)
            .await
            .unwrap();
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("http://{}/api/scripts{path}", self.addr))
            .header("Content-Type", "application/json")
            .body(if body.is_null() {
                String::new()
            } else {
                body.to_string()
            })
            .unwrap();
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .allow_non_standard_methods(true)
                .build()
                .into();
            let mut answer = agent.run(request).unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (
                answer.status().as_u16(),
                serde_json::from_str(&text).unwrap_or(Value::String(text)),
            )
        })
        .await
        .unwrap()
    }

    async fn turned_on(&self, projects: &[ProjectId]) {
        let on = self
            .ask("POST", "/preview-link/on", &json!({ "projects": projects }))
            .await;
        assert_eq!(on, (200, json!({ "given_up": 0, "fell_back": [] })));
    }

    fn script(&self) -> FleetScript {
        lock(&self.store).settings().unwrap().scripts[NAME].clone()
    }

    fn event_waits(&self, issue: u64) {
        put(
            &self.store,
            self.me,
            issue,
            &run(issue),
            1,
            system_ms() + 5,
            "pr_opened",
            json!({ "url": format!("https://github.com/rawphp/softfac/pull/{issue}"),
                "pr": issue, "head": "a".repeat(40) }),
            None,
        );
    }
}

#[tokio::test]
async fn a_script_is_turned_on_from_the_copy_of_a_machine_that_is_offline() {
    let served = Served::where_the_other_is_offline().await;
    served.turned_on(&[served.first]).await;
    let script = served.script();
    assert!(script.on);
    assert_eq!(script.digest, "d1");
    assert_eq!(
        serde_json::to_value(&script.manifest).unwrap()["name"],
        NAME
    );
    assert_eq!(
        script.projects.keys().copied().collect::<Vec<_>>(),
        [served.first]
    );
    assert!(script.projects[&served.first].since["build.pull_request"] > 0);
}

#[tokio::test]
async fn a_project_is_added_and_taken_away() {
    let served = Served::new().await;
    served.turned_on(&[served.first]).await;
    let of = |project: ProjectId| format!("/preview-link/projects/{project}");
    let added = served.ask("PUT", &of(served.second), &Value::Null).await;
    assert_eq!(added.0, 200);
    assert_eq!(served.script().projects.len(), 2);
    let gone = served.ask("DELETE", &of(served.first), &Value::Null).await;
    assert_eq!(gone.0, 200);
    let script = served.script();
    assert_eq!(
        script.projects.keys().copied().collect::<Vec<_>>(),
        [served.second]
    );
    let unknown = served
        .ask("PUT", &of(ProjectId::random()), &Value::Null)
        .await;
    assert_eq!(unknown.0, 404);
}

#[tokio::test]
async fn a_value_that_breaks_the_manifest_is_refused_and_names_the_setting() {
    let served = Served::new().await;
    served.turned_on(&[served.first]).await;
    let put = async |body: Value| served.ask("PUT", "/preview-link/values", &body).await;
    assert_eq!(put(json!({ "values": { "days": 9 } })).await.0, 200);
    assert_eq!(
        put(json!({ "project": served.first, "values": { "size": "Full" } }))
            .await
            .0,
        200
    );
    for body in [
        json!({ "values": { "days": 31 } }),
        json!({ "values": { "days": "many" } }),
        json!({ "project": served.first, "values": { "days": 3 } }),
    ] {
        let (status, why) = put(body.clone()).await;
        assert_eq!(status, 422, "{body}");
        assert!(why["error"].as_str().unwrap().contains("days"), "{why}");
    }
    let script = served.script();
    assert_eq!(json!(script.values), json!({ "days": 9 }));
    assert_eq!(
        json!(script.project_values[&served.first]),
        json!({ "size": "Full" })
    );
}

#[tokio::test]
async fn a_new_version_says_which_values_fell_back() {
    let served = Served::new().await;
    served.turned_on(&[served.first]).await;
    for body in [
        json!({ "values": { "days": 9, "size": "Full" } }),
        json!({ "project": served.first, "values": { "size": "Small" } }),
    ] {
        let saved = served.ask("PUT", "/preview-link/values", &body).await;
        assert_eq!(saved.0, 200);
    }
    let mut next = example();
    next["version"] = json!("0.2.0");
    next["settings"][0]["options"] = json!(["Tiny", "Full"]);
    next["settings"][0]["default"] = json!("Tiny");
    next["settings"][1]["max"] = json!(5);
    served.away_holds(&[("d2", next)]);
    let used = served
        .ask("POST", "/preview-link/version", &json!({ "digest": "d2" }))
        .await;
    assert_eq!(
        used,
        (
            200,
            json!({ "given_up": 0, "fell_back": [
                { "setting": "days" },
                { "project": served.first, "setting": "size" },
            ] })
        )
    );
    let script = served.script();
    assert_eq!(script.digest, "d2");
    assert_eq!(json!(script.values), json!({ "size": "Full" }));
    let unheld = served
        .ask("POST", "/preview-link/version", &json!({ "digest": "d3" }))
        .await;
    assert_eq!(unheld.0, 404);
}

#[tokio::test]
async fn turning_off_and_taking_a_project_away_say_how_many_events_are_given_up() {
    let served = Served::new().await;
    served.turned_on(&[served.first, served.second]).await;
    served.event_waits(7);
    served.event_waits(8);
    let given_up = |(status, body): (u16, Value)| {
        assert_eq!(status, 200, "{body}");
        body["given_up"].as_u64().unwrap()
    };
    let of = |project: ProjectId| format!("/preview-link/projects/{project}");
    let other = served.ask("DELETE", &of(served.second), &Value::Null).await;
    assert_eq!(given_up(other), 0);
    let gone = served.ask("DELETE", &of(served.first), &Value::Null).await;
    assert_eq!(given_up(gone), 2);
    served.ask("PUT", &of(served.first), &Value::Null).await;
    served.event_waits(9);
    let off = served.ask("POST", "/preview-link/off", &Value::Null).await;
    assert_eq!(given_up(off), 1);
    assert!(!served.script().on);
    let taken = served.ask("DELETE", "/preview-link", &Value::Null).await;
    assert_eq!(given_up(taken), 0);
    assert!(lock(&served.store).settings().unwrap().scripts.is_empty());
}

#[tokio::test]
async fn a_script_no_machine_holds_cannot_be_turned_on_and_one_not_listed_is_not_found() {
    let served = Served::new().await;
    let on = served.ask("POST", "/nothing/on", &json!({})).await;
    assert_eq!(on.0, 409);
    for (method, path, body) in [
        ("POST", "/preview-link/off", Value::Null),
        ("DELETE", "/preview-link", Value::Null),
        ("PUT", "/preview-link/values", json!({ "values": {} })),
        ("POST", "/preview-link/version", json!({ "digest": "d1" })),
    ] {
        assert_eq!(served.ask(method, path, &body).await.0, 404, "{path}");
    }
}

#[tokio::test]
async fn the_list_has_what_the_fleet_holds_and_the_starts_made_here() {
    let served = Served::new().await;
    let empty = served.ask("GET", "", &Value::Null).await;
    assert_eq!(empty.0, 200);
    assert_eq!(empty.1["scripts"], json!([]));
    assert_eq!(empty.1["held"][0]["name"], NAME);
    assert_eq!(empty.1["held"][0]["machines"], json!(["studio"]));
    served.turned_on(&[served.first]).await;
    let folder = served.home.path().join("script-starts").join(NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("1.json"),
        json!({
            "version": "0.1.0", "digest": "d1", "run": run(7),
            "event": "build.pull_request", "event_id": "x", "at": 5,
        })
        .to_string(),
    )
    .unwrap();
    let list = served.ask("GET", "", &Value::Null).await.1;
    assert_eq!(list["scripts"][0]["starts"][0]["event_id"], "x");
    assert_eq!(
        list["scripts"][0]["state"],
        json!({ "waiting": "here coordinates and does not hold it" })
    );
    let starts = served.ask("POST", "/starts", &Value::Null).await;
    assert_eq!(starts.1[NAME][0]["event_id"], "x");
}

#[tokio::test]
async fn an_older_machine_that_coordinates_leaves_the_list_as_it_is() {
    let served = Served::where_the_other_is_offline().await;
    let mut settings = lock(&served.store).settings().unwrap();
    settings.seq += 1;
    settings.priority = vec![served.away, served.me];
    lock(&served.store).apply_settings(settings).unwrap();
    served.link_away_at(SCRIPTS_SINCE - 1).await;
    let on = served
        .ask("POST", "/preview-link/on", &json!({ "projects": [] }))
        .await;
    assert_eq!(on.0, 503, "{on:?}");
    assert!(lock(&served.store).settings().unwrap().scripts.is_empty());
}
