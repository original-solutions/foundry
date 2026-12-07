use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use foundry_proto::ids::{LessonId, SkillId};
use foundry_proto::settings::{Edit, SettingKey, Skill, StampKey};
use serde::{Deserialize, Serialize};

use super::{ApiError, Body, edit_status, on_store, parse_id, unprocessable};
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::skills::bundle;
use crate::store::Store;

pub const UPLOAD_LIMIT: usize = 13 * 1024 * 1024;
pub const CHUNK_MOST: u64 = 2 * 1024 * 1024;

struct Skills {
    data_dir: PathBuf,
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(
    data_dir: PathBuf,
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
) -> Router {
    Router::new()
        .route(
            "/api/skills",
            post(upload).layer(DefaultBodyLimit::max(UPLOAD_LIMIT)),
        )
        .route("/api/skills/{id}/remove", post(remove))
        .route("/api/skills/bundle", post(chunk))
        .with_state(Arc::new(Skills {
            data_dir,
            coordinator,
            store,
        }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct SkillUploaded {
    id: Option<SkillId>,
    name: String,
    replaced: bool,
}

async fn upload(
    State(skills): State<Arc<Skills>>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let body = body.map_err(|e| {
        let message = if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            format!("a skill's archive is at most {} MiB", UPLOAD_LIMIT >> 20)
        } else {
            e.body_text()
        };
        ApiError::Rejected(e.status(), message)
    })?;
    let made = tokio::task::spawn_blocking(move || bundle::canonical(&body))
        .await
        .map_err(|e| failed(format!("the archive could not be read: {e}")))?
        .map_err(|refused| unprocessable(refused.0))?;
    let settings = on_store(&skills.store, |store| store.settings()).await?;
    let replaced = settings.skills.values().any(|s| s.name == made.name);
    let stored = {
        let (data_dir, digest) = (skills.data_dir.clone(), made.digest.clone());
        tokio::task::spawn_blocking(move || bundle::store(&data_dir, &digest, &made.tar)).await
    };
    match stored {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(failed(format!("the skill could not be stored: {e}"))),
        Err(e) => return Err(failed(format!("the skill could not be stored: {e}"))),
    }
    let bundle = bundle::path(&skills.data_dir, &made.digest);
    let skill = Skill {
        id: SkillId::random(),
        name: made.name.clone(),
        description: made.description,
        digest: made.digest,
        size: made.size,
        files: made.files,
    };
    let stamp = skills
        .coordinator
        .edit(Edit::PutSkill { skill })
        .await
        .map_err(|e| ApiError::Rejected(edit_status(&e), e.to_string()))?;
    let held = on_store(&skills.store, |store| store.settings()).await.ok();
    let id = held.as_ref().and_then(|held| {
        held.skills
            .values()
            .find(|s| {
                s.name == made.name
                    && held.stamps.get(&StampKey::Setting(SettingKey::Skill(s.id))) == Some(&stamp)
            })
            .map(|s| s.id)
    });
    let file = match tokio::task::spawn_blocking(move || bundle::lessons_file(&bundle)).await {
        Ok(Ok(file)) => file,
        Ok(Err(e)) => {
            tracing::warn!(
                "skills: the lessons file of {} was not read: {e}",
                made.name
            );
            None
        }
        Err(e) => {
            tracing::warn!(
                "skills: the lessons file of {} was not read: {e}",
                made.name
            );
            None
        }
    };
    let taken = super::lessons::taken(
        held.as_ref().unwrap_or(&settings),
        &made.name,
        file.as_deref(),
    );
    drop_lessons(&skills.coordinator, &made.name, taken).await;
    Ok((
        StatusCode::CREATED,
        Json(SkillUploaded {
            id,
            name: made.name,
            replaced,
        }),
    )
        .into_response())
}

async fn remove(
    State(skills): State<Arc<Skills>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "skill", SkillId)?;
    let settings = on_store(&skills.store, |store| store.settings()).await?;
    let Some(name) = settings.skills.get(&id).map(|s| s.name.clone()) else {
        return Err(ApiError::NotFound(format!("no skill {id} here")));
    };
    skills
        .coordinator
        .edit(Edit::RemoveSkill { id })
        .await
        .map_err(|e| ApiError::Rejected(edit_status(&e), e.to_string()))?;
    let after = on_store(&skills.store, |store| store.settings())
        .await
        .unwrap_or(settings);
    if !after.skills.values().any(|s| s.name == name && s.id != id) {
        let all = super::lessons::of_skill(&after, &name);
        drop_lessons(&skills.coordinator, &name, all).await;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn drop_lessons(coordinator: &Coordinator, skill: &str, ids: Vec<LessonId>) {
    let count = ids.len();
    for (sent, id) in ids.into_iter().enumerate() {
        match coordinator.edit(Edit::RemoveLesson { id }).await {
            Ok(_) => {}
            Err(e @ CoordinatorError::Conflict { .. }) => {
                tracing::warn!("skills: lesson {id} of {skill} was not removed: {e}");
            }
            Err(e) => {
                let left = count - sent - 1;
                tracing::warn!(
                    "skills: lesson {id} of {skill} was not removed, and the {left} after it were \
                     not sent: {e}"
                );
                return;
            }
        }
    }
}

#[derive(Deserialize)]
struct Chunk {
    digest: String,
    from: u64,
    len: u64,
}

async fn chunk(
    State(skills): State<Arc<Skills>>,
    Body(asked): Body<Chunk>,
) -> Result<Response, ApiError> {
    if !bundle::is_digest(&asked.digest) {
        return Err(unprocessable(
            "digest is 64 lowercase hex characters".to_owned(),
        ));
    }
    if !(1..=CHUNK_MOST).contains(&asked.len) {
        return Err(unprocessable(format!("len is 1 to {CHUNK_MOST} bytes")));
    }
    let path = bundle::path(&skills.data_dir, &asked.digest);
    let read = tokio::task::spawn_blocking(move || read_at(&path, asked.from, asked.len))
        .await
        .map_err(|e| failed(format!("the bundle could not be read: {e}")))?;
    match read {
        Ok(bytes) => Ok((
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(ApiError::NotFound(format!(
            "this machine does not hold bundle {}",
            asked.digest
        ))),
        Err(e) => Err(failed(format!("the bundle could not be read: {e}"))),
    }
}

fn read_at(path: &std::path::Path, from: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    if from >= file.metadata()?.len() {
        return Ok(Vec::new());
    }
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(len).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn failed(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, message)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, SkillId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::settings::{Machine, Outcome, SharedSettings, Stamp};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::skills::bundle;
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
        data: tempfile::TempDir,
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
        content_type: Option<String>,
        body: Vec<u8>,
    }

    impl Reply {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }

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
            let app = router(data.path().to_owned(), coordinator.clone(), store.clone());
            let mut tasks = vec![tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            })];
            tasks.push(tokio::spawn(async move {
                let _coordinator = coordinator;
                std::future::pending::<()>().await;
            }));
            net.0.lock().unwrap().insert(me, peers.clone());
            Self {
                data,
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
            Reply {
                status,
                content_type: headers.get("content-type").cloned(),
                body,
            }
        }

        async fn upload(&self, tar: &[u8]) -> Reply {
            self.post("/api/skills", "application/x-tar", tar).await
        }

        async fn chunk(&self, asked: Value) -> Reply {
            self.post(
                "/api/skills/bundle",
                "application/json",
                asked.to_string().as_bytes(),
            )
            .await
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        fn bundle(&self, digest: &str) -> PathBuf {
            bundle::path(self.data.path(), digest)
        }

        async fn numbering(&self, peer: MachineId) {
            self.linked(peer, PROTOCOL).await;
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

    fn skill_md(name: &str) -> Vec<u8> {
        format!("---\nname: {name}\ndescription: Updates the dependencies.\n---\n# Deps\n")
            .into_bytes()
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_ustar();
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn id_of(reply: &Reply) -> SkillId {
        SkillId(reply.json()["id"].as_str().unwrap().parse().unwrap())
    }

    fn digest_of(tar: &[u8]) -> String {
        bundle::canonical(tar).unwrap().digest
    }

    #[tokio::test]
    async fn an_upload_of_a_new_skill_stores_its_bundle_and_answers_201_with_its_id_and_name() {
        let served = Served::new(|_, _| {}).await;
        let tar = archive(&[
            ("SKILL.md", &skill_md("weekly-deps")),
            ("scripts/run.sh", b"#!/bin/sh\n"),
        ]);
        let reply = served.upload(&tar).await;
        assert_eq!(reply.status, 201, "{}", reply.text());
        assert_eq!(reply.json()["name"], "weekly-deps");
        assert_eq!(reply.json()["replaced"], false);
        let id = id_of(&reply);
        let skill = served.settings().skills[&id].clone();
        let canonical = bundle::canonical(&tar).unwrap();
        assert_eq!(skill.name, "weekly-deps");
        assert_eq!(skill.description, "Updates the dependencies.");
        assert_eq!(skill.digest, canonical.digest);
        assert_eq!(skill.size, canonical.size);
        assert_eq!(skill.files, 2);
        assert_eq!(
            std::fs::read(served.bundle(&skill.digest)).unwrap(),
            canonical.tar
        );
    }

    #[tokio::test]
    async fn an_upload_of_a_held_name_replaces_it_keeping_its_id_and_answers_201_replaced() {
        let served = Served::new(|_, _| {}).await;
        let first = served
            .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
            .await;
        assert_eq!(first.status, 201, "{}", first.text());
        let changed = archive(&[
            ("SKILL.md", &skill_md("weekly-deps")),
            ("references/more.md", b"more"),
        ]);
        let second = served.upload(&changed).await;
        assert_eq!(second.status, 201, "{}", second.text());
        assert_eq!(second.json()["replaced"], true);
        assert_eq!(second.json()["name"], "weekly-deps");
        assert_eq!(id_of(&second), id_of(&first));
        let skills = served.settings().skills;
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[&id_of(&first)].digest, digest_of(&changed));
        assert!(served.bundle(&digest_of(&changed)).exists());
    }

    #[tokio::test]
    async fn an_upload_whose_body_is_over_2_mib_and_under_13_mib_is_taken() {
        let served = Served::new(|_, _| {}).await;
        let md = skill_md("big-skill");
        let names: Vec<String> = (1..2000).map(|n| format!("data/{n:04}.bin")).collect();
        let each = vec![b'x'; 5200];
        let mut files: Vec<(&str, &[u8])> = vec![("SKILL.md", &md)];
        files.extend(names.iter().map(|n| (n.as_str(), each.as_slice())));
        let tar = archive(&files);
        assert!(tar.len() > 11 * 1024 * 1024 && tar.len() < 13 * 1024 * 1024);
        let reply = served.upload(&tar).await;
        assert_eq!(reply.status, 201, "{}", reply.text());
        assert_eq!(served.settings().skills[&id_of(&reply)].files, 2000);
    }

    #[tokio::test]
    async fn an_upload_over_13_mib_is_413_and_stores_nothing() {
        let served = Served::new(|_, _| {}).await;
        let reply = served.upload(&vec![0; 13 * 1024 * 1024 + 1]).await;
        assert_eq!(reply.status, 413, "{}", reply.text());
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("13 MiB"), "{error}");
        assert!(served.settings().skills.is_empty());
        assert!(!served.data.path().join("skills").exists());
    }

    #[tokio::test]
    async fn an_upload_that_breaks_a_rule_is_422_naming_why_and_stores_nothing() {
        let served = Served::new(|_, _| {}).await;
        let reply = served
            .upload(&archive(&[("README.md", &skill_md("weekly-deps"))]))
            .await;
        assert_eq!(reply.status, 422, "{}", reply.text());
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("SKILL.md"), "{error}");
        assert!(served.settings().skills.is_empty());
        assert!(!served.data.path().join("skills").exists());
    }

    #[tokio::test]
    async fn an_upload_on_a_machine_that_is_not_acting_answers_a_null_id_before_the_copy_arrives() {
        let peer = MachineId::random();
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![peer, me];
        })
        .await;
        served.numbering(peer).await;
        let tar = archive(&[("SKILL.md", &skill_md("weekly-deps"))]);
        let reply = served.upload(&tar).await;
        assert_eq!(reply.status, 201, "{}", reply.text());
        assert_eq!(reply.json()["id"], Value::Null);
        assert_eq!(reply.json()["name"], "weekly-deps");
        assert_eq!(reply.json()["replaced"], false);
        assert!(served.settings().skills.is_empty());
        assert!(served.bundle(&digest_of(&tar)).exists());
    }

    #[tokio::test]
    async fn an_upload_that_cannot_be_stored_is_500_and_sends_no_edit() {
        let served = Served::new(|_, _| {}).await;
        std::fs::write(served.data.path().join("skills"), b"not a folder").unwrap();
        let reply = served
            .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
            .await;
        assert_eq!(reply.status, 500, "{}", reply.text());
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("could not be stored"), "{error}");
        assert!(served.settings().skills.is_empty());
    }

    #[tokio::test]
    async fn a_replace_from_a_machine_that_is_not_acting_answers_a_null_id_before_its_stamp_arrives()
     {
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
            s.stamps.insert(
                StampKey::Setting(SettingKey::Skill(held)),
                Stamp { seq: 7, by: me },
            );
        })
        .await;
        served.numbering(peer).await;
        let reply = served
            .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
            .await;
        assert_eq!(reply.status, 201, "{}", reply.text());
        assert_eq!(reply.json()["id"], Value::Null);
        assert_eq!(reply.json()["replaced"], true);
        assert_eq!(served.settings().skills[&held].digest, "a".repeat(64));
    }

    #[tokio::test]
    async fn an_upload_the_coordinator_refuses_answers_its_status_and_adds_no_skill() {
        let peer = MachineId::random();
        let served = Served::new(move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![me, peer];
        })
        .await;
        served
            .linked(peer, foundry_proto::messages::SKILLS_SINCE - 1)
            .await;
        let reply = served
            .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
            .await;
        assert_eq!(reply.status, 409, "{}", reply.text());
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("speaks protocol 11, below 12"), "{error}");
        assert!(served.settings().skills.is_empty());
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

    #[tokio::test]
    async fn a_remove_of_a_held_skill_is_204_and_of_any_other_404() {
        let served = Served::new(|_, _| {}).await;
        let made = served
            .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
            .await;
        let id = id_of(&made);
        let path = format!("/api/skills/{id}/remove");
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
    async fn a_chunk_answers_the_bytes_asked_for_and_a_short_or_empty_one_at_the_end() {
        let served = Served::new(|_, _| {}).await;
        let tar = archive(&[("SKILL.md", &skill_md("weekly-deps"))]);
        let made = served.upload(&tar).await;
        assert_eq!(made.status, 201, "{}", made.text());
        let digest = digest_of(&tar);
        let stored = std::fs::read(served.bundle(&digest)).unwrap();
        let len = stored.len() as u64;
        for (from, asked, want) in [
            (0, 100, &stored[..100]),
            (100, 2 * 1024 * 1024, &stored[100..]),
            (len - 10, 100, &stored[stored.len() - 10..]),
            (len, 100, &[][..]),
            (len + 7, 1, &[][..]),
            (i64::MAX as u64 + 1, 1, &[][..]),
            (u64::MAX, 2 * 1024 * 1024, &[][..]),
        ] {
            let reply = served
                .chunk(json!({ "digest": digest, "from": from, "len": asked }))
                .await;
            assert_eq!(reply.status, 200, "{from}: {}", reply.text());
            assert_eq!(reply.body, want, "{from}");
            assert_eq!(
                reply.content_type.as_deref(),
                Some("application/octet-stream")
            );
        }
    }

    #[tokio::test]
    async fn a_chunk_of_a_digest_not_held_is_404() {
        let served = Served::new(|_, _| {}).await;
        let reply = served
            .chunk(json!({ "digest": "a".repeat(64), "from": 0, "len": 10 }))
            .await;
        assert_eq!(reply.status, 404, "{}", reply.text());
    }

    #[tokio::test]
    async fn a_chunk_with_a_bad_digest_or_length_is_422() {
        let served = Served::new(|_, _| {}).await;
        for asked in [
            json!({ "digest": "A".repeat(64), "from": 0, "len": 10 }),
            json!({ "digest": "../../foundry.db", "from": 0, "len": 10 }),
            json!({ "digest": "a".repeat(63), "from": 0, "len": 10 }),
            json!({ "digest": "a".repeat(64), "from": 0, "len": 0 }),
            json!({ "digest": "a".repeat(64), "from": 0, "len": 2 * 1024 * 1024 + 1 }),
        ] {
            let reply = served.chunk(asked.clone()).await;
            assert_eq!(reply.status, 422, "{asked}: {}", reply.text());
        }
    }

    #[tokio::test]
    async fn a_chunk_call_carried_through_peers_reaches_the_route() {
        let (caller, owner) = (MachineId::random(), MachineId::random());
        let net = Arc::new(Net::default());
        let listed = move |_: MachineId, s: &mut SharedSettings| {
            s.machines = [(caller, "mac"), (owner, "vps")]
                .into_iter()
                .map(|(id, name)| Machine {
                    id,
                    name: name.into(),
                    address: "100.64.0.9".into(),
                    key: Hex::default(),
                })
                .collect();
            s.priority = vec![caller, owner];
        };
        let calling = Served::in_net(caller, &net, listed).await;
        let owning = Served::in_net(owner, &net, listed).await;
        let tar = bundle::canonical(&archive(&[("SKILL.md", &skill_md("weekly-deps"))])).unwrap();
        bundle::store(owning.data.path(), &tar.digest, &tar.tar).unwrap();
        let mut tasks = Vec::new();
        for served in [&calling, &owning] {
            let peers = served.peers.clone();
            tasks.push(tokio::spawn(async move { peers.run().await }));
        }
        let deadline = tokio::time::Instant::now() + WAIT;
        while !calling.peers.online().contains(&owner) {
            assert!(tokio::time::Instant::now() < deadline, "not linked");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let asked = json!({ "digest": tar.digest, "from": 0, "len": 1024 }).to_string();
        let answer = calling
            .peers
            .call(
                owner,
                "/api/skills/bundle",
                Some("application/json"),
                asked.as_bytes(),
            )
            .await
            .unwrap();
        for task in tasks {
            task.abort();
        }
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, tar.tar[..1024]);
    }

    mod lessons {
        use foundry_proto::ids::{LessonId, SessionId};
        use foundry_proto::settings::Lesson;

        use super::*;

        type Answer = fn(&Edit, MachineId) -> Outcome;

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

        fn id(n: u8) -> LessonId {
            LessonId([n; 16])
        }

        fn hold_skill(s: &mut SharedSettings, name: &str, digest: String) -> SkillId {
            let held = SkillId::random();
            s.skills.insert(
                held,
                Skill {
                    id: held,
                    name: name.into(),
                    description: "d".into(),
                    digest,
                    size: 1,
                    files: 1,
                },
            );
            held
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

        fn listing(s: &mut SharedSettings, me: MachineId, peer: MachineId) {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![peer, me];
        }

        fn failing_lesson_removes(edit: &Edit, peer: MachineId) -> Outcome {
            match edit {
                Edit::RemoveLesson { .. } => Outcome::Refused {
                    reason: "the store is unwritable".into(),
                    conflict: false,
                    field: None,
                    runs: Vec::new(),
                },
                _ => Outcome::Numbered {
                    stamp: Stamp { seq: 1, by: peer },
                },
            }
        }

        fn refusing_lesson_removes(edit: &Edit, peer: MachineId) -> Outcome {
            match edit {
                Edit::RemoveLesson { .. } => Outcome::Refused {
                    reason: "holds no lesson with that id".into(),
                    conflict: true,
                    field: Some("lesson".into()),
                    runs: Vec::new(),
                },
                _ => Outcome::Numbered {
                    stamp: Stamp { seq: 1, by: peer },
                },
            }
        }

        async fn acting(served: &Served, peer: MachineId, answer: Answer) -> Arc<Mutex<Vec<Edit>>> {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = served.peers.clone();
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
            let copy = PeerMessage::Settings {
                protocol: PROTOCOL,
                settings: Box::new(served.settings()),
            };
            for message in [hello, nothing, copy] {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let got = Arc::new(Mutex::new(Vec::new()));
            tokio::spawn({
                let got = got.clone();
                async move {
                    while let Some(text) = recv.recv().await {
                        let Ok(PeerMessage::Edit {
                            id: Some(id), edit, ..
                        }) = serde_json::from_str(&text)
                        else {
                            continue;
                        };
                        let outcome = answer(&edit, peer);
                        got.lock().unwrap().push(edit);
                        let answer = PeerMessage::Answer {
                            protocol: PROTOCOL,
                            id,
                            outcome,
                        };
                        if send
                            .send(serde_json::to_string(&answer).unwrap())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
            let deadline = tokio::time::Instant::now() + WAIT;
            while !served.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            got
        }

        fn lesson_removes(got: &Mutex<Vec<Edit>>) -> Vec<LessonId> {
            got.lock()
                .unwrap()
                .iter()
                .filter_map(|edit| match edit {
                    Edit::RemoveLesson { id } => Some(*id),
                    _ => None,
                })
                .collect()
        }

        #[tokio::test]
        async fn a_reupload_removes_the_written_lessons_and_those_its_lessons_file_holds() {
            let served = Served::new(|me, s| {
                hold_skill(s, "weekly-deps", "a".repeat(64));
                hold_skill(s, "other-skill", "b".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- written before", true),
                        lesson(2, "weekly-deps", "- in the new file", false),
                        lesson(3, "weekly-deps", "- captured since the write", false),
                        lesson(4, "other-skill", "- in the new file", true),
                    ],
                );
            })
            .await;
            let file = b"# weekly-deps field lessons\n\n- in the new file\n";
            let reply = served
                .upload(&archive(&[
                    ("SKILL.md", &skill_md("weekly-deps")),
                    ("references/field-lessons.md", file),
                ]))
                .await;
            assert_eq!(reply.status, 201, "{}", reply.text());
            assert_eq!(reply.json()["replaced"], true);
            let left: Vec<LessonId> = served.settings().lessons.into_keys().collect();
            assert_eq!(left, vec![id(3), id(4)]);
        }

        #[tokio::test]
        async fn an_unchanged_reupload_still_removes_the_written_lessons() {
            let tar = archive(&[("SKILL.md", &skill_md("weekly-deps"))]);
            let digest = digest_of(&tar);
            let served = Served::new(move |me, s| {
                hold_skill(s, "weekly-deps", digest);
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- written", true),
                        lesson(2, "weekly-deps", "- new", false),
                    ],
                );
            })
            .await;
            let reply = served.upload(&tar).await;
            assert_eq!(reply.status, 201, "{}", reply.text());
            let left: Vec<LessonId> = served.settings().lessons.into_keys().collect();
            assert_eq!(left, vec![id(2)]);
        }

        #[tokio::test]
        async fn an_upload_of_a_new_name_removes_the_written_lessons_left_under_that_name() {
            let served = Served::new(|me, s| {
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- written", true),
                        lesson(2, "weekly-deps", "- new", false),
                    ],
                );
            })
            .await;
            let reply = served
                .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
                .await;
            assert_eq!(reply.status, 201, "{}", reply.text());
            assert_eq!(reply.json()["replaced"], false);
            let left: Vec<LessonId> = served.settings().lessons.into_keys().collect();
            assert_eq!(left, vec![id(2)]);
        }

        #[tokio::test]
        async fn an_upload_whose_lesson_removes_fail_still_succeeds() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                listing(s, me, peer);
                hold_skill(s, "weekly-deps", "a".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- written", true),
                        lesson(2, "weekly-deps", "- also written", true),
                        lesson(3, "weekly-deps", "- new", false),
                    ],
                );
            })
            .await;
            let got = acting(&served, peer, refusing_lesson_removes).await;
            let reply = served
                .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
                .await;
            assert_eq!(reply.status, 201, "{}", reply.text());
            assert_eq!(reply.json()["replaced"], true);
            assert!(matches!(
                got.lock().unwrap().first(),
                Some(Edit::PutSkill { .. })
            ));
            assert_eq!(lesson_removes(&got), vec![id(1), id(2)]);
        }

        #[tokio::test]
        async fn an_upload_stops_removing_lessons_at_the_first_failure_that_is_not_a_conflict() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                listing(s, me, peer);
                hold_skill(s, "weekly-deps", "a".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- written", true),
                        lesson(2, "weekly-deps", "- also written", true),
                    ],
                );
            })
            .await;
            let got = acting(&served, peer, failing_lesson_removes).await;
            let reply = served
                .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
                .await;
            assert_eq!(reply.status, 201, "{}", reply.text());
            assert_eq!(lesson_removes(&got), vec![id(1)]);
        }

        #[tokio::test]
        async fn an_upload_the_coordinator_refuses_removes_no_lesson() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                listing(s, me, peer);
                hold_skill(s, "weekly-deps", "a".repeat(64));
                hold(s, me, vec![lesson(1, "weekly-deps", "- written", true)]);
            })
            .await;
            let got = acting(&served, peer, |_, _| Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: None,
                runs: Vec::new(),
            })
            .await;
            let reply = served
                .upload(&archive(&[("SKILL.md", &skill_md("weekly-deps"))]))
                .await;
            assert_eq!(reply.status, 409, "{}", reply.text());
            assert!(lesson_removes(&got).is_empty());
        }

        #[tokio::test]
        async fn a_skill_removal_removes_every_lesson_of_that_skill() {
            let mut held = None;
            let served = Served::new(|me, s| {
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold_skill(s, "other-skill", "b".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- new", false),
                        lesson(2, "weekly-deps", "- written", true),
                        lesson(3, "other-skill", "- kept", false),
                    ],
                );
            })
            .await;
            let path = format!("/api/skills/{}/remove", held.unwrap());
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            let settings = served.settings();
            assert_eq!(settings.skills.len(), 1);
            let left: Vec<LessonId> = settings.lessons.into_keys().collect();
            assert_eq!(left, vec![id(3)]);
        }

        #[tokio::test]
        async fn a_removal_of_one_of_two_skills_sharing_a_name_keeps_the_lessons_of_that_name() {
            let mut held = None;
            let served = Served::new(|me, s| {
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold_skill(s, "weekly-deps", "b".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- new", false),
                        lesson(2, "weekly-deps", "- written", true),
                    ],
                );
            })
            .await;
            let held = held.unwrap();
            let path = format!("/api/skills/{held}/remove");
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            let settings = served.settings();
            assert!(!settings.skills.contains_key(&held));
            assert_eq!(settings.skills.len(), 1);
            let left: Vec<LessonId> = settings.lessons.into_keys().collect();
            assert_eq!(left, vec![id(1), id(2)]);
        }

        #[tokio::test]
        async fn a_removal_numbered_elsewhere_keeps_the_lessons_while_another_skill_has_the_name() {
            let peer = MachineId::random();
            let mut held = None;
            let served = Served::new(|me, s| {
                listing(s, me, peer);
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold_skill(s, "weekly-deps", "b".repeat(64));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- new", false),
                        lesson(2, "weekly-deps", "- written", true),
                    ],
                );
            })
            .await;
            let held = held.unwrap();
            let got = acting(&served, peer, |_, peer| Outcome::Numbered {
                stamp: Stamp { seq: 1, by: peer },
            })
            .await;
            let path = format!("/api/skills/{held}/remove");
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            assert!(served.settings().skills.contains_key(&held));
            assert_eq!(*got.lock().unwrap(), vec![Edit::RemoveSkill { id: held }]);
        }

        #[tokio::test]
        async fn a_skill_removal_whose_lesson_removes_fail_still_answers_204() {
            let peer = MachineId::random();
            let mut held = None;
            let served = Served::new(|me, s| {
                listing(s, me, peer);
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- new", false),
                        lesson(2, "weekly-deps", "- written", true),
                    ],
                );
            })
            .await;
            let held = held.unwrap();
            let got = acting(&served, peer, refusing_lesson_removes).await;
            let path = format!("/api/skills/{held}/remove");
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            assert_eq!(
                got.lock().unwrap().first(),
                Some(&Edit::RemoveSkill { id: held })
            );
            assert_eq!(lesson_removes(&got), vec![id(1), id(2)]);
        }

        #[tokio::test]
        async fn a_skill_removal_stops_removing_lessons_at_the_first_failure_that_is_not_a_conflict()
         {
            let peer = MachineId::random();
            let mut held = None;
            let served = Served::new(|me, s| {
                listing(s, me, peer);
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold(
                    s,
                    me,
                    vec![
                        lesson(1, "weekly-deps", "- new", false),
                        lesson(2, "weekly-deps", "- written", true),
                    ],
                );
            })
            .await;
            let held = held.unwrap();
            let got = acting(&served, peer, failing_lesson_removes).await;
            let path = format!("/api/skills/{held}/remove");
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 204, "{}", reply.text());
            assert_eq!(lesson_removes(&got), vec![id(1)]);
        }

        #[tokio::test]
        async fn a_skill_removal_the_coordinator_refuses_removes_no_lesson() {
            let peer = MachineId::random();
            let mut held = None;
            let served = Served::new(|me, s| {
                listing(s, me, peer);
                held = Some(hold_skill(s, "weekly-deps", "a".repeat(64)));
                hold(s, me, vec![lesson(1, "weekly-deps", "- new", false)]);
            })
            .await;
            let got = acting(&served, peer, |_, _| Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: None,
                runs: Vec::new(),
            })
            .await;
            let path = format!("/api/skills/{}/remove", held.unwrap());
            let reply = served.post(&path, "application/json", b"").await;
            assert_eq!(reply.status, 409, "{}", reply.text());
            assert!(lesson_removes(&got).is_empty());
        }
    }
}
