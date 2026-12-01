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
            peers.serve_calls(addr);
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
            if status == 100 {
                let body = body.to_vec();
                tokio::spawn(async move {
                    let _ = write.write_all(&body).await;
                });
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
        let each = vec![b'x'; 5000];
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
    async fn an_upload_on_a_machine_that_is_not_acting_answers_a_null_id_before_the_copy_arrives()
    {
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
}
