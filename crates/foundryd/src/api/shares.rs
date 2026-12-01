//! `POST /share`: what a phone's share sheet hands Foundry, kept for a day, so New task opens
//! with it. See `docs/guide/getting-started.md` § Start a task from a phone's share sheet.

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::WallClock;

    const HOUR: u64 = 60 * 60 * 1000;

    /// A wall clock the test sets, starting at this machine's own time, so the age of a folder
    /// just written is near zero.
    struct FixedWall(AtomicU64);

    impl FixedWall {
        fn new() -> Arc<Self> {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            Arc::new(Self(AtomicU64::new(
                u64::try_from(now.as_millis()).unwrap(),
            )))
        }

        fn advance(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl WallClock for FixedWall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// One part of a multipart body: a text field, or a file with its name and type.
    enum Part<'a> {
        Text(&'a str, &'a str),
        File(&'a str, &'a str, &'a [u8]),
    }

    const BOUNDARY: &str = "----foundry-share-test";

    fn multipart(parts: &[Part<'_>]) -> Vec<u8> {
        let mut body = Vec::new();
        for part in parts {
            body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
            match part {
                Part::Text(name, value) => {
                    body.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}")
                            .as_bytes(),
                    );
                }
                Part::File(name, kind, bytes) => {
                    body.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
                             Content-Type: {kind}\r\n\r\n"
                        )
                        .as_bytes(),
                    );
                    body.extend_from_slice(bytes);
                }
            }
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        body
    }

    /// The share routes on a loopback port, over a data folder of their own.
    struct Served {
        data: tempfile::TempDir,
        wall: Arc<FixedWall>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    /// An answer: its status, its headers as lower-case `name: value` lines, and its body.
    struct Reply {
        status: u16,
        head: String,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<&str> {
            self.head.lines().find_map(|line| {
                let (n, v) = line.split_once(':')?;
                n.eq_ignore_ascii_case(name).then(|| v.trim())
            })
        }

        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    impl Served {
        async fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let wall = FixedWall::new();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = router(Shares::new(data.path(), wall.clone()));
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                data,
                wall,
                addr,
                _server: server,
            }
        }

        fn shares(&self) -> std::path::PathBuf {
            self.data.path().join("shares")
        }

        /// The share folders kept, by name.
        fn kept(&self) -> Vec<String> {
            let Ok(entries) = std::fs::read_dir(self.shares()) else {
                return Vec::new();
            };
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        async fn send(&self, head: &str, body: &[u8]) -> Reply {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "{head}\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            // A refused body may be answered before it is all sent, and the socket closed.
            let _ = stream.write_all(body).await;
            // An answer sent before the whole body was read may end in a reset once it is in.
            let mut response = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(20), async {
                let mut chunk = [0u8; 8192];
                while let Ok(n @ 1..) = stream.read(&mut chunk).await {
                    response.extend_from_slice(&chunk[..n]);
                }
            })
            .await;
            let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8(response[..at].to_vec()).unwrap();
            let status = head.split(' ').nth(1).unwrap().parse().unwrap();
            Reply {
                status,
                head,
                body: response[at + 4..].to_vec(),
            }
        }

        async fn share(&self, parts: &[Part<'_>], accept: Option<&str>) -> Reply {
            let accept = accept.map_or(String::new(), |a| format!("\r\nAccept: {a}"));
            self.send(
                &format!(
                    "POST /share HTTP/1.1\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}{accept}"
                ),
                &multipart(parts),
            )
            .await
        }

        async fn get(&self, path: &str) -> Reply {
            self.send(&format!("GET {path} HTTP/1.1"), b"").await
        }
    }

    /// The id a `303`'s `Location` names.
    fn id_of(reply: &Reply) -> String {
        let location = reply.header("location").expect("a location");
        location
            .strip_prefix("/?share=")
            .expect("the location opens the share")
            .to_owned()
    }

    #[tokio::test]
    async fn a_share_is_kept_in_its_own_folder_and_answered_with_a_redirect_to_new_task() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::Text("title", "Bug"),
                    Part::Text("text", "the button is grey"),
                    Part::Text("url", "https://example.com/a"),
                    Part::File("Screen Shot 1.png", "image/png", b"png one"),
                    Part::File("notes.txt", "text/plain", b"a note"),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 303);
        let id = id_of(&reply);
        let parsed = uuid::Uuid::parse_str(&id).unwrap();
        assert_eq!(parsed.get_version_num(), 4);

        let folder = served.shares().join(&id);
        assert_eq!(
            std::fs::read(folder.join("Screen-Shot-1.png")).unwrap(),
            b"png one"
        );
        assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"a note");
        let kept: Value =
            serde_json::from_slice(&std::fs::read(folder.join("share.json")).unwrap()).unwrap();
        assert_eq!(
            kept,
            json!({
                "title": "Bug",
                "text": "the button is grey",
                "url": "https://example.com/a",
                "files": [
                    {"name": "Screen-Shot-1.png", "type": "image/png", "size": 7},
                    {"name": "notes.txt", "type": "text/plain", "size": 6},
                ],
            })
        );
    }

    #[tokio::test]
    async fn asked_for_json_a_share_is_answered_with_its_id_and_the_address_that_opens_it() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[Part::Text("text", "look at this")],
                Some("application/json"),
            )
            .await;
        assert_eq!(reply.status, 201);
        let answer = reply.json();
        let id = answer["id"].as_str().unwrap();
        assert_eq!(served.kept(), vec![id.to_owned()]);
        assert_eq!(
            answer["url"],
            json!(format!("http://{}/?share={id}", served.addr))
        );
    }

    #[tokio::test]
    async fn a_share_with_only_files_or_only_a_link_is_kept_and_a_name_already_taken_is_kept_beside_it()
     {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::File("a.png", "image/png", b"1"),
                    Part::File("a.png", "image/png", b"2"),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 303);
        let read = served.get(&format!("/api/shares/{}", id_of(&reply))).await;
        assert_eq!(read.status, 200);
        assert_eq!(
            read.json(),
            json!({
                "title": "",
                "text": "",
                "url": "",
                "files": [
                    {"name": "a.png", "type": "image/png", "size": 1},
                    {"name": "a-2.png", "type": "image/png", "size": 1},
                ],
            })
        );

        let link = served
            .share(&[Part::Text("url", "https://example.com")], None)
            .await;
        assert_eq!(link.status, 303);
    }

    #[tokio::test]
    async fn a_file_over_the_limit_is_refused_with_one_sentence_and_nothing_is_kept() {
        let served = Served::new().await;
        let big = vec![b'x'; files::MAX_FILE + 1];
        let reply = served
            .share(
                &[
                    Part::Text("text", "too big"),
                    Part::File("small.png", "image/png", b"ok"),
                    Part::File("big.bin", "application/octet-stream", &big),
                ],
                None,
            )
            .await;
        assert_eq!(reply.status, 413);
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("25 MB"), "{error}");
        assert_eq!(error.matches(". ").count(), 0, "one sentence: {error}");
        assert_eq!(served.kept(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn more_than_ten_files_are_refused_and_nothing_is_kept() {
        let served = Served::new().await;
        let names: Vec<String> = (0..11).map(|n| format!("{n}.png")).collect();
        let parts: Vec<Part<'_>> = names
            .iter()
            .map(|n| Part::File(n, "image/png", b"x"))
            .collect();
        let reply = served.share(&parts, None).await;
        assert_eq!(reply.status, 413);
        let error = reply.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("10 files"), "{error}");
        assert_eq!(served.kept(), Vec::<String>::new());

        let ten: Vec<Part<'_>> = parts.into_iter().take(10).collect();
        assert_eq!(served.share(&ten, None).await.status, 303);
    }

    #[tokio::test]
    async fn a_share_with_no_text_and_no_files_is_refused() {
        let served = Served::new().await;
        for parts in [
            vec![],
            vec![Part::Text("title", "  "), Part::Text("text", "\n")],
            // A form with an empty file input sends an empty part with no name.
            vec![Part::File("", "application/octet-stream", b"")],
        ] {
            let reply = served.share(&parts, None).await;
            assert_eq!(reply.status, 422);
            assert!(reply.json()["error"].is_string());
        }
        assert_eq!(served.kept(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_body_that_is_not_multipart_is_refused_as_json() {
        let served = Served::new().await;
        let reply = served
            .send(
                "POST /share HTTP/1.1\r\nContent-Type: application/json",
                b"{}",
            )
            .await;
        assert!((400..500).contains(&reply.status), "{}", reply.status);
        assert!(reply.json()["error"].is_string());
    }

    #[tokio::test]
    async fn a_shared_file_is_read_back_by_its_place_with_its_type() {
        let served = Served::new().await;
        let reply = served
            .share(
                &[
                    Part::File("a.png", "image/png", b"\x89PNG"),
                    Part::File("page.html", "text/html", b"<script>1</script>"),
                ],
                None,
            )
            .await;
        let id = id_of(&reply);

        let first = served.get(&format!("/api/shares/{id}/files/0")).await;
        assert_eq!(first.status, 200);
        assert_eq!(first.header("content-type"), Some("image/png"));
        assert_eq!(first.body, b"\x89PNG");

        // A shared page is never run as this machine's own: it is bytes in a sandbox.
        let page = served.get(&format!("/api/shares/{id}/files/1")).await;
        assert_eq!(page.status, 200);
        assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(page.header("content-security-policy"), Some("sandbox"));

        for path in [
            format!("/api/shares/{id}/files/2"),
            format!("/api/shares/{id}/files/x"),
            format!("/api/shares/{}/files/0", uuid::Uuid::new_v4()),
            "/api/shares/..%2F..%2Fetc/files/0".to_owned(),
        ] {
            let missing = served.get(&path).await;
            assert_eq!(missing.status, 404, "{path}");
            assert!(missing.json()["error"].is_string(), "{path}");
        }
    }

    #[tokio::test]
    async fn an_unknown_share_is_not_found() {
        let served = Served::new().await;
        for path in [
            format!("/api/shares/{}", uuid::Uuid::new_v4()),
            "/api/shares/not-an-id".to_owned(),
            "/api/shares/..".to_owned(),
        ] {
            let reply = served.get(&path).await;
            assert_eq!(reply.status, 404, "{path}");
            assert!(reply.json()["error"].is_string(), "{path}");
        }
    }

    #[tokio::test]
    async fn a_share_a_day_old_is_gone_and_is_removed_when_the_next_one_is_kept() {
        let served = Served::new().await;
        let old = id_of(&served.share(&[Part::Text("text", "old")], None).await);

        served.wall.advance(23 * HOUR);
        assert_eq!(served.get(&format!("/api/shares/{old}")).await.status, 200);

        served.wall.advance(2 * HOUR);
        assert_eq!(served.get(&format!("/api/shares/{old}")).await.status, 404);
        assert_eq!(
            served
                .get(&format!("/api/shares/{old}/files/0"))
                .await
                .status,
            404
        );
        assert_eq!(served.kept(), vec![old.clone()]);

        let new = id_of(&served.share(&[Part::Text("text", "new")], None).await);
        assert_eq!(served.kept(), vec![new]);
    }

    #[test]
    fn a_sweep_removes_each_share_older_than_a_day_and_keeps_the_rest() {
        let data = tempfile::tempdir().unwrap();
        let shares = data.path().join("shares");
        std::fs::create_dir_all(shares.join("a")).unwrap();
        std::fs::write(shares.join("a").join("share.json"), "{}").unwrap();
        let made = std::fs::metadata(shares.join("a"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap();
        let made = u64::try_from(made.as_millis()).unwrap();

        sweep(&shares, made + 24 * HOUR - 1);
        assert!(shares.join("a").exists(), "a share under a day old is kept");
        sweep(&shares, made + 24 * HOUR + 1);
        assert!(
            !shares.join("a").exists(),
            "a share over a day old is removed"
        );
        // No folder yet is nothing to sweep.
        sweep(&data.path().join("none"), made);
    }

    #[test]
    fn shares_are_never_carried_to_another_machine() {
        let id = uuid::Uuid::new_v4();
        for path in [
            "/share".to_owned(),
            format!("/api/shares/{id}"),
            format!("/api/shares/{id}/files/0"),
        ] {
            assert!(!super::super::carries(&path), "{path}");
        }
    }
}
