//! Sessions against a real holder, the fake agent and `curl`, with the hook endpoint served on
//! a loopback port.

use std::io::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use bytes::Bytes;
use foundry_holder::protocol::Request;
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::settings::Machine;
use foundry_proto::state::SessionState;
use futures::future::BoxFuture;
use tempfile::TempDir;

use super::*;
use crate::gateway::gateway;
use crate::secrets::{GATEWAY, Kept, MemorySecrets, SecretsError};
use crate::store::{Op, Store};
use crate::sync::{Conn, Dialer, Peers};
use crate::terminals::Output;
use crate::test_log::Logged;

const WAIT: Duration = Duration::from_secs(20);
const MODEL: &str = "test-model";

/// `cargo test --workspace` builds the holder and the fake agent beside the test binary's
/// `deps` folder.
fn built(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().and_then(Path::parent).unwrap().join(name);
    assert!(
        path.exists(),
        "{} is not built: run `cargo test --workspace`",
        path.display()
    );
    path
}

fn holder() -> PathBuf {
    built("foundry-holder")
}

fn fake_agent() -> PathBuf {
    built("foundry-fake-agent")
}

/// One session's worth of daemon: a data directory, a worktree, a Claude Code state file, the
/// store, the terminals, the sessions and the hook endpoint served on a loopback port.
/// Dropping it closes every holder left under the data directory.
struct Fixture {
    data: TempDir,
    worktree: TempDir,
    home: TempDir,
    me: MachineId,
    key: String,
    /// The store the sessions read the gateway key from.
    secrets: Arc<Kept<Arc<MemorySecrets>>>,
    /// What `secrets` keeps, for a change that `secrets` does not see.
    inner: Arc<MemorySecrets>,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    sessions: Sessions,
    port: u16,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn new(script: &str) -> Self {
        Self::with_prefix(script, "fs").await
    }

    /// `prefix` starts the data directory's name. A Unix socket path is at most about 100
    /// bytes, which the system's own temporary folder on macOS would take most of, so the
    /// folder is made under `/tmp`.
    async fn with_prefix(script: &str, prefix: &str) -> Self {
        Self::build(script, prefix, true).await
    }

    /// A fixture whose secret store holds no gateway key.
    async fn keyless(script: &str) -> Self {
        Self::build(script, "fk", false).await
    }

    async fn build(script: &str, prefix: &str, with_key: bool) -> Self {
        Self::build_gated(script, prefix, with_key, None).await
    }

    /// With `gate`, the sessions read the store through a [`GatedStore`] held by `gate`.
    async fn build_gated(
        script: &str,
        prefix: &str,
        with_key: bool,
        gate: Option<Arc<GatedStore>>,
    ) -> Self {
        Self::build_seen(script, prefix, with_key, move |secrets| match gate {
            Some(gated) => {
                *lock(&gated.inner) = Some(secrets);
                gated
            }
            None => secrets,
        })
        .await
    }

    async fn build_seen(
        script: &str,
        prefix: &str,
        with_key: bool,
        seen: impl FnOnce(Arc<Kept<Arc<MemorySecrets>>>) -> Arc<dyn Secrets>,
    ) -> Self {
        Self::build_in(script, prefix, with_key, seen, Path::new("/tmp")).await
    }

    async fn in_dir(script: &str, parent: &Path) -> Self {
        Self::build_in(
            script,
            "fs",
            true,
            |secrets| secrets as Arc<dyn Secrets>,
            parent,
        )
        .await
    }

    async fn build_in(
        script: &str,
        prefix: &str,
        with_key: bool,
        seen: impl FnOnce(Arc<Kept<Arc<MemorySecrets>>>) -> Arc<dyn Secrets>,
        parent: &Path,
    ) -> Self {
        let data = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(parent)
            .unwrap();
        let script_path = data.path().join("script.yaml");
        std::fs::write(&script_path, script).unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let home = tempfile::tempdir().unwrap();
        let key = format!("gw-key-{}", uuid::Uuid::new_v4());
        let config = Config {
            codex: vec![
                fake_agent().to_string_lossy().into_owned(),
                "codex".into(),
                "--script".into(),
                script_path.to_string_lossy().into_owned(),
            ],
            agy: vec![
                "sh".into(),
                data.path().join("agy.sh").to_string_lossy().into_owned(),
            ],
            grok: vec![
                fake_agent().to_string_lossy().into_owned(),
                "grok".into(),
                "--script".into(),
                script_path.to_string_lossy().into_owned(),
            ],
            foundryd: built("foundryd"),
            claude: vec![
                fake_agent().to_string_lossy().into_owned(),
                "--script".into(),
                script_path.to_string_lossy().into_owned(),
            ],
            claude_json: home.path().join(".claude.json"),
            hook_port: port,
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        };
        let inner = Arc::new(MemorySecrets::default());
        let secrets = Arc::new(Kept::new(inner.clone()));
        if with_key {
            secrets.set(GATEWAY, &key).unwrap();
        }
        let seen = seen(secrets.clone());
        let sessions = Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
            .with_secrets(seen)
            .with_folders(crate::workspaces::folder_in);
        let router = sessions.router();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        Fixture {
            data,
            worktree: tempfile::tempdir().unwrap(),
            home,
            me,
            key,
            secrets,
            inner,
            store,
            terminals,
            sessions,
            port,
            server,
        }
    }

    fn claude_json(&self) -> PathBuf {
        self.home.path().join(".claude.json")
    }

    fn settings_file(&self, id: SessionId) -> PathBuf {
        self.data.path().join("sessions").join(format!("{id}.json"))
    }

    fn curl_file(&self, id: SessionId) -> PathBuf {
        self.data.path().join("sessions").join(format!("{id}.curl"))
    }

    fn url(&self, id: impl std::fmt::Display) -> String {
        format!("http://127.0.0.1:{}/hooks/{id}", self.port)
    }

    async fn start(&self) -> SessionId {
        self.sessions
            .start(WorkspaceId::random(), self.worktree.path(), MODEL)
            .await
            .unwrap()
    }

    fn record(&self, id: SessionId) -> Option<Record<Session>> {
        record(&self.store, self.me, id)
    }

    fn state(&self, id: SessionId) -> Option<SessionState> {
        self.record(id).map(|r| r.body.state)
    }

    async fn until_state(&self, id: SessionId, want: SessionState) {
        until(&format!("session to be {want:?}"), || {
            self.state(id) == Some(want)
        })
        .await;
    }

    /// The session's hook token, as the curl config file hands it to curl.
    fn token(&self, id: SessionId) -> String {
        let config = std::fs::read_to_string(self.curl_file(id)).unwrap();
        let after = config.split("Bearer ").nth(1).unwrap();
        after.split('"').next().unwrap().to_string()
    }

    fn given_file(&self, id: SessionId) -> PathBuf {
        self.data
            .path()
            .join("sessions")
            .join(format!("{id}.given"))
    }

    /// Whether the session has left no file of its own behind.
    fn files_gone(&self, id: SessionId) -> bool {
        every_file(&self.data.path().join("sessions"), id)
            .iter()
            .all(|path| !path.exists())
    }

    /// Types a line into the session's terminal.
    async fn enter(&self, id: SessionId) {
        let terminal = self.record(id).unwrap().body.terminal;
        self.terminals
            .input(terminal, Bytes::from_static(b"\n"))
            .await
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&Request::Close.encode());
            }
        }
    }
}

/// The newest record held for session `id`.
fn record(store: &Mutex<Store>, me: MachineId, id: SessionId) -> Option<Record<Session>> {
    let store = store.lock().unwrap();
    store.session(id).unwrap().filter(|r| r.owner == me)
}

/// Every record held for session `id`.
fn records_of(store: &Mutex<Store>, me: MachineId, id: SessionId) -> Vec<Record<Session>> {
    let store = store.lock().unwrap();
    store
        .since(me, 0)
        .unwrap()
        .into_iter()
        .filter_map(|record| match record {
            AnyRecord::Session(r) if r.body.id == id => Some(r),
            _ => None,
        })
        .collect()
}

fn session_records(store: &Mutex<Store>, me: MachineId) -> usize {
    let store = store.lock().unwrap();
    store
        .since(me, 0)
        .unwrap()
        .into_iter()
        .filter(|record| matches!(record, AnyRecord::Session(_)))
        .count()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Like [`until`] for a paused clock: yields instead of sleeping, so time does not move.
async fn until_paused(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Reads `snapshot` then the stream until `done` holds for what has been seen.
async fn read_until(snapshot: &[u8], stream: &mut Output, done: impl Fn(&str) -> bool) -> String {
    let mut seen = snapshot.to_vec();
    let deadline = Instant::now() + WAIT;
    while !done(&String::from_utf8_lossy(&seen)) {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, stream.next()).await {
            Ok(Some(Ok(bytes))) => seen.extend_from_slice(&bytes),
            other => panic!(
                "no more output ({:?}); seen: {:?}",
                other.map(|o| o.is_some()),
                String::from_utf8_lossy(&seen)
            ),
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// POSTs `body` to `url` and gives the status. `token` is sent as the bearer token when given.
async fn post(url: String, token: Option<String>, body: &'static str) -> u16 {
    tokio::task::spawn_blocking(move || {
        let mut request = ureq::post(&url);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        match request.send(body) {
            Ok(response) => response.status().as_u16(),
            Err(ureq::Error::StatusCode(code)) => code,
            Err(other) => panic!("the request failed: {other}"),
        }
    })
    .await
    .unwrap()
}

const WALK: &str = r"
- wait_input
- hook: {event: SessionStart}
- wait_input
- hook: {event: UserPromptSubmit}
- wait_input
- hook: {event: Notification}
- wait_input
- hook: {event: PostToolUse, tool_name: Bash}
- wait_input
- hook: {event: Stop}
- wait_input
- hook: {event: SessionEnd}
- wait_input
- exit: 0
";

#[tokio::test]
async fn every_row_of_the_state_table_is_reached_with_the_fake_agent() {
    let f = Fixture::new(WALK).await;
    let id = f.start().await;
    let token = f.token(id);
    assert_eq!(f.state(id), Some(SessionState::Starting));

    for want in [
        SessionState::Idle,
        SessionState::Working,
        SessionState::WaitingForYou,
        SessionState::Working,
        SessionState::Idle,
        SessionState::Finished,
    ] {
        f.enter(id).await;
        f.until_state(id, want).await;
    }

    // The last line lets the agent exit 0, and the settings file goes once the exit is seen.
    f.enter(id).await;
    until("the exit to be seen", || f.files_gone(id)).await;
    assert_eq!(f.state(id), Some(SessionState::Finished));

    // The session has ended: a late hook with its own token is refused like an unknown one.
    let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    assert_eq!(post(f.url(id), Some(token), body).await, 403);
    assert_eq!(f.state(id), Some(SessionState::Finished));
}

#[tokio::test]
async fn a_child_that_exits_non_zero_is_failed() {
    let f = Fixture::new("- exit: 3\n").await;
    let id = f.start().await;

    f.until_state(id, SessionState::Failed).await;

    until("the exit to be seen", || f.files_gone(id)).await;
    assert_eq!(f.state(id), Some(SessionState::Failed));
}

#[tokio::test]
async fn a_session_of_an_owner_that_was_never_heard_from_shows_as_unreachable() {
    struct NoDialer;
    impl Dialer for NoDialer {
        fn dial(&self, _peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no route")) })
        }
    }

    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let held = f.record(id).unwrap();
    assert_eq!(held.body.state, SessionState::Starting);

    let other = MachineId::random();
    let other_dir = tempfile::tempdir().unwrap();
    let other_store = Arc::new(Mutex::new(
        Store::open(other_dir.path().join("foundry.db")).unwrap(),
    ));
    other_store
        .lock()
        .unwrap()
        .apply(&AnyRecord::Session(held), f.me)
        .unwrap();
    let peers = Peers::new(other, other_store, Arc::new(NoDialer));

    let seen = peers.state().await.unwrap();

    let shown: Vec<_> = seen
        .iter()
        .filter_map(|r| match r {
            AnyRecord::Session(r) if r.body.id == id => Some(r.body.state),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [SessionState::Unreachable]);
}

#[tokio::test]
async fn the_record_names_its_workspace_terminal_and_model_and_the_child_gets_its_settings() {
    let f = Fixture::new("- print_args\n- wait_input\n").await;
    let workspace = WorkspaceId::random();
    let id = f
        .sessions
        .start(workspace, f.worktree.path(), MODEL)
        .await
        .unwrap();

    let held = f.record(id).unwrap();
    assert_eq!(held.body.id, id);
    assert_eq!(held.body.workspace, workspace);
    assert_eq!(held.body.model, MODEL);
    assert!(!held.deleted);

    let (snapshot, mut output) = f.terminals.attach(held.body.terminal).await.unwrap();
    let settings = f.settings_file(id);
    let seen = read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains(&format!("ARG={}", settings.display())) && seen.contains("ARG=test-model")
    })
    .await;
    assert!(seen.contains("ARG=--settings"), "{seen}");
    assert!(seen.contains("ARG=--model"), "{seen}");

    assert_eq!(
        std::fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let claude: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.claude_json()).unwrap()).unwrap();
    let trusted = std::fs::canonicalize(f.worktree.path()).unwrap();
    assert_eq!(
        claude["projects"][trusted.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
}

/// What the fake agent showed in the session's terminal, read until `done` holds for it.
struct Shown {
    text: String,
}

impl Shown {
    async fn until(f: &Fixture, id: SessionId, done: impl Fn(&Shown) -> bool) -> Shown {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let text = read_until(&snapshot.bytes, &mut output, |text| {
            done(&Shown {
                text: text.to_owned(),
            })
        })
        .await;
        Shown { text }
    }

    /// The arguments it printed with `print_args`.
    fn args(&self) -> Vec<String> {
        self.text
            .lines()
            .filter_map(|l| l.trim_end().strip_prefix("ARG=").map(str::to_owned))
            .collect()
    }

    /// The prompts it took with `wait_prompt`. A line still being printed is not read yet.
    fn prompts(&self) -> Vec<String> {
        let printed = self.text.rfind('\n').map_or("", |end| &self.text[..end]);
        printed
            .lines()
            // The sign that the agent takes input may come first on the line.
            .filter_map(|l| l.trim_end().split_once("PROMPT=").map(|(_, json)| json))
            .map(|json| serde_json::from_str(json).unwrap())
            .collect()
    }

    /// How many times it turned bracketed paste on: each `wait_prompt` that has begun.
    fn waits(&self) -> usize {
        self.text.matches("\u{1b}[?2004h").count()
    }
}

/// Types `keys` into the session's terminal, as the person would.
async fn type_keys(f: &Fixture, id: SessionId, keys: &'static [u8]) {
    let terminal = f.record(id).unwrap().body.terminal;
    f.terminals
        .input(terminal, Bytes::from_static(keys))
        .await
        .unwrap();
}

async fn start_on(f: &Fixture, prompt: &str) -> SessionId {
    f.sessions
        .start_with(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            Some(prompt),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn a_first_prompt_is_in_no_argument_and_is_typed_as_one_prompt_once_the_agent_takes_input() {
    let f = Fixture::new(
        "- print_args\n- hook: {event: SessionStart}\n- wait_prompt\n- wait_prompt\n- wait_input\n",
    )
    .await;
    let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
    // A leading dash, a quote, a newline, and an escape that would end a paste early and
    // submit the rest as a second prompt.
    let id = start_on(
        &f,
        "-v fix the login,\nthen say \"done\" \u{1b}[201~\r and stop",
    )
    .await;

    let shown = Shown::until(&f, id, |s| s.prompts().len() == 1 && s.waits() == 2).await;
    let args = shown.args();
    assert!(
        args.ends_with(&["--model".to_string(), MODEL.to_string()]),
        "{args:?}"
    );
    assert!(
        !args.iter().any(|a| a.contains("fix the login")),
        "the prompt is in the arguments: {args:?}"
    );
    // The escape is dropped; everything else arrives, newlines kept, as the first input.
    let want = "-v fix the login,\nthen say \"done\" [201~\n and stop";
    assert_eq!(shown.prompts(), [want]);
    // Its hook reports it as any typed prompt.
    until("the prompt's hook", || {
        f.sessions.trail(id).is_some_and(|t| !t.is_empty())
    })
    .await;
    let trail = f.sessions.trail(id).unwrap();
    let texts: Vec<&str> = trail.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        ["-v fix the login, then say \"done\" [201~ and stop"]
    );

    // A second prompt typed by the person is the second prompt: nothing else was typed.
    type_keys(&f, id, b"next\r").await;
    let shown = Shown::until(&f, id, |s| s.prompts().len() == 2).await;
    assert_eq!(shown.prompts(), [want, "next"]);
}

#[tokio::test]
async fn a_first_prompt_waits_for_the_session_to_start_though_a_screen_before_it_takes_input() {
    // The first input is a screen before the session starts, as the trust prompt is: it turns
    // bracketed paste on before `SessionStart`. The input box draws a moment after the hook.
    let f = Fixture::new(
        "- wait_prompt\n- hook: {event: SessionStart}\n- sleep_ms: 300\n- print: BOX\n- wait_prompt\n- wait_input\n",
    )
    .await;
    let id = start_on(&f, "fix the login").await;
    Shown::until(&f, id, |s| s.waits() == 1).await;
    // Time enough for a daemon that went by the sign alone, even after the grace, to have typed
    // the prompt into it.
    tokio::time::sleep(claude::EARLIER_SIGN_GRACE + Duration::from_millis(500)).await;
    type_keys(&f, id, b"yes\r").await;
    let shown = Shown::until(&f, id, |s| s.prompts().len() == 2).await;
    assert_eq!(shown.prompts(), ["yes", "fix the login"]);
    // The earlier screen's sign does not count for the box: the paste waits for the box's own.
    assert!(
        !shown.text.contains("[200~"),
        "typed before the box took input: {:?}",
        shown.text
    );
}

#[tokio::test]
async fn a_first_prompt_after_an_earlier_screens_sign_is_typed_a_moment_after_the_session_starts() {
    // The box gives no sign of its own and the agent shows nothing more after `SessionStart`:
    // the earlier screen's sign still counts once the grace is over.
    let f = Fixture::new(
        "- wait_prompt\n- hook: {event: SessionStart}\n- wait_input\n- print: TOOK\n- wait_input\n",
    )
    .await;
    let id = start_on(&f, "fix the login").await;
    Shown::until(&f, id, |s| s.waits() == 1).await;
    type_keys(&f, id, b"yes\r").await;
    let shown = Shown::until(&f, id, |s| s.text.contains("TOOK")).await;
    assert!(shown.text.contains("[200~"), "{:?}", shown.text);
}

#[tokio::test]
async fn a_first_prompt_waits_for_the_agent_to_take_input_though_the_session_started() {
    let f = Fixture::new(
        "- hook: {event: SessionStart}\n- sleep_ms: 500\n- print: DRAWN\n- wait_prompt\n- wait_input\n",
    )
    .await;
    let id = start_on(&f, "fix the login").await;
    let shown = Shown::until(&f, id, |s| s.prompts().len() == 1).await;
    assert_eq!(shown.prompts(), ["fix the login"]);
    // The terminal echoes keys that arrive before the agent takes input, and the agent reads
    // with echo off, so a paste that waited for it shows nowhere.
    assert!(
        !shown.text.contains("[200~"),
        "typed before the agent took input: {:?}",
        shown.text
    );
}

/// A first prompt whose keys are `claude::typed_prompt("go")`.
fn first_prompt() -> (FirstPrompt, Awaited) {
    (
        FirstPrompt::new(Some("go")),
        Awaited::Prompt(Bytes::from(claude::typed_prompt("go"))),
    )
}

const SIGN: &[u8] = b"box \x1b[?2004h";

#[test]
fn a_first_prompt_is_not_ready_before_the_session_starts_or_with_no_sign() {
    let now = tokio::time::Instant::now();
    let long = Duration::from_secs(3600);

    // A sign, and no `SessionStart`.
    let (mut first, _) = first_prompt();
    first.read(SIGN, false);
    assert_eq!(first.ready(None, now + long), None);
    assert_eq!(first.grace_ends(None), None);

    // `SessionStart`, and no sign: there is no moment to wait for either.
    let (mut first, _) = first_prompt();
    first.read(b"drawing", true);
    assert_eq!(first.ready(Some(now), now + long), None);
    assert_eq!(first.grace_ends(Some(now)), None);
    assert!(first.waiting());
}

#[test]
fn a_first_prompt_is_ready_at_once_on_a_sign_after_the_start_and_is_given_once() {
    let now = tokio::time::Instant::now();
    let (mut first, keys) = first_prompt();
    // The sign is cut between two reads.
    first.read(b"box \x1b[?20", true);
    assert_eq!(first.ready(Some(now), now), None);
    first.read(b"04h", true);
    // The box's own sign needs no grace.
    assert_eq!(first.grace_ends(Some(now)), None);
    assert_eq!(first.ready(Some(now), now), Some(keys));
    assert!(!first.waiting());
    assert_eq!(first.ready(Some(now), now + Duration::from_secs(60)), None);
}

#[test]
fn a_first_prompt_with_a_sign_from_before_the_start_is_ready_when_the_grace_is_over() {
    let started = tokio::time::Instant::now();
    let over = started + claude::EARLIER_SIGN_GRACE;
    let (mut first, keys) = first_prompt();
    first.read(SIGN, false);
    assert_eq!(first.grace_ends(Some(started)), Some(over));
    assert_eq!(
        first.ready(Some(started), over - Duration::from_millis(1)),
        None
    );
    assert_eq!(first.ready(Some(started), over), Some(keys));
    assert_eq!(first.grace_ends(Some(started)), None);
}

#[test]
fn a_sign_after_the_start_takes_the_place_of_one_from_before_it() {
    let started = tokio::time::Instant::now();
    let (mut first, keys) = first_prompt();
    first.read(SIGN, false);
    first.read(SIGN, true);
    assert_eq!(first.ready(Some(started), started), Some(keys));
}

#[test]
fn a_sign_the_terminal_already_held_on_attach_counts_as_one_from_before_the_start() {
    // The follower was cut off after `SessionStart` and attaches again: the terminal's stored
    // output still holds an earlier screen's sign, and the box has not given its own.
    let started = tokio::time::Instant::now();
    let over = started + claude::EARLIER_SIGN_GRACE;
    let (mut first, keys) = first_prompt();
    first.attached(SIGN);
    assert_eq!(
        first.ready(Some(started), over - Duration::from_millis(1)),
        None
    );
    assert_eq!(first.grace_ends(Some(started)), Some(over));
    assert_eq!(first.ready(Some(started), over), Some(keys));

    // Half a sign read before the cut does not join what the terminal holds after it.
    let (mut first, _) = first_prompt();
    first.read(b"\x1b[?20", true);
    first.attached(b"04h");
    first.read(b"more", true);
    assert_eq!(first.ready(Some(started), over), None);

    // A sign the box gave before the cut still stands.
    let (mut first, keys) = first_prompt();
    first.read(SIGN, true);
    first.attached(SIGN);
    assert_eq!(first.ready(Some(started), started), Some(keys));
}

#[tokio::test]
async fn a_long_first_prompt_arrives_whole_and_is_typed_once() {
    let f =
        Fixture::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_prompt\n- wait_input\n")
            .await;
    // Past the 800 characters and three lines Claude Code shows as typed. Each line is short
    // enough for the fake agent's terminal, which hands input over a line at a time.
    let lines: Vec<String> = (0..25)
        .map(|n| format!("{n:02}{}", " fix the login é".repeat(5)))
        .collect();
    let want = lines.join("\n");
    assert!(want.chars().count() > 2000);
    let id = start_on(&f, &want).await;

    let shown = Shown::until(&f, id, |s| s.prompts().len() == 1 && s.waits() == 2).await;
    assert_eq!(shown.prompts(), [want.as_str()]);
    type_keys(&f, id, b"next\r").await;
    let shown = Shown::until(&f, id, |s| s.prompts().len() == 2).await;
    assert_eq!(shown.prompts(), [want.as_str(), "next"]);
}

#[tokio::test]
async fn a_blank_first_prompt_is_none_and_nothing_is_typed() {
    let f =
        Fixture::new("- print_args\n- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n")
            .await;
    let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
    let id = start_on(&f, "  \n ").await;
    let shown = Shown::until(&f, id, |s| s.waits() == 1 && !s.args().is_empty()).await;
    let args = shown.args();
    assert!(
        args.ends_with(&["--model".to_string(), MODEL.to_string()]),
        "{args:?}"
    );
    // Time enough for a daemon that kept a blank prompt to have typed it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    type_keys(&f, id, b"mine\r").await;
    let shown = Shown::until(&f, id, |s| !s.prompts().is_empty()).await;
    assert_eq!(shown.prompts(), ["mine"]);
}

#[tokio::test]
async fn a_hook_with_a_wrong_token_or_for_an_unknown_session_is_403_and_changes_nothing() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let before = f.record(id).unwrap();
    let body = r#"{"hook_event_name":"SessionStart"}"#;
    let token = f.token(id);

    // No token, a wrong token, a token for another session, an unknown session, a malformed id.
    assert_eq!(post(f.url(id), None, body).await, 403);
    assert_eq!(post(f.url(id), Some("nope".into()), body).await, 403);
    assert_eq!(post(f.url(id), Some(format!("{token}0")), body).await, 403);
    let unknown = SessionId::random();
    assert_eq!(post(f.url(unknown), Some(token.clone()), body).await, 403);
    assert_eq!(
        post(f.url("not-a-uuid"), Some(token.clone()), body).await,
        403
    );

    let after = f.record(id).unwrap();
    assert_eq!(after, before);
    assert!(f.record(unknown).is_none());
}

#[tokio::test]
async fn a_right_token_with_a_body_that_is_not_a_hook_is_400_and_changes_nothing() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let before = f.record(id).unwrap();
    let token = f.token(id);

    assert_eq!(post(f.url(id), Some(token.clone()), "not json").await, 400);
    assert_eq!(
        post(f.url(id), Some(token.clone()), r#"{"a":1}"#).await,
        400
    );
    assert_eq!(
        post(f.url(id), Some(token.clone()), r#"{"hook_event_name":7}"#).await,
        400
    );
    assert_eq!(f.record(id).unwrap(), before);

    // The same token with a hook moves the state.
    let body = r#"{"hook_event_name":"SessionStart","session_id":"x"}"#;
    assert_eq!(post(f.url(id), Some(token), body).await, 204);
    f.until_state(id, SessionState::Idle).await;
}

#[tokio::test]
async fn a_hook_from_a_non_loopback_address_is_refused_and_changes_nothing() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let before = f.record(id).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
    );
    let body = Bytes::from_static(br#"{"hook_event_name":"UserPromptSubmit"}"#);

    let from = |peer: &str| ConnectInfo(peer.parse::<SocketAddr>().unwrap());
    let call = |peer: &str| {
        let answered = hooks::hook(
            State(f.sessions.inner.clone()),
            from(peer),
            UrlPath(id.to_string()),
            headers.clone(),
            body.clone(),
        );
        async move { answered.await.status() }
    };

    assert_eq!(call("100.64.0.7:40000").await, StatusCode::FORBIDDEN);
    assert_eq!(call("[2001:db8::1]:40000").await, StatusCode::FORBIDDEN);
    assert_eq!(f.record(id).unwrap(), before);

    // The same call from loopback, plain or as an IPv4-mapped IPv6 address, is taken.
    assert_eq!(
        call("[::ffff:127.0.0.1]:40000").await,
        StatusCode::NO_CONTENT
    );
    f.until_state(id, SessionState::Working).await;
}

/// Lets every task that can run, run, without moving the paused clock.
async fn settle() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A hook call from loopback with the session's token, made straight at the handler.
async fn loopback_hook(f: &Fixture, id: SessionId, body: &'static str) -> StatusCode {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
    );
    hooks::hook(
        State(f.sessions.inner.clone()),
        ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
        UrlPath(id.to_string()),
        headers,
        Bytes::from_static(body.as_bytes()),
    )
    .await
    .status()
}

#[tokio::test]
async fn ten_minutes_of_silence_since_the_last_hook_or_output_is_stuck_and_one_byte_clears_it() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    f.until_state(id, SessionState::Working).await;
    let terminal = f.record(id).unwrap().body.terminal;
    // Let the agent's own output reach the follower before the clock stops.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let minutes = |m: u64| Duration::from_secs(m * 60);

    tokio::time::pause();
    tokio::time::advance(minutes(9)).await;
    settle().await;
    assert_eq!(f.state(id), Some(SessionState::Working), "9 minutes");

    // A hook restarts the count: 9 more minutes is 18 since the start, and not stuck.
    let body = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#;
    assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    settle().await;
    tokio::time::advance(minutes(9)).await;
    settle().await;
    assert_eq!(f.state(id), Some(SessionState::Working), "9 since the hook");

    tokio::time::advance(minutes(1) + Duration::from_secs(1)).await;
    until_paused("the session to be stuck", || {
        f.state(id) == Some(SessionState::Stuck)
    })
    .await;

    // The terminal echoes the typed byte: output, and no hook.
    tokio::time::resume();
    f.terminals
        .input(terminal, Bytes::from_static(b"x"))
        .await
        .unwrap();
    f.until_state(id, SessionState::Working).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The count restarts at that byte, and the timer is armed again after the recovery.
    tokio::time::pause();
    settle().await;
    tokio::time::advance(minutes(9)).await;
    settle().await;
    tokio::time::resume();
    f.terminals
        .input(terminal, Bytes::from_static(b"y"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    tokio::time::pause();
    settle().await;
    tokio::time::advance(minutes(9)).await;
    settle().await;
    assert_eq!(f.state(id), Some(SessionState::Working), "9 since the byte");
    tokio::time::advance(minutes(1) + Duration::from_secs(1)).await;
    until_paused("the session to be stuck again", || {
        f.state(id) == Some(SessionState::Stuck)
    })
    .await;
    tokio::time::resume();
}

/// Makes the next `n` writes of session records fail, as a busy store would.
fn fail_next_writes(f: &Fixture, n: usize) {
    f.store.lock().unwrap().fail(Op::Apply("session"), n);
}

#[tokio::test]
async fn an_exit_whose_record_cannot_be_written_is_written_once_the_store_answers() {
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = f.start().await;
    fail_next_writes(&f, 3);

    f.enter(id).await;

    f.until_state(id, SessionState::Finished).await;
    until("its files to go", || f.files_gone(id)).await;
    assert_eq!(
        f.store.lock().unwrap().failing(Op::Apply("session")),
        0,
        "every failure was met and tried past"
    );
}

#[tokio::test]
async fn a_stall_whose_record_cannot_be_written_is_written_once_the_store_answers() {
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- wait_input
",
    )
    .await;
    let id = f.start().await;
    f.until_state(id, SessionState::Working).await;
    // Let the agent's own output reach the follower before the clock stops.
    tokio::time::sleep(Duration::from_millis(300)).await;

    tokio::time::pause();
    settle().await;
    fail_next_writes(&f, 2);
    tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
    // Each step moves the clock past the wait before the next try.
    for _ in 0..200 {
        if f.state(id) == Some(SessionState::Stuck) {
            break;
        }
        settle().await;
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    assert_eq!(f.state(id), Some(SessionState::Stuck));
    tokio::time::resume();
}

#[tokio::test]
async fn a_hook_whose_record_cannot_be_written_at_first_is_written_and_answered_204() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    fail_next_writes(&f, 2);

    let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);

    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_hook_the_store_never_takes_is_500_before_the_hook_command_gives_up() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let before = f.record(id).unwrap();
    fail_next_writes(&f, usize::MAX);

    let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    let asked = Instant::now();
    let answer = tokio::time::timeout(WAIT, post(f.url(id), Some(f.token(id)), body)).await;
    assert_eq!(answer.expect("an answer"), 500);

    // The hook command waits 5 seconds for an answer.
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "{:?}",
        asked.elapsed()
    );
    fail_next_writes(&f, 0);
    assert_eq!(f.record(id).unwrap(), before);
}

#[tokio::test]
async fn a_hook_whose_caller_stops_waiting_mid_write_still_keeps_memory_and_record_alike() {
    let f = Fixture::new("- hook: {event: SessionStart}\n- wait_input\n").await;
    let id = f.start().await;
    f.until_state(id, SessionState::Idle).await;

    // Hold the store, so the hook's write waits on it.
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let store = f.store.clone();
    let holder = std::thread::spawn(move || {
        let _held = store.lock().unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    locked_rx.recv().unwrap();

    // curl gives up and the request is dropped while the write waits.
    let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    let gave_up =
        tokio::time::timeout(Duration::from_millis(300), loopback_hook(&f, id, body)).await;
    assert!(
        gave_up.is_err(),
        "the hook was answered while the store was held"
    );
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    f.until_state(id, SessionState::Working).await;

    // The next Stop moves the state on from Working, so it is written.
    let body = r#"{"hook_event_name":"Stop"}"#;
    assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
    assert_eq!(f.state(id), Some(SessionState::Idle));
}

#[tokio::test]
async fn an_exit_that_cannot_be_read_is_tried_again_with_a_growing_wait_and_one_warning() {
    let logs = Logged::everywhere();
    let f = Fixture::new("- wait_input\n- exit: 0\n").await;
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    f.store.lock().unwrap().fail(Op::Since, 4);

    let entered = Instant::now();
    f.enter(id).await;

    f.until_state(id, SessionState::Finished).await;
    // Four failed reads wait 100, 200, 400 and 800 ms before the next try.
    assert!(
        entered.elapsed() >= Duration::from_millis(1500),
        "{:?}",
        entered.elapsed()
    );
    let logs = logs.text();
    let warnings = logs
        .lines()
        .filter(|l| l.contains("terminal exit not read") && l.contains(&terminal.to_string()))
        .count();
    assert_eq!(warnings, 1, "{logs}");
}

#[tokio::test]
async fn the_gateway_key_is_in_the_childs_environment_and_in_no_log_line_or_file() {
    let logs = Logged::everywhere();
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- wait_input
",
    )
    .await;
    let id = f.start().await;
    let held = f.record(id).unwrap();
    let token = f.token(id);
    // The script fires SessionStart first. The store keeps the newest record only, so this is
    // the one record there is: it carries the real terminal, never the nil placeholder.
    let records = records_of(&f.store, f.me, id);
    assert!(!records.is_empty());
    assert!(
        records
            .iter()
            .all(|r| r.body.terminal.0 != uuid::Uuid::nil()),
        "{records:?}"
    );

    let (snapshot, mut output) = f.terminals.attach(held.body.terminal).await.unwrap();
    let want_key = format!("ANTHROPIC_AUTH_TOKEN={}", f.key);
    read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains(&want_key) && seen.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:9/gateway")
    })
    .await;

    // A refused hook and a failed start, the two ways a key could leak into a log.
    assert_eq!(
        post(
            f.url(id),
            Some("wrong".into()),
            r#"{"hook_event_name":"Stop"}"#
        )
        .await,
        403
    );
    std::fs::write(f.claude_json(), "not json").unwrap();
    assert!(
        f.sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;

    let logged = logs.text();
    assert!(
        logged.contains("session started") && logged.contains(&id.to_string()),
        "the capture works: {logged}"
    );
    assert!(!logged.contains(&f.key), "the gateway key is logged");
    assert!(!logged.contains(&token), "the hook token is logged");
    let settings = std::fs::read_to_string(f.settings_file(id)).unwrap();
    assert!(
        !settings.contains(&token),
        "the hook token is in the settings file"
    );
    assert!(
        !settings.contains(&f.key),
        "the gateway key is in the settings file"
    );
    let gateway = Gateway {
        base_url: "http://x".into(),
        key: f.key.clone(),
    };
    assert!(
        !format!("{:?}", f.sessions.inner.config).contains(&f.key),
        "the config holds no key"
    );
    let shown = format!("{gateway:?}");
    assert!(
        !shown.contains(&f.key) && shown.contains("<redacted>"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_start_with_an_unusable_claude_json_fails_and_leaves_nothing_behind() {
    let f = Fixture::new("- wait_input\n").await;
    let text = r#"{"oauthAccount": "SECRET-VALUE" nope"#;
    std::fs::write(f.claude_json(), text).unwrap();

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    assert!(
        matches!(error, SessionError::ClaudeState { .. }),
        "{error:?}"
    );
    assert!(!format!("{error} {error:?}").contains("SECRET-VALUE"));
    assert_eq!(std::fs::read_to_string(f.claude_json()).unwrap(), text);
    let sockets = std::fs::read_dir(f.data.path().join("terminals"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(sockets, 0, "a terminal was started");
    assert_eq!(session_records(&f.store, f.me), 0);
    let settings = std::fs::read_dir(f.data.path().join("sessions"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(settings, 0, "a settings file is left");
}

#[tokio::test]
async fn a_command_that_cannot_start_fails_the_start_and_leaves_no_session_or_settings() {
    let mut f = Fixture::new("- wait_input\n").await;
    // Rebuild the sessions over a command that does not exist.
    let config = Config {
        codex: vec!["codex".into()],
        agy: vec!["agy".into()],
        grok: vec!["grok".into()],
        foundryd: "foundryd".into(),
        claude: vec!["/nonexistent/claude".into()],
        claude_json: f.claude_json(),
        hook_port: f.port,
        gateway_url: Some("http://127.0.0.1:9".into()),
        sandbox: None,
    };
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        config,
    )
    .with_secrets(f.secrets.clone());

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Terminal(_)), "{error:?}");
    assert_eq!(session_records(&f.store, f.me), 0);
    let settings = std::fs::read_dir(f.data.path().join("sessions"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(settings, 0, "a settings file is left");
}

#[tokio::test]
async fn a_start_whose_record_cannot_be_written_closes_its_terminal_and_leaves_nothing_behind() {
    let f = Fixture::new("- wait_input\n").await;
    fail_next_writes(&f, 1);

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Store(_)), "{error:?}");
    assert_eq!(session_records(&f.store, f.me), 0);
    let settings = std::fs::read_dir(f.data.path().join("sessions"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(settings, 0, "a settings or curl file is left");
    assert!(
        lock(&f.sessions.inner.live).is_empty(),
        "the session is live"
    );
    // The terminal was started, then closed: its holder ends and removes its socket.
    until("the terminal's holder to go", || {
        std::fs::read_dir(f.data.path().join("terminals"))
            .map(|dir| dir.flatten().count())
            .unwrap_or(0)
            == 0
    })
    .await;
}

/// Reads the terminal until `marker` is printed. Under load this reader can fall behind and be
/// cut off by the holder too; it then attaches again, and the new snapshot holds what it missed.
async fn until_printed(f: &Fixture, terminal: TerminalId, marker: &str) {
    let deadline = Instant::now() + WAIT;
    'attach: loop {
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let mut tail = snapshot.bytes.to_vec();
        loop {
            tail.drain(..tail.len().saturating_sub(64));
            if String::from_utf8_lossy(&tail).contains(marker) {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, output.next()).await {
                Ok(Some(Ok(bytes))) => tail.extend_from_slice(&bytes),
                Ok(Some(Err(TerminalError::Detached(_)))) => continue 'attach,
                other => panic!("no {marker:?} in the output: {other:?}"),
            }
        }
    }
}

#[tokio::test]
async fn a_hook_applied_after_its_session_left_the_live_map_writes_nothing() {
    // As for a hook that waited on the body lock while the start failed and dropped the
    // session: it must not write a record for a session the caller was told failed.
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let before = f.record(id).unwrap();
    let records = session_records(&f.store, f.me);
    let live = f.sessions.inner.live(id).unwrap();
    lock(&f.sessions.inner.live).remove(&id);

    let state = f
        .sessions
        .inner
        .event(&live, Event::Hook(state::Hook::UserPromptSubmit))
        .await
        .unwrap();

    assert_eq!(state, SessionState::Starting);
    assert_eq!(session_records(&f.store, f.me), records);
    assert_eq!(f.record(id).unwrap(), before);
}

#[tokio::test]
async fn a_follower_the_holder_cuts_off_attaches_again_and_still_sees_the_exit() {
    // More output than the holder keeps for one client that does not read.
    let big = "x".repeat(6 * 1024 * 1024);
    let f = Fixture::new(&format!(
        "- wait_input\n- print: {big}\n- print: AFTER-BIG\n- wait_input\n- exit: 0\n"
    ))
    .await;
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let live = f.sessions.inner.live(id).unwrap();

    // While the session's body is held, the follower blocks on the first output it reports and
    // reads no more, so its backlog in the holder passes the limit and the holder cuts it off.
    let held = live.body.lock().await;
    f.enter(id).await;
    until_printed(&f, terminal, "AFTER-BIG").await;
    drop(held);

    f.enter(id).await;

    f.until_state(id, SessionState::Finished).await;
    until("its files to go", || f.files_gone(id)).await;
}

#[tokio::test]
async fn a_clear_does_not_end_the_session() {
    // Claude Code sends SessionEnd with reason "clear", then SessionStart with source "clear",
    // and keeps running.
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- hook: {event: SessionEnd, reason: clear}
- hook: {event: SessionStart, source: clear}
- hook: {event: UserPromptSubmit}
- print: DONE
- wait_input
",
    )
    .await;
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();

    // Every hook is posted and answered before the agent prints.
    read_until(&snapshot.bytes, &mut output, |seen| seen.contains("DONE")).await;

    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_resume_does_not_end_the_session() {
    // Claude Code's /resume sends SessionEnd with reason "resume", then SessionStart with source
    // "resume", and keeps running.
    let f = Fixture::new(
        "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- hook: {event: SessionEnd, reason: resume}
- hook: {event: SessionStart, source: resume}
- hook: {event: UserPromptSubmit}
- print: DONE
- wait_input
",
    )
    .await;
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();

    // Every hook is posted and answered before the agent prints.
    read_until(&snapshot.bytes, &mut output, |seen| seen.contains("DONE")).await;

    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_session_end_that_does_not_continue_still_ends_it() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let body = r#"{"hook_event_name":"SessionEnd","reason":"logout"}"#;

    assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);

    assert_eq!(f.state(id), Some(SessionState::Finished));
}

#[tokio::test]
async fn closing_the_terminal_ends_the_session_and_removes_its_files() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;

    f.terminals.close(terminal).await.unwrap();

    until("the session to end", || {
        matches!(
            f.state(id),
            Some(SessionState::Failed | SessionState::Finished)
        )
    })
    .await;
    assert_eq!(f.state(id), Some(SessionState::Failed));
    until("its files to go", || f.files_gone(id)).await;
}

#[tokio::test]
async fn two_starts_at_once_both_get_their_worktree_trusted() {
    let f = Fixture::new("- wait_input\n").await;
    let other = tempfile::tempdir().unwrap();

    let (a, b) = tokio::join!(
        f.sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL),
        f.sessions.start(WorkspaceId::random(), other.path(), MODEL),
    );
    a.unwrap();
    b.unwrap();

    let claude: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.claude_json()).unwrap()).unwrap();
    for worktree in [f.worktree.path(), other.path()] {
        let key = std::fs::canonicalize(worktree).unwrap();
        assert_eq!(
            claude["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true,
            "{key:?}"
        );
    }
}

#[tokio::test]
async fn another_sessions_token_is_refused_and_changes_nothing() {
    let f = Fixture::new("- wait_input\n").await;
    let a = f.start().await;
    let b = f.start().await;
    let (before_a, before_b) = (f.record(a).unwrap(), f.record(b).unwrap());
    let (token_a, token_b) = (f.token(a), f.token(b));
    assert_ne!(token_a, token_b);
    let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;

    assert_eq!(post(f.url(b), Some(token_a), body).await, 403);
    assert_eq!(post(f.url(a), Some(token_b), body).await, 403);

    assert_eq!(f.record(a).unwrap(), before_a);
    assert_eq!(f.record(b).unwrap(), before_b);
}

#[tokio::test]
async fn a_start_the_caller_stops_waiting_for_still_finishes() {
    let f = Fixture::new(
        "
- wait_input
- hook: {event: SessionStart}
- wait_input
",
    )
    .await;
    let settings_dir = f.data.path().join("sessions");

    // The caller gives up as soon as the settings file exists, which is before the terminal.
    tokio::select! {
        biased;
        () = async {
            while std::fs::read_dir(&settings_dir).map_or(0, |d| d.flatten().count()) == 0 {
                tokio::task::yield_now().await;
            }
        } => {}
        started = f.sessions.start(WorkspaceId::random(), f.worktree.path(), MODEL) => {
            panic!("the start finished before the caller gave up: {started:?}");
        }
    }

    until("the session's record", || {
        session_records(&f.store, f.me) > 0
    })
    .await;
    let held = {
        let store = f.store.lock().unwrap();
        store
            .since(f.me, 0)
            .unwrap()
            .into_iter()
            .find_map(|r| match r {
                AnyRecord::Session(r) => Some(r),
                _ => None,
            })
            .unwrap()
    };
    assert!(f.terminals.attach(held.body.terminal).await.is_ok());

    f.enter(held.body.id).await;
    f.until_state(held.body.id, SessionState::Idle).await;
}

#[tokio::test]
async fn hooks_reach_the_daemon_when_the_data_dir_has_a_space_and_a_quote_in_its_path() {
    let f = Fixture::with_prefix("- hook: {event: SessionStart}\n- wait_input\n", "f s'q ").await;
    let id = f.start().await;

    f.until_state(id, SessionState::Idle).await;
}

#[tokio::test]
async fn the_hook_token_is_in_a_private_curl_config_and_not_in_the_settings_or_the_command() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let token = f.token(id);

    let config = std::fs::read_to_string(f.curl_file(id)).unwrap();
    assert!(config.contains(&format!("header = \"Authorization: Bearer {token}\"")));
    assert!(config.contains(&format!("url = \"{}\"", f.url(id))));
    assert_eq!(
        std::fs::metadata(f.curl_file(id))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let settings = std::fs::read_to_string(f.settings_file(id)).unwrap();
    assert!(
        !settings.contains(&token) && !settings.contains("Bearer"),
        "{settings}"
    );
    assert!(
        settings.contains(&f.curl_file(id).display().to_string()),
        "{settings}"
    );
}

#[tokio::test]
async fn a_sessions_brief_names_its_first_prompt_and_its_newest_step_with_its_secrets_hidden() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let other = f.start().await;
    assert_eq!(f.sessions.briefs().get(&id), Some(&brief::Brief::default()));

    let token = f.token(other);
    let prompt = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "prompt": format!("fix it with {} and {token}", f.key),
    });
    let prompt: &'static str = Box::leak(prompt.to_string().into_boxed_str());
    assert_eq!(loopback_hook(&f, id, prompt).await, StatusCode::NO_CONTENT);
    let tool =
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    assert_eq!(loopback_hook(&f, id, tool).await, StatusCode::NO_CONTENT);

    let briefs = f.sessions.briefs();
    let brief = &briefs[&id];
    assert_eq!(brief.title.as_deref(), Some("fix it with ••• and •••"));
    assert_eq!(brief.now.as_ref().map(|s| s.text.as_str()), Some("$ ls"));
    assert_eq!(briefs[&other], brief::Brief::default());
    // The trail is served on its own: the briefs carry none of it.
    assert!(brief.trail.is_empty(), "{:?}", brief.trail);

    let trail = f.sessions.trail(id).expect("a trail for a live session");
    let texts: Vec<&str> = trail.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["fix it with ••• and •••", "$ ls"]);
    assert!(trail.iter().all(|m| m.at > 0), "{trail:?}");
    assert_eq!(f.sessions.trail(other), Some(vec![]));
    assert_eq!(f.sessions.trail(SessionId::random()), None);
}

#[tokio::test]
async fn a_refused_hook_leaves_the_brief_alone() {
    let f = Fixture::new("- wait_input\n").await;
    let id = f.start().await;
    let body = r#"{"hook_event_name":"UserPromptSubmit","prompt":"sneaky"}"#;
    assert_eq!(post(f.url(id), Some("wrong".into()), body).await, 403);
    assert_eq!(f.sessions.briefs()[&id], brief::Brief::default());
}

const GIVEN_SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
- exit: 0
";

/// The text the sessions folder holds, every file under it, joined.
fn folder_text(f: &Fixture) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(f.data.path().join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
    {
        text.push_str(&std::fs::read_to_string(entry.path()).unwrap_or_default());
    }
    text
}

#[tokio::test]
async fn a_start_with_no_key_is_refused_with_the_missing_text_and_starts_once_the_key_is_stored() {
    let f = Fixture::keyless("- wait_input\n").await;

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    let SessionError::Refused(said) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        said,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
    assert_eq!(session_records(&f.store, f.me), 0);
    let terminals = std::fs::read_dir(f.data.path().join("terminals"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(terminals, 0, "a terminal was started");
    assert_eq!(folder_text(&f), "");

    f.secrets.set(GATEWAY, "gw-key-stored-later-1").unwrap();
    let id = f.start().await;
    assert!(f.record(id).is_some());
}

#[tokio::test]
async fn a_start_with_a_url_and_no_store_is_refused() {
    let mut f = Fixture::new("- wait_input\n").await;
    let config = f.sessions.inner.config.clone();
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        Config {
            gateway_url: Some("http://127.0.0.1:9".into()),
            ..config
        },
    );
    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();
    let SessionError::Refused(said) = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        said,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
}

#[tokio::test]
async fn a_session_started_before_a_replace_keeps_the_old_key_and_one_after_gets_the_new() {
    let f = Fixture::new(GIVEN_SCRIPT).await;
    let old = f.start().await;
    f.secrets.set(GATEWAY, "gw-key-the-new-one-2").unwrap();
    let new = f.start().await;

    for (id, want) in [
        (old, f.key.clone()),
        (new, "gw-key-the-new-one-2".to_owned()),
    ] {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let want = format!("ANTHROPIC_AUTH_TOKEN={want}");
        read_until(&snapshot.bytes, &mut output, |seen| seen.contains(&want)).await;
    }
    // The replaced key stays hidden for this process, and so does the new one.
    let hidden = f.secrets.hidden().unwrap();
    assert!(hidden.contains(&f.key), "the replaced key is hidden");
    assert_eq!(
        crate::secrets::hide_known(&format!("a {} b", f.key), &*f.secrets),
        "a *** b"
    );
}

#[tokio::test]
async fn the_given_file_is_0600_holds_the_key_and_is_gone_after_the_session_ends() {
    let f = Fixture::new(GIVEN_SCRIPT).await;
    let id = f.start().await;

    let given = f.given_file(id);
    assert_eq!(
        std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&given).unwrap()).unwrap();
    assert!(json.to_string().contains(&f.key), "{json}");
    assert!(f.sessions.inner.memory_secrets().await.contains(&f.key));
    // Changed behind Kept's back, so only the hold keeps the key hidden.
    f.inner.set(GATEWAY, "gw-key-behind-the-back-9").unwrap();
    assert!(f.secrets.hidden().unwrap().contains(&f.key), "held");
    // The key is in no other file of the session.
    for path in [f.settings_file(id), f.curl_file(id)] {
        assert!(!std::fs::read_to_string(path).unwrap().contains(&f.key));
    }

    f.enter(id).await;
    until("the exit to be seen", || f.files_gone(id)).await;

    assert!(!given.exists());
    // Released: with the store now holding another key, nothing keeps this one.
    assert!(!f.secrets.hidden().unwrap().contains(&f.key), "released");
    assert!(!f.sessions.inner.memory_secrets().await.contains(&f.key));
}

#[tokio::test]
async fn the_given_file_is_gone_after_a_failed_start_and_its_key_is_no_longer_held() {
    let f = Fixture::new("- wait_input\n").await;
    fail_next_writes(&f, 1);

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Store(_)), "{error:?}");
    let left = std::fs::read_dir(f.data.path().join("sessions"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(left, 0, "a file is left");
    f.inner.set(GATEWAY, "gw-key-behind-the-back-9").unwrap();
    assert!(!f.secrets.hidden().unwrap().contains(&f.key), "released");
    assert!(!f.sessions.inner.memory_secrets().await.contains(&f.key));
}

#[tokio::test]
async fn a_rename_hides_the_stored_key_and_a_replaced_one_with_no_live_session() {
    let f = Fixture::new(GIVEN_SCRIPT).await;
    let id = f.start().await;
    f.enter(id).await;
    until("the exit to be seen", || f.files_gone(id)).await;
    // A short key `tokens_hidden` would not catch; the fixture's key is now a replaced one.
    f.secrets.set(GATEWAY, "gwkey").unwrap();
    assert!(lock(&f.sessions.inner.live).is_empty());

    let renamed = f
        .sessions
        .rename(id, &format!("a gwkey b {} c", f.key))
        .await
        .unwrap();

    assert!(renamed);
    let name = f.record(id).unwrap().body.name.unwrap();
    assert!(!name.contains("gwkey") && !name.contains(&f.key), "{name}");
}

#[test]
fn a_url_and_a_key_make_the_gateway() {
    let gateway = gateway(Some("http://gw.test".into()), Ok(Some(KEY.into())))
        .unwrap()
        .unwrap();
    assert_eq!(gateway.base_url, "http://gw.test");
    assert_eq!(gateway.key, KEY);
}

const KEY: &str = "sk-distinct-0123456789";

#[test]
fn a_missing_key_names_the_secret_and_how_to_set_it() {
    let missing = gateway(Some("http://gw.test".into()), Ok(None))
        .unwrap_err()
        .said;
    assert!(missing.contains("foundryd secret set gateway"), "{missing}");
    assert!(!missing.contains("FOUNDRY_GATEWAY_URL"), "{missing}");
}

#[test]
fn a_secrets_error_is_named_in_the_log_but_not_in_what_a_client_is_told() {
    let error = SecretsError::Unreadable {
        path: PathBuf::from("/data/secrets.json"),
    };
    let missing = gateway(Some("http://gw.test".into()), Err(error)).unwrap_err();

    assert!(missing.said.contains("gateway"), "{}", missing.said);
    assert!(missing.said.contains("daemon log"), "{}", missing.said);
    assert!(!missing.said.contains("secrets.json"), "{}", missing.said);
    assert!(!missing.said.contains("/data"), "{}", missing.said);
    assert!(missing.log.contains("gateway"), "{}", missing.log);
    assert!(
        missing.log.contains("/data/secrets.json"),
        "{}",
        missing.log
    );
}

#[test]
fn the_said_text_says_what_is_missing_in_plain_words() {
    let missing = gateway(Some("http://gw.test".into()), Ok(None)).unwrap_err();

    assert_eq!(
        missing.said,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
}

/// A store that notes which thread answered `hidden`.
struct ThreadSpy {
    inner: Arc<Kept<Arc<MemorySecrets>>>,
    hidden_on: Mutex<Vec<std::thread::ThreadId>>,
}

impl Secrets for ThreadSpy {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.inner.set(name, value)
    }
    fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        self.inner.update(name, edit)
    }
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.inner.names()
    }
    fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
        self.inner.entries()
    }
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        lock(&self.hidden_on).push(std::thread::current().id());
        self.inner.hidden()
    }
}

#[tokio::test]
async fn a_rename_reads_the_store_off_the_runtime() {
    // The test runtime has one thread, the one this test runs on: a read on it is a read on
    // the runtime, which the module keeps to the blocking pool.
    let mut f = Fixture::new("- wait_input\n").await;
    let spy = Arc::new(ThreadSpy {
        inner: f.secrets.clone(),
        hidden_on: Mutex::new(Vec::new()),
    });
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        f.sessions.inner.config.clone(),
    )
    .with_secrets(spy.clone());

    f.sessions
        .rename(SessionId::random(), "a name")
        .await
        .unwrap();

    let reads = lock(&spy.hidden_on).clone();
    assert!(!reads.is_empty(), "the store was not asked what to hide");
    assert!(
        !reads.contains(&std::thread::current().id()),
        "the store was read on the runtime's thread"
    );
}

/// A store whose `hidden` waits for a release once it is closed.
struct GatedStore {
    inner: Mutex<Option<Arc<Kept<Arc<MemorySecrets>>>>>,
    closed: std::sync::atomic::AtomicBool,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl GatedStore {
    fn kept(&self) -> Arc<Kept<Arc<MemorySecrets>>> {
        lock(&self.inner).clone().expect("the fixture sets it")
    }
}

impl Secrets for GatedStore {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.kept().get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.kept().set(name, value)
    }
    fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        self.kept().update(name, edit)
    }
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.kept().names()
    }
    fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
        self.kept().entries()
    }
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = lock(&self.release).recv();
        }
        self.kept().hidden()
    }
}

/// A hook is noted from what the daemon holds in memory: every live session's token and what it
/// was given. It never waits on the secret store, which a hook would otherwise read on every
/// call.
#[tokio::test]
async fn a_hook_is_noted_and_applied_while_the_secret_store_is_stalled() {
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let gate = Arc::new(GatedStore {
        inner: Mutex::new(None),
        closed: std::sync::atomic::AtomicBool::new(false),
        release: Mutex::new(release_rx),
    });
    let f = Fixture::build_gated(
        "- hook: {event: SessionStart}\n- wait_input\n",
        "fs",
        true,
        Some(gate.clone()),
    )
    .await;
    let id = f.start().await;
    f.until_state(id, SessionState::Idle).await;

    gate.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    let body = r#"{"hook_event_name":"UserPromptSubmit","prompt":"keep me"}"#;
    let answered = tokio::time::timeout(Duration::from_secs(10), loopback_hook(&f, id, body)).await;
    let noted = f.sessions.briefs()[&id].title.clone();
    // Let any read that did wait go, so nothing is left blocked.
    gate.closed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let _ = release_tx.send(());
    assert_eq!(
        answered.expect("the hook waited on the secret store"),
        StatusCode::NO_CONTENT
    );
    assert_eq!(noted.as_deref(), Some("keep me"));
    f.until_state(id, SessionState::Working).await;
}

mod codex_hooks {
    use foundry_proto::factory::Provider;
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::*;

    const SCRIPT: &str = "
- hook: {event: SessionStart}
- wait_input
- exit: 0
";
    const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0xc0de_c5e5));
    const SLOT: EpochMs = EpochMs(1_766_400_000_000);
    const SESSION_START: &str = include_str!("../fixtures/codex/hooks/recorded/session_start.json");
    pub(super) const PROMPT: &str =
        include_str!("../fixtures/codex/hooks/recorded/user_prompt_submit.json");
    pub(super) const MODEL_REQUEST_ENDED: &str =
        include_str!("../fixtures/codex/hooks/recorded/post_model_request.json");
    pub(super) const STOP: &str = include_str!("../fixtures/codex/hooks/recorded/stop.json");
    const TOOL_CALL: &str = include_str!("../fixtures/codex/hooks/recorded/pre_tool_use.json");
    pub(super) const PERMISSION: &str =
        include_str!("../fixtures/codex/hooks/recorded/permission_request.json");
    pub(super) const INTERRUPT: &str =
        include_str!("../fixtures/codex/hooks/recorded/interrupt.json");
    pub(super) const SESSION_END: &str =
        include_str!("../fixtures/codex/hooks/recorded/session_end.json");

    pub(super) fn payload(fixture: &str) -> Value {
        serde_json::from_str(fixture).unwrap()
    }

    pub(super) fn with(fixture: &str, field: &str, value: Value) -> Value {
        let mut payload = payload(fixture);
        payload[field] = value;
        payload
    }

    async fn on_codex(f: &mut Fixture, id: SessionId) {
        f.until_state(id, SessionState::Idle).await;
        f.server.abort();
        let _ = (&mut f.server).await;
        let next = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        drop(std::mem::replace(&mut f.sessions, next));
        let mut body = f.record(id).unwrap().body;
        body.provider = Provider::Codex;
        let owner = f.me;
        f.store
            .lock()
            .unwrap()
            .write_own(|version| {
                AnyRecord::Session(Record {
                    owner,
                    version,
                    deleted: false,
                    body,
                })
            })
            .unwrap();
        f.sessions.adopt().await;
        assert_eq!(f.record(id).unwrap().body.provider, Provider::Codex);
        assert_eq!(f.state(id), Some(SessionState::Idle));
    }

    async fn codex(f: &mut Fixture) -> SessionId {
        let id = f.start().await;
        on_codex(f, id).await;
        id
    }

    pub(super) async fn answer(f: &Fixture, id: SessionId, payload: &Value) -> (StatusCode, Bytes) {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
        );
        let answered = hooks::hook(
            State(f.sessions.inner.clone()),
            ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
            UrlPath(id.to_string()),
            headers,
            Bytes::from(payload.to_string()),
        )
        .await;
        let status = answered.status();
        let body = axum::body::to_bytes(answered.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, body)
    }

    pub(super) async fn post(f: &Fixture, id: SessionId, payload: &Value) -> SessionState {
        let answered = answer(f, id, payload).await;
        assert_eq!(answered, (StatusCode::NO_CONTENT, Bytes::new()));
        f.state(id).unwrap()
    }

    fn said(f: &Fixture, id: SessionId) -> Option<String> {
        f.sessions.briefs()[&id].said.clone()
    }

    pub(super) fn files_holding(folder: &Path, marker: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                found.extend(files_holding(&path, marker));
            } else if kind.is_file()
                && String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains(marker)
            {
                found.push(path);
            }
        }
        found
    }

    #[tokio::test]
    async fn a_session_end_finishes_nothing_and_the_exit_does() {
        let mut f = Fixture::new(SCRIPT).await;
        let id = codex(&mut f).await;

        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(
            post(&f, id, &payload(SESSION_END)).await,
            SessionState::Idle
        );
        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
        assert_eq!(
            post(&f, id, &payload(PERMISSION)).await,
            SessionState::WaitingForYou
        );
        assert_eq!(
            post(&f, id, &payload(TOOL_CALL)).await,
            SessionState::Working
        );
        assert_eq!(post(&f, id, &payload(INTERRUPT)).await, SessionState::Idle);

        f.enter(id).await;
        f.until_state(id, SessionState::Finished).await;
    }

    #[tokio::test]
    async fn a_claude_session_keeps_its_own_meaning_of_the_names_both_agents_use() {
        let f = Fixture::new(SCRIPT).await;
        let id = f.start().await;
        f.until_state(id, SessionState::Idle).await;

        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
        for fixture in [PERMISSION, INTERRUPT] {
            assert_eq!(
                post(&f, id, &payload(fixture)).await,
                SessionState::Working,
                "{fixture}"
            );
        }
        assert_eq!(
            post(&f, id, &payload(SESSION_END)).await,
            SessionState::Finished
        );
    }

    #[tokio::test]
    async fn a_failed_model_request_is_left_to_the_stall_and_its_error_is_kept_nowhere() {
        const MARKER: &str = "codex-error-marker-2150";
        let logged = Logged::everywhere();
        let mut f = Fixture::new(SCRIPT).await;
        let choice = StartChoice {
            origin: Some(Origin::Scheduled {
                schedule: SCHEDULE,
                slot: SLOT,
            }),
            ..StartChoice::default()
        };
        let id = f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &choice,
            )
            .await
            .unwrap();
        on_codex(&mut f, id).await;
        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
        let mut failed = with(MODEL_REQUEST_ENDED, "status", json!("failed"));
        failed["error"] = json!(MARKER);
        failed["response_id"] = Value::Null;
        failed["token_usage"] = Value::Null;
        let before = f.record(id).unwrap().body;
        assert_eq!(post(&f, id, &failed).await, SessionState::Working);
        assert_eq!(f.record(id).unwrap().body, before);

        tokio::time::sleep(Duration::from_millis(300)).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(10 * 60 + 1)).await;
        until_paused("the session to be stuck", || {
            f.state(id) == Some(SessionState::Stuck)
        })
        .await;
        tokio::time::resume();
        assert_eq!(post(&f, id, &failed).await, SessionState::Stuck);

        let events = f.store.lock().unwrap().slot_events(SCHEDULE, SLOT).unwrap();
        assert!(!events.is_empty());
        let kept = [
            format!("{:?}", f.record(id).unwrap()),
            format!("{:?}", f.sessions.briefs()),
            format!("{:?}", f.sessions.trail(id).unwrap()),
            format!("{events:?}"),
            logged.text(),
        ];
        for text in kept {
            assert!(!text.is_empty() && !text.contains(MARKER), "{text}");
        }
        assert_eq!(files_holding(f.data.path(), MARKER), Vec::<PathBuf>::new());
    }

    #[tokio::test]
    async fn a_stop_says_its_last_message_and_one_without_it_leaves_what_was_said() {
        let mut f = Fixture::new(SCRIPT).await;
        let id = codex(&mut f).await;

        let done = with(STOP, "last_assistant_message", json!("All tests pass."));
        assert_eq!(post(&f, id, &done).await, SessionState::Idle);
        assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));

        let silent = with(STOP, "last_assistant_message", Value::Null);
        assert_eq!(post(&f, id, &silent).await, SessionState::Idle);
        assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));

        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &silent).await;
        assert_eq!(said(&f, id), None);
    }

    #[tokio::test]
    async fn a_stop_without_a_message_that_waits_to_be_recorded_brings_no_old_message_back() {
        let mut f = Fixture::new(SCRIPT).await;
        let id = codex(&mut f).await;
        let done = with(STOP, "last_assistant_message", json!("All tests pass."));
        let silent = with(STOP, "last_assistant_message", Value::Null);
        let cleared = with(SESSION_START, "source", json!("clear"));
        let live = f.sessions.inner.live(id).unwrap();
        let stops = || lock(&live.brief).trail.len();

        for forgets in [cleared, payload(PROMPT)] {
            post(&f, id, &done).await;
            let before = stops();
            let recording = live.body.lock().await;
            let meanwhile = async {
                until("the stop to be noted", || stops() > before).await;
                assert_eq!(said(&f, id).as_deref(), Some("All tests pass."));
                let forgotten = async {
                    until("the message to be forgotten", || said(&f, id).is_none()).await;
                    drop(recording);
                };
                tokio::join!(answer(&f, id, &forgets), forgotten).0
            };
            let (stopped, forgot) = tokio::join!(answer(&f, id, &silent), meanwhile);
            assert_eq!(stopped.0, StatusCode::NO_CONTENT);
            assert_eq!(forgot.0, StatusCode::NO_CONTENT);
            assert_eq!(said(&f, id), None, "{forgets}");
        }
    }

    #[tokio::test]
    async fn a_claude_stop_without_a_last_message_still_clears_it() {
        let f = Fixture::new(SCRIPT).await;
        let id = f.start().await;
        f.until_state(id, SessionState::Idle).await;

        post(
            &f,
            id,
            &with(STOP, "last_assistant_message", json!("Done.")),
        )
        .await;
        assert_eq!(said(&f, id).as_deref(), Some("Done."));
        post(&f, id, &with(STOP, "last_assistant_message", Value::Null)).await;
        assert_eq!(said(&f, id), None);
    }

    #[tokio::test]
    async fn a_null_transcript_leaves_the_one_there_only_while_the_conversation_is_the_same() {
        let mut f = Fixture::new(SCRIPT).await;
        let id = codex(&mut f).await;
        let prompt = payload(PROMPT);
        let transcript = prompt["transcript_path"].as_str().map(str::to_owned);
        assert!(transcript.is_some());

        post(&f, id, &payload(SESSION_START)).await;
        post(&f, id, &prompt).await;
        let held = f.record(id).unwrap().body;
        assert_eq!(held.conversation.as_deref(), prompt["session_id"].as_str());
        assert_eq!(held.transcript, transcript);

        let mut next = with(PROMPT, "transcript_path", Value::Null);
        post(&f, id, &next).await;
        let held = f.record(id).unwrap().body;
        assert_eq!(held.conversation.as_deref(), prompt["session_id"].as_str());
        assert_eq!(held.transcript, transcript);

        next["session_id"] = json!("01a29fb0-next");
        post(&f, id, &next).await;
        let held = f.record(id).unwrap().body;
        assert_eq!(held.conversation.as_deref(), Some("01a29fb0-next"));
        assert_eq!(held.transcript, None);
    }

    #[tokio::test]
    async fn a_claude_prompt_with_no_transcript_still_clears_the_one_there() {
        let f = Fixture::new(SCRIPT).await;
        let id = f.start().await;
        f.until_state(id, SessionState::Idle).await;

        post(&f, id, &payload(PROMPT)).await;
        assert!(f.record(id).unwrap().body.transcript.is_some());
        post(&f, id, &with(PROMPT, "transcript_path", Value::Null)).await;
        assert_eq!(f.record(id).unwrap().body.transcript, None);
    }
}

mod optional_gateway {
    use super::*;

    const LOGGED_OUT: &str = "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)";
    const UNCHECKED: &str =
        "sessions cannot start: Claude Code's login could not be checked; see the daemon log";
    const SAID: &str = "acct-said-by-auth-status-4471";
    const BOTH: &str = "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
";

    fn unreadable() -> SecretsError {
        SecretsError::Unreadable {
            path: PathBuf::from("/data/secrets.json"),
        }
    }

    #[test]
    fn no_url_gives_no_gateway_whether_the_key_is_set_missing_or_unreadable() {
        for url in [None, Some(String::new())] {
            for key in [Ok(Some(KEY.to_owned())), Ok(None), Err(unreadable())] {
                assert!(gateway(url.clone(), key).unwrap().is_none());
            }
        }
    }

    #[test]
    fn a_url_with_no_key_or_an_unreadable_store_is_refused_with_todays_text() {
        let url = || Some("http://gw.test".to_owned());
        assert_eq!(
            gateway(url(), Ok(None)).unwrap_err().said,
            "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
        );
        assert_eq!(
            gateway(url(), Err(unreadable())).unwrap_err().said,
            "sessions cannot start: the secret gateway could not be read; see the daemon log"
        );
    }

    pub(super) fn own_login(f: &mut Fixture, gateway_url: Option<&str>, answer: &str) -> PathBuf {
        let asked = f.data.path().join("auth-asked");
        let claude = f.data.path().join("claude.sh");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\ncase \"$*\" in *\"auth status --json\") echo asked >> '{}'; {answer} ;; esac\nexec '{}' \"$@\"\n",
                asked.display(),
                fake_agent().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config {
            claude: vec![
                claude.to_string_lossy().into_owned(),
                "--script".into(),
                f.data
                    .path()
                    .join("script.yaml")
                    .to_string_lossy()
                    .into_owned(),
            ],
            gateway_url: gateway_url.map(str::to_owned),
            ..f.sessions.inner.config.clone()
        };
        f.sessions = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            config,
        )
        .with_secrets(f.secrets.clone());
        asked
    }

    pub(super) async fn refused(f: &Fixture) -> String {
        let error = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap_err();
        let SessionError::Refused(said) = error else {
            panic!("{error:?}");
        };
        said
    }

    fn files_left(f: &Fixture) -> usize {
        ["sessions", "terminals"]
            .iter()
            .map(|dir| {
                std::fs::read_dir(f.data.path().join(dir))
                    .map(|dir| dir.flatten().count())
                    .unwrap_or(0)
            })
            .sum()
    }

    async fn seen(f: &Fixture, id: SessionId, done: impl Fn(&str) -> bool) -> String {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, done).await
    }

    #[tokio::test]
    async fn a_start_with_no_gateway_gives_a_child_with_neither_variable_and_an_empty_given_file() {
        let mut f = Fixture::new(BOTH).await;
        let asked = own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");

        let id = f.start().await;

        let seen = seen(&f, id, |seen| seen.contains("ANTHROPIC_AUTH_TOKEN")).await;
        assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
        assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
        assert!(!seen.contains(&f.key), "{seen}");
        assert_eq!(std::fs::read_to_string(f.given_file(id)).unwrap(), "{}");
        assert!(asked.exists(), "auth status was not asked");
    }

    #[tokio::test]
    async fn a_start_with_a_gateway_never_runs_auth_status() {
        let mut f = Fixture::new(BOTH).await;
        let asked = own_login(
            &mut f,
            Some("http://127.0.0.1:9/gateway"),
            "printf '{\"loggedIn\": false}'; exit 1",
        );

        let id = f.start().await;

        let seen = seen(&f, id, |seen| seen.contains("ANTHROPIC_AUTH_TOKEN")).await;
        assert!(
            seen.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:9/gateway"),
            "{seen}"
        );
        assert!(!asked.exists(), "auth status was asked");
    }

    #[tokio::test]
    async fn a_logged_out_claude_refuses_the_start_whatever_its_exit_code_and_leaves_nothing() {
        for code in [1, 0] {
            let mut f = Fixture::new("- wait_input\n").await;
            own_login(
                &mut f,
                None,
                &format!("printf '{{\"loggedIn\": false}}'; exit {code}"),
            );

            assert_eq!(refused(&f).await, LOGGED_OUT, "exit {code}");
            assert_eq!(session_records(&f.store, f.me), 0);
            assert_eq!(files_left(&f), 0, "exit {code}");
        }
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_read_refuses_the_start_and_the_log_holds_none_of_it() {
        let logged = Logged::everywhere();
        let answers = [
            (
                format!("{{\"loggedIn\": true, \"email\": \"{SAID}\"}}"),
                2,
                "exit code",
            ),
            (format!("not json {SAID}"), 0, "not JSON"),
            (format!("[true, \"{SAID}\"]"), 0, "not JSON"),
            (format!("{{\"email\": \"{SAID}\"}}"), 0, "no loggedIn"),
            (format!("{{\"loggedIn\": \"{SAID}\"}}"), 0, "no loggedIn"),
        ];
        for (print, code, case) in answers {
            let mut f = Fixture::new("- wait_input\n").await;
            own_login(
                &mut f,
                None,
                &format!("printf '%s' '{print}'; echo '{SAID}' >&2; exit {code}"),
            );
            let before = logged.text().len();

            assert_eq!(refused(&f).await, UNCHECKED, "{print}");
            assert_eq!(session_records(&f.store, f.me), 0);
            assert_eq!(files_left(&f), 0, "{print}");
            let now = logged.text()[before..].to_owned();
            assert!(now.contains(&format!("checked: {case}")), "{case}: {now}");
        }
        assert!(!logged.text().contains(SAID), "{}", logged.text());
        assert!(
            !logged.text().contains("line 1 column"),
            "{}",
            logged.text()
        );
    }

    #[tokio::test]
    async fn a_claude_that_cannot_be_started_refuses_the_start_as_unchecked() {
        let mut f = Fixture::new("- wait_input\n").await;
        f.sessions = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            Config {
                claude: vec!["/nonexistent/claude".into()],
                gateway_url: None,
                ..f.sessions.inner.config.clone()
            },
        )
        .with_secrets(f.secrets.clone());
        let logged = Logged::everywhere();
        let before = logged.text().len();

        assert_eq!(refused(&f).await, UNCHECKED);
        assert_eq!(files_left(&f), 0);
        let now = logged.text()[before..].to_owned();
        assert!(now.contains("checked: spawn failed"), "{now}");
    }

    #[tokio::test]
    async fn an_auth_status_that_does_not_exit_within_10_seconds_refuses_the_start() {
        let mut f = Fixture::new("- wait_input\n").await;
        let pid = f.data.path().join("auth-pid");
        own_login(
            &mut f,
            None,
            &format!(
                "echo $$ > '{}'; echo '{SAID}'; echo '{SAID}' >&2; exec sleep 74333",
                pid.display()
            ),
        );
        let logged = Logged::everywhere();
        let before = logged.text().len();
        let began = Instant::now();

        assert_eq!(refused(&f).await, UNCHECKED);

        assert!(
            began.elapsed() >= Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(files_left(&f), 0);
        let now = logged.text()[before..].to_owned();
        assert!(now.contains("checked: timed out"), "{now}");
        assert!(!now.contains(SAID), "{now}");
        let pid = std::fs::read_to_string(&pid).unwrap().trim().to_owned();
        until("the timed-out auth status to be killed", || {
            let state = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&state.stdout);
            state.trim().is_empty() || state.trim().starts_with('Z')
        })
        .await;
    }

    mod inherited_credentials {
        use super::*;

        const AUTH: &str = "sk-ant-oat-inherited-auth-5521";
        const API: &str = "sk-ant-api-inherited-key-8830";

        fn given(f: &Fixture, id: SessionId) -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(f.given_file(id)).unwrap()).unwrap()
        }

        fn held(f: &Fixture, id: SessionId) -> Vec<String> {
            lock(&f.sessions.inner.live)[&id].given.clone()
        }

        #[tokio::test]
        async fn sessions_given_no_test_values_read_the_daemons_own_environment() {
            let f = Fixture::new("- wait_input\n").await;

            assert_eq!(
                f.sessions.inner.inherited("PATH"),
                std::env::var_os("PATH").map(|path| path.to_string_lossy().into_owned())
            );
            assert!(f.sessions.inner.inherited("PATH").is_some());
            assert_eq!(f.sessions.inner.inherited("ANTHROPIC_API_KEY"), None);
            assert_eq!(f.sessions.inner.inherited("ANTHROPIC_AUTH_TOKEN"), None);
        }

        #[tokio::test]
        async fn a_start_with_no_gateway_holds_both_inherited_credentials_under_their_own_names() {
            let mut f = Fixture::new(BOTH).await;
            own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
            f.sessions
                .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

            let id = f.start().await;

            assert_eq!(
                given(&f, id),
                serde_json::json!({
                    "ANTHROPIC_AUTH_TOKEN": AUTH,
                    "ANTHROPIC_API_KEY": API,
                    "auth_token_inherited": true,
                })
            );
            let held = held(&f, id);
            assert!(held.contains(&AUTH.to_owned()), "{held:?}");
            assert!(held.contains(&API.to_owned()), "{held:?}");
            let hidden = f.secrets.hidden().unwrap();
            assert!(hidden.contains(&AUTH.to_owned()), "auth token not held");
            assert!(hidden.contains(&API.to_owned()), "api key not held");
        }

        #[tokio::test]
        async fn a_start_with_no_gateway_and_only_the_api_key_set_holds_the_api_key_alone() {
            let mut f = Fixture::new(BOTH).await;
            own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
            f.sessions
                .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", ""), ("ANTHROPIC_API_KEY", API)]);

            let id = f.start().await;

            assert_eq!(
                given(&f, id),
                serde_json::json!({ "ANTHROPIC_API_KEY": API })
            );
            assert_eq!(held(&f, id), [API.to_owned()]);
            assert!(f.secrets.hidden().unwrap().contains(&API.to_owned()));
        }

        #[tokio::test]
        async fn a_start_with_no_gateway_and_neither_credential_set_or_both_blank_gives_as_today() {
            let empty = [("ANTHROPIC_AUTH_TOKEN", ""), ("ANTHROPIC_API_KEY", "")];
            let white = [
                ("ANTHROPIC_AUTH_TOKEN", " "),
                ("ANTHROPIC_API_KEY", "\t\n "),
            ];
            for inherited in [&[][..], &empty[..], &white[..]] {
                let mut f = Fixture::new(BOTH).await;
                own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
                f.sessions.set_inherited(inherited);

                let id = f.start().await;

                assert_eq!(
                    std::fs::read_to_string(f.given_file(id)).unwrap(),
                    "{}",
                    "{inherited:?}"
                );
                assert!(held(&f, id).is_empty(), "{inherited:?}");
            }
        }

        #[tokio::test]
        async fn a_gateway_start_holds_an_inherited_api_key_and_keeps_the_gateway_key_as_the_auth_token()
         {
            let f = Fixture::new(BOTH).await;
            f.sessions
                .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

            let id = f.start().await;

            assert_eq!(
                given(&f, id),
                serde_json::json!({ "ANTHROPIC_AUTH_TOKEN": f.key, "ANTHROPIC_API_KEY": API })
            );
            let held = held(&f, id);
            assert!(held.contains(&f.key), "{held:?}");
            assert!(held.contains(&API.to_owned()), "{held:?}");
            assert!(!held.contains(&AUTH.to_owned()), "{held:?}");
            assert!(f.secrets.hidden().unwrap().contains(&API.to_owned()));
        }
    }
}

mod claude_logged_out {
    use super::optional_gateway::{own_login, refused};
    use super::*;
    use crate::claude_auth::LoggedOut;

    #[tokio::test]
    async fn a_start_whose_check_passes_clears_a_logged_out_answer() {
        let mut f = Fixture::new("- hook: {event: SessionStart}\n- wait_input\n").await;
        let answer = f.data.path().join("auth-answer");
        std::fs::write(&answer, r#"{"loggedIn": false}"#).unwrap();
        own_login(&mut f, None, &format!("cat '{}'; exit 0", answer.display()));
        let login = f.sessions.login();
        assert!(login.check().await.is_err());
        assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));

        std::fs::write(&answer, r#"{"loggedIn": true}"#).unwrap();
        f.start().await;

        assert_eq!(f.sessions.login().logged_out(), None);
    }

    #[tokio::test]
    async fn a_start_refused_by_its_check_keeps_what_it_answered() {
        let mut f = Fixture::new("- wait_input\n").await;
        own_login(&mut f, None, "printf 'not json'; exit 0");

        refused(&f).await;

        assert_eq!(f.sessions.login().logged_out(), Some(LoggedOut::Unchecked));
    }

    #[tokio::test]
    async fn a_start_with_a_gateway_keeps_nothing() {
        let mut f = Fixture::new("- hook: {event: SessionStart}\n- wait_input\n").await;
        own_login(
            &mut f,
            Some("http://127.0.0.1:9/gateway"),
            "printf '{\"loggedIn\": false}'; exit 1",
        );

        f.start().await;

        assert_eq!(f.sessions.login().logged_out(), None);
    }
}

mod long_prompts {
    use super::*;

    const SCRIPT: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

    fn long_skill_prompt() -> String {
        let lines: Vec<String> = (0..40)
            .map(|n| format!("{n:02} then fix the login é {}", "x".repeat(30)))
            .collect();
        format!("/weekly-deps bump everything\n{}", lines.join("\n"))
    }

    fn sessions_dir(f: &Fixture) -> PathBuf {
        f.data.path().join("sessions")
    }

    fn body_file(f: &Fixture, id: SessionId) -> PathBuf {
        prompt_file(&std::fs::canonicalize(sessions_dir(f)).unwrap(), id)
    }

    fn rule_for(path: &Path) -> String {
        let path = path.to_str().unwrap();
        assert!(!path.contains(['?', ']', '\\']), "{path}");
        format!("Read(/{})", path.replace('[', r"\[").replace('*', r"\*"))
    }

    fn allowed(f: &Fixture, id: SessionId) -> Vec<String> {
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
        settings["permissions"]["allow"]
            .as_array()
            .map(|rules| {
                rules
                    .iter()
                    .map(|rule| rule.as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn files_left(f: &Fixture) -> usize {
        std::fs::read_dir(sessions_dir(f))
            .map(|dir| dir.flatten().count())
            .unwrap_or(0)
    }

    async fn typed_line(f: &Fixture, id: SessionId) -> String {
        let shown = Shown::until(f, id, |s| s.prompts().len() == 1).await;
        shown.prompts().remove(0)
    }

    #[tokio::test]
    async fn a_long_skill_prompt_is_typed_as_one_line_naming_a_private_file_that_holds_it() {
        let f = Fixture::with_prefix(SCRIPT, "fl[*").await;
        let real = f.data.path().join("real-sessions");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, sessions_dir(&f)).unwrap();
        let real = std::fs::canonicalize(&real).unwrap();
        let prompt = long_skill_prompt();

        let id = start_on(&f, &prompt).await;

        let body = body_file(&f, id);
        assert!(body.starts_with(&real), "{}", body.display());
        assert_eq!(std::fs::read_to_string(&body).unwrap(), prompt);
        assert_eq!(
            std::fs::metadata(&body).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let line = typed_line(&f, id).await;
        assert_eq!(
            line,
            format!(
                "/weekly-deps bump everything{}{}",
                claude::READ_FIRST,
                body.display()
            )
        );
        let rule = rule_for(&body);
        assert!(rule.contains(r"\[\*"), "{rule}");
        let allowed = allowed(&f, id);
        assert_eq!(
            allowed.iter().filter(|r| **r == rule).count(),
            1,
            "{allowed:?}"
        );
        assert!(
            !allowed.iter().any(|r| *r != rule && r.contains(PROMPT)),
            "{allowed:?}"
        );
    }

    #[tokio::test]
    async fn with_no_sessions_dir_the_start_still_writes_the_body_file_and_the_rule() {
        let f = Fixture::new(SCRIPT).await;
        assert!(!sessions_dir(&f).exists());

        let id = start_on(&f, &long_skill_prompt()).await;

        let body = body_file(&f, id);
        assert_eq!(std::fs::read_to_string(&body).unwrap(), long_skill_prompt());
        assert!(allowed(&f, id).contains(&rule_for(&body)));
        assert!(
            typed_line(&f, id)
                .await
                .ends_with(&body.display().to_string())
        );
    }

    #[tokio::test]
    async fn a_short_prompt_writes_no_body_file_and_no_rule_for_one() {
        let f = Fixture::new(SCRIPT).await;

        let id = start_on(&f, "/weekly-deps bump everything").await;

        assert_eq!(typed_line(&f, id).await, "/weekly-deps bump everything");
        assert!(!body_file(&f, id).exists());
        assert!(
            !allowed(&f, id).iter().any(|r| r.contains(PROMPT)),
            "{:?}",
            allowed(&f, id)
        );
    }

    #[tokio::test]
    async fn a_command_too_long_to_fit_fails_the_start_and_writes_no_file() {
        let f = Fixture::new(SCRIPT).await;
        let prompt = format!("/{}\nmore", "n".repeat(480));

        let error = f
            .sessions
            .start_with(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                Some(&prompt),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::PromptLine), "{error:?}");
        assert_eq!(files_left(&f), 0, "a file is left");
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn the_body_file_is_gone_after_the_child_exits() {
        let f = Fixture::new(SCRIPT).await;
        let id = start_on(&f, &long_skill_prompt()).await;
        let body = body_file(&f, id);
        typed_line(&f, id).await;
        assert!(body.exists());

        f.enter(id).await;
        until("the exit to be seen", || f.files_gone(id)).await;

        assert!(!body.exists());
    }

    #[tokio::test]
    async fn the_body_file_is_gone_after_a_failed_start() {
        let f = Fixture::new(SCRIPT).await;
        fail_next_writes(&f, 1);

        let error = f
            .sessions
            .start_with(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                Some(&long_skill_prompt()),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::Store(_)), "{error:?}");
        assert_eq!(files_left(&f), 0, "a file is left");
    }
}

mod field_lessons {
    use std::sync::atomic::Ordering::SeqCst;

    use foundry_proto::ids::{LessonId, ProjectId};
    use foundry_proto::record::Workspace;
    use foundry_proto::settings::{Lesson, SettingKey, Stamp, StampKey};

    use super::*;
    use crate::lessons::Queue;
    use crate::lessons::fixture::Recorder;
    const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";
    const STOP: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#;
    const STOP_AWAITING: &str =
        r#"{"hook_event_name":"Stop","background_tasks":[{"type":"subagent","status":"running"}]}"#;

    struct Flaky {
        kept: Arc<Kept<Arc<MemorySecrets>>>,
        unreadable: std::sync::atomic::AtomicBool,
    }

    impl Flaky {
        fn fail_reads(&self, fail: bool) {
            self.unreadable.store(fail, SeqCst);
        }
    }

    impl Secrets for Flaky {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.kept.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.kept.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.kept.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.kept.names()
        }
        fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
            self.kept.entries()
        }
        fn hidden(&self) -> Result<Vec<String>, SecretsError> {
            if self.unreadable.load(SeqCst) {
                return Err(SecretsError::CannotList);
            }
            self.kept.hidden()
        }
        fn hold(&self, holder: &str, values: Vec<String>) {
            self.kept.hold(holder, values);
        }
        fn release(&self, holder: &str) {
            self.kept.release(holder);
        }
    }

    async fn flaky(script: &str) -> (Fixture, Arc<Flaky>) {
        let made = Arc::new(Mutex::new(None));
        let f = Fixture::build_seen(script, "fs", true, {
            let made = made.clone();
            move |kept| {
                let flaky = Arc::new(Flaky {
                    kept,
                    unreadable: std::sync::atomic::AtomicBool::new(false),
                });
                *lock(&made) = Some(flaky.clone());
                flaky
            }
        })
        .await;
        let flaky = lock(&made).take().unwrap();
        (f, flaky)
    }

    pub(super) fn lessons_to(sessions: &Sessions) -> Arc<Recorder> {
        let queue = Queue::new();
        assert!(sessions.inner.lessons.set(queue.sender()).is_ok());
        let recorder = Arc::new(Recorder::default());
        tokio::spawn(queue.run(recorder.clone()));
        recorder
    }

    fn folder_of(f: &Fixture, id: SessionId) -> PathBuf {
        crate::skills::folder(f.data.path(), id)
    }

    fn lessons_file(f: &Fixture, id: SessionId) -> PathBuf {
        crate::lessons::lessons_file(&folder_of(f, id), "triage")
    }

    pub(super) fn append(f: &Fixture, id: SessionId, text: &str) {
        let path = lessons_file(f, id);
        let now = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{now}{text}")).unwrap();
    }

    pub(super) fn with_triage(f: &Fixture) {
        let skill = f.home.path().join(".claude/skills/triage");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
        let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
    }

    fn hold_lesson(f: &Fixture, text: &str) {
        let mut store = lock(&f.store);
        let mut settings = store.settings().unwrap();
        let lesson = Lesson {
            id: LessonId([9; 16]),
            skill: "triage".to_owned(),
            text: text.to_owned(),
            session: SessionId::random(),
            project: None,
            at: 1,
            exported: true,
        };
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Lesson(lesson.id)),
            Stamp {
                seq: 2,
                by: MachineId(uuid::Uuid::from_u128(1)),
            },
        );
        settings.lessons.insert(lesson.id, lesson);
        settings.seq += 1;
        assert!(store.apply_settings(settings).unwrap());
    }

    fn settings_of(f: &Fixture, id: SessionId) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
    }

    fn edit_rule(folder: &Path) -> String {
        format!("Edit(/{}/lessons/*.md)", folder.display())
    }

    async fn stop(f: &Fixture, id: SessionId, body: &'static str) {
        assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
    }

    async fn close(f: &Fixture, id: SessionId) {
        let terminal = f.record(id).unwrap().body.terminal;
        f.terminals.close(terminal).await.unwrap();
    }

    fn quick_ends(f: &Fixture, wait: Duration) {
        assert!(f.sessions.inner.harvest_wait.set(wait).is_ok());
    }

    fn slow_next(f: &Fixture, harvests: usize, delay: Duration) {
        let probe = &f.sessions.inner.probe;
        *lock(&probe.delay) = delay;
        probe.slow.store(harvests, SeqCst);
    }

    pub(super) fn runs(f: &Fixture) -> usize {
        f.sessions.inner.probe.runs.load(SeqCst)
    }

    #[tokio::test]
    async fn a_session_with_a_hub_gets_the_lessons_prompt_naming_its_folder_and_one_edit_rule() {
        let f = Fixture::new(ARGS).await;
        with_triage(&f);

        let id = f.start().await;

        let folder = std::fs::canonicalize(folder_of(&f, id)).unwrap();
        let args = Shown::until(&f, id, |shown| shown.text.contains("args-done"))
            .await
            .args();
        let prompts: Vec<&String> = args
            .windows(2)
            .filter(|pair| pair[0] == "--append-system-prompt")
            .map(|pair| &pair[1])
            .collect();
        assert_eq!(prompts, [&crate::lessons::lessons_prompt(&folder)]);
        assert!(
            prompts[0].contains(&format!("`{}/lessons/<name>.md`", folder.display())),
            "{prompts:?}"
        );
        let settings = settings_of(&f, id);
        let allow: Vec<&str> = settings["permissions"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| rule.as_str().unwrap())
            .collect();
        assert_eq!(
            allow
                .iter()
                .filter(|rule| rule.starts_with("Edit("))
                .collect::<Vec<_>>(),
            [&edit_rule(&folder).as_str()]
        );
        let dirs = settings["permissions"]["additionalDirectories"]
            .as_array()
            .unwrap();
        assert!(dirs.contains(&serde_json::json!(folder.join("lessons").to_string_lossy())));
        assert!(
            !dirs
                .iter()
                .any(|dir| dir.as_str().unwrap().ends_with("/foundry")),
            "{dirs:?}"
        );
    }

    #[tokio::test]
    async fn the_edit_rule_sits_beside_the_read_rule_of_a_long_first_prompt() {
        let f = Fixture::new("- wait_input\n").await;
        with_triage(&f);

        let id = f
            .sessions
            .start_with(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                Some("/triage\nand more lines"),
            )
            .await
            .unwrap();

        let folder = std::fs::canonicalize(folder_of(&f, id)).unwrap();
        let allow = settings_of(&f, id)["permissions"]["allow"].clone();
        let rules: Vec<&str> = allow
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| rule.as_str().unwrap())
            .collect();
        assert!(rules[0].starts_with("Read(//"), "{rules:?}");
        let edit = rules.iter().position(|rule| *rule == edit_rule(&folder));
        assert!(edit.is_some_and(|at| at > 0), "{rules:?}");
    }

    #[tokio::test]
    async fn with_no_hub_there_is_no_prompt_and_no_rule() {
        let f = Fixture::new(ARGS).await;
        f.sessions
            .inner
            .git_home
            .set(f.home.path().to_path_buf())
            .unwrap();

        let id = f.start().await;

        let args = Shown::until(&f, id, |shown| shown.text.contains("args-done"))
            .await
            .args();
        assert!(
            !args.iter().any(|arg| arg == "--append-system-prompt"),
            "{args:?}"
        );
        assert!(settings_of(&f, id)["permissions"]["allow"].is_null());
    }

    #[tokio::test]
    async fn the_delivered_lessons_file_holds_the_held_lessons_and_has_a_delivered_copy() {
        let f = Fixture::new("- wait_input\n").await;
        with_triage(&f);
        hold_lesson(&f, "- held");

        let id = f.start().await;

        let want = "# triage field lessons\n\n- held\n";
        assert_eq!(std::fs::read_to_string(lessons_file(&f, id)).unwrap(), want);
        assert_eq!(
            std::fs::read_to_string(crate::lessons::delivered_copy(&folder_of(&f, id), "triage"))
                .unwrap(),
            want
        );
    }

    #[tokio::test]
    async fn a_hub_skills_lessons_file_starts_the_sessions_file_and_the_source_stays() {
        let f = Fixture::new("- wait_input\n").await;
        with_triage(&f);
        let source = f
            .home
            .path()
            .join(".claude/skills/triage/references/field-lessons.md");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "# triage field lessons\n- uploaded\n").unwrap();
        hold_lesson(&f, "- held");

        let id = f.start().await;

        let folder = folder_of(&f, id);
        assert_eq!(
            lessons_file(&f, id),
            folder.join("lessons").join("triage.md")
        );
        assert_eq!(
            std::fs::read_to_string(lessons_file(&f, id)).unwrap(),
            "# triage field lessons\n- uploaded\n\n- held\n"
        );
        assert_eq!(
            std::fs::read_to_string(&source).unwrap(),
            "# triage field lessons\n- uploaded\n"
        );
    }

    #[tokio::test]
    async fn a_stop_hook_on_a_manual_session_harvests_what_it_appended() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        {
            let mut store = lock(&f.store);
            let record = AnyRecord::Workspace(Record {
                owner: f.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Workspace {
                    id: workspace,
                    project,
                    name: "w".into(),
                    branch: "b".into(),
                    base: "main".into(),
                    setup: None,
                },
            });
            store.apply(&record, f.me).unwrap();
        }
        let id = f
            .sessions
            .start(workspace, f.worktree.path(), MODEL)
            .await
            .unwrap();
        append(&f, id, "- 2026-12-04: read the labels first\n");

        stop(&f, id, STOP).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        let sent = recorder.sent();
        assert_eq!(sent.len(), 1);
        let text = "- 2026-12-04: read the labels first";
        assert_eq!(sent[0].id, crate::lessons::id(id, "triage", text));
        assert_eq!(sent[0].skill, "triage");
        assert_eq!(sent[0].text, text);
        assert_eq!(sent[0].session, id);
        assert_eq!(sent[0].project, Some(project));
        assert!(!sent[0].exported);
    }

    #[tokio::test]
    async fn a_stop_awaiting_background_work_harvests_though_the_state_stays() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        append(&f, id, "- one\n");

        stop(&f, id, STOP_AWAITING).await;

        until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
        assert_eq!(recorder.texts(), ["- one"]);
    }

    #[tokio::test]
    async fn a_lesson_holding_a_known_secret_is_sent_hidden() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        append(&f, id, &format!("- the key was {}\n", f.key));

        stop(&f, id, STOP).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        assert_eq!(recorder.texts(), ["- the key was ***"]);
    }

    #[tokio::test]
    async fn a_turn_end_harvest_hides_the_sessions_hook_token() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        let token = f.token(id);
        assert!(!token.is_empty());
        append(
            &f,
            id,
            &format!("- the hook token was {token} and the key {}\n", f.key),
        );

        stop(&f, id, STOP).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        assert_eq!(
            recorder.texts(),
            ["- the hook token was *** and the key ***"]
        );
    }

    #[tokio::test]
    async fn a_turn_end_during_a_running_harvest_runs_exactly_one_more() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        slow_next(&f, 1, Duration::from_millis(800));
        append(&f, id, "- one\n");

        stop(&f, id, STOP).await;
        until("the first harvest to start", || runs(&f) == 1).await;
        stop(&f, id, STOP).await;
        stop(&f, id, STOP).await;
        append(&f, id, "- two\n");

        until("one more harvest to run", || runs(&f) == 2).await;
        until("the lessons to be sent", || {
            recorder.texts().contains(&"- two".to_owned())
        })
        .await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(runs(&f), 2);
        let sent: std::collections::BTreeSet<String> = recorder.texts().into_iter().collect();
        assert_eq!(
            sent,
            ["- one".to_owned(), "- two".to_owned()]
                .into_iter()
                .collect()
        );
    }

    #[tokio::test]
    async fn an_exit_waits_for_a_running_harvest_harvests_again_then_removes_the_folder() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        slow_next(&f, 1, Duration::from_secs(3));
        append(&f, id, "- one\n");
        stop(&f, id, STOP).await;
        until("the turn-end harvest to start", || runs(&f) == 1).await;
        append(&f, id, "- two\n");

        close(&f, id).await;
        until("the exit to be applied", || {
            f.sessions.inner.live(id).is_none()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(
            folder_of(&f, id).exists(),
            "the folder went before the running harvest ended"
        );
        assert_eq!(
            runs(&f),
            1,
            "the final harvest ran before the running one ended"
        );

        until("the folder to go", || {
            !folder_of(&f, id).exists() && f.files_gone(id)
        })
        .await;
        assert_eq!(runs(&f), 2);
        let texts = recorder.texts();
        assert!(texts.contains(&"- two".to_owned()), "{texts:?}");
    }

    #[tokio::test]
    async fn a_running_harvest_that_outlasts_its_wait_is_abandoned_and_the_final_harvest_runs() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        quick_ends(&f, Duration::from_millis(200));
        let id = f.start().await;
        slow_next(&f, 1, Duration::from_secs(3));
        stop(&f, id, STOP).await;
        until("the turn-end harvest to start", || runs(&f) == 1).await;
        append(&f, id, "- at the end\n");
        let began = Instant::now();

        close(&f, id).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        until("the folder to go", || !folder_of(&f, id).exists()).await;
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(recorder.texts(), ["- at the end"]);
    }

    #[tokio::test]
    async fn the_wait_and_the_final_harvest_each_get_10_seconds() {
        let f = Fixture::new("- wait_input\n").await;

        assert_eq!(f.sessions.inner.harvest_wait(), Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_lesson_whose_id_the_local_copy_has_stamped_is_not_sent_again() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        append(&f, id, "- one\n");
        stop(&f, id, STOP).await;
        until("the first lesson to be sent", || {
            recorder.texts() == ["- one"]
        })
        .await;
        {
            let mut store = lock(&f.store);
            let mut settings = store.settings().unwrap();
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Lesson(crate::lessons::id(
                    id, "triage", "- one",
                ))),
                Stamp {
                    seq: 9,
                    by: MachineId(uuid::Uuid::from_u128(1)),
                },
            );
            settings.seq += 1;
            assert!(store.apply_settings(settings).unwrap());
        }
        append(&f, id, "- two\n");

        stop(&f, id, STOP).await;

        until("the second lesson to be sent", || {
            recorder.texts().len() == 2
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(recorder.texts(), ["- one", "- two"]);
    }

    #[tokio::test]
    async fn a_turn_end_after_the_end_began_starts_no_harvest_and_none_runs_again() {
        let f = Fixture::new("- wait_input\n").await;
        let _recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        let live = f.sessions.inner.live(id).unwrap();
        let job = || {
            f.sessions
                .inner
                .harvest(id, WorkspaceId::random(), f.sessions.inner.hider())
                .unwrap()
        };
        slow_next(&f, 1, Duration::from_millis(400));
        live.harvesting.turn_ended(job());
        until("the harvest to start", || runs(&f) == 1).await;
        live.harvesting.turn_ended(job());

        live.harvesting.ended(Duration::from_secs(5), id).await;
        live.harvesting.turn_ended(job());

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(runs(&f), 1);
    }

    #[tokio::test]
    async fn a_final_harvest_that_outlasts_its_wait_is_abandoned_and_the_folder_still_goes() {
        let f = Fixture::new("- wait_input\n").await;
        let _recorder = lessons_to(&f.sessions);
        with_triage(&f);
        quick_ends(&f, Duration::from_millis(200));
        let id = f.start().await;
        slow_next(&f, 1, Duration::from_secs(2));
        let began = Instant::now();

        close(&f, id).await;

        until("the folder to go", || {
            !folder_of(&f, id).exists() && f.files_gone(id)
        })
        .await;
        assert!(
            began.elapsed() < Duration::from_millis(1500),
            "{:?}",
            began.elapsed()
        );
    }

    #[tokio::test]
    async fn a_failed_end_harvest_still_removes_the_folder_and_adds_nothing() {
        let (f, store) = flaky("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        append(&f, id, "- one\n");
        store.fail_reads(true);

        close(&f, id).await;

        until("the folder to go", || {
            !folder_of(&f, id).exists() && f.files_gone(id)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(recorder.texts().is_empty(), "{:?}", recorder.texts());
    }

    #[tokio::test]
    async fn an_unreadable_store_at_a_turn_end_adds_nothing_and_the_next_turn_end_tries_again() {
        let (f, store) = flaky("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        append(&f, id, "- one\n");
        store.fail_reads(true);

        stop(&f, id, STOP).await;
        until("the harvest to run", || runs(&f) == 1).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(recorder.texts().is_empty(), "{:?}", recorder.texts());
        store.fail_reads(false);
        stop(&f, id, STOP).await;

        until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
    }

    #[tokio::test]
    async fn the_sessions_token_is_hidden_in_the_end_harvest_after_the_live_entry_is_gone() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        let token = f.token(id);
        append(&f, id, &format!("- the hook token is {token}\n"));

        close(&f, id).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        assert!(f.sessions.inner.live(id).is_none());
        assert_eq!(recorder.texts(), ["- the hook token is ***"]);
    }

    #[tokio::test]
    async fn a_turn_end_after_the_exit_starts_nothing() {
        let f = Fixture::new("- wait_input\n").await;
        let _recorder = lessons_to(&f.sessions);
        with_triage(&f);
        let id = f.start().await;
        let token = f.token(id);
        close(&f, id).await;
        until("the folder to go", || !folder_of(&f, id).exists()).await;
        let before = runs(&f);

        let status = post(f.url(id), Some(token), STOP).await;

        assert_eq!(status, 403);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(runs(&f), before);
    }

    #[tokio::test]
    async fn a_restart_harvests_an_ended_sessions_leftover_lessons_then_removes_its_plugin() {
        let f = Fixture::new("- wait_input\n").await;
        let recorder = lessons_to(&f.sessions);
        let id = SessionId::random();
        {
            let mut store = lock(&f.store);
            let record = Record {
                owner: f.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id,
                    workspace: WorkspaceId::random(),
                    terminal: TerminalId::random(),
                    model: MODEL.into(),
                    ran_model: None,
                    state: SessionState::Finished,
                    name: None,
                    since: None,
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
                },
            };
            store.apply(&AnyRecord::Session(record), f.me).unwrap();
        }
        let folder = folder_of(&f, id);
        let plugin = folder
            .join(crate::skills::deliver::PLUGIN)
            .join("skills/triage");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("SKILL.md"), "# Triage").unwrap();
        std::fs::create_dir_all(lessons_file(&f, id).parent().unwrap()).unwrap();
        std::fs::write(
            lessons_file(&f, id),
            "# triage field lessons\n\n- held\n- left\n",
        )
        .unwrap();
        let delivered = crate::lessons::delivered_copy(&folder, "triage");
        std::fs::create_dir_all(delivered.parent().unwrap()).unwrap();
        std::fs::write(&delivered, "# triage field lessons\n\n- held\n").unwrap();

        f.sessions.adopt().await;

        until("the folder to go", || !folder.exists()).await;
        let texts = recorder.texts();
        assert!(texts.contains(&"- left".to_owned()), "{texts:?}");
        assert!(!texts.contains(&"- held".to_owned()), "{texts:?}");
    }
}

#[tokio::test]
async fn a_session_is_at_rest_from_a_stop_that_lists_nothing_until_its_next_turn_restarts_included()
{
    let f = Fixture::new(
        "- wait_input\n\
         - hook: {event: SessionStart}\n\
         - wait_input\n\
         - hook: {event: Stop, background_tasks: []}\n\
         - wait_input\n\
         - hook: {event: UserPromptSubmit}\n\
         - wait_input\n\
         - hook: {event: StopFailure, error: rate_limit}\n\
         - wait_input\n\
         - hook: {event: Stop, background_tasks: []}\n\
         - wait_input\n\
         - hook: {event: SessionEnd}\n\
         - exit: 0\n",
    )
    .await;
    let id = f.start().await;
    f.enter(id).await;
    f.until_state(id, SessionState::Idle).await;
    assert!(!f.sessions.at_rest(id), "nothing is known before a turn");

    f.enter(id).await;
    until("the stop to be marked", || f.sessions.at_rest(id)).await;
    let restarted = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: Vec::new(),
            claude_json: f.claude_json(),
            hook_port: f.port,
            gateway_url: None,
            sandbox: None,
        },
    );
    assert!(restarted.at_rest(id));

    f.enter(id).await;
    f.until_state(id, SessionState::Working).await;
    assert!(!f.sessions.at_rest(id));

    f.enter(id).await;
    f.until_state(id, SessionState::Idle).await;
    assert!(
        !f.sessions.at_rest(id),
        "a failed turn says nothing of what still runs"
    );

    f.enter(id).await;
    until("the stop to be marked", || f.sessions.at_rest(id)).await;
    f.enter(id).await;
    until("the exit to be seen", || f.files_gone(id)).await;
    assert!(!f.sessions.at_rest(id));
}

mod stored_gateway {
    use super::*;
    use crate::secrets::Edit;

    struct Unread;

    impl Secrets for Unread {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            assert_eq!(
                name,
                crate::secrets::GATEWAY_URL,
                "a key is read with no gateway URL"
            );
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
    }

    #[test]
    fn a_gateway_gives_a_child_its_url_and_key() {
        let gateway = Gateway {
            base_url: "http://gw.test".into(),
            key: KEY.into(),
        };
        assert_eq!(
            gateway.env(),
            [
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://gw.test".to_string()
                ),
                ("ANTHROPIC_AUTH_TOKEN".to_string(), KEY.to_string()),
            ]
        );
    }

    #[test]
    fn no_url_in_either_place_gives_no_gateway_and_reads_no_key() {
        for url in [None, Some(String::new())] {
            assert!(stored_gateway(url, Some(&Unread)).unwrap().is_none());
        }
    }

    #[test]
    fn a_url_takes_the_key_the_store_holds_now() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, KEY).unwrap();
        let gateway = stored_gateway(Some("http://gw.test".into()), Some(&secrets))
            .unwrap()
            .unwrap();
        assert_eq!(
            (gateway.base_url.as_str(), gateway.key.as_str()),
            ("http://gw.test", KEY)
        );
    }

    struct Broken;

    impl Secrets for Broken {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
    }

    #[test]
    fn a_url_with_an_unreadable_store_is_refused_without_its_path() {
        let missing = stored_gateway(Some("http://gw.test".into()), Some(&Broken)).unwrap_err();
        assert_eq!(
            missing.said,
            "sessions cannot start: the secret gateway could not be read; see the daemon log"
        );
        assert!(
            missing.log.contains("/data/secrets.json"),
            "{}",
            missing.log
        );
    }

    #[test]
    fn a_url_with_an_empty_key_or_no_store_is_refused_as_not_set() {
        let empty = MemorySecrets::default();
        empty.set(GATEWAY, "").unwrap();
        for secrets in [Some(&empty as &dyn Secrets), None] {
            assert_eq!(
                stored_gateway(Some("http://gw.test".into()), secrets)
                    .unwrap_err()
                    .said,
                "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
            );
        }
    }

    #[test]
    fn a_taken_up_session_with_no_given_file_writes_one_only_from_a_set_key() {
        let set = MemorySecrets::default();
        set.set(GATEWAY, KEY).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("set.given");
        assert_eq!(
            given_or_write(&SessionId::random(), &path, Some(&set)),
            [KEY]
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(claude::read_given(&path).unwrap(), [KEY]);

        let empty = MemorySecrets::default();
        empty.set(GATEWAY, "").unwrap();
        for (name, secrets) in [
            ("empty", Some(&empty as &dyn Secrets)),
            ("broken", Some(&Broken as &dyn Secrets)),
            ("none", None),
        ] {
            let path = dir.path().join(format!("{name}.given"));
            assert!(
                given_or_write(&SessionId::random(), &path, secrets).is_empty(),
                "{name}"
            );
            assert!(!path.exists(), "{name} wrote a given file");
        }
    }
}

mod settled_sessions {
    use foundry_proto::ids::ProjectId;
    use foundry_proto::record::Workspace;

    use super::*;

    fn conversation(f: &Fixture, id: SessionId) -> Option<String> {
        f.record(id).and_then(|r| r.body.conversation)
    }

    async fn until_conversation(f: &Fixture, id: SessionId, want: &str) {
        until(&format!("conversation {want}"), || {
            conversation(f, id).as_deref() == Some(want)
        })
        .await;
    }

    async fn until_printed(f: &Fixture, id: SessionId, text: &str) {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, |seen| seen.contains(text)).await;
    }

    fn write_workspace(f: &Fixture, id: WorkspaceId, project: ProjectId, branch: &str) {
        let mut store = f.store.lock().unwrap();
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Workspace {
                id,
                project,
                name: "w".into(),
                branch: branch.into(),
                base: "main".into(),
                setup: None,
            },
        };
        store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
    }

    #[tokio::test]
    async fn a_persons_session_records_the_folder_it_was_launched_in_from_its_first_record() {
        let f = Fixture::new("- wait_input\n").await;
        let id = f.start().await;

        let first = records_of(&f.store, f.me, id).into_iter().next().unwrap();

        assert_eq!(
            first.body.folder.as_deref(),
            Some(f.worktree.path().to_string_lossy().as_ref())
        );
        assert_eq!(first.body.conversation, None);
        assert_eq!(first.body.transcript, None);
    }

    #[tokio::test]
    async fn each_prompt_records_its_conversation_and_transcript_and_a_new_one_keeps_since() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A-AGAIN
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- print: SAW-B
- wait_input
",
        )
        .await;
        let id = f.start().await;
        until_printed(&f, id, "SAW-A").await;
        until_conversation(&f, id, "conv-a").await;
        let a = f.record(id).unwrap();
        assert_eq!(a.body.state, SessionState::Working);
        assert_eq!(a.body.transcript.as_deref(), Some("/t/a.jsonl"));

        f.enter(id).await;
        until_printed(&f, id, "SAW-A-AGAIN").await;
        assert_eq!(f.record(id).unwrap().version, a.version);

        f.enter(id).await;
        until_conversation(&f, id, "conv-b").await;
        let b = f.record(id).unwrap();
        assert_eq!(b.body.state, SessionState::Working);
        assert_eq!(b.body.transcript.as_deref(), Some("/t/b.jsonl"));
        assert_eq!(b.body.since, a.body.since);
        assert_eq!(b.body.folder, a.body.folder);
    }

    #[tokio::test]
    async fn a_prompt_whose_session_id_is_empty_or_starts_with_a_dash_is_ignored() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: '-x', transcript_path: /t/x.jsonl}
- print: SAW-DASH
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: UserPromptSubmit, session_id: '', transcript_path: /t/e.jsonl}
- hook: {event: UserPromptSubmit, session_id: '--resume', transcript_path: /t/r.jsonl}
- print: SAW-BAD
- wait_input
",
        )
        .await;
        let id = f.start().await;
        until_printed(&f, id, "SAW-DASH").await;
        f.until_state(id, SessionState::Working).await;
        assert_eq!(conversation(&f, id), None);
        assert_eq!(f.record(id).unwrap().body.transcript, None);

        f.enter(id).await;
        until_conversation(&f, id, "conv-a").await;
        f.enter(id).await;
        until_printed(&f, id, "SAW-BAD").await;

        let body = f.record(id).unwrap().body;
        assert_eq!(body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(body.transcript.as_deref(), Some("/t/a.jsonl"));
    }

    #[tokio::test]
    async fn a_clear_then_an_end_keeps_the_conversation_of_the_last_prompt() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a}
- hook: {event: SessionStart, source: clear, session_id: conv-c, transcript_path: /t/c.jsonl}
- print: CLEARED
- wait_input
- exit: 0
",
        )
        .await;
        let id = f.start().await;
        until_printed(&f, id, "CLEARED").await;

        f.enter(id).await;
        f.until_state(id, SessionState::Finished).await;

        let body = f.record(id).unwrap().body;
        assert_eq!(body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(body.transcript.as_deref(), Some("/t/a.jsonl"));
        assert_eq!(
            body.folder.as_deref(),
            Some(f.worktree.path().to_string_lossy().as_ref())
        );
    }

    #[tokio::test]
    async fn a_prompt_after_a_clear_records_the_new_conversation() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/b.jsonl}
- print: CLEARED
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
        )
        .await;
        let id = f.start().await;
        until_printed(&f, id, "CLEARED").await;
        assert_eq!(conversation(&f, id).as_deref(), Some("conv-a"));

        f.enter(id).await;
        until_conversation(&f, id, "conv-b").await;
        assert_eq!(
            f.record(id).unwrap().body.transcript.as_deref(),
            Some("/t/b.jsonl")
        );
    }

    #[tokio::test]
    async fn a_prompt_with_an_empty_or_missing_transcript_records_none() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: FIRST
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: ''}
- print: SECOND
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: THIRD
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-c}
- wait_input
",
        )
        .await;
        let id = f.start().await;
        until_printed(&f, id, "FIRST").await;
        until_conversation(&f, id, "conv-a").await;

        f.enter(id).await;
        until_conversation(&f, id, "conv-b").await;
        assert_eq!(f.record(id).unwrap().body.transcript, None);

        until_printed(&f, id, "SECOND").await;
        f.enter(id).await;
        until_conversation(&f, id, "conv-a").await;
        assert_eq!(
            f.record(id).unwrap().body.transcript.as_deref(),
            Some("/t/a.jsonl")
        );

        until_printed(&f, id, "THIRD").await;
        f.enter(id).await;
        until_conversation(&f, id, "conv-c").await;
        assert_eq!(f.record(id).unwrap().body.transcript, None);
    }

    #[tokio::test]
    async fn a_prompt_whose_record_cannot_be_written_at_first_is_written_on_the_next_try() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
",
        )
        .await;
        let id = f.start().await;
        until_conversation(&f, id, "conv-a").await;
        f.until_state(id, SessionState::Working).await;
        fail_next_writes(&f, 1);

        let body = r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-b","transcript_path":"/t/b.jsonl"}"#;
        assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);

        let record = f.record(id).unwrap().body;
        assert_eq!(record.conversation.as_deref(), Some("conv-b"));
        assert_eq!(record.transcript.as_deref(), Some("/t/b.jsonl"));
    }

    async fn started_without_a_folder(f: &Fixture, workspace: WorkspaceId) -> SessionId {
        let id = f
            .sessions
            .start(workspace, f.worktree.path(), MODEL)
            .await
            .unwrap();
        let live = f.sessions.inner.live(id).unwrap();
        live.body.lock().await.folder = None;
        id
    }

    const PROMPT_LATER: &str = "
- hook: {event: SessionStart}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
";

    #[tokio::test]
    async fn a_session_with_no_folder_takes_its_workspaces_folder_at_its_next_prompt() {
        let f = Fixture::new(PROMPT_LATER).await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        write_workspace(&f, workspace, project, "feature");
        let id = started_without_a_folder(&f, workspace).await;
        f.until_state(id, SessionState::Idle).await;

        f.enter(id).await;
        until_conversation(&f, id, "conv-a").await;

        let want = f
            .data
            .path()
            .join("worktrees")
            .join(project.to_string())
            .join(workspace.to_string());
        assert_eq!(
            f.record(id).unwrap().body.folder.as_deref(),
            Some(want.to_string_lossy().as_ref())
        );
    }

    #[tokio::test]
    async fn a_session_with_no_folder_and_no_workspace_record_still_records_its_conversation() {
        let f = Fixture::new(PROMPT_LATER).await;
        let id = started_without_a_folder(&f, WorkspaceId::random()).await;
        f.until_state(id, SessionState::Idle).await;

        f.enter(id).await;
        until_conversation(&f, id, "conv-a").await;

        assert_eq!(f.record(id).unwrap().body.folder, None);
    }

    #[tokio::test]
    async fn a_session_with_no_folder_in_a_branch_named_workspace_takes_that_folder() {
        let f = Fixture::new(PROMPT_LATER).await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        write_workspace(&f, workspace, project, "old-branch");
        let legacy = f
            .data
            .path()
            .join("worktrees")
            .join(project.to_string())
            .join("old-branch");
        std::fs::create_dir_all(&legacy).unwrap();
        let id = started_without_a_folder(&f, workspace).await;
        f.until_state(id, SessionState::Idle).await;

        f.enter(id).await;
        until_conversation(&f, id, "conv-a").await;

        assert_eq!(
            f.record(id).unwrap().body.folder.as_deref(),
            Some(legacy.to_string_lossy().as_ref())
        );
    }
}

mod unsettle {
    use std::sync::atomic::Ordering;

    use foundry_proto::ids::{ProjectId, TerminalId};
    use foundry_proto::record::Workspace;

    use super::*;

    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    fn now_ms() -> u64 {
        u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    }

    fn transcript(f: &Fixture) -> String {
        let path = f.data.path().join("conv-a.jsonl");
        std::fs::write(&path, "{}\n").unwrap();
        path.to_string_lossy().into_owned()
    }

    pub(super) fn ended(f: &Fixture) -> Session {
        Session {
            provider: foundry_proto::factory::Provider::Claude,
            id: SessionId::random(),
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "old-model".into(),
            ran_model: None,
            state: SessionState::Finished,
            name: Some("kept".into()),
            since: Some(now_ms()),
            folder: Some(f.worktree.path().to_string_lossy().into_owned()),
            conversation: Some("conv-a".into()),
            transcript: Some(transcript(f)),
            resumed_from: None,
            account: None,
            run: None,
            origin: None,
            director_thread: false,
            cut_off: false,
        }
    }

    pub(super) fn put(f: &Fixture, owner: MachineId, deleted: bool, body: Session) -> SessionId {
        let id = body.id;
        let mut store = f.store.lock().unwrap();
        let version = if owner == f.me {
            store.own_next_version().unwrap()
        } else {
            1
        };
        let record = Record {
            owner,
            version,
            deleted,
            body,
        };
        store.apply(&AnyRecord::Session(record), owner).unwrap();
        id
    }

    fn settled(f: &Fixture, body: Session) -> SessionId {
        put(f, f.me, false, body)
    }

    fn archive(f: &Fixture, id: WorkspaceId) {
        let mut store = f.store.lock().unwrap();
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: true,
            body: Workspace {
                id,
                project: ProjectId::random(),
                name: "w".into(),
                branch: "feature".into(),
                base: "main".into(),
                setup: None,
            },
        };
        store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
    }

    fn stored(f: &Fixture, id: SessionId) -> Record<Session> {
        f.store.lock().unwrap().session(id).unwrap().unwrap()
    }

    fn terminal_deleted(f: &Fixture, id: TerminalId) -> Option<bool> {
        f.store
            .lock()
            .unwrap()
            .terminal(id)
            .unwrap()
            .map(|r| r.deleted)
    }

    async fn unsettle(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
        let worktree = f.worktree.path().to_path_buf();
        f.sessions
            .unsettle(id, no_restore, |resume| async move {
                f.sessions.start_resumed(&worktree, &resume).await
            })
            .await
    }

    async fn no_restore(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    fn revive(f: &Fixture, id: WorkspaceId) {
        let mut store = f.store.lock().unwrap();
        let mut record = store.workspace(id).unwrap().unwrap();
        record.version = store.own_next_version().unwrap();
        record.deleted = false;
        store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
    }

    fn workspace_deleted(f: &Fixture, id: WorkspaceId) -> bool {
        f.store
            .lock()
            .unwrap()
            .workspace(id)
            .unwrap()
            .unwrap()
            .deleted
    }

    async fn never_started(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
        f.sessions
            .unsettle(id, no_restore, |_| async {
                panic!("nothing is started");
            })
            .await
    }

    fn replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
        f.store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .filter(|r| r.body.resumed_from == Some(old))
            .collect()
    }

    fn started(outcome: Result<Unsettled, SessionError>) -> TerminalId {
        match outcome {
            Ok(Unsettled::Started(terminal)) => terminal,
            other => panic!("not started: {other:?}"),
        }
    }

    fn assert_cleared_and_deleted(f: &Fixture, id: SessionId) {
        let old = stored(f, id);
        assert!(old.deleted);
        assert_eq!(old.body.folder, None);
        assert_eq!(old.body.conversation, None);
        assert_eq!(old.body.transcript, None);
        assert_eq!(old.body.resumed_from, None);
    }

    const WAITS: &str = "- print_args\n- print: ARGS-DONE\n- wait_input\n";

    #[tokio::test]
    async fn a_settled_session_is_resumed_in_a_new_session_that_carries_its_conversation() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        let (workspace, folder, transcript) =
            (body.workspace, body.folder.clone(), body.transcript.clone());
        let old = settled(&f, body);

        let terminal = started(unsettle(&f, old).await);

        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        let new = &new[0];
        assert_ne!(new.body.id, old);
        assert!(!new.deleted);
        assert_eq!(new.body.terminal, terminal);
        assert_eq!(new.body.workspace, workspace);
        assert_eq!(new.body.model, "old-model");
        assert_eq!(new.body.folder, folder);
        assert_eq!(new.body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(new.body.transcript, transcript);
        assert_eq!(new.body.name.as_deref(), Some("kept"));
        assert_cleared_and_deleted(&f, old);
        assert!(lock(&f.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_settled_session_with_a_conversation_and_no_transcript_path_is_resumed() {
        let f = Fixture::new(WAITS).await;
        let old = settled(
            &f,
            Session {
                transcript: None,
                ..ended(&f)
            },
        );

        let terminal = started(unsettle(&f, old).await);

        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].body.terminal, terminal);
        assert_eq!(new[0].body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(new[0].body.transcript, None);
        assert_cleared_and_deleted(&f, old);
    }

    #[tokio::test]
    async fn the_new_session_runs_claude_with_resume_and_its_conversation_and_no_prompt() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));

        started(unsettle(&f, old).await);

        let new = replacements(&f, old)[0].body.id;
        let shown = Shown::until(&f, new, |s| s.text.contains("ARGS-DONE")).await;
        let args = shown.args();
        let at = args.iter().position(|a| a == "--resume").unwrap();
        assert_eq!(args[at + 1], "conv-a");
        assert!(args.iter().any(|a| a == "--model"));
        assert_eq!(args.iter().filter(|a| *a == "--resume").count(), 1);
        let live = f.sessions.inner.live(new).unwrap();
        assert!(!live.first_pending.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn an_exited_session_whose_terminal_is_still_there_has_it_closed() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let old = exited_with_its_terminal_there(&f, &path).await;
        let old_terminal = f.record(old).unwrap().body.terminal;
        assert_eq!(terminal_deleted(&f, old_terminal), Some(false));
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();

        let terminal = started(unsettle(&f, old).await);

        assert_ne!(terminal, old_terminal);
        assert_eq!(terminal_deleted(&f, old_terminal), Some(true));
        assert_cleared_and_deleted(&f, old);
        let new = &replacements(&f, old)[0];
        assert_eq!(new.body.transcript.as_deref(), Some(path.as_str()));
        assert_eq!(new.body.model, MODEL);
    }

    #[tokio::test]
    async fn a_second_call_for_the_same_session_is_unknown() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        started(unsettle(&f, old).await);

        assert!(matches!(
            never_started(&f, old).await,
            Ok(Unsettled::Unknown)
        ));
        assert_eq!(replacements(&f, old).len(), 1);
    }

    #[tokio::test]
    async fn two_calls_at_once_start_one_session() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));

        let (a, b) = tokio::join!(unsettle(&f, old), unsettle(&f, old));

        let outcomes = [a.unwrap(), b.unwrap()];
        assert_eq!(
            outcomes
                .iter()
                .filter(|o| matches!(o, Unsettled::Started(_)))
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|o| matches!(o, Unsettled::Unknown))
                .count(),
            1
        );
        assert_eq!(replacements(&f, old).len(), 1);
        assert!(lock(&f.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_resumed_claude_that_exits_at_once_leaves_one_resumable_session() {
        let f = Fixture::new("- exit: 1\n").await;
        let old = settled(&f, ended(&f));

        started(unsettle(&f, old).await);

        let new = replacements(&f, old)[0].body.id;
        until("the new session to end", || {
            f.state(new).is_some_and(SessionState::is_ended)
        })
        .await;
        let resumable: Vec<_> = f
            .store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .filter(|r| !r.deleted && r.body.state.is_ended() && r.body.conversation.is_some())
            .collect();
        assert_eq!(resumable.len(), 1);
        assert_eq!(resumable[0].body.id, new);
        assert_eq!(resumable[0].body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(resumable[0].body.resumed_from, Some(old));
    }

    #[tokio::test]
    async fn a_start_that_fails_changes_nothing() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));
        let before = stored(&f, old);

        let outcome = f
            .sessions
            .unsettle(old, no_restore, |_| async {
                Err::<TerminalId, _>(SessionError::Ended)
            })
            .await;

        assert!(matches!(outcome, Err(SessionError::Ended)));
        assert_eq!(stored(&f, old), before);
        assert!(lock(&f.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_session_that_is_not_resumable_or_not_this_machines_is_unknown() {
        let f = Fixture::new(WAITS).await;
        let other = put(&f, MachineId::random(), false, ended(&f));
        let deleted = put(&f, f.me, true, ended(&f));
        let running = settled(
            &f,
            Session {
                state: SessionState::Working,
                ..ended(&f)
            },
        );
        let silent = settled(
            &f,
            Session {
                conversation: None,
                ..ended(&f)
            },
        );
        let undated = settled(
            &f,
            Session {
                since: None,
                ..ended(&f)
            },
        );
        let old = settled(
            &f,
            Session {
                since: Some(now_ms() - 7 * DAY_MS - 1000),
                ..ended(&f)
            },
        );

        for id in [
            SessionId::random(),
            other,
            deleted,
            running,
            silent,
            undated,
            old,
        ] {
            assert!(
                matches!(never_started(&f, id).await, Ok(Unsettled::Unknown)),
                "{id}"
            );
        }
        assert_eq!(stored(&f, old).body.conversation.as_deref(), Some("conv-a"));
        assert!(!stored(&f, old).deleted);
    }

    #[tokio::test]
    async fn a_failed_session_just_inside_its_seven_days_is_resumed() {
        let f = Fixture::new(WAITS).await;
        let old = settled(
            &f,
            Session {
                state: SessionState::Failed,
                since: Some(now_ms() - 7 * DAY_MS + 60_000),
                ..ended(&f)
            },
        );

        started(unsettle(&f, old).await);

        assert_cleared_and_deleted(&f, old);
    }

    #[tokio::test]
    async fn a_settled_session_whose_transcript_is_missing_is_gone_and_deleted() {
        let f = Fixture::new(WAITS).await;
        let old = settled(
            &f,
            Session {
                transcript: Some(
                    f.data
                        .path()
                        .join("missing.jsonl")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..ended(&f)
            },
        );

        assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

        assert_cleared_and_deleted(&f, old);
        assert!(replacements(&f, old).is_empty());
    }

    #[tokio::test]
    async fn an_ended_session_whose_transcript_is_missing_keeps_its_terminal_and_record() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /nowhere/a.jsonl}
- wait_input
- exit: 0
",
        )
        .await;
        let old = f.start().await;
        until("conversation", || {
            f.record(old).and_then(|r| r.body.conversation).is_some()
        })
        .await;
        f.enter(old).await;
        f.until_state(old, SessionState::Finished).await;
        let terminal = f.record(old).unwrap().body.terminal;

        assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

        let kept = stored(&f, old);
        assert!(!kept.deleted);
        assert_eq!(kept.body.state, SessionState::Finished);
        assert_eq!(kept.body.terminal, terminal);
        assert_eq!(kept.body.folder, None);
        assert_eq!(kept.body.conversation, None);
        assert_eq!(kept.body.transcript, None);
        assert_eq!(terminal_deleted(&f, terminal), Some(false));
    }

    #[tokio::test]
    async fn a_transcript_that_cannot_be_read_is_an_error_and_changes_nothing() {
        let f = Fixture::new(WAITS).await;
        let file = transcript(&f);
        let old = settled(
            &f,
            Session {
                transcript: Some(format!("{file}/below.jsonl")),
                ..ended(&f)
            },
        );
        let before = stored(&f, old);

        assert!(matches!(
            never_started(&f, old).await,
            Err(SessionError::Io { .. })
        ));

        assert_eq!(stored(&f, old), before);
    }

    #[tokio::test]
    async fn a_session_whose_workspace_cannot_be_restored_is_refused_and_kept() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        archive(&f, body.workspace);
        let old = settled(&f, body);
        let before = stored(&f, old);

        let outcome = f
            .sessions
            .unsettle(
                old,
                |_, _| async { Ok::<_, SessionError>(Err("the branch is gone".to_owned())) },
                |_| async { panic!("nothing is started") },
            )
            .await;

        assert_eq!(
            outcome.unwrap(),
            Unsettled::Unrestored("the branch is gone".into())
        );
        assert_eq!(stored(&f, old), before);
        assert!(lock(&f.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_session_whose_workspace_was_archived_has_it_restored_at_its_folder_then_starts() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        let (workspace, folder) = (body.workspace, body.folder.clone());
        archive(&f, workspace);
        let old = settled(&f, body);
        let worktree = f.worktree.path().to_path_buf();
        let asked = Mutex::new(Vec::new());
        let asked = &asked;
        let fixture = &f;

        let outcome = f
            .sessions
            .unsettle(
                old,
                |id, at| async move {
                    lock(asked).push((id, at, workspace_deleted(fixture, id)));
                    revive(fixture, id);
                    Ok::<_, SessionError>(Ok(()))
                },
                |resume| async move { fixture.sessions.start_resumed(&worktree, &resume).await },
            )
            .await;

        started(outcome);
        assert_eq!(*lock(asked), vec![(workspace, folder, true)]);
        assert!(!workspace_deleted(&f, workspace));
        assert_eq!(replacements(&f, old).len(), 1);
        assert_cleared_and_deleted(&f, old);
    }

    #[tokio::test]
    async fn a_session_whose_workspace_is_live_never_asks_for_a_restore() {
        let f = Fixture::new(WAITS).await;
        let old = settled(&f, ended(&f));

        started(unsettle(&f, old).await);

        assert_eq!(replacements(&f, old).len(), 1);
    }

    #[tokio::test]
    async fn a_restore_that_fails_is_returned_and_the_old_record_kept() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        archive(&f, body.workspace);
        let old = settled(&f, body);
        let before = stored(&f, old);

        let outcome = f
            .sessions
            .unsettle(
                old,
                |_, _| async { Err::<Result<(), String>, _>(SessionError::Ended) },
                |_| async { panic!("nothing is started") },
            )
            .await;

        assert!(matches!(outcome, Err(SessionError::Ended)), "{outcome:?}");
        assert_eq!(stored(&f, old), before);
        assert!(lock(&f.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_start_that_fails_after_a_restore_keeps_the_old_record_and_a_retry_only_starts() {
        let f = Fixture::new(WAITS).await;
        let body = ended(&f);
        let workspace = body.workspace;
        archive(&f, workspace);
        let old = settled(&f, body);
        let before = stored(&f, old);
        let restores = Mutex::new(0);
        let restores = &restores;
        let fixture = &f;

        let failed = f
            .sessions
            .unsettle(
                old,
                |id, _| async move {
                    *lock(restores) += 1;
                    revive(fixture, id);
                    Ok::<_, SessionError>(Ok(()))
                },
                |_| async { Err::<TerminalId, _>(SessionError::Ended) },
            )
            .await;

        assert!(matches!(failed, Err(SessionError::Ended)), "{failed:?}");
        assert_eq!(stored(&f, old), before);
        assert!(!workspace_deleted(&f, workspace));
        assert!(replacements(&f, old).is_empty());

        started(unsettle(&f, old).await);

        assert_eq!(*lock(restores), 1);
        assert_eq!(replacements(&f, old).len(), 1);
        assert_cleared_and_deleted(&f, old);
    }

    #[tokio::test]
    async fn two_settled_sessions_in_one_archived_workspace_restore_it_once() {
        let f = Fixture::new(WAITS).await;
        let first_body = ended(&f);
        let workspace = first_body.workspace;
        archive(&f, workspace);
        let first = settled(&f, first_body);
        let second = settled(
            &f,
            Session {
                workspace,
                conversation: Some("conv-b".into()),
                ..ended(&f)
            },
        );
        let restores = Mutex::new(0);
        let restores = &restores;
        let fixture = &f;
        let mut terminals = Vec::new();

        for old in [first, second] {
            let worktree = f.worktree.path().to_path_buf();
            let outcome = f
                .sessions
                .unsettle(
                    old,
                    |id, _| async move {
                        *lock(restores) += 1;
                        revive(fixture, id);
                        Ok::<_, SessionError>(Ok(()))
                    },
                    |resume| async move { fixture.sessions.start_resumed(&worktree, &resume).await },
                )
                .await;
            terminals.push(started(outcome));
        }

        assert_eq!(*lock(restores), 1);
        assert_ne!(terminals[0], terminals[1]);
        let one = replacements(&f, first);
        let two = replacements(&f, second);
        assert_eq!(one.len(), 1);
        assert_eq!(two.len(), 1);
        assert_eq!(one[0].body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(two[0].body.conversation.as_deref(), Some("conv-b"));
    }

    fn claude_with_conversation(f: &Fixture, transcript: &str, then: &str) {
        std::fs::write(
            f.data.path().join("script.yaml"),
            format!(
                "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{transcript}'}}
{then}"
            ),
        )
        .unwrap();
    }

    async fn running_with_conversation(f: &Fixture) -> SessionId {
        let old = f.start().await;
        until("conversation", || {
            f.record(old).and_then(|r| r.body.conversation).is_some()
        })
        .await;
        old
    }

    async fn exited_with_its_terminal_there(f: &Fixture, transcript: &str) -> SessionId {
        claude_with_conversation(f, transcript, "- wait_input\n- exit: 0\n");
        let old = running_with_conversation(f).await;
        f.enter(old).await;
        f.until_state(old, SessionState::Finished).await;
        old
    }

    async fn ended_by_its_hook_while_running(f: &Fixture, transcript: &str) -> SessionId {
        claude_with_conversation(
            f,
            transcript,
            "- hook: {event: SessionEnd}\n- wait_input\n- exit: 3\n",
        );
        let old = running_with_conversation(f).await;
        f.until_state(old, SessionState::Finished).await;
        old
    }

    #[tokio::test]
    async fn a_session_ended_by_its_hook_while_claude_runs_stays_deleted_after_claude_exits() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let old = ended_by_its_hook_while_running(&f, &path).await;
        std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();

        started(unsettle(&f, old).await);
        until("the old claude to exit", || f.files_gone(old)).await;

        assert_cleared_and_deleted(&f, old);
        let open: Vec<_> = f
            .store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .filter(|r| !r.deleted)
            .collect();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].body.resumed_from, Some(old));
    }

    #[tokio::test]
    async fn a_session_ended_by_its_hook_whose_transcript_is_missing_stays_cleared_after_claude_exits()
     {
        let f = Fixture::new("").await;
        let old = ended_by_its_hook_while_running(&f, "/nowhere/a.jsonl").await;

        assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));
        f.enter(old).await;
        until("the old claude's failed exit to be written", || {
            stored(&f, old).body.state == SessionState::Failed
        })
        .await;

        let kept = stored(&f, old);
        assert!(!kept.deleted);
        assert_eq!(kept.body.folder, None);
        assert_eq!(kept.body.conversation, None);
        assert_eq!(kept.body.transcript, None);
    }

    #[tokio::test]
    async fn a_start_that_fails_keeps_a_terminal_that_is_still_there() {
        let f = Fixture::new("").await;
        let path = transcript(&f);
        let old = exited_with_its_terminal_there(&f, &path).await;
        let before = stored(&f, old);

        let outcome = f
            .sessions
            .unsettle(old, no_restore, |_| async {
                Err::<TerminalId, _>(SessionError::Ended)
            })
            .await;

        assert!(matches!(outcome, Err(SessionError::Ended)));
        assert_eq!(terminal_deleted(&f, before.body.terminal), Some(false));
        assert_eq!(stored(&f, old), before);
    }

    #[tokio::test]
    async fn an_archived_session_whose_transcript_is_missing_is_gone_and_deleted() {
        let f = Fixture::new(WAITS).await;
        let body = Session {
            transcript: Some(
                f.data
                    .path()
                    .join("missing.jsonl")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..ended(&f)
        };
        archive(&f, body.workspace);
        let old = settled(&f, body);

        assert!(matches!(never_started(&f, old).await, Ok(Unsettled::Gone)));

        assert_cleared_and_deleted(&f, old);
    }

    #[tokio::test]
    async fn the_new_session_starts_with_the_old_folder_as_it_was() {
        for folder in [Some("/elsewhere/legacy".to_string()), None] {
            let f = Fixture::new(WAITS).await;
            let old = settled(
                &f,
                Session {
                    folder: folder.clone(),
                    ..ended(&f)
                },
            );

            started(unsettle(&f, old).await);

            assert_eq!(replacements(&f, old)[0].body.folder, folder);
        }
    }

    mod half_done_resume {
        use super::*;

        async fn restart(f: &mut Fixture) {
            restart_with(f, |_| {}).await;
        }

        async fn restart_with(f: &mut Fixture, before_adopt: impl FnOnce(&Sessions)) {
            f.server.abort();
            let _ = (&mut f.server).await;
            let new = Sessions::new(
                f.me,
                f.store.clone(),
                f.terminals.clone(),
                f.data.path(),
                f.sessions.inner.config.clone(),
            )
            .with_secrets(f.secrets.clone())
            .with_folders(crate::workspaces::folder_in);
            before_adopt(&new);
            drop(std::mem::replace(&mut f.sessions, new));
            f.sessions.adopt().await;
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
                .await
                .unwrap();
            let router = f.sessions.router();
            f.server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            });
        }

        async fn stopped_half_way(f: &Fixture, old: SessionId) {
            let worktree = f.worktree.path().to_path_buf();
            let outcome = f
                .sessions
                .unsettle(old, no_restore, |resume| async move {
                    f.sessions.start_resumed(&worktree, &resume).await?;
                    Err::<TerminalId, _>(SessionError::Ended)
                })
                .await;
            assert!(matches!(outcome, Err(SessionError::Ended)));
        }

        fn markers(f: &Fixture) -> usize {
            std::fs::read_dir(f.data.path().join("sessions"))
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|e| e.path().extension().is_some_and(|x| x == "resumed"))
                        .count()
                })
                .unwrap_or(0)
        }

        fn live_replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
            replacements(f, old)
                .into_iter()
                .filter(|r| !r.deleted)
                .collect()
        }

        #[tokio::test]
        async fn a_retry_after_a_stop_half_way_hands_over_the_replacement_even_without_the_transcript()
         {
            let f = Fixture::new(WAITS).await;
            let body = ended(&f);
            let path = body.transcript.clone().unwrap();
            let old = settled(&f, body);

            stopped_half_way(&f, old).await;

            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert!(!stored(&f, old).deleted);
            std::fs::remove_file(path).unwrap();
            let live = f.sessions.inner.live(new[0].body.id).unwrap();

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, new[0].body.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old).len(), 1);
            let after = f.sessions.inner.live(new[0].body.id).unwrap();
            assert!(Arc::ptr_eq(&live, &after));
            assert!(matches!(
                never_started(&f, old).await,
                Ok(Unsettled::Unknown)
            ));
        }

        #[tokio::test]
        async fn a_retry_after_a_restart_finishes_a_replacement_that_has_already_exited() {
            let mut f = Fixture::new("- exit: 1\n").await;
            let old = settled(&f, ended(&f));
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            until("the replacement to end", || {
                f.state(new.id).is_some_and(SessionState::is_ended)
            })
            .await;

            restart(&mut f).await;
            let terminal = started(never_started(&f, old).await);

            assert_handed_over_to_the_exited(&f, old, new.id, terminal);
        }

        fn assert_handed_over_to_the_exited(
            f: &Fixture,
            old: SessionId,
            replacement: SessionId,
            terminal: TerminalId,
        ) {
            let kept = stored(f, replacement);
            assert_eq!(terminal, kept.body.terminal);
            assert!(!kept.deleted);
            assert!(kept.body.state.is_ended());
            assert!(kept.body.conversation.is_some());
            assert_cleared_and_deleted(f, old);
            assert_eq!(live_replacements(f, old).len(), 1);
            assert!(live_replacements(f, replacement).is_empty());
        }

        #[tokio::test]
        async fn an_exited_replacement_is_handed_over_even_without_the_transcript() {
            let f = Fixture::new("- exit: 1\n").await;
            let body = ended(&f);
            let path = body.transcript.clone().unwrap();
            let old = settled(&f, body);
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            until("the replacement to end", || {
                f.state(new.id).is_some_and(SessionState::is_ended)
            })
            .await;
            std::fs::remove_file(path).unwrap();

            let terminal = started(never_started(&f, old).await);

            assert_handed_over_to_the_exited(&f, old, new.id, terminal);
        }

        #[tokio::test]
        async fn an_exited_replacement_in_a_workspace_archived_since_is_handed_over() {
            let f = Fixture::new("- exit: 1\n").await;
            let body = ended(&f);
            let workspace = body.workspace;
            let old = settled(&f, body);
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            until("the replacement to end", || {
                f.state(new.id).is_some_and(SessionState::is_ended)
            })
            .await;
            archive(&f, workspace);

            let terminal = started(never_started(&f, old).await);

            assert_handed_over_to_the_exited(&f, old, new.id, terminal);
        }

        #[tokio::test]
        async fn a_retry_after_a_restart_closes_an_old_terminal_that_was_never_cleared() {
            let mut f = Fixture::new("").await;
            let path = transcript(&f);
            let old = exited_with_its_terminal_there(&f, &path).await;
            let old_terminal = f.record(old).unwrap().body.terminal;
            std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
            stopped_half_way(&f, old).await;
            assert_eq!(terminal_deleted(&f, old_terminal), Some(false));

            restart(&mut f).await;
            let id = replacements(&f, old)[0].body.id;
            let live = f.sessions.inner.live(id).unwrap();
            let terminal = started(never_started(&f, old).await);

            let new = live_replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(terminal, new[0].body.terminal);
            assert_eq!(terminal_deleted(&f, old_terminal), Some(true));
            assert_cleared_and_deleted(&f, old);
            let after = f.sessions.inner.live(id).unwrap();
            assert!(Arc::ptr_eq(&live, &after));
        }

        #[tokio::test]
        async fn a_stop_before_the_replacements_record_leaves_one_terminal_and_session_after_a_restart()
         {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            f.sessions
                .inner
                .stop_before_record
                .store(true, Ordering::SeqCst);

            assert!(unsettle(&f, old).await.is_err());

            assert!(replacements(&f, old).is_empty());
            assert_eq!(markers(&f), 1);

            restart(&mut f).await;

            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            let new = &new[0];
            assert!(!new.deleted);
            assert_eq!(terminal_deleted(&f, new.body.terminal), Some(false));
            assert!(f.sessions.inner.live(new.body.id).is_some());
            assert!(marker_of(&f, old).exists());

            let terminal = started(never_started(&f, old).await);

            assert_eq!(markers(&f), 0);
            assert_eq!(terminal, new.body.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old).len(), 1);
            let open = f
                .store
                .lock()
                .unwrap()
                .terminals_by_workspace(f.me)
                .unwrap()
                .into_values()
                .flatten()
                .filter(|t| !t.deleted)
                .count();
            assert_eq!(open, 1);
        }

        #[tokio::test]
        async fn a_recovered_replacement_whose_claude_exited_before_the_restart_is_handed_over() {
            let mut f = Fixture::new("- exit: 1\n").await;
            let old = settled(&f, ended(&f));
            f.sessions
                .inner
                .stop_before_record
                .store(true, Ordering::SeqCst);
            assert!(unsettle(&f, old).await.is_err());
            let body = marker_body(&f);
            until("the replacement's terminal to exit", || {
                exited(&f, body.terminal)
            })
            .await;

            restart(&mut f).await;

            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            let id = new[0].body.id;
            until("the recovered replacement to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            let terminal = started(never_started(&f, old).await);
            assert_handed_over_to_the_exited(&f, old, id, terminal);
        }

        #[tokio::test]
        async fn a_resumed_start_whose_record_cannot_be_written_leaves_no_marker() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            fail_next_writes(&f, 1);

            assert!(unsettle(&f, old).await.is_err());

            assert!(replacements(&f, old).is_empty());
            assert_eq!(markers(&f), 0);
        }

        fn sessions_dir(f: &Fixture) -> PathBuf {
            f.data.path().join("sessions")
        }

        fn resume_files(f: &Fixture) -> Vec<String> {
            std::fs::read_dir(sessions_dir(f))
                .map(|entries| {
                    entries
                        .flatten()
                        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                        .filter(|name| name.contains(".resumed"))
                        .collect()
                })
                .unwrap_or_default()
        }

        fn marker_body(f: &Fixture) -> Session {
            let path = std::fs::read_dir(sessions_dir(f))
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|x| x == "resumed"))
                .unwrap();
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        }

        fn marker_of(f: &Fixture, old: SessionId) -> PathBuf {
            sessions_dir(f).join(format!("{old}.resumed"))
        }

        fn write_marker(f: &Fixture, body: &Session) {
            let path = marker_of(f, body.resumed_from.unwrap());
            std::fs::create_dir_all(sessions_dir(f)).unwrap();
            std::fs::write(path, serde_json::to_vec(body).unwrap()).unwrap();
        }

        fn open_terminals(f: &Fixture) -> usize {
            f.store
                .lock()
                .unwrap()
                .terminals_by_workspace(f.me)
                .unwrap()
                .into_values()
                .flatten()
                .filter(|t| !t.deleted)
                .count()
        }

        async fn stopped_before_record(f: &Fixture, old: SessionId) -> Session {
            f.sessions
                .inner
                .stop_before_record
                .store(true, Ordering::SeqCst);
            assert!(unsettle(f, old).await.is_err());
            f.sessions
                .inner
                .stop_before_record
                .store(false, Ordering::SeqCst);
            assert_eq!(markers(f), 1);
            assert!(replacements(f, old).is_empty());
            marker_body(f)
        }

        #[tokio::test]
        async fn a_deleted_replacement_is_not_handed_over_and_a_new_session_is_started() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let gone = Session {
                id: SessionId::random(),
                terminal: TerminalId::random(),
                state: SessionState::Starting,
                resumed_from: Some(old),
                ..ended(&f)
            };
            let gone_terminal = gone.terminal;
            write_marker(&f, &gone);
            put(&f, f.me, true, gone);

            let terminal = started(unsettle(&f, old).await);

            assert_ne!(terminal, gone_terminal);
            let live = live_replacements(&f, old);
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].body.terminal, terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
        }

        #[tokio::test]
        async fn a_replacement_owned_by_another_machine_is_ignored() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let theirs = Session {
                id: SessionId::random(),
                terminal: TerminalId::random(),
                state: SessionState::Starting,
                resumed_from: Some(old),
                ..ended(&f)
            };
            let (their_id, their_terminal) = (theirs.id, theirs.terminal);
            let other = MachineId::random();
            write_marker(&f, &theirs);
            put(&f, other, false, theirs);

            let terminal = started(unsettle(&f, old).await);

            assert_ne!(terminal, their_terminal);
            let live = live_replacements(&f, old);
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].body.terminal, terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
            let kept = stored(&f, their_id);
            assert_eq!(kept.owner, other);
            assert!(!kept.deleted);
        }

        #[tokio::test]
        async fn a_marked_session_whose_record_resumes_another_session_is_not_handed_over() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let marked = Session {
                id: SessionId::random(),
                terminal: TerminalId::random(),
                state: SessionState::Starting,
                resumed_from: Some(old),
                ..ended(&f)
            };
            let (marked_id, marked_terminal) = (marked.id, marked.terminal);
            write_marker(&f, &marked);
            let elsewhere = SessionId::random();
            put(
                &f,
                f.me,
                false,
                Session {
                    resumed_from: Some(elsewhere),
                    ..marked
                },
            );

            let terminal = started(unsettle(&f, old).await);

            assert_ne!(terminal, marked_terminal);
            let live = live_replacements(&f, old);
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].body.terminal, terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
            let kept = stored(&f, marked_id);
            assert_eq!(kept.body.resumed_from, Some(elsewhere));
            assert!(!kept.deleted);
        }

        #[tokio::test]
        async fn a_resume_that_succeeds_leaves_no_marker() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));

            started(unsettle(&f, old).await);

            assert_eq!(markers(&f), 0);
            assert!(resume_files(&f).is_empty());
        }

        #[tokio::test]
        async fn a_marker_beside_a_record_that_moved_on_is_removed_and_the_record_kept() {
            let mut f = Fixture::new("- exit: 1\n").await;
            let old = settled(&f, ended(&f));
            started(unsettle(&f, old).await);
            let new = replacements(&f, old)[0].body.clone();
            until("the replacement to end", || {
                f.state(new.id).is_some_and(SessionState::is_ended)
            })
            .await;
            until("its files to go", || f.files_gone(new.id)).await;
            let before = stored(&f, new.id);
            write_marker(
                &f,
                &Session {
                    state: SessionState::Starting,
                    ..new.clone()
                },
            );

            restart(&mut f).await;

            assert_eq!(stored(&f, new.id), before);
            assert_eq!(markers(&f), 0);
        }

        #[tokio::test]
        async fn a_resumed_start_whose_marker_cannot_be_written_leaves_nothing_behind() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let before = stored(&f, old);
            f.sessions.inner.fail_marker.store(true, Ordering::SeqCst);

            assert!(unsettle(&f, old).await.is_err());

            assert_eq!(stored(&f, old), before);
            assert!(replacements(&f, old).is_empty());
            assert!(resume_files(&f).is_empty(), "{:?}", resume_files(&f));
            assert_eq!(open_terminals(&f), 0);
        }

        #[tokio::test]
        async fn a_busy_store_at_the_restart_is_tried_again_until_the_replacement_is_recorded() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            fail_next_writes(&f, 1);

            restart(&mut f).await;

            assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(new[0].body.id, body.id);
            assert!(marker_of(&f, old).exists());
            assert!(f.sessions.inner.live(body.id).is_some());

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, body.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old).len(), 1);
            assert_eq!(open_terminals(&f), 1);
            assert_eq!(markers(&f), 0);
        }

        #[tokio::test]
        async fn a_marker_whose_old_session_was_deleted_is_recorded_and_removed_at_a_restart() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            put(&f, f.me, true, stored(&f, old).body);

            restart(&mut f).await;

            let new = live_replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(new[0].body.id, body.id);
            assert_eq!(markers(&f), 0);
            assert!(f.sessions.inner.live(body.id).is_some());
            assert_eq!(open_terminals(&f), 1);
        }

        #[tokio::test]
        async fn a_marker_kept_after_a_refused_write_keeps_its_sessions_files() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            assert!(f.given_file(body.id).exists());
            f.store.lock().unwrap().refuse_writes(true);

            restart(&mut f).await;
            f.store.lock().unwrap().refuse_writes(false);

            assert_eq!(markers(&f), 1);
            assert!(f.given_file(body.id).exists());
            assert!(replacements(&f, old).is_empty());

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, body.terminal);
            assert_eq!(live_replacements(&f, old).len(), 1);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
        }

        #[tokio::test]
        async fn a_leftover_marker_with_no_record_is_handed_over_by_a_retry() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            assert!(f.sessions.inner.live(body.id).is_none());

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, body.terminal);
            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            assert_eq!(new[0].body.id, body.id);
            assert!(!new[0].deleted);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
            assert_eq!(open_terminals(&f), 1);
            assert!(f.sessions.inner.live(body.id).is_some());
        }

        #[tokio::test]
        async fn a_leftover_marker_that_cannot_be_recorded_fails_the_retry_and_starts_nothing() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let before = stored(&f, old);
            stopped_before_record(&f, old).await;
            f.store.lock().unwrap().refuse_writes(true);

            let outcome = never_started(&f, old).await;
            f.store.lock().unwrap().refuse_writes(false);

            assert!(outcome.is_err(), "{outcome:?}");
            assert_eq!(stored(&f, old), before);
            assert!(replacements(&f, old).is_empty());
            assert_eq!(markers(&f), 1);
            assert_eq!(open_terminals(&f), 1);
        }

        fn exited(f: &Fixture, terminal: TerminalId) -> bool {
            f.store
                .lock()
                .unwrap()
                .terminal(terminal)
                .unwrap()
                .is_some_and(|t| has_ended(&t))
        }

        #[tokio::test]
        async fn a_retry_on_the_first_of_two_chained_resumes_starts_nothing() {
            let f = Fixture::new(WAITS).await;
            let first = settled(&f, ended(&f));
            stopped_half_way(&f, first).await;
            let middle = replacements(&f, first)[0].body.clone();
            assert!(!stored(&f, first).deleted);
            put(
                &f,
                f.me,
                false,
                Session {
                    state: SessionState::Finished,
                    since: Some(now_ms()),
                    ..middle.clone()
                },
            );

            let last = started(unsettle(&f, middle.id).await);

            assert_cleared_and_deleted(&f, middle.id);
            assert_eq!(live_replacements(&f, middle.id).len(), 1);
            assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
            assert_cleared_and_deleted(&f, first);
            assert!(matches!(
                never_started(&f, first).await,
                Ok(Unsettled::Unknown)
            ));
            assert_eq!(open_terminals(&f), 1);
        }

        #[tokio::test]
        async fn a_recorded_replacement_that_nothing_follows_is_taken_up_by_a_retry() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            put(&f, f.me, false, body.clone());
            assert!(f.sessions.inner.live(body.id).is_none());

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, body.terminal);
            assert_cleared_and_deleted(&f, old);
            assert!(f.sessions.inner.live(body.id).is_some());
            assert_eq!(open_terminals(&f), 1);
        }

        #[tokio::test]
        async fn a_retry_hands_over_a_leftover_marker_whose_claude_has_exited() {
            let f = Fixture::new("- exit: 1\n").await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            until("the replacement's terminal to exit", || {
                exited(&f, body.terminal)
            })
            .await;

            let terminal = started(never_started(&f, old).await);
            until("the replacement to end", || {
                f.state(body.id).is_some_and(SessionState::is_ended)
            })
            .await;

            assert_handed_over_to_the_exited(&f, old, body.id, terminal);
            assert_eq!(markers(&f), 0);
        }

        #[tokio::test]
        async fn a_half_done_resume_in_a_workspace_archived_since_is_still_handed_over() {
            let f = Fixture::new(WAITS).await;
            let body = ended(&f);
            let workspace = body.workspace;
            let old = settled(&f, body);
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            archive(&f, workspace);

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, new.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old).len(), 1);
        }

        #[tokio::test]
        async fn a_half_done_resume_past_its_seven_days_is_still_handed_over() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            let window = u64::try_from(crate::sessions::expiry::SETTLED_FOR.as_millis()).unwrap();
            put(
                &f,
                f.me,
                false,
                Session {
                    since: Some(now_ms() - window - 60_000),
                    ..stored(&f, old).body
                },
            );

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, new.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old).len(), 1);
        }

        fn finished(f: &Fixture, body: &Session) {
            put(
                f,
                f.me,
                false,
                Session {
                    state: SessionState::Finished,
                    since: Some(now_ms()),
                    ..body.clone()
                },
            );
        }

        #[tokio::test]
        async fn a_retry_on_a_middle_resume_closes_the_terminal_left_open_by_the_first() {
            let f = Fixture::new("").await;
            let path = transcript(&f);
            let first = exited_with_its_terminal_there(&f, &path).await;
            let first_terminal = stored(&f, first).body.terminal;
            std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
            stopped_half_way(&f, first).await;
            let middle = replacements(&f, first)[0].body.clone();
            finished(&f, &middle);

            let last = started(unsettle(&f, middle.id).await);

            assert_eq!(terminal_deleted(&f, first_terminal), Some(true));
            assert_cleared_and_deleted(&f, first);
            assert_cleared_and_deleted(&f, middle.id);
            assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
            assert_eq!(open_terminals(&f), 1);
        }

        #[tokio::test]
        async fn a_chain_cut_short_by_a_failed_close_is_finished_by_a_retry_on_its_last_session() {
            let f = Fixture::new("").await;
            let path = transcript(&f);
            let first = exited_with_its_terminal_there(&f, &path).await;
            std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
            stopped_half_way(&f, first).await;
            let second = replacements(&f, first)[0].body.clone();
            f.terminals.close(second.terminal).await.unwrap();
            until("the second to end", || {
                f.state(second.id).is_some_and(SessionState::is_ended)
            })
            .await;
            stopped_half_way(&f, second.id).await;
            let third = replacements(&f, second.id)[0].body.clone();
            finished(&f, &third);
            let worktree = f.worktree.path().to_path_buf();
            let fixture = &f;

            let outcome = f
                .sessions
                .unsettle(third.id, no_restore, |resume| async move {
                    let terminal = fixture.sessions.start_resumed(&worktree, &resume).await?;
                    fixture.store.lock().unwrap().fail(Op::Apply("terminal"), 1);
                    Ok::<_, SessionError>(terminal)
                })
                .await;

            assert!(outcome.is_err(), "{outcome:?}");
            f.store.lock().unwrap().clear_faults();
            let fourth = live_replacements(&f, third.id);
            assert_eq!(fourth.len(), 1);

            let terminal = started(never_started(&f, third.id).await);

            assert_eq!(terminal, fourth[0].body.terminal);
            for id in [first, second.id, third.id] {
                assert_cleared_and_deleted(&f, id);
            }
            assert_eq!(open_terminals(&f), 1);
        }

        #[tokio::test]
        async fn a_retry_that_cannot_read_a_leftover_marker_fails_and_starts_nothing() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let before = stored(&f, old);
            stopped_before_record(&f, old).await;
            let marker = marker_of(&f, old);
            std::fs::remove_file(&marker).unwrap();
            std::fs::create_dir(&marker).unwrap();

            let outcome = never_started(&f, old).await;

            assert!(outcome.is_err(), "{outcome:?}");
            assert_eq!(stored(&f, old), before);
            assert_eq!(open_terminals(&f), 1);
            assert_eq!(markers(&f), 1);
        }

        #[tokio::test]
        async fn a_retry_leaves_a_marker_still_being_written_alone() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            std::fs::create_dir_all(sessions_dir(&f)).unwrap();
            let partial = sessions_dir(&f).join(format!("{}.resumed.tmp", SessionId::random()));
            std::fs::write(&partial, b"{").unwrap();

            started(unsettle(&f, old).await);

            assert!(partial.exists());
        }

        #[tokio::test]
        async fn markers_that_do_not_hold_their_session_are_removed_at_the_restart() {
            let mut f = Fixture::new(WAITS).await;
            std::fs::create_dir_all(sessions_dir(&f)).unwrap();
            let garbled = sessions_dir(&f).join(format!("{}.resumed", SessionId::random()));
            std::fs::write(&garbled, b"not json").unwrap();
            let other = Session {
                id: SessionId::random(),
                ..ended(&f)
            };
            let misnamed = sessions_dir(&f).join(format!("{}.resumed", SessionId::random()));
            std::fs::write(&misnamed, serde_json::to_vec(&other).unwrap()).unwrap();

            restart(&mut f).await;

            assert_eq!(markers(&f), 0);
            assert!(f.record(other.id).is_none());
        }

        #[tokio::test]
        async fn a_marker_that_cannot_be_read_at_the_restart_is_kept_for_a_retry() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            let marker = marker_of(&f, old);
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&marker).is_ok() {
                std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
                return;
            }

            restart(&mut f).await;

            assert_eq!(markers(&f), 1);
            assert!(f.given_file(body.id).exists());
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();

            let terminal = started(never_started(&f, old).await);

            assert_eq!(terminal, body.terminal);
            assert_cleared_and_deleted(&f, old);
            assert_eq!(markers(&f), 0);
            assert!(f.sessions.inner.live(body.id).is_some());
        }

        #[tokio::test]
        async fn a_retry_leaves_an_earlier_session_handed_over_in_full_as_it_was() {
            let f = Fixture::new("").await;
            let path = transcript(&f);
            let first = exited_with_its_terminal_there(&f, &path).await;
            std::fs::write(f.data.path().join("script.yaml"), WAITS).unwrap();
            started(unsettle(&f, first).await);
            assert_cleared_and_deleted(&f, first);
            let middle = replacements(&f, first)[0].body.clone();
            finished(&f, &middle);
            stopped_half_way(&f, middle.id).await;
            let handed_over = stored(&f, first).version;

            let last = started(unsettle(&f, middle.id).await);

            assert_eq!(stored(&f, first).version, handed_over);
            assert_cleared_and_deleted(&f, middle.id);
            assert_eq!(live_replacements(&f, middle.id)[0].body.terminal, last);
        }

        #[tokio::test]
        async fn a_restart_leaves_the_markers_of_a_resume_under_way_alone() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            stopped_before_record(&f, old).await;
            let marker = marker_of(&f, old);
            let partial = sessions_dir(&f).join(format!("{old}.resumed.tmp"));
            std::fs::copy(&marker, &partial).unwrap();
            lock(&f.sessions.inner.unsettle).insert(old, Arc::default());

            f.sessions.adopt().await;

            assert!(marker.exists());
            assert!(partial.exists());
            assert!(replacements(&f, old).is_empty());
        }

        #[tokio::test]
        async fn a_retry_goes_past_an_unreadable_marker_of_a_session_already_recorded() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let other = settled(&f, ended(&f));
            std::fs::create_dir_all(sessions_dir(&f)).unwrap();
            let marker = sessions_dir(&f).join(format!("{other}.resumed"));
            std::fs::create_dir(&marker).unwrap();

            let terminal = started(unsettle(&f, old).await);

            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old)[0].body.terminal, terminal);
            assert!(marker.exists());
        }

        #[tokio::test]
        async fn a_restart_that_cannot_list_the_resume_markers_removes_no_sessions_files() {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            let body = stopped_before_record(&f, old).await;
            std::fs::remove_file(marker_of(&f, old)).unwrap();
            assert!(f.given_file(body.id).exists());

            restart_with(&mut f, |sessions| {
                sessions.inner.fail_listing.store(true, Ordering::SeqCst);
            })
            .await;

            assert!(f.given_file(body.id).exists());
        }
        #[tokio::test]
        async fn a_retry_goes_past_an_unreadable_marker_of_a_session_with_no_record() {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            std::fs::create_dir_all(sessions_dir(&f)).unwrap();
            let marker = marker_of(&f, SessionId::random());
            std::fs::create_dir(&marker).unwrap();

            let terminal = started(unsettle(&f, old).await);

            assert_cleared_and_deleted(&f, old);
            assert_eq!(live_replacements(&f, old)[0].body.terminal, terminal);
            assert!(marker.exists());
        }

        #[tokio::test]
        async fn a_resume_and_a_retry_after_a_stop_half_way_read_no_list_of_the_machines_sessions()
        {
            let f = Fixture::new(WAITS).await;
            let first = settled(&f, ended(&f));
            let second = settled(&f, ended(&f));
            stopped_half_way(&f, second).await;
            let new = replacements(&f, second)[0].body.clone();
            f.store.lock().unwrap().fail(Op::SessionsOf, 1_000);

            let resumed = unsettle(&f, first).await;
            let retried = never_started(&f, second).await;
            f.store.lock().unwrap().clear_faults();

            started(resumed);
            assert_eq!(started(retried), new.terminal);
            assert_cleared_and_deleted(&f, first);
            assert_cleared_and_deleted(&f, second);
        }

        #[tokio::test]
        async fn a_half_done_resume_keeps_its_marker_named_for_the_old_session_until_the_hand_over()
        {
            let mut f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            stopped_half_way(&f, old).await;
            let new = replacements(&f, old)[0].body.clone();
            assert_eq!(marker_body(&f), new);
            assert!(marker_of(&f, old).exists());

            restart(&mut f).await;

            assert!(marker_of(&f, old).exists());
            started(never_started(&f, old).await);
            assert_eq!(markers(&f), 0);
            assert!(resume_files(&f).is_empty(), "{:?}", resume_files(&f));
        }

        #[tokio::test]
        async fn a_retry_that_cannot_read_the_marker_of_a_recorded_replacement_fails_and_starts_nothing()
         {
            let f = Fixture::new(WAITS).await;
            let old = settled(&f, ended(&f));
            stopped_half_way(&f, old).await;
            let before = stored(&f, old);
            let marker = marker_of(&f, old);
            std::fs::remove_file(&marker).unwrap();
            std::fs::create_dir(&marker).unwrap();

            let outcome = never_started(&f, old).await;

            assert!(outcome.is_err(), "{outcome:?}");
            assert_eq!(stored(&f, old), before);
            assert_eq!(live_replacements(&f, old).len(), 1);
            assert_eq!(open_terminals(&f), 1);
        }

        mod resumed_name {
            use super::*;

            #[tokio::test]
            async fn a_settled_session_never_renamed_is_resumed_with_no_name() {
                let f = Fixture::new(WAITS).await;
                let old = settled(
                    &f,
                    Session {
                        name: None,
                        ..ended(&f)
                    },
                );

                started(unsettle(&f, old).await);

                let new = replacements(&f, old);
                assert_eq!(new.len(), 1);
                assert!(!new[0].deleted);
                assert_eq!(new[0].body.name, None);
            }

            #[tokio::test]
            async fn a_retry_after_a_stop_half_way_hands_over_a_replacement_with_the_old_name() {
                let f = Fixture::new(WAITS).await;
                let old = settled(&f, ended(&f));
                stopped_half_way(&f, old).await;

                let terminal = started(never_started(&f, old).await);

                let new = live_replacements(&f, old);
                assert_eq!(new.len(), 1);
                assert_eq!(new[0].body.terminal, terminal);
                assert_eq!(new[0].body.name.as_deref(), Some("kept"));
                assert_cleared_and_deleted(&f, old);
            }

            #[tokio::test]
            async fn a_replacement_recovered_from_its_marker_after_a_restart_has_the_old_name() {
                let mut f = Fixture::new(WAITS).await;
                let old = settled(&f, ended(&f));
                let marked = stopped_before_record(&f, old).await;
                assert_eq!(marked.name.as_deref(), Some("kept"));

                restart(&mut f).await;
                let terminal = started(never_started(&f, old).await);

                let new = live_replacements(&f, old);
                assert_eq!(new.len(), 1);
                assert_eq!(new[0].body.terminal, terminal);
                assert_eq!(new[0].body.name.as_deref(), Some("kept"));
                assert_cleared_and_deleted(&f, old);
            }
        }
    }
}

mod unsettled_expiry {
    use foundry_proto::factory::{IdentityKey, Provider};
    use foundry_proto::ids::{ProjectId, TerminalId};
    use foundry_proto::record::{SessionAccount, Terminal, Workspace};
    use foundry_proto::state::TerminalState;

    use super::unsettle::{ended, put};
    use super::*;

    fn write(f: &Fixture, record: impl FnOnce(MachineId, u64) -> AnyRecord) {
        let mut store = f.store.lock().unwrap();
        store.write_own(|version| record(f.me, version)).unwrap();
    }

    fn terminal(f: &Fixture, id: TerminalId, workspace: WorkspaceId, deleted: bool) {
        write(f, |owner, version| {
            AnyRecord::Terminal(Record {
                owner,
                version,
                deleted,
                body: Terminal {
                    id,
                    workspace,
                    state: TerminalState::Exited,
                    exit_code: Some(0),
                },
            })
        });
    }

    fn workspace(f: &Fixture, id: WorkspaceId, deleted: bool) {
        write(f, |owner, version| {
            AnyRecord::Workspace(Record {
                owner,
                version,
                deleted,
                body: Workspace {
                    id,
                    project: ProjectId::random(),
                    name: "w".into(),
                    branch: "feature".into(),
                    base: "main".into(),
                    setup: None,
                },
            })
        });
    }

    fn spoil_the_workspace(f: &Fixture, id: WorkspaceId) {
        let db = rusqlite::Connection::open(f.data.path().join("foundry.db")).unwrap();
        let spoilt = db
            .execute(
                "UPDATE records SET record = '{}' WHERE kind = 'workspace' AND id = ?1",
                [id.to_string()],
            )
            .unwrap();
        assert_eq!(spoilt, 1);
    }

    fn unsettled(f: &Fixture) -> Session {
        Session {
            conversation: None,
            transcript: None,
            ..ended(f)
        }
    }

    async fn deleted_after_a_pass<const N: usize>(f: &Fixture, ids: [SessionId; N]) -> [bool; N] {
        f.sessions.expire_settled().await;
        let store = f.store.lock().unwrap();
        ids.map(|id| store.session(id).unwrap().unwrap().deleted)
    }

    #[tokio::test]
    async fn sessions_without_a_conversation_go_once_their_terminal_and_workspace_are_deleted() {
        let f = Fixture::new("[]").await;
        let (home, shell) = (WorkspaceId::random(), TerminalId::random());
        workspace(&f, home, false);
        terminal(&f, shell, home, false);
        let here = |body: Session| {
            put(
                &f,
                f.me,
                false,
                Session {
                    workspace: home,
                    terminal: shell,
                    ..body
                },
            )
        };
        let dated = here(unsettled(&f));
        let undated = here(Session {
            since: None,
            ..unsettled(&f)
        });
        let settled = here(ended(&f));
        let ids = [dated, undated, settled];

        assert_eq!(deleted_after_a_pass(&f, ids).await, [false; 3]);

        terminal(&f, shell, home, true);
        assert_eq!(deleted_after_a_pass(&f, ids).await, [false; 3]);

        workspace(&f, home, true);
        assert_eq!(deleted_after_a_pass(&f, ids).await, [true, true, false]);
        let kept = f.record(settled).unwrap().body;
        assert_eq!(kept.conversation.as_deref(), Some("conv-a"));
    }

    #[tokio::test]
    async fn an_unreadable_workspace_keeps_its_session_and_does_not_block_the_next() {
        let f = Fixture::new("[]").await;
        let [unreadable, archived] = [(); 2].map(|()| {
            let home = WorkspaceId::random();
            workspace(&f, home, true);
            put(
                &f,
                f.me,
                false,
                Session {
                    workspace: home,
                    ..unsettled(&f)
                },
            )
        });
        spoil_the_workspace(&f, f.record(unreadable).unwrap().body.workspace);

        let deleted = deleted_after_a_pass(&f, [unreadable, archived]).await;

        assert_eq!(deleted, [false, true]);
    }

    #[tokio::test]
    async fn its_profile_and_folder_go_with_it_and_another_machines_session_is_untouched() {
        let f = Fixture::new("[]").await;
        let codex = Session {
            provider: Provider::Codex,
            account: Some(SessionAccount {
                identity: IdentityKey::new("org", "a@example.com"),
                directory: f.home.path().to_string_lossy().into_owned(),
            }),
            ..unsettled(&f)
        };
        let agy = Session {
            provider: Provider::Antigravity,
            ..unsettled(&f)
        };
        let theirs = Session {
            id: SessionId::random(),
            ..codex.clone()
        };
        let [profile, their_profile] =
            [&codex, &theirs].map(|body| super::codex::profile_path(f.home.path(), body.id));
        for path in [&profile, &their_profile] {
            std::fs::write(path, "").unwrap();
        }
        let folder = super::super::antigravity::folder(f.data.path(), agy.id);
        std::fs::create_dir_all(&folder).unwrap();
        let codex = put(&f, f.me, false, codex);
        let agy = put(&f, f.me, false, agy);
        let theirs = put(&f, MachineId::random(), false, theirs);

        let deleted = deleted_after_a_pass(&f, [codex, agy, theirs]).await;

        assert_eq!(deleted, [true, true, false]);
        assert!(!profile.exists());
        assert!(!folder.exists());
        assert!(their_profile.exists());
    }
}

mod start_on_an_account {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::AccountId;

    use super::*;

    pub(super) const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000004";
    pub(super) const SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: CLAUDE_CONFIG_DIR
- print_env: ANTHROPIC_BASE_URL
- print_args
- print_env: DONE_PRINTING
- wait_input
";

    pub(super) fn signed_in(email: &str) -> String {
        format!(
            r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","subscriptionType":"max"}}"#
        )
    }

    pub(super) struct Held {
        pub(super) asked: PathBuf,
        pub(super) default: PathBuf,
    }

    pub(super) fn held_login(f: &mut Fixture, gateway_url: Option<&str>) -> Held {
        let asked = f.data.path().join("auth-asked");
        let default = f.data.path().join("default-login");
        std::fs::create_dir_all(&default).unwrap();
        let claude = f.data.path().join("claude.sh");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in *\"auth status --json\")\n\
                   at=\"${{CLAUDE_CONFIG_DIR:-{default}}}\"\n\
                   echo \"$at\" >> '{asked}'\n\
                   if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
                   printf '%s' '{{\"loggedIn\": false}}'; exit 1 ;;\n\
                 esac\n\
                 exec '{agent}' \"$@\"\n",
                default = default.display(),
                asked = asked.display(),
                agent = fake_agent().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config {
            claude: vec![
                claude.to_string_lossy().into_owned(),
                "--script".into(),
                f.data
                    .path()
                    .join("script.yaml")
                    .to_string_lossy()
                    .into_owned(),
            ],
            gateway_url: gateway_url.map(str::to_owned),
            ..f.sessions.inner.config.clone()
        };
        f.sessions = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            config,
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        f.sessions
            .login()
            .hold(f.me, f.store.clone(), Some(default.clone()));
        Held { asked, default }
    }

    pub(super) fn account(f: &Fixture, email: &str, status: AccountStatus) -> AccountRecord {
        let id = AccountId::random();
        let directory = f.data.path().join("accounts").join(id.to_string());
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("status.json"), signed_in(email)).unwrap();
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: f.me,
            provider: Provider::Claude,
            identity: IdentityKey::new(ORG, email),
            email: email.into(),
            plan: Plan::default(),
            directory: directory.display().to_string(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(record.clone()))
            .unwrap();
        record
    }

    pub(super) fn key(f: &Fixture, kind: AccountKind, status: AccountStatus) -> AccountRecord {
        let record = account(f, "Team key", status);
        let key = AccountRecord {
            kind,
            identity: IdentityKey::new("key", &record.id.to_string()),
            ..record
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(key.clone()))
            .unwrap();
        f.secrets
            .set(&format!("provider-key:{}", key.id), "a-stored-key")
            .unwrap();
        key
    }

    pub(super) async fn chosen(
        f: &Fixture,
        choice: StartChoice,
    ) -> Result<SessionId, SessionError> {
        f.sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &choice,
            )
            .await
    }

    pub(super) async fn seen(f: &Fixture, id: SessionId) -> String {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, |seen| {
            seen.contains("DONE_PRINTING")
        })
        .await
    }

    fn effort(seen: &str) -> Option<String> {
        let args: Vec<&str> = seen
            .lines()
            .filter_map(|l| l.trim_end().strip_prefix("ARG="))
            .collect();
        let at = args.iter().position(|a| *a == "--effort")?;
        args.get(at + 1).map(|a| (*a).to_owned())
    }

    fn trusted(json: &Path, worktree: &Path) -> bool {
        let Ok(text) = std::fs::read_to_string(json) else {
            return false;
        };
        let state: serde_json::Value = serde_json::from_str(&text).unwrap();
        state["projects"][worktree.to_string_lossy().as_ref()]["hasTrustDialogAccepted"]
            == serde_json::Value::Bool(true)
    }

    #[tokio::test]
    async fn an_account_start_sets_its_directory_as_claude_config_dir_and_trusts_the_worktree_there()
     {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        assert!(
            seen.contains(&format!("CLAUDE_CONFIG_DIR={}", record.directory)),
            "{seen}"
        );
        assert_eq!(
            std::fs::read_to_string(&held.asked).unwrap().trim(),
            record.directory
        );
        let worktree = std::fs::canonicalize(f.worktree.path()).unwrap();
        let there = Path::new(&record.directory).join(".claude.json");
        assert!(
            trusted(&there, &worktree) || trusted(&there, f.worktree.path()),
            "{}",
            std::fs::read_to_string(&there).unwrap_or_default()
        );
    }

    #[tokio::test]
    async fn a_default_login_start_sets_no_claude_config_dir() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
        let worktree = std::fs::canonicalize(f.worktree.path()).unwrap();
        assert!(
            trusted(&f.claude_json(), &worktree) || trusted(&f.claude_json(), f.worktree.path())
        );
    }

    #[tokio::test]
    async fn a_manual_start_with_an_effort_passes_it_as_effort() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(
            &f,
            StartChoice {
                effort: Some("high".into()),
                ..StartChoice::default()
            },
        )
        .await
        .unwrap();

        let seen = seen(&f, id).await;
        assert!(effort(&seen) == Some("high".into()), "{seen}");
    }

    #[tokio::test]
    async fn a_manual_start_without_an_effort_passes_none() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        assert_eq!(effort(&seen), None, "{seen}");
    }

    #[tokio::test]
    async fn a_gateway_machine_is_unchanged_it_checks_no_account_and_sets_no_directory() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
        account(&f, "a@example.com", AccountStatus::SignedOut);

        let id = chosen(
            &f,
            StartChoice {
                account: Some(IdentityKey::new(ORG, "a@example.com")),
                effort: Some("low".into()),
                ..StartChoice::default()
            },
        )
        .await
        .unwrap();

        let seen = seen(&f, id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
        assert!(
            seen.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:9/gateway"),
            "{seen}"
        );
        assert!(effort(&seen) == Some("low".into()), "{seen}");
        assert!(!held.asked.exists(), "auth status was asked");
    }

    #[tokio::test]
    async fn a_refused_start_says_why_moves_to_no_other_account_and_leaves_nothing() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let first = account(&f, "a@example.com", AccountStatus::AtLimit);
        let second = account(&f, "b@example.com", AccountStatus::Ready);
        {
            let mut store = f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings
                .accounts
                .providers
                .entry(Provider::Claude)
                .or_default()
                .order = vec![first.identity.clone(), second.identity.clone()];
            store.apply_settings(settings).unwrap();
        }

        let error = chosen(&f, StartChoice::default()).await.unwrap_err();

        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, "account_at_limit");
        assert!(
            said.starts_with("a@example.com hit its usage limit on "),
            "{said}"
        );
        assert_eq!(session_records(&f.store, f.me), 0);
        assert!(
            !held.asked.exists()
                || !std::fs::read_to_string(&held.asked)
                    .unwrap()
                    .contains(&second.directory)
        );
        let left: usize = ["sessions", "terminals"]
            .iter()
            .map(|dir| {
                std::fs::read_dir(f.data.path().join(dir))
                    .map(|dir| dir.flatten().count())
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(left, 0);
    }

    fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut owed = vec![dir.to_path_buf()];
        while let Some(dir) = owed.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => owed.push(path),
                    Ok(kind) if kind.is_file() => found.push(path),
                    _ => {}
                }
            }
        }
        found
    }

    #[tokio::test]
    async fn the_accounts_token_reaches_no_session_file_record_or_log_line() {
        let logged = Logged::everywhere();
        let token = format!("sk-ant-oat01-fixture-{}", uuid::Uuid::new_v4());
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let credentials = Path::new(&record.directory).join(".credentials.json");
        std::fs::write(
            &credentials,
            format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}"}}}}"#),
        )
        .unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();
        seen(&f, id).await;

        let accounts = f.data.path().join("accounts");
        for file in files_under(f.data.path()) {
            if file.starts_with(&accounts) {
                continue;
            }
            let bytes = std::fs::read(&file).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(&token),
                "{} holds the token",
                file.display()
            );
        }
        let records = f.store.lock().unwrap().accounts().unwrap();
        assert!(!format!("{records:?}").contains(&token));
        assert!(!format!("{:?}", f.record(id)).contains(&token));
        assert!(!logged.text().contains(&token));
    }
}

mod start_on_a_key {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, IdentityKey, Provider,
    };
    use foundry_proto::settings::ProviderAccounts;

    use crate::secrets::GATEWAY_URL;

    use super::start_on_an_account::{Held, ORG, SCRIPT, chosen, held_login, key, seen, signed_in};
    use super::*;

    const KINDS: [AccountKind; 2] = [AccountKind::ApiKey, AccountKind::Endpoint];

    fn default_answers(held: &Held, text: &str) {
        std::fs::write(held.default.join("status.json"), text).unwrap();
    }

    fn checks(held: &Held) -> String {
        std::fs::read_to_string(&held.asked).unwrap_or_default()
    }

    fn only_the_default_asked(held: &Held) {
        let checks = checks(held);
        let default = held.default.display().to_string();
        assert!(!checks.is_empty());
        assert!(checks.lines().all(|dir| dir == default), "{checks}");
    }

    fn changed(f: &Fixture, change: impl FnOnce(&mut ProviderAccounts)) {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        change(
            settings
                .accounts
                .providers
                .entry(Provider::Claude)
                .or_default(),
        );
        store.apply_settings(settings).unwrap();
    }

    async fn starts_on(f: &Fixture, account: Option<&AccountRecord>) {
        let id = chosen(f, StartChoice::default()).await.unwrap();
        let seen = seen(f, id).await;
        let there = account.map_or_else(
            || "CLAUDE_CONFIG_DIR unset".to_owned(),
            |record| format!("CLAUDE_CONFIG_DIR={}", record.directory),
        );
        assert!(seen.contains(&there), "{there} is not in {seen}");
    }

    async fn refused(f: &Fixture) -> (&'static str, String) {
        let before = session_records(&f.store, f.me);
        let error = chosen(f, StartChoice::default()).await.unwrap_err();
        assert_eq!(session_records(&f.store, f.me), before);
        match error {
            SessionError::Account { reason, said } => (reason, said),
            other => panic!("not an account refusal: {other}"),
        }
    }

    #[tokio::test]
    async fn an_unpicked_start_asks_for_a_default_login_with_no_record_and_uses_it_not_the_key() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        default_answers(&held, &signed_in("d@example.com"));

        starts_on(&f, None).await;

        only_the_default_asked(&held);
        let found = f.store.lock().unwrap().accounts().unwrap();
        assert!(
            found
                .iter()
                .any(|record| record.default_login && record.email == "d@example.com"),
            "{found:?}"
        );
    }

    #[tokio::test]
    async fn an_unpicked_start_uses_the_key_when_nobody_is_signed_in_and_checks_no_key() {
        for kind in KINDS {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            let key = key(&f, kind, AccountStatus::Ready);

            starts_on(&f, Some(&key)).await;

            only_the_default_asked(&held);
        }
    }

    #[tokio::test]
    async fn an_unpicked_start_uses_the_key_when_the_login_it_finds_is_disabled_or_removed() {
        for removed in [false, true] {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
            default_answers(&held, &signed_in("d@example.com"));
            let login = IdentityKey::new(ORG, "d@example.com");
            changed(&f, |accounts| {
                if removed {
                    accounts.removed.insert(login);
                } else {
                    accounts.disabled.insert(login);
                }
            });

            starts_on(&f, Some(&key)).await;
        }
    }

    #[tokio::test]
    async fn an_unpicked_start_runs_on_a_sign_in_with_no_identity_and_not_on_the_key() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        default_answers(&held, r#"{"loggedIn":true,"authMethod":"oauth_token"}"#);

        starts_on(&f, None).await;
    }

    #[tokio::test]
    async fn an_unpicked_start_whose_login_check_did_not_run_is_refused_and_not_put_on_the_key() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        default_answers(&held, "not json");

        assert_eq!(
            refused(&f).await,
            (
                "no_account",
                "No Claude account is signed in on this machine.".to_owned()
            )
        );
        only_the_default_asked(&held);
    }

    #[tokio::test]
    async fn an_unpicked_start_just_after_the_gateway_is_cleared_uses_the_login_not_the_key() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        default_answers(&held, &signed_in("d@example.com"));
        f.secrets
            .set(GATEWAY_URL, "http://stored.test/gateway")
            .unwrap();
        starts_on(&f, None).await;
        assert_eq!(checks(&held), "");

        f.secrets.set(GATEWAY_URL, "").unwrap();
        starts_on(&f, None).await;

        only_the_default_asked(&held);
    }

    #[tokio::test]
    async fn an_unpicked_start_beside_the_machines_own_login_uses_the_key_once_the_order_does() {
        for key_first in [true, false] {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            default_answers(&held, &signed_in("d@example.com"));
            let key = if key_first {
                let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
                f.sessions.login().round().await;
                key
            } else {
                starts_on(&f, None).await;
                key(&f, AccountKind::ApiKey, AccountStatus::Ready)
            };

            starts_on(&f, None).await;

            changed(&f, |accounts| accounts.order = vec![key.identity.clone()]);
            starts_on(&f, Some(&key)).await;
            assert!(!checks(&held).contains(&key.directory));
        }
    }

    #[tokio::test]
    async fn an_unpicked_start_on_a_failed_key_is_refused_in_the_specs_words() {
        for kind in KINDS {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            key(&f, kind, AccountStatus::Failed);

            assert_eq!(
                refused(&f).await,
                (
                    "account_turn_failed",
                    "Team key has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.".to_owned()
                )
            );
            only_the_default_asked(&held);
        }
    }
}

mod resume_on_its_account {
    use std::time::{SystemTime, UNIX_EPOCH};

    use foundry_proto::factory::{
        AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
    };
    use foundry_proto::ids::TerminalId;
    use foundry_proto::record::SessionAccount;

    use super::start_on_an_account::{
        Held, ORG, SCRIPT, account, chosen, held_login, seen, signed_in,
    };
    use super::*;

    fn now_ms() -> u64 {
        u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    }

    pub(super) fn bound(identity: &IdentityKey, directory: &str) -> Option<SessionAccount> {
        Some(SessionAccount {
            identity: identity.clone(),
            directory: directory.to_owned(),
        })
    }

    pub(super) fn settled(f: &Fixture, account: Option<SessionAccount>) -> SessionId {
        let transcript = f.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let body = Session {
            provider: Provider::Claude,
            id: SessionId::random(),
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "old-model".into(),
            ran_model: None,
            state: SessionState::Finished,
            name: Some("kept".into()),
            since: Some(now_ms()),
            folder: Some(f.worktree.path().to_string_lossy().into_owned()),
            conversation: Some("conv-a".into()),
            transcript: Some(transcript.to_string_lossy().into_owned()),
            resumed_from: None,
            account,
            run: None,
            origin: None,
            director_thread: false,
            cut_off: false,
        };
        let id = body.id;
        let mut store = f.store.lock().unwrap();
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body,
        };
        store.apply(&AnyRecord::Session(record), f.me).unwrap();
        id
    }

    pub(super) async fn resumed(f: &Fixture, old: SessionId) -> Result<Unsettled, SessionError> {
        let worktree = f.worktree.path().to_path_buf();
        f.sessions
            .unsettle(old, no_restore, |resume| async move {
                f.sessions.start_resumed(&worktree, &resume).await
            })
            .await
    }

    async fn no_restore(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    pub(super) fn replacement(f: &Fixture, old: SessionId) -> Option<Record<Session>> {
        f.store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .find(|r| r.body.resumed_from == Some(old))
    }

    fn put_first(f: &Fixture, identity: &IdentityKey) {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .order = vec![identity.clone()];
        store.apply_settings(settings).unwrap();
    }

    pub(super) fn asked(held: &Held) -> String {
        std::fs::read_to_string(&held.asked).unwrap_or_default()
    }

    #[tokio::test]
    async fn a_start_on_an_account_records_its_identity_and_directory() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        assert_eq!(
            f.record(id).unwrap().body.account,
            bound(&record.identity, &record.directory)
        );
    }

    #[tokio::test]
    async fn a_default_login_start_records_the_default_location_and_sets_no_directory() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        assert_eq!(
            f.record(id).unwrap().body.account,
            bound(
                &IdentityKey::new(ORG, "d@example.com"),
                &held.default.display().to_string()
            )
        );
        let seen = seen(&f, id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    }

    #[tokio::test]
    async fn a_gateway_start_records_no_account() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        assert_eq!(f.record(id).unwrap().body.account, None);
    }

    #[tokio::test]
    async fn a_resume_runs_on_the_recorded_directory_whatever_the_order_now_picks() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let first = account(&f, "a@example.com", AccountStatus::Ready);
        let other = account(&f, "b@example.com", AccountStatus::Ready);
        put_first(&f, &other.identity);
        let old = settled(&f, bound(&first.identity, &first.directory));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap();
        assert_eq!(new.body.account, bound(&first.identity, &first.directory));
        let seen = seen(&f, new.body.id).await;
        assert!(
            seen.contains(&format!("CLAUDE_CONFIG_DIR={}", first.directory)),
            "{seen}"
        );
        assert!(asked(&held).contains(&first.directory));
        assert!(!asked(&held).contains(&other.directory));
    }

    mod on_a_key {
        use foundry_proto::factory::AccountKind;

        use super::super::start_on_an_account::key;
        use super::*;

        #[tokio::test]
        async fn a_resume_on_a_key_runs_there_whatever_its_status_and_checks_nothing() {
            for (kind, status) in [
                (AccountKind::ApiKey, AccountStatus::Ready),
                (AccountKind::ApiKey, AccountStatus::Failed),
                (AccountKind::ApiKey, AccountStatus::AtLimit),
                (AccountKind::Endpoint, AccountStatus::Failed),
            ] {
                let mut f = Fixture::new(SCRIPT).await;
                let held = held_login(&mut f, None);
                let key = key(&f, kind, status);
                let old = settled(&f, bound(&key.identity, &key.directory));

                let outcome = resumed(&f, old).await;

                assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
                let new = replacement(&f, old).unwrap();
                assert_eq!(new.body.account, bound(&key.identity, &key.directory));
                let seen = seen(&f, new.body.id).await;
                assert!(
                    seen.contains(&format!("CLAUDE_CONFIG_DIR={}", key.directory)),
                    "{seen}"
                );
                assert_eq!(asked(&held), "", "{kind:?} {status:?}");
                assert_eq!(stored(&f, &key), key);
            }
        }
    }

    #[tokio::test]
    async fn a_resume_on_the_default_location_sets_no_directory() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
        let identity = IdentityKey::new(ORG, "d@example.com");
        let default = held.default.display().to_string();
        let old = settled(&f, bound(&identity, &default));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap();
        assert_eq!(new.body.account, bound(&identity, &default));
        let seen = seen(&f, new.body.id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    }

    mod skills_hub {
        use super::super::skills_hub::{args, hub_in, rules, stage_of, trusted};
        use super::*;

        fn hub_at_home(f: &Fixture) -> (tempfile::TempDir, PathBuf) {
            let home = tempfile::tempdir().unwrap();
            let hub = hub_in(home.path());
            f.sessions
                .inner
                .git_home
                .set(home.path().to_path_buf())
                .unwrap();
            (home, hub)
        }

        #[tokio::test]
        async fn a_resume_on_another_account_gets_the_stage_trusted_there_and_the_hub_rules() {
            let mut f = Fixture::new(SCRIPT).await;
            held_login(&mut f, None);
            let record = account(&f, "a@example.com", AccountStatus::Ready);
            let (_home, hub) = hub_at_home(&f);
            let old = settled(&f, bound(&record.identity, &record.directory));

            let outcome = resumed(&f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&f, old).unwrap().body.id;
            let args = args(&seen(&f, new).await);
            let at = args.iter().position(|a| a == "--add-dir").unwrap();
            let stage = stage_of(&f);
            assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
            assert!(trusted(
                &Path::new(&record.directory).join(".claude.json"),
                &stage
            ));
            assert!(
                rules(&f, new, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
                "{:?}",
                rules(&f, new, "deny")
            );
            assert!(rules(&f, new, "allow").contains(&format!("Read(/{}/**)", stage.display())));
        }

        #[tokio::test]
        async fn a_resume_on_the_default_account_gets_no_stage_but_keeps_the_hub_rules() {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
            let identity = IdentityKey::new(ORG, "d@example.com");
            let (_home, hub) = hub_at_home(&f);
            let old = settled(&f, bound(&identity, &held.default.display().to_string()));

            let outcome = resumed(&f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&f, old).unwrap().body.id;
            let seen = seen(&f, new).await;
            assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
            assert!(!trusted(&f.claude_json(), &stage_of(&f)));
            assert!(
                rules(&f, new, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
                "{:?}",
                rules(&f, new, "deny")
            );
        }
    }

    #[tokio::test]
    async fn a_resume_whose_directory_is_gone_is_refused_naming_the_email_and_machine() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        account(&f, "b@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        std::fs::remove_dir_all(&record.directory).unwrap();

        let error = resumed(&f, old).await.unwrap_err();

        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, "account_gone");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert_eq!(replacement(&f, old), None);
        assert!(!f.record(old).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_resume_whose_directory_now_holds_another_identity_is_refused_naming_the_email_and_machine()
     {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        std::fs::write(
            Path::new(&record.directory).join("status.json"),
            signed_in("b@example.com"),
        )
        .unwrap();

        let error = resumed(&f, old).await.unwrap_err();

        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, "account_changed");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert!(!said.contains("b@example.com"), "{said}");
        assert_eq!(replacement(&f, old), None);
        assert!(asked(&held).contains(&record.directory));
    }

    #[tokio::test]
    async fn a_resume_refusal_names_the_machine_by_its_listed_name() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        {
            let mut store = f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines.push(Machine {
                id: f.me,
                name: "studio".into(),
                address: String::new(),
                key: foundry_proto::hex::Hex::default(),
            });
            store.apply_settings(settings).unwrap();
        }
        let old = settled(&f, bound(&record.identity, &record.directory));
        std::fs::remove_dir_all(&record.directory).unwrap();

        let error = resumed(&f, old).await.unwrap_err();

        let SessionError::Account { said, .. } = error else {
            panic!("{error:?}");
        };
        assert!(said.contains(" on studio"), "{said}");
    }

    #[tokio::test]
    async fn a_session_with_no_recorded_account_resumes_as_today() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
        let other = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, None);

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap();
        assert_eq!(new.body.account, None);
        let seen = seen(&f, new.body.id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
        assert!(!asked(&held).contains(&other.directory));
    }

    pub(super) fn bar(f: &Fixture, identity: &IdentityKey, removed: bool) {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        let held = settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default();
        if removed {
            held.removed.insert(identity.clone());
        } else {
            held.disabled.insert(identity.clone());
        }
        store.apply_settings(settings).unwrap();
    }

    fn stored(f: &Fixture, record: &AccountRecord) -> AccountRecord {
        f.store
            .lock()
            .unwrap()
            .accounts()
            .unwrap()
            .into_iter()
            .find(|held| held.id == record.id)
            .unwrap()
    }

    pub(super) async fn refused(f: &Fixture, old: SessionId) -> (&'static str, String) {
        let error = resumed(f, old).await.unwrap_err();
        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(replacement(f, old), None);
        assert!(!f.record(old).unwrap().deleted);
        (reason, said)
    }

    #[tokio::test]
    async fn a_resume_on_a_disabled_account_is_refused_naming_the_email_and_machine() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        bar(&f, &record.identity, false);

        let (reason, said) = refused(&f, old).await;

        assert_eq!(reason, "account_disabled");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert!(!asked(&held).contains(&record.directory));
    }

    #[tokio::test]
    async fn a_resume_on_a_removed_account_is_refused_naming_the_email_and_machine() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        bar(&f, &record.identity, true);

        let (reason, said) = refused(&f, old).await;

        assert_eq!(reason, "account_removed");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert!(!asked(&held).contains(&record.directory));
    }

    #[tokio::test]
    async fn a_resume_whose_directory_no_live_account_holds_is_refused_as_removed() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        f.store
            .lock()
            .unwrap()
            .write_own_factory(
                f.me,
                FactoryBody::Account(AccountRecord {
                    removed: true,
                    ..record.clone()
                }),
            )
            .unwrap();

        let (reason, said) = refused(&f, old).await;

        assert_eq!(reason, "account_removed");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(!asked(&held).contains(&record.directory));
    }

    #[tokio::test]
    async fn a_resume_whose_directory_is_signed_out_is_refused_and_marks_the_account_signed_out() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        std::fs::remove_file(Path::new(&record.directory).join("status.json")).unwrap();

        let (reason, said) = refused(&f, old).await;

        assert_eq!(reason, "account_signed_out");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert!(asked(&held).contains(&record.directory));
        assert_eq!(stored(&f, &record).status, AccountStatus::SignedOut);
    }

    #[tokio::test]
    async fn a_resume_whose_check_cannot_be_read_is_refused_and_leaves_the_status_as_it_was() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));
        std::fs::write(
            Path::new(&record.directory).join("status.json"),
            r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
        )
        .unwrap();

        let (reason, said) = refused(&f, old).await;

        assert_eq!(reason, "account_failed");
        assert!(said.starts_with("a@example.com "), "{said}");
        assert!(said.contains(" on this machine"), "{said}");
        assert!(asked(&held).contains(&record.directory));
        assert_eq!(stored(&f, &record), record);
    }

    #[tokio::test]
    async fn a_gateway_resume_of_a_session_bound_to_an_account_records_no_account() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, bound(&record.identity, &record.directory));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap();
        assert_eq!(new.body.account, None);
        let seen = seen(&f, new.body.id).await;
        assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
        assert!(!asked(&held).contains(&record.directory));
    }

    #[tokio::test]
    async fn a_session_with_no_recorded_account_is_refused_as_today_when_logged_out() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);
        let old = settled(&f, None);

        let error = resumed(&f, old).await.unwrap_err();

        assert!(matches!(error, SessionError::Refused(_)), "{error:?}");
        assert_eq!(replacement(&f, old), None);
    }
}

mod codex_sessions {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider, RunId,
    };
    use foundry_proto::ids::{AccountId, TerminalId};
    use foundry_proto::record::SessionAccount;

    use super::at_limit_from_its_hooks::served;
    use super::start_on_an_account::{held_login, seen};
    use super::*;
    use crate::accounts::{key_name, url_name};

    pub(super) const SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: CODEX_HOME
- print_env: FOUNDRY_PROVIDER_KEY
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: CLAUDE_CONFIG_DIR
- first_prompt
- print_args
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";
    const ACCOUNT: &str = "0b6f1a52-7c1d-4b7e-9a3c-2f1f9f0f6a11";
    const SECRET: &str = "sk-marker-codex-52ab90";
    pub(super) const STATUS_FILE: &str = "fake-auth-status.json";
    const PROFILE: &str = "model_reasoning_effort = \"high\"\n";

    struct Codex {
        f: Fixture,
        home: TempDir,
        workspace: WorkspaceId,
    }

    impl Codex {
        async fn new() -> Self {
            Self::acting(SCRIPT).await
        }

        async fn acting(script: &str) -> Self {
            let mut f = Fixture::new(script).await;
            held_login(&mut f, None);
            f.sessions
                .login()
                .set_codex(f.sessions.inner.config.codex.clone());
            served(&mut f).await;
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join(STATUS_FILE), r#"{"loggedIn":true}"#).unwrap();
            let codex = Codex {
                f,
                home,
                workspace: WorkspaceId::random(),
            };
            codex.hold(None);
            codex
        }

        fn account(&self, key: Option<&codex::Key>) -> SessionAccount {
            let identity = if key.is_some() {
                IdentityKey::new("key", ACCOUNT)
            } else {
                IdentityKey::new("org", "a@example.com")
            };
            SessionAccount {
                identity,
                directory: self.home.path().to_string_lossy().into_owned(),
            }
        }

        fn hold(&self, key: Option<&codex::Key>) {
            let id: AccountId = AccountId(ACCOUNT.parse().unwrap());
            let SessionAccount {
                identity,
                directory,
            } = self.account(key);
            let record = AccountRecord {
                kind: match key {
                    None => AccountKind::Subscription,
                    Some(codex::Key { base_url: None, .. }) => AccountKind::ApiKey,
                    Some(_) => AccountKind::Endpoint,
                },
                id,
                owner: self.f.me,
                provider: Provider::Codex,
                identity,
                email: "a@example.com".into(),
                plan: Plan::default(),
                directory,
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            };
            self.f
                .store
                .lock()
                .unwrap()
                .write_own_factory(self.f.me, FactoryBody::Account(record))
                .unwrap();
            if let Some(key) = key {
                let secrets = &self.f.secrets;
                secrets.set(&key_name(id), &key.value).unwrap();
                if let Some(url) = &key.base_url {
                    secrets.set(&url_name(id), url).unwrap();
                }
            }
        }

        async fn start_in(
            &self,
            worktree: &Path,
            prompt: Option<&str>,
            key: Option<&codex::Key>,
            effort: Option<&str>,
        ) -> Result<SessionId, SessionError> {
            self.hold(key);
            let choice = StartChoice {
                provider: Provider::Codex,
                account: Some(self.account(key).identity),
                effort: effort.map(str::to_owned),
                ..StartChoice::default()
            };
            self.f
                .sessions
                .start_chosen(self.workspace, worktree, MODEL, prompt, &choice)
                .await
        }

        async fn start_as(
            &self,
            prompt: Option<&str>,
            key: Option<codex::Key>,
        ) -> Result<SessionId, SessionError> {
            self.start_in(self.f.worktree.path(), prompt, key.as_ref(), Some("high"))
                .await
        }

        async fn start(&self) -> SessionId {
            self.start_as(None, None).await.unwrap()
        }

        fn profile(&self, id: SessionId) -> PathBuf {
            self.home.path().join(format!("foundry-{id}.config.toml"))
        }

        fn table(&self, id: SessionId) -> toml::Table {
            std::fs::read_to_string(self.profile(id))
                .unwrap()
                .parse()
                .unwrap()
        }

        fn profiles(&self) -> usize {
            std::fs::read_dir(self.home.path())
                .unwrap()
                .filter(|entry| {
                    let name = entry.as_ref().unwrap().file_name();
                    name.to_string_lossy().starts_with("foundry-")
                })
                .count()
        }

        async fn settled(&self, key: Option<codex::Key>) -> SessionId {
            let id = self.start_as(Some("fix it"), key).await.unwrap();
            seen(&self.f, id).await;
            until("the conversation to be recorded", || {
                self.f.record(id).unwrap().body.conversation.is_some()
            })
            .await;
            self.f.enter(id).await;
            self.f.until_state(id, SessionState::Finished).await;
            until("the session's files to go", || self.f.files_gone(id)).await;
            id
        }

        fn rewrite(&self, id: SessionId, change: impl FnOnce(&mut Session)) {
            let mut store = self.f.store.lock().unwrap();
            let mut body = store.session(id).unwrap().unwrap().body;
            change(&mut body);
            let me = self.f.me;
            store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body,
                    })
                })
                .unwrap();
        }

        async fn resumed(&self, old: SessionId) -> Result<Unsettled, SessionError> {
            let worktree = self.f.worktree.path().to_path_buf();
            self.f
                .sessions
                .unsettle(old, no_restore, |resume| async move {
                    self.f.sessions.start_resumed(&worktree, &resume).await
                })
                .await
        }

        fn replacement(&self, old: SessionId) -> Session {
            super::resume_on_its_account::replacement(&self.f, old)
                .expect("a new session continues the old one")
                .body
        }

        fn command(&self, id: SessionId) -> String {
            super::key_accounts::command(&self.f, id)
        }

        fn held(&self, id: SessionId) -> Vec<String> {
            self.f.sessions.inner.live(id).unwrap().given.clone()
        }

        fn ended(&self) -> Session {
            Session {
                provider: Provider::Codex,
                account: Some(self.account(None)),
                ..super::unsettle::ended(&self.f)
            }
        }

        fn running_terminal(&self) -> TerminalId {
            let id = TerminalId::random();
            let owner = self.f.me;
            let write = |version| {
                AnyRecord::Terminal(Record {
                    owner,
                    version,
                    deleted: false,
                    body: Terminal {
                        id,
                        workspace: self.workspace,
                        state: TerminalState::Running,
                        exit_code: None,
                    },
                })
            };
            self.f.store.lock().unwrap().write_own(write).unwrap();
            id
        }

        fn ended_with_profile(&self, change: impl FnOnce(&mut Session)) -> (Session, Resume) {
            let mut body = self.ended();
            change(&mut body);
            super::unsettle::put(&self.f, self.f.me, false, body.clone());
            std::fs::write(self.profile(body.id), PROFILE).unwrap();
            let resume = Resume {
                workspace: body.workspace,
                model: body.model.clone(),
                from: body.id,
                name: body.name.clone(),
                folder: body.folder.clone(),
                conversation: body.conversation.clone().unwrap(),
                transcript: None,
                account: body.account.clone(),
                provider: body.provider,
            };
            (body, resume)
        }

        fn assert_left_alone(&self, old: &Session) {
            assert_eq!(session_records(&self.f.store, self.f.me), 1);
            assert_eq!(&self.f.record(old.id).unwrap().body, old);
            let profile = std::fs::read_to_string(self.profile(old.id)).unwrap();
            assert_eq!(profile, PROFILE);
            assert_eq!(self.profiles(), 1);
            assert!(lock(&self.f.sessions.inner.live).is_empty());
        }
    }

    async fn no_restore(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    fn key(base_url: Option<&str>) -> codex::Key {
        codex::Key {
            value: SECRET.into(),
            base_url: base_url.map(str::to_owned),
        }
    }

    fn args(seen: &str) -> Vec<&str> {
        seen.lines()
            .filter_map(|line| line.trim_end().strip_prefix("ARG="))
            .skip_while(|arg| *arg != "-p" && *arg != "resume")
            .collect()
    }

    mod builds {
        use foundry_proto::ids::ProjectId;

        use super::*;
        use crate::factory::messages::Message;
        use crate::sessions::factory::FactoryStart;

        const LOGIN: &str = "factory-bot";
        const TOKEN: &str = "ghp_madeUpBuildToken1234567890abcdEFGHij";
        const ROUNDS: &str = "
- hook: {event: SessionStart}
- print_cwd
- first_prompt
- print_args
- stop: {last_assistant_message: done}
- wait_prompt
- stop: {last_assistant_message: done again}
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";

        fn builder(c: &Codex) {
            c.hold(Some(&key(None)));
            c.f.secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
            let skill = c.f.home.path().join(".claude/skills/factory-build");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: factory-build\ndescription: d\n---\n",
            )
            .unwrap();
            let hub = c.f.home.path().to_path_buf();
            c.f.sessions.inner.git_home.set(hub).unwrap();
        }

        fn start_for(project: ProjectId) -> FactoryStart {
            FactoryStart {
                project,
                login: LOGIN.into(),
                model: MODEL.into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: true,
                provider: Provider::Codex,
            }
        }

        fn brief(text: &str) -> Message {
            Message::new(
                "/factory-build acme/widgets#7 {body}".to_owned(),
                text.to_owned(),
            )
        }

        fn messages(c: &Codex, id: SessionId) -> PathBuf {
            let sessions = c.f.curl_file(id).parent().unwrap().canonicalize().unwrap();
            sessions.join(id.to_string()).join("messages")
        }

        fn holds(folder: &Path, text: &str) -> bool {
            std::fs::read_dir(folder).unwrap().any(|entry| {
                std::fs::read_to_string(entry.unwrap().path()).is_ok_and(|body| body == text)
            })
        }

        #[tokio::test]
        async fn one_run_starts_takes_a_feedback_round_and_resumes_on_codex() {
            let c = Codex::acting(ROUNDS).await;
            builder(&c);
            let project = ProjectId::random();
            let worktree = c.f.worktree.path().to_path_buf();

            let first =
                c.f.sessions
                    .start_factory(
                        c.workspace,
                        &worktree,
                        start_for(project),
                        brief("the issue"),
                    )
                    .await
                    .unwrap();
            until("the first turn to end", || {
                c.f.sessions.briefs()[&first].said.as_deref() == Some("done")
            })
            .await;
            c.f.until_state(first, SessionState::Idle).await;
            let body = c.f.record(first).unwrap().body;
            assert_eq!(body.provider, Provider::Codex);
            assert_eq!(body.model, MODEL);
            assert_eq!(body.account, Some(c.account(Some(&key(None)))));
            assert!(holds(&messages(&c, first), "the issue"));

            let feedback = Message::new("Read {body}".to_owned(), "the gate failed".to_owned());
            c.f.sessions
                .send_factory(first, feedback, None)
                .await
                .unwrap();
            let shown = seen(&c.f, first).await;
            assert!(holds(&messages(&c, first), "the gate failed"));
            assert!(shown.contains("PROMPT="), "{shown}");
            assert!(!shown.contains(TOKEN));

            until("the conversation to be recorded", || {
                c.f.record(first).unwrap().body.conversation.is_some()
            })
            .await;
            let ended = c.f.record(first).unwrap().body;
            c.f.enter(first).await;
            c.f.until_state(first, SessionState::Finished).await;
            until("the build's files to go", || c.f.files_gone(first)).await;

            let resume = Resume {
                workspace: c.workspace,
                model: MODEL.into(),
                from: first,
                name: None,
                folder: ended.folder.clone(),
                conversation: ended.conversation.clone().unwrap(),
                transcript: None,
                account: ended.account.clone(),
                provider: Provider::Codex,
            };
            let (second, _) =
                c.f.sessions
                    .start_factory_resumed(
                        &worktree,
                        &resume,
                        start_for(project),
                        brief("the second attempt"),
                        None,
                    )
                    .await
                    .unwrap();

            c.f.until_state(second, SessionState::Idle).await;
            let terminal = c.f.record(second).unwrap().body.terminal;
            let (snapshot, mut output) = c.f.terminals.attach(terminal).await.unwrap();
            let shown = read_until(&snapshot.bytes, &mut output, |seen| {
                seen.contains(&format!("ARG={}", resume.conversation)) && seen.contains("CWD=")
            })
            .await;
            let profile = format!("foundry-{second}");
            assert_eq!(
                args(&shown)[..8],
                [
                    "resume",
                    "-p",
                    &profile,
                    "-m",
                    MODEL,
                    "--no-daemon",
                    "--dangerously-bypass-hook-trust",
                    &resume.conversation,
                ]
            );
            let cwd = shown
                .lines()
                .find_map(|line| line.trim_end().strip_prefix("CWD="))
                .unwrap_or_else(|| panic!("{shown}"));
            assert_eq!(Path::new(cwd), messages(&c, second));
            assert!(holds(&messages(&c, second), "the second attempt"));
            assert_eq!(c.f.record(second).unwrap().body.account, ended.account);
            assert_eq!(c.f.sessions.is_factory(second), Some(project));
        }

        #[tokio::test]
        async fn a_live_builds_tool_calls_are_answered_with_an_allow_or_a_deny() {
            let c = Codex::new().await;
            builder(&c);
            let worktree = c.f.worktree.path().canonicalize().unwrap();
            let start = start_for(ProjectId::random());
            let id =
                c.f.sessions
                    .start_factory(c.workspace, &worktree, start, brief("the issue"))
                    .await
                    .unwrap();
            seen(&c.f, id).await;
            let tree = worktree.display();
            let ask = async |tool: &str, input: serde_json::Value| {
                let payload = serde_json::json!({
                    "hook_event_name": "PreToolUse",
                    "cwd": messages(&c, id),
                    "tool_name": tool,
                    "tool_input": input,
                });
                let (status, body) = codex_hooks::answer(&c.f, id, &payload).await;
                assert_eq!(status, StatusCode::OK, "{tool}");
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            };
            let patch = |name: &str| {
                let patch = format!("*** Begin Patch\n*** Add File: {name}\n+x\n*** End Patch");
                serde_json::json!({"command": patch})
            };

            let allow = claude::tool_allow(state::Hook::PreToolUse);
            let open = patch(&format!("{tree}/src/new.rs"));
            assert_eq!(ask("apply_patch", open).await, allow);
            let task = serde_json::json!({"message": "look"});
            assert_eq!(ask("collaborationspawn_agent", task).await, allow);
            for shut in [format!("{tree}/.codex/config.toml"), "notes.txt".to_owned()] {
                let answer = ask("apply_patch", patch(&shut)).await;
                let said = &answer["hookSpecificOutput"];
                assert_eq!(said["permissionDecision"], "deny", "{answer}");
                let reason = said["permissionDecisionReason"].as_str().unwrap();
                assert!(
                    reason.starts_with(&format!("{shut} is outside")),
                    "{reason}"
                );
            }
        }

        #[tokio::test]
        async fn a_build_is_never_paid_by_a_chatgpt_plan() {
            let c = Codex::new().await;
            builder(&c);
            c.hold(None);

            let refused =
                c.f.sessions
                    .start_factory(
                        c.workspace,
                        c.f.worktree.path(),
                        start_for(ProjectId::random()),
                        brief("the issue"),
                    )
                    .await
                    .unwrap_err();

            assert!(
                refused
                    .to_string()
                    .starts_with("Codex factory work needs an OpenAI API key or an endpoint on "),
                "{refused}"
            );
            assert_eq!(c.profiles(), 0);
            assert!(lock(&c.f.sessions.inner.live).is_empty());
        }
    }

    mod seats {
        use foundry_proto::ids::ProjectId;

        use foundry_proto::settings::CouncilLens;

        use super::*;
        use crate::factory::council::{FOLLOW_UP_LINE, SEAT_LINE};
        use crate::factory::messages::Message;
        use crate::sessions::factory::CouncilStart;

        const TOKENS_SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- first_prompt
- print_args
- print_env: DONE_PRINTING
- wait_input
- exit: 0
";

        fn assert_blank_github_tokens(seen: &str) {
            for line in ["GH_TOKEN=", "GITHUB_TOKEN="] {
                assert!(seen.lines().any(|l| l.trim_end() == line), "{line} {seen}");
            }
        }

        async fn start_seat(c: &Codex, first: Message) -> Result<SessionId, SessionError> {
            let start = CouncilStart {
                provider: Provider::Codex,
                project: ProjectId::random(),
                lens: CouncilLens::Correctness,
                model: MODEL.into(),
                effort: "high".into(),
            };
            c.f.sessions
                .start_council_session(c.workspace, c.f.worktree.path(), start, first)
                .await
        }

        fn brief() -> Message {
            Message::new(SEAT_LINE.to_owned(), "the brief".to_owned())
        }

        fn line_only() -> Message {
            Message {
                line: "review it".to_owned(),
                body: None,
            }
        }

        fn messages(c: &Codex, id: SessionId) -> PathBuf {
            let sessions = c.f.curl_file(id).parent().unwrap().canonicalize().unwrap();
            sessions.join(id.to_string()).join("messages")
        }

        fn bodies(folder: &Path) -> Vec<String> {
            std::fs::read_dir(folder)
                .unwrap()
                .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
                .collect()
        }

        #[tokio::test]
        async fn a_seat_starts_codex_on_its_model_with_the_path_of_its_brief() {
            let c = Codex::acting(TOKENS_SCRIPT).await;
            c.hold(Some(&key(None)));

            let id = start_seat(&c, brief()).await.unwrap();

            let seen = seen(&c.f, id).await;
            let args = args(&seen);
            let profile = format!("foundry-{id}");
            assert_eq!(
                args[..7],
                [
                    "-p",
                    &profile,
                    "-m",
                    MODEL,
                    "--no-daemon",
                    "--dangerously-bypass-hook-trust",
                    "--",
                ]
            );
            let folder = messages(&c, id);
            assert!(args[7].contains(&*folder.to_string_lossy()), "{args:?}");
            assert_eq!(bodies(&folder), ["the brief"]);
            assert_eq!(c.f.record(id).unwrap().body.provider, Provider::Codex);
            assert_blank_github_tokens(&seen);
        }

        #[tokio::test]
        async fn a_seats_profile_is_the_checked_one_with_its_own_paths() {
            let c = Codex::new().await;
            c.hold(Some(&key(None)));
            let skill = c.f.home.path().join(".claude/skills/release-check");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: release-check\ndescription: d\n---\n",
            )
            .unwrap();
            let _ =
                c.f.sessions
                    .inner
                    .git_home
                    .set(c.f.home.path().to_path_buf());

            let id = start_seat(&c, brief()).await.unwrap();

            let program = codex::program_folder(
                &c.f.sessions.inner.config.codex,
                std::env::var_os("PATH").as_deref(),
            )
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(c.profile(id)).unwrap(),
                codex::tests::seat_profile(
                    &c.f.worktree.path().canonicalize().unwrap(),
                    &messages(&c, id),
                    &program,
                    &c.f.curl_file(id),
                )
            );
            assert!(!crate::skills::folder(c.f.data.path(), id).exists());
        }

        #[tokio::test]
        async fn a_seat_runs_in_its_messages_folder_and_not_in_the_worktree() {
            let c = Codex::acting(
                "- hook: {event: SessionStart}\n- print_cwd\n- print_env: DONE_PRINTING\n- wait_input\n",
            )
            .await;
            c.hold(Some(&key(None)));

            let id = start_seat(&c, brief()).await.unwrap();

            let seen = seen(&c.f, id).await;
            let cwd = seen
                .lines()
                .find_map(|line| line.trim_end().strip_prefix("CWD="))
                .unwrap_or_else(|| panic!("{seen}"));
            assert_eq!(Path::new(cwd), messages(&c, id));
        }

        #[tokio::test]
        async fn a_message_to_a_seat_names_its_file_by_the_folder_its_profile_names() {
            let c = Codex::acting(
                "- hook: {event: SessionStart}\n- sleep_ms: 50\n- first_prompt\n- sleep_ms: 100\n- stop: {last_assistant_message: done}\n- wait_prompt\n- print_env: DONE_PRINTING\n- wait_input\n",
            )
            .await;
            c.hold(Some(&key(None)));
            let link = c.f.curl_file(SessionId::random());
            let link = link.parent().unwrap();
            let real = c.f.data.path().join("real-sessions");
            if link.exists() {
                std::fs::rename(link, &real).unwrap();
            } else {
                std::fs::create_dir(&real).unwrap();
            }
            std::os::unix::fs::symlink(&real, link).unwrap();
            let id = start_seat(&c, brief()).await.unwrap();
            until("the seat's first turn to finish", || {
                let turn = c.f.store.lock().unwrap().session_turn(id).unwrap();
                turn.is_some_and(|t| t.turn == 1 && t.prompts == 1)
                    && c.f.state(id) == Some(SessionState::Idle)
            })
            .await;

            let next = Message::new(FOLLOW_UP_LINE.to_owned(), "the second turn".to_owned());
            let sent_after = c.f.sessions.send_factory(id, next, None).await.unwrap();
            assert_eq!(sent_after, 1, "sent before the first prompt was taken");

            let folder = messages(&c, id);
            assert!(folder.starts_with(real.canonicalize().unwrap()));
            let sent = std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|file| std::fs::read_to_string(file).unwrap() == "the second turn")
                .unwrap();
            let seen = seen(&c.f, id).await;
            let typed = seen
                .lines()
                .filter_map(|line| line.trim_end().split_once("PROMPT="))
                .map(|(_, prompt)| serde_json::from_str::<String>(prompt).unwrap())
                .next_back()
                .unwrap();
            assert_eq!(
                typed,
                FOLLOW_UP_LINE.replace("{body}", &sent.to_string_lossy())
            );
        }

        #[tokio::test]
        async fn a_seat_with_no_message_still_has_its_folder_to_start_in() {
            let c = Codex::new().await;
            c.hold(Some(&key(None)));

            let id = start_seat(&c, line_only()).await.unwrap();

            let folder = messages(&c, id);
            assert!(folder.is_dir());
            assert!(bodies(&folder).is_empty());
            let trusted = c.table(id)["projects"].as_table().unwrap().clone();
            assert_eq!(
                trusted.keys().collect::<Vec<_>>(),
                [&*folder.to_string_lossy()]
            );
        }

        #[tokio::test]
        async fn a_seat_is_never_paid_by_a_chatgpt_plan() {
            let c = Codex::new().await;

            let refused = start_seat(&c, brief()).await.unwrap_err();

            assert!(
                refused
                    .to_string()
                    .starts_with("Codex factory work needs an OpenAI API key or an endpoint on "),
                "{refused}"
            );
            assert_eq!(c.profiles(), 0);
            assert!(lock(&c.f.sessions.inner.live).is_empty());
        }

        #[tokio::test]
        async fn a_seats_tool_hooks_are_not_counted_as_refused_reads() {
            let c = Codex::new().await;
            c.hold(Some(&key(None)));
            let id = start_seat(&c, brief()).await.unwrap();
            seen(&c.f, id).await;

            let body = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cat /etc/passwd"}}"#;
            assert!(loopback_hook(&c.f, id, body).await.is_success());

            assert_eq!(c.f.sessions.seat_reads_refused(id), 0);
        }

        fn stand(c: &Codex) -> ProjectId {
            let project = ProjectId::random();
            let owner = c.f.me;
            let write = |version| {
                AnyRecord::Workspace(Record {
                    owner,
                    version,
                    deleted: false,
                    body: Workspace {
                        id: c.workspace,
                        project,
                        name: "w".into(),
                        branch: "feature".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
            };
            c.f.store.lock().unwrap().write_own(write).unwrap();
            project
        }

        async fn ended_seat(c: &Codex) -> SessionId {
            c.hold(Some(&key(None)));
            let id = start_seat(c, brief()).await.unwrap();
            seen(&c.f, id).await;
            until("the conversation to be recorded", || {
                c.f.record(id).unwrap().body.conversation.is_some()
            })
            .await;
            c.f.enter(id).await;
            c.f.until_state(id, SessionState::Finished).await;
            until("the seat's files to go", || c.f.files_gone(id)).await;
            c.rewrite(id, |body| body.transcript = None);
            id
        }

        fn assert_is_a_seat(c: &Codex, id: SessionId, project: ProjectId) {
            let folder = messages(c, id);
            assert!(folder.is_dir());
            assert!(bodies(&folder).is_empty());
            let program = codex::program_folder(
                &c.f.sessions.inner.config.codex,
                std::env::var_os("PATH").as_deref(),
            )
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(c.profile(id)).unwrap(),
                codex::tests::seat_profile(
                    &c.f.worktree.path().canonicalize().unwrap(),
                    &folder,
                    &program,
                    &c.f.curl_file(id),
                )
            );
            assert!(!crate::skills::folder(c.f.data.path(), id).exists());
            assert!(c.f.sessions.is_gate_session(id));
            assert_eq!(c.f.sessions.is_factory(id), Some(project));
            assert!(lock(&c.f.sessions.inner.factory).seats.contains_key(&id));
        }

        #[tokio::test]
        async fn a_resumed_seat_is_a_seat_again_in_its_new_sessions_own_folder() {
            let c = Codex::acting(TOKENS_SCRIPT).await;
            let project = stand(&c);
            let old = ended_seat(&c).await;
            let before = c.f.record(old).unwrap().body;
            assert!(before.folder.is_some(), "{before:?}");

            let outcome = c.resumed(old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = c.replacement(old);
            assert_eq!(new.provider, Provider::Codex);
            assert_eq!(new.account, before.account);
            let seen = seen(&c.f, new.id).await;
            let profile = format!("foundry-{}", new.id);
            assert_eq!(
                args(&seen),
                [
                    "resume",
                    "-p",
                    &profile,
                    "-m",
                    MODEL,
                    "--no-daemon",
                    "--dangerously-bypass-hook-trust",
                    &before.conversation.unwrap(),
                ]
            );
            assert_ne!(messages(&c, new.id), messages(&c, old));
            assert_is_a_seat(&c, new.id, project);
            assert_blank_github_tokens(&seen);
        }

        #[tokio::test]
        async fn a_seat_is_resumed_after_its_workspaces_factory_sessions_were_ended() {
            let c = Codex::new().await;
            let project = stand(&c);
            let old = ended_seat(&c).await;
            c.f.sessions.end_factory(c.workspace).await.unwrap();
            assert_eq!(c.f.sessions.factory_ends(c.workspace), 1);

            let outcome = c.resumed(old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            assert_is_a_seat(&c, c.replacement(old).id, project);
        }

        #[tokio::test]
        async fn a_seat_whose_old_folder_is_swept_is_resumed_as_a_seat() {
            let c = Codex::new().await;
            let project = stand(&c);
            let old = ended_seat(&c).await;
            std::fs::remove_dir_all(messages(&c, old).parent().unwrap()).unwrap();

            let outcome = c.resumed(old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            assert_is_a_seat(&c, c.replacement(old).id, project);
        }

        #[tokio::test]
        async fn a_resumed_seat_runs_in_its_new_messages_folder() {
            let c = Codex::acting(
                "- hook: {event: SessionStart}\n- first_prompt\n- print_cwd\n- print_env: DONE_PRINTING\n- wait_input\n- exit: 0\n",
            )
            .await;
            stand(&c);
            let old = ended_seat(&c).await;

            let outcome = c.resumed(old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = c.replacement(old).id;
            let seen = seen(&c.f, new).await;
            let cwd = seen
                .lines()
                .find_map(|line| line.trim_end().strip_prefix("CWD="))
                .unwrap_or_else(|| panic!("{seen}"));
            assert_eq!(Path::new(cwd), messages(&c, new));
        }

        fn mark(c: &Codex, id: SessionId) {
            let sessions = c.f.curl_file(id).parent().unwrap().to_path_buf();
            let folder = sessions.join(id.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            let project = ProjectId::random().to_string();
            std::fs::write(folder.join(crate::sessions::factory::MARK), project).unwrap();
        }

        #[tokio::test]
        async fn a_seat_whose_workspace_has_no_record_is_not_resumed_as_a_persons_session() {
            let c = Codex::new().await;
            let (old, resume) = c.ended_with_profile(|_| ());
            mark(&c, old.id);

            let refused =
                c.f.sessions
                    .start_resumed(c.f.worktree.path(), &resume)
                    .await;

            assert!(
                matches!(refused, Err(SessionError::Refused(_))),
                "{refused:?}"
            );
            c.assert_left_alone(&old);
        }

        #[tokio::test]
        async fn a_seat_is_not_resumed_when_a_netrc_entry_holds_a_github_login() {
            let c = Codex::new().await;
            stand(&c);
            let (old, resume) = c.ended_with_profile(|_| ());
            mark(&c, old.id);
            let home = c.f.home.path().to_path_buf();
            std::fs::write(
                home.join(".netrc"),
                format!("machine github.com login x password {SECRET}\n"),
            )
            .unwrap();
            c.f.sessions.inner.git_home.set(home).unwrap();

            let refused =
                c.f.sessions
                    .start_resumed(c.f.worktree.path(), &resume)
                    .await;

            assert!(
                matches!(refused, Err(SessionError::GitSetup(_))),
                "{refused:?}"
            );
            let said = format!("{refused:?}");
            assert!(said.contains(".netrc"), "{said}");
            assert!(!said.contains(SECRET), "{said}");
            c.assert_left_alone(&old);
        }

        #[tokio::test]
        async fn a_seat_whose_profile_is_gone_is_not_resumed_as_a_persons_session() {
            let c = Codex::new().await;
            stand(&c);
            let (old, resume) = c.ended_with_profile(|_| ());
            mark(&c, old.id);
            std::fs::remove_file(c.profile(old.id)).unwrap();

            let refused =
                c.f.sessions
                    .start_resumed(c.f.worktree.path(), &resume)
                    .await;

            assert!(
                matches!(refused, Err(SessionError::Refused(_))),
                "{refused:?}"
            );
            assert_eq!(c.profiles(), 0);
            assert_eq!(c.f.record(old.id).unwrap().body, old);
            assert!(lock(&c.f.sessions.inner.live).is_empty());
        }
    }

    #[tokio::test]
    async fn a_start_runs_codex_on_its_account_and_records_what_it_is() {
        let c = Codex::new().await;

        let id = c.start_as(Some("  review\n"), None).await.unwrap();

        let seen = seen(&c.f, id).await;
        let profile = format!("foundry-{id}");
        assert_eq!(
            args(&seen),
            [
                "-p",
                &profile,
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
                "--",
                "review",
            ]
        );
        let home = c.home.path().display();
        assert!(seen.contains(&format!("CODEX_HOME={home}")), "{seen}");
        for name in [
            "FOUNDRY_PROVIDER_KEY",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
        ] {
            assert!(seen.contains(&format!("{name} unset")), "{name}: {seen}");
        }
        let body = c.f.record(id).unwrap().body;
        assert_eq!(body.provider, Provider::Codex);
        assert_eq!(body.workspace, c.workspace);
        assert_eq!(body.account, Some(c.account(None)));
        assert!(
            c.command(id)
                .starts_with("/usr/bin/env -u OPENAI_API_KEY -u CODEX_API_KEY "),
            "{}",
            c.command(id)
        );
    }

    #[tokio::test]
    async fn its_hooks_reach_the_daemon_and_name_its_conversation() {
        let c = Codex::new().await;

        let id = c.start_as(Some("fix it"), None).await.unwrap();

        c.f.until_state(id, SessionState::Working).await;
        until("the conversation to be recorded", || {
            c.f.record(id).unwrap().body.conversation.is_some()
        })
        .await;
    }

    #[tokio::test]
    async fn a_start_leaves_claudes_own_files_alone() {
        let c = Codex::new().await;

        let id = c.start().await;

        assert!(!c.f.settings_file(id).exists());
        assert!(!c.f.claude_json().exists());
        let own = std::env::var_os("HOME").map(PathBuf::from).unwrap();
        let name = format!("foundry-{id}.config.toml");
        assert!(!own.join(".codex").join(name).exists());
    }

    #[tokio::test]
    async fn the_profile_trusts_the_resolved_worktree_and_no_other_folder() {
        let c = Codex::new().await;
        let link = c.f.data.path().join("link");
        std::os::unix::fs::symlink(c.f.worktree.path(), &link).unwrap();

        let id = c.start_in(&link, None, None, None).await.unwrap();

        let table = c.table(id);
        let resolved = c.f.worktree.path().canonicalize().unwrap();
        let mut trusted = toml::Table::new();
        trusted.insert("trust_level".into(), "trusted".into());
        let mut projects = toml::Table::new();
        projects.insert(resolved.to_string_lossy().into_owned(), trusted.into());
        assert_eq!(table["projects"], projects.into());
        assert!(!table.contains_key("model_reasoning_effort"));
    }

    #[tokio::test]
    async fn the_profile_is_private_and_holds_the_effort_and_the_sessions_hooks() {
        let c = Codex::new().await;

        let id = c.start().await;

        let mode = std::fs::metadata(c.profile(id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let table = c.table(id);
        assert_eq!(table["model_reasoning_effort"].as_str(), Some("high"));
        assert_eq!(table["approval_policy"].as_str(), Some("never"));
        assert_eq!(table["sandbox_mode"].as_str(), Some("danger-full-access"));
        let stop = table["hooks"]["Stop"][0]["hooks"][0]["command"].as_str();
        assert!(
            stop.unwrap()
                .contains(&*c.f.curl_file(id).to_string_lossy())
        );
    }

    #[tokio::test]
    async fn the_instructions_are_the_lessons_of_the_machines_skills() {
        let c = Codex::new().await;
        let skill = c.f.home.path().join(".claude/skills/release-check");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: release-check\ndescription: d\n---\n",
        )
        .unwrap();
        let home = c.f.home.path().to_path_buf();
        let _ = c.f.sessions.inner.git_home.set(home);

        let id = c.start().await;

        let folder = crate::skills::folder(c.f.data.path(), id);
        let wanted = crate::lessons::lessons_prompt(&folder.canonicalize().unwrap());
        assert_eq!(
            c.table(id)["developer_instructions"].as_str(),
            Some(wanted.as_str())
        );
        let seen = seen(&c.f, id).await;
        assert!(!args(&seen).contains(&"--add-dir"), "{seen}");
    }

    #[tokio::test]
    async fn a_long_first_message_is_read_from_a_private_file() {
        let c = Codex::new().await;

        let id = c.start_as(Some("one\ntwo"), None).await.unwrap();

        let seen = seen(&c.f, id).await;
        let last = *args(&seen).last().unwrap();
        let file = last
            .strip_prefix("Read the file ")
            .and_then(|rest| rest.strip_suffix(" and follow it."))
            .unwrap_or_else(|| panic!("{seen}"));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "one\ntwo");
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(seen.matches("PROMPT=").count(), 1, "{seen}");
    }

    #[tokio::test]
    async fn a_key_is_in_the_environment_and_the_given_file_only() {
        for (url, base_url) in [
            (None, "https://api.openai.com/v1"),
            (Some("https://own.example/v1"), "https://own.example/v1"),
        ] {
            let c = Codex::new().await;

            let id = c.start_as(Some("fix it"), Some(key(url))).await.unwrap();

            let seen = seen(&c.f, id).await;
            assert!(
                seen.contains(&format!("FOUNDRY_PROVIDER_KEY={SECRET}")),
                "{seen}"
            );
            let given = std::fs::read_to_string(c.f.given_file(id)).unwrap();
            assert!(given.contains(SECRET), "{given}");
            assert!(!given.contains(&c.f.key));
            let profile = std::fs::read_to_string(c.profile(id)).unwrap();
            assert!(!profile.contains(SECRET));
            assert!(!c.command(id).contains(SECRET));
            let table = c.table(id);
            assert_eq!(table["model_provider"].as_str(), Some("foundry"));
            assert_eq!(
                table["model_providers"]["foundry"]["base_url"].as_str(),
                Some(base_url)
            );
            let record = c.f.record(id).unwrap().body;
            assert!(!serde_json::to_string(&record).unwrap().contains(SECRET));
        }
    }

    #[tokio::test]
    async fn a_key_is_hidden_from_the_start_and_after_a_restart() {
        let c = Codex::new().await;
        let id = c.start_as(None, Some(key(None))).await.unwrap();
        assert_eq!(c.held(id), [SECRET]);
        assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
        let account = AccountId(ACCOUNT.parse().unwrap());
        c.f.inner.remove(&key_name(account)).unwrap();
        assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
        c.f.sessions.inner.live.lock().unwrap().remove(&id);
        c.f.secrets.release(&id.to_string());
        assert!(!c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));

        c.f.sessions.adopt().await;

        assert_eq!(c.held(id), [SECRET]);
        assert!(c.f.secrets.hidden().unwrap().contains(&SECRET.to_owned()));
    }

    #[tokio::test]
    async fn a_start_whose_profile_cannot_be_written_never_runs_codex() {
        let c = Codex::new().await;
        std::fs::set_permissions(c.home.path(), std::fs::Permissions::from_mode(0o500)).unwrap();

        let refused = c.start_as(None, Some(key(None))).await;

        std::fs::set_permissions(c.home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let said = refused.unwrap_err().to_string();
        assert!(said.contains("config.toml"), "{said}");
        assert!(!said.contains(SECRET));
        assert_eq!(session_records(&c.f.store, c.f.me), 0);
        let left = std::fs::read_dir(c.f.data.path().join("sessions"))
            .unwrap()
            .count();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn a_start_whose_profile_is_gone_at_the_launch_never_runs_codex() {
        let c = Arc::new(Codex::new().await);
        let held = c.f.sessions.inner.launch_gate.lock().await;
        let started = tokio::spawn({
            let c = c.clone();
            async move { c.start_as(None, None).await }
        });
        until("the profile to be written", || c.profiles() == 1).await;
        for entry in std::fs::read_dir(c.home.path()).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }

        drop(held);

        let said = started.await.unwrap().unwrap_err().to_string();
        assert!(said.contains("config.toml"), "{said}");
        assert_eq!(session_records(&c.f.store, c.f.me), 0);
        assert!(lock(&c.f.sessions.inner.live).is_empty());
    }

    #[tokio::test]
    async fn a_start_that_fails_at_the_launch_leaves_no_profile() {
        let c = Arc::new(Codex::new().await);
        let held = c.f.sessions.inner.launch_gate.lock().await;
        let started = tokio::spawn({
            let c = c.clone();
            async move { c.start_as(None, None).await }
        });
        until("the profile to be written", || c.profiles() == 1).await;
        std::fs::remove_dir_all(c.f.worktree.path()).unwrap();

        drop(held);

        started.await.unwrap().unwrap_err();
        assert_eq!(c.profiles(), 0);
    }

    #[tokio::test]
    async fn the_profile_outlives_its_session_and_goes_when_the_session_is_forgotten() {
        let c = Codex::new().await;

        let id = c.settled(None).await;

        assert!(c.profile(id).exists());
        let forgot = c.f.sessions.forget_settled(id).await.unwrap();
        assert_eq!(forgot, Forgot::Done);
        assert!(!c.profile(id).exists());
    }

    #[tokio::test]
    async fn the_profile_stays_while_its_settled_record_is_only_cleared() {
        let c = Codex::new().await;
        let id = c.settled(None).await;
        let missing = c.f.data.path().join("gone.jsonl");
        c.rewrite(id, |body| {
            body.transcript = Some(missing.to_string_lossy().into_owned());
        });

        let outcome = c.resumed(id).await;

        assert!(matches!(outcome, Ok(Unsettled::Gone)), "{outcome:?}");
        let record = c.f.record(id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.conversation, None);
        assert!(c.profile(id).exists());
    }

    #[tokio::test]
    async fn the_profile_outlives_a_session_that_had_no_conversation() {
        let c = Codex::new().await;
        let id = c.start().await;
        seen(&c.f, id).await;
        assert!(c.profile(id).exists());

        c.f.enter(id).await;

        c.f.until_state(id, SessionState::Finished).await;
        until("the session's files to go", || c.f.files_gone(id)).await;
        let record = c.f.record(id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.conversation, None);
        assert!(c.profile(id).exists());
    }

    #[tokio::test]
    async fn a_restarted_daemon_removes_only_the_profiles_with_no_record() {
        let c = Codex::new().await;
        let account = c.f.data.path().join("accounts").join("one");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(c.f.data.path().join("accounts").join("a file"), "").unwrap();
        let write = |name: String| {
            let path = account.join(name);
            std::fs::write(&path, PROFILE).unwrap();
            path
        };
        let of = |id: SessionId| write(format!("foundry-{id}.config.toml"));
        let kept = c.ended();
        let forgotten = c.ended();
        let unprompted = Session {
            conversation: None,
            ..c.ended()
        };
        let [starting, idle] = [SessionState::Starting, SessionState::Idle].map(|state| Session {
            conversation: None,
            state,
            terminal: c.running_terminal(),
            ..c.ended()
        });
        let removed = [of(SessionId::random()), of(forgotten.id)];
        let left = [
            of(kept.id),
            of(unprompted.id),
            of(starting.id),
            of(idle.id),
            write("config.toml".into()),
            write("foundry-mine.config.toml".into()),
            write(format!("{}.config.toml", SessionId::random())),
        ];
        super::unsettle::put(&c.f, c.f.me, true, forgotten);
        for body in [kept, unprompted, starting, idle] {
            super::unsettle::put(&c.f, c.f.me, false, body);
        }

        c.f.sessions.adopt().await;

        for path in removed {
            assert!(!path.exists(), "{} is left", path.display());
        }
        for path in left {
            assert!(path.exists(), "{} is gone", path.display());
        }
    }

    #[tokio::test]
    async fn a_restarted_daemon_keeps_the_profile_of_a_session_it_cannot_read() {
        let c = Codex::new().await;
        let account = c.f.data.path().join("accounts").join("one");
        std::fs::create_dir_all(&account).unwrap();
        let [unread, orphan] = [(); 2].map(|()| {
            let id = SessionId::random();
            let path = account.join(format!("foundry-{id}.config.toml"));
            std::fs::write(&path, PROFILE).unwrap();
            (id, path)
        });
        super::unsettle::put(
            &c.f,
            c.f.me,
            false,
            Session {
                id: unread.0,
                ..c.ended()
            },
        );
        let db = rusqlite::Connection::open(c.f.data.path().join("foundry.db")).unwrap();
        let spoilt = db
            .execute(
                "UPDATE records SET record = json_set(record, '$.body.state', 'a-newer-builds') \
                 WHERE kind = 'session' AND id = ?1",
                [unread.0.to_string()],
            )
            .unwrap();
        assert_eq!(spoilt, 1);

        c.f.sessions.adopt().await;

        assert!(unread.1.exists());
        assert!(!orphan.1.exists());
    }

    #[tokio::test]
    async fn a_started_session_reads_its_hooks_as_codexs_before_any_restart() {
        use super::codex_hooks::{INTERRUPT, PERMISSION, PROMPT, SESSION_END, payload, post};

        let c = Codex::new().await;
        let id = c.start().await;
        seen(&c.f, id).await;

        for (fixture, state) in [
            (PROMPT, SessionState::Working),
            (PERMISSION, SessionState::WaitingForYou),
            (INTERRUPT, SessionState::Idle),
            (SESSION_END, SessionState::Idle),
        ] {
            assert_eq!(post(&c.f, id, &payload(fixture)).await, state, "{fixture}");
        }
    }

    #[tokio::test]
    async fn the_profile_goes_when_its_settled_record_expires() {
        let c = Codex::new().await;
        let id = c.settled(None).await;
        let terminal = c.f.record(id).unwrap().body.terminal;
        c.f.terminals.close(terminal).await.unwrap();
        c.f.sessions.expire_settled().await;
        assert!(c.profile(id).exists());
        c.rewrite(id, |body| body.since = Some(1));

        c.f.sessions.expire_settled().await;

        assert!(c.f.record(id).unwrap().deleted);
        assert!(!c.profile(id).exists());
    }

    #[tokio::test]
    async fn a_resume_stays_on_codex_on_its_account_with_its_profile_written_again() {
        let c = Codex::new().await;
        let old = c.settled(None).await;
        c.rewrite(old, |body| body.transcript = None);
        let conversation = c.f.record(old).unwrap().body.conversation.unwrap();

        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = c.replacement(old);
        assert_eq!(new.provider, Provider::Codex);
        assert_eq!(new.account, Some(c.account(None)));
        let seen = seen(&c.f, new.id).await;
        let profile = format!("foundry-{}", new.id);
        assert_eq!(
            args(&seen),
            [
                "resume",
                "-p",
                &profile,
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
                &conversation,
            ]
        );
        assert_eq!(
            c.table(new.id)["model_reasoning_effort"].as_str(),
            Some("high")
        );
        assert!(!c.profile(old).exists());
    }

    mod unasked {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::units::EpochMs;

        use super::*;

        async fn assert_never_asks(c: &Codex, id: SessionId) {
            let table = c.table(id);
            assert_eq!(table["approval_policy"].as_str(), Some("never"));
            assert_eq!(table["sandbox_mode"].as_str(), Some("danger-full-access"));
            assert!(!table.contains_key("default_permissions"));
            let seen = seen(&c.f, id).await;
            assert!(
                seen.contains("ARG=--dangerously-bypass-hook-trust"),
                "{seen}"
            );
            assert!(!seen.contains("ARG=--sandbox"), "{seen}");
            assert!(
                !seen.contains("ARG=--dangerously-bypass-approvals-and-sandbox"),
                "{seen}"
            );
        }

        async fn assert_start_and_resume_never_ask(key: Option<codex::Key>) {
            let c = Codex::new().await;
            let old = c.settled(key).await;
            assert_never_asks(&c, old).await;
            c.rewrite(old, |body| body.transcript = None);

            let outcome = c.resumed(old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            assert_never_asks(&c, c.replacement(old).id).await;
        }

        #[tokio::test]
        async fn a_start_and_a_resume_on_a_subscription_never_ask() {
            assert_start_and_resume_never_ask(None).await;
        }

        #[tokio::test]
        async fn a_start_and_a_resume_on_a_key_never_ask() {
            assert_start_and_resume_never_ask(Some(key(None))).await;
        }

        #[tokio::test]
        async fn a_start_and_a_resume_on_an_endpoint_never_ask() {
            assert_start_and_resume_never_ask(Some(key(Some("https://own.example/v1")))).await;
        }

        #[tokio::test]
        async fn a_start_from_a_schedule_is_refused_before_it_writes_a_profile() {
            let c = Codex::new().await;
            let choice = StartChoice {
                provider: Provider::Codex,
                account: Some(c.account(None).identity),
                origin: Some(Origin::Scheduled {
                    schedule: ScheduleId(uuid::Uuid::from_u128(0xc0de_c5e6)),
                    slot: EpochMs(1_766_400_000_000),
                }),
                ..StartChoice::default()
            };

            let refused =
                c.f.sessions
                    .start_chosen(c.workspace, c.f.worktree.path(), MODEL, None, &choice)
                    .await;

            match refused {
                Err(SessionError::Refused(why)) => {
                    assert_eq!(why, "A Codex session cannot start from a schedule.");
                }
                other => panic!("not refused: {other:?}"),
            }
            assert_eq!(c.profiles(), 0);
            assert_eq!(session_records(&c.f.store, c.f.me), 0);
        }
    }

    #[tokio::test]
    async fn a_key_sessions_resume_needs_its_key() {
        let c = Codex::new().await;
        let old = c.settled(Some(key(None))).await;
        c.rewrite(old, |body| body.transcript = None);

        let secret = key_name(AccountId(ACCOUNT.parse().unwrap()));
        c.f.inner.remove(&secret).unwrap();

        let refused = c.resumed(old).await;
        assert!(
            matches!(
                refused,
                Err(SessionError::Account {
                    reason: "account_removed",
                    ..
                })
            ),
            "{refused:?}"
        );
        assert_eq!(c.profiles(), 1);
        c.f.inner.set(&secret, SECRET).unwrap();
        let outcome = c.resumed(old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let seen = seen(&c.f, c.replacement(old).id).await;
        assert!(seen.contains(&format!("FOUNDRY_PROVIDER_KEY={SECRET}")));
    }

    #[tokio::test]
    async fn a_codex_session_with_no_account_is_not_resumed() {
        let c = Codex::new().await;
        let (old, resume) = c.ended_with_profile(|body| body.account = None);

        let refused =
            c.f.sessions
                .start_resumed(c.f.worktree.path(), &resume)
                .await;

        assert!(
            matches!(refused, Err(SessionError::Refused(_))),
            "{refused:?}"
        );
        c.assert_left_alone(&old);
    }

    #[tokio::test]
    async fn a_factory_resume_reads_the_provider_from_the_old_session() {
        let c = Codex::new().await;
        let old = c.settled(None).await;
        c.rewrite(old, |body| {
            body.transcript = None;
            body.run = Some(RunId::new("acme/web", 7, 1).unwrap());
        });
        let again = RunId::new("acme/web", 7, 2).unwrap();
        let given = Arc::new(Mutex::new(None));
        let kept = given.clone();

        let outcome =
            c.f.sessions
                .resume_factory(old, again, no_restore, |resume| async move {
                    *kept.lock().unwrap() = Some(resume.provider);
                    Err::<(SessionId, TerminalId), _>(SessionError::Ended)
                })
                .await;

        assert!(outcome.is_err());
        assert_eq!(*given.lock().unwrap(), Some(Provider::Codex));
    }

    #[tokio::test]
    async fn a_restarted_daemon_gives_a_codex_session_no_gateway_key() {
        let c = Codex::new().await;
        let id = c.start().await;
        std::fs::remove_file(c.f.given_file(id)).unwrap();
        c.f.sessions.inner.live.lock().unwrap().remove(&id);

        c.f.sessions.adopt().await;

        let given = std::fs::read_to_string(c.f.given_file(id)).unwrap_or_default();
        assert!(!given.contains(&c.f.key), "{given}");
        assert!(c.f.sessions.inner.live(id).is_some());
    }
}

mod codex_accounts {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
    };
    use foundry_proto::ids::AccountId;

    use super::at_limit_from_its_hooks::{held, served};
    use super::codex_hooks::STOP;
    use super::codex_sessions::{SCRIPT, STATUS_FILE};
    use super::key_accounts::{KEPT_OUT, command, repeating, turn_told};
    use super::resume_on_its_account::{asked, bound, refused, replacement, resumed, settled};
    use super::start_on_an_account::{Held, account, chosen, held_login, key, seen};
    use super::*;
    use crate::accounts::{Hidden, Keys, NewKey, key_name, url_name};
    use crate::test_log::Logged;

    const GATEWAY: &str = "http://127.0.0.1:9/gateway";
    const URL: &str = "https://endpoint-marker-7d20.example/v1";
    const KINDS: [AccountKind; 3] = [
        AccountKind::Subscription,
        AccountKind::ApiKey,
        AccountKind::Endpoint,
    ];

    pub(super) fn held_codex(f: &mut Fixture, gateway: Option<&str>) -> Held {
        let held = held_login(f, gateway);
        let codex = f.data.path().join("codex.sh");
        std::fs::write(
            &codex,
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in *\"login status\") echo \"$CODEX_HOME\" >> '{asked}' ;; esac\n\
                 exec '{agent}' codex --script '{script}' \"$@\"\n",
                asked = held.asked.display(),
                agent = fake_agent().display(),
                script = f.data.path().join("script.yaml").display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        f.sessions
            .login()
            .set_codex(vec![codex.to_string_lossy().into_owned()]);
        held
    }

    pub(super) fn codex(
        f: &Fixture,
        email: &str,
        kind: AccountKind,
        status: AccountStatus,
    ) -> AccountRecord {
        let record = if kind == AccountKind::Subscription {
            let record = account(f, email, status);
            let home = Path::new(&record.directory);
            std::fs::rename(home.join("status.json"), home.join(STATUS_FILE)).unwrap();
            record
        } else {
            key(f, kind, status)
        };
        let record = AccountRecord {
            provider: Provider::Codex,
            email: email.into(),
            ..record
        };
        if kind == AccountKind::Endpoint {
            f.secrets.set(&url_name(record.id), URL).unwrap();
        }
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(record.clone()))
            .unwrap();
        record
    }

    fn change(f: &Fixture, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        change(
            settings
                .accounts
                .providers
                .entry(Provider::Codex)
                .or_default(),
        );
        store.apply_settings(settings).unwrap();
    }

    fn put_first(f: &Fixture, record: &AccountRecord) {
        change(f, |held| held.order = vec![record.identity.clone()]);
    }

    fn bar(f: &Fixture, record: &AccountRecord, removed: bool) {
        change(f, |held| {
            if removed {
                held.removed.insert(record.identity.clone());
            } else {
                held.disabled.insert(record.identity.clone());
            }
        });
    }

    pub(super) fn on_codex(pick: Option<&AccountRecord>) -> StartChoice {
        StartChoice {
            provider: Provider::Codex,
            account: pick.map(|record| record.identity.clone()),
            ..StartChoice::default()
        }
    }

    pub(super) async fn runs_on(
        f: &Fixture,
        choice: StartChoice,
        record: &AccountRecord,
    ) -> SessionId {
        let id = chosen(f, choice).await.unwrap();
        let body = f.record(id).unwrap().body;
        assert_eq!(body.provider, Provider::Codex);
        assert_eq!(body.account, bound(&record.identity, &record.directory));
        id
    }

    pub(super) async fn refusal(f: &Fixture, choice: StartChoice) -> (&'static str, String) {
        let before = session_records(&f.store, f.me);
        let error = chosen(f, choice).await.unwrap_err();
        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(session_records(&f.store, f.me), before);
        (reason, said)
    }

    fn sign_out(record: &AccountRecord) {
        std::fs::remove_file(Path::new(&record.directory).join(STATUS_FILE)).unwrap();
    }

    fn settled_on(f: &Fixture, record: &AccountRecord) -> SessionId {
        let id = settled(f, bound(&record.identity, &record.directory));
        let mut store = f.store.lock().unwrap();
        let mut body = store.session(id).unwrap().unwrap().body;
        body.provider = Provider::Codex;
        store
            .write_own(|version| {
                AnyRecord::Session(Record {
                    owner: f.me,
                    version,
                    deleted: false,
                    body,
                })
            })
            .unwrap();
        id
    }

    fn profile(f: &Fixture, id: SessionId) -> String {
        let directory = f.record(id).unwrap().body.account.unwrap().directory;
        std::fs::read_to_string(Path::new(&directory).join(format!("foundry-{id}.config.toml")))
            .unwrap()
    }

    #[tokio::test]
    async fn a_gateway_serves_a_claude_start_and_never_a_codex_start_on_the_same_machine() {
        let either_agent = SCRIPT.replace("- first_prompt\n", "");
        let mut f = Fixture::new(&either_agent).await;
        held_codex(&mut f, Some(GATEWAY));
        account(&f, "a@example.com", AccountStatus::Ready);
        let record = codex(
            &f,
            "a@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );

        let claude = chosen(&f, StartChoice::default()).await.unwrap();
        let id = runs_on(&f, on_codex(None), &record).await;

        assert_eq!(f.record(claude).unwrap().body.provider, Provider::Claude);
        assert_eq!(f.record(claude).unwrap().body.account, None);
        let on_gateway = seen(&f, claude).await;
        assert!(
            on_gateway.contains(&format!("ANTHROPIC_BASE_URL={GATEWAY}")),
            "{on_gateway}"
        );
        let on_account = seen(&f, id).await;
        assert!(
            on_account.contains("ANTHROPIC_BASE_URL unset"),
            "{on_account}"
        );
        assert!(
            on_account.contains(&format!("CODEX_HOME={}", record.directory)),
            "{on_account}"
        );
        let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
        assert!(!given.contains(&f.key), "{given}");
    }

    #[tokio::test]
    async fn a_gateway_does_not_stand_in_for_a_missing_codex_account() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, Some(GATEWAY));

        let (reason, said) = refusal(&f, on_codex(None)).await;

        assert_eq!(reason, "no_account");
        assert_eq!(said, "No Codex account is on this machine.");
    }

    #[tokio::test]
    async fn with_only_claude_accounts_a_codex_start_says_no_codex_account_is_on_the_machine() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_codex(&mut f, None);
        std::fs::write(
            held.default.join("status.json"),
            super::start_on_an_account::signed_in("d@example.com"),
        )
        .unwrap();
        let claude = account(&f, "a@example.com", AccountStatus::Ready);

        for pick in [None, Some(&claude)] {
            let (reason, said) = refusal(&f, on_codex(pick)).await;

            assert_eq!(reason, "no_account");
            assert_eq!(said, "No Codex account is on this machine.");
        }
    }

    #[tokio::test]
    async fn the_picked_account_wins_over_the_first_in_the_order_for_every_kind() {
        for kind in KINDS {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, None);
            let first = codex(
                &f,
                "first@example.com",
                AccountKind::Subscription,
                AccountStatus::Ready,
            );
            let picked = codex(&f, "picked", kind, AccountStatus::Ready);
            put_first(&f, &first);

            runs_on(&f, on_codex(Some(&picked)), &picked).await;
        }
    }

    #[tokio::test]
    async fn the_first_in_the_codex_order_wins_and_a_sign_in_wins_when_none_is_in_it() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let by_key = codex(&f, "Key", AccountKind::ApiKey, AccountStatus::Ready);
        let signed = codex(
            &f,
            "s@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );

        runs_on(&f, on_codex(None), &signed).await;
        put_first(&f, &by_key);
        runs_on(&f, on_codex(None), &by_key).await;
    }

    #[tokio::test]
    async fn an_account_that_is_not_ready_refuses_the_start_and_the_next_is_not_used() {
        for (status, reason) in [
            (AccountStatus::Ready, "account_signed_out"),
            (AccountStatus::AtLimit, "account_at_limit"),
            (AccountStatus::Failed, "account_turn_failed"),
        ] {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, None);
            let kind = if status == AccountStatus::Failed {
                AccountKind::ApiKey
            } else {
                AccountKind::Subscription
            };
            let first = codex(&f, "first@example.com", kind, status);
            let next = codex(
                &f,
                "next@example.com",
                AccountKind::Subscription,
                AccountStatus::Ready,
            );
            put_first(&f, &first);
            if status == AccountStatus::Ready {
                sign_out(&first);
            }

            for pick in [None, Some(&first)] {
                let (said_reason, said) = refusal(&f, on_codex(pick)).await;

                assert_eq!(said_reason, reason);
                assert!(said.contains("first@example.com"), "{said}");
                assert!(!said.contains(&next.email), "{said}");
            }
        }
    }

    #[tokio::test]
    async fn try_again_starts_on_an_account_at_its_limit_or_failed() {
        for (kind, status) in [
            (AccountKind::Subscription, AccountStatus::AtLimit),
            (AccountKind::ApiKey, AccountStatus::AtLimit),
            (AccountKind::ApiKey, AccountStatus::Failed),
        ] {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, None);
            let record = codex(&f, "a@example.com", kind, status);
            let choice = StartChoice {
                try_again: true,
                ..on_codex(None)
            };

            runs_on(&f, choice, &record).await;
        }
    }

    #[tokio::test]
    async fn only_a_subscription_is_asked_for_its_sign_in() {
        for kind in KINDS {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_codex(&mut f, None);
            let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);

            runs_on(&f, on_codex(None), &record).await;
            let old = settled_on(&f, &record);
            resumed(&f, old).await.unwrap();

            let times = asked(&held)
                .lines()
                .filter(|line| *line == record.directory)
                .count();
            let expected = if kind == AccountKind::Subscription {
                2
            } else {
                0
            };
            assert_eq!(times, expected, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_picked_endpoint_runs_on_its_key_and_url_and_its_url_is_in_no_record_or_answer() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let record = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
        codex(
            &f,
            "s@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );

        let id = runs_on(&f, on_codex(Some(&record)), &record).await;

        let seen = seen(&f, id).await;
        assert!(seen.contains("FOUNDRY_PROVIDER_KEY=a-stored-key"), "{seen}");
        let table: toml::Table = profile(&f, id).parse().unwrap();
        assert_eq!(
            table["model_providers"]["foundry"]["base_url"].as_str(),
            Some(URL)
        );
        let mut told = vec![serde_json::to_string(&f.record(id).unwrap()).unwrap()];
        for removed in [false, true] {
            bar(&f, &record, removed);
            let (reason, said) = refusal(&f, on_codex(Some(&record))).await;
            assert_eq!(reason, "no_account");
            told.push(said);
        }
        let store = f.store.lock().unwrap();
        told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
        told.push(format!(
            "{:?} {:?}",
            store.accounts().unwrap(),
            store.settings().unwrap()
        ));
        for text in told {
            assert!(!text.contains(URL), "{text}");
        }
    }

    #[tokio::test]
    async fn an_endpoint_whose_url_is_gone_is_refused_and_never_sent_elsewhere() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let record = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
        let old = settled_on(&f, &record);
        f.inner.remove(&url_name(record.id)).unwrap();

        let (reason, said) = refusal(&f, on_codex(None)).await;

        assert_eq!(reason, "account_removed");
        assert!(said.contains("Own"), "{said}");
        assert_eq!(refused(&f, old).await.0, "account_removed");
    }

    #[tokio::test]
    async fn a_resume_stays_on_its_account_beside_a_first_account_and_a_gateway() {
        for kind in KINDS {
            for gateway in [None, Some(GATEWAY)] {
                let mut f = Fixture::new(SCRIPT).await;
                held_codex(&mut f, gateway);
                let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);
                let first = codex(
                    &f,
                    "first@example.com",
                    AccountKind::Subscription,
                    AccountStatus::Ready,
                );
                put_first(&f, &first);
                let old = settled_on(&f, &record);

                resumed(&f, old).await.unwrap();

                let new = replacement(&f, old).unwrap().body;
                assert_eq!(new.provider, Provider::Codex, "{kind:?}");
                assert_eq!(
                    new.account,
                    bound(&record.identity, &record.directory),
                    "{kind:?}"
                );
                let seen = seen(&f, new.id).await;
                assert!(
                    seen.contains(&format!("CODEX_HOME={}", record.directory)),
                    "{seen}"
                );
                assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
                assert!(seen.contains("ARG=resume"), "{seen}");
                assert!(seen.contains("ARG=conv-a"), "{seen}");
                let held = if kind == AccountKind::Subscription {
                    "FOUNDRY_PROVIDER_KEY unset"
                } else {
                    "FOUNDRY_PROVIDER_KEY=a-stored-key"
                };
                assert!(seen.contains(held), "{kind:?} {seen}");
                assert_eq!(
                    profile(&f, new.id).contains(URL),
                    kind == AccountKind::Endpoint
                );
            }
        }
    }

    #[tokio::test]
    async fn a_resume_is_refused_when_its_account_is_disabled_removed_or_its_folder_is_gone() {
        for kind in KINDS {
            for reason in ["account_disabled", "account_removed", "account_gone"] {
                let mut f = Fixture::new(SCRIPT).await;
                held_codex(&mut f, Some(GATEWAY));
                let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);
                codex(
                    &f,
                    "next@example.com",
                    AccountKind::Subscription,
                    AccountStatus::Ready,
                );
                let old = settled_on(&f, &record);
                match reason {
                    "account_gone" => std::fs::remove_dir_all(&record.directory).unwrap(),
                    _ => bar(&f, &record, reason == "account_removed"),
                }

                let (said_reason, said) = refused(&f, old).await;

                assert_eq!(said_reason, reason, "{kind:?}");
                assert!(said.contains("a@example.com"), "{kind:?} {said}");
            }
        }
    }

    #[tokio::test]
    async fn a_resume_is_not_refused_when_its_account_is_failed() {
        for kind in KINDS {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, None);
            let record = codex(&f, "a@example.com", kind, AccountStatus::Failed);
            let old = settled_on(&f, &record);

            let outcome = resumed(&f, old).await;

            assert!(outcome.is_ok(), "{kind:?} {outcome:?}");
            assert!(replacement(&f, old).is_some(), "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_claude_bar_on_the_same_identity_does_not_bar_a_codex_session() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let record = codex(
            &f,
            "a@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );
        super::resume_on_its_account::bar(&f, &record.identity, false);
        let old = settled_on(&f, &record);

        runs_on(&f, on_codex(Some(&record)), &record).await;
        assert!(resumed(&f, old).await.is_ok());
    }

    #[tokio::test]
    async fn a_completed_codex_turn_clears_its_key_and_no_claude_account_of_its_identity() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        served(&mut f).await;
        let key = codex(&f, "Work key", AccountKind::ApiKey, AccountStatus::Failed);
        let claude = AccountRecord {
            id: AccountId::random(),
            provider: Provider::Claude,
            status: AccountStatus::AtLimit,
            ..key.clone()
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(claude.clone()))
            .unwrap();
        let choice = StartChoice {
            try_again: true,
            ..on_codex(Some(&key))
        };
        let id = runs_on(&f, choice, &key).await;
        f.until_state(id, SessionState::Idle).await;
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        assert_eq!(post(f.url(id), Some(f.token(id)), STOP).await, 204);

        assert_eq!(held(&f, &key).status, AccountStatus::Ready);
        assert_eq!(held(&f, &claude), claude);
    }

    #[tokio::test]
    async fn a_start_on_a_provider_this_build_does_not_know_runs_nothing() {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);
        let choice = StartChoice {
            provider: Provider::Unknown,
            ..StartChoice::default()
        };

        let error = chosen(&f, choice).await.unwrap_err();

        assert!(matches!(error, SessionError::Refused(_)), "{error:?}");
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn a_codex_key_stored_used_and_removed_is_in_no_log_record_answer_trail_or_profile() {
        let logged = Logged::everywhere();
        let mut f = Fixture::new(&repeating(KEPT_OUT)).await;
        held_codex(&mut f, None);
        let keys = Arc::new(Keys::new(
            f.me,
            f.data.path(),
            f.store.clone(),
            f.secrets.clone(),
            crate::coordinator::codex_behind,
        ));
        f.sessions.login().set_keys(keys.clone());
        served(&mut f).await;
        let record = keys
            .add(NewKey {
                provider: Provider::Codex,
                identity: IdentityKey::new("key", "3d0c7b1e-52a4-4f0e-8a56-6f0b7c9d2e18"),
                label: "Work key".into(),
                key: Hidden::new(KEPT_OUT.to_owned()),
                url: Some(Hidden::new(URL.to_owned())),
            })
            .await
            .unwrap();
        assert_eq!(record.kind, AccountKind::Endpoint);
        assert_eq!(record.status, AccountStatus::Ready);

        let id = runs_on(&f, on_codex(Some(&record)), &record).await;
        f.until_state(id, SessionState::Idle).await;
        let run = profile(&f, id);
        assert!(run.contains(URL), "{run}");
        let mut told = vec![
            serde_json::to_string(&record).unwrap(),
            serde_json::to_string(&f.record(id).unwrap()).unwrap(),
            command(&f, id),
            turn_told(&f, id, "first").await,
        ];

        bar(&f, &record, true);
        f.sessions.login().removals().await;
        for name in [key_name(record.id), url_name(record.id)] {
            assert_eq!(f.inner.get(&name).unwrap(), None, "{name}");
        }
        told.push(turn_told(&f, id, "second").await);
        let old = settled_on(&f, &record);
        told.push(refused(&f, old).await.1);
        told.push(refusal(&f, on_codex(Some(&record))).await.1);
        {
            let store = f.store.lock().unwrap();
            told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
            told.push(format!(
                "{:?} {:?}",
                store.accounts().unwrap(),
                store.settings().unwrap()
            ));
        }
        told.push(logged.text());
        for text in told {
            assert!(!text.contains(KEPT_OUT), "{text}");
            assert!(!text.contains(URL), "{text}");
        }
        assert!(!run.contains(KEPT_OUT), "{run}");
    }
}

mod codex_failed_turn {
    use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus};
    use foundry_proto::ids::ProjectId;
    use serde_json::{Value, json};

    use super::at_limit_from_its_hooks::{held, served};
    use super::codex_accounts::{codex, held_codex, on_codex, refusal, runs_on};
    use super::codex_hooks::{
        INTERRUPT, MODEL_REQUEST_ENDED, PROMPT, STOP, answer, files_holding, payload, post, with,
    };
    use super::codex_sessions::SCRIPT;
    use super::*;
    use crate::sessions::brief::StepKind;
    use crate::sessions::factory::{Mark, MarkKind, MarkOwner, Seat};
    use crate::sessions::turns::TurnText;
    use crate::test_log::Logged;

    const BAD_KEY: &str = "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://127.0.0.1:9/v1/responses";
    const TOO_LONG: &str = "Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.";
    const LOST: &str = "Connection failed: error sending request";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Runs {
        Seat,
        Build,
        Manual,
    }

    fn mark(f: &Fixture, id: SessionId, runs: Runs) {
        let kind = match runs {
            Runs::Manual => return,
            Runs::Seat => None,
            Runs::Build => Some(MarkKind::Build),
        };
        let mut factory = lock(&f.sessions.inner.factory);
        factory.marks.insert(
            id,
            Mark {
                owner: MarkOwner::Project(ProjectId::random()),
                kind,
            },
        );
        if runs == Runs::Seat {
            let seat = Seat::new(f.worktree.path().to_owned());
            factory.seats.insert(id, seat);
        }
    }

    async fn on_a_key(runs: Runs, status: AccountStatus) -> (Fixture, SessionId, AccountRecord) {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        served(&mut f).await;
        let key = codex(&f, "Work key", AccountKind::ApiKey, status);
        let choice = StartChoice {
            try_again: true,
            ..on_codex(Some(&key))
        };
        let id = runs_on(&f, choice, &key).await;
        f.until_state(id, SessionState::Idle).await;
        mark(&f, id, runs);
        (f, id, key)
    }

    fn failed(error: &str) -> Value {
        let mut failed = with(MODEL_REQUEST_ENDED, "status", json!("failed"));
        failed["error"] = json!(error);
        failed["response_id"] = Value::Null;
        failed["token_usage"] = Value::Null;
        failed
    }

    fn lost(attempt: u64) -> Value {
        let mut lost = failed(LOST);
        lost["attempt_number"] = json!(attempt);
        lost
    }

    fn compaction_failed(error: &str) -> Value {
        let mut failed = failed(error);
        failed["kind"] = json!("foreground_compaction");
        failed
    }

    fn turns(f: &Fixture, id: SessionId) -> Option<(u64, u64)> {
        let turn = f.store.lock().unwrap().session_turn(id).unwrap();
        turn.map(|held| (held.turn, held.prompts))
    }

    async fn turn(f: &Fixture, id: SessionId, turn: u64) -> TurnText {
        f.sessions.turn_text(id, turn).await.unwrap()
    }

    fn failed_turn(api_error: &str) -> TurnText {
        TurnText {
            message: String::new(),
            question: None,
            api_error: Some(api_error.to_owned()),
        }
    }

    #[tokio::test]
    async fn a_failed_request_of_a_seat_or_a_build_is_its_failed_turn_and_no_later_stop_or_interrupt_writes_it_again()
     {
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
            assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);

            assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);

            let written = failed_turn("authentication_failed");
            assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
            assert_eq!(turn(&f, id, 1).await, written);
            assert_eq!(held(&f, &key).status, AccountStatus::Failed);

            for late in [payload(STOP), payload(INTERRUPT), lost(2)] {
                assert_eq!(post(&f, id, &late).await, SessionState::Idle);
                assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?} {late}");
                assert_eq!(turn(&f, id, 1).await, written);
                assert_eq!(held(&f, &key).status, AccountStatus::Failed);
            }

            assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
            let done = with(STOP, "last_assistant_message", json!("All done."));
            assert_eq!(post(&f, id, &done).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((2, 2)), "{runs:?}");
            let completed = turn(&f, id, 2).await;
            assert_eq!(completed.message, "All done.");
            assert_eq!(completed.api_error, None);
            assert_eq!(held(&f, &key).status, AccountStatus::Ready);
        }
    }

    #[tokio::test]
    async fn a_later_turn_whose_prompt_never_arrived_is_written_and_settles_its_account() {
        const LATER: &str = "01a29fb0-0000-7000-8000-000000000001";
        let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &failed(BAD_KEY)).await;

        let mut done = with(STOP, "last_assistant_message", json!("All done."));
        done["turn_id"] = json!(LATER);
        assert_eq!(post(&f, id, &done).await, SessionState::Idle);

        assert_eq!(turns(&f, id), Some((2, 1)));
        let completed = turn(&f, id, 2).await;
        assert_eq!(completed.message, "All done.");
        assert_eq!(completed.api_error, None);
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);

        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &lost(1)).await;
        let mut refused = failed(BAD_KEY);
        refused["turn_id"] = json!(LATER);
        for _ in 0..2 {
            assert_eq!(post(&f, id, &refused).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((4, 2)));
        }
        assert_eq!(turn(&f, id, 4).await, failed_turn("authentication_failed"));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);
    }

    #[tokio::test]
    async fn a_later_end_of_a_failed_turn_leaves_the_brief_and_the_trail_alone() {
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, _) = on_a_key(runs, AccountStatus::Ready).await;
            let noted = || {
                (
                    f.sessions.briefs()[&id].clone(),
                    f.sessions.trail(id).unwrap(),
                )
            };
            let kinds = || noted().1.iter().map(|step| step.kind).collect::<Vec<_>>();
            post(&f, id, &payload(PROMPT)).await;
            post(&f, id, &failed(BAD_KEY)).await;
            let at_its_failure = noted();
            assert_eq!(kinds(), [StepKind::Prompt, StepKind::Done], "{runs:?}");

            let late = with(STOP, "last_assistant_message", json!("Too late."));
            for end in [late, lost(2), payload(INTERRUPT)] {
                post(&f, id, &end).await;
                assert_eq!(noted(), at_its_failure, "{runs:?} {end}");
            }

            post(&f, id, &payload(PROMPT)).await;
            let done = with(STOP, "last_assistant_message", json!("All done."));
            post(&f, id, &done).await;
            assert_eq!(noted().0.said.as_deref(), Some("All done."));
            let twice = [StepKind::Prompt, StepKind::Done].repeat(2);
            assert_eq!(kinds(), twice, "{runs:?}");
        }
    }

    #[tokio::test]
    async fn a_stop_is_refused_while_it_cannot_be_told_whether_its_turn_failed() {
        let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &failed(BAD_KEY)).await;
        let kept = factory::folder(&f.sessions.inner.dir, id).join("counts");
        let aside = kept.with_extension("aside");
        std::fs::rename(&kept, &aside).unwrap();
        std::os::unix::fs::symlink(&kept, &kept).unwrap();
        let trail = f.sessions.trail(id);

        let (status, _) = answer(&f, id, &payload(STOP)).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(f.sessions.trail(id), trail);
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        std::fs::rename(&aside, &kept).unwrap();
        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);
    }

    #[tokio::test]
    async fn a_failed_turn_whose_counts_cannot_be_kept_is_not_counted_and_its_account_is_failed() {
        let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        let blocked = factory::folder(&f.sessions.inner.dir, id).join("counts.new");
        std::fs::create_dir(&blocked).unwrap();

        let (status, _) = answer(&f, id, &failed(BAD_KEY)).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(f.state(id), Some(SessionState::Working));
        assert_eq!(turns(&f, id), Some((0, 1)));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);
    }

    #[tokio::test]
    async fn a_failed_turn_whose_account_the_store_never_takes_is_kept_and_answered_500() {
        let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
        let director = Mark {
            owner: MarkOwner::Director,
            kind: None,
        };
        lock(&f.sessions.inner.factory).marks.insert(id, director);
        post(&f, id, &payload(PROMPT)).await;
        f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

        let (status, _) = answer(&f, id, &failed(BAD_KEY)).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(f.state(id), Some(SessionState::Idle));
        assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn a_failed_turn_counted_only_on_disk_at_a_restart_is_still_known_as_failed() {
        let (mut f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        let refused = failed(BAD_KEY);
        f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

        let (status, _) = answer(&f, id, &refused).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(turns(&f, id), Some((0, 1)));
        let counts = factory::folder(&f.sessions.inner.dir, id).join("counts");
        let its_id = refused["turn_id"].as_str().unwrap();
        let kept = std::fs::read_to_string(counts).unwrap();
        assert_eq!(kept, format!("1 1 0\n{its_id}"));

        f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
        held_codex(&mut f, None);
        f.sessions.adopt().await;
        served(&mut f).await;
        mark(&f, id, Runs::Build);

        let late = with(STOP, "last_assistant_message", json!("Too late."));
        assert_eq!(post(&f, id, &late).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
    }

    #[tokio::test]
    async fn a_stop_posted_while_its_turns_failure_is_still_being_written_waits_for_it() {
        let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        let live = f.sessions.inner.live(id).unwrap();
        let held_open = live.body.lock().await;
        let refused = failed(BAD_KEY);
        let late = with(STOP, "last_assistant_message", json!("Too late."));

        let ((first, _), (second, _), ()) =
            tokio::join!(answer(&f, id, &refused), answer(&f, id, &late), async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                assert_eq!(turns(&f, id), Some((0, 1)));
                drop(held_open);
            });

        let no_content = StatusCode::NO_CONTENT;
        assert_eq!((first, second), (no_content, no_content));
        assert_eq!(f.state(id), Some(SessionState::Idle));
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);
        let trail = f.sessions.trail(id).unwrap();
        let kinds: Vec<_> = trail.iter().map(|step| step.kind).collect();
        assert_eq!(kinds, [StepKind::Prompt, StepKind::Done]);
        assert!(!format!("{trail:?}").contains("Too late."), "{trail:?}");
        assert_ne!(f.sessions.briefs()[&id].said.as_deref(), Some("Too late."));
    }

    #[tokio::test]
    async fn a_stop_after_a_restart_does_not_write_a_failed_turn_again() {
        let (mut f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);

        held_codex(&mut f, None);
        f.sessions.adopt().await;
        served(&mut f).await;
        assert_eq!(f.state(id), Some(SessionState::Idle));
        mark(&f, id, Runs::Build);

        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((1, 1)));
        assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((2, 2)));
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn a_failed_request_of_another_thread_or_kind_changes_nothing_and_the_stop_after_it_completes_the_turn()
     {
        let mut elsewhere = failed(BAD_KEY);
        elsewhere["thread_id"] = json!("01a29fb0-0000-7000-8000-000000000000");
        let mut other_kind = failed(BAD_KEY);
        other_kind["kind"] = json!("compaction");
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
            for (n, other) in [&elsewhere, &other_kind].into_iter().enumerate() {
                let n = u64::try_from(n).unwrap();
                post(&f, id, &payload(PROMPT)).await;
                let before = f.record(id).unwrap().body;

                assert_eq!(post(&f, id, other).await, SessionState::Working);

                assert_eq!(f.record(id).unwrap().body, before);
                assert_eq!(turns(&f, id), Some((n, n + 1)), "{runs:?} {other}");
                assert_eq!(held(&f, &key).status, AccountStatus::Ready);

                assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
                assert_eq!(turns(&f, id), Some((n + 1, n + 1)));
                assert_eq!(turn(&f, id, n + 1).await.api_error, None);
            }
        }
    }

    #[tokio::test]
    async fn a_completed_turn_leaves_the_next_stop_to_write_a_turn_with_no_prompt_between() {
        let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;

        for (n, said) in [(1, "One."), (2, "Two.")] {
            let done = with(STOP, "last_assistant_message", json!(said));
            assert_eq!(post(&f, id, &done).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((n, 1)));
            assert_eq!(turn(&f, id, n).await.message, said);
        }
    }

    #[tokio::test]
    async fn a_failed_attempt_in_a_manual_session_changes_nothing_and_its_retry_completes_the_turn()
    {
        let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Failed).await;
        post(&f, id, &payload(PROMPT)).await;
        let before = f.record(id).unwrap().body;

        assert_eq!(post(&f, id, &failed(LOST)).await, SessionState::Working);
        assert_eq!(f.record(id).unwrap().body, before);
        assert_eq!(turns(&f, id), None);
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        let retried = payload(MODEL_REQUEST_ENDED);
        assert_eq!(post(&f, id, &retried).await, SessionState::Working);
        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn a_failed_request_then_an_interrupt_or_a_new_prompt_and_a_stop_is_idle_with_no_error() {
        const ERROR: &str = "authentication_failed";
        for ends in [vec![INTERRUPT], vec![PROMPT, STOP]] {
            let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
            post(&f, id, &payload(PROMPT)).await;
            assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Working);

            for hook in &ends {
                post(&f, id, &payload(hook)).await;
            }

            assert_eq!(f.state(id), Some(SessionState::Idle), "{ends:?}");
            assert_eq!(files_holding(f.data.path(), ERROR), Vec::<PathBuf>::new());
            assert_eq!(held(&f, &key).status, AccountStatus::Ready, "{ends:?}");
        }

        let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &failed(BAD_KEY)).await;
        assert_ne!(files_holding(f.data.path(), ERROR), Vec::<PathBuf>::new());
    }

    #[tokio::test]
    async fn an_interrupt_straight_after_a_failed_request_of_a_seat_or_a_build_is_idle_and_adds_no_error()
     {
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
            post(&f, id, &payload(PROMPT)).await;
            post(&f, id, &lost(1)).await;

            assert_eq!(post(&f, id, &payload(INTERRUPT)).await, SessionState::Idle);

            assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
            assert_eq!(turn(&f, id, 1).await, failed_turn("server_error"));
            assert_eq!(held(&f, &key).status, AccountStatus::Ready);

            post(&f, id, &payload(PROMPT)).await;
            assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((2, 2)), "{runs:?}");
            assert_eq!(turn(&f, id, 2).await.api_error, None);
        }
    }

    #[tokio::test]
    async fn each_failure_is_written_with_its_api_error_and_marks_its_account_as_its_row_says() {
        const SHAPE: &str = "Payment is required., url: http://127.0.0.1:9/v1/responses";
        let payment = format!("unexpected status 402 Payment Required: {SHAPE}");
        let rows = [
            (BAD_KEY, "authentication_failed", true),
            (payment.as_str(), "billing_error", true),
            (
                "Quota exceeded. Check your plan and billing details.",
                "billing_error",
                true,
            ),
            (
                "exceeded retry limit, last status: 429 Too Many Requests",
                "server_error",
                false,
            ),
            (LOST, "server_error", false),
            (
                "stream disconnected before completion: idle timeout waiting for SSE",
                "server_error",
                false,
            ),
            (
                "We\u{2019}re currently experiencing high demand, which may cause temporary errors.",
                "server_error",
                false,
            ),
            (TOO_LONG, "unknown", false),
        ];
        for at_start in [AccountStatus::Ready, AccountStatus::Failed] {
            let (f, id, key) = on_a_key(Runs::Build, at_start).await;
            for (n, (error, api_error, refused)) in (1..).zip(rows) {
                if at_start == AccountStatus::Failed && refused {
                    continue;
                }
                let before = held(&f, &key);
                post(&f, id, &payload(PROMPT)).await;

                assert_eq!(post(&f, id, &failed(error)).await, SessionState::Idle);

                let (newest, _) = turns(&f, id).unwrap();
                assert_eq!(turn(&f, id, newest).await, failed_turn(api_error), "{n}");
                if refused {
                    assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{error}");
                    post(&f, id, &payload(PROMPT)).await;
                    post(&f, id, &payload(STOP)).await;
                    assert_eq!(held(&f, &key).status, AccountStatus::Ready, "{error}");
                } else {
                    assert_eq!(held(&f, &key), before, "{error}");
                }
            }
        }
    }

    #[tokio::test]
    async fn a_refused_turn_fails_an_endpoint_too_and_no_new_start_takes_a_failed_account() {
        let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        let own = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
        let other = runs_on(&f, on_codex(Some(&own)), &own).await;
        f.until_state(other, SessionState::Idle).await;
        mark(&f, other, Runs::Seat);

        for (session, record) in [(id, &key), (other, &own)] {
            post(&f, session, &payload(PROMPT)).await;
            post(&f, session, &failed(BAD_KEY)).await;

            assert_eq!(held(&f, record).status, AccountStatus::Failed);
            let (reason, _) = refusal(&f, on_codex(Some(record))).await;
            assert_eq!(reason, "account_turn_failed");
        }
    }

    #[tokio::test]
    async fn the_vendors_message_is_kept_nowhere() {
        const MARKER: &str = "sk-part-marker-2244";
        let logged = Logged::everywhere();
        let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        let errors = [
            format!("unexpected status 401 Unauthorized: Incorrect API key provided: {MARKER}."),
            format!("exceeded retry limit, last status: 429 {MARKER}"),
            MARKER.to_owned(),
        ];
        for error in errors {
            post(&f, id, &payload(PROMPT)).await;
            assert_eq!(post(&f, id, &failed(&error)).await, SessionState::Idle);
        }

        assert_eq!(turns(&f, id), Some((3, 3)));
        let kept = [
            format!("{:?}", f.record(id).unwrap()),
            format!("{:?}", f.sessions.briefs()),
            format!("{:?}", f.sessions.trail(id).unwrap()),
            logged.text(),
        ];
        for text in kept {
            assert!(!text.is_empty() && !text.contains(MARKER), "{text}");
        }
        assert_eq!(files_holding(f.data.path(), MARKER), Vec::<PathBuf>::new());
    }

    #[tokio::test]
    async fn the_first_attempt_on_a_dead_connection_is_the_failed_turn_and_the_second_adds_none() {
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
            let account = held(&f, &key);
            post(&f, id, &payload(PROMPT)).await;

            for attempt in [1, 2] {
                let state = post(&f, id, &lost(attempt)).await;
                assert_eq!(state, SessionState::Idle, "{runs:?} {attempt}");
                assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?} {attempt}");
                assert_eq!(turn(&f, id, 1).await, failed_turn("server_error"));
                assert_eq!(held(&f, &key), account, "{runs:?} {attempt}");
            }
        }
    }

    #[tokio::test]
    async fn a_failed_compaction_in_the_foreground_is_the_failed_turn_with_no_stop() {
        for runs in [Runs::Seat, Runs::Build] {
            let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
            post(&f, id, &payload(PROMPT)).await;

            let refused = compaction_failed(BAD_KEY);
            assert_eq!(post(&f, id, &refused).await, SessionState::Idle, "{runs:?}");

            assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
            let written = failed_turn("authentication_failed");
            assert_eq!(turn(&f, id, 1).await, written, "{runs:?}");
            assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{runs:?}");
        }
    }

    #[tokio::test]
    async fn a_manual_session_does_not_change_on_a_dead_connection_or_a_failed_compaction() {
        let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        let before = f.record(id).unwrap().body;
        let account = held(&f, &key);

        for failure in (1..=8).map(lost).chain([compaction_failed(BAD_KEY)]) {
            let state = post(&f, id, &failure).await;
            assert_eq!(state, SessionState::Working, "{failure}");
            assert_eq!(f.record(id).unwrap().body, before, "{failure}");
            assert_eq!(turns(&f, id), None, "{failure}");
            assert_eq!(held(&f, &key), account, "{failure}");
        }
    }
}

mod ran_model {
    use super::resume_on_its_account::{replacement, resumed, settled};
    use super::*;

    const RAN: &str = "claude-opus-5-6";
    const TOOL: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#;
    const TOOL_OPUS: &str =
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-opus-5-6"}"#;
    const TOOL_FABLE: &str =
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-fable-5"}"#;

    async fn on_opus(script: &str) -> (Fixture, SessionId) {
        let f = Fixture::new(script).await;
        let id = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), "opus")
            .await
            .unwrap();
        (f, id)
    }

    async fn working() -> (Fixture, SessionId) {
        let (f, id) = on_opus("- hook: {event: SessionStart}\n- wait_input\n").await;
        f.until_state(id, SessionState::Idle).await;
        said(&f, id, TOOL).await;
        assert_eq!(f.state(id), Some(SessionState::Working));
        (f, id)
    }

    async fn said(f: &Fixture, id: SessionId, body: &'static str) {
        assert_eq!(post(f.url(id), Some(f.token(id)), body).await, 204);
    }

    fn ran(f: &Fixture, id: SessionId) -> Option<String> {
        f.record(id).unwrap().body.ran_model
    }

    #[tokio::test]
    async fn a_session_started_on_an_alias_records_the_version_its_hooks_report() {
        let (f, id) = on_opus(
            "
- hook: {event: SessionStart}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: PreToolUse, tool_name: Bash, model: claude-opus-5-6}
- wait_input
",
        )
        .await;
        f.until_state(id, SessionState::Idle).await;
        assert_eq!(ran(&f, id), None);

        f.enter(id).await;
        f.until_state(id, SessionState::Working).await;
        assert_eq!(ran(&f, id), None);

        f.enter(id).await;
        until("the version to be recorded", || ran(&f, id).is_some()).await;

        let body = f.record(id).unwrap().body;
        assert_eq!(body.model, "opus");
        assert_eq!(body.ran_model.as_deref(), Some(RAN));
    }

    #[tokio::test]
    async fn a_prompt_that_carries_a_model_records_it_with_the_conversation() {
        let (f, id) = working().await;

        said(
            &f,
            id,
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-a","transcript_path":"/t/a.jsonl","prompt":"go","model":"claude-opus-5-6"}"#,
        )
        .await;

        let body = f.record(id).unwrap().body;
        assert_eq!(body.ran_model.as_deref(), Some(RAN));
        assert_eq!(body.conversation.as_deref(), Some("conv-a"));
    }

    #[tokio::test]
    async fn a_subagents_hook_never_changes_the_version() {
        let (f, id) = working().await;
        said(&f, id, TOOL_OPUS).await;

        said(
            &f,
            id,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":"claude-sonnet-5-6","agent_id":"a2b86f9ab36581028"}"#,
        )
        .await;

        assert_eq!(ran(&f, id).as_deref(), Some(RAN));
    }

    #[tokio::test]
    async fn a_hook_with_no_usable_model_leaves_the_version_as_it_was() {
        let (f, id) = working().await;
        said(&f, id, TOOL_OPUS).await;

        for body in [
            TOOL,
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-a","prompt":"go"}"#,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":""}"#,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":null}"#,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","model":{"id":"claude-fable-5"}}"#,
        ] {
            said(&f, id, body).await;
            assert_eq!(ran(&f, id).as_deref(), Some(RAN), "{body}");
        }
    }

    #[tokio::test]
    async fn a_changed_model_is_written_with_no_change_of_state_and_since_stays() {
        let (f, id) = working().await;
        said(&f, id, TOOL_OPUS).await;
        let before = f.record(id).unwrap();

        said(&f, id, TOOL_FABLE).await;

        let after = f.record(id).unwrap();
        assert_eq!(after.body.ran_model.as_deref(), Some("claude-fable-5"));
        assert!(after.version > before.version);
        assert_eq!(after.body.state, before.body.state);
        assert_eq!(after.body.since, before.body.since);
        assert_eq!(after.body.model, "opus");
    }

    #[tokio::test]
    async fn the_same_model_again_writes_no_new_version_of_the_record() {
        let (f, id) = working().await;
        said(&f, id, TOOL_OPUS).await;
        let before = f.record(id).unwrap().version;

        said(&f, id, TOOL_OPUS).await;

        assert_eq!(f.record(id).unwrap().version, before);
    }

    #[tokio::test]
    async fn a_version_the_store_refuses_is_written_once_it_answers() {
        let (f, id) = working().await;
        fail_next_writes(&f, 1);

        said(&f, id, TOOL_OPUS).await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        assert_eq!(ran(&f, id).as_deref(), Some(RAN));
    }

    #[tokio::test]
    async fn a_resumed_session_starts_with_no_version_and_gets_its_own_from_its_first_hook() {
        let f = Fixture::new("- print_args\n- hook: {event: SessionStart}\n- wait_input\n").await;
        let old = settled(&f, None);
        let mut record = f.record(old).unwrap();
        record.body.ran_model = Some("claude-haiku-4-5-20251001".into());
        {
            let mut store = f.store.lock().unwrap();
            record.version = store.own_next_version().unwrap();
            store.apply(&AnyRecord::Session(record), f.me).unwrap();
        }

        resumed(&f, old).await.unwrap();
        let new = replacement(&f, old).unwrap().body;
        assert_eq!(new.model, "old-model");
        assert_eq!(new.ran_model, None);
        let args = Shown::until(&f, new.id, |seen| {
            seen.args().iter().any(|arg| arg == "old-model")
        })
        .await
        .args();
        assert!(
            args.windows(2).any(|pair| pair == ["--model", "old-model"]),
            "{args:?}"
        );
        f.until_state(new.id, SessionState::Idle).await;
        assert_eq!(ran(&f, new.id), None);

        said(&f, new.id, TOOL_OPUS).await;

        assert_eq!(ran(&f, new.id).as_deref(), Some(RAN));
    }
}

mod key_accounts {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
    };

    use super::at_limit_from_its_hooks::served;
    use super::resume_on_its_account::{asked, bar, bound, refused, replacement, resumed, settled};
    use super::start_on_an_account::{SCRIPT, account, chosen, held_login, seen};
    use super::*;
    use crate::accounts::{Hidden, Keys, NewKey};
    use crate::secrets::hide_known;
    use crate::test_log::Logged;

    const MARKER: &str = "sk-marker-1c9e77d04ab25f38";
    const KEYED: &str = "
- hook: {event: SessionStart}
- print_env: CLAUDE_CONFIG_DIR
- print_env: ANTHROPIC_API_KEY
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- print_args
- print_env: DONE_PRINTING
- wait_input
";
    const INHERITED: [(&str, &str); 3] = [
        ("ANTHROPIC_API_KEY", "daemon-api-key-value"),
        ("ANTHROPIC_AUTH_TOKEN", "daemon-auth-token-value"),
        ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/inherited"),
    ];

    fn secret(record: &AccountRecord) -> String {
        format!("provider-key:{}", record.id)
    }

    fn keyed(f: &Fixture) -> AccountRecord {
        let subscription = account(f, "gone@example.com", AccountStatus::Failed);
        std::fs::remove_file(Path::new(&subscription.directory).join("status.json")).unwrap();
        let record = AccountRecord {
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", "0b6f1a52-7c1d-4b7e-9a3c-2f1f9f0f6a11"),
            email: "Work key".into(),
            ..subscription
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(record.clone()))
            .unwrap();
        f.secrets.set(&secret(&record), MARKER).unwrap();
        record
    }

    async fn on_the_key(f: &Fixture, record: &AccountRecord) -> SessionId {
        let old = settled(f, bound(&record.identity, &record.directory));
        resumed(f, old).await.unwrap();
        replacement(f, old).unwrap().body.id
    }

    pub(super) fn command(f: &Fixture, id: SessionId) -> String {
        let terminal = f.record(id).unwrap().body.terminal.to_string();
        let out = std::process::Command::new("ps")
            .args(["-ax", "-ww", "-o", "args="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|line| line.contains("foundry-holder") && line.contains(&terminal))
            .unwrap()
            .split_once(" -- ")
            .unwrap()
            .1
            .to_owned()
    }

    fn claude(f: &Fixture) -> String {
        f.data.path().join("claude.sh").display().to_string()
    }

    #[tokio::test]
    async fn a_session_on_a_key_gets_its_key_and_folder_and_no_inherited_credential() {
        let mut f = Fixture::new(KEYED).await;
        let held = held_login(&mut f, None);
        f.sessions.set_inherited(&INHERITED);
        let record = keyed(&f);

        let id = on_the_key(&f, &record).await;

        let shown = seen(&f, id).await;
        for line in [
            format!("CLAUDE_CONFIG_DIR={}", record.directory),
            format!("ANTHROPIC_API_KEY={MARKER}"),
            "ANTHROPIC_AUTH_TOKEN unset".to_owned(),
            "ANTHROPIC_BASE_URL unset".to_owned(),
        ] {
            assert!(shown.contains(&line), "{line} {shown}");
        }
        assert_eq!(
            f.record(id).unwrap().body.account,
            bound(&record.identity, &record.directory)
        );
        assert_eq!(asked(&held), "");
    }

    #[tokio::test]
    async fn a_new_session_put_on_a_key_gets_that_key_and_one_with_no_stored_key_does_not_start() {
        let mut f = Fixture::new(KEYED).await;
        held_login(&mut f, None);
        f.sessions.set_inherited(&INHERITED);
        let record = keyed(&f);
        let choice = || StartChoice {
            try_again: true,
            ..StartChoice::default()
        };

        let id = chosen(&f, choice()).await.unwrap();

        let shown = seen(&f, id).await;
        for line in [
            format!("CLAUDE_CONFIG_DIR={}", record.directory),
            format!("ANTHROPIC_API_KEY={MARKER}"),
            "ANTHROPIC_AUTH_TOKEN unset".to_owned(),
            "ANTHROPIC_BASE_URL unset".to_owned(),
        ] {
            assert!(shown.contains(&line), "{line} {shown}");
        }

        f.inner.remove(&secret(&record)).unwrap();
        let before = session_records(&f.store, f.me);
        let error = chosen(&f, choice()).await.unwrap_err();
        assert!(
            matches!(&error, SessionError::Account { reason, .. } if *reason == "account_removed"),
            "{error:?}"
        );
        assert_eq!(session_records(&f.store, f.me), before);
    }

    #[tokio::test]
    async fn the_command_drops_both_rivals_and_never_holds_the_key() {
        let mut f = Fixture::new(KEYED).await;
        held_login(&mut f, None);
        let record = keyed(&f);

        let id = on_the_key(&f, &record).await;

        let run = command(&f, id);
        let start = format!(
            "/usr/bin/env -u ANTHROPIC_AUTH_TOKEN -u ANTHROPIC_BASE_URL {} ",
            claude(&f)
        );
        assert!(run.starts_with(&start), "{run}");
        assert!(!run.contains(MARKER), "{run}");
        let args: Vec<String> = seen(&f, id)
            .await
            .lines()
            .filter(|line| line.contains("ARG="))
            .map(str::to_owned)
            .collect();
        assert!(!args.is_empty());
        assert!(!args.iter().any(|arg| arg.contains(MARKER)), "{args:?}");
    }

    #[tokio::test]
    async fn the_key_stays_hidden_from_its_given_file_after_it_is_deleted() {
        let mut f = Fixture::new(KEYED).await;
        held_login(&mut f, None);
        f.sessions.set_inherited(&INHERITED);
        let record = keyed(&f);
        let id = on_the_key(&f, &record).await;

        let given: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(f.given_file(id)).unwrap()).unwrap();
        assert!(given.to_string().contains(MARKER), "a key given");
        for (_, value) in INHERITED {
            assert!(!given.to_string().contains(value), "{value}");
        }
        f.inner.remove(&secret(&record)).unwrap();

        assert_eq!(
            hide_known(&format!("said {MARKER} here"), &*f.secrets),
            "said *** here"
        );
    }

    #[tokio::test]
    async fn a_running_session_keeps_its_key_when_the_account_is_removed() {
        let mut f = Fixture::new(KEYED).await;
        held_login(&mut f, None);
        let record = keyed(&f);
        let id = on_the_key(&f, &record).await;

        bar(&f, &record.identity, true);
        f.sessions.login().removals().await;
        f.inner.remove(&secret(&record)).unwrap();

        let shown = seen(&f, id).await;
        assert!(
            shown.contains(&format!("ANTHROPIC_API_KEY={MARKER}")),
            "{shown}"
        );
    }

    #[tokio::test]
    async fn a_key_that_is_gone_disabled_or_removed_starts_no_session() {
        for (what, reason) in [
            ("deleted", "account_removed"),
            ("disabled", "account_disabled"),
            ("removed", "account_removed"),
        ] {
            let mut f = Fixture::new(KEYED).await;
            held_login(&mut f, None);
            f.sessions.set_inherited(&INHERITED);
            let record = keyed(&f);
            let old = settled(&f, bound(&record.identity, &record.directory));
            match what {
                "deleted" => {
                    f.inner.remove(&secret(&record)).unwrap();
                }
                _ => bar(&f, &record.identity, what == "removed"),
            }

            let (said_reason, said) = refused(&f, old).await;

            assert_eq!(said_reason, reason, "{what}");
            assert!(said.contains("Work key"), "{what} {said}");
            assert!(!said.contains(MARKER), "{what}");
        }
    }

    #[tokio::test]
    async fn a_subscription_and_a_gateway_session_run_claude_with_no_prefix_and_no_key() {
        for gateway in [None, Some("http://127.0.0.1:9/gateway")] {
            let mut f = Fixture::new(SCRIPT).await;
            held_login(&mut f, gateway);
            let key = keyed(&f);
            account(&f, "a@example.com", AccountStatus::Ready);

            let id = chosen(&f, StartChoice::default()).await.unwrap();

            let run = command(&f, id);
            assert!(run.starts_with(&claude(&f)), "{gateway:?} {run}");
            assert!(!seen(&f, id).await.contains(MARKER), "{gateway:?}");
            let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
            assert!(!given.contains(MARKER), "{gateway:?}");
            assert_ne!(
                f.record(id).unwrap().body.account.map(|held| held.identity),
                Some(key.identity)
            );
        }
    }

    pub(super) const KEPT_OUT: &str = "kept-out-4f81c27b";

    pub(super) fn repeating(marker: &str) -> String {
        let turn = |which: &str| {
            format!(
                "- wait_input
- hook: {{event: UserPromptSubmit, prompt: \"use {marker}\"}}
- hook: {{event: PreToolUse, tool_name: Bash, tool_input: {{command: \"curl {marker}\"}}}}
- hook: {{event: Stop, last_assistant_message: \"{which} {marker}\"}}
"
            )
        };
        format!(
            "- hook: {{event: SessionStart}}\n{}{}- wait_input\n",
            turn("first"),
            turn("second")
        )
    }

    pub(super) async fn turn_told(f: &Fixture, id: SessionId, which: &str) -> String {
        f.enter(id).await;
        until(&format!("the {which} turn to be told"), || {
            format!("{:?}", f.sessions.briefs().get(&id)).contains(which)
        })
        .await;
        let trail = f.sessions.trail(id).unwrap();
        for told in ["use •••", "curl •••"] {
            assert!(
                trail.iter().any(|mark| mark.text.contains(told)),
                "{which} {told} {trail:?}"
            );
        }
        format!("{:?} {trail:?}", f.sessions.briefs().get(&id))
    }

    #[tokio::test]
    async fn a_key_stored_used_and_removed_is_in_no_log_line_record_answer_trail_or_argument() {
        let logged = Logged::everywhere();
        let mut f = Fixture::new(&repeating(KEPT_OUT)).await;
        held_login(&mut f, None);
        let keys = Arc::new(Keys::new(
            f.me,
            f.data.path(),
            f.store.clone(),
            f.secrets.clone(),
            crate::coordinator::codex_behind,
        ));
        f.sessions.login().set_keys(keys.clone());
        served(&mut f).await;

        let record = keys
            .add(NewKey {
                provider: Provider::Claude,
                identity: IdentityKey::new("key", "3d0c7b1e-52a4-4f0e-8a56-6f0b7c9d2e18"),
                label: "Work key".into(),
                key: Hidden::new(KEPT_OUT.to_owned()),
                url: None,
            })
            .await
            .unwrap();
        assert_eq!(
            f.inner.get(&secret(&record)).unwrap().as_deref(),
            Some(KEPT_OUT)
        );
        let id = on_the_key(&f, &record).await;
        f.until_state(id, SessionState::Idle).await;
        let mut told = vec![
            serde_json::to_string(&record).unwrap(),
            command(&f, id),
            turn_told(&f, id, "first").await,
        ];

        bar(&f, &record.identity, true);
        f.sessions.login().removals().await;
        assert_eq!(f.inner.get(&secret(&record)).unwrap(), None);
        told.push(turn_told(&f, id, "second").await);
        let old = settled(&f, bound(&record.identity, &record.directory));
        told.push(refused(&f, old).await.1);

        let store = f.store.lock().unwrap();
        let held = store.accounts().unwrap();
        assert!(held.iter().any(|a| a.id == record.id && a.removed));
        told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
        told.push(format!("{held:?} {:?}", store.settings().unwrap()));
        told.push(logged.text());
        for text in told {
            assert!(!text.contains(KEPT_OUT), "{text}");
        }
    }
}

mod at_limit_from_its_hooks {
    use foundry_proto::factory::{
        AccountRecord, AccountStatus, AtLimit, FactoryBody, FactoryRecord,
    };
    use foundry_proto::ids::AccountId;

    use crate::store::Applied;

    use super::start_on_an_account::{account, chosen, held_login};
    use super::*;

    const SCRIPT: &str = "
- hook: {event: SessionStart}
- wait_input
- hook: {event: StopFailure, error: rate_limit}
- wait_input
- hook: {event: Stop, background_tasks: []}
- wait_input
";

    pub(super) async fn served(f: &mut Fixture) {
        f.server.abort();
        let _ = (&mut f.server).await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
            .await
            .unwrap();
        let router = f.sessions.router();
        f.server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    }

    pub(super) fn held(f: &Fixture, record: &AccountRecord) -> AccountRecord {
        f.store
            .lock()
            .unwrap()
            .accounts()
            .unwrap()
            .into_iter()
            .find(|held| held.id == record.id)
            .unwrap()
    }

    #[tokio::test]
    async fn a_rate_limit_marks_the_sessions_account_at_limit_and_its_next_completed_turn_clears_it()
     {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        served(&mut f).await;
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let id = chosen(&f, StartChoice::default()).await.unwrap();

        f.enter(id).await;
        until("the account to be at limit", || {
            held(&f, &record).status == AccountStatus::AtLimit
        })
        .await;
        assert_eq!(
            held(&f, &record).at_limit,
            Some(AtLimit {
                session: id,
                name: id.to_string()[..8].to_owned()
            })
        );

        f.enter(id).await;
        until("the account to be ready", || {
            held(&f, &record).status == AccountStatus::Ready
        })
        .await;
        assert_eq!(held(&f, &record).at_limit, None);
    }

    const WAITS: &str = "- hook: {event: SessionStart}\n- wait_input\n";

    const LIMITED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"StopFailure","error":"rate_limit","last_assistant_message":"API Error: Request rejected (429)","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

    const FAILED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"StopFailure","error":"server_error","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

    const STOPPED_WITH_AN_AGENT_AT_WORK: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"waiting on the agent","background_tasks":[{"id":"a1","type":"subagent","status":"running"}]}"#;

    const LIMITED: &str = r#"{"hook_event_name":"StopFailure","error":"rate_limit"}"#;

    async fn started_on_an_account(f: &mut Fixture) -> (AccountRecord, SessionId) {
        held_login(f, None);
        served(f).await;
        let record = account(f, "a@example.com", AccountStatus::Ready);
        let id = chosen(f, StartChoice::default()).await.unwrap();
        f.until_state(id, SessionState::Idle).await;
        (record, id)
    }

    #[tokio::test]
    async fn a_rate_limit_that_leaves_an_agent_at_work_still_marks_at_limit_and_only_a_stop_clears_it()
     {
        let mut f = Fixture::new(WAITS).await;
        let (record, id) = started_on_an_account(&mut f).await;

        assert_eq!(
            post(f.url(id), Some(f.token(id)), LIMITED_WITH_AN_AGENT_AT_WORK).await,
            204
        );
        assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
        assert_eq!(held(&f, &record).at_limit.map(|by| by.session), Some(id));

        assert_eq!(
            post(f.url(id), Some(f.token(id)), FAILED_WITH_AN_AGENT_AT_WORK).await,
            204
        );
        assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);

        assert_eq!(
            post(f.url(id), Some(f.token(id)), STOPPED_WITH_AN_AGENT_AT_WORK).await,
            204
        );
        assert_eq!(held(&f, &record).status, AccountStatus::Ready);
        assert_eq!(held(&f, &record).at_limit, None);
    }

    mod failed_from_its_hooks {
        use foundry_proto::factory::AccountKind;

        use super::super::start_on_an_account::key;
        use super::*;

        const REFUSED: [&str; 2] = [
            r#"{"hook_event_name":"StopFailure","error":"authentication_failed"}"#,
            r#"{"hook_event_name":"StopFailure","error":"billing_error"}"#,
        ];
        const BROKEN: &str = r#"{"hook_event_name":"StopFailure","error":"server_error"}"#;
        const UNKNOWN: &str = r#"{"hook_event_name":"StopFailure","error":"unknown"}"#;
        const STOPPED: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#;

        #[tokio::test]
        async fn a_key_the_vendor_refuses_is_failed_until_try_again_completes_a_turn() {
            let mut f = Fixture::new(WAITS).await;
            held_login(&mut f, None);
            served(&mut f).await;
            let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
            let mut id = chosen(&f, StartChoice::default()).await.unwrap();

            for refused in REFUSED {
                assert_eq!(post(f.url(id), Some(f.token(id)), refused).await, 204);
                assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{refused}");

                let error = chosen(&f, StartChoice::default()).await.unwrap_err();
                let SessionError::Account { reason, .. } = error else {
                    panic!("{error:?}");
                };
                assert_eq!(reason, "account_turn_failed");

                id = chosen(
                    &f,
                    StartChoice {
                        try_again: true,
                        ..StartChoice::default()
                    },
                )
                .await
                .unwrap();
                assert_eq!(post(f.url(id), Some(f.token(id)), BROKEN).await, 204);
                assert_eq!(held(&f, &key).status, AccountStatus::Failed);

                assert_eq!(post(f.url(id), Some(f.token(id)), STOPPED).await, 204);
                assert_eq!(held(&f, &key), key);
            }
        }

        #[tokio::test]
        async fn a_ready_key_whose_turn_breaks_for_another_reason_is_left_as_it_was() {
            let mut f = Fixture::new(WAITS).await;
            held_login(&mut f, None);
            served(&mut f).await;
            let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
            let id = chosen(&f, StartChoice::default()).await.unwrap();

            for broken in [BROKEN, UNKNOWN] {
                assert_eq!(post(f.url(id), Some(f.token(id)), broken).await, 204);
                assert_eq!(held(&f, &key), key, "{broken}");
            }
        }

        #[tokio::test]
        async fn a_key_at_limit_from_its_first_limited_turn_starts_again_only_with_try_again() {
            let mut f = Fixture::new(WAITS).await;
            held_login(&mut f, None);
            served(&mut f).await;
            let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
            let first = chosen(&f, StartChoice::default()).await.unwrap();

            assert_eq!(post(f.url(first), Some(f.token(first)), LIMITED).await, 204);
            assert_eq!(held(&f, &key).status, AccountStatus::AtLimit);
            assert_eq!(held(&f, &key).at_limit.map(|by| by.session), Some(first));

            let error = chosen(&f, StartChoice::default()).await.unwrap_err();
            let SessionError::Account { reason, said } = error else {
                panic!("{error:?}");
            };
            assert_eq!(reason, "account_at_limit");
            assert_eq!(
                said,
                "Team key hit its usage limit on this machine. Try again, or pick another account."
            );

            let again = StartChoice {
                try_again: true,
                ..StartChoice::default()
            };
            let next = chosen(&f, again).await.unwrap();
            assert_eq!(held(&f, &key).status, AccountStatus::AtLimit);

            assert_eq!(post(f.url(next), Some(f.token(next)), STOPPED).await, 204);
            assert_eq!(held(&f, &key), key);
        }

        #[tokio::test]
        async fn a_sign_in_the_vendor_refuses_is_left_as_it_was() {
            let mut f = Fixture::new(WAITS).await;
            let (record, id) = started_on_an_account(&mut f).await;
            let before = held(&f, &record);

            for refused in REFUSED {
                assert_eq!(post(f.url(id), Some(f.token(id)), refused).await, 204);
                assert_eq!(held(&f, &record), before, "{refused}");
            }
        }
    }

    #[tokio::test]
    async fn a_rate_limit_leaves_a_peers_record_and_a_removed_record_of_the_same_identity_alone() {
        let mut f = Fixture::new(WAITS).await;
        let (record, id) = started_on_an_account(&mut f).await;
        let peer = MachineId::random();
        let peers = AccountRecord {
            id: AccountId::random(),
            owner: peer,
            ..record.clone()
        };
        let removed = AccountRecord {
            id: AccountId::random(),
            removed: true,
            ..record.clone()
        };
        {
            let mut store = f.store.lock().unwrap();
            let applied = store
                .apply_factory(
                    &FactoryRecord {
                        owner: peer,
                        version: 1,
                        body: FactoryBody::Account(peers.clone()),
                    },
                    peer,
                )
                .unwrap();
            assert_eq!(applied, Applied::Stored);
            store
                .write_own_factory(f.me, FactoryBody::Account(removed.clone()))
                .unwrap();
        }

        assert_eq!(post(f.url(id), Some(f.token(id)), LIMITED).await, 204);

        assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
        assert_eq!(held(&f, &peers), peers);
        assert_eq!(held(&f, &removed), removed);
    }

    #[tokio::test]
    async fn an_at_limit_mark_the_store_refuses_at_first_is_written_and_answered_204() {
        let mut f = Fixture::new(WAITS).await;
        let (record, id) = started_on_an_account(&mut f).await;
        f.store.lock().unwrap().fail(Op::ApplyFactory, 2);

        assert_eq!(post(f.url(id), Some(f.token(id)), LIMITED).await, 204);

        assert_eq!(held(&f, &record).status, AccountStatus::AtLimit);
    }

    #[tokio::test]
    async fn an_at_limit_mark_the_store_never_takes_is_500_before_the_hook_command_gives_up() {
        let mut f = Fixture::new(WAITS).await;
        let (record, id) = started_on_an_account(&mut f).await;
        let before = held(&f, &record);
        f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

        let asked = Instant::now();
        let answer = tokio::time::timeout(WAIT, post(f.url(id), Some(f.token(id)), LIMITED)).await;

        assert_eq!(answer.expect("an answer"), 500);
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "{:?}",
            asked.elapsed()
        );
        f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
        assert_eq!(held(&f, &record), before);
    }
}

mod gateway_url_source {
    use super::*;
    use crate::gateway::url_from;
    use crate::secrets::{Edit, GATEWAY_URL};
    use foundry_proto::factory::GatewayUrlSource;

    const STORED: &str = "http://stored.test/gateway";
    const INSTALL: &str = "http://install.test/gateway";

    struct UrlUnread(MemorySecrets);

    impl Secrets for UrlUnread {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            assert_ne!(
                name, GATEWAY_URL,
                "the stored URL is read while the install URL is set"
            );
            self.0.get(name)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
    }

    struct UrlBroken(Option<Option<&'static str>>);

    impl Secrets for UrlBroken {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == GATEWAY_URL {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            Ok(Some(KEY.into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn last_gateway_url(&self) -> Option<Option<String>> {
            self.0.map(|last| last.map(str::to_owned))
        }
    }

    fn keyed(url: Option<&str>) -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, KEY).unwrap();
        if let Some(url) = url {
            secrets.set(GATEWAY_URL, url).unwrap();
        }
        secrets
    }

    #[test]
    fn the_install_url_wins_and_leaves_the_stored_one_unread() {
        let secrets = UrlUnread(keyed(Some(STORED)));
        assert_eq!(
            url_from(Some(INSTALL.into()), Some(&secrets)).unwrap(),
            Some((INSTALL.to_owned(), GatewayUrlSource::Install))
        );
        let gateway = stored_gateway(Some(INSTALL.into()), Some(&secrets))
            .unwrap()
            .unwrap();
        assert_eq!(gateway.base_url, INSTALL);
    }

    #[test]
    fn with_no_install_url_the_stored_one_is_used() {
        for install in [None, Some(String::new())] {
            let secrets = keyed(Some(STORED));
            assert_eq!(
                url_from(install.clone(), Some(&secrets)).unwrap(),
                Some((STORED.to_owned(), GatewayUrlSource::Stored))
            );
            let gateway = stored_gateway(install, Some(&secrets)).unwrap().unwrap();
            assert_eq!(
                (gateway.base_url.as_str(), gateway.key.as_str()),
                (STORED, KEY)
            );
        }
    }

    #[test]
    fn an_empty_or_missing_stored_url_and_no_install_url_is_none() {
        for secrets in [keyed(None), keyed(Some(""))] {
            assert_eq!(url_from(None, Some(&secrets)).unwrap(), None);
            assert!(stored_gateway(None, Some(&secrets)).unwrap().is_none());
        }
        assert_eq!(url_from(None, None).unwrap(), None);
    }

    #[test]
    fn a_stored_url_with_no_key_is_refused_as_an_install_url_is() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY_URL, STORED).unwrap();
        assert_eq!(
            stored_gateway(None, Some(&secrets)).unwrap_err().said,
            "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
        );
    }

    #[test]
    fn an_unreadable_store_last_read_with_no_url_is_no_gateway_and_is_logged() {
        for last in [None, Some("")] {
            let logged = Logged::default();
            let _guard = logged.capture();
            assert!(
                stored_gateway(None, Some(&UrlBroken(Some(last))))
                    .unwrap()
                    .is_none()
            );
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("the secret gateway-url cannot be read")
                    && warnings[0].contains("/data/secrets.json"),
                "{warnings:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_store_last_read_with_a_url_or_never_read_refuses_the_start() {
        for last in [Some(Some(STORED)), None] {
            let missing = stored_gateway(None, Some(&UrlBroken(last))).unwrap_err();
            assert_eq!(
                missing.said,
                "sessions cannot start: the secret gateway-url could not be read; see the daemon log"
            );
            assert!(
                missing.log.contains("/data/secrets.json"),
                "{}",
                missing.log
            );
        }
    }

    #[test]
    fn an_unreadable_store_leaves_the_install_url_in_use() {
        for last in [None, Some(None), Some(Some(STORED))] {
            let gateway = stored_gateway(Some(INSTALL.into()), Some(&UrlBroken(last)))
                .unwrap()
                .unwrap();
            assert_eq!(
                (gateway.base_url.as_str(), gateway.key.as_str()),
                (INSTALL, KEY)
            );
        }
    }

    struct UrlFails(Arc<dyn Secrets>);

    impl Secrets for UrlFails {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == GATEWAY_URL {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.0.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.0.update(name, edit)
        }
        fn last_gateway_url(&self) -> Option<Option<String>> {
            self.0.last_gateway_url()
        }
    }

    fn failing_after_a_read(f: &mut Fixture) -> Arc<UrlFails> {
        let kept: Arc<dyn Secrets> = Arc::new(crate::secrets::Kept::new(f.secrets.clone()));
        kept.get(GATEWAY_URL).unwrap();
        let fails = Arc::new(UrlFails(kept));
        f.sessions = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(fails.clone());
        fails
    }

    #[tokio::test]
    async fn a_start_with_an_unreadable_store_last_read_with_a_url_is_refused_and_asks_no_login() {
        let mut f = Fixture::new("- wait_input\n").await;
        let asked = super::optional_gateway::own_login(
            &mut f,
            None,
            "printf '{\"loggedIn\": true}'; exit 0",
        );
        f.secrets.set(GATEWAY_URL, STORED).unwrap();
        failing_after_a_read(&mut f);

        let error = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap_err();

        let SessionError::Refused(said) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(
            said,
            "sessions cannot start: the secret gateway-url could not be read; see the daemon log"
        );
        assert_eq!(session_records(&f.store, f.me), 0);
        assert!(!asked.exists(), "auth status was asked");
    }

    #[tokio::test]
    async fn a_start_with_an_unreadable_store_last_read_with_no_url_runs_on_its_own_login() {
        let mut f = Fixture::new(
            "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
",
        )
        .await;
        let asked = super::optional_gateway::own_login(
            &mut f,
            None,
            "printf '{\"loggedIn\": true}'; exit 0",
        );
        failing_after_a_read(&mut f);

        let id = f.start().await;
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let seen = read_until(&snapshot.bytes, &mut output, |seen| {
            seen.contains("ANTHROPIC_AUTH_TOKEN")
        })
        .await;
        assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
        assert!(asked.exists(), "auth status was not asked");
    }

    #[tokio::test]
    async fn the_store_given_to_sessions_decides_the_login_round() {
        let mut f = Fixture::new("- wait_input\n").await;
        let asked = super::optional_gateway::own_login(
            &mut f,
            None,
            "printf '{\"loggedIn\": false}'; exit 0",
        );
        let login = f.sessions.login();
        let count = || {
            std::fs::read_to_string(&asked)
                .map(|text| text.lines().count())
                .unwrap_or(0)
        };

        login.round().await;
        assert!(login.logged_out().is_some());
        assert_eq!(count(), 1);

        f.secrets.set(GATEWAY_URL, STORED).unwrap();
        login.round().await;
        assert_eq!(login.logged_out(), None);
        assert_eq!(count(), 1, "auth status was asked with a stored URL");
    }

    #[tokio::test]
    async fn a_stored_url_reaches_the_next_start_and_a_cleared_one_leaves_the_next_on_its_own_login()
     {
        let mut f = Fixture::new(
            "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
",
        )
        .await;
        let asked = super::optional_gateway::own_login(
            &mut f,
            None,
            "printf '{\"loggedIn\": true}'; exit 0",
        );
        f.secrets.set(GATEWAY_URL, STORED).unwrap();

        let id = f.start().await;
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let seen = read_until(&snapshot.bytes, &mut output, |seen| {
            seen.contains("ANTHROPIC_AUTH_TOKEN")
        })
        .await;
        assert!(
            seen.contains(&format!("ANTHROPIC_BASE_URL={STORED}")),
            "{seen}"
        );
        assert!(!asked.exists(), "auth status was asked with a stored URL");

        f.secrets.set(GATEWAY_URL, "").unwrap();
        let id = f.start().await;
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        let seen = read_until(&snapshot.bytes, &mut output, |seen| {
            seen.contains("ANTHROPIC_AUTH_TOKEN")
        })
        .await;
        assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
        assert!(
            asked.exists(),
            "auth status was not asked once the URL was cleared"
        );
    }
}

mod skills_hub {
    use foundry_proto::factory::AccountStatus;

    use super::start_on_an_account::{SCRIPT, account, chosen, held_login, seen, signed_in};
    use super::*;

    pub(super) fn hub_in(home: &Path) -> PathBuf {
        let skill = home.join(".claude/skills/one");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# one").unwrap();
        home.join(".claude/skills")
    }

    pub(super) fn args(seen: &str) -> Vec<String> {
        seen.lines()
            .filter_map(|l| l.trim_end().strip_prefix("ARG=").map(str::to_owned))
            .collect()
    }

    pub(super) fn rules(f: &Fixture, id: SessionId, key: &str) -> Vec<String> {
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
        settings["permissions"][key]
            .as_array()
            .map(|all| all.iter().map(|r| r.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default()
    }

    pub(super) fn trusted(json: &Path, path: &Path) -> bool {
        let Ok(text) = std::fs::read_to_string(json) else {
            return false;
        };
        let state: serde_json::Value = serde_json::from_str(&text).unwrap();
        state["projects"][path.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true
    }

    pub(super) fn stage_of(f: &Fixture) -> PathBuf {
        std::fs::canonicalize(f.data.path())
            .unwrap()
            .join("hub-stage")
    }

    #[tokio::test]
    async fn a_plain_start_on_the_default_account_gets_no_stage_but_keeps_the_hub_rules() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
        let home = tempfile::tempdir().unwrap();
        let hub = hub_in(home.path());
        f.sessions
            .inner
            .git_home
            .set(home.path().to_path_buf())
            .unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
        assert!(
            rules(&f, id, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
            "{:?}",
            rules(&f, id, "deny")
        );
        assert!(!trusted(&f.claude_json(), &stage_of(&f)));
    }

    #[tokio::test]
    async fn a_plain_start_on_another_account_gets_the_stage_trusted_in_that_accounts_state() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let home = tempfile::tempdir().unwrap();
        hub_in(home.path());
        f.sessions
            .inner
            .git_home
            .set(home.path().to_path_buf())
            .unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        let args = args(&seen);
        let at = args.iter().position(|a| a == "--add-dir").unwrap();
        let stage = stage_of(&f);
        assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
        assert!(
            trusted(&Path::new(&record.directory).join(".claude.json"), &stage),
            "{:?}",
            std::fs::read_to_string(Path::new(&record.directory).join(".claude.json"))
        );
        assert!(
            rules(&f, id, "allow").contains(&format!("Read(/{}/**)", stage.display())),
            "{:?}",
            rules(&f, id, "allow")
        );
    }

    #[tokio::test]
    async fn a_start_on_a_machine_with_no_hub_gets_no_stage_no_flag_and_no_hub_rules() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);
        let home = tempfile::tempdir().unwrap();
        f.sessions
            .inner
            .git_home
            .set(home.path().to_path_buf())
            .unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let seen = seen(&f, id).await;
        assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
        assert!(!stage_of(&f).exists());
        assert!(rules(&f, id, "deny").is_empty());
    }

    mod lessons {
        use super::*;

        const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";

        fn put_lessons(home: &Path) {
            let refs = home.join(".claude/skills/one/references");
            std::fs::create_dir_all(&refs).unwrap();
            std::fs::write(
                refs.join("field-lessons.md"),
                "# one field lessons\n- from hub\n",
            )
            .unwrap();
        }

        async fn argv(f: &Fixture, id: SessionId) -> Vec<String> {
            Shown::until(f, id, |shown| shown.text.contains("args-done"))
                .await
                .args()
        }

        fn flag_values(args: &[String], flag: &str) -> Vec<String> {
            args.windows(2)
                .filter(|pair| pair[0] == flag)
                .map(|pair| pair[1].clone())
                .collect()
        }

        #[tokio::test]
        async fn a_default_account_session_with_a_hub_gets_the_lessons_files_prompt_and_grant() {
            let f = Fixture::new(ARGS).await;
            hub_in(f.home.path());
            put_lessons(f.home.path());
            f.sessions
                .inner
                .git_home
                .set(f.home.path().to_path_buf())
                .unwrap();

            let id = f.start().await;

            let folder = std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
            let args = argv(&f, id).await;
            assert_eq!(
                flag_values(&args, "--append-system-prompt"),
                [crate::lessons::lessons_prompt(&folder)]
            );
            assert!(flag_values(&args, "--plugin-dir").is_empty(), "{args:?}");
            assert_eq!(
                std::fs::read_to_string(crate::lessons::lessons_file(&folder, "one")).unwrap(),
                "# one field lessons\n- from hub\n"
            );
            assert_eq!(
                std::fs::read_to_string(crate::lessons::delivered_copy(&folder, "one")).unwrap(),
                "# one field lessons\n- from hub\n"
            );
            assert!(
                rules(&f, id, "allow")
                    .contains(&format!("Edit(/{}/lessons/*.md)", folder.display()))
            );
            assert!(
                rules(&f, id, "additionalDirectories")
                    .contains(&folder.join("lessons").to_string_lossy().into_owned())
            );
            assert!(
                !rules(&f, id, "additionalDirectories")
                    .iter()
                    .any(|dir| dir.ends_with("/foundry")),
            );
        }

        #[tokio::test]
        async fn a_data_dir_reached_through_a_link_gives_the_resolved_folder_in_the_prompt_and_grant()
         {
            let parent = tempfile::Builder::new()
                .prefix("fl")
                .tempdir_in("/tmp")
                .unwrap();
            std::fs::create_dir(parent.path().join("real")).unwrap();
            std::os::unix::fs::symlink(parent.path().join("real"), parent.path().join("l"))
                .unwrap();
            let f = Fixture::in_dir(ARGS, &parent.path().join("l")).await;
            hub_in(f.home.path());
            f.sessions
                .inner
                .git_home
                .set(f.home.path().to_path_buf())
                .unwrap();

            let id = f.start().await;

            let folder = std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
            assert_ne!(folder, crate::skills::folder(f.data.path(), id));
            let args = argv(&f, id).await;
            assert_eq!(
                flag_values(&args, "--append-system-prompt"),
                [crate::lessons::lessons_prompt(&folder)]
            );
            assert!(
                rules(&f, id, "allow")
                    .contains(&format!("Edit(/{}/lessons/*.md)", folder.display())),
                "{:?}",
                rules(&f, id, "allow")
            );
            assert!(
                rules(&f, id, "additionalDirectories")
                    .contains(&folder.join("lessons").to_string_lossy().into_owned())
            );
        }

        #[tokio::test]
        async fn a_session_on_a_machine_with_no_hub_gets_no_lessons_files_prompt_or_grant() {
            let f = Fixture::new(ARGS).await;
            f.sessions
                .inner
                .git_home
                .set(f.home.path().to_path_buf())
                .unwrap();

            let id = f.start().await;

            let args = argv(&f, id).await;
            assert!(
                flag_values(&args, "--append-system-prompt").is_empty(),
                "{args:?}"
            );
            assert!(flag_values(&args, "--plugin-dir").is_empty(), "{args:?}");
            assert!(rules(&f, id, "allow").is_empty());
            assert!(rules(&f, id, "additionalDirectories").is_empty());
            assert!(
                !crate::skills::folder(f.data.path(), id)
                    .join("lessons")
                    .exists()
            );
        }
    }
}

mod person_permissions {
    use foundry_proto::factory::{AccountKind, AccountStatus};
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::resume_on_its_account::{bound, replacement, resumed, settled};
    use super::start_on_an_account::{Held, SCRIPT, account, chosen, key, seen};
    use super::*;

    const FLAG: &str = "--dangerously-skip-permissions";
    const KEY: &str = "skipDangerousModePermissionPrompt";
    const GATEWAY: &str = "http://127.0.0.1:9/gateway";

    fn with_no_hub(f: &mut Fixture, gateway_url: Option<&str>) -> Held {
        let held = super::start_on_an_account::held_login(f, gateway_url);
        let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
        held
    }

    fn origin() -> Origin {
        Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(0x5c4e_d01e)),
            slot: EpochMs(1_766_400_000_000),
        }
    }

    async fn args(f: &Fixture, id: SessionId) -> Vec<String> {
        let settings = f.settings_file(id).display().to_string();
        let script = f.data.path().join("script.yaml").display().to_string();
        let text = seen(f, id).await;
        let shown = Shown { text }.args();
        let (fixture, given) = shown.split_at(2);
        assert_eq!(fixture, ["--script".to_string(), script]);
        given
            .iter()
            .cloned()
            .map(|arg| {
                if arg == settings {
                    "SETTINGS".into()
                } else {
                    arg
                }
            })
            .collect()
    }

    fn settings(f: &Fixture, id: SessionId) -> Value {
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
    }

    fn unasked(f: &Fixture, id: SessionId) -> Value {
        let mut expected = claude::settings_json(&f.curl_file(id));
        expected[KEY] = json!(true);
        expected
    }

    async fn assert_unasked_start_and_resume(f: &Fixture, account: Option<SessionAccount>) {
        let started = chosen(f, StartChoice::default()).await.unwrap();
        let old = settled(f, account);
        let outcome = resumed(f, old).await;
        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let again = replacement(f, old).unwrap().body.id;

        assert_eq!(
            args(f, started).await,
            ["--settings", "SETTINGS", FLAG, "--model", MODEL]
        );
        assert_eq!(
            args(f, again).await,
            [
                "--settings",
                "SETTINGS",
                FLAG,
                "--model",
                "old-model",
                "--resume",
                "conv-a"
            ]
        );
        assert_eq!(settings(f, started), unasked(f, started));
        assert_eq!(settings(f, again), unasked(f, again));
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_a_subscription_skip_permissions() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);

        assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_the_gateway_skip_permissions() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, Some(GATEWAY));

        assert_unasked_start_and_resume(&f, None).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_an_api_key_skip_permissions() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, None);
        let record = key(&f, AccountKind::ApiKey, AccountStatus::Ready);

        assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
    }

    #[tokio::test]
    async fn a_start_and_a_resume_on_an_endpoint_skip_permissions() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, None);
        let record = key(&f, AccountKind::Endpoint, AccountStatus::Ready);

        assert_unasked_start_and_resume(&f, bound(&record.identity, &record.directory)).await;
    }

    #[tokio::test]
    async fn a_scheduled_start_skips_permissions_and_refuses_what_is_still_asked() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(
            &f,
            StartChoice {
                origin: Some(origin()),
                ..StartChoice::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(
            args(&f, id).await,
            ["--settings", "SETTINGS", FLAG, "--model", MODEL]
        );
        let mut settings = settings(&f, id);
        assert_eq!(settings[KEY], true);
        let hooks = settings["hooks"].as_object_mut().unwrap();
        assert!(hooks.remove("PermissionRequest").is_some());
        assert_eq!(
            settings,
            unasked(&f, id),
            "the hook is all a scheduled session has that a person's does not"
        );
    }

    #[tokio::test]
    async fn a_scheduled_session_a_person_resumes_skips_permissions() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, Some(GATEWAY));
        let old = settled(&f, None);
        {
            let mut store = f.store.lock().unwrap();
            let mut record = store.session(old).unwrap().unwrap();
            record.body.origin = Some(origin());
            record.version = store.own_next_version().unwrap();
            store.apply(&AnyRecord::Session(record), f.me).unwrap();
        }

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let again = replacement(&f, old).unwrap().body.id;
        let args = args(&f, again).await;
        assert_eq!(args.iter().filter(|a| *a == FLAG).count(), 1, "{args:?}");
        assert_eq!(settings(&f, again), unasked(&f, again));
        assert_eq!(settings(&f, again)["hooks"].get("PermissionRequest"), None);
    }

    #[tokio::test]
    async fn a_person_s_session_has_nothing_else_a_factory_session_has() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, None);
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let args = args(&f, id).await;
        assert!(args.iter().any(|a| a == FLAG), "{args:?}");
        for factory in [
            "--setting-sources",
            "--strict-mcp-config",
            "--autocompact",
            "--permission-mode",
            "--tools",
        ] {
            assert!(!args.iter().any(|a| a == factory), "{factory}: {args:?}");
        }
        let settings = settings(&f, id);
        assert!(settings.get("sandbox").is_none(), "{settings}");
        assert!(settings.get("permissions").is_none(), "{settings}");
        let hooks = settings["hooks"].as_object().unwrap();
        let report = &hooks["Stop"][0]["hooks"][0]["command"];
        for (event, entries) in hooks {
            for entry in entries.as_array().unwrap() {
                for hook in entry["hooks"].as_array().unwrap() {
                    assert_eq!(&hook["command"], report, "{event} only reports");
                }
            }
        }
        let refusing = claude::factory_settings_json(&f.curl_file(id), None);
        assert_ne!(
            settings["hooks"].get("PermissionRequest"),
            refusing["hooks"].get("PermissionRequest")
        );
        assert_eq!(hooks.get("PermissionRequest"), None);
    }

    #[tokio::test]
    async fn nothing_is_written_into_the_person_s_own_claude_folder() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = with_no_hub(&mut f, None);
        let status = super::start_on_an_account::signed_in("d@example.com");
        std::fs::write(held.default.join("status.json"), status).unwrap();

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        assert_eq!(settings(&f, id)[KEY], true);
        let kept: Vec<_> = std::fs::read_dir(&held.default)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(kept, ["status.json"]);
        assert!(!f.home.path().join(".claude").exists());
        let state = std::fs::read_to_string(f.claude_json()).unwrap();
        assert!(!state.contains("ermissions"), "{state}");
    }

    #[tokio::test]
    async fn every_factory_kind_still_has_the_flag_once() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, Some(GATEWAY));
        for args in [
            factory::FactoryArgs::Local,
            factory::FactoryArgs::Watching,
            factory::FactoryArgs::Arbiter,
            factory::FactoryArgs::Council,
            factory::FactoryArgs::Thread,
        ] {
            let id = SessionId::random();
            let launch = factory::FactoryLaunch {
                provider: Provider::Claude,
                id,
                mark: factory::Mark {
                    owner: factory::MarkOwner::Director,
                    kind: Some(factory::MarkKind::Conversation),
                },
                effort: "high".into(),
                env: vec![],
                generation: 0,
                first_body: None,
                comment: None,
                args,
                hub: None,
                run: None,
                suite_elsewhere: false,
            };
            let prepared = f
                .sessions
                .inner
                .prepare_claude(
                    id,
                    WorkspaceId::random(),
                    f.worktree.path(),
                    None,
                    Kind::Factory(&launch).parts(),
                )
                .await
                .unwrap();
            let Agent::Claude(prepared) = prepared.agent else {
                panic!("a factory launch prepares Claude");
            };

            let (argv, _) = prepared.command(&[], MODEL, Some(&launch));

            assert_eq!(argv.iter().filter(|a| *a == FLAG).count(), 1, "{argv:?}");
            let refusing = claude::factory_settings_json(&f.curl_file(id), None);
            assert_eq!(settings(&f, id)[KEY], true);
            assert_eq!(
                settings(&f, id)["hooks"]["PermissionRequest"],
                refusing["hooks"]["PermissionRequest"]
            );
        }
    }

    #[tokio::test]
    async fn what_claude_code_still_asks_shows_as_waiting_for_the_person() {
        let mut f = Fixture::new(SCRIPT).await;
        with_no_hub(&mut f, Some(GATEWAY));
        let id = chosen(&f, StartChoice::default()).await.unwrap();
        let shown = args(&f, id).await;
        assert!(shown.iter().any(|a| a == FLAG), "{shown:?}");

        let asked = loopback_hook(
            &f,
            id,
            r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#,
        )
        .await;

        assert_eq!(asked, StatusCode::NO_CONTENT);
        f.until_state(id, SessionState::WaitingForYou).await;
    }
}

mod scheduled {
    use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
    use foundry_proto::ids::{ProjectId, ScheduleId};
    use foundry_proto::record::Origin;
    use foundry_proto::settings::OnLimit;
    use foundry_proto::units::EpochMs;

    use super::super::factory::{FactoryArgs, FactoryLaunch, Mark, MarkKind, MarkOwner};
    use super::*;

    const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0x5c4e_d01e));
    const SLOT: EpochMs = EpochMs(1_766_400_000_000);

    fn origin() -> Origin {
        Origin::Scheduled {
            schedule: SCHEDULE,
            slot: SLOT,
        }
    }

    fn scheduled() -> StartChoice {
        StartChoice {
            origin: Some(origin()),
            limit_minutes: Some(45),
            on_limit: Some(OnLimit::Notify),
            ..StartChoice::default()
        }
    }

    async fn start_scheduled(f: &Fixture) -> SessionId {
        f.sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &scheduled(),
            )
            .await
            .unwrap()
    }

    fn trail(f: &Fixture) -> Vec<TrailEvent> {
        f.store
            .lock()
            .unwrap()
            .slot_events(SCHEDULE, SLOT)
            .unwrap()
            .into_iter()
            .map(|held| {
                assert_eq!(held.owner, f.me);
                assert_eq!(held.body.schedule, SCHEDULE);
                assert_eq!(held.body.slot, SLOT);
                assert!(held.body.at.0 > 0);
                held.body.event
            })
            .collect()
    }

    fn every_event(store: &Mutex<Store>) -> Vec<ScheduleEvent> {
        store
            .lock()
            .unwrap()
            .schedule_events_since(EpochMs(0))
            .unwrap()
            .into_iter()
            .map(|held| held.body)
            .collect()
    }

    async fn until_trail(f: &Fixture, what: &str, done: impl Fn(&[TrailEvent]) -> bool) {
        until(what, || done(&trail(f))).await;
    }

    fn launch() -> FactoryLaunch {
        let project = ProjectId::random();
        FactoryLaunch {
            provider: Provider::Claude,
            id: SessionId::random(),
            mark: Mark {
                owner: MarkOwner::Project(project),
                kind: Some(MarkKind::Build),
            },
            effort: "high".into(),
            env: Vec::new(),
            generation: 0,
            first_body: None,
            comment: None,
            args: FactoryArgs::Local,
            hub: None,
            run: None,
            suite_elsewhere: false,
        }
    }

    fn prompt(conversation: &str, text: &str) -> &'static str {
        let body = serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": conversation,
            "transcript_path": format!("/t/{conversation}.jsonl"),
            "prompt": text,
        });
        Box::leak(body.to_string().into_boxed_str())
    }

    fn tool(command: &str) -> &'static str {
        let body = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": command},
        });
        Box::leak(body.to_string().into_boxed_str())
    }

    fn question(message: &str) -> &'static str {
        let body = serde_json::json!({
            "hook_event_name": "Notification",
            "message": message,
        });
        Box::leak(body.to_string().into_boxed_str())
    }

    #[test]
    fn a_scheduled_origin_with_factory_options_is_refused_and_every_other_pair_is_not() {
        let factory = launch();
        assert!(refuse_scheduled_factory(None, None).is_ok());
        assert!(refuse_scheduled_factory(Some(origin()), None).is_ok());
        assert!(refuse_scheduled_factory(None, Some(&factory)).is_ok());
        let refused = refuse_scheduled_factory(Some(origin()), Some(&factory)).unwrap_err();
        assert!(
            matches!(refused, SessionError::ScheduledFactory),
            "{refused}"
        );
        assert_eq!(
            refused.to_string(),
            "a scheduled session never starts with factory options"
        );
    }

    #[tokio::test]
    async fn a_scheduled_start_skips_permissions_with_no_factory_options() {
        let f = Fixture::new("- print_args\n- print: ARGS-DONE\n- wait_input\n").await;
        let plain = f.start().await;
        let id = start_scheduled(&f).await;

        let shown = Shown::until(&f, id, |s| s.text.contains("ARGS-DONE")).await;
        let args = shown.args();
        let flags = args
            .iter()
            .filter(|a| *a == "--dangerously-skip-permissions")
            .count();
        assert_eq!(flags, 1, "{args:?}");
        for factory in [
            "--effort",
            "--setting-sources",
            "--strict-mcp-config",
            "--autocompact",
        ] {
            assert!(!args.iter().any(|a| a == factory), "{factory}: {args:?}");
        }
        assert!(args.iter().any(|a| a == "--settings"), "{args:?}");

        let settings_of = |id: SessionId| {
            let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
            text.replace(&f.curl_file(id).display().to_string(), "CURL")
                .replace(&id.to_string(), "ID")
        };
        let mut settings: serde_json::Value = serde_json::from_str(&settings_of(id)).unwrap();
        let persons: serde_json::Value = serde_json::from_str(&settings_of(plain)).unwrap();
        assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
        assert_eq!(settings.get("sandbox"), None);
        let hooks = settings["hooks"].as_object_mut().unwrap();
        assert!(hooks.remove("PermissionRequest").is_some());
        assert_eq!(settings, persons);
    }

    mod permission_requests {
        use std::process::{Command, Stdio};

        use serde_json::{Value, json};

        use super::*;

        async fn fixture() -> Fixture {
            Fixture::in_dir("- wait_input\n", &std::env::temp_dir()).await
        }

        async fn prepared(f: &Fixture, kind: Kind<'_>) -> (bool, Value) {
            let id = SessionId::random();
            let prepared = f
                .sessions
                .inner
                .clone()
                .prepare_claude(
                    id,
                    WorkspaceId::random(),
                    f.worktree.path(),
                    None,
                    kind.parts(),
                )
                .await
                .unwrap_or_else(|e| panic!("{e}"));
            let Agent::Claude(launch) = prepared.agent else {
                panic!("the session is not a Claude one");
            };
            let settings = std::fs::read(f.settings_file(id)).unwrap();
            (
                launch.skips_permissions,
                serde_json::from_slice(&settings).unwrap(),
            )
        }

        async fn entry(f: &Fixture) -> Value {
            let (_, settings) = prepared(f, Kind::Plain(&scheduled())).await;
            let entries = settings["hooks"]["PermissionRequest"].as_array().cloned();
            let mut entries = entries.expect("a scheduled session has a PermissionRequest hook");
            assert_eq!(entries.len(), 1, "{entries:?}");
            entries.remove(0)
        }

        #[tokio::test]
        async fn a_scheduled_start_has_the_hook_and_one_a_person_starts_or_resumes_has_none() {
            let f = fixture().await;
            let resume = Resume {
                workspace: WorkspaceId::random(),
                model: MODEL.into(),
                from: SessionId::random(),
                name: None,
                folder: None,
                conversation: "conv-1".into(),
                transcript: None,
                account: None,
                provider: Provider::Claude,
            };

            for (start, kind, refuses) in [
                ("scheduled", Kind::Plain(&scheduled()), true),
                ("a person's", Kind::Plain(&StartChoice::default()), false),
                ("resumed", Kind::Resume(&resume), false),
            ] {
                let (skips, settings) = prepared(&f, kind).await;

                assert!(skips, "{start}");
                assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
                assert_eq!(settings.get("sandbox"), None, "{start}");
                assert_eq!(
                    settings["hooks"].get("PermissionRequest").is_some(),
                    refuses,
                    "{start}"
                );
            }
        }

        fn answered(entry: &Value, payload: &str, posted: bool) -> (String, Value) {
            let dir = tempfile::tempdir().unwrap();
            let body = dir.path().join("body");
            let curl = dir.path().join("curl");
            let exit = if posted { 0 } else { 22 };
            let stub = format!("#!/bin/sh\ncat > '{}'\nexit {exit}\n", body.display());
            std::fs::write(&curl, stub).unwrap();
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = std::env::var("PATH").unwrap();
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(entry["hooks"][0]["command"].as_str().unwrap())
                .env("PATH", format!("{}:{path}", dir.path().display()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(payload.as_bytes()).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
            (
                std::fs::read_to_string(body).unwrap(),
                serde_json::from_slice(&output.stdout).unwrap(),
            )
        }

        #[tokio::test]
        async fn one_is_posted_and_refused_whatever_the_post_did() {
            let f = fixture().await;
            let entry = entry(&f).await;
            let payload = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;

            for posted in [true, false] {
                let (body, answer) = answered(&entry, payload, posted);

                assert_eq!(body, payload);
                let decision = &answer["hookSpecificOutput"]["decision"];
                let message = &decision["message"];
                assert!(message.is_string(), "{answer}");
                assert_eq!(
                    answer,
                    json!({"hookSpecificOutput": {
                        "hookEventName": "PermissionRequest",
                        "decision": {"behavior": "deny", "message": message},
                    }})
                );
            }
        }

        #[tokio::test]
        async fn the_refusal_says_nobody_answers_and_what_to_do_instead() {
            let f = fixture().await;
            let (_, answer) = answered(&entry(&f).await, "{}", true);
            let message = answer["hookSpecificOutput"]["decision"]["message"]
                .as_str()
                .unwrap();

            for words in ["nobody", "did not run", "another way", "last message"] {
                assert!(message.contains(words), "{words}: {message}");
            }
            assert!(!message.contains("FACTORY"), "{message}");
        }

        #[tokio::test]
        async fn every_tool_but_the_agent_s_question_is_refused() {
            let f = fixture().await;

            assert_eq!(entry(&f).await["matcher"], "^(?!AskUserQuestion$)");
        }

        #[tokio::test]
        async fn a_question_the_agent_asks_is_waiting_for_you() {
            let f = Fixture::new("- wait_input\n").await;
            let id = start_scheduled(&f).await;
            let asks =
                r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{}}"#;

            for body in [
                prompt("conv-1", "go"),
                asks,
                question("Claude needs your attention"),
            ] {
                assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
            }

            f.until_state(id, SessionState::WaitingForYou).await;
        }
    }

    #[tokio::test]
    async fn a_scheduled_session_record_holds_its_origin_and_a_plain_one_holds_none() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        let plain = f.start().await;
        let prompted = start_on(&f, "hello").await;

        assert_eq!(f.record(id).unwrap().body.origin, Some(origin()));
        assert_eq!(f.record(plain).unwrap().body.origin, None);
        assert_eq!(f.record(prompted).unwrap().body.origin, None);
    }

    #[tokio::test]
    async fn a_scheduled_start_writes_started_once_with_its_limit() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        until_trail(&f, "started", |t| !t.is_empty()).await;
        settle().await;
        assert_eq!(
            trail(&f),
            [TrailEvent::Started {
                session: id,
                limit_minutes: 45,
                on_limit: OnLimit::Notify,
            }]
        );
    }

    #[tokio::test]
    async fn the_first_prompt_is_first_prompt_with_its_transcript_and_a_later_one_is_prompted() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        fail_next_writes(&f, 1);
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "second")).await,
            StatusCode::NO_CONTENT
        );

        let firsts: Vec<TrailEvent> = trail(&f)
            .into_iter()
            .filter(|e| matches!(e, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
            .collect();
        assert_eq!(
            firsts,
            [
                TrailEvent::FirstPrompt {
                    transcript: Some("/t/conv-1.jsonl".into())
                },
                TrailEvent::Prompted,
            ]
        );
        assert!(trail(&f).contains(&TrailEvent::State {
            to: TrailState::Working,
            waiting_for: None,
        }));
    }

    #[tokio::test]
    async fn a_question_after_a_tool_is_waiting_for_you_naming_that_tool() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        for body in [prompt("conv-1", "go"), tool("ls"), question("May I?")] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }

        let states: Vec<TrailEvent> = trail(&f)
            .into_iter()
            .filter(|e| matches!(e, TrailEvent::State { .. }))
            .collect();
        assert_eq!(
            states.last(),
            Some(&TrailEvent::State {
                to: TrailState::WaitingForYou,
                waiting_for: Some("Bash".into()),
            })
        );
    }

    #[tokio::test]
    async fn a_scheduled_session_that_exits_writes_ended_with_its_code() {
        let f = Fixture::new("- wait_input\n- exit: 3\n").await;
        let id = start_scheduled(&f).await;
        f.enter(id).await;

        until_trail(&f, "ended", |t| {
            t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
        })
        .await;
        let trail = trail(&f);
        assert!(
            trail.contains(&TrailEvent::Ended { code: Some(3) }),
            "{trail:?}"
        );
        assert!(trail.contains(&TrailEvent::State {
            to: TrailState::Failed,
            waiting_for: None,
        }));
    }

    fn ends(f: &Fixture) -> Vec<TrailEvent> {
        trail(f)
            .into_iter()
            .filter(|e| matches!(e, TrailEvent::Ended { .. }))
            .collect()
    }

    const ENDS_BY_ITS_HOOK: &str =
        "- wait_input\n- hook: {event: SessionEnd}\n- wait_input\n- exit: 0\n";

    #[tokio::test]
    async fn a_session_that_finishes_by_its_end_hook_then_exits_writes_ended_once() {
        let f = Fixture::new(ENDS_BY_ITS_HOOK).await;
        let id = start_scheduled(&f).await;
        f.enter(id).await;
        f.until_state(id, SessionState::Finished).await;
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
    }

    #[tokio::test]
    async fn an_exit_applied_again_after_a_restart_writes_no_second_ended() {
        let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);

        std::fs::write(f.settings_file(id), "{}").unwrap();
        restart(&mut f).await;
        until("its files to go again", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
    }

    #[tokio::test]
    async fn a_trail_that_cannot_be_read_at_the_first_prompt_is_read_again_before_it_is_written() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::SlotEvents, 1);
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );

        assert_eq!(f.store.lock().unwrap().failing(Op::SlotEvents), 0);
        assert_eq!(prompts(&f), [first_prompt()]);
    }

    #[tokio::test]
    async fn a_background_tasks_notice_is_no_prompt_and_still_sets_the_session_to_work() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        let stop = r#"{"hook_event_name":"Stop","session_id":"conv-1"}"#;
        for body in [prompt("conv-1", "first"), stop] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }
        f.until_state(id, SessionState::Idle).await;

        let notice = "<task-notification>\n<task-id>bt5c8fuom</task-id>\n</task-notification>";
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", notice)).await,
            StatusCode::NO_CONTENT
        );
        f.until_state(id, SessionState::Working).await;
        assert_eq!(prompts(&f), [first_prompt()]);

        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "mine now")).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(prompts(&f), [first_prompt(), TrailEvent::Prompted]);
    }

    #[tokio::test]
    async fn a_slot_with_a_row_this_build_cannot_read_still_takes_its_prompt_and_its_end() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;
        limit::spoil_slot(&f, SCHEDULE, SLOT);

        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );
        f.until_state(id, SessionState::Working).await;
        assert_eq!(readable(&f, prompted_or_first), [first_prompt()]);

        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        let ended = |e: &TrailEvent| matches!(e, TrailEvent::Ended { .. });
        assert_eq!(readable(&f, ended), [TrailEvent::Ended { code: Some(0) }]);
    }

    fn prompted_or_first(event: &TrailEvent) -> bool {
        matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted)
    }

    fn readable(f: &Fixture, wanted: impl Fn(&TrailEvent) -> bool) -> Vec<TrailEvent> {
        let store = f.store.lock().unwrap();
        let held = store.readable_slot_events(SCHEDULE, SLOT).unwrap();
        held.into_iter()
            .map(|held| held.body.event)
            .filter(wanted)
            .collect()
    }

    #[tokio::test]
    async fn a_first_prompt_that_cannot_be_written_is_written_once_the_store_answers() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::ApplyFactory, 2);
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );

        assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
        assert_eq!(prompts(&f), [first_prompt()]);
    }

    fn last_state(f: &Fixture) -> Option<TrailEvent> {
        trail(f)
            .into_iter()
            .rfind(|e| matches!(e, TrailEvent::State { .. }))
    }

    #[tokio::test]
    async fn a_question_names_no_tool_used_before_the_newest_prompt() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        for body in [
            prompt("conv-1", "go"),
            tool("ls"),
            prompt("conv-1", "again"),
            question("May I?"),
        ] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }

        assert_eq!(
            last_state(&f),
            Some(TrailEvent::State {
                to: TrailState::WaitingForYou,
                waiting_for: None,
            })
        );
    }

    #[tokio::test]
    async fn a_question_with_no_tool_since_the_prompt_names_none() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        for body in [prompt("conv-1", "go"), question("May I?")] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }

        assert_eq!(
            last_state(&f),
            Some(TrailEvent::State {
                to: TrailState::WaitingForYou,
                waiting_for: None,
            })
        );
    }

    fn prompts(f: &Fixture) -> Vec<TrailEvent> {
        trail(f)
            .into_iter()
            .filter(|e| matches!(e, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
            .collect()
    }

    fn first_prompt() -> TrailEvent {
        TrailEvent::FirstPrompt {
            transcript: Some("/t/conv-1.jsonl".into()),
        }
    }

    #[tokio::test]
    async fn a_retried_first_hook_writes_only_first_prompt() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        fail_next_writes(&f, 2);
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        assert_eq!(prompts(&f), [first_prompt()]);
    }

    async fn restart(f: &mut Fixture) {
        stopped(f).await;
        adopted(f).await;
    }

    async fn stopped(f: &mut Fixture) {
        f.server.abort();
        let _ = (&mut f.server).await;
        let new = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        drop(std::mem::replace(&mut f.sessions, new));
    }

    async fn adopted(f: &mut Fixture) {
        f.sessions.adopt().await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
            .await
            .unwrap();
        let router = f.sessions.router();
        f.server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    }

    #[tokio::test]
    async fn a_daemon_restart_between_the_first_prompt_and_the_next_still_writes_prompted() {
        let mut f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "first")).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(prompts(&f), [first_prompt()]);

        restart(&mut f).await;
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "second")).await,
            StatusCode::NO_CONTENT
        );

        assert_eq!(prompts(&f), [first_prompt(), TrailEvent::Prompted]);
    }

    async fn no_restore(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    #[tokio::test]
    async fn a_resumed_scheduled_session_has_no_origin_and_writes_no_trail() {
        let f = Fixture::new("- wait_input\n").await;
        let transcript = f.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let old = SessionId::random();
        {
            let mut store = f.store.lock().unwrap();
            let record = Record {
                owner: f.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Session {
                    id: old,
                    workspace: WorkspaceId::random(),
                    terminal: foundry_proto::ids::TerminalId::random(),
                    model: "old-model".into(),
                    ran_model: None,
                    state: SessionState::Finished,
                    name: Some("kept".into()),
                    since: Some(crate::wall::system_ms()),
                    folder: Some(f.worktree.path().to_string_lossy().into_owned()),
                    conversation: Some("conv-a".into()),
                    transcript: Some(transcript.to_string_lossy().into_owned()),
                    resumed_from: None,
                    account: None,
                    provider: foundry_proto::factory::Provider::Claude,
                    run: None,
                    origin: Some(origin()),
                    director_thread: false,
                    cut_off: false,
                },
            };
            store.apply(&AnyRecord::Session(record), f.me).unwrap();
        }

        let worktree = f.worktree.path().to_path_buf();
        let sessions = &f.sessions;
        let outcome = sessions
            .unsettle(old, no_restore, |resume| async move {
                sessions.start_resumed(&worktree, &resume).await
            })
            .await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new: Vec<Record<Session>> = f
            .store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .filter(|r| r.body.resumed_from == Some(old))
            .collect();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].body.origin, None);
        settle().await;
        assert_eq!(trail(&f), []);
    }

    #[tokio::test]
    async fn an_unscheduled_session_writes_no_trail() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = f.start().await;
        for body in [prompt("conv-1", "go"), tool("ls"), question("May I?")] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }
        f.enter(id).await;
        until("the session to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;
        settle().await;

        assert_eq!(every_event(&f.store), []);
    }

    #[tokio::test]
    async fn no_trail_record_holds_a_prompt_a_question_or_a_tool_input() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        let markers = [
            "MARKER-FIRST-PROMPT-71",
            "MARKER-LATER-PROMPT-72",
            "MARKER-QUESTION-73",
            "MARKER-TOOL-INPUT-74",
        ];
        for body in [
            prompt("conv-1", markers[0]),
            prompt("conv-1", markers[1]),
            tool(markers[3]),
            question(markers[2]),
        ] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }
        f.enter(id).await;
        until_trail(&f, "ended", |t| {
            t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
        })
        .await;

        let events = every_event(&f.store);
        assert!(events.len() >= 5, "{events:?}");
        let written = serde_json::to_string(&events).unwrap();
        for marker in markers {
            assert!(!written.contains(marker), "{marker} in {written}");
        }
    }

    #[tokio::test]
    async fn a_machine_that_holds_a_scheduled_session_by_sync_writes_no_trail_of_its_own() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "go")).await,
            StatusCode::NO_CONTENT
        );
        until_trail(&f, "prompted", |t| {
            t.iter()
                .any(|e| matches!(e, TrailEvent::FirstPrompt { .. }))
        })
        .await;

        let other = Fixture::new("- wait_input\n").await;
        assert_ne!(other.me, f.me);
        let held = f.store.lock().unwrap().since(f.me, 0).unwrap();
        for record in &held {
            other.store.lock().unwrap().apply(record, f.me).unwrap();
        }
        let factory = f
            .store
            .lock()
            .unwrap()
            .factory_since(f.me, 0, usize::MAX)
            .unwrap();
        for record in &factory {
            other
                .store
                .lock()
                .unwrap()
                .apply_factory(record, f.me)
                .unwrap();
        }
        assert_eq!(
            other
                .store
                .lock()
                .unwrap()
                .session(id)
                .unwrap()
                .unwrap()
                .body
                .origin,
            Some(origin())
        );

        other.sessions.adopt().await;
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
        );
        for body in [prompt("conv-1", "again"), question("May I?")] {
            let _ = hooks::hook(
                State(other.sessions.inner.clone()),
                ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
                UrlPath(id.to_string()),
                headers.clone(),
                Bytes::from_static(body.as_bytes()),
            )
            .await;
        }
        settle().await;

        let theirs: Vec<MachineId> = other
            .store
            .lock()
            .unwrap()
            .schedule_events_since(EpochMs(0))
            .unwrap()
            .into_iter()
            .map(|held| held.owner)
            .collect();
        assert!(!theirs.is_empty());
        assert!(theirs.iter().all(|owner| *owner == f.me), "{theirs:?}");
        assert_eq!(theirs.len(), every_event(&f.store).len());
    }

    fn started(f: &Fixture) -> Vec<TrailEvent> {
        trail(f)
            .into_iter()
            .filter(|e| matches!(e, TrailEvent::Started { .. }))
            .collect()
    }

    fn live_session_records(f: &Fixture) -> usize {
        f.store
            .lock()
            .unwrap()
            .since(f.me, 0)
            .unwrap()
            .iter()
            .filter(|record| matches!(record, AnyRecord::Session(held) if !held.deleted))
            .count()
    }

    fn session_records(f: &Fixture) -> usize {
        f.store
            .lock()
            .unwrap()
            .since(f.me, 0)
            .unwrap()
            .iter()
            .filter(|record| matches!(record, AnyRecord::Session(_)))
            .count()
    }

    #[tokio::test]
    async fn a_started_that_cannot_be_written_fails_the_start_and_leaves_no_session_record() {
        let f = Fixture::new("- wait_input\n").await;
        f.store.lock().unwrap().fail(Op::ApplyFactory, 1);
        let start = f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &scheduled(),
            )
            .await;
        settle().await;

        assert!(start.is_err());
        assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
        assert_eq!(live_session_records(&f), 0);
        assert_eq!(session_records(&f), 0);
        assert_eq!(started(&f), []);
    }

    #[tokio::test]
    async fn a_session_record_that_cannot_be_written_writes_no_started() {
        let f = Fixture::new("- wait_input\n").await;
        f.store.lock().unwrap().fail(Op::Apply("session"), 1);
        let start = f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &scheduled(),
            )
            .await;
        settle().await;

        assert!(start.is_err());
        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        assert_eq!(live_session_records(&f), 0);
        assert_eq!(started(&f), []);
    }

    #[tokio::test]
    async fn a_started_is_written_with_the_session_record_that_holds_its_origin() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        assert_eq!(f.record(id).unwrap().body.origin, Some(origin()));
        assert_eq!(
            started(&f),
            [TrailEvent::Started {
                session: id,
                limit_minutes: 45,
                on_limit: OnLimit::Notify,
            }]
        );
        let since = f.record(id).unwrap().body.since.unwrap();
        assert_eq!(
            times_of(&f, |e| matches!(e, TrailEvent::Started { .. })),
            [EpochMs(since)]
        );
    }

    fn times_of(f: &Fixture, which: impl Fn(&TrailEvent) -> bool) -> Vec<EpochMs> {
        every_event(&f.store)
            .into_iter()
            .filter(|held| which(&held.event))
            .map(|held| held.at)
            .collect()
    }

    const RETRIED_FOR_MS: u64 = 1_000;

    #[tokio::test]
    async fn a_prompt_whose_record_is_written_on_a_retry_keeps_the_time_the_hook_arrived() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::Apply("session"), 4);
        let arrived = crate::wall::system_ms();
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "go")).await,
            StatusCode::NO_CONTENT
        );
        until_trail(&f, "the first prompt and its state", |t| {
            t.iter()
                .any(|e| matches!(e, TrailEvent::FirstPrompt { .. }))
                && t.iter().any(|e| matches!(e, TrailEvent::State { .. }))
        })
        .await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        let since = f.record(id).unwrap().body.since.unwrap();
        assert!(since < arrived + RETRIED_FOR_MS, "{since} {arrived}");
        let first = times_of(&f, |e| matches!(e, TrailEvent::FirstPrompt { .. }));
        let state = times_of(&f, |e| matches!(e, TrailEvent::State { .. }));
        assert_eq!(first, [EpochMs(since)]);
        assert_eq!(state, [EpochMs(since)]);
    }

    #[tokio::test]
    async fn an_exit_whose_record_is_written_on_a_retry_keeps_the_time_of_the_exit() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::Apply("session"), 4);
        let exited = crate::wall::system_ms();
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        let since = f.record(id).unwrap().body.since.unwrap();
        assert!(since < exited + RETRIED_FOR_MS, "{since} {exited}");
        assert_eq!(
            times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
            [EpochMs(since)]
        );
    }

    #[tokio::test]
    async fn an_exit_after_the_end_hook_is_stamped_with_the_exit_not_the_hook() {
        let f = Fixture::new(ENDS_BY_ITS_HOOK).await;
        let id = start_scheduled(&f).await;
        f.enter(id).await;
        f.until_state(id, SessionState::Finished).await;
        let finished = f.record(id).unwrap().body.since.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        let exited = crate::wall::system_ms();
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        let ended = times_of(&f, |e| matches!(e, TrailEvent::Ended { .. }));
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert!(ended[0].0 >= exited, "{ended:?} {exited} {finished}");
    }

    #[tokio::test]
    async fn an_ended_left_unwritten_at_a_restart_keeps_the_time_the_session_ended() {
        let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);
        f.enter(id).await;
        f.until_state(id, SessionState::Finished).await;
        let finished = f.record(id).unwrap().body.since.unwrap();
        tokio::time::sleep(Duration::from_millis(RETRIED_FOR_MS)).await;
        assert!(!f.files_gone(id));
        assert!(ends(&f).is_empty());

        restart(&mut f).await;
        f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(
            times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
            [EpochMs(finished)]
        );
    }

    #[tokio::test]
    async fn an_exit_read_and_written_after_an_outage_keeps_the_time_of_the_exit() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::Since, 4);
        f.store.lock().unwrap().fail(Op::Apply("session"), 4);
        let exited = crate::wall::system_ms();
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Since), 0);
        let since = f.record(id).unwrap().body.since.unwrap();
        assert!(since < exited + RETRIED_FOR_MS, "{since} {exited}");
        assert_eq!(
            times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
            [EpochMs(since)]
        );
    }

    #[tokio::test]
    async fn a_working_session_whose_exit_is_found_at_a_restart_ends_when_it_is_found() {
        let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "go")).await,
            StatusCode::NO_CONTENT
        );
        f.until_state(id, SessionState::Working).await;
        let working = f.record(id).unwrap().body.since.unwrap();
        let terminal = f.record(id).unwrap().body.terminal;

        stopped(&mut f).await;
        f.enter(id).await;
        until("the terminal to end", || {
            f.store
                .lock()
                .unwrap()
                .terminal(terminal)
                .unwrap()
                .is_some_and(|t| has_ended(&t))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let found = crate::wall::system_ms();
        adopted(&mut f).await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;

        let since = f.record(id).unwrap().body.since.unwrap();
        assert!(since >= found, "{since} {found} {working}");
        assert_eq!(
            times_of(&f, |e| matches!(e, TrailEvent::Ended { .. })),
            [EpochMs(since)]
        );
    }

    async fn working_and_quiet(f: &Fixture) -> SessionId {
        let id = start_scheduled(f).await;
        assert_eq!(
            loopback_hook(f, id, prompt("conv-1", "go")).await,
            StatusCode::NO_CONTENT
        );
        f.until_state(id, SessionState::Working).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        id
    }

    #[tokio::test]
    async fn a_stall_written_on_a_retry_keeps_the_time_the_session_went_quiet() {
        let f = Fixture::new("- wait_input\n").await;
        let id = working_and_quiet(&f).await;

        tokio::time::pause();
        settle().await;
        fail_next_writes(&f, 1);
        let stalled = crate::wall::system_ms();
        tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
        until_paused("the first stall write to fail", || {
            f.store.lock().unwrap().failing(Op::Apply("session")) == 0
        })
        .await;
        std::thread::sleep(Duration::from_millis(RETRIED_FOR_MS));
        for _ in 0..200 {
            if f.state(id) == Some(SessionState::Stuck) {
                break;
            }
            settle().await;
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        assert_eq!(f.state(id), Some(SessionState::Stuck));
        tokio::time::resume();
        until_trail(&f, "the stall", |t| {
            t.iter().any(|e| {
                matches!(
                    e,
                    TrailEvent::State {
                        to: TrailState::Stuck,
                        ..
                    }
                )
            })
        })
        .await;

        let since = f.record(id).unwrap().body.since.unwrap();
        assert!(since < stalled + RETRIED_FOR_MS, "{since} {stalled}");
        assert_eq!(
            times_of(&f, |e| matches!(
                e,
                TrailEvent::State {
                    to: TrailState::Stuck,
                    ..
                }
            )),
            [EpochMs(since)]
        );
    }

    #[tokio::test]
    async fn a_session_silent_past_the_stuck_wait_writes_one_stuck_state() {
        let f = Fixture::new("- wait_input\n").await;
        let id = working_and_quiet(&f).await;

        tokio::time::pause();
        settle().await;
        tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
        until_paused("the session to be stuck", || {
            f.state(id) == Some(SessionState::Stuck)
        })
        .await;
        tokio::time::resume();
        settle().await;

        let stuck: Vec<_> = trail(&f)
            .into_iter()
            .filter(|e| {
                matches!(
                    e,
                    TrailEvent::State {
                        to: TrailState::Stuck,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(
            stuck,
            [TrailEvent::State {
                to: TrailState::Stuck,
                waiting_for: None,
            }]
        );
    }

    #[tokio::test]
    async fn a_turn_that_ends_writes_an_idle_state() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;

        for body in [prompt("conv-1", "go"), r#"{"hook_event_name":"Stop"}"#] {
            assert_eq!(loopback_hook(&f, id, body).await, StatusCode::NO_CONTENT);
        }
        f.until_state(id, SessionState::Idle).await;

        assert_eq!(
            last_state(&f),
            Some(TrailEvent::State {
                to: TrailState::Idle,
                waiting_for: None,
            })
        );
    }

    #[tokio::test]
    async fn an_ended_that_cannot_be_written_is_written_once_the_store_answers() {
        let f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::ApplyFactory, 2);
        f.enter(id).await;

        until_trail(&f, "ended", |t| {
            t.iter().any(|e| matches!(e, TrailEvent::Ended { .. }))
        })
        .await;
        until("its files to go", || f.files_gone(id)).await;
        settle().await;
        assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
        let since = f.record(id).unwrap().body.since.unwrap();
        let ended: Vec<EpochMs> = every_event(&f.store)
            .into_iter()
            .filter(|held| matches!(held.event, TrailEvent::Ended { .. }))
            .map(|held| held.at)
            .collect();
        assert_eq!(ended, [EpochMs(since)]);
    }

    #[tokio::test]
    async fn a_state_that_cannot_be_written_still_moves_the_session() {
        let f = Fixture::new("- wait_input\n").await;
        let id = start_scheduled(&f).await;
        until_trail(&f, "started", |t| !t.is_empty()).await;

        f.store.lock().unwrap().fail(Op::ApplyFactory, 1);
        assert_eq!(
            loopback_hook(&f, id, prompt("conv-1", "go")).await,
            StatusCode::NO_CONTENT
        );

        f.until_state(id, SessionState::Working).await;
        assert_eq!(f.store.lock().unwrap().failing(Op::ApplyFactory), 0);
    }

    #[tokio::test]
    async fn an_ended_whose_trail_cannot_be_read_is_read_again_before_it_is_written() {
        let mut f = Fixture::new("- wait_input\n- exit: 0\n").await;
        let id = start_scheduled(&f).await;
        f.enter(id).await;
        until("its files to go", || f.files_gone(id)).await;
        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);

        std::fs::write(f.settings_file(id), "{}").unwrap();
        f.store.lock().unwrap().fail(Op::SlotEvents, 1);
        restart(&mut f).await;
        until("its files to go again", || f.files_gone(id)).await;
        settle().await;

        assert_eq!(f.store.lock().unwrap().failing(Op::SlotEvents), 0);
        assert_eq!(ends(&f), [TrailEvent::Ended { code: Some(0) }]);
    }
}

pub(super) mod issued_keys {
    use std::collections::VecDeque;

    use foundry_proto::factory::KeysMode;

    use super::optional_gateway::{own_login, refused};
    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::{Edit, GATEWAY_MANAGEMENT, GATEWAY_URL};
    use crate::session_keys::{Answer, Refusal, SessionKeys, Transport, Unreached};

    const GATEWAY_AT: &str = "http://127.0.0.1:9/gateway";
    const AUTH: &str = "sk-ant-oat-inherited-auth-6631";
    const API: &str = "sk-ant-api-inherited-key-7742";
    const NOT_ENROLLED: &str = "sessions cannot start: this machine is not enrolled with the gateway (run `foundryd keys show` and enroll it)";
    const REVOKED: &str = "sessions cannot start: the gateway has revoked this machine";
    const STALE: &str =
        "sessions cannot start: this machine's clock is more than 2 minutes off the gateway's";
    const NOT_ISSUED: &str =
        "sessions cannot start: the gateway did not issue a session key; see the daemon log";
    const HELPED: &str = "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_API_KEY
- print_env: CLAUDE_CODE_API_KEY_HELPER_TTL_MS
- print: STARTED
- wait_input
- key_helper
- print: FIRST
- wait_input
- key_helper
- print: SECOND
- wait_input
";

    #[derive(Default)]
    pub(in crate::sessions) struct Issuer {
        urls: Mutex<Vec<String>>,
        asked: Mutex<Vec<(String, String)>>,
        minted: Mutex<Vec<String>>,
        queued: Mutex<VecDeque<(u16, String)>>,
    }

    impl Issuer {
        pub(in crate::sessions) fn queue(&self, status: u16, body: &str) {
            lock(&self.queued).push_back((status, body.to_owned()));
        }

        pub(in crate::sessions) fn urls(&self) -> Vec<String> {
            lock(&self.urls).clone()
        }

        pub(in crate::sessions) fn issues(&self) -> usize {
            self.urls()
                .iter()
                .filter(|url| url.ends_with("/v0/foundry/session-keys"))
                .count()
        }

        pub(in crate::sessions) fn revokes(&self) -> usize {
            self.urls()
                .iter()
                .filter(|url| url.ends_with("/revoke"))
                .count()
        }

        pub(in crate::sessions) fn minted(&self) -> Vec<String> {
            lock(&self.minted).clone()
        }

        fn asked_on(&self, route: &str) -> Vec<String> {
            lock(&self.asked)
                .iter()
                .filter(|(url, _)| url.ends_with(route))
                .map(|(_, session)| session.clone())
                .collect()
        }

        pub(in crate::sessions) fn issued_for(&self) -> Vec<String> {
            self.asked_on("/v0/foundry/session-keys")
        }

        pub(in crate::sessions) fn revoked_for(&self) -> Vec<String> {
            self.asked_on("/revoke")
        }
    }

    impl Transport for Issuer {
        fn post(
            &self,
            url: &str,
            _: &[(&'static str, String)],
            body: &[u8],
        ) -> Result<Answer, Unreached> {
            lock(&self.urls).push(url.to_owned());
            let session = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|asked| asked["session"].as_str().map(str::to_owned))
                .unwrap_or_default();
            lock(&self.asked).push((url.to_owned(), session));
            let answer = |status: u16, body: String| {
                Ok(Answer {
                    status,
                    retry_after: None,
                    body: body.into_bytes(),
                })
            };
            if url.ends_with("/revoke") {
                return answer(204, String::new());
            }
            if let Some((status, body)) = lock(&self.queued).pop_front() {
                return answer(status, body);
            }
            let key = format!(
                "fsk_{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            lock(&self.minted).push(key.clone());
            answer(
                200,
                format!(
                    r#"{{"key":"{key}","expires_at":"2026-12-20T12:00:00Z","ttl_seconds":3600,"epoch":1}}"#
                ),
            )
        }
    }

    pub(in crate::sessions) struct Keyed {
        pub(in crate::sessions) issuer: Arc<Issuer>,
        pub(in crate::sessions) clock: Arc<FakeClock>,
        pub(in crate::sessions) keys: Arc<SessionKeys>,
    }

    pub(in crate::sessions) fn keyed(mode: KeysMode, data: &Path) -> Keyed {
        let issuer = Arc::new(Issuer::default());
        let clock = Arc::new(FakeClock::new());
        let keys = Arc::new(
            SessionKeys::new(
                clock.clone(),
                issuer.clone(),
                crate::join::Keys::open(Arc::new(MemorySecrets::default())).unwrap(),
            )
            .with_mode(mode, data),
        );
        Keyed {
            issuer,
            clock,
            keys,
        }
    }

    async fn serve_on(f: &mut Fixture, listener: tokio::net::TcpListener) {
        let router = f.sessions.router();
        f.server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    }

    async fn rebuild(
        f: &mut Fixture,
        config: Config,
        secrets: Arc<dyn Secrets>,
        mode: KeysMode,
    ) -> Keyed {
        f.server.abort();
        let _ = (&mut f.server).await;
        let keyed = keyed(mode, f.data.path());
        f.sessions = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            config,
        )
        .with_secrets(secrets)
        .with_folders(crate::workspaces::folder_in)
        .with_session_keys(mode, keyed.keys.clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
            .await
            .unwrap();
        serve_on(f, listener).await;
        keyed
    }

    async fn in_mode(f: &mut Fixture, mode: KeysMode) -> Keyed {
        let config = f.sessions.inner.config.clone();
        let secrets = f.secrets.clone();
        rebuild(f, config, secrets, mode).await
    }

    async fn replaced_on_a_new_port(
        f: &mut Fixture,
        mode: KeysMode,
    ) -> (Keyed, tokio::net::TcpListener) {
        f.server.abort();
        let _ = (&mut f.server).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Config {
            hook_port: port,
            ..f.sessions.inner.config.clone()
        };
        let keyed = keyed(mode, f.data.path());
        let new = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            config,
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in)
        .with_session_keys(mode, keyed.keys.clone());
        drop(std::mem::replace(&mut f.sessions, new));
        (keyed, listener)
    }

    async fn adopted_on(f: &mut Fixture, listener: tokio::net::TcpListener) {
        let port = listener.local_addr().unwrap().port();
        f.sessions.adopt().await;
        f.port = port;
        serve_on(f, listener).await;
    }

    async fn adopted_on_a_new_port(f: &mut Fixture, mode: KeysMode) -> Keyed {
        let (keyed, listener) = replaced_on_a_new_port(f, mode).await;
        adopted_on(f, listener).await;
        keyed
    }

    fn keycurl_file(f: &Fixture, id: SessionId) -> PathBuf {
        f.data.path().join("sessions").join(format!("{id}.keycurl"))
    }

    fn settings(f: &Fixture, id: SessionId) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(f.settings_file(id)).unwrap()).unwrap()
    }

    async fn seen(f: &Fixture, id: SessionId, done: impl Fn(&str) -> bool) -> String {
        let terminal = f.record(id).unwrap().body.terminal;
        let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, done).await
    }

    fn line_of(seen: &str, name: &str) -> String {
        seen.lines()
            .map(str::trim)
            .find(|line| {
                line.starts_with(&format!("{name}=")) || line.starts_with(&format!("{name} "))
            })
            .unwrap_or_else(|| panic!("no line for {name} in {seen}"))
            .to_owned()
    }

    fn lengths(seen: &str) -> Vec<String> {
        seen.lines()
            .map(str::trim)
            .filter(|line| line.starts_with("KEY_LENGTH="))
            .map(str::to_owned)
            .collect()
    }

    pub(in crate::sessions) async fn get_key(url: String, token: Option<String>) -> (u16, String) {
        tokio::task::spawn_blocking(move || {
            let mut request = ureq::get(&url);
            if let Some(token) = token {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
            match request.call() {
                Ok(mut response) => (
                    response.status().as_u16(),
                    response.body_mut().read_to_string().unwrap(),
                ),
                Err(ureq::Error::StatusCode(code)) => (code, String::new()),
                Err(other) => panic!("the request failed: {other}"),
            }
        })
        .await
        .unwrap()
    }

    fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return found;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(files_under(&path));
            } else {
                found.push(path);
            }
        }
        found
    }

    fn holding(f: &Fixture, value: &str) -> Vec<PathBuf> {
        files_under(f.data.path())
            .into_iter()
            .filter(|path| {
                std::fs::read(path)
                    .map(|bytes| String::from_utf8_lossy(&bytes).contains(value))
                    .unwrap_or(false)
            })
            .collect()
    }

    fn files_left(f: &Fixture) -> usize {
        ["sessions", "terminals"]
            .iter()
            .map(|dir| {
                std::fs::read_dir(f.data.path().join(dir))
                    .map(|dir| dir.flatten().count())
                    .unwrap_or(0)
            })
            .sum()
    }

    async fn to_the_end(f: &Fixture, id: SessionId) {
        for _ in 0..3 {
            f.enter(id).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        until("the session's files to go", || f.files_gone(id)).await;
    }

    #[tokio::test]
    async fn an_issued_start_gives_the_child_the_url_and_empty_credentials_though_the_daemon_holds_both()
     {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        f.sessions
            .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

        let id = f.start().await;

        let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert_eq!(
            line_of(&seen, "ANTHROPIC_BASE_URL"),
            format!("ANTHROPIC_BASE_URL={GATEWAY_AT}")
        );
        assert_eq!(
            line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
            "ANTHROPIC_AUTH_TOKEN="
        );
        assert_eq!(line_of(&seen, "ANTHROPIC_API_KEY"), "ANTHROPIC_API_KEY=");
        assert_eq!(
            line_of(&seen, "CLAUDE_CODE_API_KEY_HELPER_TTL_MS"),
            "CLAUDE_CODE_API_KEY_HELPER_TTL_MS=300000"
        );
        for secret in [f.key.as_str(), AUTH, API] {
            assert!(!seen.contains(secret), "{seen}");
        }
        assert_eq!(
            keyed.issuer.urls(),
            [format!("{GATEWAY_AT}/v0/foundry/session-keys")]
        );
        assert_eq!(std::fs::read_to_string(f.given_file(id)).unwrap(), "{}");
        let given = lock(&f.sessions.inner.live)[&id].given.clone();
        assert!(given.is_empty(), "{given:?}");
    }

    #[tokio::test]
    async fn the_settings_name_the_helper_and_the_keycurl_holds_the_token_and_the_key_route() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Issued).await;

        let id = f.start().await;

        let keycurl = keycurl_file(&f, id);
        let settings = settings(&f, id);
        assert_eq!(
            settings["apiKeyHelper"],
            format!(
                "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
                claude::shell_quote(&keycurl.to_string_lossy())
            )
        );
        assert_eq!(
            settings["env"],
            serde_json::json!({
                "ANTHROPIC_BASE_URL": GATEWAY_AT,
                "ANTHROPIC_AUTH_TOKEN": "",
                "ANTHROPIC_API_KEY": "",
                "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": "300000",
            })
        );
        let text = std::fs::read_to_string(&keycurl).unwrap();
        assert!(
            text.contains(&format!(
                "header = \"Authorization: Bearer {}\"",
                f.token(id)
            )),
            "{text}"
        );
        assert!(text.contains("noproxy = \"*\""), "{text}");
        assert!(
            text.contains(&format!("url = \"{}/key\"", f.url(id))),
            "{text}"
        );
        assert_eq!(
            std::fs::metadata(&keycurl).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[tokio::test]
    async fn the_helper_gets_the_issued_key_and_no_file_under_the_data_directory_holds_it() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        f.enter(id).await;

        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 1);
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
        assert!(!seen.contains(&minted[0]), "{seen}");
        assert_eq!(holding(&f, &minted[0]), Vec::<PathBuf>::new());
        let env_files: Vec<PathBuf> = files_under(&f.data.path().join("terminals"))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "env"))
            .collect();
        assert_eq!(env_files, Vec::<PathBuf>::new());
        assert!(
            !std::fs::read_to_string(f.given_file(id))
                .unwrap()
                .contains(&f.key)
        );
    }

    fn capturing_holder(scripts: &Path, kept: &Path) -> PathBuf {
        let path = scripts.join("capturing-holder");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprev=\nfor arg in \"$@\"; do\n  if [ \"$prev\" = --env-file ]; then cp \"$arg\" '{}'/\"$(basename \"$arg\")\"; fi\n  prev=$arg\ndone\nexec '{}' \"$@\"\n",
                kept.display(),
                holder().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn the_launch_env_file_names_the_gateway_and_holds_no_key() {
        let mut f = Fixture::new(HELPED).await;
        let scripts = tempfile::tempdir().unwrap();
        let kept = tempfile::tempdir().unwrap();
        f.terminals = Arc::new(Terminals::new(
            f.me,
            f.store.clone(),
            f.data.path(),
            capturing_holder(scripts.path(), kept.path()),
        ));
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        f.sessions
            .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 1);
        let launched: Vec<(PathBuf, String)> = files_under(kept.path())
            .into_iter()
            .map(|path| {
                let held = std::fs::read_to_string(&path).unwrap();
                (path, held)
            })
            .collect();
        assert!(!launched.is_empty());
        for (path, held) in &launched {
            assert!(path.extension().is_some_and(|ext| ext == "env"), "{path:?}");
            assert!(held.contains("ANTHROPIC_BASE_URL"), "{path:?}");
            assert!(held.contains(GATEWAY_AT), "{path:?}");
            for key in [minted[0].as_str(), f.key.as_str(), AUTH, API] {
                assert!(!held.contains(key), "{path:?}");
            }
        }
    }

    #[tokio::test]
    async fn the_key_route_answers_only_the_sessions_own_token() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let one = f.start().await;
        let other = f.start().await;

        assert_eq!(
            get_key(format!("{}/key", f.url(one)), Some(f.token(other)))
                .await
                .0,
            403
        );
        assert_eq!(get_key(format!("{}/key", f.url(one)), None).await.0, 403);
        let (status, body) = get_key(format!("{}/key", f.url(one)), Some(f.token(one))).await;
        assert_eq!(status, 200);
        assert!(keyed.issuer.minted().contains(&body), "{body}");
    }

    #[tokio::test]
    async fn the_key_route_refuses_a_static_key_session_and_static_mode_never_asks_the_issuer() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Static).await;

        let id = f.start().await;

        let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert_eq!(
            line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
            format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
        );
        assert!(settings(&f, id).get("apiKeyHelper").is_none());
        assert!(!keycurl_file(&f, id).exists());
        assert_eq!(
            get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
                .await
                .0,
            403
        );
        f.enter(id).await;
        let seen = super::issued_keys::seen(&f, id, |seen| seen.contains("FIRST")).await;
        assert_eq!(lengths(&seen), ["KEY_LENGTH=0"]);
        to_the_end(&f, id).await;
        assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
        assert!(!keyed.keys.static_key_in_use());
    }

    #[tokio::test]
    async fn the_key_route_refuses_a_session_with_no_gateway() {
        let mut f = Fixture::new(HELPED).await;
        own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
        let config = f.sessions.inner.config.clone();
        let secrets = f.secrets.clone();
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

        let id = f.start().await;

        assert!(settings(&f, id).get("apiKeyHelper").is_none());
        assert_eq!(
            get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
                .await
                .0,
            403
        );
        assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_changed_stored_gateway_url_leaves_a_running_session_on_the_gateway_it_started_on() {
        let mut f = Fixture::new(HELPED).await;
        let config = Config {
            gateway_url: None,
            ..f.sessions.inner.config.clone()
        };
        f.secrets
            .set(GATEWAY_URL, "http://127.0.0.1:9/first")
            .unwrap();
        let secrets = f.secrets.clone();
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        f.secrets
            .set(GATEWAY_URL, "http://127.0.0.1:9/second")
            .unwrap();
        keyed.clock.advance(Duration::from_secs(3000));

        f.enter(id).await;

        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 2, "{:?}", keyed.issuer.urls());
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
        for url in keyed.issuer.urls() {
            assert!(url.starts_with("http://127.0.0.1:9/first/"), "{url}");
        }
        assert_eq!(
            settings(&f, id)["env"]["ANTHROPIC_BASE_URL"],
            "http://127.0.0.1:9/first"
        );
    }

    #[tokio::test]
    async fn the_helper_prints_nothing_against_a_503_or_a_403() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        keyed.issuer.queue(503, "");
        keyed.clock.advance(Duration::from_secs(3700));

        f.enter(id).await;

        let first = seen(&f, id, |seen| seen.contains("FIRST")).await;
        assert_eq!(lengths(&first), ["KEY_LENGTH=0"]);
        let keycurl = keycurl_file(&f, id);
        let text = std::fs::read_to_string(&keycurl).unwrap();
        std::fs::write(&keycurl, text.replace(&f.token(id), &"0".repeat(64))).unwrap();
        f.enter(id).await;
        let second = seen(&f, id, |seen| seen.contains("SECOND")).await;
        assert_eq!(lengths(&second), ["KEY_LENGTH=0", "KEY_LENGTH=0"]);
    }

    #[tokio::test]
    async fn an_adopting_daemon_rewrites_the_keycurl_sends_no_revoke_and_issues_at_the_next_helper_call()
     {
        let mut f = Fixture::new(HELPED).await;
        let before = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

        let text = std::fs::read_to_string(keycurl_file(&f, id)).unwrap();
        assert!(
            text.contains(&format!(
                "url = \"http://127.0.0.1:{}/hooks/{id}/key\"",
                f.port
            )),
            "{text}"
        );
        assert_eq!(before.issuer.revokes(), 0);
        assert_eq!(after.issuer.urls(), Vec::<String>::new());
        f.enter(id).await;
        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        let minted = after.issuer.minted();
        assert_eq!(minted.len(), 1);
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
        assert!(!after.keys.static_key_in_use());
    }

    #[tokio::test]
    async fn an_issued_session_adopted_in_static_mode_renews_and_is_revoked_once_at_its_end() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        let after = adopted_on_a_new_port(&mut f, KeysMode::Static).await;

        let text = std::fs::read_to_string(keycurl_file(&f, id)).unwrap();
        assert!(
            text.contains(&format!(
                "url = \"http://127.0.0.1:{}/hooks/{id}/key\"",
                f.port
            )),
            "{text}"
        );
        f.enter(id).await;
        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        let minted = after.issuer.minted();
        assert_eq!(minted.len(), 1);
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
        assert!(!after.keys.static_key_in_use());
        to_the_end(&f, id).await;
        until("the revoke", || after.issuer.revokes() == 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(after.issuer.revokes(), 1);
    }

    #[tokio::test]
    async fn an_issued_session_adopted_with_no_given_file_gets_no_static_key_on_disk() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        std::fs::remove_file(f.given_file(id)).unwrap();
        assert_eq!(f.secrets.get(GATEWAY).unwrap(), Some(f.key.clone()));

        for mode in [KeysMode::Issued, KeysMode::Static] {
            let after = adopted_on_a_new_port(&mut f, mode).await;

            assert_eq!(holding(&f, &f.key), Vec::<PathBuf>::new(), "{mode:?}");
            assert!(!after.keys.static_key_in_use(), "{mode:?}");
        }
    }

    #[tokio::test]
    async fn a_static_key_session_adopted_with_its_given_file_missing_or_unreadable_is_counted() {
        for left in [None, Some("not json"), Some("[]")] {
            let mut f = Fixture::new(HELPED).await;
            in_mode(&mut f, KeysMode::Static).await;
            let id = f.start().await;
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            match left {
                None => std::fs::remove_file(f.given_file(id)).unwrap(),
                Some(text) => std::fs::write(f.given_file(id), text).unwrap(),
            }

            let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

            assert!(after.keys.static_key_in_use(), "{left:?}");
            if left.is_none() {
                assert_eq!(
                    lock(&f.sessions.inner.live)[&id].given,
                    std::slice::from_ref(&f.key)
                );
            }
        }
    }

    #[tokio::test]
    async fn an_adopted_session_on_an_inherited_token_and_no_gateway_is_not_counted() {
        let mut f = Fixture::new(HELPED).await;
        own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
        in_mode(&mut f, KeysMode::Static).await;
        f.sessions.set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH)]);
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert!(
            std::fs::read_to_string(f.given_file(id))
                .unwrap()
                .contains(AUTH)
        );

        let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

        assert!(!after.keys.static_key_in_use());
    }

    #[tokio::test]
    async fn a_sessions_end_sends_one_revoke_and_removes_the_keycurl() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        to_the_end(&f, id).await;

        until("the revoke", || keyed.issuer.revokes() == 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(keyed.issuer.revokes(), 1);
        assert!(!keycurl_file(&f, id).exists());
    }

    #[tokio::test]
    async fn each_refusal_refuses_the_start_with_its_sentence_and_writes_nothing() {
        let logged = Logged::everywhere();
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let cases = [
            (403, r#"{"error":"not-enrolled"}"#, NOT_ENROLLED),
            (403, r#"{"error":"revoked"}"#, REVOKED),
            (401, r#"{"error":"stale-request"}"#, STALE),
            (
                500,
                r#"{"error":"upstream-broke","detail":"body-sentinel-5150"}"#,
                NOT_ISSUED,
            ),
            (
                403,
                r#"{"error":"suspended","detail":"body-sentinel-5150"}"#,
                NOT_ISSUED,
            ),
            (
                429,
                r#"{"error":"rate-limited","detail":"body-sentinel-5150"}"#,
                NOT_ISSUED,
            ),
            (
                503,
                r#"{"error":"draining","detail":"body-sentinel-5150"}"#,
                NOT_ISSUED,
            ),
        ];
        for (status, body, sentence) in cases {
            keyed.issuer.queue(status, body);
            let before = logged.text().len();

            assert_eq!(refused(&f).await, sentence, "{status} {body}");

            assert_eq!(session_records(&f.store, f.me), 0);
            assert_eq!(files_left(&f), 0, "{status} {body}");
            if sentence == NOT_ISSUED {
                let now = logged.text()[before..].to_owned();
                let code: serde_json::Value = serde_json::from_str(body).unwrap();
                let code = code["error"].as_str().unwrap();
                assert!(now.contains(&format!("status {status}")), "{now}");
                assert!(now.contains(&format!("error code {code}")), "{now}");
            }
            keyed.clock.advance(Duration::from_secs(31));
        }
        assert!(
            !logged.text().contains("body-sentinel-5150"),
            "{}",
            logged.text()
        );
    }

    #[tokio::test]
    async fn a_second_start_within_the_back_off_after_revoked_is_refused_as_revoked_with_no_call() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

        assert_eq!(refused(&f).await, REVOKED);
        keyed.clock.advance(Duration::from_secs(20));
        assert_eq!(refused(&f).await, REVOKED);

        assert_eq!(keyed.issuer.urls().len(), 1);
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn under_the_opt_in_a_refused_start_runs_on_the_static_key_in_use_until_it_ends() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        keyed.issuer.queue(403, r#"{"error":"not-enrolled"}"#);

        let id = f.start().await;

        assert!(keyed.keys.static_key_in_use());
        let started = seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert_eq!(
            line_of(&started, "ANTHROPIC_AUTH_TOKEN"),
            format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
        );
        assert!(settings(&f, id).get("apiKeyHelper").is_none());
        assert!(!keycurl_file(&f, id).exists());
        to_the_end(&f, id).await;
        until("the static key to be let go", || {
            !keyed.keys.static_key_in_use()
        })
        .await;
        assert_eq!(keyed.issuer.minted(), Vec::<String>::new());

        keyed.clock.advance(Duration::from_secs(31));
        let id = f.start().await;
        assert!(settings(&f, id).get("apiKeyHelper").is_some());
        assert!(!keyed.keys.static_key_in_use());
    }

    #[tokio::test]
    async fn under_the_opt_in_a_refused_start_with_no_static_key_stored_is_refused_and_not_counted()
    {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        f.secrets.set(GATEWAY, "").unwrap();
        keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);

        assert_eq!(
            refused(&f).await,
            "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
        );

        assert!(!keyed.keys.static_key_in_use());
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn under_the_opt_in_a_revoked_start_is_refused_and_uses_no_static_key() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

        assert_eq!(refused(&f).await, REVOKED);

        assert!(!keyed.keys.static_key_in_use());
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn an_issued_or_static_session_started_with_an_issued_key_renews() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        let id = f.start().await;
        let started = seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert_eq!(
            line_of(&started, "ANTHROPIC_AUTH_TOKEN"),
            "ANTHROPIC_AUTH_TOKEN="
        );
        assert!(settings(&f, id).get("apiKeyHelper").is_some());
        assert!(!keyed.keys.static_key_in_use());
        let (status, first) = get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await;
        assert_eq!(status, 200);
        assert_eq!(keyed.issuer.minted(), std::slice::from_ref(&first));
        keyed.clock.advance(Duration::from_secs(3000));

        f.enter(id).await;

        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 2, "{:?}", keyed.issuer.urls());
        assert_ne!(minted[1], first);
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
        let (status, renewed) = get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await;
        assert_eq!((status, renewed), (200, minted[1].clone()));
        assert_eq!(keyed.issuer.issues(), 2);
        assert!(!keyed.keys.static_key_in_use());
    }

    pub(in crate::sessions) struct NoGatewayReads<S>(pub(in crate::sessions) Arc<S>);

    impl<S: Secrets> Secrets for NoGatewayReads<S> {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == GATEWAY || name == GATEWAY_MANAGEMENT {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.0.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.0.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.0.names()
        }
        fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
            self.0.entries()
        }
        fn hidden(&self) -> Result<Vec<String>, SecretsError> {
            self.0.hidden()
        }
        fn hider(&self) -> Result<Arc<crate::secrets::Hider>, SecretsError> {
            self.0.hider()
        }
        fn last_gateway_url(&self) -> Option<Option<String>> {
            self.0.last_gateway_url()
        }
        fn hold(&self, holder: &str, values: Vec<String>) {
            self.0.hold(holder, values);
        }
        fn release(&self, holder: &str) {
            self.0.release(holder);
        }
    }

    #[tokio::test]
    async fn a_store_that_cannot_read_the_gateway_keys_still_starts_an_issued_session() {
        let mut f = Fixture::new(HELPED).await;
        let config = f.sessions.inner.config.clone();
        let secrets = Arc::new(NoGatewayReads(f.secrets.clone()));
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

        let id = f.start().await;

        let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
        assert_eq!(
            line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
            "ANTHROPIC_AUTH_TOKEN="
        );
        assert_eq!(keyed.issuer.issues(), 1);
    }

    #[tokio::test]
    async fn a_static_key_session_adopted_in_issued_mode_keeps_its_env_is_counted_and_uncounted_at_its_end()
     {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Static).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

        assert!(after.keys.static_key_in_use());
        assert!(settings(&f, id).get("apiKeyHelper").is_none());
        assert!(!keycurl_file(&f, id).exists());
        assert_eq!(
            get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
                .await
                .0,
            403
        );
        to_the_end(&f, id).await;
        until("the static key to be let go", || {
            !after.keys.static_key_in_use()
        })
        .await;
        assert_eq!(after.issuer.urls(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_static_key_session_adopted_in_static_mode_is_not_counted() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Static).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;

        let after = adopted_on_a_new_port(&mut f, KeysMode::Static).await;

        assert!(!after.keys.static_key_in_use());
        assert_eq!(after.issuer.urls(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_static_key_stays_in_use_until_the_last_adopted_static_key_session_ends() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Static).await;
        let first = f.start().await;
        seen(&f, first, |seen| seen.contains("STARTED")).await;
        let second = f.start().await;
        seen(&f, second, |seen| seen.contains("STARTED")).await;

        let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

        assert!(after.keys.static_key_in_use());
        to_the_end(&f, first).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(after.keys.static_key_in_use());
        to_the_end(&f, second).await;
        until("the last static key to be let go", || {
            !after.keys.static_key_in_use()
        })
        .await;
    }

    fn a_gateway() -> Result<Gateway, String> {
        Ok(Gateway {
            base_url: GATEWAY_AT.to_owned(),
            key: KEY.to_owned(),
        })
    }

    #[test]
    fn a_starts_choice_with_the_static_key_allowed_gives_the_auth_token_and_no_helper() {
        let chosen = refused_choice(&Refusal::NotEnrolled, true, a_gateway)
            .map(Credential::Static)
            .unwrap();

        assert!(
            chosen
                .env()
                .contains(&("ANTHROPIC_AUTH_TOKEN".to_owned(), KEY.to_owned()))
        );
        assert_eq!(chosen.helper(), None);
    }

    #[test]
    fn a_starts_choice_with_the_static_key_not_allowed_refuses_with_the_sentence() {
        let mut asked = false;
        let Err(refused) = refused_choice(&Refusal::Revoked, false, || {
            asked = true;
            a_gateway()
        }) else {
            panic!("the start was not refused");
        };

        assert_eq!(refused, REVOKED);
        assert!(!asked, "the gateway secret was read");
    }

    #[test]
    fn each_refusal_has_its_sentence() {
        let cases = [
            (Refusal::NotEnrolled, NOT_ENROLLED),
            (Refusal::Revoked, REVOKED),
            (Refusal::StaleRequest, STALE),
            (Refusal::BadSignature, NOT_ISSUED),
            (Refusal::NonceReused, NOT_ISSUED),
            (Refusal::RateLimited, NOT_ISSUED),
            (Refusal::Unavailable, NOT_ISSUED),
            (Refusal::TimedOut, NOT_ISSUED),
            (Refusal::Failed { status: None }, NOT_ISSUED),
            (Refusal::Failed { status: Some(500) }, NOT_ISSUED),
        ];
        for (why, sentence) in cases {
            assert_eq!(refusal_sentence(&why), sentence, "{why:?}");
        }
    }

    #[test]
    fn an_issued_credential_gives_the_url_the_ttl_and_empty_credentials_and_names_the_helper() {
        let chosen = Credential::Issued {
            base_url: GATEWAY_AT.to_owned(),
        };

        let env = chosen.env();

        for (name, value) in [
            ("ANTHROPIC_BASE_URL", GATEWAY_AT),
            ("ANTHROPIC_AUTH_TOKEN", ""),
            ("ANTHROPIC_API_KEY", ""),
            ("CLAUDE_CODE_API_KEY_HELPER_TTL_MS", "300000"),
        ] {
            assert!(
                env.contains(&(name.to_owned(), value.to_owned())),
                "{env:?}"
            );
        }
        assert_eq!(chosen.helper(), Some(GATEWAY_AT));
    }

    mod a_key_the_issuer_may_hold {
        use super::*;

        const NO_HELPER: &str = "
- hook: {event: SessionStart}
- print: STARTED
- wait_input
";

        fn keycurls_left(f: &Fixture) -> Vec<PathBuf> {
            files_under(&f.data.path().join("sessions"))
                .into_iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "keycurl"))
                .collect()
        }

        fn terminal_ended(f: &Fixture, terminal: TerminalId) -> bool {
            f.store
                .lock()
                .unwrap()
                .terminal(terminal)
                .unwrap()
                .is_some_and(|t| has_ended(&t))
        }

        async fn revoked_once(keyed: &Keyed) {
            until("the revoke", || keyed.issuer.revokes() >= 1).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(keyed.issuer.revokes(), 1, "{:?}", keyed.issuer.urls());
        }

        #[tokio::test]
        async fn an_adopted_session_that_ends_before_its_helper_runs_sends_one_revoke() {
            for mode in [KeysMode::Issued, KeysMode::Static] {
                let mut f = Fixture::new(NO_HELPER).await;
                let before = in_mode(&mut f, KeysMode::Issued).await;
                let id = f.start().await;
                seen(&f, id, |seen| seen.contains("STARTED")).await;
                let after = adopted_on_a_new_port(&mut f, mode).await;

                f.enter(id).await;

                until("the session's files to go", || f.files_gone(id)).await;
                revoked_once(&after).await;
                assert_eq!(after.issuer.issues(), 0, "{mode:?}");
                assert_eq!(before.issuer.revokes(), 0, "{mode:?}");
            }
        }

        #[tokio::test]
        async fn a_session_whose_terminal_exited_while_no_daemon_followed_it_sends_one_revoke_when_adopted()
         {
            let mut f = Fixture::new(NO_HELPER).await;
            let before = in_mode(&mut f, KeysMode::Issued).await;
            let id = f.start().await;
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            let terminal = f.record(id).unwrap().body.terminal;
            let (after, listener) = replaced_on_a_new_port(&mut f, KeysMode::Issued).await;
            f.enter(id).await;
            until("the terminal to end", || terminal_ended(&f, terminal)).await;

            adopted_on(&mut f, listener).await;

            until("the session's files to go", || f.files_gone(id)).await;
            revoked_once(&after).await;
            assert_eq!(after.issuer.issues(), 0);
            assert_eq!(before.issuer.revokes(), 0);
        }

        #[tokio::test]
        async fn a_start_the_gateway_answered_with_no_usable_key_sends_one_revoke_and_a_refused_one_none()
         {
            let mut f = Fixture::new(HELPED).await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            keyed.issuer.queue(500, r#"{"error":"upstream-broke"}"#);

            assert_eq!(refused(&f).await, NOT_ISSUED);

            revoked_once(&keyed).await;
            keyed.clock.advance(Duration::from_secs(31));
            keyed.issuer.queue(403, r#"{"error":"not-enrolled"}"#);
            assert_eq!(refused(&f).await, NOT_ENROLLED);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(keyed.issuer.issues(), 2);
            assert_eq!(keyed.issuer.revokes(), 1, "{:?}", keyed.issuer.urls());
        }

        #[tokio::test]
        async fn an_issued_start_whose_command_cannot_start_revokes_its_key_and_leaves_no_keycurl()
        {
            let mut f = Fixture::new("- wait_input\n").await;
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["/nonexistent/claude".into()],
                claude_json: f.claude_json(),
                hook_port: f.port,
                gateway_url: Some(GATEWAY_AT.into()),
                sandbox: None,
            };
            let secrets = f.secrets.clone();
            let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

            let error = f
                .sessions
                .start(WorkspaceId::random(), f.worktree.path(), MODEL)
                .await
                .unwrap_err();

            assert!(matches!(error, SessionError::Terminal(_)), "{error:?}");
            assert_eq!(keyed.issuer.issues(), 1);
            revoked_once(&keyed).await;
            assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
            assert_eq!(session_records(&f.store, f.me), 0);
        }

        #[tokio::test]
        async fn an_issued_start_with_an_unusable_claude_json_revokes_its_key_and_leaves_no_keycurl()
         {
            let mut f = Fixture::new("- wait_input\n").await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            std::fs::write(f.claude_json(), r#"{"oauthAccount": "x" nope"#).unwrap();

            let error = f
                .sessions
                .start(WorkspaceId::random(), f.worktree.path(), MODEL)
                .await
                .unwrap_err();

            assert!(
                matches!(error, SessionError::ClaudeState { .. }),
                "{error:?}"
            );
            assert_eq!(keyed.issuer.issues(), 1);
            revoked_once(&keyed).await;
            assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
            assert_eq!(session_records(&f.store, f.me), 0);
        }

        #[tokio::test]
        async fn an_issued_start_whose_first_prompt_is_refused_revokes_its_key_and_writes_no_record()
         {
            let mut f = Fixture::new("- wait_input\n").await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            let prompt = format!("/{}\nmore", "n".repeat(480));

            let error = f
                .sessions
                .start_with(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    MODEL,
                    Some(&prompt),
                )
                .await
                .unwrap_err();

            assert!(matches!(error, SessionError::PromptLine), "{error:?}");
            assert_eq!(keyed.issuer.issues(), 1);
            revoked_once(&keyed).await;
            assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
            assert_eq!(session_records(&f.store, f.me), 0);
        }
    }

    mod a_gateway_url_that_cannot_be_read {
        use super::*;

        struct NoUrlReads<S>(Arc<S>);

        impl<S: Secrets> Secrets for NoUrlReads<S> {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                if name == GATEWAY_URL {
                    return Err(SecretsError::Unreadable {
                        path: PathBuf::from("/data/secrets.json"),
                    });
                }
                self.0.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.0.set(name, value)
            }
            fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
                self.0.update(name, edit)
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                self.0.names()
            }
            fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
                self.0.entries()
            }
            fn hidden(&self) -> Result<Vec<String>, SecretsError> {
                self.0.hidden()
            }
            fn hider(&self) -> Result<Arc<crate::secrets::Hider>, SecretsError> {
                self.0.hider()
            }
            fn last_gateway_url(&self) -> Option<Option<String>> {
                self.0.last_gateway_url()
            }
        }

        #[tokio::test]
        async fn an_issued_start_whose_gateway_url_cannot_be_read_is_refused_with_no_issue_and_no_record()
         {
            let mut f = Fixture::new(HELPED).await;
            let config = Config {
                gateway_url: None,
                ..f.sessions.inner.config.clone()
            };
            let secrets = Arc::new(NoUrlReads(f.secrets.clone()));
            let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

            assert_eq!(refused(&f).await, NOT_ISSUED);

            assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
            assert_eq!(session_records(&f.store, f.me), 0);
            assert!(!keyed.keys.static_key_in_use());
        }

        #[tokio::test]
        async fn a_static_key_session_adopted_with_no_url_to_read_is_counted() {
            for cleared in [false, true] {
                let mut f = Fixture::new(HELPED).await;
                in_mode(&mut f, KeysMode::Static).await;
                let id = f.start().await;
                seen(&f, id, |seen| seen.contains("STARTED")).await;
                let config = Config {
                    gateway_url: None,
                    ..f.sessions.inner.config.clone()
                };
                let secrets: Arc<dyn Secrets> = if cleared {
                    f.secrets.clone()
                } else {
                    Arc::new(NoUrlReads(f.secrets.clone()))
                };
                let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

                f.sessions.adopt().await;

                assert!(keyed.keys.static_key_in_use(), "cleared: {cleared}");
            }
        }

        #[tokio::test]
        async fn an_issued_session_adopted_while_the_url_cannot_be_read_is_not_counted() {
            let mut f = Fixture::new(HELPED).await;
            in_mode(&mut f, KeysMode::Issued).await;
            let id = f.start().await;
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            let config = Config {
                gateway_url: None,
                ..f.sessions.inner.config.clone()
            };
            let secrets = Arc::new(NoUrlReads(f.secrets.clone()));
            let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

            f.sessions.adopt().await;

            assert!(!keyed.keys.static_key_in_use());
        }
    }

    mod issued_or_static {
        use std::collections::BTreeSet;

        use foundry_proto::settings::SharedSettings;

        use super::*;
        use crate::gateway::{Reader, SessionKeyItems};
        use crate::raise::{Fleet, Source};

        const IN_USE: &str = "Sessions use the static gateway key";
        const REFUSES: &str = "Gateway refuses session keys";

        fn raised(f: &Fixture, keyed: &Keyed) -> Vec<String> {
            let reader = Arc::new(Reader::new(Some(GATEWAY_AT.to_owned()), f.secrets.clone()));
            SessionKeyItems::new(keyed.keys.clone(), reader)
                .items(&Fleet {
                    me: f.me,
                    accounts: Vec::new(),
                    records: Vec::new(),
                    settings: SharedSettings::default(),
                    online: BTreeSet::from([f.me]),
                })
                .into_iter()
                .filter_map(|item| item.title)
                .collect()
        }

        async fn revoked_with_no_static_key(f: &Fixture, keyed: &Keyed, when: &str) {
            assert_eq!(refused(f).await, REVOKED, "{when}");
            assert_eq!(session_records(&f.store, f.me), 0, "{when}");
            assert_eq!(raised(f, keyed), [REFUSES], "{when}");
        }

        async fn token_given(f: &Fixture, id: SessionId) -> String {
            let started = seen(f, id, |seen| seen.contains("STARTED")).await;
            line_of(&started, "ANTHROPIC_AUTH_TOKEN")
        }

        #[tokio::test]
        async fn a_503_starts_the_session_on_the_static_key_and_the_item_clears_when_it_ends() {
            let mut f = Fixture::new(HELPED).await;
            let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
            assert_eq!(raised(&f, &keyed), Vec::<String>::new());
            keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);

            let id = f.start().await;

            assert_eq!(
                token_given(&f, id).await,
                format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
            );
            assert_eq!(raised(&f, &keyed), [REFUSES, IN_USE]);

            to_the_end(&f, id).await;
            until("the static key's item to clear", || {
                !raised(&f, &keyed).contains(&IN_USE.to_owned())
            })
            .await;
        }

        #[tokio::test]
        async fn a_revoke_refuses_every_start_with_no_static_key_until_a_key_is_issued() {
            let mut f = Fixture::new(HELPED).await;
            assert_eq!(f.secrets.get(GATEWAY).unwrap(), Some(f.key.clone()));
            let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
            let past_the_back_off = crate::session_keys::BACK_OFF + Duration::from_secs(1);

            keyed.issuer.queue(403, r#"{"error":"revoked"}"#);
            revoked_with_no_static_key(&f, &keyed, "the revoke").await;

            keyed.clock.advance(past_the_back_off);
            keyed.issuer.queue(403, r#"{"error":"revoked"}"#);
            revoked_with_no_static_key(&f, &keyed, "after the back-off").await;

            keyed.clock.advance(past_the_back_off);
            keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
            revoked_with_no_static_key(&f, &keyed, "after a later 503").await;
            assert_eq!(keyed.issuer.issues(), 3);

            let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
            assert_eq!(raised(&f, &keyed), [REFUSES]);
            keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
            revoked_with_no_static_key(&f, &keyed, "after a restart").await;
            assert_eq!(keyed.issuer.issues(), 1);

            keyed.clock.advance(past_the_back_off);
            let id = f.start().await;
            assert_eq!(token_given(&f, id).await, "ANTHROPIC_AUTH_TOKEN=");
            assert_eq!(keyed.issuer.minted().len(), 1);
            assert_eq!(raised(&f, &keyed), Vec::<String>::new());

            keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
            let id = f.start().await;
            assert_eq!(
                token_given(&f, id).await,
                format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
            );
            assert_eq!(raised(&f, &keyed), [REFUSES, IN_USE]);
        }
    }

    mod the_key_route_from_another_address {
        use super::*;

        #[tokio::test]
        async fn a_key_call_from_a_non_loopback_address_is_refused_and_gives_no_key() {
            let mut f = Fixture::new(HELPED).await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            let id = f.start().await;
            let mut headers = HeaderMap::new();
            headers.insert(
                "authorization",
                HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
            );

            let call = |peer: &str| {
                let answered = hooks::key(
                    State(f.sessions.inner.clone()),
                    ConnectInfo(peer.parse::<SocketAddr>().unwrap()),
                    UrlPath(id.to_string()),
                    headers.clone(),
                );
                async move {
                    let answer = answered.await;
                    let status = answer.status();
                    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    (status, String::from_utf8(body.to_vec()).unwrap())
                }
            };

            for peer in ["100.64.0.7:40000", "[2001:db8::1]:40000"] {
                let (status, body) = call(peer).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{peer}");
                assert_eq!(body, "", "{peer}");
                for minted in keyed.issuer.minted() {
                    assert!(!body.contains(&minted), "{peer}");
                }
            }

            let (status, body) = call("[::ffff:127.0.0.1]:40000").await;
            assert_eq!(status, StatusCode::OK);
            assert!(keyed.issuer.minted().contains(&body), "{body}");
        }
    }

    mod a_session_resumed_by_hand {
        use std::sync::atomic::Ordering;

        use super::*;

        async fn no_restore(
            _: WorkspaceId,
            _: Option<String>,
        ) -> Result<Result<(), String>, SessionError> {
            panic!("nothing is restored");
        }

        async fn unsettle(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
            let worktree = f.worktree.path().to_path_buf();
            f.sessions
                .unsettle(id, no_restore, |resume| async move {
                    f.sessions.start_resumed(&worktree, &resume).await
                })
                .await
        }

        fn replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
            f.store
                .lock()
                .unwrap()
                .sessions_of(f.me)
                .unwrap()
                .into_iter()
                .filter(|r| r.body.resumed_from == Some(old))
                .collect()
        }

        async fn ended_with_its_one_revoke(f: &Fixture, keyed: &Keyed) -> SessionId {
            let transcript = f.data.path().join("conv-a.jsonl");
            std::fs::write(&transcript, "{}\n").unwrap();
            std::fs::write(
                f.data.path().join("script.yaml"),
                format!(
                    "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}
- wait_input
- exit: 0
",
                    transcript.to_string_lossy()
                ),
            )
            .unwrap();
            let old = f.start().await;
            until("conversation", || {
                f.record(old).and_then(|r| r.body.conversation).is_some()
            })
            .await;
            f.enter(old).await;
            f.until_state(old, SessionState::Finished).await;
            until("the old session's one revoke", || {
                keyed.issuer.revokes() == 1
            })
            .await;
            until("the old session's files to go", || f.files_gone(old)).await;
            assert_eq!(keyed.issuer.issued_for(), [old.to_string()]);
            assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
            std::fs::write(f.data.path().join("script.yaml"), HELPED).unwrap();
            old
        }

        #[tokio::test]
        async fn the_new_session_gets_its_own_issued_key_helper_and_key_route() {
            let mut f = Fixture::new("").await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            let old = ended_with_its_one_revoke(&f, &keyed).await;

            let outcome = unsettle(&f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacements(&f, old);
            assert_eq!(new.len(), 1);
            let id = new[0].body.id;
            assert_ne!(id, old);
            assert_eq!(new[0].body.resumed_from, Some(old));
            assert_eq!(keyed.issuer.issued_for(), [old.to_string(), id.to_string()]);
            let keycurl = keycurl_file(&f, id);
            assert_eq!(
                settings(&f, id)["apiKeyHelper"],
                format!(
                    "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
                    claude::shell_quote(&keycurl.to_string_lossy())
                )
            );
            let text = std::fs::read_to_string(&keycurl).unwrap();
            assert!(
                text.contains(&format!(
                    "header = \"Authorization: Bearer {}\"",
                    f.token(id)
                )),
                "{text}"
            );
            assert!(
                text.contains(&format!("url = \"{}/key\"", f.url(id))),
                "{text}"
            );
            let minted = keyed.issuer.minted();
            assert_eq!(minted.len(), 2);
            assert_eq!(
                get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await,
                (200, minted[1].clone())
            );
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            f.enter(id).await;
            let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
            assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
            assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
        }

        #[tokio::test]
        async fn a_resume_whose_marker_cannot_be_written_revokes_the_new_key_once() {
            let mut f = Fixture::new("").await;
            let keyed = in_mode(&mut f, KeysMode::Issued).await;
            let old = ended_with_its_one_revoke(&f, &keyed).await;
            f.sessions.inner.fail_marker.store(true, Ordering::SeqCst);

            assert!(unsettle(&f, old).await.is_err());

            assert!(replacements(&f, old).is_empty());
            let issued = keyed.issuer.issued_for();
            assert_eq!(issued.len(), 2, "{issued:?}");
            assert_eq!(issued[0], old.to_string());
            assert_ne!(issued[1], old.to_string());
            until("the new key's revoke", || keyed.issuer.revokes() == 2).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(
                keyed.issuer.revoked_for(),
                [old.to_string(), issued[1].clone()]
            );
        }
    }
}

mod clean_close_on_archive {
    use std::sync::atomic::Ordering;

    use super::*;

    async fn ended(f: &Fixture, id: SessionId) -> Option<SessionState> {
        until("the session to end", || {
            f.state(id).is_some_and(|state| state.is_ended())
        })
        .await;
        f.state(id)
    }

    #[tokio::test]
    async fn a_close_of_a_stuck_sessions_terminal_ends_it_as_finished() {
        let f = Fixture::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit}
- wait_input
",
        )
        .await;
        let id = f.start().await;
        f.until_state(id, SessionState::Working).await;
        let terminal = f.record(id).unwrap().body.terminal;
        tokio::time::sleep(Duration::from_millis(300)).await;
        tokio::time::pause();
        settle().await;
        tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
        until_paused("the session to be stuck", || {
            f.state(id) == Some(SessionState::Stuck)
        })
        .await;
        tokio::time::resume();

        f.sessions.close_terminal(terminal).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
    }

    #[tokio::test]
    async fn a_close_dropped_midway_still_lowers_the_count_and_ends_the_session_as_finished() {
        let f = Fixture::new("- wait_input\n").await;
        let id = f.start().await;
        let terminal = f.record(id).unwrap().body.terminal;
        let live = f.sessions.inner.live(id).unwrap();
        let (entered, keeping) = tokio::sync::oneshot::channel::<()>();
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let kept = tokio::spawn({
            let terminals = f.terminals.clone();
            async move {
                terminals
                    .keep_file(terminal, move |folder| async move {
                        entered.send(()).unwrap();
                        held.await.unwrap();
                        Ok(folder)
                    })
                    .await
            }
        });
        keeping.await.unwrap();

        let mut close = Box::pin(f.sessions.close_terminal(terminal));
        let mut raised = false;
        for _ in 0..2000 {
            let polled =
                std::future::poll_fn(|cx| std::task::Poll::Ready(close.as_mut().poll(cx))).await;
            assert!(polled.is_pending(), "the close ended while it was held");
            if live.ending_on_purpose.load(Ordering::SeqCst) > 0 {
                raised = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(raised, "the close never raised the count");
        drop(close);
        assert_eq!(live.ending_on_purpose.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        kept.await.unwrap().unwrap().unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
        until("the count to fall back", || {
            live.ending_on_purpose.load(Ordering::SeqCst) == 0
        })
        .await;
    }
}

mod limit {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    use foundry_proto::away::{ScheduleEvent, TrailEvent};
    use foundry_proto::factory::{FactoryBody, FactoryRecord};
    use foundry_proto::ids::{ProjectId, ScheduleId};
    use foundry_proto::record::{Origin, Workspace};
    use foundry_proto::settings::{Hour, Minute, OnLimit, Schedule, SharedSettings, Stamp, When};
    use foundry_proto::units::EpochMs;

    use super::*;
    use crate::clock::FakeClock;

    const ALIVE: &str = "- wait_input\n";
    const MINUTE: Duration = Duration::from_secs(60);
    const MINUTE_MS: u64 = 60_000;
    const T0: u64 = 1_800_000_000_000;

    struct Wall(AtomicU64);

    impl crate::wall::WallClock for Wall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Wall {
        fn advance(&self, by: Duration) {
            self.0
                .fetch_add(u64::try_from(by.as_millis()).unwrap(), Ordering::SeqCst);
        }
    }

    struct Run {
        f: Fixture,
        clock: Arc<FakeClock>,
        wall: Arc<Wall>,
        id: SessionId,
        schedule: ScheduleId,
        slot: EpochMs,
    }

    fn schedule(id: ScheduleId, limit_minutes: Option<u32>, on_limit: Option<OnLimit>) -> Schedule {
        Schedule {
            id,
            project: ProjectId::random(),
            base: None,
            name: "nightly-deps".into(),
            model: "sonnet".into(),
            prompt: "update the deps".into(),
            when: When::Day {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: EpochMs(0),
            fired: None,
            effort: None,
            limit_minutes,
            on_limit,
            limit_stamp: Stamp::NONE,
        }
    }

    fn set_schedule(f: &Fixture, seq: u64, schedule: Option<Schedule>) {
        let mut settings = SharedSettings {
            seq,
            ..SharedSettings::default()
        };
        if let Some(schedule) = schedule {
            settings.schedules = BTreeMap::from([(schedule.id, schedule)]);
        }
        assert!(f.store.lock().unwrap().apply_settings(settings).unwrap());
    }

    fn note(f: &Fixture, schedule: ScheduleId, slot: EpochMs, at: u64, event: TrailEvent) {
        f.store
            .lock()
            .unwrap()
            .write_own_factory(
                f.me,
                FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot,
                    at: EpochMs(at),
                    event,
                }),
            )
            .unwrap();
    }

    fn trail(run: &Run) -> Vec<TrailEvent> {
        trail_of(&run.f, run.schedule, run.slot)
    }

    fn trail_of(f: &Fixture, schedule: ScheduleId, slot: EpochMs) -> Vec<TrailEvent> {
        f.store
            .lock()
            .unwrap()
            .readable_slot_events(schedule, slot)
            .unwrap()
            .into_iter()
            .map(|stored| stored.body.event)
            .collect()
    }

    fn count(run: &Run, want: impl Fn(&TrailEvent) -> bool) -> usize {
        trail(run).iter().filter(|event| want(event)).count()
    }

    fn overs(run: &Run) -> Vec<TrailEvent> {
        trail(run)
            .into_iter()
            .filter(|event| matches!(event, TrailEvent::OverLimit { .. }))
            .collect()
    }

    fn done(run: &Run) -> Vec<TrailEvent> {
        trail(run)
            .into_iter()
            .filter(|event| matches!(event, TrailEvent::LimitDone { .. }))
            .collect()
    }

    fn tried(run: &Run) -> u32 {
        run.f.sessions.inner.limit.tried.load(Ordering::SeqCst)
    }

    fn fail_stops(sessions: &Sessions) {
        sessions.inner.limit.fail_stop.store(true, Ordering::SeqCst);
    }

    async fn unscheduled(script: &str) -> (Fixture, Arc<FakeClock>, Arc<Wall>, SessionId) {
        let f = Fixture::new(script).await;
        let clock = Arc::new(FakeClock::new());
        let wall = Arc::new(Wall(AtomicU64::new(T0)));
        let _ = f.sessions.inner.clock.set(clock.clone());
        let _ = f.sessions.inner.wall.set(wall.clone());
        let id = f.start().await;
        (f, clock, wall, id)
    }

    async fn scheduled_with(script: &str, settings: Option<(Option<u32>, Option<OnLimit>)>) -> Run {
        let (f, clock, wall, id) = unscheduled(script).await;
        let schedule_id = ScheduleId::random();
        let slot = EpochMs(T0 - 5 * 60 * MINUTE_MS);
        if let Some((limit_minutes, on_limit)) = settings {
            set_schedule(&f, 1, Some(schedule(schedule_id, limit_minutes, on_limit)));
        }
        let live = f.sessions.inner.live(id).unwrap();
        {
            let mut body = live.body.lock().await;
            body.origin = Some(Origin::Scheduled {
                schedule: schedule_id,
                slot,
            });
            f.sessions.inner.write(body.clone()).await.unwrap();
        }
        note(
            &f,
            schedule_id,
            slot,
            T0,
            TrailEvent::Started {
                session: id,
                limit_minutes: settings
                    .and_then(|(limit, _)| limit)
                    .unwrap_or(Schedule::DEFAULT_LIMIT_MINUTES),
                on_limit: settings.and_then(|(_, on)| on).unwrap_or(OnLimit::Stop),
            },
        );
        Run {
            f,
            clock,
            wall,
            id,
            schedule: schedule_id,
            slot,
        }
    }

    async fn scheduled() -> Run {
        scheduled_with(ALIVE, Some((None, None))).await
    }

    async fn hook(run: &Run, hook: state::Hook) -> SessionState {
        drive(&run.f, run.id, Event::Hook(hook)).await
    }

    async fn drive(f: &Fixture, id: SessionId, event: Event) -> SessionState {
        let live = f.sessions.inner.live(id).unwrap();
        f.sessions.inner.event(&live, event).await.unwrap()
    }

    async fn working(run: &Run) {
        hook(run, state::Hook::SessionStart).await;
        assert_eq!(
            hook(run, state::Hook::UserPromptSubmit).await,
            SessionState::Working
        );
    }

    fn pass_time(run: &Run, by: Duration) {
        run.clock.advance(by);
        run.wall.advance(by);
    }

    async fn pass(run: &Run) {
        run.f.sessions.inner.limit_pass().await;
    }

    async fn until_done(run: &Run) {
        until("limit_done to be written", || !done(run).is_empty()).await;
    }

    async fn until_exit_applied(run: &Run) {
        run.f.until_state(run.id, SessionState::Finished).await;
        until("the exit to be applied", || {
            run.f.sessions.inner.live(run.id).is_none()
        })
        .await;
    }

    async fn restart(run: &mut Run, before_adopt: impl FnOnce(&Sessions)) {
        let f = &mut run.f;
        f.server.abort();
        let _ = (&mut f.server).await;
        let new = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in)
        .with_clock(run.clock.clone())
        .with_wall(run.wall.clone());
        before_adopt(&new);
        drop(std::mem::replace(&mut f.sessions, new));
        f.sessions.adopt().await;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
            .await
            .unwrap();
        let router = f.sessions.router();
        f.server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
    }

    fn archive(f: &Fixture, id: WorkspaceId) {
        let mut store = f.store.lock().unwrap();
        let record = Record {
            owner: f.me,
            version: store.own_next_version().unwrap(),
            deleted: true,
            body: Workspace {
                id,
                project: ProjectId::random(),
                name: "w".into(),
                branch: "feature".into(),
                base: "main".into(),
                setup: None,
            },
        };
        store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
    }

    fn terminal_deleted(run: &Run) -> Option<bool> {
        let terminal = run.f.record(run.id).unwrap().body.terminal;
        run.f
            .store
            .lock()
            .unwrap()
            .terminal(terminal)
            .unwrap()
            .map(|r| r.deleted)
    }

    async fn stopped_after_the_limit(run: &Run) {
        pass_time(run, 120 * MINUTE);
        pass(run).await;
        assert_eq!(
            overs(run),
            vec![TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            }]
        );
        run.f.until_state(run.id, SessionState::Finished).await;
        until_done(run).await;
        assert_eq!(
            done(run),
            vec![TrailEvent::LimitDone {
                action: OnLimit::Stop
            }]
        );
        until("the terminal record to be deleted", || {
            terminal_deleted(run) == Some(true)
        })
        .await;
    }

    #[tokio::test]
    async fn a_working_session_under_its_limit_is_left_alone() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 119 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_working_session_past_its_limit_is_stopped_once_and_settles() {
        let run = scheduled().await;
        working(&run).await;
        stopped_after_the_limit(&run).await;
        pass(&run).await;
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
        assert_eq!(done(&run).len(), 1);
    }

    #[tokio::test]
    async fn a_session_waiting_for_a_person_past_its_limit_is_stopped() {
        let run = scheduled().await;
        working(&run).await;
        assert_eq!(
            hook(&run, state::Hook::Notification).await,
            SessionState::WaitingForYou
        );
        stopped_after_the_limit(&run).await;
    }

    #[tokio::test]
    async fn a_stuck_session_past_its_limit_is_stopped() {
        let run = scheduled().await;
        working(&run).await;
        assert_eq!(
            drive(&run.f, run.id, Event::Stalled).await,
            SessionState::Stuck
        );
        stopped_after_the_limit(&run).await;
    }

    #[tokio::test]
    async fn under_notify_limit_done_is_written_at_once_and_the_session_runs_on() {
        let run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(
            overs(&run),
            vec![TrailEvent::OverLimit {
                action: OnLimit::Notify,
                limit_minutes: 120,
            }]
        );
        assert_eq!(
            done(&run),
            vec![TrailEvent::LimitDone {
                action: OnLimit::Notify
            }]
        );
        assert_eq!(tried(&run), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_starting_or_idle_session_is_not_checked_and_one_that_works_again_is() {
        let run = scheduled().await;
        pass_time(&run, 200 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(
            hook(&run, state::Hook::SessionStart).await,
            SessionState::Idle
        );
        pass(&run).await;
        assert!(overs(&run).is_empty());
        fail_stops(&run.f.sessions);
        assert_eq!(
            hook(&run, state::Hook::UserPromptSubmit).await,
            SessionState::Working
        );
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
    }

    #[tokio::test]
    async fn a_session_idle_after_its_first_turn_is_not_checked_until_it_works_again() {
        let run = scheduled().await;
        working(&run).await;
        assert_eq!(hook(&run, state::Hook::Stop).await, SessionState::Idle);
        pass_time(&run, 200 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        fail_stops(&run.f.sessions);
        assert_eq!(
            hook(&run, state::Hook::PostToolUse).await,
            SessionState::Working
        );
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
    }

    #[tokio::test]
    async fn a_session_a_person_prompted_is_never_checked_before_or_after_a_restart() {
        let mut run = scheduled().await;
        working(&run).await;
        note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
        pass_time(&run, 500 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        restart(&mut run, |_| {}).await;
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_failed_stop_is_tried_on_the_next_two_passes_then_stop_failed_is_written_once() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 3);
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 3);
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 1);
        assert_eq!(overs(&run).len(), 1);
        assert!(done(&run).is_empty());
    }

    #[tokio::test]
    async fn a_prompt_between_tries_ends_the_tries() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
        pass(&run).await;
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
    }

    #[tokio::test]
    async fn an_adopted_session_with_an_unfinished_stop_is_stopped_again_with_its_tries_afresh() {
        let mut run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        for _ in 0..4 {
            pass(&run).await;
        }
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 1);
        restart(&mut run, fail_stops).await;
        pass(&run).await;
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 3);
        assert_eq!(overs(&run).len(), 1);
    }

    #[tokio::test]
    async fn an_adopted_running_session_with_over_limit_stop_is_stopped() {
        let mut run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        restart(&mut run, |_| {}).await;
        pass(&run).await;
        run.f.until_state(run.id, SessionState::Finished).await;
        until_done(&run).await;
        assert_eq!(overs(&run).len(), 1);
        assert_eq!(done(&run).len(), 1);
    }

    #[tokio::test]
    async fn a_prompt_between_tries_after_adoption_ends_the_tries() {
        let mut run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        restart(&mut run, fail_stops).await;
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 1);
    }

    #[tokio::test]
    async fn a_session_that_ended_before_the_restart_with_over_limit_stop_gets_limit_done() {
        let mut run = scheduled_with("- wait_input\n- exit: 0\n", Some((None, None))).await;
        working(&run).await;
        run.f.enter(run.id).await;
        until_exit_applied(&run).await;
        note(
            &run.f,
            run.schedule,
            run.slot,
            T0,
            TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            },
        );
        restart(&mut run, |_| {}).await;
        assert!(done(&run).is_empty());
        pass(&run).await;
        pass(&run).await;
        assert_eq!(
            done(&run),
            vec![TrailEvent::LimitDone {
                action: OnLimit::Stop
            }]
        );
    }

    #[tokio::test]
    async fn an_adopted_session_with_over_limit_notify_gets_limit_done() {
        let mut run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
        working(&run).await;
        note(
            &run.f,
            run.schedule,
            run.slot,
            T0,
            TrailEvent::OverLimit {
                action: OnLimit::Notify,
                limit_minutes: 120,
            },
        );
        restart(&mut run, |_| {}).await;
        pass(&run).await;
        pass(&run).await;
        assert_eq!(
            done(&run),
            vec![TrailEvent::LimitDone {
                action: OnLimit::Notify
            }]
        );
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    mod notify_after_an_end {
        use super::*;

        fn over_notify(run: &Run) {
            note(
                &run.f,
                run.schedule,
                run.slot,
                T0,
                TrailEvent::OverLimit {
                    action: OnLimit::Notify,
                    limit_minutes: 120,
                },
            );
        }

        fn notified() -> Vec<TrailEvent> {
            vec![TrailEvent::LimitDone {
                action: OnLimit::Notify,
            }]
        }

        #[tokio::test]
        async fn a_session_that_ended_before_the_restart_with_over_limit_notify_gets_limit_done_once()
         {
            let mut run = scheduled_with(
                "- wait_input\n- exit: 0\n",
                Some((None, Some(OnLimit::Notify))),
            )
            .await;
            working(&run).await;
            run.f.enter(run.id).await;
            until_exit_applied(&run).await;
            over_notify(&run);
            restart(&mut run, |_| {}).await;
            assert!(done(&run).is_empty());
            pass(&run).await;
            pass(&run).await;
            assert_eq!(done(&run), notified());
        }

        #[tokio::test]
        async fn an_adopted_session_with_over_limit_notify_that_ends_before_a_pass_gets_limit_done_once()
         {
            let mut run = scheduled_with(
                "- wait_input\n- exit: 0\n",
                Some((None, Some(OnLimit::Notify))),
            )
            .await;
            working(&run).await;
            over_notify(&run);
            restart(&mut run, |_| {}).await;
            assert!(done(&run).is_empty());
            run.f.enter(run.id).await;
            run.f.until_state(run.id, SessionState::Finished).await;
            until_done(&run).await;
            pass(&run).await;
            pass(&run).await;
            assert_eq!(done(&run), notified());
        }
    }

    #[tokio::test]
    async fn an_adopted_session_is_aged_by_the_wall_clock_from_its_started_event() {
        let mut run = scheduled().await;
        working(&run).await;
        pass_time(&run, 90 * MINUTE);
        restart(&mut run, fail_stops).await;
        run.clock.advance(1000 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        run.wall.advance(29 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        run.wall.advance(MINUTE);
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
        assert_eq!(tried(&run), 1);
    }

    #[tokio::test]
    async fn a_session_with_no_origin_is_never_checked() {
        let (f, clock, wall, id) = unscheduled(ALIVE).await;
        drive(&f, id, Event::Hook(state::Hook::SessionStart)).await;
        drive(&f, id, Event::Hook(state::Hook::UserPromptSubmit)).await;
        clock.advance(1000 * MINUTE);
        wall.advance(1000 * MINUTE);
        f.sessions.inner.limit_pass().await;
        assert!(
            f.store
                .lock()
                .unwrap()
                .over_limit_trails_since(EpochMs(0))
                .unwrap()
                .is_empty()
        );
        assert_eq!(f.state(id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_lowered_limit_applies_to_a_running_session() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 30 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        set_schedule(
            &run.f,
            2,
            Some(schedule(run.schedule, Some(30), Some(OnLimit::Stop))),
        );
        pass(&run).await;
        assert_eq!(
            overs(&run),
            vec![TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 30,
            }]
        );
    }

    #[tokio::test]
    async fn a_removed_schedule_takes_its_limit_and_action_from_the_started_event() {
        let run = scheduled_with(ALIVE, None).await;
        note(
            &run.f,
            run.schedule,
            run.slot,
            T0,
            TrailEvent::Started {
                session: run.id,
                limit_minutes: 45,
                on_limit: OnLimit::Notify,
            },
        );
        working(&run).await;
        pass_time(&run, 44 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        pass_time(&run, MINUTE);
        pass(&run).await;
        assert_eq!(
            overs(&run),
            vec![TrailEvent::OverLimit {
                action: OnLimit::Notify,
                limit_minutes: 45,
            }]
        );
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn archived_is_written_once_when_the_workspace_record_is_deleted() {
        let run = scheduled().await;
        pass(&run).await;
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 0);
        let workspace = run.f.record(run.id).unwrap().body.workspace;
        archive(&run.f, workspace);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 1);
    }

    #[tokio::test]
    async fn archived_is_not_written_again_once_the_prune_has_deleted_it() {
        let run = scheduled().await;
        archive(&run.f, run.f.record(run.id).unwrap().body.workspace);
        pass(&run).await;
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 1);
        prune_the_trail(&run, T0 + 1);
        pass(&run).await;
        assert_eq!(trail(&run), []);
    }

    mod archived_after_the_session_record {
        use foundry_proto::record::Terminal;
        use foundry_proto::state::TerminalState;

        use super::*;

        const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

        fn write(run: &Run, make: impl FnOnce(MachineId, u64) -> AnyRecord) {
            let me = run.f.me;
            let mut store = run.f.store.lock().unwrap();
            store.write_own(|version| make(me, version)).unwrap();
        }

        fn begun(session: SessionId) -> TrailEvent {
            TrailEvent::Started {
                session,
                limit_minutes: 120,
                on_limit: OnLimit::Stop,
            }
        }

        async fn settled() -> Run {
            let f = Fixture::in_dir(ALIVE, &std::env::temp_dir()).await;
            let clock = Arc::new(FakeClock::new());
            let wall = Arc::new(Wall(AtomicU64::new(T0)));
            let _ = f.sessions.inner.clock.set(clock.clone());
            let _ = f.sessions.inner.wall.set(wall.clone());
            let run = Run {
                f,
                clock,
                wall,
                id: SessionId::random(),
                schedule: ScheduleId::random(),
                slot: EpochMs(T0 - 5 * 60 * MINUTE_MS),
            };
            set_schedule(&run.f, 1, Some(schedule(run.schedule, None, None)));
            note(&run.f, run.schedule, run.slot, T0, begun(run.id));
            let (terminal, workspace) = (TerminalId::random(), WorkspaceId::random());
            write(&run, |owner, version| {
                AnyRecord::Terminal(Record {
                    owner,
                    version,
                    deleted: true,
                    body: Terminal {
                        id: terminal,
                        workspace,
                        state: TerminalState::Exited,
                        exit_code: Some(0),
                    },
                })
            });
            write(&run, |owner, version| {
                AnyRecord::Session(Record {
                    owner,
                    version,
                    deleted: false,
                    body: Session {
                        id: run.id,
                        workspace,
                        terminal,
                        provider: foundry_proto::factory::Provider::Claude,
                        model: MODEL.into(),
                        ran_model: None,
                        state: SessionState::Finished,
                        name: None,
                        since: Some(T0),
                        folder: None,
                        conversation: Some("conv-a".into()),
                        transcript: None,
                        resumed_from: None,
                        account: None,
                        run: None,
                        origin: Some(Origin::Scheduled {
                            schedule: run.schedule,
                            slot: run.slot,
                        }),
                        director_thread: false,
                        cut_off: false,
                    },
                })
            });
            run
        }

        async fn expired() -> Run {
            let run = settled().await;
            run.wall.advance(WEEK);
            run.f.sessions.expire_settled().await;
            deleted_record(&run);
            run
        }

        fn deleted_record(run: &Run) -> Record<Session> {
            let record = run.f.store.lock().unwrap().session(run.id).unwrap();
            let record = record.expect("the session's record is kept");
            assert!(record.deleted);
            record
        }

        fn workspace(run: &Run) -> WorkspaceId {
            deleted_record(run).body.workspace
        }

        fn stored_workspace(run: &Run) -> WorkspaceId {
            run.f.record(run.id).unwrap().body.workspace
        }

        fn stand(run: &Run, id: WorkspaceId) {
            write(run, |owner, version| {
                AnyRecord::Workspace(Record {
                    owner,
                    version,
                    deleted: false,
                    body: Workspace {
                        id,
                        project: ProjectId::random(),
                        name: "w".into(),
                        branch: "feature".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
            });
        }

        fn spoil_the_workspace(run: &Run) {
            let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
            let spoilt = db
                .execute(
                    "UPDATE records SET record = '{}' WHERE kind = 'workspace' AND id = ?1",
                    [workspace(run).to_string()],
                )
                .unwrap();
            assert_eq!(spoilt, 1);
        }

        async fn reads_in_the_next_pass(run: &Run) -> (bool, bool) {
            let failing = |op| run.f.store.lock().unwrap().failing(op) == 0;
            run.f.store.lock().unwrap().fail(Op::SlotEvents, 1);
            pass(run).await;
            let trail = failing(Op::SlotEvents);
            run.f.store.lock().unwrap().clear_faults();
            run.f.store.lock().unwrap().fail(Op::Workspace, 1);
            pass(run).await;
            let workspace = failing(Op::Workspace);
            run.f.store.lock().unwrap().clear_faults();
            (workspace, trail)
        }

        fn archived(run: &Run) -> usize {
            count(run, |e| matches!(e, TrailEvent::Archived))
        }

        #[tokio::test]
        async fn a_session_record_deleted_by_expiry_gives_one_archived_after_two_passes() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            pass(&run).await;
            assert_eq!(archived(&run), 1);
        }

        #[tokio::test]
        async fn a_session_record_deleted_by_a_resume_gives_one_archived_after_two_passes() {
            let run = settled().await;
            let outcome: Result<Unsettled, SessionError> = run
                .f
                .sessions
                .unsettle(
                    run.id,
                    |_, _| async { panic!("nothing is restored") },
                    |_| async { Ok(TerminalId::random()) },
                )
                .await;
            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            pass(&run).await;
            assert_eq!(archived(&run), 0);
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            pass(&run).await;
            assert_eq!(archived(&run), 1);
        }

        #[tokio::test]
        async fn a_deleted_record_whose_workspace_still_stands_gives_no_archived() {
            let run = expired().await;
            let id = workspace(&run);
            pass(&run).await;
            assert_eq!(archived(&run), 0);
            stand(&run, id);
            pass(&run).await;
            pass(&run).await;
            assert_eq!(archived(&run), 0);
        }

        #[tokio::test]
        async fn a_pruned_trail_gives_no_archived_for_a_deleted_record() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            prune_the_trail(&run, run.wall.0.load(Ordering::SeqCst) + 1);
            pass(&run).await;
            pass(&run).await;
            assert_eq!(trail(&run), []);
        }

        #[tokio::test]
        async fn a_deleted_record_with_over_limit_stop_gets_archived_and_no_limit_done() {
            let run = expired().await;
            let over = TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            };
            note(&run.f, run.schedule, run.slot, T0, over.clone());
            pass(&run).await;
            assert_eq!(trail(&run), [begun(run.id), over.clone()]);
            archive(&run.f, workspace(&run));
            pass(&run).await;
            pass(&run).await;
            assert_eq!(trail(&run), [begun(run.id), over, TrailEvent::Archived]);
            assert_eq!(tried(&run), 0);
        }

        #[tokio::test]
        async fn a_slot_with_two_session_records_gets_one_archived() {
            let run = expired().await;
            let mut second = deleted_record(&run);
            second.body.id = SessionId::random();
            second.body.terminal = TerminalId::random();
            note(&run.f, run.schedule, run.slot, T0, begun(second.body.id));
            write(&run, |_, version| {
                second.version = version;
                AnyRecord::Session(second)
            });
            archive(&run.f, workspace(&run));
            pass(&run).await;
            pass(&run).await;
            assert_eq!(archived(&run), 1);
        }

        #[tokio::test]
        async fn another_machines_deleted_session_record_is_left_to_that_machine() {
            let run = expired().await;
            let (peer, schedule) = (MachineId::random(), ScheduleId::random());
            let mut record = deleted_record(&run);
            record.owner = peer;
            record.version = 1;
            record.body.id = SessionId::random();
            record.body.origin = Some(Origin::Scheduled {
                schedule,
                slot: run.slot,
            });
            let theirs = begun(record.body.id);
            note(&run.f, schedule, run.slot, T0, theirs.clone());
            run.f
                .store
                .lock()
                .unwrap()
                .apply(&AnyRecord::Session(record), peer)
                .unwrap();
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            assert_eq!(trail_of(&run.f, schedule, run.slot), [theirs]);
        }

        fn now(run: &Run) -> u64 {
            run.wall.0.load(Ordering::SeqCst)
        }

        fn archived_at(run: &Run) -> Vec<u64> {
            let store = run.f.store.lock().unwrap();
            let events = store.readable_slot_events(run.schedule, run.slot).unwrap();
            events
                .into_iter()
                .filter(|stored| stored.body.event == TrailEvent::Archived)
                .map(|stored| stored.body.at.0)
                .collect()
        }

        fn in_the_digest(run: &Run, from: u64) -> bool {
            let store = run.f.store.lock().unwrap();
            let digest =
                crate::digest::since(&*store, &[], &BTreeMap::new(), EpochMs(from)).unwrap();
            digest.scheduled.iter().any(|slot| slot.slot == run.slot)
        }

        #[tokio::test]
        async fn a_workspace_archived_before_the_first_pass_does_not_bring_its_slot_into_the_digest()
         {
            let run = expired().await;
            let last = T0 + MINUTE_MS;
            note(
                &run.f,
                run.schedule,
                run.slot,
                last,
                TrailEvent::Ended { code: Some(0) },
            );
            archive(&run.f, workspace(&run));
            let from = now(&run) - 24 * 60 * MINUTE_MS;
            pass(&run).await;
            assert_eq!(archived_at(&run), [last]);
            assert!(!in_the_digest(&run, from));
            assert!(in_the_digest(&run, T0));
            prune_the_trail(&run, last + 1);
            pass(&run).await;
            assert_eq!(trail(&run), []);
        }

        #[tokio::test]
        async fn a_workspace_archived_between_two_passes_brings_its_slot_into_the_digest() {
            let run = expired().await;
            pass(&run).await;
            let from = now(&run);
            run.wall.advance(MINUTE);
            archive(&run.f, workspace(&run));
            assert!(!in_the_digest(&run, from));
            pass(&run).await;
            assert_eq!(archived_at(&run), [from + MINUTE_MS]);
            assert!(in_the_digest(&run, from));
        }

        #[tokio::test]
        async fn a_refused_archived_is_written_later_with_the_time_of_that_pass() {
            let run = expired().await;
            pass(&run).await;
            archive(&run.f, workspace(&run));
            let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
            db.execute_batch(
                "CREATE TRIGGER refuse_trail BEFORE INSERT ON factory_records
                 WHEN NEW.kind = 'schedule_event'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
            )
            .unwrap();
            pass(&run).await;
            assert_eq!(archived(&run), 0);
            db.execute_batch("DROP TRIGGER refuse_trail").unwrap();
            run.wall.advance(MINUTE);
            pass(&run).await;
            assert_eq!(archived_at(&run), [now(&run)]);
        }

        #[tokio::test]
        async fn a_kept_record_of_the_slot_gives_archived_the_time_of_the_pass() {
            let run = expired().await;
            let mut kept = deleted_record(&run);
            kept.deleted = false;
            kept.body.id = SessionId::random();
            kept.body.terminal = TerminalId::random();
            note(&run.f, run.schedule, run.slot, T0, begun(kept.body.id));
            write(&run, |_, version| {
                kept.version = version;
                AnyRecord::Session(kept)
            });
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived_at(&run), [now(&run)]);
        }

        #[tokio::test]
        async fn a_deleted_record_with_an_unreadable_workspace_does_not_stop_the_pass() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            spoil_the_workspace(&run);
            let schedule = ScheduleId::random();
            let mut owes = deleted_record(&run);
            owes.deleted = false;
            owes.body.id = SessionId::random();
            owes.body.terminal = TerminalId::random();
            owes.body.workspace = WorkspaceId::random();
            owes.body.origin = Some(Origin::Scheduled {
                schedule,
                slot: run.slot,
            });
            let over = TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            };
            note(&run.f, schedule, run.slot, T0, over.clone());
            write(&run, |_, version| {
                owes.version = version;
                AnyRecord::Session(owes)
            });
            pass(&run).await;
            let done = TrailEvent::LimitDone {
                action: OnLimit::Stop,
            };
            assert_eq!(trail_of(&run.f, schedule, run.slot), [over, done]);
            assert_eq!(archived(&run), 0);
        }

        #[tokio::test]
        async fn a_workspace_seen_standing_only_beside_a_kept_record_gives_the_time_of_the_pass() {
            let run = settled().await;
            let id = stored_workspace(&run);
            stand(&run, id);
            pass(&run).await;
            run.wall.advance(WEEK);
            run.f.sessions.expire_settled().await;
            deleted_record(&run);
            archive(&run.f, id);
            let from = now(&run) - 1;
            pass(&run).await;
            assert_eq!(archived_at(&run), [now(&run)]);
            assert!(in_the_digest(&run, from));
        }

        #[tokio::test]
        async fn a_deleted_record_already_marked_archived_is_not_read_again() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            pass(&run).await;
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
        }

        #[tokio::test]
        async fn a_deleted_record_whose_trail_was_pruned_is_not_read_again() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            prune_the_trail(&run, now(&run) + 1);
            pass(&run).await;
            assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
        }

        #[tokio::test]
        async fn a_deleted_record_whose_workspace_stands_has_no_trail_read_and_is_looked_at_again()
        {
            let run = expired().await;
            stand(&run, workspace(&run));
            pass(&run).await;
            assert_eq!(reads_in_the_next_pass(&run).await, (true, false));
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
        }

        #[tokio::test]
        async fn deleted_records_in_one_workspace_read_it_once_in_a_pass() {
            let run = expired().await;
            stand(&run, workspace(&run));
            let mut other = deleted_record(&run);
            other.body.id = SessionId::random();
            write(&run, |_, version| {
                other.version = version;
                AnyRecord::Session(other)
            });
            let reads = || {
                run.f
                    .sessions
                    .inner
                    .limit
                    .workspace_reads
                    .load(Ordering::SeqCst)
            };
            let before = reads();
            pass(&run).await;
            assert_eq!(reads() - before, 1);
            pass(&run).await;
            assert_eq!(reads() - before, 2);
        }

        #[tokio::test]
        async fn a_settled_deleted_record_that_comes_back_is_read_again() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            pass(&run).await;
            pass(&run).await;
            let mut back = deleted_record(&run);
            assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
            back.deleted = false;
            write(&run, |_, version| {
                back.version = version;
                AnyRecord::Session(back)
            });
            assert_eq!(reads_in_the_next_pass(&run).await, (true, true));
        }

        #[tokio::test]
        async fn a_kept_record_already_marked_archived_is_still_read() {
            let run = settled().await;
            archive(&run.f, stored_workspace(&run));
            pass(&run).await;
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            assert_eq!(reads_in_the_next_pass(&run).await, (true, true));
        }

        #[tokio::test]
        async fn an_unreadable_workspace_of_a_deleted_record_is_warned_about_once() {
            let run = expired().await;
            archive(&run.f, workspace(&run));
            spoil_the_workspace(&run);
            let logs = Logged::default();
            let _capture = logs.capture();
            pass(&run).await;
            pass(&run).await;
            let text = logs.text();
            assert_eq!(text.matches("cannot be read").count(), 1, "{text}");
            stand(&run, workspace(&run));
            pass(&run).await;
            archive(&run.f, workspace(&run));
            pass(&run).await;
            assert_eq!(archived(&run), 1);
        }

        #[tokio::test]
        async fn a_busy_store_ends_the_pass_and_the_next_pass_writes_archived() {
            let run = expired().await;
            let schedule = ScheduleId::random();
            let mut second = deleted_record(&run);
            second.body.id = SessionId::random();
            second.body.origin = Some(Origin::Scheduled {
                schedule,
                slot: run.slot,
            });
            let start = begun(second.body.id);
            note(&run.f, schedule, run.slot, T0, start.clone());
            write(&run, |_, version| {
                second.version = version;
                AnyRecord::Session(second)
            });
            archive(&run.f, workspace(&run));
            run.f.store.lock().unwrap().fail(Op::Workspace, 1);
            pass(&run).await;
            assert_eq!(archived(&run), 0);
            assert_eq!(trail_of(&run.f, schedule, run.slot), vec![start.clone()]);
            pass(&run).await;
            assert_eq!(archived(&run), 1);
            assert_eq!(
                trail_of(&run.f, schedule, run.slot),
                [start, TrailEvent::Archived]
            );
        }
    }

    #[tokio::test]
    async fn another_machines_scheduled_session_is_left_to_that_machine() {
        let run = scheduled().await;
        let (peer, schedule) = (MachineId::random(), ScheduleId::random());
        let mut body = run.f.record(run.id).unwrap().body;
        body.id = SessionId::random();
        body.terminal = TerminalId::random();
        body.workspace = WorkspaceId::random();
        body.state = SessionState::Finished;
        body.origin = Some(Origin::Scheduled {
            schedule,
            slot: run.slot,
        });
        let events = [
            TrailEvent::Started {
                session: body.id,
                limit_minutes: 120,
                on_limit: OnLimit::Stop,
            },
            TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            },
        ];
        {
            let mut store = run.f.store.lock().unwrap();
            let gone = Record {
                owner: peer,
                version: 1,
                deleted: true,
                body: Workspace {
                    id: body.workspace,
                    project: ProjectId::random(),
                    name: "w".into(),
                    branch: "feature".into(),
                    base: "main".into(),
                    setup: None,
                },
            };
            store.apply(&AnyRecord::Workspace(gone), peer).unwrap();
            let session = Record {
                owner: peer,
                version: 2,
                deleted: false,
                body,
            };
            store.apply(&AnyRecord::Session(session), peer).unwrap();
            for (version, event) in (1..).zip(events.clone()) {
                let record = FactoryRecord {
                    owner: peer,
                    version,
                    body: FactoryBody::ScheduleEvent(ScheduleEvent {
                        schedule,
                        slot: run.slot,
                        at: EpochMs(T0),
                        event,
                    }),
                };
                store.apply_factory(&record, peer).unwrap();
            }
        }
        pass_time(&run, 240 * MINUTE);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(trail_of(&run.f, schedule, run.slot), events);
        assert_eq!(tried(&run), 0);
    }

    fn prune_the_trail(run: &Run, before: u64) {
        note(
            &run.f,
            ScheduleId::random(),
            run.slot,
            before,
            TrailEvent::Prompted,
        );
        run.f
            .store
            .lock()
            .unwrap()
            .forget_away_records_before(EpochMs(before))
            .unwrap();
        assert_eq!(trail(run), []);
    }

    #[tokio::test]
    async fn a_session_a_person_prompted_is_not_stopped_once_the_prune_has_deleted_its_trail() {
        let run = scheduled().await;
        working(&run).await;
        note(&run.f, run.schedule, run.slot, T0 + 1, TrailEvent::Prompted);
        pass_time(&run, 91 * 24 * 60 * MINUTE);
        prune_the_trail(&run, T0 + 2);
        pass(&run).await;
        assert_eq!(trail(&run), []);
        assert_eq!(tried(&run), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_session_reported_under_notify_is_not_reported_again_after_the_prune() {
        let run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
        pass_time(&run, 91 * 24 * 60 * MINUTE);
        prune_the_trail(&run, T0 + 121 * MINUTE_MS);
        pass(&run).await;
        assert_eq!(trail(&run), []);
    }

    #[tokio::test]
    async fn a_session_whose_over_limit_cannot_be_written_is_left_running_until_it_can() {
        let run = scheduled().await;
        working(&run).await;
        let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_trail BEFORE INSERT ON factory_records
             WHEN NEW.kind = 'schedule_event'
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(tried(&run), 0);
        assert_eq!(overs(&run), []);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
        db.execute_batch("DROP TRIGGER refuse_trail").unwrap();
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
        assert_eq!(tried(&run), 1);
    }

    fn prompted_after_the_read(run: &Run) {
        let store = run.f.store.clone();
        let (me, schedule, slot) = (run.f.me, run.schedule, run.slot);
        *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
            store
                .lock()
                .unwrap()
                .write_own_factory(
                    me,
                    FactoryBody::ScheduleEvent(ScheduleEvent {
                        schedule,
                        slot,
                        at: EpochMs(T0),
                        event: TrailEvent::Prompted,
                    }),
                )
                .unwrap();
        }));
    }

    #[tokio::test]
    async fn a_prompt_that_lands_after_the_pass_read_the_trail_keeps_the_session_running() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        prompted_after_the_read(&run);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(tried(&run), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_prompt_that_lands_after_the_pass_read_the_trail_ends_the_tries() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        prompted_after_the_read(&run);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
    }

    #[tokio::test]
    async fn a_longer_limit_set_after_the_pass_read_the_settings_keeps_the_session_running() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        let store = run.f.store.clone();
        let longer = schedule(run.schedule, Some(240), Some(OnLimit::Stop));
        *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
            let settings = SharedSettings {
                seq: 2,
                schedules: BTreeMap::from([(longer.id, longer)]),
                ..SharedSettings::default()
            };
            assert!(store.lock().unwrap().apply_settings(settings).unwrap());
        }));
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(tried(&run), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn notify_set_after_the_pass_read_the_settings_notifies_and_does_not_stop() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        let store = run.f.store.clone();
        let notify = schedule(run.schedule, None, Some(OnLimit::Notify));
        *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
            let settings = SharedSettings {
                seq: 2,
                schedules: BTreeMap::from([(notify.id, notify)]),
                ..SharedSettings::default()
            };
            assert!(store.lock().unwrap().apply_settings(settings).unwrap());
        }));
        pass(&run).await;
        assert_eq!(
            overs(&run),
            vec![TrailEvent::OverLimit {
                action: OnLimit::Notify,
                limit_minutes: 120,
            }]
        );
        assert_eq!(tried(&run), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    fn idle_after_the_read(run: &Run) {
        let live = run.f.sessions.inner.live(run.id).unwrap();
        *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
            live.body.lock().await.state = SessionState::Idle;
        }));
    }

    #[tokio::test]
    async fn a_session_that_went_idle_after_the_pass_read_the_store_is_not_stopped() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        idle_after_the_read(&run);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        assert_eq!(tried(&run), 0);
        assert!(run.f.sessions.inner.live(run.id).is_some());
    }

    #[tokio::test]
    async fn a_session_that_goes_idle_while_its_lock_is_held_after_the_read_is_not_stopped() {
        let run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        idle_after_the_read(&run);
        let live = run.f.sessions.inner.live(run.id).unwrap();
        let held = live.body.lock().await;
        let inner = run.f.sessions.inner.clone();
        let passing = tokio::spawn(async move { inner.limit_pass().await });
        until("the pass to read the store", || {
            run.f
                .sessions
                .inner
                .limit
                .after_read
                .lock()
                .unwrap()
                .is_none()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(held);
        passing.await.unwrap();
        assert_eq!(live.body.lock().await.state, SessionState::Idle);
        assert!(overs(&run).is_empty());
        assert_eq!(tried(&run), 0);
        assert!(run.f.sessions.inner.live(run.id).is_some());
    }

    #[tokio::test]
    async fn a_prompt_written_while_a_retry_waits_for_the_session_ends_the_tries() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        pass_time(&run, 120 * MINUTE);
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        let live = run.f.sessions.inner.live(run.id).unwrap();
        let held = live.body.lock().await;
        let inner = run.f.sessions.inner.clone();
        let retry = tokio::spawn(async move { inner.limit_pass().await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!retry.is_finished());
        note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
        drop(held);
        retry.await.unwrap();
        pass(&run).await;
        pass(&run).await;
        assert_eq!(tried(&run), 1);
        assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    }

    pub(super) fn spoil_slot(f: &Fixture, schedule: ScheduleId, slot: EpochMs) {
        let stranger = foundry_proto::ids::MachineId::random();
        let conn = rusqlite::Connection::open(f.data.path().join("foundry.db")).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        let changed = conn
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('schedule_event', ?1, ?2, 1, 'not a record')",
                rusqlite::params![
                    format!("{schedule}/{}/{stranger}/1", slot.0),
                    stranger.to_string()
                ],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    #[tokio::test]
    async fn a_slot_with_a_row_this_build_cannot_read_is_still_stopped_and_so_is_a_clean_one() {
        let run = scheduled_with(ALIVE, None).await;
        let other = run.f.start().await;
        let other_schedule = ScheduleId::random();
        {
            let live = run.f.sessions.inner.live(other).unwrap();
            let mut body = live.body.lock().await;
            body.origin = Some(Origin::Scheduled {
                schedule: other_schedule,
                slot: run.slot,
            });
            run.f.sessions.inner.write(body.clone()).await.unwrap();
        }
        note(
            &run.f,
            other_schedule,
            run.slot,
            T0,
            TrailEvent::Started {
                session: other,
                limit_minutes: 120,
                on_limit: OnLimit::Stop,
            },
        );
        working(&run).await;
        drive(&run.f, other, Event::Hook(state::Hook::SessionStart)).await;
        assert_eq!(
            drive(&run.f, other, Event::Hook(state::Hook::UserPromptSubmit)).await,
            SessionState::Working
        );
        spoil_slot(&run.f, run.schedule, run.slot);
        assert!(
            run.f
                .store
                .lock()
                .unwrap()
                .slot_events(run.schedule, run.slot)
                .is_err()
        );
        stopped_after_the_limit(&run).await;
        run.f.until_state(other, SessionState::Finished).await;
        let stop_done = TrailEvent::LimitDone {
            action: OnLimit::Stop,
        };
        until("the clean slot's limit_done to be written", || {
            trail_of(&run.f, other_schedule, run.slot).contains(&stop_done)
        })
        .await;
        assert!(
            trail_of(&run.f, other_schedule, run.slot).contains(&TrailEvent::OverLimit {
                action: OnLimit::Stop,
                limit_minutes: 120,
            })
        );
    }

    #[tokio::test]
    async fn a_session_the_limit_stopped_resumes_with_its_conversation() {
        let transcript = tempfile::NamedTempFile::new().unwrap();
        let script = format!(
            "- hook: {{event: SessionStart}}\n- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}\n- wait_input\n",
            transcript.path().display()
        );
        let run = scheduled_with(&script, Some((None, None))).await;
        until("conversation", || {
            run.f
                .record(run.id)
                .and_then(|r| r.body.conversation)
                .is_some()
        })
        .await;
        run.f.until_state(run.id, SessionState::Working).await;
        stopped_after_the_limit(&run).await;
        run.wall.0.store(crate::wall::system_ms(), Ordering::SeqCst);
        std::fs::write(run.f.data.path().join("script.yaml"), ALIVE).unwrap();
        let worktree = run.f.worktree.path().to_path_buf();
        let sessions = &run.f.sessions;
        let outcome = sessions
            .unsettle(
                run.id,
                |_, _| async { panic!("nothing is restored") },
                |resume| async move { sessions.start_resumed(&worktree, &resume).await },
            )
            .await;
        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let resumed = run
            .f
            .store
            .lock()
            .unwrap()
            .sessions_of(run.f.me)
            .unwrap()
            .into_iter()
            .find(|r| r.body.resumed_from == Some(run.id))
            .expect("a resumed session");
        assert_eq!(resumed.body.conversation.as_deref(), Some("conv-a"));
    }

    #[tokio::test]
    async fn a_session_this_daemon_started_is_aged_by_the_monotonic_clock_not_the_wall_clock() {
        let run = scheduled().await;
        working(&run).await;
        fail_stops(&run.f.sessions);
        run.wall.advance(1000 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        run.clock.advance(119 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        run.clock.advance(MINUTE);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(overs(&run).len(), 1);
    }

    #[tokio::test]
    async fn adopt_starts_the_pass_on_its_own_and_drop_aborts_it() {
        let mut run = scheduled().await;
        working(&run).await;
        pass_time(&run, 120 * MINUTE);
        restart(&mut run, |sessions| {
            fail_stops(sessions);
            *sessions.inner.limit.every.lock().unwrap() = Some(Duration::from_millis(20));
        })
        .await;
        until("the pass to write over_limit on its own", || {
            overs(&run).len() == 1
        })
        .await;
        let task = run
            .f
            .sessions
            .inner
            .limit
            .task
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        assert!(!task.is_finished());
        restart(&mut run, |_| {}).await;
        until("the dropped daemon's pass to be aborted", || {
            task.is_finished()
        })
        .await;
    }

    mod away {
        use foundry_proto::settings::{AwayKind, AwaySettings};

        use super::*;
        use crate::attention::Attention;
        use crate::coordinator::Coordinator;
        use crate::digest::webhook::{Parts, Poster};
        use crate::raise::{Item, Kind};
        use crate::secrets::NOTIFY_WEBHOOK;

        const LIMIT: u32 = 10;

        struct NoDialer;

        impl Dialer for NoDialer {
            fn dial(&self, _machine: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                Box::pin(async { Err(std::io::Error::other("no machine is dialled")) })
            }
        }

        async fn started_with_its_prompt() -> Run {
            let f = Fixture::new(ALIVE).await;
            let clock = Arc::new(FakeClock::new());
            let now = crate::wall::system_ms();
            let wall = Arc::new(Wall(AtomicU64::new(now)));
            let _ = f.sessions.inner.clock.set(clock.clone());
            let _ = f.sessions.inner.wall.set(wall.clone());
            let schedule_id = ScheduleId::random();
            let slot = EpochMs(now - MINUTE_MS);
            set_schedule(
                &f,
                1,
                Some(schedule(schedule_id, Some(LIMIT), Some(OnLimit::Stop))),
            );
            let choice = StartChoice {
                origin: Some(Origin::Scheduled {
                    schedule: schedule_id,
                    slot,
                }),
                limit_minutes: Some(LIMIT),
                on_limit: Some(OnLimit::Stop),
                ..StartChoice::default()
            };
            let id = f
                .sessions
                .start_chosen(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    MODEL,
                    None,
                    &choice,
                )
                .await
                .unwrap();
            let run = Run {
                f,
                clock,
                wall,
                id,
                schedule: schedule_id,
                slot,
            };
            until("started to be written", || !trail(&run).is_empty()).await;
            prompt(&run).await;
            run
        }

        async fn prompt(run: &Run) {
            let body = r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-1","transcript_path":"/t/conv-1.jsonl","prompt":"go"}"#;
            assert_eq!(
                loopback_hook(&run.f, run.id, body).await,
                StatusCode::NO_CONTENT
            );
        }

        fn node(run: &Run) -> (Peers, Arc<Coordinator>, Arc<Attention>) {
            let (me, store) = (run.f.me, run.f.store.clone());
            let peers = Peers::new(me, store.clone(), Arc::new(NoDialer));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let attention = Attention::new(me, store, peers.clone(), coordinator.clone());
            (peers, coordinator, Arc::new(attention))
        }

        async fn over_limit_items(run: &Run) -> Vec<Item> {
            let (_, _, attention) = node(run);
            let mut items = attention.items().await.unwrap();
            items.retain(|item| item.kind == Kind::ScheduledOverLimit);
            items
        }

        async fn posted(run: &Run) -> Vec<serde_json::Value> {
            let (told, mut posts) = tokio::sync::mpsc::unbounded_channel();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/hook", listener.local_addr().unwrap());
            let hook = Router::new().fallback(move |body: String| {
                told.send(body).unwrap();
                async {}
            });
            let hook = tokio::spawn(async move { axum::serve(listener, hook).await });
            {
                let mut store = run.f.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.machines = vec![Machine {
                    id: run.f.me,
                    name: "tower".into(),
                    address: "100.64.0.7".into(),
                    key: Default::default(),
                }];
                held.away = Some(AwaySettings {
                    digest_at: "07:30".into(),
                    zone: "UTC".into(),
                    notify: [AwayKind::ScheduledOverLimit].into(),
                });
                assert!(store.apply_settings(held).unwrap());
            }
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(NOTIFY_WEBHOOK, &url).unwrap();
            let (peers, coordinator, attention) = node(run);
            let poster = Poster::new(Parts {
                me: run.f.me,
                attention,
                store: run.f.store.clone(),
                peers,
                coordinator,
                secrets,
                wall: run.wall.clone(),
                clock: run.clock.clone(),
                port: 7420,
                within: Duration::from_secs(10),
                statuses: crate::api::factory::believed_statuses,
                failing: Arc::default(),
            });

            tokio::time::pause();
            let poster = tokio::spawn(poster.run());
            let mut bodies = Vec::new();
            while let Ok(body) = tokio::time::timeout(5 * MINUTE, posts.recv()).await {
                bodies.push(serde_json::from_str(&body.unwrap()).unwrap());
            }
            assert!(!poster.is_finished());
            poster.abort();
            hook.abort();
            tokio::time::resume();
            bodies
        }

        #[tokio::test]
        async fn a_scheduled_session_past_its_10_minutes_is_ended_and_its_item_is_posted() {
            let run = started_with_its_prompt().await;
            pass_time(&run, 9 * MINUTE);
            pass(&run).await;
            assert!(overs(&run).is_empty());
            pass_time(&run, MINUTE);
            pass(&run).await;
            run.f.until_state(run.id, SessionState::Finished).await;
            until_done(&run).await;

            let mut held = trail(&run);
            held.retain(|event| !matches!(event, TrailEvent::State { .. }));
            assert!(
                matches!(
                    held.as_slice(),
                    [
                        TrailEvent::Started {
                            limit_minutes: LIMIT,
                            on_limit: OnLimit::Stop,
                            ..
                        },
                        TrailEvent::FirstPrompt { .. },
                        TrailEvent::OverLimit {
                            action: OnLimit::Stop,
                            limit_minutes: LIMIT,
                        },
                        TrailEvent::Ended { .. },
                        TrailEvent::LimitDone {
                            action: OnLimit::Stop,
                        },
                    ]
                ),
                "{held:?}"
            );

            let items = over_limit_items(&run).await;
            assert_eq!(items.len(), 1, "{items:?}");
            let detail = items[0].detail.as_deref().unwrap();
            assert!(detail.starts_with("nightly-deps on "), "{detail}");
            assert!(detail.contains(": stopped after 10 minutes"), "{detail}");

            let posts = posted(&run).await;
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert_eq!(posts[0]["kind"], "scheduled_over_limit");
            assert_eq!(posts[0]["title"], "Scheduled session over its limit");
            assert_eq!(
                posts[0]["what"],
                "The scheduled session of nightly-deps on tower passed its 10-minute limit"
            );
        }

        #[tokio::test]
        async fn a_scheduled_session_a_person_prompts_before_its_limit_is_left_running() {
            let run = started_with_its_prompt().await;
            pass_time(&run, 5 * MINUTE);
            prompt(&run).await;
            assert_eq!(count(&run, |event| *event == TrailEvent::Prompted), 1);
            pass_time(&run, 500 * MINUTE);
            pass(&run).await;
            pass(&run).await;
            assert_eq!(overs(&run), []);
            assert_eq!(done(&run), []);
            assert_eq!(run.f.state(run.id), Some(SessionState::Working));
            assert_eq!(over_limit_items(&run).await, []);
            assert_eq!(posted(&run).await, Vec::<serde_json::Value>::new());
        }
    }
}

mod antigravity_sessions {
    use foundry_proto::away::TrailEvent;
    use foundry_proto::factory::Provider;
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::units::EpochMs;
    use serde_json::json;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::brief::StepKind;
    use super::unsettle::{ended, put};
    use super::*;

    const DONE: &str = "script-done";
    const SHOWN: &str = "- print_args
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: GEMINI_API_KEY
- print_env: SSH_CONNECTION
- print: script-done
- wait_line: never
";
    const APPROVAL: &str = "- wait_prompt
- wait_line: go
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
";
    const SCHEDULE: ScheduleId = ScheduleId(uuid::Uuid::from_u128(0x00a6_7e57));
    const SLOT: EpochMs = EpochMs(1_766_400_000_000);

    struct Agy {
        f: Fixture,
        held: Option<HeldClock>,
    }

    struct HeldClock {
        _until_dropped: std::sync::mpsc::Sender<()>,
    }

    impl HeldClock {
        fn new() -> Self {
            let (sender, dropped) = std::sync::mpsc::channel::<()>();
            tokio::task::spawn_blocking(move || dropped.recv_timeout(WAIT * 3));
            Self {
                _until_dropped: sender,
            }
        }
    }

    impl Agy {
        async fn new(script: &str) -> Self {
            let agy = Agy {
                f: Fixture::new(script).await,
                held: None,
            };
            let auth = agy.f.home.path().join(".gemini/antigravity-cli");
            std::fs::create_dir_all(&auth).unwrap();
            std::fs::write(auth.join("fake-auth-status.json"), r#"{"loggedIn": true}"#).unwrap();
            agy.runs("");
            agy
        }

        async fn on_a_held_clock(script: &str) -> Self {
            let held = HeldClock::new();
            Agy {
                held: Some(held),
                ..Self::new(script).await
            }
        }

        async fn until_state(&self, id: SessionId, want: SessionState) {
            until_paused(&format!("the session to be {want:?}"), || {
                self.f.state(id) == Some(want)
            })
            .await;
        }

        fn runs(&self, before: &str) {
            std::fs::write(
                self.f.data.path().join("agy.sh"),
                format!(
                    "{before}\nexec env HOME='{}' '{}' agy --script '{}' \"$@\"\n",
                    self.f.home.path().display(),
                    fake_agent().display(),
                    self.f.data.path().join("script.yaml").display(),
                ),
            )
            .unwrap();
        }

        async fn start(&self, prompt: Option<&str>) -> SessionId {
            self.start_as(prompt, StartChoice::default()).await.unwrap()
        }

        async fn start_as(
            &self,
            prompt: Option<&str>,
            choice: StartChoice,
        ) -> Result<SessionId, SessionError> {
            self.f
                .sessions
                .start_chosen(
                    WorkspaceId::random(),
                    self.f.worktree.path(),
                    MODEL,
                    prompt,
                    &StartChoice {
                        provider: Provider::Antigravity,
                        ..choice
                    },
                )
                .await
        }

        fn folder(&self, id: SessionId) -> PathBuf {
            let data = self.f.data.path().canonicalize().unwrap();
            data.join("agy").join(id.to_string())
        }

        fn folders(&self) -> usize {
            std::fs::read_dir(self.f.data.path().join("agy")).map_or(0, Iterator::count)
        }

        fn with_folder(&self, id: SessionId) -> PathBuf {
            let folder = self.folder(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("settings.json"), "{}").unwrap();
            folder
        }

        fn ended(&self) -> Session {
            Session {
                provider: Provider::Antigravity,
                transcript: None,
                ..ended(&self.f)
            }
        }

        fn journal(&self, id: SessionId) -> String {
            std::fs::read_to_string(self.folder(id).join("events.jsonl")).unwrap_or_default()
        }

        async fn journaled(&self, id: SessionId, marker: &str) {
            until_paused(&format!("{marker} in the journal"), || {
                self.journal(id).contains(marker)
            })
            .await;
        }

        async fn types(&self, id: SessionId, line: &str) {
            let terminal = self.f.record(id).unwrap().body.terminal;
            self.f
                .terminals
                .input(terminal, Bytes::from(format!("{line}\n")))
                .await
                .unwrap();
        }

        async fn printed(&self, id: SessionId, marker: &str) -> String {
            let terminal = self.f.record(id).unwrap().body.terminal;
            let (snapshot, mut output) = self.f.terminals.attach(terminal).await.unwrap();
            read_until(&snapshot.bytes, &mut output, |seen| seen.contains(marker)).await
        }

        async fn loses_posts(&mut self) {
            self.f.server.abort();
            let _ = (&mut self.f.server).await;
        }

        async fn restarted(&mut self) {
            self.stopped();
            self.f.sessions.adopt().await;
        }

        fn stopped(&mut self) {
            let config = self.f.sessions.inner.config.clone();
            let next = Sessions::new(
                self.f.me,
                self.f.store.clone(),
                self.f.terminals.clone(),
                self.f.data.path(),
                config,
            )
            .with_secrets(self.f.secrets.clone())
            .with_folders(crate::workspaces::folder_in);
            drop(std::mem::replace(&mut self.f.sessions, next));
        }

        fn unwritten(&self) -> usize {
            lock(&self.f.store).failing(Op::Apply("session"))
        }

        fn unreadable_record(&self, id: SessionId) {
            rusqlite::Connection::open(self.f.data.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "INSERT INTO records (kind, id, owner, version, record) \
                     VALUES ('session', ?1, ?2, 1000000, '{\"from\":\"a newer build\"}')",
                    rusqlite::params![id.to_string(), self.f.me.to_string()],
                )
                .unwrap();
        }

        fn count(&self, id: SessionId, kind: StepKind) -> usize {
            self.f
                .sessions
                .trail(id)
                .unwrap_or_default()
                .iter()
                .filter(|mark| mark.kind == kind)
                .count()
        }

        fn said(&self, id: SessionId) -> Option<String> {
            self.f.sessions.briefs().get(&id)?.said.clone()
        }

        fn events(&self) -> Vec<TrailEvent> {
            lock(&self.f.store)
                .slot_events(SCHEDULE, SLOT)
                .unwrap()
                .into_iter()
                .map(|held| held.body.event)
                .collect()
        }
    }

    fn arguments(seen: &str) -> Vec<&str> {
        seen.lines()
            .filter_map(|line| line.trim().strip_prefix("ARG="))
            .collect()
    }

    fn after<'a>(arguments: &[&'a str], flag: &str) -> Option<&'a str> {
        let at = arguments.iter().position(|argument| *argument == flag)?;
        arguments.get(at + 1).copied()
    }

    async fn a_minute_passes(agy: &Agy, id: SessionId, want: SessionState) {
        assert!(agy.held.is_some());
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(60)).await;
        agy.until_state(id, want).await;
    }

    mod refusals {
        use super::*;

        const MISSING: &str = "Antigravity is not installed on vps.";
        const OLD: &str = "Antigravity CLI on vps is 1.6.3. Foundry needs 1.6.4 or later. \
                           Run `agy update` there.";
        const SIGNED_OUT: &str = "Antigravity is not signed in on vps.";

        const PRINTS_OLD: &str = "[ \"$1\" = --version ] && echo 'agy 1.6.3' && exit 0";
        const IS_SIGNED_OUT: &str = "[ \"$1\" = login ] && exit 1";

        async fn named(script: &str) -> Agy {
            let agy = Agy::new(script).await;
            {
                let mut store = agy.f.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines = vec![Machine {
                    id: agy.f.me,
                    name: "vps".into(),
                    address: "127.0.0.1:1".into(),
                    key: Default::default(),
                }];
                store.apply_settings(settings).unwrap();
            }
            agy
        }

        fn with_no_agy(agy: &mut Agy) {
            let config = Config {
                agy: vec!["agy-that-is-nowhere".into()],
                grok: vec!["grok".into()],
                foundryd: built("foundryd"),
                codex: Vec::new(),
                claude: Vec::new(),
                claude_json: agy.f.claude_json(),
                hook_port: agy.f.port,
                gateway_url: None,
                sandbox: None,
            };
            agy.f.sessions = Sessions::new(
                agy.f.me,
                agy.f.store.clone(),
                agy.f.terminals.clone(),
                agy.f.data.path(),
                config,
            );
        }

        async fn start_refused(agy: &Agy, words: &str) {
            let refused = agy.start_as(Some("fix it"), StartChoice::default()).await;

            match refused {
                Err(SessionError::Refused(said)) => assert_eq!(said, words),
                other => panic!("not refused: {other:?}"),
            }
            assert_eq!(agy.folders(), 0);
            assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
            assert!(lock(&agy.f.sessions.inner.live).is_empty());
            let left = std::fs::read_dir(agy.f.data.path().join("sessions"));
            assert_eq!(left.map_or(0, Iterator::count), 0);
        }

        async fn resume_refused(agy: &Agy, words: &str) {
            let old = agy.ended();
            let folder = agy.with_folder(old.id);
            let old = put(&agy.f, agy.f.me, false, old);

            let refused = super::super::resume_on_its_account::resumed(&agy.f, old).await;

            match refused {
                Err(SessionError::Refused(said)) => assert_eq!(said, words),
                other => panic!("not refused: {other:?}"),
            }
            assert!(super::super::resume_on_its_account::replacement(&agy.f, old).is_none());
            assert!(folder.join("settings.json").is_file());
            assert_eq!(agy.folders(), 1);
        }

        #[tokio::test]
        async fn a_machine_with_no_agy_refuses_a_start_and_a_resume() {
            let mut agy = named(SHOWN).await;
            with_no_agy(&mut agy);
            start_refused(&agy, MISSING).await;
            resume_refused(&agy, MISSING).await;
        }

        #[tokio::test]
        async fn an_older_agy_refuses_a_start_and_a_resume_before_its_sign_in_is_looked_at() {
            let agy = named(SHOWN).await;
            agy.runs(&format!("{PRINTS_OLD}\n{IS_SIGNED_OUT}"));
            start_refused(&agy, OLD).await;
            resume_refused(&agy, OLD).await;
        }

        #[tokio::test]
        async fn a_signed_out_agy_refuses_a_start_and_a_resume() {
            let agy = named(SHOWN).await;
            agy.runs(IS_SIGNED_OUT);
            start_refused(&agy, SIGNED_OUT).await;
            resume_refused(&agy, SIGNED_OUT).await;
        }

        #[tokio::test]
        async fn each_start_asks_again() {
            let agy = named(SHOWN).await;
            agy.runs(IS_SIGNED_OUT);
            start_refused(&agy, SIGNED_OUT).await;

            agy.runs("");
            let id = agy.start(Some("fix it")).await;

            agy.printed(id, DONE).await;
        }

        #[tokio::test]
        async fn a_version_or_a_sign_in_that_is_not_known_refuses_nothing() {
            let unknown = [
                "[ \"$1\" = --version ] && exit 3",
                "[ \"$1\" = --version ] && echo 'agy, built today' && exit 0",
                "[ \"$1\" = login ] && exit 3",
            ];
            for before in unknown {
                let agy = named(SHOWN).await;
                agy.runs(before);

                let id = agy.start(Some("fix it")).await;

                agy.printed(id, DONE).await;
            }
        }

        #[tokio::test]
        async fn a_start_goes_ahead_once_the_version_has_taken_its_ten_seconds() {
            let agy = Agy::on_a_held_clock(SHOWN).await;
            let asked = agy.f.data.path().join("asked");
            agy.runs(&format!(
                "[ \"$1\" = --version ] && touch '{}' && exec sleep 61.358",
                asked.display()
            ));
            tokio::time::pause();
            let ask = async {
                until_paused("the version to be asked", || asked.exists()).await;
                tokio::time::advance(crate::antigravity::VERSION_WITHIN).await;
                tokio::time::resume();
            };

            let start = tokio::time::timeout(WAIT * 2, agy.start(Some("fix it")));
            let (id, ()) = tokio::join!(start, ask);

            agy.printed(id.expect("a start"), DONE).await;
        }
    }

    #[tokio::test]
    async fn a_resume_gets_no_lessons_also_with_a_hub() {
        let agy = Agy::new(SHOWN).await;
        let skill = agy.f.home.path().join(".claude/skills/triage");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
        let home = agy.f.home.path().to_path_buf();
        assert!(agy.f.sessions.inner.git_home.set(home).is_ok());
        let old = put(&agy.f, agy.f.me, false, agy.ended());

        let outcome = super::resume_on_its_account::resumed(&agy.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = super::resume_on_its_account::replacement(&agy.f, old).unwrap();
        let folder = agy.folder(new.body.id);
        assert!(folder.join("settings.json").is_file());
        assert!(!folder.join("lessons.json").exists());
        assert!(!crate::skills::folder(agy.f.data.path(), new.body.id).exists());
    }

    #[tokio::test]
    async fn a_start_runs_agy_on_its_own_folder_and_names_no_account() {
        let agy = Agy::new(SHOWN).await;

        let id = agy.start(Some("fix it")).await;

        let body = agy.f.record(id).unwrap().body;
        assert_eq!(body.provider, Provider::Antigravity);
        assert_eq!(body.account, None);
        assert_eq!(body.model, MODEL);
        let folder = agy.folder(id);
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let seen = agy.printed(id, DONE).await;
        let arguments = arguments(&seen);
        let path = folder.to_string_lossy();
        assert_eq!(after(&arguments, "--add-dir"), Some(&*path));
        assert_eq!(after(&arguments, "--model"), Some(MODEL));
        assert_eq!(after(&arguments, "--conversation"), None);
        assert_eq!(after(&arguments, "-i"), Some("fix it"));
        assert_eq!(
            after(&arguments, "--settings"),
            Some(&*format!("{path}/settings.json"))
        );
    }

    #[tokio::test]
    async fn on_a_machine_with_a_gateway_nothing_of_it_reaches_the_session() {
        let agy = Agy::new(SHOWN).await;

        let id = agy.start(Some("fix it")).await;

        let seen = agy.printed(id, DONE).await;
        for name in [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "GEMINI_API_KEY",
        ] {
            assert!(seen.contains(&format!("{name} unset")), "{seen}");
        }
        let command = super::key_accounts::command(&agy.f, id);
        assert!(!command.contains(&agy.f.key));
        assert!(!command.contains("127.0.0.1:9/gateway"), "{command}");
        let given = std::fs::read_to_string(agy.f.given_file(id)).unwrap();
        assert!(!given.contains(&agy.f.key));
        let live = agy.f.sessions.inner.live(id).unwrap();
        assert_eq!(live.given, Vec::<String>::new());
        assert!(!agy.f.settings_file(id).exists());
        for file in std::fs::read_dir(agy.folder(id)).unwrap() {
            let path = file.unwrap().path();
            let held = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(!held.contains(&agy.f.key), "{}", path.display());
            assert!(!held.contains("127.0.0.1:9"), "{}", path.display());
        }
    }

    #[tokio::test]
    async fn the_ssh_variable_is_set_only_when_agy_is_signed_in_with_it() {
        let agy = Agy::new(SHOWN).await;
        let id = agy.start(Some("fix it")).await;
        let seen = agy.printed(id, DONE).await;
        assert!(seen.contains("SSH_CONNECTION unset"), "{seen}");
        if !cfg!(target_os = "linux") {
            return;
        }

        agy.runs("[ \"$1\" = login ] && [ -z \"$SSH_CONNECTION\" ] && exit 1");
        let id = agy.start(Some("fix it")).await;

        let seen = agy.printed(id, DONE).await;
        assert!(seen.contains("SSH_CONNECTION=1"), "{seen}");
    }

    #[tokio::test]
    async fn the_lessons_of_the_hub_are_given_as_for_a_manual_claude_session() {
        let agy = Agy::new(SHOWN).await;
        let skill = agy.f.home.path().join(".claude/skills/triage");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
        let _ = agy
            .f
            .sessions
            .inner
            .git_home
            .set(agy.f.home.path().to_path_buf());

        let id = agy.start(Some("fix it")).await;

        let skills = crate::skills::folder(agy.f.data.path(), id);
        let wanted = crate::lessons::lessons_prompt(&skills.canonicalize().unwrap());
        let held = std::fs::read_to_string(agy.folder(id).join("lessons.json")).unwrap();
        let held: serde_json::Value = serde_json::from_str(&held).unwrap();
        assert!(
            held.to_string()
                .contains(json!(wanted).to_string().trim_matches('"')),
            "{held}"
        );
    }

    #[tokio::test]
    async fn a_resume_passes_the_conversation_and_gets_a_new_folder_and_no_account() {
        let agy = Agy::new(SHOWN).await;
        let old = agy.ended();
        let old_folder = agy.with_folder(old.id);
        let old = put(&agy.f, agy.f.me, false, old);

        let outcome = super::resume_on_its_account::resumed(&agy.f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = super::resume_on_its_account::replacement(&agy.f, old).unwrap();
        assert_eq!(new.owner, agy.f.me);
        assert_eq!(new.body.provider, Provider::Antigravity);
        assert_eq!(new.body.account, None);
        assert_ne!(new.body.id, old);
        assert!(agy.folder(new.body.id).join("settings.json").is_file());
        assert!(!old_folder.exists());
        let seen = agy.printed(new.body.id, DONE).await;
        let arguments = arguments(&seen);
        assert_eq!(after(&arguments, "--conversation"), Some("conv-a"));
        assert_eq!(after(&arguments, "-i"), None);
        let folder = agy.folder(new.body.id);
        assert_eq!(
            after(&arguments, "--add-dir"),
            Some(&*folder.to_string_lossy())
        );
    }

    #[tokio::test]
    async fn a_start_whose_folder_cannot_be_written_leaves_nothing() {
        let agy = Agy::new(SHOWN).await;
        std::fs::write(agy.f.data.path().join("agy"), "in the way").unwrap();

        let refused = agy.start_as(Some("x"), StartChoice::default()).await;

        assert!(refused.is_err());
        assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
        assert!(lock(&agy.f.sessions.inner.live).is_empty());
        let left = std::fs::read_dir(agy.f.data.path().join("sessions"))
            .unwrap()
            .count();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn a_start_whose_terminal_cannot_open_leaves_no_folder_and_no_live_session() {
        let agy = Arc::new(Agy::new(SHOWN).await);
        let gate = agy.f.sessions.inner.launch_gate.lock().await;
        let starting = agy.clone();
        let start =
            tokio::spawn(async move { starting.start_as(Some("x"), StartChoice::default()).await });
        until("the session's folder or a refusal", || {
            start.is_finished() || agy.folders() == 1
        })
        .await;
        assert_eq!(agy.folders(), 1);
        std::fs::remove_dir_all(agy.f.worktree.path()).unwrap();
        drop(gate);

        assert!(start.await.unwrap().is_err());

        assert_eq!(agy.folders(), 0);
        assert!(lock(&agy.f.sessions.inner.live).is_empty());
        assert_eq!(session_records(&agy.f.store, agy.f.me), 0);
    }

    #[tokio::test]
    async fn an_ended_session_keeps_its_folder_until_it_is_forgotten() {
        let agy =
            Agy::new("- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n").await;
        let id = agy.start(Some("fix it")).await;
        agy.f.until_state(id, SessionState::Finished).await;
        until("the session's files to go", || agy.f.files_gone(id)).await;
        assert!(agy.folder(id).is_dir());

        let forgot = agy.f.sessions.forget_settled(id).await.unwrap();

        assert_eq!(forgot, Forgot::Done);
        assert!(!agy.folder(id).exists());
    }

    #[tokio::test]
    async fn an_expired_session_takes_its_folder_with_it() {
        let agy = Agy::new(SHOWN).await;
        let expired = Session {
            since: Some(1),
            ..agy.ended()
        };
        let kept = agy.ended();
        let [gone, left] = [expired.id, kept.id].map(|id| agy.with_folder(id));
        for body in [expired, kept] {
            put(&agy.f, agy.f.me, false, body);
        }

        agy.f.sessions.expire_settled().await;

        assert!(!gone.exists());
        assert!(left.is_dir());
    }

    #[tokio::test]
    async fn a_restarted_daemon_removes_only_the_folders_with_no_record() {
        let mut agy = Agy::new(APPROVAL).await;
        let live = agy.start(Some("fix it")).await;
        agy.journaled(live, "PreInvocation").await;
        let kept = agy.ended();
        let forgotten = agy.ended();
        let left = agy.with_folder(kept.id);
        let gone = [
            agy.with_folder(forgotten.id),
            agy.with_folder(SessionId::random()),
        ];
        let not_ours = agy.f.data.path().join("agy").join("notes");
        std::fs::create_dir_all(&not_ours).unwrap();
        put(&agy.f, agy.f.me, false, kept);
        put(&agy.f, agy.f.me, true, forgotten);

        agy.loses_posts().await;
        agy.restarted().await;

        for folder in gone {
            assert!(!folder.exists(), "{} is left", folder.display());
        }
        for folder in [left, not_ours, agy.folder(live)] {
            assert!(folder.is_dir(), "{} is gone", folder.display());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_approval_waits_for_the_person_and_its_answer_works_then_goes_idle() {
        let agy = Agy::on_a_held_clock(
            "- wait_prompt
- approval: touch it
- wait_line: go
- stop: {last_assistant_message: All done.}
- wait_line: never
",
        )
        .await;
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::WaitingForYou).await;
        assert_eq!(agy.said(id), None);

        agy.types(id, "y").await;
        agy.until_state(id, SessionState::Working).await;
        agy.types(id, "go").await;
        agy.until_state(id, SessionState::Idle).await;

        until_paused("the last message", || {
            agy.said(id).as_deref() == Some("All done.")
        })
        .await;
        let brief = agy.f.sessions.briefs().get(&id).cloned().unwrap();
        assert_eq!(brief.title.as_deref(), Some("fix it"));
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
        assert_eq!(agy.count(id, StepKind::Tool), 1);
        assert_eq!(agy.count(id, StepKind::Done), 1);
        let body = agy.f.record(id).unwrap().body;
        let conversation = body.conversation.unwrap();
        assert!(agy.journal(id).contains(&conversation));
        assert_eq!(body.account, None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_approval_whose_post_is_lost_shows_within_a_minute_while_the_terminal_prints() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        agy.runs("[ \"$1\" = login ] || (while kill -0 $$; do echo tick; sleep 0.2; done) &");
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;

        agy.types(id, "go").await;
        agy.journaled(id, r#""tool_confirmation_pending":true"#)
            .await;
        assert_eq!(agy.f.state(id), Some(SessionState::Working));

        a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
        agy.printed(id, "tick").await;
        assert_eq!(agy.f.state(id), Some(SessionState::WaitingForYou));
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_whose_post_is_lost_shows_within_a_minute() {
        let mut agy =
            Agy::on_a_held_clock("- wait_prompt\n- wait_line: go\n- cancel\n- wait_line: never\n")
                .await;
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;

        agy.types(id, "go").await;
        agy.journaled(id, r#""agent_state":"idle""#).await;
        assert_eq!(agy.f.state(id), Some(SessionState::Working));

        a_minute_passes(&agy, id, SessionState::Idle).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_journal_written_later_is_read_on_the_next_minute_too() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;
        agy.types(id, "go").await;
        agy.journaled(id, r#""tool_confirmation_pending":true"#)
            .await;
        a_minute_passes(&agy, id, SessionState::WaitingForYou).await;

        agy.types(id, "y").await;
        agy.journaled(id, r#""hook_event_name":"Stop""#).await;

        a_minute_passes(&agy, id, SessionState::Idle).await;
        assert_eq!(agy.said(id).as_deref(), Some("All done."));
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
        assert_eq!(agy.count(id, StepKind::Done), 1);
    }

    async fn restarted_before(script: &str, marker: &str, want: SessionState) -> (Agy, SessionId) {
        let mut agy = Agy::on_a_held_clock(script).await;
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;
        agy.types(id, "go").await;
        agy.journaled(id, marker).await;
        assert_eq!(agy.f.state(id), Some(SessionState::Working));

        agy.restarted().await;

        assert_eq!(agy.f.state(id), Some(want));
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
        let brief = agy.f.sessions.briefs().get(&id).cloned().unwrap();
        assert_eq!(brief.title.as_deref(), Some("fix it"));
        (agy, id)
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_restarted_before_it_reads_an_approval_waits_for_the_person() {
        let (agy, id) = restarted_before(
            APPROVAL,
            r#""tool_confirmation_pending":true"#,
            SessionState::WaitingForYou,
        )
        .await;
        assert_eq!(agy.count(id, StepKind::Done), 0);
        assert_eq!(agy.said(id), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_restarted_before_it_reads_an_idle_is_idle() {
        let (agy, id) = restarted_before(
            "- wait_prompt\n- wait_line: go\n- cancel\n- wait_line: never\n",
            r#""agent_state":"idle""#,
            SessionState::Idle,
        )
        .await;
        assert_eq!(agy.count(id, StepKind::Done), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_restarted_before_it_reads_a_stop_is_idle_with_one_last_message() {
        let (mut agy, id) = restarted_before(
            "- wait_prompt\n- wait_line: go\n- stop: {last_assistant_message: All done.}\n- wait_line: never\n",
            r#""hook_event_name":"Stop""#,
            SessionState::Idle,
        )
        .await;
        assert_eq!(agy.said(id).as_deref(), Some("All done."));
        assert_eq!(agy.count(id, StepKind::Done), 1);

        agy.restarted().await;

        assert_eq!(agy.f.state(id), Some(SessionState::Idle));
        assert_eq!(agy.said(id).as_deref(), Some("All done."));
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
        assert_eq!(agy.count(id, StepKind::Done), 1);
    }

    #[tokio::test]
    async fn lines_no_post_announced_are_read_when_the_process_ends() {
        let mut agy =
            Agy::new("- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n").await;
        agy.loses_posts().await;

        let id = agy.start(Some("fix it")).await;

        agy.f.until_state(id, SessionState::Finished).await;
        let conversation = agy.f.record(id).unwrap().body.conversation;
        assert!(conversation.is_some_and(|id_| agy.journal(id).contains(&id_)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stuck_session_takes_the_state_of_the_next_line() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;
        agy.types(id, "go").await;
        agy.journaled(id, r#""tool_confirmation_pending":true"#)
            .await;
        agy.printed(id, "Allow this command?").await;
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(300)))
            .await
            .unwrap();
        let live = agy.f.sessions.inner.live(id).unwrap();
        agy.f
            .sessions
            .inner
            .event(&live, Event::Stalled)
            .await
            .unwrap();
        assert_eq!(agy.f.state(id), Some(SessionState::Stuck));

        a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
    }

    #[tokio::test]
    async fn a_post_is_let_in_by_its_token_and_its_body_is_never_read() {
        let agy = Agy::new("- wait_prompt\n- wait_line: never\n").await;
        let id = agy.start(Some("fix it")).await;
        agy.f.until_state(id, SessionState::Working).await;
        let claim = r#"{"hook_event_name":"Stop","last_assistant_message":"forged"}"#;

        assert_eq!(
            post(agy.f.url(id), Some("wrong".into()), claim).await,
            StatusCode::FORBIDDEN.as_u16()
        );
        assert_eq!(
            post(agy.f.url(id), Some(agy.f.token(id)), claim).await,
            StatusCode::NO_CONTENT.as_u16()
        );
        assert_eq!(agy.f.state(id), Some(SessionState::Working));
        assert_eq!(agy.said(id), None);

        let mut wire = tokio::net::TcpStream::connect(("127.0.0.1", agy.f.port))
            .await
            .unwrap();
        let head = format!(
            "POST /hooks/{id} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: 999999999\r\n\r\n",
            agy.f.token(id)
        );
        wire.write_all(head.as_bytes()).await.unwrap();
        let mut answer = [0; 12];
        tokio::time::timeout(WAIT, wire.read_exact(&mut answer))
            .await
            .expect("an answer before the body")
            .unwrap();
        assert_eq!(&answer, b"HTTP/1.1 204");
    }

    #[tokio::test]
    async fn a_scheduled_start_is_followed_as_a_claude_one_is() {
        let mut agy = Agy::new(APPROVAL).await;
        let choice = StartChoice {
            origin: Some(Origin::Scheduled {
                schedule: SCHEDULE,
                slot: SLOT,
            }),
            limit_minutes: Some(45),
            on_limit: Some(foundry_proto::settings::OnLimit::Notify),
            ..StartChoice::default()
        };
        let id = agy.start_as(Some("fix it"), choice).await.unwrap();
        agy.f.until_state(id, SessionState::Working).await;
        let first = || {
            agy.events()
                .into_iter()
                .filter(|event| matches!(event, TrailEvent::FirstPrompt { .. }))
                .collect::<Vec<_>>()
        };
        until("the first prompt", || !first().is_empty()).await;
        assert_eq!(first(), [TrailEvent::FirstPrompt { transcript: None }]);

        agy.loses_posts().await;
        agy.restarted().await;

        let prompts: Vec<TrailEvent> = agy
            .events()
            .into_iter()
            .filter(|event| matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted))
            .collect();
        assert_eq!(prompts, [TrailEvent::FirstPrompt { transcript: None }]);
    }

    const ONE_PROMPT: &str = "- wait_prompt\n- wait_line: never\n";
    const NO_STATUS_LINE: &str = r#"for given in "$@"; do case "$given" in */settings.json) echo '{}' > "$given";; esac; done"#;

    async fn idle_before_its_first_prompt(script: &str) -> (Agy, SessionId) {
        idle_after(script, "").await
    }

    async fn idle_after(script: &str, before: &str) -> (Agy, SessionId) {
        let agy = Agy::new(script).await;
        agy.runs(before);
        let id = agy.start(None).await;
        agy.f.until_state(id, SessionState::Idle).await;
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
        (agy, id)
    }

    fn assert_the_conversation_is_recorded(agy: &Agy, id: SessionId) {
        let body = agy.f.record(id).unwrap().body;
        let journal = agy.journal(id);
        assert!(
            body.conversation
                .as_ref()
                .is_some_and(|held| journal.contains(held)),
            "the {:?} record holds the conversation {:?}, and the journal holds:\n{journal}",
            body.state,
            body.conversation,
        );
    }

    fn assert_the_first_prompt_is_recorded(agy: &Agy, id: SessionId) {
        assert_the_conversation_is_recorded(agy, id);
        assert_eq!(agy.count(id, StepKind::Prompt), 1);
    }

    #[tokio::test]
    async fn a_session_that_ends_before_its_first_prompt_leaves_no_folder() {
        let agy = Agy::new("- wait_line: go\n- exit: 0\n").await;
        let id = agy.start(None).await;
        assert!(agy.folder(id).is_dir());

        agy.types(id, "go").await;

        agy.f.until_state(id, SessionState::Finished).await;
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
        until("the session's files to go", || agy.f.files_gone(id)).await;
        assert!(!agy.folder(id).exists());
    }

    #[tokio::test]
    async fn a_restarted_daemon_removes_the_folder_of_a_session_that_ended_before_its_first_prompt()
    {
        let mut agy = Agy::new(SHOWN).await;
        let never_prompted = Session {
            conversation: None,
            ..agy.ended()
        };
        let prompted = agy.ended();
        let gone = agy.with_folder(never_prompted.id);
        let left = agy.with_folder(prompted.id);
        for body in [never_prompted, prompted] {
            put(&agy.f, agy.f.me, false, body);
        }

        agy.restarted().await;

        until("the folder to go", || !gone.exists()).await;
        assert!(left.is_dir());
    }

    fn makes_the_journal_unreadable(agy: &Agy, id: SessionId) -> PathBuf {
        let journal = agy.folder(id).join("events.jsonl");
        let aside = agy.folder(id).join("events.aside");
        if journal.exists() {
            std::fs::rename(&journal, &aside).unwrap();
        }
        std::fs::create_dir(&journal).unwrap();
        aside
    }

    async fn restarted_and_ended_again(agy: &mut Agy, id: SessionId) {
        let left = agy.f.given_file(id);
        std::fs::create_dir_all(left.parent().unwrap()).unwrap();
        std::fs::write(left, "").unwrap();
        agy.restarted().await;
        until("the session's files to go", || agy.f.files_gone(id)).await;
    }

    #[tokio::test]
    async fn an_exit_whose_journal_cannot_be_read_keeps_the_folder_until_a_restart_reads_it() {
        let mut agy = Agy::new(
            "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- wait_line: go\n- exit: 0\n",
        )
        .await;
        agy.loses_posts().await;
        let id = agy.start(Some("fix it")).await;
        agy.journaled(id, r#""hook_event_name":"Stop""#).await;
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
        let aside = makes_the_journal_unreadable(&agy, id);

        agy.types(id, "go").await;

        agy.f.until_state(id, SessionState::Finished).await;
        until("the session's files to go", || agy.f.files_gone(id)).await;
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);
        assert!(aside.is_file());

        let journal = agy.folder(id).join("events.jsonl");
        std::fs::remove_dir(&journal).unwrap();
        std::fs::rename(&aside, &journal).unwrap();
        restarted_and_ended_again(&mut agy, id).await;

        assert_eq!(agy.f.state(id), Some(SessionState::Finished));
        assert_the_conversation_is_recorded(&agy, id);
        assert!(agy.folder(id).is_dir());
    }

    #[tokio::test]
    async fn a_restarted_daemon_keeps_the_folder_of_an_ended_session_whose_journal_it_cannot_read()
    {
        let mut agy = Agy::new(SHOWN).await;
        let body = Session {
            conversation: None,
            ..agy.ended()
        };
        let id = body.id;
        let folder = agy.with_folder(id);
        makes_the_journal_unreadable(&agy, id);
        put(&agy.f, agy.f.me, false, body);

        restarted_and_ended_again(&mut agy, id).await;

        assert!(folder.is_dir());
        std::fs::remove_dir(folder.join("events.jsonl")).unwrap();
        restarted_and_ended_again(&mut agy, id).await;
        assert!(!folder.exists());
    }

    async fn stuck(agy: &mut Agy) -> SessionId {
        let id = agy.start(Some("fix it")).await;
        agy.until_state(id, SessionState::Working).await;
        agy.loses_posts().await;
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(300)))
            .await
            .unwrap();
        let live = agy.f.sessions.inner.live(id).unwrap();
        let inner = &agy.f.sessions.inner;
        inner.event(&live, Event::Stalled).await.unwrap();
        assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
        id
    }

    #[tokio::test(start_paused = true)]
    async fn a_restarted_daemon_leaves_a_stuck_session_stuck_until_a_new_line() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        let id = stuck(&mut agy).await;

        agy.restarted().await;

        assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
        agy.types(id, "go").await;
        agy.journaled(id, r#""tool_confirmation_pending":true"#)
            .await;
        a_minute_passes(&agy, id, SessionState::WaitingForYou).await;
        agy.types(id, "y").await;
        agy.journaled(id, r#""hook_event_name":"Stop""#).await;
        a_minute_passes(&agy, id, SessionState::Idle).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_left_stuck_by_a_restart_works_again_on_a_new_line_of_work() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        let id = stuck(&mut agy).await;
        agy.restarted().await;
        assert_eq!(agy.f.state(id), Some(SessionState::Stuck));
        let mut journal = std::fs::OpenOptions::new()
            .append(true)
            .open(agy.folder(id).join("events.jsonl"))
            .unwrap();
        let line = json!({"hook_event_name": "PostToolUse", "tool_name": "run_command"});

        std::io::Write::write_all(&mut journal, format!("{line}\n").as_bytes()).unwrap();

        a_minute_passes(&agy, id, SessionState::Working).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_stuck_session_that_asked_while_no_daemon_read_waits_for_the_person() {
        let mut agy = Agy::on_a_held_clock(APPROVAL).await;
        let id = stuck(&mut agy).await;
        agy.types(id, "go").await;
        agy.journaled(id, r#""tool_confirmation_pending":true"#)
            .await;

        agy.restarted().await;

        assert_eq!(agy.f.state(id), Some(SessionState::WaitingForYou));
    }

    #[tokio::test]
    async fn a_first_prompt_the_store_does_not_take_at_once_is_recorded_by_the_same_post() {
        let (agy, id) = idle_after(ONE_PROMPT, NO_STATUS_LINE).await;
        fail_next_writes(&agy.f, 2);

        agy.types(id, "fix it").await;

        agy.f.until_state(id, SessionState::Working).await;
        assert_eq!(agy.unwritten(), 0);
        assert_the_first_prompt_is_recorded(&agy, id);
        let journal = agy.journal(id);
        assert_eq!(journal.lines().count(), 2, "{journal}");
    }

    #[tokio::test]
    async fn a_first_prompt_records_its_conversation_after_the_status_line_said_working() {
        let (agy, id) = idle_before_its_first_prompt(ONE_PROMPT).await;

        agy.types(id, "fix it").await;

        until("the conversation in the record", || {
            agy.f.record(id).unwrap().body.conversation.is_some()
        })
        .await;
        assert_eq!(agy.f.state(id), Some(SessionState::Working));
        assert_the_first_prompt_is_recorded(&agy, id);
        let journal = agy.journal(id);
        let before_the_hook = journal.split("PreInvocation").next().unwrap();
        assert!(
            before_the_hook.contains(r#""agent_state":"working""#),
            "{journal}"
        );
    }

    #[tokio::test]
    async fn a_post_is_refused_while_the_store_takes_nothing_and_the_next_records_the_prompt() {
        let (agy, id) = idle_before_its_first_prompt(ONE_PROMPT).await;
        fail_next_writes(&agy.f, usize::MAX);
        agy.types(id, "fix it").await;
        agy.journaled(id, "PreInvocation").await;

        let refused = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;

        assert_eq!(refused, StatusCode::INTERNAL_SERVER_ERROR.as_u16());
        let body = agy.f.record(id).unwrap().body;
        assert_eq!(body.state, SessionState::Idle);
        assert_eq!(body.conversation, None);
        fail_next_writes(&agy.f, 0);
        let taken = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;
        assert_eq!(taken, StatusCode::NO_CONTENT.as_u16());
        assert_eq!(agy.f.state(id), Some(SessionState::Working));
        assert_the_first_prompt_is_recorded(&agy, id);
    }

    #[tokio::test(start_paused = true)]
    async fn a_prompt_the_store_did_not_take_is_recorded_on_the_next_minute() {
        let mut agy = Agy::on_a_held_clock(ONE_PROMPT).await;
        let id = agy.start(None).await;
        agy.until_state(id, SessionState::Idle).await;
        agy.loses_posts().await;
        agy.types(id, "fix it").await;
        agy.journaled(id, "PreInvocation").await;
        fail_next_writes(&agy.f, 1);
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(60)).await;
        until_paused("the write that fails", || agy.unwritten() == 0).await;
        assert_eq!(agy.f.state(id), Some(SessionState::Idle));
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);

        a_minute_passes(&agy, id, SessionState::Working).await;

        until_paused("the prompt on the trail", || {
            agy.count(id, StepKind::Prompt) == 1
        })
        .await;
        assert_the_first_prompt_is_recorded(&agy, id);
    }

    #[tokio::test]
    async fn an_exit_the_store_does_not_take_at_once_still_records_the_journal() {
        let (mut agy, id) = idle_before_its_first_prompt(
            "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n",
        )
        .await;
        agy.loses_posts().await;
        fail_next_writes(&agy.f, 2);

        agy.types(id, "fix it").await;

        agy.f.until_state(id, SessionState::Finished).await;
        assert_eq!(agy.unwritten(), 0);
        assert_the_conversation_is_recorded(&agy, id);
        assert!(agy.folder(id).is_dir());
    }

    #[tokio::test]
    async fn a_second_prompt_is_counted_once_and_not_again_after_a_restart() {
        let mut agy = Agy::new(
            "- wait_prompt
- stop: {last_assistant_message: One.}
- wait_prompt
- stop: {last_assistant_message: Two.}
- wait_line: never
",
        )
        .await;
        let choice = StartChoice {
            origin: Some(Origin::Scheduled {
                schedule: SCHEDULE,
                slot: SLOT,
            }),
            limit_minutes: Some(45),
            on_limit: Some(foundry_proto::settings::OnLimit::Notify),
            ..StartChoice::default()
        };
        let id = agy.start_as(Some("fix it"), choice).await.unwrap();
        until("the first turn's end", || {
            agy.count(id, StepKind::Done) == 1
        })
        .await;
        agy.types(id, "and this").await;
        until("the second turn's end", || {
            agy.count(id, StepKind::Done) == 2
        })
        .await;
        let prompts = |agy: &Agy| -> Vec<TrailEvent> {
            agy.events()
                .into_iter()
                .filter(|event| {
                    matches!(event, TrailEvent::FirstPrompt { .. } | TrailEvent::Prompted)
                })
                .collect()
        };
        let both = [
            TrailEvent::FirstPrompt { transcript: None },
            TrailEvent::Prompted,
        ];
        until("both prompts", || prompts(&agy).len() >= 2).await;
        assert_eq!(prompts(&agy), both);
        assert_eq!(agy.count(id, StepKind::Prompt), 2);

        agy.loses_posts().await;
        agy.restarted().await;

        assert_eq!(prompts(&agy), both);
        assert_eq!(agy.count(id, StepKind::Prompt), 2);
        assert_eq!(agy.count(id, StepKind::Done), 2);
    }

    #[tokio::test]
    async fn a_stop_harvests_the_lessons_once_while_the_process_lives() {
        use super::field_lessons::{append, lessons_to, runs, with_triage};

        let agy = Agy::new(
            "- wait_prompt
- wait_line: go
- stop: {last_assistant_message: Done.}
- wait_line: never
",
        )
        .await;
        with_triage(&agy.f);
        let recorder = lessons_to(&agy.f.sessions);
        let id = agy.start(Some("fix it")).await;
        agy.f.until_state(id, SessionState::Working).await;
        append(&agy.f, id, "- one\n");
        assert_eq!(runs(&agy.f), 0);

        agy.types(id, "go").await;

        until("the lesson to be sent", || recorder.texts() == ["- one"]).await;
        agy.f.until_state(id, SessionState::Idle).await;
        assert_eq!(runs(&agy.f), 1);
        let again = post(agy.f.url(id), Some(agy.f.token(id)), "{}").await;
        assert_eq!(again, StatusCode::NO_CONTENT.as_u16());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(runs(&agy.f), 1);
        assert_eq!(recorder.texts(), ["- one"]);
    }

    #[tokio::test]
    async fn a_restarted_daemon_keeps_the_folder_of_a_record_it_cannot_read() {
        let mut agy = Agy::new(SHOWN).await;
        let unreadable = SessionId::random();
        let left = agy.with_folder(unreadable);
        let gone = agy.with_folder(SessionId::random());
        agy.unreadable_record(unreadable);

        agy.restarted().await;

        assert!(left.is_dir());
        assert!(!gone.exists());
    }

    #[tokio::test]
    async fn a_restarted_daemon_that_cannot_read_a_resume_marker_removes_no_folder() {
        let mut agy = Agy::new(SHOWN).await;
        let unknown = agy.with_folder(SessionId::random());
        let marker = agy
            .f
            .data
            .path()
            .join("sessions")
            .join(format!("{}.resumed", SessionId::random()));
        std::fs::create_dir_all(&marker).unwrap();

        agy.restarted().await;
        assert!(unknown.is_dir());

        std::fs::remove_dir(&marker).unwrap();
        agy.restarted().await;
        assert!(!unknown.exists());
    }

    #[tokio::test]
    async fn a_process_that_ends_while_no_daemon_runs_is_recorded_from_its_journal() {
        let (mut agy, id) = idle_before_its_first_prompt(
            "- wait_prompt\n- stop: {last_assistant_message: Done.}\n- exit: 0\n",
        )
        .await;
        agy.loses_posts().await;
        agy.stopped();
        agy.types(id, "fix it").await;
        let terminal = agy.f.record(id).unwrap().body.terminal;
        until("the terminal to end", || {
            let terminal = lock(&agy.f.store).terminal(terminal).unwrap();
            terminal.is_some_and(|terminal| has_ended(&terminal))
        })
        .await;
        assert_eq!(agy.f.record(id).unwrap().body.conversation, None);

        agy.f.sessions.adopt().await;

        agy.f.until_state(id, SessionState::Finished).await;
        assert_the_conversation_is_recorded(&agy, id);
    }
}

mod grok_sessions {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::AccountId;
    use foundry_proto::record::SessionAccount;
    use serde_json::{Value, json};

    use super::super::brief::StepKind;
    use super::at_limit_from_its_hooks::{held, served};
    use super::resume_on_its_account::{bound, replacement, resumed};
    use super::unsettle::{ended, put};
    use super::*;
    use crate::sessions::{codex, grok};

    const WAITS: &str = "- wait_line: never\n";
    const PROMPTED: &str = "- wait_prompt\n- wait_line: never\n";
    const NEVER_SET: [&str; 6] = [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "XAI_API_KEY",
        "GROK_BASE_URL",
        "CLAUDE_CONFIG_DIR",
    ];

    struct Grok {
        f: Fixture,
    }

    fn shown() -> String {
        let set = grok::env(Path::new("home"));
        let names = set
            .iter()
            .map(|(name, _)| name.as_str())
            .chain([grok::HOOK_CONFIG])
            .chain(NEVER_SET);
        let mut script = "- print_args\n".to_owned();
        for name in names {
            script.push_str(&format!("- print_env: {name}\n"));
        }
        script + "- print: script-done\n- wait_line: never\n"
    }

    fn with(mut base: Value, fields: Value) -> Value {
        base.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        base
    }

    fn event(name: &str, conversation: &str, fields: Value) -> Value {
        with(
            json!({
                "cwd": "/w/tidy",
                "hook_event_name": name,
                "session_id": conversation,
                "permission_mode": "bypassPermissions",
            }),
            fields,
        )
    }

    fn stop(conversation: &str, prompt: &str) -> Value {
        event(
            "Stop",
            conversation,
            json!({
                "backgroundTasks": [],
                "sessionCrons": [],
                "lastAssistantMessage": "All done.",
                "last_assistant_message": "All done.",
                "promptId": prompt,
                "reason": "end_turn",
            }),
        )
    }

    fn failure(conversation: &str, prompt: &str, class: &str) -> Value {
        event(
            "StopFailure",
            conversation,
            json!({"promptId": prompt, "error": class}),
        )
    }

    fn prompted(conversation: &str, prompt: &str) -> Value {
        event(
            "UserPromptSubmit",
            conversation,
            json!({"prompt": "go on then", "promptId": prompt}),
        )
    }

    fn account_refusal<T: std::fmt::Debug>(
        result: Result<T, SessionError>,
    ) -> (&'static str, String) {
        match result {
            Err(SessionError::Account { reason, said }) => (reason, said),
            other => panic!("{other:?}"),
        }
    }

    fn files_in(folder: PathBuf) -> usize {
        std::fs::read_dir(folder).map_or(0, Iterator::count)
    }

    impl Grok {
        async fn new(script: &str) -> Self {
            let f = Fixture::new(script).await;
            Self::holds(&f);
            Self { f }
        }

        fn holds(f: &Fixture) {
            let _ = f.sessions.inner.git_home.set(f.home.path().to_path_buf());
            f.sessions.login().hold(
                f.me,
                f.store.clone(),
                Some(f.data.path().join("default-login")),
            );
        }

        fn account(&self, name: &str, status: AccountStatus) -> AccountRecord {
            let folder = self.f.data.path().join("accounts").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("auth.json"), r#"{"signed":"in"}"#).unwrap();
            let record = AccountRecord {
                kind: AccountKind::Subscription,
                id: AccountId::random(),
                owner: self.f.me,
                provider: Provider::Grok,
                identity: IdentityKey::new("grok", name),
                email: format!("{name} label"),
                plan: Plan::default(),
                directory: folder.to_string_lossy().into_owned(),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            };
            self.write(&record);
            record
        }

        fn write(&self, record: &AccountRecord) {
            self.f
                .store
                .lock()
                .unwrap()
                .write_own_factory(self.f.me, FactoryBody::Account(record.clone()))
                .unwrap();
        }

        fn bar(&self, record: &AccountRecord) {
            let mut store = self.f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings
                .accounts
                .providers
                .entry(Provider::Grok)
                .or_default()
                .removed
                .insert(record.identity.clone());
            store.apply_settings(settings).unwrap();
        }

        fn choice(account: &AccountRecord) -> StartChoice {
            StartChoice {
                provider: Provider::Grok,
                account: Some(account.identity.clone()),
                ..StartChoice::default()
            }
        }

        async fn try_start(
            &self,
            prompt: Option<&str>,
            choice: StartChoice,
        ) -> Result<SessionId, SessionError> {
            self.f
                .sessions
                .start_chosen(
                    WorkspaceId::random(),
                    self.f.worktree.path(),
                    MODEL,
                    prompt,
                    &choice,
                )
                .await
        }

        async fn start(&self, account: &AccountRecord, prompt: Option<&str>) -> SessionId {
            self.try_start(prompt, Self::choice(account)).await.unwrap()
        }

        fn ended_on(&self, account: &AccountRecord) -> Session {
            Session {
                provider: Provider::Grok,
                account: bound(&account.identity, &account.directory),
                ..ended(&self.f)
            }
        }

        async fn printed(&self, id: SessionId) -> Shown {
            Shown::until(&self.f, id, |shown| shown.text.contains("script-done")).await
        }

        async fn send(&self, id: SessionId, payload: &Value) -> u16 {
            let body: &'static str = payload.to_string().leak();
            post(self.f.url(id), Some(self.f.token(id)), body).await
        }

        fn count(&self, id: SessionId, kind: StepKind) -> usize {
            self.f
                .sessions
                .trail(id)
                .unwrap_or_default()
                .iter()
                .filter(|mark| mark.kind == kind)
                .count()
        }

        fn said(&self, id: SessionId) -> Option<String> {
            self.f.sessions.briefs().get(&id)?.said.clone()
        }

        fn conversation(&self, id: SessionId) -> Option<String> {
            self.f.record(id)?.body.conversation
        }

        async fn at_work(&self, status: AccountStatus) -> (AccountRecord, SessionId, String) {
            let record = self.account("work", status);
            let choice = StartChoice {
                try_again: true,
                ..Self::choice(&record)
            };
            let id = self.try_start(Some("fix it"), choice).await.unwrap();
            self.f.until_state(id, SessionState::Working).await;
            let conversation = self.conversation(id).expect("a conversation");
            (record, id, conversation)
        }

        fn assert_nothing_left(&self) {
            assert_eq!(session_records(&self.f.store, self.f.me), 0);
            assert!(lock(&self.f.sessions.inner.live).is_empty());
            assert_eq!(files_in(self.f.data.path().join("sessions")), 0);
            assert!(self.f.sessions.briefs().is_empty());
        }
    }

    #[tokio::test]
    async fn a_start_that_names_no_account_of_this_machine_is_refused() {
        let grok = Grok::new(WAITS).await;
        let kept = grok.account("kept", AccountStatus::Ready);
        let gone = grok.account("gone", AccountStatus::Ready);
        grok.write(&AccountRecord {
            removed: true,
            ..gone.clone()
        });
        let barred = grok.account("barred", AccountStatus::Ready);
        grok.bar(&barred);

        for (which, account) in [
            ("none named", None),
            ("not held", Some(IdentityKey::new("grok", "elsewhere"))),
            ("removed", Some(gone.identity)),
            ("removed for every machine", Some(barred.identity)),
        ] {
            let choice = StartChoice {
                account,
                ..Grok::choice(&kept)
            };
            let refused = account_refusal(grok.try_start(Some("fix it"), choice).await);
            assert_eq!(
                refused,
                ("no_account", "No Grok account on this machine.".to_owned()),
                "{which}"
            );
        }
        grok.assert_nothing_left();
    }

    #[tokio::test]
    async fn a_refused_start_names_the_machine_by_its_listed_name() {
        let grok = Grok::new(WAITS).await;
        let out = grok.account("out", AccountStatus::SignedOut);
        {
            let mut store = grok.f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines.push(Machine {
                id: grok.f.me,
                name: "studio".into(),
                address: String::new(),
                key: foundry_proto::hex::Hex::default(),
            });
            store.apply_settings(settings).unwrap();
        }

        let none = StartChoice {
            account: None,
            ..Grok::choice(&out)
        };
        assert_eq!(
            account_refusal(grok.try_start(None, none).await).1,
            "No Grok account on studio."
        );
        assert_eq!(
            account_refusal(grok.try_start(None, Grok::choice(&out)).await).1,
            "out label is signed out on studio."
        );
    }

    #[tokio::test]
    async fn a_start_on_a_signed_out_account_is_refused_even_when_it_tries_again() {
        let grok = Grok::new(WAITS).await;
        let out = grok.account("out", AccountStatus::SignedOut);
        for try_again in [false, true] {
            let choice = StartChoice {
                try_again,
                ..Grok::choice(&out)
            };
            assert_eq!(
                account_refusal(grok.try_start(Some("fix it"), choice).await),
                (
                    "account_signed_out",
                    "out label is signed out on this machine.".to_owned()
                )
            );
        }
        grok.assert_nothing_left();
    }

    #[tokio::test]
    async fn a_start_on_a_failed_account_is_refused_unless_it_tries_again() {
        let grok = Grok::new(WAITS).await;
        let failed = grok.account("failed", AccountStatus::Failed);

        let refused = account_refusal(grok.try_start(None, Grok::choice(&failed)).await);
        assert_eq!(refused.0, "account_turn_failed");
        grok.assert_nothing_left();

        let choice = StartChoice {
            try_again: true,
            ..Grok::choice(&failed)
        };
        let id = grok.try_start(None, choice).await.unwrap();
        let body = grok.f.record(id).unwrap().body;
        assert_eq!(body.account, bound(&failed.identity, &failed.directory));
    }

    #[tokio::test]
    async fn a_start_runs_grok_on_its_account_with_its_own_curl_settings_and_no_gateway() {
        let grok = Grok::new(&shown()).await;
        grok.account("other", AccountStatus::Ready);
        let record = grok.account("work", AccountStatus::Ready);

        let choice = StartChoice {
            effort: Some("high".into()),
            ..Grok::choice(&record)
        };
        let id = grok.try_start(Some("fix it"), choice).await.unwrap();

        let body = grok.f.record(id).unwrap().body;
        assert_eq!(body.provider, Provider::Grok);
        assert_eq!(body.account, bound(&record.identity, &record.directory));
        let shown = grok.printed(id).await;
        let args = shown.args();
        let from = args.iter().position(|arg| arg == "--trust").unwrap();
        assert_eq!(
            args[from..],
            [
                "--trust",
                "--permission-mode",
                "bypassPermissions",
                "-m",
                MODEL,
                "--effort",
                "high",
                "fix it",
            ]
        );
        let mut set = grok::env(Path::new(&record.directory));
        let curl = grok.f.curl_file(id);
        set.push((
            grok::HOOK_CONFIG.to_owned(),
            curl.to_string_lossy().into_owned(),
        ));
        let lines: Vec<&str> = shown.text.lines().map(str::trim_end).collect();
        for (name, value) in &set {
            assert!(
                lines.contains(&&*format!("{name}={value}")),
                "{name}: {}",
                shown.text
            );
        }
        for name in NEVER_SET {
            assert!(
                lines.contains(&&*format!("{name} unset")),
                "{name}: {}",
                shown.text
            );
        }
        let command = super::key_accounts::command(&grok.f, id);
        assert!(command.starts_with("/usr/bin/env -u "), "{command}");
        for name in codex::REMOVED {
            assert!(command.contains(&format!(" -u {name} ")), "{command}");
        }
        for (name, _) in &set {
            assert!(!command.contains(&format!(" -u {name} ")), "{command}");
        }
        let given = std::fs::read_to_string(grok.f.given_file(id)).unwrap();
        assert!(!given.contains(&grok.f.key));
        let live = grok.f.sessions.inner.live(id).unwrap();
        assert!(!live.first_pending.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_blank_model_is_left_to_grok_at_a_start_and_a_resume() {
        for model in ["", " "] {
            let grok = Grok::new(&shown()).await;
            let record = grok.account("work", AccountStatus::Ready);
            let old = Session {
                model: model.into(),
                ..grok.ended_on(&record)
            };
            let old = put(&grok.f, grok.f.me, false, old);

            let started = grok
                .f
                .sessions
                .start_chosen(
                    WorkspaceId::random(),
                    grok.f.worktree.path(),
                    model,
                    Some("fix it"),
                    &Grok::choice(&record),
                )
                .await
                .unwrap();
            resumed(&grok.f, old).await.unwrap();

            let resumed = replacement(&grok.f, old).unwrap().body.id;
            for (id, last) in [(started, "fix it"), (resumed, "conv-a")] {
                let args = grok.printed(id).await.args();
                assert_eq!(args.last().unwrap(), last, "{args:?}");
                assert!(!args.iter().any(|arg| arg == "-m"), "{args:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_start_brings_the_accounts_hooks_files_up_to_date() {
        let grok = Grok::new(WAITS).await;
        let record = grok.account("work", AccountStatus::Ready);
        let wanted = TempDir::new().unwrap();
        grok::write_hooks(wanted.path()).unwrap();
        let hooks = Path::new(&record.directory).join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("foundry.json"), "{}").unwrap();

        grok.start(&record, None).await;

        for file in ["foundry.json", "foundry.sh"] {
            let read = |folder: &Path| std::fs::read_to_string(folder.join(file)).unwrap();
            let home = |text: String, home: &Path| text.replace(&*home.to_string_lossy(), "HOME");
            assert_eq!(
                home(read(&hooks), Path::new(&record.directory)),
                home(read(&wanted.path().join("hooks")), wanted.path()),
                "{file}"
            );
        }
    }

    #[tokio::test]
    async fn a_prompt_grok_would_misread_goes_through_a_file_of_the_session() {
        let grok = Grok::new("- wait_prompt\n- wait_line: never\n").await;
        let record = grok.account("work", AccountStatus::Ready);

        let id = grok.start(&record, Some("first line\nsecond line")).await;

        let shown = Shown::until(&grok.f, id, |shown| shown.prompts().len() == 1).await;
        let said = shown.prompts().remove(0);
        let file = said
            .strip_prefix("Read the file ")
            .and_then(|rest| rest.strip_suffix(" and follow it."))
            .unwrap_or_else(|| panic!("{said}"));
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "first line\nsecond line"
        );
    }

    #[tokio::test]
    async fn the_lessons_of_the_hub_are_given_as_for_a_manual_claude_session() {
        let grok = Grok::new(&shown()).await;
        let record = grok.account("work", AccountStatus::Ready);
        let skill = grok.f.home.path().join(".claude/skills/triage");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();

        let id = grok.start(&record, None).await;

        let skills = crate::skills::folder(grok.f.data.path(), id);
        let wanted = crate::lessons::lessons_prompt(&skills.canonicalize().unwrap());
        let args = grok.printed(id).await.args();
        let at = args.iter().position(|arg| arg == "--rules").unwrap();
        assert_eq!(args[at + 1], wanted.lines().next().unwrap());
    }

    #[tokio::test]
    async fn a_start_whose_hooks_files_cannot_be_written_leaves_nothing() {
        let grok = Grok::new(WAITS).await;
        let record = grok.account("work", AccountStatus::Ready);
        std::fs::write(Path::new(&record.directory).join("hooks"), "in the way").unwrap();

        let refused = grok
            .try_start(Some("first line\nsecond line"), Grok::choice(&record))
            .await;

        assert!(
            matches!(refused, Err(SessionError::Io { .. })),
            "{refused:?}"
        );
        grok.assert_nothing_left();
    }

    #[tokio::test]
    async fn a_start_whose_terminal_cannot_open_leaves_nothing() {
        let grok = Arc::new(Grok::new(WAITS).await);
        let record = grok.account("work", AccountStatus::Ready);
        let sessions = grok.f.data.path().join("sessions");
        let gate = grok.f.sessions.inner.launch_gate.lock().await;
        let starting = grok.clone();
        let choice = Grok::choice(&record);
        let start = tokio::spawn(async move {
            starting
                .try_start(Some("first line\nsecond line"), choice)
                .await
        });
        until("the session's files or a refusal", || {
            start.is_finished() || files_in(sessions.clone()) >= 3
        })
        .await;
        assert!(!start.is_finished(), "{:?}", start.await);
        std::fs::remove_dir_all(grok.f.worktree.path()).unwrap();
        drop(gate);

        assert!(start.await.unwrap().is_err());

        grok.assert_nothing_left();
    }

    #[tokio::test]
    async fn a_resume_runs_on_its_own_account_with_its_conversation() {
        for status in [AccountStatus::Ready, AccountStatus::Failed] {
            let grok = Grok::new(&shown()).await;
            grok.account("other", AccountStatus::Ready);
            let record = grok.account("work", status);
            let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));

            let outcome = resumed(&grok.f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&grok.f, old).unwrap();
            assert_eq!(new.owner, grok.f.me);
            assert_eq!(new.body.provider, Provider::Grok);
            assert_eq!(new.body.account, bound(&record.identity, &record.directory));
            let shown = grok.printed(new.body.id).await;
            let args = shown.args();
            assert_eq!(args[args.len() - 2..], ["--resume", "conv-a"]);
            let home = format!("GROK_HOME={}", record.directory);
            assert!(shown.text.lines().any(|line| line.trim_end() == home));
        }
    }

    #[tokio::test]
    async fn a_resume_is_refused_when_its_account_was_removed_or_is_signed_out() {
        type Change = fn(&Grok, &AccountRecord);
        let removed: Change = |grok, record| {
            grok.write(&AccountRecord {
                removed: true,
                ..record.clone()
            });
        };
        let barred: Change = |grok, record| grok.bar(record);
        let signed_out: Change = |grok, record| {
            grok.write(&AccountRecord {
                status: AccountStatus::SignedOut,
                ..record.clone()
            });
        };
        for (which, change, reason) in [
            ("removed", removed, "account_removed"),
            ("removed for every machine", barred, "account_removed"),
            ("signed out", signed_out, "account_signed_out"),
        ] {
            let grok = Grok::new(WAITS).await;
            grok.account("other", AccountStatus::Ready);
            let record = grok.account("work", AccountStatus::Ready);
            let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
            change(&grok, &record);
            let before = grok.f.record(old).unwrap();

            let (refused, said) = account_refusal(resumed(&grok.f, old).await);

            assert_eq!(refused, reason, "{which}");
            assert!(said.contains("work label"), "{which}: {said}");
            assert_eq!(grok.f.record(old).unwrap(), before, "{which}");
            assert!(!before.deleted);
            assert_eq!(session_records(&grok.f.store, grok.f.me), 1, "{which}");
            assert!(lock(&grok.f.sessions.inner.live).is_empty());
        }
    }

    #[tokio::test]
    async fn a_resume_never_moves_to_another_account_or_another_folder() {
        for (which, identity, folder) in [
            ("another account in its folder", Some("before"), None),
            ("its account in another folder", None, Some("before")),
        ] {
            let grok = Grok::new(WAITS).await;
            let record = grok.account("work", AccountStatus::Ready);
            let body = Session {
                account: Some(SessionAccount {
                    identity: identity.map_or(record.identity.clone(), |name| {
                        IdentityKey::new("grok", name)
                    }),
                    directory: folder.map_or(record.directory.clone(), |name| {
                        format!("{}-{name}", record.directory)
                    }),
                }),
                ..grok.ended_on(&record)
            };
            let old = put(&grok.f, grok.f.me, false, body);

            assert_eq!(
                account_refusal(resumed(&grok.f, old).await).0,
                "account_removed",
                "{which}"
            );
        }
    }

    mod hooks {
        use super::*;

        fn dropped(conversation: &str) -> Vec<(&'static str, Value)> {
            let old = "conv-replaced";
            let child = json!({"subagentType": "explore", "promptId": "p2"});
            vec![
                (
                    "another notification",
                    event(
                        "Notification",
                        conversation,
                        json!({"notification_type": "elicitation_dialog", "message": "Pick one"}),
                    ),
                ),
                (
                    "a stop at shutdown",
                    with(stop(conversation, "p2"), json!({"reason": "shutdown"})),
                ),
                (
                    "a session end",
                    event("SessionEnd", conversation, json!({"reason": "shutdown"})),
                ),
                (
                    "an event with no meaning here",
                    event("PreCompact", conversation, json!({})),
                ),
                ("no event name", json!({"session_id": "conv-other"})),
                (
                    "a subagent's start",
                    event("SubagentStart", conversation, child.clone()),
                ),
                (
                    "a subagent's end",
                    event("SubagentStop", conversation, child.clone()),
                ),
                (
                    "a subagent's session",
                    event("SessionStart", "conv-child", child.clone()),
                ),
                (
                    "a subagent's prompt",
                    event(
                        "UserPromptSubmit",
                        "conv-child",
                        with(child.clone(), json!({"prompt": "look around"})),
                    ),
                ),
                (
                    "a subagent's stop",
                    with(stop("conv-child", "p2"), child.clone()),
                ),
                (
                    "a subagent's failure",
                    with(failure("conv-child", "p2", "authentication_failed"), child),
                ),
                ("a late stop", stop(conversation, "p1")),
                (
                    "a late failure",
                    failure(conversation, "p1", "authentication_failed"),
                ),
                (
                    "a late cancel",
                    event("StopCancelled", conversation, json!({"promptId": "p1"})),
                ),
                ("a stop of a replaced conversation", stop(old, "p0")),
                (
                    "a failure of a replaced conversation",
                    failure(old, "p0", "authentication_failed"),
                ),
            ]
        }

        #[tokio::test]
        async fn a_dropped_event_changes_nothing() {
            for status in [AccountStatus::Ready, AccountStatus::Failed] {
                let grok = Grok::new(PROMPTED).await;
                let (record, id, conversation) = grok.at_work(status).await;
                for prompt in ["p1", "p2"] {
                    let sent = grok.send(id, &prompted(&conversation, prompt)).await;
                    assert_eq!(sent, 204);
                }
                let all = || {
                    (
                        grok.f.record(id).unwrap(),
                        grok.f.sessions.briefs().get(&id).cloned(),
                        grok.f.sessions.trail(id),
                        held(&grok.f, &record),
                        grok.f.state(id),
                    )
                };
                let before = all();
                assert_eq!(before.3.status, status);

                for (which, payload) in dropped(&conversation) {
                    assert_eq!(grok.send(id, &payload).await, 204, "{which}");
                    assert_eq!(all(), before, "{which}");
                }

                assert_eq!(grok.send(id, &stop(&conversation, "p2")).await, 204);
                grok.f.until_state(id, SessionState::Idle).await;
                assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
            }
        }

        #[tokio::test]
        async fn a_body_that_is_not_json_is_refused_and_changes_nothing() {
            let grok = Grok::new(PROMPTED).await;
            let (_, id, _) = grok.at_work(AccountStatus::Ready).await;
            let before = grok.f.record(id).unwrap();

            let sent = post(grok.f.url(id), Some(grok.f.token(id)), "{not json").await;

            assert_eq!(sent, 400);
            assert_eq!(grok.f.record(id).unwrap(), before);
        }

        #[tokio::test]
        async fn a_tool_call_reads_as_a_command_and_gets_no_decision() {
            let grok = Grok::new(PROMPTED).await;
            let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
            let call = event(
                "PreToolUse",
                &conversation,
                json!({
                    "tool_name": "run_terminal_command",
                    "tool_input": {"command": "cargo test", "description": "Runs them"},
                }),
            );

            assert_eq!(grok.send(id, &call).await, 204);

            let brief = grok.f.sessions.briefs().get(&id).cloned().unwrap();
            assert_eq!(brief.now.unwrap().text, "$ cargo test");
        }

        #[tokio::test]
        async fn a_later_event_gives_the_transcript_the_first_one_lacked() {
            let grok = Grok::new(PROMPTED).await;
            let (_, id, conversation) = grok.at_work(AccountStatus::Ready).await;
            let body = grok.f.record(id).unwrap().body;
            assert!(body.transcript.is_some(), "{body:?}");
            assert_ne!(conversation, "conv-next");

            let path = "/home/x/sessions/conv-next/updates.jsonl";
            let start = event("SessionStart", "conv-next", json!({"source": "new"}));
            let first = prompted("conv-next", "p8");
            let named = with(
                prompted("conv-next", "p9"),
                json!({"transcript_path": path}),
            );
            let bare = prompted("conv-next", "p10");
            assert_eq!(grok.send(id, &start).await, 204);
            for (payload, transcript) in [(first, None), (named, Some(path)), (bare, Some(path))] {
                assert_eq!(grok.send(id, &payload).await, 204);
                let body = grok.f.record(id).unwrap().body;
                assert_eq!(body.conversation.as_deref(), Some("conv-next"));
                assert_eq!(body.transcript.as_deref(), transcript, "{payload}");
            }
        }

        #[tokio::test]
        async fn only_a_refused_sign_in_marks_the_account_failed() {
            let grok = Grok::new(PROMPTED).await;
            let (record, id, conversation) = grok.at_work(AccountStatus::Ready).await;
            let before = held(&grok.f, &record);
            for class in ["billing_error", "rate_limit", "server_error", "model_error"] {
                grok.send(id, &prompted(&conversation, class)).await;
                let failed = failure(&conversation, class, class);
                assert_eq!(grok.send(id, &failed).await, 204);
                grok.f.until_state(id, SessionState::Idle).await;
                assert_eq!(held(&grok.f, &record), before, "{class}");
            }

            grok.send(id, &prompted(&conversation, "p1")).await;
            let failed = failure(&conversation, "p1", "authentication_failed");
            assert_eq!(grok.send(id, &failed).await, 204);

            let after = held(&grok.f, &record);
            assert_eq!(after.status, AccountStatus::Failed);
            assert_eq!(after.at_limit, None);
        }

        #[tokio::test]
        async fn only_a_completed_turn_makes_a_failed_account_ready() {
            let grok = Grok::new(PROMPTED).await;
            let (record, id, conversation) = grok.at_work(AccountStatus::Failed).await;
            let before = held(&grok.f, &record);
            let others = [
                event("StopCancelled", &conversation, json!({"promptId": "p1"})),
                event(
                    "Notification",
                    &conversation,
                    json!({"notification_type": "idle_prompt"}),
                ),
                failure(&conversation, "p1", "billing_error"),
                failure(&conversation, "p1", "rate_limit"),
            ];
            for payload in others {
                grok.send(id, &prompted(&conversation, "p1")).await;
                assert_eq!(grok.send(id, &payload).await, 204);
                grok.f.until_state(id, SessionState::Idle).await;
                assert_eq!(held(&grok.f, &record), before, "{payload}");
            }

            grok.send(id, &prompted(&conversation, "p2")).await;
            assert_eq!(grok.send(id, &stop(&conversation, "p2")).await, 204);

            assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
        }
    }

    mod with_the_stand_in {
        use super::*;

        #[tokio::test]
        async fn an_approval_waits_and_the_turn_ends_with_its_last_message() {
            let grok = Grok::new(
                "- wait_prompt
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
",
            )
            .await;
            let record = grok.account("work", AccountStatus::Ready);
            let id = grok.start(&record, Some("fix it")).await;
            grok.f.until_state(id, SessionState::WaitingForYou).await;
            assert_eq!(grok.said(id), None);

            type_keys(&grok.f, id, b"y\n").await;

            grok.f.until_state(id, SessionState::Idle).await;
            until("the last message", || {
                grok.said(id).as_deref() == Some("All done.")
            })
            .await;
            assert_eq!(grok.count(id, StepKind::Prompt), 1);
            assert_eq!(grok.count(id, StepKind::Done), 1);
            let brief = grok.f.sessions.briefs().get(&id).cloned().unwrap();
            assert_eq!(brief.title.as_deref(), Some("fix it"));
            let body = grok.f.record(id).unwrap().body;
            assert!(body.conversation.is_some());
            let transcript = body.transcript.expect("a transcript");
            assert!(transcript.starts_with(&record.directory), "{transcript}");
        }

        #[tokio::test]
        async fn a_question_waits_for_its_answer() {
            let grok = Grok::new(
                "- wait_prompt
- question: {question: Which one?, options: [this, that]}
- wait_line: never
",
            )
            .await;
            let record = grok.account("work", AccountStatus::Ready);
            let id = grok.start(&record, Some("fix it")).await;
            grok.f.until_state(id, SessionState::WaitingForYou).await;

            type_keys(&grok.f, id, b"1\n").await;

            grok.f.until_state(id, SessionState::Working).await;
        }

        #[tokio::test]
        async fn a_cancelled_turn_goes_idle_and_the_session_can_be_resumed() {
            let grok = Grok::new(
                "- wait_prompt
- cancel
- idle_prompt
- print: cancelled-here
- wait_prompt
- stop: {last_assistant_message: Second try.}
- exit: 0
",
            )
            .await;
            let record = grok.account("work", AccountStatus::Failed);
            let choice = StartChoice {
                try_again: true,
                ..Grok::choice(&record)
            };
            let id = grok.try_start(Some("fix it"), choice).await.unwrap();
            Shown::until(&grok.f, id, |shown| shown.text.contains("cancelled-here")).await;
            assert_eq!(grok.f.state(id), Some(SessionState::Idle));
            assert_eq!(held(&grok.f, &record), record);
            assert_eq!(grok.said(id), None);

            type_keys(&grok.f, id, b"go on\n").await;
            grok.f.until_state(id, SessionState::Finished).await;

            assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);
            let conversation = grok.conversation(id).unwrap();
            let outcome = resumed(&grok.f, id).await;
            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&grok.f, id).unwrap().body;
            assert_eq!(new.account, bound(&record.identity, &record.directory));
            until("the resumed session to report", || {
                grok.f.state(new.id) == Some(SessionState::Idle)
            })
            .await;
            assert_eq!(grok.conversation(new.id), Some(conversation));
        }

        #[tokio::test]
        async fn a_refused_sign_in_stops_the_next_start_until_try_again_completes_a_turn() {
            const LIMITED: &str = "- wait_prompt
- fail: {error: rate_limit, message: Slow down.}
- wait_prompt
- fail: {error: authentication_failed, message: Sign in again.}
- wait_line: never
";
            const COMPLETES: &str = "- wait_prompt
- stop: {last_assistant_message: All done.}
- wait_line: never
";
            let grok = Grok::new(LIMITED).await;
            let record = grok.account("work", AccountStatus::Ready);
            let id = grok.start(&record, Some("fix it")).await;
            until("the limited turn to end", || {
                grok.count(id, StepKind::Prompt) == 1
                    && grok.f.state(id) == Some(SessionState::Idle)
            })
            .await;
            assert_eq!(held(&grok.f, &record).status, AccountStatus::Ready);

            type_keys(&grok.f, id, b"go on\n").await;
            until("the refused turn to fail the account", || {
                held(&grok.f, &record).status == AccountStatus::Failed
            })
            .await;
            grok.f.until_state(id, SessionState::Idle).await;

            std::fs::write(grok.f.data.path().join("script.yaml"), COMPLETES).unwrap();
            let again = Grok::choice(&record);
            let refused = grok.try_start(Some("fix it"), again.clone()).await;
            let (reason, said) = account_refusal(refused);
            assert_eq!(reason, "account_turn_failed");
            assert!(said.contains("Try again"), "{said}");
            assert_eq!(session_records(&grok.f.store, grok.f.me), 1);

            let choice = StartChoice {
                try_again: true,
                ..again.clone()
            };
            let next = grok.try_start(Some("fix it"), choice).await.unwrap();
            until("the completed turn to make the account ready", || {
                held(&grok.f, &record).status == AccountStatus::Ready
            })
            .await;
            until("the completed turn to be said", || {
                grok.said(next).as_deref() == Some("All done.")
            })
            .await;
            grok.try_start(Some("fix it"), again).await.unwrap();
        }

        #[tokio::test]
        async fn two_sessions_on_one_account_each_have_their_own_state() {
            let grok = Grok::new(
                "- wait_prompt
- approval: touch it
- stop: {last_assistant_message: All done.}
- wait_line: never
",
            )
            .await;
            let record = grok.account("work", AccountStatus::Ready);
            let one = grok.start(&record, Some("fix one")).await;
            let two = grok.start(&record, Some("fix two")).await;
            for id in [one, two] {
                grok.f.until_state(id, SessionState::WaitingForYou).await;
            }

            type_keys(&grok.f, one, b"y\n").await;
            grok.f.until_state(one, SessionState::Idle).await;

            assert_eq!(grok.f.state(two), Some(SessionState::WaitingForYou));
            assert_eq!(grok.said(two), None);
            assert_ne!(grok.conversation(one), grok.conversation(two));

            type_keys(&grok.f, two, b"y\n").await;
            grok.f.until_state(two, SessionState::Idle).await;
            assert_eq!(grok.f.record(one).unwrap().body.account, {
                grok.f.record(two).unwrap().body.account
            });
        }
    }

    #[tokio::test]
    async fn a_session_taken_up_after_a_restart_is_not_on_the_gateway_and_still_reports() {
        let mut grok = Grok::new(PROMPTED).await;
        let (record, id, conversation) = grok.at_work(AccountStatus::Ready).await;
        let f = &mut grok.f;
        let next = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        drop(std::mem::replace(&mut f.sessions, next));
        Grok::holds(f);
        std::fs::remove_file(f.given_file(id)).unwrap();

        served(f).await;
        f.sessions.adopt().await;

        let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
        assert!(!given.contains(&f.key));
        let live = f.sessions.inner.live(id).expect("taken up");
        assert!(!live.first_pending.load(Ordering::SeqCst));
        let before = grok.f.record(id).unwrap();
        let end = event("SessionEnd", &conversation, json!({"reason": "shutdown"}));
        assert_eq!(grok.send(id, &end).await, 204);
        assert_eq!(grok.f.record(id).unwrap(), before);
        let failed = failure(&conversation, "p1", "authentication_failed");
        assert_eq!(grok.send(id, &failed).await, 204);
        assert_eq!(grok.f.state(id), Some(SessionState::Idle));
        assert_eq!(held(&grok.f, &record).status, AccountStatus::Failed);
    }

    mod grok_seat {
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::CouncilLens;

        use super::*;
        use crate::factory::council::SEAT_LINE;
        use crate::factory::messages::Message;
        use crate::sessions::factory::{CouncilStart, MARK};

        const BRIEF: &str = "the brief";
        const TOKENS: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];

        struct Seats {
            grok: Grok,
            workspace: WorkspaceId,
            project: ProjectId,
        }

        fn script(then: &str) -> String {
            let mut script = "- print_cwd\n- print_args\n".to_owned();
            for name in ["GROK_HOME", grok::HOOK_CONFIG, grok::SEAT]
                .iter()
                .chain(&TOKENS)
                .chain(&NEVER_SET)
            {
                script.push_str(&format!("- print_env: {name}\n"));
            }
            script + "- print: script-done\n" + then
        }

        impl Seats {
            async fn new(script: &str) -> Self {
                let seats = Self {
                    grok: Grok::new(script).await,
                    workspace: WorkspaceId::random(),
                    project: ProjectId::random(),
                };
                let owner = seats.grok.f.me;
                let write = |version| {
                    AnyRecord::Workspace(Record {
                        owner,
                        version,
                        deleted: false,
                        body: Workspace {
                            id: seats.workspace,
                            project: seats.project,
                            name: "w".into(),
                            branch: "feature".into(),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                };
                seats.grok.f.store.lock().unwrap().write_own(write).unwrap();
                seats
            }

            async fn try_start(&self) -> Result<SessionId, SessionError> {
                let start = CouncilStart {
                    provider: Provider::Grok,
                    project: self.project,
                    lens: CouncilLens::Correctness,
                    model: MODEL.into(),
                    effort: "high".into(),
                };
                let brief = Message::new(SEAT_LINE.to_owned(), BRIEF.to_owned());
                let f = &self.grok.f;
                f.sessions
                    .start_council_session(self.workspace, f.worktree.path(), start, brief)
                    .await
            }

            fn folder(&self, id: SessionId) -> PathBuf {
                let sessions = self.grok.f.data.path().canonicalize().unwrap();
                sessions.join("sessions").join(id.to_string())
            }

            fn messages(&self, id: SessionId) -> PathBuf {
                self.folder(id).join("messages")
            }

            fn once(&self, record: &AccountRecord) -> SessionId {
                self.begun_in(record, None)
            }

            fn begun_in(&self, record: &AccountRecord, first: Option<SessionId>) -> SessionId {
                let body = Session {
                    workspace: self.workspace,
                    model: MODEL.into(),
                    ..self.grok.ended_on(record)
                };
                let old = put(&self.grok.f, self.grok.f.me, false, body);
                let kept = grok::Seat {
                    effort: "high".into(),
                    first: first.unwrap_or(old),
                };
                kept.keep(Path::new(&record.directory), old).unwrap();
                old
            }

            fn profile(&self, id: SessionId, home: &Path, first: Option<SessionId>) -> toml::Value {
                let text = |path: &Path| toml::Value::from(path.to_string_lossy().into_owned());
                let worktree = self.grok.f.worktree.path().canonicalize().unwrap();
                let mut read = vec![text(&worktree), text(&self.folder(id))];
                read.extend(first.map(|first| text(&self.messages(first))));
                let home = home.canonicalize().unwrap();
                let write = vec![text(&home.join("vendor"))];
                toml::toml! {
                    [profiles.foundry-seat]
                    extends = "strict"
                    restrict_network = false
                    workspace_write = false
                    read_only = (toml::Value::Array(read))
                    read_write = (toml::Value::Array(write))
                }
                .into()
            }

            fn kept(home: &Path, id: SessionId) -> PathBuf {
                home.join("vendor/foundry-seats").join(id.to_string())
            }

            fn one_to_go_and_one_to_stay(&self, goes: Session, stays: Session) -> [SessionId; 2] {
                let ids = [goes.id, stays.id];
                for body in [goes, stays] {
                    let home = PathBuf::from(&body.account.as_ref().unwrap().directory);
                    let id = put(&self.grok.f, self.grok.f.me, false, body);
                    let effort = "high".to_owned();
                    grok::Seat { effort, first: id }.keep(&home, id).unwrap();
                    std::fs::create_dir_all(Self::kept(&home, id)).unwrap();
                }
                ids
            }

            fn written(&self, id: SessionId) -> toml::Value {
                let path = self.messages(id).join(".grok/sandbox.toml");
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
                let text = std::fs::read_to_string(path).unwrap();
                toml::Value::Table(text.parse().unwrap())
            }

            async fn assert_a_seat(&self, id: SessionId, home: &Path, rest: &[&str]) -> Shown {
                let shown = self.grok.printed(id).await;
                let args = shown.args();
                let from = args.iter().position(|arg| arg == "--trust").unwrap();
                let wanted = [
                    "--trust",
                    "--permission-mode",
                    "bypassPermissions",
                    "--tools",
                    "read_file,grep,list_dir",
                    "--disable-web-search",
                    "--no-memory",
                    "--no-subagents",
                    "--no-plan",
                    "--sandbox",
                    "foundry-seat",
                    "-m",
                    MODEL,
                    "--effort",
                    "high",
                ];
                assert_eq!(args[from..][..wanted.len()], wanted);
                let last = &args[from + wanted.len()..];
                assert_eq!(last.len(), rest.len(), "{args:?}");
                for (arg, holds) in last.iter().zip(rest) {
                    assert!(arg.contains(holds), "{args:?}");
                }
                let printed = |name: &str| {
                    let lines = shown.text.lines().map(str::trim_end);
                    let mut found = lines.filter_map(|line| line.strip_prefix(name));
                    found
                        .next()
                        .unwrap_or_else(|| panic!("{name} {}", shown.text))
                        .to_owned()
                };
                let folder = self.folder(id);
                let text = |path: &Path| path.to_string_lossy().into_owned();
                assert_eq!(printed("CWD="), text(&self.messages(id)));
                assert_eq!(printed("GROK_HOME="), text(&home.canonicalize().unwrap()));
                assert_eq!(
                    printed("FOUNDRY_HOOK_CONFIG="),
                    text(&folder.join("hook.curl"))
                );
                let refusals =
                    Self::kept(&home.canonicalize().unwrap(), id).join("council-refused");
                assert_eq!(printed("FOUNDRY_SEAT="), text(&refusals));
                assert_eq!(std::fs::read(&refusals).unwrap(), b"");
                for name in TOKENS.iter().chain(&NEVER_SET) {
                    assert_eq!(printed(name), " unset", "{name}");
                }
                assert!(home.join("hooks/foundry-seat.json").is_file());
                assert!(home.join("hooks/foundry-seat.sh").is_file());
                assert!(home.join("hooks/foundry.json").is_file());
                assert!(home.join("vendor").is_dir());
                assert!(!crate::skills::folder(self.grok.f.data.path(), id).exists());
                let sessions = &self.grok.f.sessions;
                assert!(sessions.is_gate_session(id));
                assert_eq!(sessions.is_factory(id), Some(self.project));
                assert!(lock(&sessions.inner.factory).seats.contains_key(&id));
                shown
            }
        }

        #[tokio::test]
        async fn a_seat_starts_in_its_messages_folder_with_its_command_and_no_github_token() {
            let seats = Seats::new(&script(WAITS)).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);

            let id = seats.try_start().await.unwrap();

            let folder = seats.messages(id);
            let folder = folder.to_string_lossy();
            seats.assert_a_seat(id, home, &[&folder]).await;
            assert_eq!(seats.written(id), seats.profile(id, home, None));
            let body = seats.grok.f.record(id).unwrap().body;
            assert_eq!(body.provider, Provider::Grok);
            assert_eq!(body.account, bound(&record.identity, &record.directory));
            let bodies: Vec<String> = std::fs::read_dir(&*folder)
                .unwrap()
                .filter_map(|entry| std::fs::read_to_string(entry.unwrap().path()).ok())
                .collect();
            assert!(bodies.iter().any(|body| body == BRIEF), "{bodies:?}");
            let command = super::super::key_accounts::command(&seats.grok.f, id);
            for name in TOKENS {
                assert!(command.contains(&format!(" -u {name} ")), "{command}");
            }
            assert!(!command.contains(&seats.grok.f.token(id)), "{command}");
        }

        #[tokio::test]
        async fn a_seat_takes_the_lowest_ready_account_of_this_machine() {
            let seats = Seats::new(WAITS).await;
            seats.grok.account("a-failed", AccountStatus::Failed);
            seats.grok.account("c", AccountStatus::Ready);
            let lowest = seats.grok.account("b", AccountStatus::Ready);

            let id = seats.try_start().await.unwrap();

            let body = seats.grok.f.record(id).unwrap().body;
            assert_eq!(body.account, bound(&lowest.identity, &lowest.directory));
        }

        #[tokio::test]
        async fn a_seat_passes_over_a_ready_account_whose_sign_in_file_is_gone() {
            let seats = Seats::new(WAITS).await;
            let gone = seats.grok.account("a", AccountStatus::Ready);
            std::fs::remove_file(Path::new(&gone.directory).join("auth.json")).unwrap();

            let refused = seats.grok.f.sessions.grok_seat_ready().await;

            assert_eq!(account_refusal(refused).0, "account_signed_out");
            let signed_in = seats.grok.account("b", AccountStatus::Ready);
            seats.grok.f.sessions.grok_seat_ready().await.unwrap();
            let id = seats.try_start().await.unwrap();
            let body = seats.grok.f.record(id).unwrap().body;
            assert_eq!(
                body.account,
                bound(&signed_in.identity, &signed_in.directory)
            );
        }

        #[tokio::test]
        async fn a_seat_with_no_ready_account_is_refused_and_leaves_nothing() {
            let seats = Seats::new(WAITS).await;
            let refused = account_refusal(seats.try_start().await);
            assert_eq!(refused.0, "no_account");
            assert_eq!(
                seats
                    .grok
                    .f
                    .sessions
                    .grok_seat_ready()
                    .await
                    .unwrap_err()
                    .to_string(),
                refused.1
            );

            seats.grok.account("out", AccountStatus::SignedOut);
            let refused = account_refusal(seats.try_start().await);
            assert_eq!(refused.0, "account_signed_out");
            assert!(seats.grok.f.sessions.grok_seat_ready().await.is_err());
            assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());

            seats.grok.account("work", AccountStatus::Ready);
            seats.grok.f.sessions.grok_seat_ready().await.unwrap();
        }

        #[tokio::test]
        async fn a_seat_is_refused_when_the_accounts_own_profile_would_outrank_its_own() {
            for own in ["[profiles.foundry-seat]\nextends = \"off\"\n", "not toml ["] {
                let seats = Seats::new(WAITS).await;
                let record = seats.grok.account("work", AccountStatus::Ready);
                let home = Path::new(&record.directory);
                std::fs::write(home.join("sandbox.toml"), own).unwrap();

                let refused = seats.try_start().await.unwrap_err().to_string();

                assert!(refused.contains("sandbox.toml"), "{refused}");
                assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());
                assert_eq!(files_in(home.join("foundry-seats")), 0);
                assert!(!home.join("vendor/foundry-seats").exists());
            }
        }

        #[tokio::test]
        async fn a_seat_whose_record_cannot_be_kept_leaves_nothing_in_its_accounts_folder() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);
            std::fs::write(home.join("foundry-seats"), "").unwrap();

            let refused = seats.try_start().await;

            assert!(
                matches!(refused, Err(SessionError::Io { .. })),
                "{refused:?}"
            );
            assert!(lock(&seats.grok.f.sessions.inner.live).is_empty());
            assert_eq!(files_in(home.join("vendor/foundry-seats")), 0);
        }

        #[tokio::test]
        async fn a_seat_ended_while_it_starts_leaves_nothing_in_its_accounts_folder() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);
            let launch = factory::FactoryLaunch {
                provider: Provider::Grok,
                id: SessionId::random(),
                mark: factory::Mark {
                    owner: factory::MarkOwner::Project(seats.project),
                    kind: None,
                },
                effort: "high".into(),
                env: Vec::new(),
                generation: 1,
                first_body: None,
                comment: None,
                args: factory::FactoryArgs::Council,
                hub: None,
                run: None,
                suite_elsewhere: false,
            };
            let f = &seats.grok.f;

            let ended = f
                .sessions
                .inner
                .clone()
                .start_kind(
                    seats.workspace,
                    f.worktree.path(),
                    MODEL,
                    None,
                    Kind::Gate(&launch),
                )
                .await;

            assert!(matches!(ended, Err(SessionError::Ended)), "{ended:?}");
            assert!(home.join("foundry-seats").is_dir());
            assert_eq!(files_in(home.join("foundry-seats")), 0);
            assert_eq!(files_in(home.join("vendor/foundry-seats")), 0);
        }

        #[tokio::test]
        async fn a_seat_that_ended_is_resumed_as_a_seat_with_the_same_profile_name() {
            let seats = Seats::new(&script("- wait_prompt\n- wait_line: \"\"\n- exit: 0\n")).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);
            let old = seats.try_start().await.unwrap();
            let f = &seats.grok.f;
            f.until_state(old, SessionState::Working).await;
            let conversation = seats.grok.conversation(old).expect("a conversation");
            f.enter(old).await;
            f.until_state(old, SessionState::Finished).await;
            until("the seat's files to go", || f.files_gone(old)).await;

            let outcome = resumed(f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(f, old).unwrap().body.id;
            seats
                .assert_a_seat(new, home, &["--resume", &conversation])
                .await;
            assert_eq!(seats.written(new), seats.profile(new, home, Some(old)));
        }

        #[tokio::test]
        async fn a_seat_resumed_twice_still_reads_the_folder_its_conversation_began_in() {
            let seats = Seats::new(&script(WAITS)).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let home = Path::new(&record.directory);
            let began = SessionId::random();
            let old = seats.begun_in(&record, Some(began));
            assert!(!seats.messages(began).exists());

            let outcome = resumed(&seats.grok.f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&seats.grok.f, old).unwrap().body.id;
            seats
                .assert_a_seat(new, home, &["--resume", "conv-a"])
                .await;
            assert!(seats.messages(began).is_dir());
            assert_eq!(seats.written(new), seats.profile(new, home, Some(began)));
            assert_eq!(grok::Seat::kept(home, new).unwrap().first, began);
        }

        #[tokio::test]
        async fn a_seat_whose_record_is_gone_is_never_resumed_as_a_persons_session() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let old = seats.once(&record);
            let home = Path::new(&record.directory);
            std::fs::remove_dir_all(home.join("foundry-seats")).unwrap();
            assert!(!grok::is_a_seats(home, old));
            std::fs::create_dir_all(seats.folder(old)).unwrap();
            let mark = seats.folder(old).join(MARK);
            std::fs::write(mark, seats.project.to_string()).unwrap();

            let refused = resumed(&seats.grok.f, old).await;

            let Err(SessionError::Refused(said)) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(
                said,
                "this council seat's Grok record is gone, so it cannot be resumed."
            );
            assert!(replacement(&seats.grok.f, old).is_none());
        }

        #[tokio::test]
        async fn a_seats_record_goes_when_its_settled_session_expires() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let expired = Session {
                since: Some(1),
                ..seats.grok.ended_on(&record)
            };
            let [gone, stays] =
                seats.one_to_go_and_one_to_stay(expired, seats.grok.ended_on(&record));
            let home = Path::new(&record.directory);
            assert!(grok::is_a_seats(home, gone));

            seats.grok.f.sessions.expire_settled().await;

            assert!(!grok::is_a_seats(home, gone));
            assert!(grok::is_a_seats(home, stays));
        }

        #[tokio::test]
        async fn a_seats_record_goes_when_its_settled_session_is_forgotten() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let [forgotten, stays] = [(), ()].map(|()| seats.grok.ended_on(&record));
            let [gone, stays] = seats.one_to_go_and_one_to_stay(forgotten, stays);
            let home = Path::new(&record.directory);

            seats.grok.f.sessions.forget_settled(gone).await.unwrap();

            assert!(!grok::is_a_seats(home, gone));
            assert!(grok::is_a_seats(home, stays));
        }

        #[tokio::test]
        async fn a_starting_daemon_removes_a_seats_record_that_no_session_has() {
            let seats = Seats::new(WAITS).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let stays = seats.once(&record);
            let home = Path::new(&record.directory);
            let gone = SessionId::random();
            let effort = "high".to_owned();
            grok::Seat {
                effort,
                first: gone,
            }
            .keep(home, gone)
            .unwrap();
            std::fs::create_dir_all(Seats::kept(home, gone)).unwrap();

            seats.grok.f.sessions.adopt().await;

            assert!(!grok::is_a_seats(home, gone));
            assert!(grok::is_a_seats(home, stays));
        }

        #[tokio::test]
        async fn a_manual_session_beside_a_seat_keeps_its_own_command() {
            let seats = Seats::new(&script(WAITS)).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            seats.try_start().await.unwrap();

            let id = seats.grok.start(&record, Some("fix it")).await;

            let shown = seats.grok.printed(id).await;
            assert!(
                !shown
                    .args()
                    .iter()
                    .any(|arg| arg == "--sandbox" || arg == "--tools")
            );
            assert!(shown.text.contains("FOUNDRY_SEAT unset"), "{}", shown.text);
        }

        #[tokio::test]
        async fn a_seat_taken_up_after_a_restart_is_checked_and_has_its_curl_settings_again() {
            let mut seats = Seats::new(PROMPTED).await;
            seats.grok.account("work", AccountStatus::Ready);
            let id = seats.try_start().await.unwrap();
            seats.grok.f.until_state(id, SessionState::Working).await;
            let own = seats.folder(id).join("hook.curl");
            std::fs::write(&own, "stale").unwrap();
            let f = &mut seats.grok.f;
            let next = Sessions::new(
                f.me,
                f.store.clone(),
                f.terminals.clone(),
                f.data.path(),
                f.sessions.inner.config.clone(),
            )
            .with_secrets(f.secrets.clone())
            .with_folders(crate::workspaces::folder_in);
            drop(std::mem::replace(&mut f.sessions, next));
            Grok::holds(f);

            served(f).await;
            f.sessions.adopt().await;

            assert_eq!(
                std::fs::read_to_string(own).unwrap(),
                std::fs::read_to_string(f.curl_file(id)).unwrap()
            );
            assert!(lock(&f.sessions.inner.factory).seats.contains_key(&id));
        }

        fn read(cwd: &Path, tool: &str, path: &Path) -> Value {
            let input = json!({"target_file": path, "target_directory": path, "path": path});
            event(
                "PreToolUse",
                "conv-a",
                json!({"cwd": cwd, "tool_name": tool, "tool_input": input}),
            )
        }

        async fn checked(
            f: &Fixture,
            id: SessionId,
            payload: &Value,
            asks: bool,
        ) -> (StatusCode, Bytes) {
            let mut headers = HeaderMap::new();
            let token = format!("Bearer {}", f.token(id));
            headers.insert("authorization", HeaderValue::from_str(&token).unwrap());
            if asks {
                headers.insert(
                    grok::SEAT_CHECK,
                    HeaderValue::from_static(grok::SEAT_CHECKED),
                );
            }
            let answered = crate::sessions::hooks::hook(
                State(f.sessions.inner.clone()),
                ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()),
                UrlPath(id.to_string()),
                headers,
                Bytes::from(payload.to_string()),
            )
            .await;
            let status = answered.status();
            let body = axum::body::to_bytes(answered.into_body(), 1 << 16)
                .await
                .unwrap();
            (status, body)
        }

        fn decision(body: &[u8]) -> String {
            let answer: Value = serde_json::from_slice(body).unwrap();
            let decided = &answer["hookSpecificOutput"]["permissionDecision"];
            decided
                .as_str()
                .unwrap_or_else(|| panic!("{answer}"))
                .to_owned()
        }

        #[tokio::test]
        async fn a_seats_read_is_allowed_or_denied_and_one_refusal_is_counted_once() {
            let seats = Seats::new(PROMPTED).await;
            seats.grok.account("work", AccountStatus::Ready);
            let id = seats.try_start().await.unwrap();
            let f = &seats.grok.f;
            let inside = f.worktree.path().canonicalize().unwrap();
            let cwd = seats.messages(id);

            let payload = read(&cwd, "read_file", &inside);
            let (status, body) = checked(f, id, &payload, true).await;
            assert_eq!(
                (status, decision(&body).as_str()),
                (StatusCode::OK, "allow")
            );
            assert_eq!(f.sessions.seat_reads_refused(id), 0);

            for (at, (tool, path)) in [
                ("read_file", Path::new("/etc/passwd")),
                ("run_terminal_command", inside.as_path()),
                ("server__tool", inside.as_path()),
            ]
            .into_iter()
            .enumerate()
            {
                let payload = read(&cwd, tool, path);
                let (status, body) = checked(f, id, &payload, false).await;
                assert_eq!((status, body.len()), (StatusCode::NO_CONTENT, 0), "{tool}");
                let (status, body) = checked(f, id, &payload, true).await;
                assert_eq!((status, decision(&body).as_str()), (StatusCode::OK, "deny"));
                assert_eq!(f.sessions.seat_reads_refused(id) as usize, at + 1, "{tool}");
            }
        }

        #[tokio::test]
        async fn a_refusal_the_check_itself_noted_is_in_the_seats_count() {
            let seats = Seats::new(PROMPTED).await;
            let record = seats.grok.account("work", AccountStatus::Ready);
            let id = seats.try_start().await.unwrap();
            let f = &seats.grok.f;
            let cwd = seats.messages(id);
            let payload = read(&cwd, "read_file", Path::new("/etc/passwd"));
            checked(f, id, &payload, true).await;
            let home = Path::new(&record.directory).canonicalize().unwrap();
            let noted = Seats::kept(&home, id).join("council-refused");

            std::fs::write(&noted, "refused\nrefused\n").unwrap();
            assert_eq!(f.sessions.seat_reads_refused(id), 3);

            std::fs::remove_file(&noted).unwrap();
            assert_eq!(f.sessions.seat_reads_refused(id), u32::MAX);
        }

        #[tokio::test]
        async fn a_seats_reply_is_its_turns_text() {
            let seats = Seats::new(PROMPTED).await;
            seats.grok.account("work", AccountStatus::Ready);
            let id = seats.try_start().await.unwrap();
            let f = &seats.grok.f;
            let prompt = event("UserPromptSubmit", "conv-a", json!({"prompt": SEAT_LINE}));
            let stop = json!({"reason": "end_turn", "last_assistant_message": "the review"});
            let stop = event("Stop", "conv-a", stop);
            for payload in [prompt, stop] {
                let (status, _) = checked(f, id, &payload, false).await;
                assert_eq!(status, StatusCode::NO_CONTENT);
            }

            let said = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(said.message, "the review");
            assert_eq!(said.api_error, None);
        }

        #[tokio::test]
        async fn a_manual_session_gets_no_decision_even_when_it_asks_for_one() {
            let grok = Grok::new(PROMPTED).await;
            let (_, id, _) = grok.at_work(AccountStatus::Ready).await;
            let payload = read(Path::new("/"), "read_file", Path::new("/etc/passwd"));
            for asks in [false, true] {
                let answered = checked(&grok.f, id, &payload, asks).await;
                assert_eq!(answered, (StatusCode::NO_CONTENT, Bytes::new()));
            }
        }
    }

    mod what_a_start_looks_at {
        use super::*;

        const NOT_INSTALLED: &str = "Grok is not installed on vps.";
        const TOO_OLD: &str = "Grok on vps is 1.0.115. Foundry needs 1.0.116 or later. \
                               Run `grok update` there.";

        async fn named(script: &str) -> Grok {
            let grok = Grok::new(script).await;
            {
                let mut store = grok.f.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines = vec![Machine {
                    id: grok.f.me,
                    name: "vps".into(),
                    address: String::new(),
                    key: foundry_proto::hex::Hex::default(),
                }];
                store.apply_settings(settings).unwrap();
            }
            grok
        }

        fn runs(grok: &mut Grok, command: Vec<String>) {
            let config = Config {
                agy: vec!["agy".into()],
                grok: command,
                foundryd: built("foundryd"),
                codex: Vec::new(),
                claude: Vec::new(),
                claude_json: grok.f.claude_json(),
                hook_port: grok.f.port,
                gateway_url: None,
                sandbox: None,
            };
            grok.f.sessions = Sessions::new(
                grok.f.me,
                grok.f.store.clone(),
                grok.f.terminals.clone(),
                grok.f.data.path(),
                config,
            )
            .with_folders(crate::workspaces::folder_in);
            Grok::holds(&grok.f);
        }

        fn runs_script(grok: &mut Grok, script: &str) {
            let at = grok.f.data.path().join("grok.sh");
            std::fs::write(&at, script).unwrap();
            let command = vec!["sh".into(), at.to_string_lossy().into_owned()];
            runs(grok, command);
        }

        fn is_now(grok: &Grok, version: &str) {
            let script = format!("version: {version}\nsteps:\n- wait_line: never\n");
            std::fs::write(grok.f.data.path().join("script.yaml"), script).unwrap();
        }

        fn refused<T: std::fmt::Debug>(result: Result<T, SessionError>) -> String {
            match result {
                Err(SessionError::Refused(said)) => said,
                other => panic!("not refused: {other:?}"),
            }
        }

        fn lose(record: &AccountRecord, left: Option<&str>) {
            let file = Path::new(&record.directory).join("auth.json");
            match left {
                Some(left) => std::fs::write(file, left).unwrap(),
                None => std::fs::remove_file(file).unwrap(),
            }
        }

        #[tokio::test]
        async fn a_machine_with_no_grok_refuses_a_start_before_anything_else() {
            let mut grok = named(WAITS).await;
            let out = grok.account("out", AccountStatus::SignedOut);
            let kept = grok.account("kept", AccountStatus::Ready);
            runs(&mut grok, vec!["grok-that-is-nowhere".into()]);

            for (which, account) in [
                ("Ready", Some(kept.identity.clone())),
                ("signed out", Some(out.identity)),
                ("none", None),
            ] {
                let choice = StartChoice {
                    account,
                    ..Grok::choice(&kept)
                };
                let said = refused(grok.try_start(Some("fix it"), choice).await);
                assert_eq!(said, NOT_INSTALLED, "{which}");
            }
            grok.assert_nothing_left();
        }

        #[tokio::test]
        async fn an_older_grok_refuses_a_start_before_its_account_is_looked_at() {
            let grok = named(WAITS).await;
            let kept = grok.account("kept", AccountStatus::Ready);
            let out = grok.account("out", AccountStatus::SignedOut);
            is_now(&grok, "1.0.115");

            for account in [Some(kept.identity.clone()), Some(out.identity), None] {
                let choice = StartChoice {
                    account,
                    try_again: true,
                    ..Grok::choice(&kept)
                };
                assert_eq!(
                    refused(grok.try_start(Some("fix it"), choice).await),
                    TOO_OLD
                );
            }
            grok.assert_nothing_left();

            is_now(&grok, "1.0.116");
            grok.start(&kept, None).await;
        }

        #[tokio::test]
        async fn a_start_reads_the_version_in_an_empty_folder_of_its_own_and_leaves_none() {
            let mut grok = named(WAITS).await;
            let kept = grok.account("kept", AccountStatus::Ready);
            let data = grok.f.data.path().to_path_buf();
            let seen = data.join("seen");
            runs_script(
                &mut grok,
                &format!(
                    "[ \"$1\" = --version ] || exec sleep 600\n\
                     echo \"$GROK_HOME|$(ls -A \"$GROK_HOME\" | wc -l | tr -d ' ')|\
                     $GROK_DISABLE_AUTOUPDATER\" >> '{}'\n\
                     : > \"$GROK_HOME/left-by-grok\"\n\
                     echo 'grok 1.0.116 (abc) [stable]'\n",
                    seen.display()
                ),
            );

            grok.start(&kept, None).await;
            grok.start(&kept, None).await;

            let seen = std::fs::read_to_string(seen).unwrap();
            let homes: Vec<&str> = seen
                .lines()
                .map(|line| {
                    let [home, held, updater] = line.split('|').collect::<Vec<_>>()[..] else {
                        panic!("{line}");
                    };
                    assert_eq!((held, updater), ("0", "1"), "{line}");
                    home
                })
                .collect();
            assert_eq!(homes.len(), 2);
            assert_ne!(homes[0], homes[1]);
            for home in homes {
                assert!(Path::new(home).starts_with(&data), "{home}");
                assert_ne!(home, kept.directory);
                assert!(!Path::new(home).exists(), "{home}");
            }
        }

        #[tokio::test]
        async fn a_version_that_cannot_be_read_refuses_nothing() {
            let mut grok = named(WAITS).await;
            let kept = grok.account("kept", AccountStatus::Ready);
            runs_script(
                &mut grok,
                "[ \"$1\" = --version ] && exit 3\nexec sleep 600\n",
            );
            grok.start(&kept, None).await;
        }

        #[tokio::test]
        async fn a_start_whose_sign_in_file_is_gone_or_empty_signs_the_account_out() {
            for status in [AccountStatus::Ready, AccountStatus::Failed] {
                for left in [None, Some(""), Some("{}")] {
                    let grok = named(WAITS).await;
                    let record = grok.account("work", status);
                    let other = grok.account("other", AccountStatus::Ready);
                    lose(&record, left);

                    for try_again in [false, true] {
                        let choice = StartChoice {
                            try_again,
                            ..Grok::choice(&record)
                        };
                        let said = account_refusal(grok.try_start(Some("fix it"), choice).await);
                        assert_eq!(
                            said,
                            (
                                "account_signed_out",
                                "work label is signed out on vps.".to_owned()
                            ),
                            "{status:?} {left:?}"
                        );
                    }
                    assert_eq!(
                        held(&grok.f, &record),
                        AccountRecord {
                            status: AccountStatus::SignedOut,
                            ..record
                        }
                    );
                    assert_eq!(held(&grok.f, &other), other);
                    grok.assert_nothing_left();
                }
            }
        }

        #[tokio::test]
        async fn a_sign_in_file_that_is_there_changes_no_status() {
            let grok = named(WAITS).await;
            for status in [AccountStatus::SignedOut, AccountStatus::Failed] {
                let record = grok.account("work", status);
                assert!(grok.try_start(None, Grok::choice(&record)).await.is_err());
                assert_eq!(held(&grok.f, &record), record);
            }
        }

        #[tokio::test]
        async fn a_resume_looks_at_the_sign_in_file_and_not_at_the_version() {
            for left in [None, Some("{}")] {
                let grok = named(WAITS).await;
                let record = grok.account("work", AccountStatus::Failed);
                let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
                let before = grok.f.record(old).unwrap();
                lose(&record, left);

                assert_eq!(
                    account_refusal(resumed(&grok.f, old).await),
                    (
                        "account_signed_out",
                        "work label is signed out on vps.".to_owned()
                    )
                );
                assert_eq!(held(&grok.f, &record).status, AccountStatus::SignedOut);
                assert_eq!(grok.f.record(old).unwrap(), before);
                assert_eq!(session_records(&grok.f.store, grok.f.me), 1);
            }

            let grok = named(WAITS).await;
            is_now(&grok, "1.0.115");
            let record = grok.account("work", AccountStatus::Failed);
            let old = put(&grok.f, grok.f.me, false, grok.ended_on(&record));
            let outcome = resumed(&grok.f, old).await;
            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        }
    }
}

mod grok {
    use foundry_proto::factory::Provider;

    use super::unsettle::{ended, put};
    use super::*;

    fn terminals(f: &Fixture) -> usize {
        std::fs::read_dir(f.data.path().join("terminals")).map_or(0, Iterator::count)
    }

    #[tokio::test]
    async fn a_start_with_no_account_is_refused_and_leaves_nothing() {
        let f = Fixture::new("- wait_input\n").await;

        let refused = f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &StartChoice {
                    provider: Provider::Grok,
                    ..StartChoice::default()
                },
            )
            .await;

        let Err(SessionError::Account { reason, said }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(reason, "no_account");
        assert_eq!(said, "No Grok account on this machine.");

        assert_eq!(session_records(&f.store, f.me), 0);
        assert_eq!(terminals(&f), 0, "a terminal was started");
        assert!(f.sessions.briefs().is_empty());
    }

    #[tokio::test]
    async fn a_resume_with_no_account_on_record_is_refused_and_leaves_its_record() {
        let f = Fixture::new("- wait_input\n").await;
        let id = put(
            &f,
            f.me,
            false,
            Session {
                provider: Provider::Grok,
                ..ended(&f)
            },
        );
        let before = f.record(id).unwrap();
        let sessions = &f.sessions;
        let worktree = f.worktree.path();

        let refused = sessions
            .unsettle(
                id,
                |_, _| async { panic!("nothing is restored") },
                |resume| async move { sessions.start_resumed(worktree, &resume).await },
            )
            .await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            said,
            "this Grok session has no account on record, so it cannot be resumed."
        );

        assert_eq!(f.record(id).unwrap(), before);
        assert_eq!(session_records(&f.store, f.me), 1);
        assert_eq!(terminals(&f), 0, "a terminal was started");
        assert!(f.sessions.briefs().is_empty());
    }
}

mod antigravity {
    use foundry_proto::factory::Provider;

    use super::*;

    async fn taken_up_as(f: &mut Fixture, id: SessionId, provider: Provider) {
        f.until_state(id, SessionState::Idle).await;
        f.server.abort();
        let _ = (&mut f.server).await;
        let next = Sessions::new(
            f.me,
            f.store.clone(),
            f.terminals.clone(),
            f.data.path(),
            f.sessions.inner.config.clone(),
        )
        .with_secrets(f.secrets.clone())
        .with_folders(crate::workspaces::folder_in);
        drop(std::mem::replace(&mut f.sessions, next));
        let mut body = f.record(id).unwrap().body;
        body.provider = provider;
        let owner = f.me;
        f.store
            .lock()
            .unwrap()
            .write_own(|version| {
                AnyRecord::Session(Record {
                    owner,
                    version,
                    deleted: false,
                    body,
                })
            })
            .unwrap();
        std::fs::remove_file(f.given_file(id)).unwrap();
        f.sessions.adopt().await;
    }

    #[tokio::test]
    async fn only_a_claude_session_taken_up_gets_the_gateway_key_and_is_held() {
        for (provider, claude) in [
            (Provider::Claude, true),
            (Provider::Codex, false),
            (Provider::Antigravity, false),
        ] {
            let mut f =
                Fixture::new("- hook: {event: SessionStart}\n- wait_input\n- exit: 0\n").await;
            let id = f.start().await;
            taken_up_as(&mut f, id, provider).await;

            let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
            assert_eq!(given.contains(&f.key), claude, "{provider:?}");
            let live = f.sessions.inner.live(id).expect("taken up");
            assert_eq!(
                live.first_pending.load(Ordering::SeqCst),
                claude,
                "{provider:?}"
            );
            assert_eq!(f.record(id).unwrap().body.provider, provider);
        }
    }
}
