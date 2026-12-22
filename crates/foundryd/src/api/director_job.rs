#[cfg(test)]
mod director_thread {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use crate::api::{Api, factory};
    use crate::factory::director_thread::sessions::{
        ThreadKind, ThreadRead, ThreadSession, ThreadState, ThreadTranscript,
    };
    use crate::factory::messages::{LINE_LIMIT, Message};
    use crate::secrets::{MemorySecrets, Secrets};
    use crate::sessions::factory::ArbiterStart;
    use crate::sessions::{Config, Sessions};
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::terminals::Terminals;
    use crate::workspaces::Workspaces;

    const WAIT: Duration = Duration::from_secs(20);
    const SECRET: &str = "gw-key-madeUp0123456789";
    const LINE: &str = "Read note-1.txt in this folder and answer it.";
    const NEXT: &str = "Read note-2.txt in this folder and answer it.";
    const ENTRY: &str = r#"{"type":"assistant","isSidechain":false,"message":{"id":"m1","model":"claude-fable-5-2","content":[{"type":"text","text":"the answer"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":40,"cache_read_input_tokens":500,"output_tokens":6000}}}"#;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    fn built(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().and_then(Path::parent).unwrap().join(name);
        assert!(path.exists(), "{} is not built", path.display());
        path
    }

    struct Fx {
        data: TempDir,
        _home: TempDir,
        _git_home: TempDir,
        me: MachineId,
        api: Api,
        server: tokio::task::JoinHandle<()>,
    }

    impl Fx {
        async fn new(script: &str) -> Fx {
            Fx::over(script, built("foundry-holder")).await
        }

        async fn over(script: &str, holder: PathBuf) -> Fx {
            let data = tempfile::Builder::new()
                .prefix("dj")
                .tempdir_in("/tmp")
                .unwrap();
            let file = data.path().join("script.yaml");
            let transcript = data.path().join("t.jsonl");
            std::fs::write(&file, script.replace("$T", &transcript.to_string_lossy())).unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let home = tempfile::tempdir().unwrap();
            let git_home = tempfile::tempdir().unwrap();
            let config = Config {
                claude: [
                    &built("foundry-fake-agent").to_string_lossy(),
                    "--script",
                    &file.to_string_lossy(),
                ]
                .map(str::to_owned)
                .to_vec(),
                claude_json: home.path().join(".claude.json"),
                hook_port: listener.local_addr().unwrap().port(),
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            };
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, SECRET).unwrap();
            let sessions = Arc::new(
                Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
                    .with_git_home(git_home.path().to_path_buf())
                    .with_secrets(secrets),
            );
            let router = sessions.router();
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            });
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let workspaces = Arc::new(Workspaces::new(
                me,
                store.clone(),
                data.path(),
                terminals.clone(),
            ));
            let api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
            Fx {
                data,
                _home: home,
                _git_home: git_home,
                me,
                api,
                server,
            }
        }

        async fn call(&self, call: &str, body: Value) -> (u16, String) {
            let path = format!("/api/machines/{}/director-thread/{call}", self.me);
            let answer = factory::call(&self.api, &path, body.to_string().as_bytes())
                .await
                .unwrap();
            (
                answer.status,
                String::from_utf8_lossy(&answer.body).into_owned(),
            )
        }

        async fn started(&self, body: Value) -> ThreadSession {
            let (status, said) = self.call("start", body).await;
            assert_eq!(status, 201, "{said}");
            serde_json::from_str(&said).unwrap()
        }

        async fn seen(&self, session: &ThreadSession) -> ThreadRead {
            let (status, said) = self.call("read", json!({"session": session})).await;
            assert_eq!(status, 200, "{said}");
            serde_json::from_str(&said).unwrap()
        }

        async fn until(
            &self,
            what: &str,
            session: &ThreadSession,
            holds: impl Fn(&ThreadRead) -> bool,
        ) -> ThreadRead {
            let by = Instant::now() + WAIT;
            loop {
                let seen = self.seen(session).await;
                if holds(&seen) {
                    return seen;
                }
                assert!(Instant::now() < by, "{what} did not come: {seen:?}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        async fn until_rest(&self, session: &ThreadSession, wanted: u64) -> ThreadRead {
            self.until(
                "the turn",
                session,
                |seen| matches!(&seen.state, ThreadState::Rest { turn, .. } if *turn == wanted),
            )
            .await
        }

        fn conversation(&self) -> PathBuf {
            self.data.path().join("director/conversation")
        }

        fn hand_offs(&self) -> Vec<String> {
            names(&self.data.path().join("director/hand-off"))
        }
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            use std::io::Write as _;
            self.server.abort();
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const TURN: &str = "\
- hook: {event: SessionStart, session_id: conv-a, transcript_path: $T}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: $T}
- hook: {event: Stop, session_id: conv-a, transcript_path: $T, last_assistant_message: the answer}
- wait_line: \"Read note-2.txt\"
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: $T}
- hook: {event: Stop, session_id: conv-a, transcript_path: $T, last_assistant_message: the second answer}
- wait_input
";

    fn asked(kind: &str, files: &[(&str, &str)]) -> Value {
        let files: Vec<Value> = files
            .iter()
            .map(|(name, text)| json!({"name": name, "text": text}))
            .collect();
        json!({"kind": kind, "effort": "high", "files": files, "line": LINE})
    }

    fn conversation(files: &[(&str, &str)]) -> Value {
        json!({"start": asked("conversation", files)})
    }

    fn hand_off(workspace: WorkspaceId, files: &[(&str, &str)]) -> Value {
        json!({"workspace": workspace, "start": asked("hand-off", files)})
    }

    #[tokio::test]
    async fn a_machines_conversation_keeps_one_folder_and_one_workspace_id() {
        let f = Fx::new(TURN).await;
        let first = f
            .started(conversation(&[("note-1.txt", "one"), ("old.txt", "old")]))
            .await;
        assert_eq!(first.kind, ThreadKind::Conversation);
        assert_eq!(first.machine, f.me);
        assert_eq!(
            names(&f.conversation()),
            ["note-1.txt", "old.txt", "workspace"]
        );
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("workspace")).unwrap(),
            first.workspace.to_string()
        );
        f.until_rest(&first, 1).await;
        let (status, said) = f
            .call(
                "end",
                json!({"kind": "conversation", "workspace": first.workspace, "session": first.session}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        assert!(f.conversation().join("workspace").exists());

        let second = f.started(conversation(&[("note-1.txt", "two")])).await;
        assert_eq!(second.workspace, first.workspace);
        assert_ne!(second.session, first.session);
        assert_eq!(names(&f.conversation()), ["note-1.txt", "workspace"]);
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("note-1.txt")).unwrap(),
            "two"
        );
        assert!(
            crate::lock::lock(&f.api.store)
                .workspace(first.workspace)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_second_conversation_ends_the_one_that_still_runs() {
        let f = Fx::new(TURN).await;
        let first = f.started(conversation(&[])).await;
        f.until_rest(&first, 1).await;
        let second = f.started(conversation(&[])).await;
        f.until("the first to end", &first, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
        f.until_rest(&second, 1).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_folders_are_the_daemons_own() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fx::new(TURN).await;
        f.started(conversation(&[])).await;
        let mode = std::fs::metadata(f.conversation())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[tokio::test]
    async fn a_hand_off_part_has_a_new_folder_that_goes_when_it_ends() {
        let f = Fx::new(TURN).await;
        let (one, two) = (WorkspaceId::random(), WorkspaceId::random());
        let first = f.started(hand_off(one, &[("part.txt", "the part")])).await;
        let second = f.started(hand_off(two, &[])).await;
        assert_eq!((first.kind, first.workspace), (ThreadKind::HandOff, one));
        let folder = f
            .data
            .path()
            .join("director/hand-off")
            .join(one.to_string());
        assert_eq!(names(&folder), ["part.txt"]);
        let mut both = vec![one.to_string(), two.to_string()];
        both.sort();
        assert_eq!(f.hand_offs(), both);

        let ending =
            json!({"kind": "hand-off", "workspace": first.workspace, "session": first.session});
        for _ in 0..2 {
            let (status, said) = f.call("end", ending.clone()).await;
            assert_eq!(status, 204, "{said}");
            assert_eq!(f.hand_offs(), [two.to_string()]);
        }
        let seen = f.seen(&first).await;
        assert!(
            matches!(seen.state, ThreadState::Ended { .. }),
            "{:?}",
            seen.state
        );

        let (status, _) = f
            .call(
                "end",
                json!({"kind": "hand-off", "workspace": second.workspace}),
            )
            .await;
        assert_eq!(status, 204);
        assert!(f.hand_offs().is_empty());
        f.until(
            "the part whose session was not named to end",
            &second,
            |seen| matches!(seen.state, ThreadState::Ended { .. }),
        )
        .await;
    }

    #[tokio::test]
    async fn a_hand_off_that_does_not_start_leaves_no_folder() {
        let f = Fx::over(TURN, PathBuf::from("/no-such-holder")).await;
        let (status, _) = f
            .call("start", hand_off(WorkspaceId::random(), &[("a.txt", "a")]))
            .await;
        assert!(status >= 400, "{status}");
        assert!(f.hand_offs().is_empty());

        let (status, _) = f
            .call(
                "start",
                json!({"start": asked("hand-off", &[("a.txt", "a")])}),
            )
            .await;
        assert_eq!(status, 422);
        assert!(f.hand_offs().is_empty());
    }

    #[tokio::test]
    async fn a_message_writes_its_files_then_types_its_line() {
        let f = Fx::new(TURN).await;
        let session = f.started(conversation(&[("note-1.txt", "one")])).await;
        f.until_rest(&session, 1).await;

        std::fs::create_dir(f.conversation().join("blocked")).unwrap();
        let (status, _) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "blocked", "text": "x"}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 500);
        std::fs::remove_dir(f.conversation().join("blocked")).unwrap();
        assert!(matches!(
            f.seen(&session).await.state,
            ThreadState::Rest { turn: 1, .. }
        ));

        let (status, said) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "note-2.txt", "text": "two"}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("note-2.txt")).unwrap(),
            "two"
        );
        let seen = f.until_rest(&session, 2).await;
        assert_eq!(
            seen.state,
            ThreadState::Rest {
                turn: 2,
                text: "the second answer".into()
            }
        );
    }

    #[tokio::test]
    async fn a_read_gives_the_transcript_once_it_holds_the_last_turn() {
        let f = Fx::new(TURN).await;
        let session = f.started(conversation(&[])).await;
        let seen = f.until_rest(&session, 1).await;
        let path = f.data.path().join("t.jsonl");
        assert_eq!(
            seen.state,
            ThreadState::Rest {
                turn: 1,
                text: "the answer".into()
            }
        );
        assert_eq!(seen.path.as_deref(), Some(&*path.to_string_lossy()));
        assert_eq!(seen.transcript, None);

        std::fs::write(&path, format!("{ENTRY}\n")).unwrap();
        assert_eq!(
            f.seen(&session).await.transcript,
            Some(ThreadTranscript {
                tokens: 6543,
                compacted: false
            })
        );
    }

    #[tokio::test]
    async fn nothing_is_typed_or_written_to_a_session_that_does_not_rest() {
        let f = Fx::new(
            "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit}\n- wait_input\n- exit: 0\n",
        )
        .await;
        let session = f.started(conversation(&[])).await;
        f.until("the turn to run", &session, |seen| {
            seen.state == ThreadState::Working
        })
        .await;
        let sent = json!({"session": session, "files": [{"name": "note-2.txt", "text": "two"}], "line": NEXT});
        let (status, _) = f.call("send", sent.clone()).await;
        assert_eq!(status, 409);
        assert!(!f.conversation().join("note-2.txt").exists());

        let (status, _) = f
            .call(
                "end",
                json!({"kind": "conversation", "workspace": session.workspace, "session": session.session}),
            )
            .await;
        assert_eq!(status, 204);
        f.until("the end", &session, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
        let (status, _) = f.call("send", sent).await;
        assert_eq!(status, 410);
        assert!(!f.conversation().join("note-2.txt").exists());
    }

    #[tokio::test]
    async fn a_file_is_one_plain_name_and_a_line_is_one_line() {
        let f = Fx::new(TURN).await;
        let long = "n".repeat(256);
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "/etc/x",
            "a\\b",
            "a\0b",
            ".hidden",
            "workspace",
            "Workspace",
            "a\nb",
            &long,
        ] {
            let (status, _) = f.call("start", conversation(&[(name, "x")])).await;
            assert_eq!(status, 422, "{name:?}");
        }
        let (status, _) = f
            .call("start", conversation(&[("a.txt", "x"), ("a.txt", "y")]))
            .await;
        assert_eq!(status, 422);
        let (status, _) = f.call("start", conversation(&[("a.txt", "x\0")])).await;
        assert_eq!(status, 422);
        for line in [
            "",
            "  ",
            "two\nlines",
            "a\u{1b}[0m",
            &"l".repeat(LINE_LIMIT),
        ] {
            let mut body = conversation(&[]);
            body["start"]["line"] = json!(line);
            let (status, _) = f.call("start", body).await;
            assert_eq!(status, 422, "{line:?}");
        }
        let mut body = conversation(&[]);
        body["start"]["effort"] = json!("high --model x");
        assert_eq!(f.call("start", body).await.0, 422);
        assert!(names(&f.conversation()).is_empty());

        let session = f.started(conversation(&[])).await;
        f.until_rest(&session, 1).await;
        for (name, line) in [("../x", NEXT), ("x", "two\nlines")] {
            let (status, _) = f
                .call(
                    "send",
                    json!({"session": session, "files": [{"name": name, "text": "x"}], "line": line}),
                )
                .await;
            assert_eq!(status, 422, "{name:?} {line:?}");
        }
        assert_eq!(names(&f.conversation()), ["workspace"]);
    }

    #[tokio::test]
    async fn a_known_secret_is_hidden_in_every_file_and_a_refusal_quotes_nothing() {
        let f = Fx::new(TURN).await;
        let text = format!("the key is {SECRET} here");
        let session = f.started(conversation(&[("note-1.txt", &text)])).await;
        f.until_rest(&session, 1).await;
        let (status, _) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "note-2.txt", "text": text}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 204);
        for name in ["note-1.txt", "note-2.txt"] {
            let kept = std::fs::read_to_string(f.conversation().join(name)).unwrap();
            assert!(
                kept.contains("the key is ") && !kept.contains(SECRET),
                "{kept}"
            );
        }
        let (status, said) = f
            .call(
                "start",
                json!({"start": {"kind": "conversation", "effort": "high", "files": SECRET, "line": LINE}}),
            )
            .await;
        assert_eq!(status, 422);
        assert!(!said.contains(SECRET), "{said}");
    }

    #[tokio::test]
    async fn another_machines_call_is_refused_here() {
        let f = Fx::new(TURN).await;
        let there = MachineId::random();
        let session = ThreadSession {
            kind: ThreadKind::Conversation,
            machine: there,
            workspace: WorkspaceId::random(),
            session: SessionId::random(),
        };
        for (call, body) in [
            (
                "send",
                json!({"session": session, "files": [], "line": LINE}),
            ),
            ("read", json!({"session": session})),
        ] {
            assert_eq!(f.call(call, body).await.0, 421, "{call}");
        }
    }

    #[tokio::test]
    async fn a_session_of_a_project_is_not_read_sent_to_or_ended() {
        let f = Fx::new(TURN).await;
        let worktree = tempfile::tempdir().unwrap();
        let workspace = WorkspaceId::random();
        let theirs = f
            .api
            .sessions
            .start_director_session(
                workspace,
                worktree.path(),
                ArbiterStart {
                    project: ProjectId::random(),
                    effort: "high".into(),
                },
                Message {
                    line: LINE.into(),
                    body: None,
                },
            )
            .await
            .unwrap();
        for kind in [ThreadKind::Conversation, ThreadKind::HandOff] {
            let session = ThreadSession {
                kind,
                machine: f.me,
                workspace,
                session: theirs,
            };
            for (call, body) in [
                (
                    "send",
                    json!({"session": session, "files": [], "line": LINE}),
                ),
                ("read", json!({"session": session})),
                (
                    "end",
                    json!({"kind": kind, "workspace": workspace, "session": theirs}),
                ),
            ] {
                assert_eq!(f.call(call, body).await.0, 404, "{call}");
            }
        }
        let (status, _) = f
            .call("end", json!({"kind": "hand-off", "workspace": workspace}))
            .await;
        assert_eq!(status, 204);
        assert_eq!(f.api.sessions.all_factory_sessions(), [theirs]);
    }

    mod transcript {
        use std::path::{Path, PathBuf};

        use super::super::{Held, transcript_at};
        use super::ENTRY;
        use crate::factory::director_thread::sessions::ThreadTranscript;

        const ASKED: &str =
            r#"{"type":"user","isSidechain":false,"message":{"role":"user","content":"a prompt"}}"#;
        const COMPACTED: &str = r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted","isSidechain":false,"compactMetadata":{"trigger":"auto","preTokens":900000}}"#;

        fn entry(id: &str, content: &str, output: u64) -> String {
            format!(
                r#"{{"type":"assistant","isSidechain":false,"message":{{"id":"{id}","model":"claude-fable-5-2","content":[{content}],"usage":{{"input_tokens":1,"cache_creation_input_tokens":20,"cache_read_input_tokens":300,"output_tokens":{output}}}}}}}"#
            )
        }

        fn text(said: &str) -> String {
            serde_json::json!({"type": "text", "text": said}).to_string()
        }

        fn file(lines: &[&str]) -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("t.jsonl");
            std::fs::write(&path, lines.join("\n")).unwrap();
            (dir, path)
        }

        fn at_rest(path: &Path, last: &str) -> Option<ThreadTranscript> {
            transcript_at(path, last, Held::Last, &|text| text.to_owned())
        }

        #[test]
        fn the_size_is_the_sum_of_the_last_assistant_messages_usage() {
            let first = entry("m0", &text("an earlier answer"), 70);
            let (_dir, path) = file(&[ASKED, &first, ASKED, ENTRY]);
            assert_eq!(
                at_rest(&path, "the answer"),
                Some(ThreadTranscript {
                    tokens: 3 + 40 + 500 + 6000,
                    compacted: false
                })
            );
        }

        #[test]
        fn a_compact_boundary_reads_as_compacted() {
            let (_dir, path) = file(&[ASKED, COMPACTED, ENTRY]);
            assert!(at_rest(&path, "the answer").unwrap().compacted);
            let quoted = entry("m1", &text("compact_boundary"), 1);
            let (_dir, path) = file(&[&quoted]);
            assert!(!at_rest(&path, "compact_boundary").unwrap().compacted);
        }

        #[test]
        fn a_missing_file_and_one_that_trails_the_turn_give_nothing() {
            let (dir, path) = file(&[ASKED, ENTRY, ASKED]);
            assert_eq!(at_rest(&path, "the next answer"), None);
            assert_eq!(at_rest(&dir.path().join("none.jsonl"), "the answer"), None);
            assert_eq!(at_rest(dir.path(), "the answer"), None);
            let (_dir, empty) = file(&[]);
            assert_eq!(at_rest(&empty, "the answer"), None);
            assert_eq!(at_rest(&path, ""), None);
        }

        #[test]
        fn a_session_at_work_reads_while_its_last_turn_is_anywhere_in_the_file() {
            let next = entry(
                "m2",
                r#"{"type":"tool_use","id":"t","name":"Read","input":{}}"#,
                9,
            );
            let (_dir, path) = file(&[ASKED, ENTRY, ASKED, &next]);
            assert_eq!(at_rest(&path, "the answer"), None);
            assert_eq!(
                transcript_at(&path, "the answer", Held::Anywhere, &|text| text.to_owned()),
                Some(ThreadTranscript {
                    tokens: 330,
                    compacted: false
                })
            );
            assert_eq!(
                transcript_at(&path, "another", Held::Anywhere, &|text| text.to_owned()),
                None
            );
        }

        #[test]
        fn a_message_written_over_several_lines_is_one_message() {
            let one = entry("m1", &text("first part"), 5);
            let two = entry("m1", &text("second part"), 6);
            let (_dir, path) = file(&[&one, &two]);
            for turn in ["first part\n\nsecond part", "second part"] {
                assert_eq!(at_rest(&path, turn).map(|t| t.tokens), Some(327), "{turn}");
            }
            assert_eq!(at_rest(&path, "first part"), None);
        }

        #[test]
        fn a_subagents_entry_and_a_line_that_is_no_entry_are_passed_over() {
            let side = entry("s1", &text("the answer"), 1)
                .replace(r#""isSidechain":false"#, r#""isSidechain":true"#);
            let (_dir, path) = file(&["{not json", "17", ENTRY, &side, r#"{"type":"assis"#]);
            assert_eq!(at_rest(&path, "the answer").map(|t| t.tokens), Some(6543));
            let (_dir, path) = file(&[&side]);
            assert_eq!(at_rest(&path, "the answer"), None);
        }

        #[test]
        fn an_api_errors_own_entry_holds_the_turn_but_not_the_size() {
            let failed = entry("e1", &text("API Error: 500"), 0)
                .replace("claude-fable-5-2", "<synthetic>")
                .replace("300", "0");
            let (_dir, path) = file(&[ENTRY, &failed]);
            assert_eq!(
                at_rest(&path, "API Error: 500").map(|t| t.tokens),
                Some(6543)
            );
        }

        #[test]
        fn a_turn_kept_with_a_secret_hidden_is_still_found() {
            let hide = |text: &str| text.replace("s3cret", "***");
            let said = entry("m1", &text("the key is s3cret"), 5);
            let (_dir, path) = file(&[&said]);
            assert_eq!(at_rest(&path, "the key is ***"), None);
            assert_eq!(
                transcript_at(&path, "the key is ***", Held::Last, &hide).map(|t| t.tokens),
                Some(326)
            );
        }
    }
}
