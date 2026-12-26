use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::ids::SkillId;
use foundry_proto::settings::Edit;

use super::{ApiError, edit_status, on_store, parse_id};
use crate::coordinator::Coordinator;
use crate::store::Store;

struct Skills {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/skills/{id}/remove", post(remove))
        .with_state(Arc::new(Skills { coordinator, store }))
}

async fn remove(
    State(skills): State<Arc<Skills>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "skill", SkillId)?;
    let settings = on_store(&skills.store, |store| store.settings()).await?;
    if !settings.skills.contains_key(&id) {
        return Err(ApiError::NotFound(format!("no skill {id} here")));
    }
    skills
        .coordinator
        .edit(Edit::RemoveSkill { id })
        .await
        .map_err(|e| ApiError::Rejected(edit_status(&e), e.to_string()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, SkillId};
    use foundry_proto::messages::PeerMessage;
    use foundry_proto::settings::{
        Machine, Outcome, SettingKey, SharedSettings, Skill, Stamp, StampKey,
    };
    use futures::future::BoxFuture;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    const WAIT: Duration = Duration::from_secs(20);

    #[derive(Default)]
    struct Net(Mutex<BTreeMap<MachineId, Peers>>);

    struct NetDial(Arc<Net>);

    impl Dialer for NetDial {
        fn dial(&self, peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            let target = self.0.0.lock().unwrap().get(&peer.id).cloned();
            Box::pin(async move {
                let target = target.ok_or_else(|| std::io::Error::other("no such machine"))?;
                let (ours, theirs) = Conn::pair();
                tokio::spawn(async move { target.accept(theirs).await });
                Ok(ours)
            })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        addr: SocketAddr,
        tasks: Vec<tokio::task::JoinHandle<()>>,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            for task in &self.tasks {
                task.abort();
            }
        }
    }

    struct Reply {
        status: u16,
        body: Vec<u8>,
    }

    impl Reply {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
    }

    impl Served {
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            Self::in_net(MachineId::random(), &Arc::new(Net::default()), settings).await
        }

        async fn in_net(
            me: MachineId,
            net: &Arc<Net>,
            settings: impl FnOnce(MachineId, &mut SharedSettings),
        ) -> Self {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NetDial(net.clone())));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            peers.serve_calls(addr, crate::api::carries);
            let app = router(coordinator.clone(), store.clone());
            let mut tasks = vec![tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            })];
            tasks.push(tokio::spawn(async move {
                let _coordinator = coordinator;
                std::future::pending::<()>().await;
            }));
            net.0.lock().unwrap().insert(me, peers.clone());
            Self {
                _data: data,
                store,
                peers,
                addr,
                tasks,
            }
        }

        async fn post(&self, path: &str, content_type: &str, body: &[u8]) -> Reply {
            let stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut read = BufReader::new(read);
            let head = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: {content_type}\r\nContent-Length: {}\r\n\
                 Expect: 100-continue\r\n\r\n",
                self.addr,
                body.len()
            );
            write.write_all(head.as_bytes()).await.unwrap();
            let (mut status, mut headers) = answer_head(&mut read).await;
            let mut sending = None;
            if status == 100 {
                let body = body.to_vec();
                sending = Some(tokio::spawn(async move {
                    let _ = write.write_all(&body).await;
                    write
                }));
                (status, headers) = answer_head(&mut read).await;
            }
            let len: usize = headers
                .get("content-length")
                .map_or(0, |len| len.parse().unwrap());
            let mut body = vec![0; len];
            tokio::time::timeout(WAIT, read.read_exact(&mut body))
                .await
                .expect("the body arrives in time")
                .unwrap();
            drop(sending);
            Reply { status, body }
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        async fn linked(&self, peer: MachineId, protocol: u16) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol,
                records: Vec::new(),
            };
            let copy = PeerMessage::Settings {
                protocol,
                settings: Box::new(self.settings()),
            };
            for message in [hello, nothing, copy] {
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
                        protocol,
                        id,
                        outcome: Outcome::Numbered {
                            stamp: Stamp { seq: 1, by: peer },
                        },
                    };
                    if send
                        .send(serde_json::to_string(&answer).unwrap())
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            });
            let deadline = tokio::time::Instant::now() + WAIT;
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    async fn answer_head(
        read: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    ) -> (u16, BTreeMap<String, String>) {
        let mut status = None;
        let mut headers = BTreeMap::new();
        loop {
            let mut line = String::new();
            tokio::time::timeout(WAIT, read.read_line(&mut line))
                .await
                .expect("the answer arrives in time")
                .unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            match status {
                None => status = Some(line.split(' ').nth(1).unwrap().parse().unwrap()),
                Some(_) => {
                    let (name, value) = line.split_once(':').unwrap();
                    headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
                }
            }
        }
        (status.expect("a status line"), headers)
    }

    #[tokio::test]
    async fn a_remove_while_the_acting_machine_speaks_an_older_protocol_is_503_and_keeps_it() {
        let peer = MachineId::random();
        let held = SkillId::random();
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![peer, me];
            s.skills.insert(
                held,
                Skill {
                    id: held,
                    name: "weekly-deps".into(),
                    description: "d".into(),
                    digest: "a".repeat(64),
                    size: 1,
                    files: 1,
                },
            );
        })
        .await;
        served
            .linked(peer, foundry_proto::messages::SKILLS_SINCE - 1)
            .await;
        let reply = served
            .post(
                &format!("/api/skills/{held}/remove"),
                "application/json",
                b"",
            )
            .await;
        assert_eq!(reply.status, 503, "{}", reply.text());
        assert!(served.settings().skills.contains_key(&held));
    }

    fn hold_skill(s: &mut SharedSettings, name: &str) -> SkillId {
        let held = SkillId::random();
        s.skills.insert(
            held,
            Skill {
                id: held,
                name: name.into(),
                description: "d".into(),
                digest: "a".repeat(64),
                size: 1,
                files: 1,
            },
        );
        held
    }

    #[tokio::test]
    async fn a_remove_of_a_held_skill_is_204_and_of_any_other_404() {
        let mut held = None;
        let served = Served::new(|_, s| held = Some(hold_skill(s, "weekly-deps"))).await;
        let path = format!("/api/skills/{}/remove", held.unwrap());
        let removed = served.post(&path, "application/json", b"").await;
        assert_eq!(removed.status, 204, "{}", removed.text());
        assert!(served.settings().skills.is_empty());
        let again = served.post(&path, "application/json", b"").await;
        assert_eq!(again.status, 404, "{}", again.text());
        for other in [
            format!("/api/skills/{}/remove", SkillId::random()),
            "/api/skills/not-an-id/remove".to_owned(),
        ] {
            let reply = served.post(&other, "application/json", b"").await;
            assert_eq!(reply.status, 404, "{other}: {}", reply.text());
        }
    }

    #[tokio::test]
    async fn the_upload_and_bundle_routes_are_gone() {
        let served = Served::new(|_, _| {}).await;
        let chunk = format!(r#"{{"digest": "{}", "from": 0, "len": 1}}"#, "a".repeat(64));
        for (path, kind, body) in [
            ("/api/skills", "application/x-tar", b"tar".as_slice()),
            ("/api/skills/bundle", "application/json", chunk.as_bytes()),
        ] {
            let reply = served.post(path, kind, body).await;
            assert_eq!(reply.status, 404, "{path}: {}", reply.text());
        }
        assert!(served.settings().skills.is_empty());
    }

    mod lessons_switch {
        use foundry_proto::ids::{LessonId, SessionId};
        use foundry_proto::settings::Lesson;

        use super::*;

        fn lesson(n: u8, skill: &str, text: &str, exported: bool) -> Lesson {
            Lesson {
                id: LessonId([n; 16]),
                skill: skill.into(),
                text: text.into(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported,
            }
        }

        fn hold(s: &mut SharedSettings, me: MachineId, lessons: Vec<Lesson>) {
            for (seq, lesson) in (1..).zip(lessons) {
                s.stamps.insert(
                    StampKey::Setting(SettingKey::Lesson(lesson.id)),
                    Stamp { seq, by: me },
                );
                s.lessons.insert(lesson.id, lesson);
            }
        }

        fn held_lessons(me: MachineId, s: &mut SharedSettings) {
            hold(
                s,
                me,
                vec![
                    lesson(1, "weekly-deps", "- written before", true),
                    lesson(2, "weekly-deps", "- in the new file", false),
                    lesson(3, "weekly-deps", "- captured since", false),
                ],
            );
        }

        fn every_lesson() -> Vec<LessonId> {
            (1..=3).map(|n| LessonId([n; 16])).collect()
        }

        #[tokio::test]
        async fn a_skill_removal_keeps_every_lesson_of_that_skill() {
            let mut held = None;
            let served = Served::new(|me, s| {
                held = Some(hold_skill(s, "weekly-deps"));
                held_lessons(me, s);
            })
            .await;
            let path = format!("/api/skills/{}/remove", held.unwrap());
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            let settings = served.settings();
            assert!(settings.skills.is_empty());
            let left: Vec<LessonId> = settings.lessons.into_keys().collect();
            assert_eq!(left, every_lesson());
        }
    }
}
