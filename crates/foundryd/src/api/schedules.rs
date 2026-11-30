#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::settings::{
        Machine, Outcome, Project, Schedule, SharedSettings, Stamp, When,
    };
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::{Coordinator, SystemWall, WallClock as _};
    use crate::schedule;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::workspaces::safe_branch;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    /// The schedule routes of one machine, served on a loopback port.
    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        /// A machine that acts alone, holding the settings `settings` makes.
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = router(coordinator, store.clone());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                store,
                peers,
                addr,
                _server: server,
            }
        }

        /// `(status, body)` of `method path`, with `body` as JSON when there is one.
        async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the routes answer in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                body.to_owned(),
            )
        }

        async fn get(&self, path: &str) -> (u16, String) {
            self.send("GET", path, None).await
        }

        async fn post(&self, path: &str, body: Option<Value>) -> (u16, String) {
            self.send("POST", path, body).await
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        /// `peer` links, stays linked, and answers every edit sent to it as numbered, as an
        /// acting coordinator would, without this machine's copy changing.
        async fn numbering(&self, peer: MachineId) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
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
            tokio::spawn(async move {
                while let Some(text) = recv.recv().await {
                    let Ok(PeerMessage::Edit { id: Some(id), .. }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    let answer = PeerMessage::Answer {
                        protocol: PROTOCOL,
                        id,
                        outcome: Outcome::Numbered {
                            stamp: Stamp { seq: 1, by: peer },
                        },
                    };
                    let text = serde_json::to_string(&answer).unwrap();
                    if send.send(text).await.is_err() {
                        return;
                    }
                }
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    fn project(name: &str) -> Project {
        Project {
            id: ProjectId::random(),
            name: name.into(),
            repo: "https://github.com/o/foundry.git".into(),
        }
    }

    fn held(project: ProjectId, name: &str, paused: bool) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
            project,
            base: String::new(),
            name: name.into(),
            model: "sonnet".into(),
            prompt: "update the dependencies".into(),
            when: When::Day { hour: 9, minute: 0 },
            zone: "Australia/Brisbane".into(),
            paused,
            armed: 1,
            fired: None,
        }
    }

    fn request(project: ProjectId) -> Value {
        json!({
            "project": project,
            "base": " main ",
            "name": "  Nightly deps ",
            "model": "sonnet",
            "prompt": "update the dependencies",
            "when": { "every": "weekday", "hour": 9, "minute": 30 },
            "zone": "Australia/Brisbane",
        })
    }

    fn id_of(body: &str) -> ScheduleId {
        let json: Value = serde_json::from_str(body).unwrap();
        ScheduleId(json["id"].as_str().unwrap().parse().unwrap())
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn create_answers_201_with_the_id_and_the_next_slot_and_stores_the_schedule() {
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |_, s| s.projects = vec![p]).await;
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        assert_eq!(status, 201, "{body}");
        let stored = served.settings().schedules[&id_of(&body)].clone();
        assert_eq!(stored.name, safe_branch("Nightly deps"));
        assert_eq!(stored.base, "main");
        assert_eq!(stored.project, id);
        assert!(!stored.paused);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            json["next"].as_u64(),
            schedule::next(&stored, stored.armed),
            "{body}"
        );
        assert!(json["next"].as_u64().is_some());
    }

    #[tokio::test]
    async fn list_answers_every_schedule_with_its_next_sorted_by_name_then_id() {
        let p = project("foundry");
        let gone = ProjectId::random();
        let mut schedules = vec![
            held(p.id, "b", false),
            held(p.id, "a", false),
            held(p.id, "a", true),
            held(gone, "c", false),
        ];
        schedules[1].id = ScheduleId(uuid::Uuid::from_u128(2));
        schedules[2].id = ScheduleId(uuid::Uuid::from_u128(1));
        let (pid, all) = (p.id, schedules.clone());
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            for schedule in all {
                s.schedules.insert(schedule.id, schedule);
            }
        })
        .await;
        let (status, body) = served.get("/api/schedules").await;
        assert_eq!(status, 200, "{body}");
        let json: Value = serde_json::from_str(&body).unwrap();
        let rows = json["schedules"].as_array().unwrap();
        let order: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r["name"].as_str().unwrap(), r["id"].as_str().unwrap()))
            .collect();
        let (first, second) = (schedules[2].id.to_string(), schedules[1].id.to_string());
        assert_eq!(
            order,
            [
                ("a", first.as_str()),
                ("a", second.as_str()),
                ("b", schedules[0].id.to_string().as_str()),
                ("c", schedules[3].id.to_string().as_str()),
            ]
        );
        assert_eq!(rows[0]["paused"], true);
        assert!(rows[0]["next"].is_null(), "paused: {body}");
        assert!(rows[1]["next"].as_u64().is_some(), "{body}");
        assert!(rows[2]["next"].as_u64().is_some(), "{body}");
        assert!(rows[3]["next"].is_null(), "project gone: {body}");
        assert_eq!(rows[3]["project"], gone.to_string());
        assert_eq!(
            rows[1]["when"],
            json!({ "every": "day", "hour": 9, "minute": 0 })
        );
        let _ = pid;
    }

    #[tokio::test]
    async fn pause_and_resume_answer_204_and_an_unknown_id_is_404() {
        let p = project("foundry");
        let mine = held(p.id, "nightly", false);
        let id = mine.id;
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let path = format!("/api/schedules/{id}/pause");
        let (status, body) = served.post(&path, Some(json!({ "paused": true }))).await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().schedules[&id].paused);
        let (status, body) = served.post(&path, Some(json!({ "paused": false }))).await;
        assert_eq!(status, 204, "{body}");
        assert!(!served.settings().schedules[&id].paused);
        let unknown = format!("/api/schedules/{}/pause", ScheduleId::random());
        let (status, _) = served.post(&unknown, Some(json!({ "paused": true }))).await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn remove_answers_204_and_the_schedule_is_gone_and_an_unknown_id_is_404() {
        let p = project("foundry");
        let mine = held(p.id, "nightly", false);
        let id = mine.id;
        let served = Served::new(move |_, s| {
            s.projects = vec![p];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let path = format!("/api/schedules/{id}/remove");
        let (status, body) = served.post(&path, None).await;
        assert_eq!(status, 204, "{body}");
        assert!(served.settings().schedules.is_empty());
        let (status, _) = served.post(&path, None).await;
        assert_eq!(status, 404);
        let (status, _) = served.post("/api/schedules/nonsense/remove", None).await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn a_request_the_schedule_cannot_hold_is_422_naming_the_field() {
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |_, s| s.projects = vec![p]).await;
        let with = |field: &str, value: Value| {
            let mut body = request(id);
            body[field] = value;
            body
        };
        let cases = [
            ("zone", with("zone", json!("Mars/Olympus_Mons"))),
            (
                "hour",
                with("when", json!({ "every": "day", "hour": 24, "minute": 0 })),
            ),
            (
                "minute",
                with("when", json!({ "every": "day", "hour": 9, "minute": 60 })),
            ),
            ("prompt", with("prompt", json!("  \n"))),
            ("prompt", with("prompt", json!("a\0b"))),
            ("model", with("model", json!("two words"))),
            ("name", with("name", json!("   "))),
            ("name", with("name", json!("n".repeat(41)))),
            ("project", with("project", json!(ProjectId::random()))),
        ];
        for (field, body) in cases {
            let (status, text) = served.post("/api/schedules", Some(body)).await;
            assert_eq!(status, 422, "{field}: {text}");
            assert!(error_of(&text).contains(field), "{field}: {text}");
        }
        assert!(served.settings().schedules.is_empty());
    }

    #[tokio::test]
    async fn a_name_that_folds_to_another_schedules_in_the_project_is_409() {
        let p = project("foundry");
        let other = project("other");
        let (id, other_id) = (p.id, other.id);
        let mine = held(id, "NIGHTLY-DEPS", false);
        let served = Served::new(move |_, s| {
            s.projects = vec![p, other];
            s.schedules.insert(mine.id, mine);
        })
        .await;
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(served.settings().schedules.len(), 1);
        // Another project may use the same stem.
        let (status, body) = served.post("/api/schedules", Some(request(other_id))).await;
        assert_eq!(status, 201, "{body}");
    }

    #[tokio::test]
    async fn a_create_before_its_copy_arrives_takes_next_from_the_request_and_this_clock() {
        let peer = MachineId::random();
        let p = project("foundry");
        let id = p.id;
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: String::new(),
            }];
            s.priority = vec![peer, me];
            s.projects = vec![p];
        })
        .await;
        served.numbering(peer).await;
        let before = SystemWall.now();
        let (status, body) = served.post("/api/schedules", Some(request(id))).await;
        let after = SystemWall.now();
        assert_eq!(status, 201, "{body}");
        assert!(
            !served.settings().schedules.contains_key(&id_of(&body)),
            "the copy has not arrived"
        );
        let mut asked = held(id, "nightly-deps", false);
        asked.when = When::Weekday {
            hour: 9,
            minute: 30,
        };
        let (low, high) = {
            asked.armed = before;
            let low = schedule::next(&asked, before);
            asked.armed = after;
            (low, schedule::next(&asked, after))
        };
        let json: Value = serde_json::from_str(&body).unwrap();
        let next = json["next"].as_u64();
        assert!(next.is_some() && next >= low && next <= high, "{body}");
    }
}
