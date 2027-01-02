use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foundry_holder::protocol::Request;
use foundry_proto::factory::SessionTurn;
use foundry_proto::ids::MachineId;
use foundry_proto::record::{AnyRecord, Record, Session, Workspace};
use foundry_proto::state::SessionState;
use futures::StreamExt as _;
use tempfile::TempDir;

use super::*;
use crate::secrets::{GATEWAY, Kept, MemorySecrets, Secrets};
use crate::sessions::Config;
use crate::store::{Op, Store};
use crate::terminals::{Output, Terminals};
use crate::test_log::Logged;

const WAIT: Duration = Duration::from_secs(20);
const MODEL: &str = "test-model";
const EFFORT: &str = "xhigh";
const LOGIN: &str = "factory-bot";
const TOKEN: &str = "ghp_madeUpFactoryToken1234567890abcdEFGH";
const FIRST_LINE: &str = "/factory-build acme/widgets#7 /data/sessions/x/body.md";

const SHIM: &str = r#"agent=$1; shift
printf 'ARG=%s\n' "$@"
if [ -n "$GIT_ASKPASS" ]; then
  printf 'ASKPASS=%s\n' "$("$GIT_ASKPASS" "Password for 'https://x-access-token@github.com': ")"
fi
exec "$agent" "$@""#;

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

struct Fx {
    data: TempDir,
    worktree: TempDir,
    _home: TempDir,
    git_home: TempDir,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    config: Config,
    secrets: Arc<Kept<MemorySecrets>>,
    key: String,
    sessions: Sessions,
    listener: std::net::TcpListener,
    server: tokio::task::JoinHandle<()>,
}

fn serve(listener: &std::net::TcpListener, sessions: &Sessions) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::from_std(listener.try_clone().unwrap()).unwrap();
    let router = sessions.router();
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    })
}

impl Fx {
    async fn new(script: &str) -> Fx {
        Fx::with_prefix(script, "ff").await
    }

    async fn with_prefix(script: &str, prefix: &str) -> Fx {
        let data = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let script_path = data.path().join("script.yaml");
        std::fs::write(&script_path, script).unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            data.path(),
            built("foundry-holder"),
        ));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let home = tempfile::tempdir().unwrap();
        let config = Config {
            codex: vec![
                built("foundry-fake-agent").to_string_lossy().into_owned(),
                "codex".into(),
                "--script".into(),
                script_path.to_string_lossy().into_owned(),
            ],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: [
                "sh",
                "-c",
                SHIM,
                "sh",
                &built("foundry-fake-agent").to_string_lossy(),
                "--script",
                &script_path.to_string_lossy(),
            ]
            .map(str::to_owned)
            .to_vec(),
            claude_json: home.path().join(".claude.json"),
            hook_port: port,
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        };
        let key = format!("gw-key-{}", uuid::Uuid::new_v4());
        let secrets = Arc::new(Kept::new(MemorySecrets::default()));
        secrets.set(GATEWAY, &key).unwrap();
        secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        let git_home = tempfile::tempdir().unwrap();
        let held = git_home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join("SKILL.md"), "# Factory build").unwrap();
        let sessions = Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            data.path(),
            config.clone(),
        )
        .with_git_home(git_home.path().to_path_buf())
        .with_secrets(secrets.clone());
        let server = serve(&listener, &sessions);
        Fx {
            data,
            worktree: tempfile::tempdir().unwrap(),
            _home: home,
            git_home,
            me,
            store,
            terminals,
            config,
            secrets,
            key,
            sessions,
            listener,
            server,
        }
    }

    fn again(&self, with_secrets: bool) -> Sessions {
        self.again_using(with_secrets.then(|| self.secrets.clone() as Arc<dyn Secrets>))
    }

    fn again_checking(&self, sandbox: Option<SandboxCheck>) -> Sessions {
        let config = Config {
            sandbox,
            ..self.config.clone()
        };
        self.again_with(Some(self.secrets.clone()), config)
    }

    fn again_using(&self, secrets: Option<Arc<dyn Secrets>>) -> Sessions {
        self.again_with(secrets, self.config.clone())
    }

    fn again_with(&self, secrets: Option<Arc<dyn Secrets>>, config: Config) -> Sessions {
        let sessions = Sessions::new(
            self.me,
            self.store.clone(),
            self.terminals.clone(),
            self.data.path(),
            config,
        )
        .with_git_home(self.git_home.path().to_path_buf());
        match secrets {
            Some(secrets) => sessions.with_secrets(secrets),
            None => sessions,
        }
    }

    fn sessions_dir(&self) -> PathBuf {
        self.data.path().join("sessions")
    }

    async fn restart(&mut self) {
        self.restart_with(true).await;
    }

    async fn restart_with(&mut self, with_secrets: bool) {
        let secrets = with_secrets.then(|| self.secrets.clone() as Arc<dyn Secrets>);
        self.restart_using(secrets).await;
    }

    async fn restart_using(&mut self, secrets: Option<Arc<dyn Secrets>>) {
        self.restart_core(secrets, 0).await;
    }

    async fn restart_failing_turn_reads(&mut self, reads: usize) {
        let secrets = Some(self.secrets.clone() as Arc<dyn Secrets>);
        self.restart_core(secrets, reads).await;
    }

    async fn restart_core(&mut self, secrets: Option<Arc<dyn Secrets>>, reads: usize) {
        self.server.abort();
        let _ = (&mut self.server).await;
        let sessions = self.again_using(secrets);
        {
            let store = self.store.lock().unwrap();
            store.clear_faults();
            store.fail(Op::SessionTurn, reads);
        }
        drop(std::mem::replace(&mut self.sessions, sessions));
        self.sessions.adopt().await;
        self.server = serve(&self.listener, &self.sessions);
    }

    fn turn_of(&self, id: SessionId) -> Option<SessionTurn> {
        self.store.lock().unwrap().session_turn(id).unwrap()
    }

    fn turn_file(&self, id: SessionId, turn: u64) -> PathBuf {
        self.sessions_dir()
            .join(id.to_string())
            .join("turns")
            .join(format!("{turn}.txt"))
    }

    async fn until_turn(&self, id: SessionId, turn: u64, prompts: u64) {
        until(&format!("turn {turn} and {prompts} prompts"), || {
            self.turn_of(id)
                .is_some_and(|t| t.turn == turn && t.prompts == prompts)
        })
        .await;
    }

    async fn type_keys(&self, id: SessionId, keys: Vec<u8>) {
        self.terminals
            .input(self.terminal_of(id), bytes::Bytes::from(keys))
            .await
            .unwrap();
    }

    fn archive(&self, workspace: WorkspaceId, project: ProjectId, deleted: bool) {
        let mut store = self.store.lock().unwrap();
        let record = Record {
            owner: self.me,
            version: store.own_next_version().unwrap(),
            deleted,
            body: Workspace {
                id: workspace,
                project,
                name: "w".into(),
                branch: "w".into(),
                base: "main".into(),
                setup: None,
            },
        };
        store.apply(&AnyRecord::Workspace(record), self.me).unwrap();
    }

    fn fail_turn_writes(&self, count: usize) {
        self.store.lock().unwrap().fail(Op::ApplyFactory, count);
    }

    fn rescript(&self, script: &str) {
        std::fs::write(self.data.path().join("script.yaml"), script).unwrap();
    }

    fn message(line: &str) -> Message {
        Message {
            line: line.into(),
            body: None,
        }
    }

    fn assert_body_file(&self, id: SessionId, line: &str, body: &str) {
        let path = PathBuf::from(line.rsplit(' ').next().unwrap());
        assert!(!line.contains(BODY_PATH), "{line}");
        let folder = self.sessions_dir().join(id.to_string()).join("messages");
        assert!(
            path.starts_with(&folder),
            "{} not in {}",
            path.display(),
            folder.display()
        );
        assert!(!path.starts_with(self.worktree.path()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&folder), 0o700);
    }

    fn settings_file(&self, id: SessionId) -> PathBuf {
        self.sessions_dir().join(format!("{id}.json"))
    }

    fn mark_file(&self, id: SessionId) -> PathBuf {
        self.sessions_dir().join(id.to_string()).join("factory")
    }

    fn start_for(&self, project: ProjectId) -> FactoryStart {
        FactoryStart {
            builder: String::new(),
            project,
            login: LOGIN.into(),
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        }
    }

    fn line(&self) -> Message {
        Message {
            line: FIRST_LINE.into(),
            body: None,
        }
    }

    async fn start_factory(&self, workspace: WorkspaceId, project: ProjectId) -> SessionId {
        self.sessions
            .start_factory(
                workspace,
                self.worktree.path(),
                self.start_for(project),
                self.line(),
            )
            .await
            .unwrap()
    }

    fn state(&self, id: SessionId) -> Option<SessionState> {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Session(r) if r.body.id == id => Some(r),
                _ => None,
            })
            .next_back()
            .map(|r: Record<Session>| r.body.state)
    }

    fn session_records(&self) -> usize {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter(|record| matches!(record, AnyRecord::Session(_)))
            .count()
    }

    fn terminal_of(&self, id: SessionId) -> foundry_proto::ids::TerminalId {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Session(r) if r.body.id == id => Some(r.body.terminal),
                _ => None,
            })
            .next_back()
            .unwrap()
    }

    async fn shown(&self, id: SessionId, done: impl Fn(&str) -> bool) -> String {
        let terminal = self.terminal_of(id);
        let (snapshot, mut output) = self.terminals.attach(terminal).await.unwrap();
        read_until(&snapshot.bytes, &mut output, done).await
    }

    fn assert_nothing_left(&self, sessions: &Sessions, project: ProjectId) {
        assert_eq!(self.session_records(), 0);
        let left: Vec<_> = std::fs::read_dir(self.sessions_dir())
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "left behind: {left:?}");
        assert!(crate::sessions::lock(&sessions.inner.live).is_empty());
        assert!(
            crate::sessions::lock(&sessions.inner.factory)
                .marks
                .is_empty()
        );
        assert!(sessions.factory_sessions(project).is_empty());
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.server.abort();
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                use std::io::Write as _;
                let _ = stream.write_all(&Request::Close.encode());
            }
        }
    }
}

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

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn args(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim_end().strip_prefix("ARG=").map(str::to_owned))
        .collect()
}

fn value(text: &str, name: &str) -> Option<String> {
    let printed = text.rfind('\n').map_or("", |end| &text[..end]);
    printed
        .lines()
        .find_map(|l| l.trim_end().strip_prefix(name).map(str::to_owned))
}

fn all_values(text: &str, name: &str) -> Vec<String> {
    let printed = text.rfind('\n').map_or("", |end| &text[..end]);
    printed
        .lines()
        .filter_map(|l| l.trim_end().strip_prefix(name).map(str::to_owned))
        .collect()
}

const ENV_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GIT_CONFIG_COUNT
- print_env: GIT_CONFIG_KEY_0
- print_env: GIT_CONFIG_VALUE_0
- print_env: GITHUB_TOKEN
- print_env: GH_ENTERPRISE_TOKEN
- print_env: GITHUB_ENTERPRISE_TOKEN
- print_env: GIT_CONFIG_PARAMETERS
- print_env: GIT_ALLOW_PROTOCOL
- print_env: GIT_CONFIG_GLOBAL
- print_env: GIT_CONFIG_NOSYSTEM
- print_env: FOUNDRY_GIT_TOKEN
- wait_input
";

#[tokio::test]
async fn a_factory_start_gives_claude_the_flags_the_key_the_token_and_an_askpass_and_logs_no_token()
{
    let _ = Logged::everywhere();
    let f = Fx::new(ENV_SCRIPT).await;
    let project = ProjectId::random();

    let id = f.start_factory(WorkspaceId::random(), project).await;

    let seen = f
        .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
        .await;
    let args = args(&seen);
    let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
    assert!(
        args.contains(&"--dangerously-skip-permissions".to_string()),
        "{args:?}"
    );
    assert_eq!(args[at("--effort") + 1], EFFORT, "{args:?}");
    assert!(
        args.contains(&"--strict-mcp-config".to_string()),
        "{args:?}"
    );
    assert_eq!(
        args[at("--autocompact") + 1],
        claude::FACTORY_AUTOCOMPACT,
        "{args:?}"
    );
    assert_eq!(
        args[at("--setting-sources") + 1],
        "project,local",
        "{args:?}"
    );
    assert!(args.contains(&"--add-dir".to_string()), "{args:?}");
    assert_eq!(args[at("--model") + 1], MODEL, "{args:?}");
    assert_eq!(
        args[at("--settings") + 1],
        f.settings_file(id).to_string_lossy(),
        "{args:?}"
    );
    assert!(!args.iter().any(|a| a.contains(TOKEN)), "{args:?}");

    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
    assert_eq!(settings["enableAllProjectMcpServers"], false, "{settings}");
    assert_eq!(
        settings["attribution"],
        serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
        "{settings}"
    );
    assert!(settings["hooks"]["SessionStart"].is_array(), "{settings}");

    assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
    assert_eq!(value(&seen, "FOUNDRY_GIT_TOKEN=").as_deref(), Some(TOKEN));
    assert_eq!(value(&seen, "ASKPASS=").as_deref(), Some(TOKEN), "{seen}");
    assert_eq!(value(&seen, "GIT_CONFIG_COUNT=").as_deref(), Some("3"));
    assert_eq!(
        value(&seen, "GIT_CONFIG_KEY_0=").as_deref(),
        Some("credential.helper")
    );
    assert_eq!(value(&seen, "GIT_CONFIG_VALUE_0=").as_deref(), Some(""));
    for blank in [
        "GITHUB_TOKEN=",
        "GH_ENTERPRISE_TOKEN=",
        "GITHUB_ENTERPRISE_TOKEN=",
    ] {
        assert_eq!(value(&seen, blank).as_deref(), Some(""), "{blank} {seen}");
    }
    let parameters = value(&seen, "GIT_CONFIG_PARAMETERS=").unwrap();
    assert!(parameters.starts_with("'author.name=' "), "{seen}");
    assert_eq!(
        value(&seen, "GIT_ALLOW_PROTOCOL=").as_deref(),
        Some("https")
    );
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"] {
        assert_eq!(
            value(&seen, &format!("{name}=")),
            std::env::var(name).ok(),
            "{name} {seen}"
        );
    }

    let mark = f.mark_file(id);
    assert_eq!(
        std::fs::read_to_string(&mark).unwrap(),
        format!("{project}\nbuild\n")
    );
    assert_eq!(
        std::fs::metadata(&mark).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(mark.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(f.sessions.is_factory(id), Some(project));
    assert_eq!(f.sessions.factory_sessions(project), [id]);
    assert!(f.sessions.factory_sessions(ProjectId::random()).is_empty());

    let refused = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            FactoryStart {
                login: "nobody".into(),
                ..f.start_for(project)
            },
            f.line(),
        )
        .await
        .unwrap_err();
    assert!(!format!("{refused} {refused:?}").contains(TOKEN));
    assert!(!Logged::everywhere().text().contains(TOKEN));
}

#[tokio::test]
async fn a_local_factory_start_lists_the_hub_once_for_the_check_and_the_stage() {
    let f = Fx::new(ENV_SCRIPT).await;
    let hub = f.git_home.path().join(".claude/skills");
    let skill = hub.join(crate::skills::hub::FACTORY_BUILD);
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
    let before = crate::skills::hub::times_listed(&hub);

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    let seen = f
        .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
        .await;

    assert!(args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
    assert_eq!(crate::skills::hub::times_listed(&hub) - before, 1);
}

#[tokio::test]
async fn a_factory_start_passes_the_hub_stage_and_trusts_it() {
    let f = Fx::new(ENV_SCRIPT).await;
    let skill = f.git_home.path().join(".claude/skills/factory-build");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    let seen = f
        .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
        .await;
    let args = args(&seen);
    let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
    assert_eq!(
        args[at("--setting-sources") + 1],
        "project,local",
        "{args:?}"
    );
    let expected_stage = std::fs::canonicalize(f.data.path().join("hub-stage")).unwrap();
    assert_eq!(
        args[at("--add-dir") + 1],
        expected_stage.to_string_lossy(),
        "{args:?}"
    );
    assert_eq!(
        std::fs::read_link(expected_stage.join(".claude/skills")).unwrap(),
        f.git_home.path().join(".claude/skills")
    );
    assert_eq!(
        std::fs::read_to_string(expected_stage.join(".claude/skills/factory-build/SKILL.md"))
            .unwrap(),
        "# Factory build"
    );
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&f.config.claude_json).unwrap()).unwrap();
    let key = expected_stage.to_string_lossy();
    assert_eq!(
        state["projects"][key.as_ref()]["hasTrustDialogAccepted"],
        true,
        "{state}"
    );
}

#[tokio::test]
async fn a_factory_start_whose_hub_link_cannot_be_placed_fails_and_leaves_nothing() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let skill = f.git_home.path().join(".claude/skills/factory-build");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
    let skills = f.data.path().join("hub-stage/.claude/skills");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(skills.join("kept"), "").unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Io { .. }), "{error}");
    assert!(
        error.to_string().contains("replace the hub link"),
        "{error}"
    );
    f.assert_nothing_left(&f.sessions, project);
    let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(
        terminals.is_empty(),
        "a terminal was launched: {terminals:?}"
    );
    let mut staged: Vec<_> = std::fs::read_dir(&skills)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    staged.sort();
    assert_eq!(staged, ["kept"]);
}

#[tokio::test]
async fn a_factory_start_whose_hub_stage_cannot_be_trusted_fails_and_leaves_nothing() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let skill = f.git_home.path().join(".claude/skills/factory-build");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
    let stage = std::fs::canonicalize(f.data.path())
        .unwrap()
        .join("hub-stage");
    let stage = stage.to_string_lossy().into_owned();
    let mut projects = serde_json::Map::new();
    projects.insert(stage.clone(), "not an object".into());
    let state = serde_json::json!({ "projects": projects });
    std::fs::write(&f.config.claude_json, state.to_string()).unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::ClaudeState { .. }), "{error}");
    f.assert_nothing_left(&f.sessions, project);
    let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(
        terminals.is_empty(),
        "a terminal was launched: {terminals:?}"
    );
    let after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&f.config.claude_json).unwrap()).unwrap();
    assert_eq!(
        after["projects"][stage.as_str()],
        "not an object",
        "{after}"
    );
}

#[tokio::test]
async fn the_first_messages_line_is_typed_as_the_first_prompt() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    assert_eq!(typed, FIRST_LINE);

    let given = f.sessions_dir().join(format!("{id}.given"));
    assert_eq!(
        std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(std::fs::read_to_string(&given).unwrap().contains(TOKEN));
    let mut files = vec![f.config.claude_json.clone()];
    let mut dirs = vec![f.data.path().to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file() && entry.path() != given {
                files.push(entry.path());
            }
        }
    }
    assert!(files.len() > 3, "{files:?}");
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
            "the token is in {}",
            file.display()
        );
    }
}

#[tokio::test]
async fn each_start_reads_the_token_again() {
    let f = Fx::new("- print_env: GH_TOKEN\n- wait_input\n").await;
    let other = "ghp_anotherMadeUpToken0987654321zyxwvuTSRQ";

    let first = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    let seen = f.shown(first, |t| value(t, "GH_TOKEN=").is_some()).await;
    assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));

    f.secrets.set(&format!("github:{LOGIN}"), other).unwrap();
    let second = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    let seen = f.shown(second, |t| value(t, "GH_TOKEN=").is_some()).await;
    assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(other));
}

#[tokio::test]
async fn end_factory_is_ok_when_one_terminal_is_already_closed_and_ends_the_other() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let w = WorkspaceId::random();
    let first = f.start_factory(w, project).await;
    let second = f.start_factory(w, project).await;

    f.terminals.close(f.terminal_of(first)).await.unwrap();
    f.sessions.end_factory(w).await.unwrap();

    until("the second session to end", || {
        f.state(second).is_some_and(SessionState::is_ended)
    })
    .await;
    assert_eq!(f.state(second), Some(SessionState::Finished));
}

#[tokio::test(flavor = "multi_thread")]
async fn end_factory_ends_a_start_that_is_still_in_flight() {
    let f = Arc::new(Fx::new("- wait_input\n").await);
    let project = ProjectId::random();
    let w = WorkspaceId::random();
    let held = f.sessions.inner.launch_gate.lock().await;
    let start = tokio::spawn({
        let f = f.clone();
        async move { f.start_factory(w, project).await }
    });
    until("the start to be live", || {
        !crate::sessions::lock(&f.sessions.inner.live).is_empty()
    })
    .await;
    let end = tokio::spawn({
        let f = f.clone();
        async move { f.sessions.end_factory(w).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!start.is_finished() && !end.is_finished());
    drop(held);

    let id = start.await.unwrap();
    end.await.unwrap().unwrap();
    until("the session in flight to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    assert_eq!(f.state(id), Some(SessionState::Finished));
}

fn factory_git(home: &Path, args: &[&str], identities: &Identities) -> Command {
    let data = tempfile::tempdir().unwrap();
    let secrets = MemorySecrets::default();
    secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
    let own = data.path().join("own");
    let env = factory_env(&secrets, LOGIN, data.path(), &own, identities).unwrap();
    let mut git = Command::new("git");
    git.args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env("GIT_SSH_COMMAND", "false");
    git.env("GIT_CONFIG_PARAMETERS", "'credential.helper'='store'");
    git.envs(env);
    git
}

fn out(mut git: Command) -> String {
    let out = git.output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn the_session_keeps_the_owners_git_config_and_has_no_credential_helper() {
    let home = tempfile::tempdir().unwrap();
    let hooks = home.path().join("hooks");
    std::fs::write(home.path().join("ignore"), ".env\n").unwrap();
    std::fs::write(
        home.path().join(".gitconfig"),
        format!(
            "[user]\n\tname = Owner Name\n\temail = owner@example.com\n\
                 [core]\n\texcludesFile = {}\n\thooksPath = {}\n\
                 [credential]\n\thelper = store\n",
            home.path().join("ignore").display(),
            hooks.display()
        ),
    )
    .unwrap();
    let repo = tempfile::tempdir().unwrap();
    let (_, identities) = commit_identity::octocat();
    let git = |args: &[&str]| {
        let mut git = factory_git(home.path(), args, &identities);
        git.current_dir(repo.path());
        git
    };
    assert!(git(&["init", "-q"]).output().unwrap().status.success());

    assert_eq!(
        out(git(&["config", "user.name"])).trim(),
        commit_identity::NAME
    );
    assert_eq!(
        out(git(&["config", "user.email"])).trim(),
        commit_identity::EMAIL
    );
    assert_eq!(
        out(git(&["check-ignore", ".env"])).trim(),
        ".env",
        "the owner's global ignore file applies"
    );
    assert_eq!(
        out(git(&["config", "core.hooksPath"])).trim(),
        hooks.to_string_lossy()
    );
    let helpers = out(git(&["config", "--get-all", "credential.helper"]));
    assert_eq!(helpers.lines().last(), Some(""), "{helpers:?}");
    let protocol = git(&["--version"])
        .get_envs()
        .find(|(k, _)| *k == "GIT_ALLOW_PROTOCOL")
        .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
    assert_eq!(protocol.as_deref(), Some("https"));
    let ssh = git(&["ls-remote", "ssh://localhost/x"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&ssh.stderr).contains("not allowed"),
        "{}",
        String::from_utf8_lossy(&ssh.stderr)
    );
}

#[tokio::test]
async fn a_start_for_a_login_with_no_token_is_refused_and_leaves_nothing() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let start = FactoryStart {
        login: "nobody".into(),
        ..f.start_for(project)
    };

    let error = f
        .sessions
        .start_factory(WorkspaceId::random(), f.worktree.path(), start, f.line())
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::NoToken(_)), "{error}");
    f.assert_nothing_left(&f.sessions, project);
}

#[tokio::test]
async fn a_start_with_no_secret_store_is_refused_as_no_token_and_leaves_nothing() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let bare = f.again(false);

    let error = bare
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::NoToken(_)), "{error}");
    f.assert_nothing_left(&bare, project);
}

struct Unlistable;

impl Secrets for Unlistable {
    fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
        Ok(match name {
            GATEWAY => Some("gw-key".to_owned()),
            name => (name == format!("github:{LOGIN}")).then(|| TOKEN.to_owned()),
        })
    }

    fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
        Ok(())
    }

    fn update(
        &self,
        _: &str,
        _: crate::secrets::Edit<'_>,
    ) -> Result<(), crate::secrets::SecretsError> {
        Ok(())
    }
}

const IDLE: &str = "- hook: {event: SessionStart}\n";

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_file_is_on_disk_before_a_reader_sees_the_new_turn() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"all done\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    let terminal = f.terminal_of(id);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn({
        let store = f.store.clone();
        move || {
            let _held = crate::sessions::lock(&store);
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }
    });
    held_rx.recv().unwrap();
    f.terminals
        .input(terminal, bytes::Bytes::from_static(b"\n"))
        .await
        .unwrap();
    until("the turn file", || f.turn_file(id, 1).exists()).await;
    assert_eq!(
        std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
        "all done"
    );
    release_tx.send(()).unwrap();
    holder.join().unwrap();

    f.until_turn(id, 1, 0).await;
    assert_eq!(
        std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
        "all done"
    );
}

#[tokio::test]
async fn a_final_message_of_8000_characters_is_kept_whole_and_a_github_token_in_it_is_hidden() {
    let url = "https://github.com/acme/widgets/pull/123";
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let mut text = format!("FACTORY-DONE: {url} at {sha} with {TOKEN} ");
    while text.len() < 8000 {
        text.push_str("abcdefghi jklmno\npqrst ");
    }
    text.truncate(8000);
    assert_eq!(text.chars().count(), 8000);
    let script = format!(
        "{IDLE}- stop: {{last_assistant_message: {}}}\n- wait_input\n",
        serde_json::Value::from(text.as_str())
    );
    let f = Fx::new(&script).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 0).await;

    let kept = f.sessions.turn_text(id, 1).await.unwrap().message;
    assert_eq!(kept, text.replace(TOKEN, "***"));
    assert!(kept.contains(url) && kept.contains(sha) && !kept.contains(TOKEN));
    let mode = std::fs::metadata(f.turn_file(id, 1))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn the_gateway_key_and_a_live_sessions_token_in_a_final_message_are_hidden() {
    let f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
    let other = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the other session to be idle", || {
        f.state(other) == Some(SessionState::Idle)
    })
    .await;
    let token = crate::sessions::lock(&f.sessions.inner.live)[&other]
        .token
        .clone();
    let message = format!("key {} and token {token} end", f.key);
    std::fs::write(
        f.data.path().join("script.yaml"),
        format!("{IDLE}- stop: {{last_assistant_message: \"{message}\"}}\n- wait_input\n"),
    )
    .unwrap();
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 0).await;

    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        "key *** and token *** end"
    );
}

#[tokio::test]
async fn after_a_restart_the_old_key_and_gh_token_stay_hidden_in_a_brief_and_a_turn_file() {
    let mut f = Fx::new("- wait_input\n").await;
    f.rescript(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"key {} token {TOKEN} end\"}}\n\
             - wait_input\n",
        f.key
    ));
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    let given = f.sessions_dir().join(format!("{id}.given"));
    assert_eq!(
        std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let held = std::fs::read_to_string(&given).unwrap();
    assert!(held.contains(&f.key) && held.contains(TOKEN), "{held}");

    let fresh = Arc::new(Kept::new(MemorySecrets::default()));
    fresh.set(GATEWAY, "gw-key-the-newer-one").unwrap();
    fresh
        .set(&format!("github:{LOGIN}"), "ghp_the_newer_one")
        .unwrap();
    f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
        .await;
    assert!(fresh.hidden().unwrap().contains(&f.key), "held again");
    assert!(fresh.hidden().unwrap().contains(&TOKEN.to_owned()));

    f.type_keys(id, b"\n".to_vec()).await;
    until("the turn", || f.turn_of(id).is_some_and(|t| t.turn >= 1)).await;

    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        "key *** token *** end"
    );
    let said = f.sessions.briefs()[&id].said.clone().unwrap();
    assert!(!said.contains(&f.key) && !said.contains(TOKEN), "{said}");
}

#[tokio::test]
async fn a_session_adopted_with_no_given_file_gets_one_from_the_stores_gateway_key() {
    let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    let given = f.sessions_dir().join(format!("{id}.given"));
    std::fs::remove_file(&given).unwrap();

    let inner = Arc::new(MemorySecrets::default());
    let fresh = Arc::new(Kept::new(inner.clone()));
    fresh.set(GATEWAY, "gw-key-the-store-has-now").unwrap();
    f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
        .await;

    assert_eq!(
        std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let held = std::fs::read_to_string(&given).unwrap();
    assert!(held.contains("gw-key-the-store-has-now"), "{held}");
    inner.set(GATEWAY, "gw-key-after-that").unwrap();
    assert!(
        fresh
            .hidden()
            .unwrap()
            .contains(&"gw-key-the-store-has-now".to_owned())
    );
}

#[tokio::test]
async fn a_given_file_that_cannot_be_read_is_warned_of_by_session_and_never_by_value() {
    let logged = Logged::everywhere();
    let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    let given = f.sessions_dir().join(format!("{id}.given"));
    std::fs::write(&given, "not json, gw-key-in-a-broken-file").unwrap();

    f.restart().await;

    let text = logged.text();
    let warned = text
        .lines()
        .any(|line| line.contains(&id.to_string()) && line.contains("given file"));
    assert!(warned, "{text}");
    assert!(!text.contains("gw-key-in-a-broken-file"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&given).unwrap(),
        "not json, gw-key-in-a-broken-file",
        "left as it was"
    );
}

#[tokio::test]
async fn a_message_is_not_kept_when_there_is_no_secret_store() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"plain words\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.restart_with(false).await;

    f.type_keys(id, b"\n".to_vec()).await;

    f.until_turn(id, 1, 0).await;
    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        crate::secrets::HIDDEN_UNREADABLE
    );
}

#[tokio::test]
async fn a_stop_while_already_idle_still_raises_turn() {
    let f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"first message\"}}\n\
             - stop: {{last_assistant_message: \"second message\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 2, 0).await;

    assert_eq!(f.state(id), Some(SessionState::Idle));
    let text = |n| f.sessions.turn_text(id, n);
    assert_eq!(text(1).await.unwrap().message, "first message");
    assert_eq!(text(2).await.unwrap().message, "second message");
    assert_eq!(text(0).await.unwrap().message, "");
    assert_eq!(text(3).await, None);
    assert_eq!(f.sessions.turn_text(SessionId::random(), 1).await, None);
}

#[tokio::test]
async fn each_prompt_adds_one_to_prompts() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let before = f
        .sessions
        .send_factory(id, Fx::message("go on"), None)
        .await;

    assert_eq!(before, Ok(1));
    f.until_turn(id, 2, 2).await;
    assert!(!f.turn_of(id).unwrap().question);
}

#[tokio::test]
async fn a_permission_prompt_names_the_tool_and_command_its_request_asked_about() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PreToolUse, tool_name: Bash}}\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, agent_type: general-purpose, \
             tool_input: {{command: \"cd $W; rm -rf .factory/warp-run/*\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(
        asked.question.as_deref(),
        Some(
            "Claude needs your permission\n\nTool: Bash\nCommand: cd $W; rm -rf \
                 .factory/warp-run/*\nAsked by: a general-purpose subagent"
        )
    );
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test]
async fn a_permission_prompt_names_its_call_when_the_calls_pre_tool_use_comes_after_the_request() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: PreToolUse, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(
        asked.question.as_deref(),
        Some("Claude needs your permission\n\nTool: Bash\nCommand: rm -rf \"$(cat x)\"")
    );
}

#[tokio::test]
async fn a_refused_permission_request_is_not_named_by_a_question_after_the_next_call() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: PreToolUse, tool_name: Read}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(
        asked.question.as_deref(),
        Some("Claude needs your permission")
    );
}

#[tokio::test]
async fn a_refused_permission_request_is_not_named_by_a_question_after_a_new_prompt() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: UserPromptSubmit, prompt: \"go on\"}}\n\
             - notify: \"Which branch?\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which branch?"));
}

#[tokio::test]
async fn a_refused_permission_request_is_not_named_by_a_question_after_the_turn_ends() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: Stop, last_assistant_message: \"waiting on the agent\", \
             background_tasks: {AGENT_IN_FLIGHT}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 1).await.unwrap();
    assert_eq!(
        asked.question.as_deref(),
        Some("Claude needs your permission")
    );
}

#[tokio::test]
async fn a_permission_prompt_names_its_command_with_the_gateway_key_and_a_token_hidden() {
    let f = Fx::new("- wait_input\n").await;
    f.rescript(&format!(
        "- hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"git push https://x:{TOKEN}@github.com/o/r --key {}\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n",
        f.key
    ));
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let question = f.sessions.turn_text(id, 0).await.unwrap().question.unwrap();
    assert_eq!(
        question,
        "Claude needs your permission\n\nTool: Bash\n\
             Command: git push https://***@github.com/o/r --key ***"
    );
    let file = std::fs::read_to_string(f.sessions_dir().join(id.to_string()).join("question.txt"))
        .unwrap();
    assert!(!file.contains(TOKEN) && !file.contains(&f.key), "{file}");
}

#[tokio::test]
async fn a_permission_request_is_kept_with_the_gateway_key_and_a_token_hidden() {
    let f = Fx::new("- wait_input\n").await;
    f.rescript(&format!(
        "- hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"git push https://x:{TOKEN}@github.com/o/r --key {}\"}}}}\n\
             - wait_input\n",
        f.key
    ));
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    let asked = f.sessions_dir().join(id.to_string()).join("asked.txt");

    until("the asked file", || asked.exists()).await;

    assert_eq!(
        std::fs::read_to_string(&asked).unwrap(),
        "Tool: Bash\nCommand: git push https://***@github.com/o/r --key ***"
    );
}

#[tokio::test]
async fn a_refused_permission_request_asks_nothing_and_names_no_later_question() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - stop: {{last_assistant_message: \"it was refused\"}}\n\
             - wait_prompt\n- notify: \"Which branch?\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;
    assert!(!f.turn_of(id).unwrap().question);
    assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().question, None);
    assert_eq!(f.state(id), Some(SessionState::Idle));

    f.sessions
        .send_factory(id, Fx::message("go on"), None)
        .await
        .unwrap();
    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 1).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which branch?"));
}

#[tokio::test]
async fn a_notification_writes_the_question_and_the_next_prompt_clears_it() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- notify: \"May I delete the repo?\"\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"ok\"}}\n- notify: \"idle for a minute\"\n\
             - stop: {{last_assistant_message: \"again\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;
    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("May I delete the repo?"));
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
    let question = f.sessions_dir().join(id.to_string()).join("question.txt");
    let mode = std::fs::metadata(&question).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    f.type_keys(id, claude::typed_prompt("yes, go ahead")).await;

    f.until_turn(id, 2, 2).await;
    let record = f.turn_of(id).unwrap();
    assert!(!record.question);
    assert_eq!(f.sessions.turn_text(id, 2).await.unwrap().question, None);
    assert!(!question.exists());
}

#[tokio::test]
async fn send_factory_to_a_working_session_is_not_idle() {
    let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the prompt", || {
        f.turn_of(id).is_some_and(|t| t.prompts == 1)
    })
    .await;
    assert_eq!(f.state(id), Some(SessionState::Working));

    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new(format!("never typed {BODY_PATH}"), "body".into()),
            None,
        )
        .await;

    assert_eq!(sent, Err(SendRefused::NotIdle));
    let folder = f.sessions_dir().join(id.to_string());
    assert!(!folder.join("messages").exists());
}

#[tokio::test]
async fn send_factory_to_a_session_that_waits_on_a_question_is_not_idle_and_types_nothing() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- notify: \"May I?\"\n- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the question", || {
        f.state(id) == Some(SessionState::WaitingForYou)
    })
    .await;

    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH}"), "body".into()),
            None,
        )
        .await;

    assert_eq!(sent, Err(SendRefused::NotIdle));
    let folder = f.sessions_dir().join(id.to_string());
    assert!(!folder.join("messages").exists());
    f.type_keys(id, claude::typed_prompt("marker")).await;
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE=")[0], "\"marker\"");
    assert!(!seen.contains("/continue"), "{seen}");
}

#[tokio::test]
async fn a_send_with_only_if_prompts_below_the_count_is_count_rose_and_types_nothing() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let refused = f
        .sessions
        .send_factory(
            id,
            Message::new("refused-line {body}".into(), "refused-body".into()),
            Some(0),
        )
        .await;

    assert_eq!(refused, Err(SendRefused::CountRose { now: 1 }));
    assert!(
        !f.sessions_dir()
            .join(id.to_string())
            .join("messages")
            .exists()
    );
    let sent = f
        .sessions
        .send_factory(id, Fx::message("probe"), Some(1))
        .await;
    assert_eq!(sent, Ok(1));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert!(!seen.contains("refused"), "{seen}");
}

#[tokio::test]
async fn a_first_prompt_typed_and_not_yet_counted_refuses_a_resend_by_count_as_count_rose() {
    let f = Fx::new(&format!(
        "{IDLE}- print: \"\\x1b[?2004h\"\n- wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [serde_json::Value::from(FIRST_LINE).to_string()]
    );
    let live = f.sessions.inner.live(id).unwrap();
    until("the first prompt is typed", || {
        f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
    })
    .await;
    assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

    let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

    assert_eq!(again, Err(SendRefused::CountRose { now: 1 }));
    let probe = f
        .sessions
        .send_factory(id, Fx::message("probe"), None)
        .await;
    assert_eq!(probe, Ok(1));
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [
            serde_json::Value::from(FIRST_LINE).to_string(),
            "\"probe\"".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_first_prompt_whose_typing_got_no_answer_refuses_a_resend_by_count_as_count_rose() {
    let f = Fx::new(&format!(
            "- print: \"\\x1b[?2004h\"\n- wait_input\n{IDLE}- wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.shown(id, |t| t.contains("\x1b[?2004h")).await;
    f.type_keys(id, b"go\n".to_vec()).await;
    let stopped = HolderStopped::of(f.terminal_of(id));
    let live = f.sessions.inner.live(id).unwrap();
    until("the first prompt's typing fails", || {
        f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
    })
    .await;
    drop(stopped);
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [serde_json::Value::from(FIRST_LINE).to_string()]
    );
    assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

    let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

    assert_eq!(again, Err(SendRefused::CountRose { now: 1 }));
    let probe = f
        .sessions
        .send_factory(id, Fx::message("probe"), None)
        .await;
    assert_eq!(probe, Ok(1));
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [
            serde_json::Value::from(FIRST_LINE).to_string(),
            "\"probe\"".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_first_prompt_whose_holder_could_not_be_connected_to_is_typed_by_a_resend_by_count() {
    let f = Fx::new(&format!(
        "- print: \"\\x1b[?2004h\"\n- sleep_ms: 1500\n{IDLE}- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.shown(id, |t| t.contains("\x1b[?2004h")).await;
    let socket = f
        .data
        .path()
        .join("terminals")
        .join(format!("{}.sock", f.terminal_of(id)));
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
    let live = f.sessions.inner.live(id).unwrap();
    until("the first prompt's connection fails", || {
        f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
    })
    .await;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

    let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

    assert_eq!(again, Ok(0));
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [serde_json::Value::from(FIRST_LINE).to_string()]
    );
}

#[tokio::test]
async fn a_lost_line_sent_again_with_the_same_count_is_typed_once_more() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let first = f.sessions.send_factory(id, Fx::message("lost"), None).await;
    let count = first.unwrap();
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"lost\""]);
    assert_eq!(f.state(id), Some(SessionState::Idle));
    let again = f
        .sessions
        .send_factory(id, Fx::message("lost"), Some(count))
        .await;

    assert_eq!(again, Ok(count));
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"lost\"", "\"lost\""]);
}

use crate::test_holder::HolderStopped;

async fn send_unanswered(f: &Fx, id: SessionId, line: &str) -> Result<u64, SendRefused> {
    let stopped = HolderStopped::of(f.terminal_of(id));
    let sent = f.sessions.send_factory(id, Fx::message(line), None).await;
    drop(stopped);
    sent
}

#[tokio::test]
async fn a_send_whose_answer_fails_after_its_line_was_typed_carries_the_count_and_a_resend_is_count_rose()
 {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"b\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let sent = send_unanswered(&f, id, "typed").await;

    let Err(SendRefused::Failed { reason, prompts }) = sent else {
        panic!("not Failed: {sent:?}");
    };
    assert_eq!(prompts, Some(1), "{reason}");
    f.until_turn(id, 2, 2).await;
    let again = f
        .sessions
        .send_factory(id, Fx::message("typed"), prompts)
        .await;
    assert_eq!(again, Err(SendRefused::CountRose { now: 2 }));
    let probe = f
        .sessions
        .send_factory(id, Fx::message("probe"), Some(2))
        .await;
    assert_eq!(probe, Ok(2));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert_eq!(
        all_values(&seen, "PROMPT=")
            .iter()
            .filter(|p| *p == "\"typed\"")
            .count(),
        1,
        "{seen}"
    );
}

#[tokio::test]
async fn a_send_whose_answer_fails_and_whose_line_never_became_a_prompt_is_typed_once_more() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    let sent = send_unanswered(&f, id, "lost").await;

    let Err(SendRefused::Failed { reason, prompts }) = sent else {
        panic!("not Failed: {sent:?}");
    };
    assert_eq!(prompts, Some(1), "{reason}");
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"lost\""]);
    assert_eq!(f.state(id), Some(SessionState::Idle));
    let again = f
        .sessions
        .send_factory(id, Fx::message("lost"), prompts)
        .await;
    assert_eq!(again, Ok(1));
    let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"lost\"", "\"lost\""]);
}

#[tokio::test]
async fn a_send_whose_count_cannot_be_read_fails_with_no_count_and_types_nothing() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.restart_failing_turn_reads(1000).await;

    let sent = f
        .sessions
        .send_factory(id, Fx::message("unread"), None)
        .await;

    let Err(SendRefused::Failed { reason, prompts }) = sent else {
        panic!("not Failed: {sent:?}");
    };
    assert_eq!(prompts, None, "{reason}");
    f.store.lock().unwrap().fail(Op::SessionTurn, 0);
    let probe = f
        .sessions
        .send_factory(id, Fx::message("probe"), Some(1))
        .await;
    assert_eq!(probe, Ok(1));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert!(!seen.contains("unread"), "{seen}");
}

#[tokio::test]
async fn a_body_that_cannot_be_written_fails_with_the_count_and_types_nothing() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    std::fs::write(f.sessions_dir().join(id.to_string()).join("messages"), "").unwrap();

    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new("unwritten {body}".into(), "the body".into()),
            None,
        )
        .await;

    let Err(SendRefused::Failed { reason, prompts }) = sent else {
        panic!("not Failed: {sent:?}");
    };
    assert_eq!(prompts, Some(1), "{reason}");
    let probe = f
        .sessions
        .send_factory(id, Fx::message("probe"), Some(1))
        .await;
    assert_eq!(probe, Ok(1));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert!(!seen.contains("unwritten"), "{seen}");
}

#[tokio::test]
async fn after_a_restart_turn_and_prompts_carry_on() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    f.restart().await;

    let before = f
        .sessions
        .send_factory(id, Fx::message("after the restart"), None)
        .await;
    assert_eq!(before, Ok(1));
    f.until_turn(id, 2, 2).await;
    assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().message, "one");
    assert_eq!(f.sessions.turn_text(id, 2).await.unwrap().message, "two");
}

#[tokio::test]
async fn a_session_taken_up_before_it_started_refuses_a_send_until_it_takes_input() {
    let mut f = Fx::new(&format!(
        "- wait_input\n{IDLE}- wait_input\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"a\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    assert_eq!(f.state(id), Some(SessionState::Starting));

    f.restart().await;
    f.type_keys(id, b"start\n".to_vec()).await;
    until("the session starts", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    refuses_a_send_until_its_box_takes_keys(&f, id).await;
}

#[tokio::test]
async fn a_session_taken_up_idle_before_its_first_prompt_refuses_a_send_until_it_takes_input() {
    taken_up_idle_before_its_first_prompt(false).await;
}

#[tokio::test]
async fn a_session_taken_up_idle_while_its_count_is_busy_still_waits_for_its_input_box() {
    taken_up_idle_before_its_first_prompt(true).await;
}

async fn taken_up_idle_before_its_first_prompt(busy: bool) {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_input\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"a\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session starts", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    f.restart_failing_turn_reads(if busy { 1000 } else { 0 })
        .await;
    if busy {
        let unread = f.sessions.send_factory(id, f.line(), Some(0)).await;
        assert!(
            matches!(unread, Err(SendRefused::Failed { prompts: None, .. })),
            "{unread:?}"
        );
        f.store.lock().unwrap().fail(Op::SessionTurn, 0);
    }
    refuses_a_send_until_its_box_takes_keys(&f, id).await;
}

async fn refuses_a_send_until_its_box_takes_keys(f: &Fx, id: SessionId) {
    let early = f.sessions.send_factory(id, f.line(), Some(0)).await;

    assert_eq!(early, Err(SendRefused::NotIdle));
    f.type_keys(id, b"box\n".to_vec()).await;
    let live = f.sessions.inner.live(id).unwrap();
    until("the input box takes keys", || {
        !live.first_pending.load(Ordering::Acquire)
    })
    .await;
    let sent = f.sessions.send_factory(id, f.line(), Some(0)).await;
    assert_eq!(sent, Ok(0));
    f.until_turn(id, 1, 1).await;
    let seen = f.shown(id, |t| !all_values(t, "PROMPT=").is_empty()).await;
    assert_eq!(
        all_values(&seen, "PROMPT="),
        [serde_json::Value::from(FIRST_LINE).to_string()]
    );
}

#[tokio::test]
async fn a_session_taken_up_with_its_box_drawn_before_it_started_takes_a_send_after_the_grace() {
    let mut f = Fx::new(&format!(
        "- print: \"\\x1b[?2004h\"\n- wait_input\n{IDLE}- wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.shown(id, |t| t.contains("\x1b[?2004h")).await;

    f.restart().await;
    f.type_keys(id, b"start\n".to_vec()).await;
    let live = f.sessions.inner.live(id).unwrap();
    until("the grace after the start runs out", || {
        f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
    })
    .await;
    let sent = f.sessions.send_factory(id, f.line(), Some(0)).await;

    assert_eq!(sent, Ok(0));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        [serde_json::Value::from(FIRST_LINE).to_string()]
    );
}

#[test]
fn a_body_path_is_typed_as_it_is_unless_it_holds_a_space_or_a_quote() {
    let line = "/factory-build acme/widgets#7 {body}";
    assert_eq!(
        with_body_path(line, Path::new("/home/a/.local/share/foundry/m.md")),
        "/factory-build acme/widgets#7 /home/a/.local/share/foundry/m.md"
    );
    assert_eq!(
        with_body_path(line, Path::new("/a b/m.md")),
        "/factory-build acme/widgets#7 '/a b/m.md'"
    );
    assert_eq!(
        with_body_path(line, Path::new("/a\tb/m.md")),
        "/factory-build acme/widgets#7 '/a\tb/m.md'"
    );
    assert_eq!(
        with_body_path(line, Path::new("/it's/m.md")),
        "/factory-build acme/widgets#7 '/it'\\''s/m.md'"
    );
    assert_eq!(
        with_body_path(line, Path::new("/say\"hi\"/m.md")),
        "/factory-build acme/widgets#7 '/say\"hi\"/m.md'"
    );
}

fn unquoted(quoted: &str) -> String {
    let inner = quoted
        .strip_prefix('\'')
        .and_then(|q| q.strip_suffix('\''))
        .unwrap_or_else(|| panic!("not quoted: {quoted}"));
    inner.replace("'\\''", "'")
}

#[tokio::test]
async fn a_body_in_a_data_dir_with_a_space_and_a_quote_is_named_by_one_quoted_word() {
    let f = Fx::with_prefix(
        &format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
                 - wait_line: \"\"\n- wait_input\n"
        ),
        "f s'q ",
    )
    .await;
    let first = Message::new(
        format!("/factory-build acme/widgets#7 {BODY_PATH}"),
        "the first rules".into(),
    );
    let id = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(ProjectId::random()),
            first,
        )
        .await
        .unwrap();
    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    let path = unquoted(
        typed
            .strip_prefix("/factory-build acme/widgets#7 ")
            .unwrap(),
    );
    assert!(path.contains(" s'q "), "{typed}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "the first rules");
    f.until_turn(id, 1, 1).await;

    f.sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH} now"), "more rules".into()),
            None,
        )
        .await
        .unwrap();

    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
    let path = line
        .strip_prefix("/continue ")
        .and_then(|l| l.strip_suffix(" now"))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(unquoted(path)).unwrap(),
        "more rules"
    );
}

#[tokio::test]
async fn the_body_file_is_private_and_outside_the_worktree() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let first = Message::new(
        format!("/factory-build acme/widgets#7 {BODY_PATH}"),
        "the first rules".into(),
    );
    let id = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(ProjectId::random()),
            first,
        )
        .await
        .unwrap();
    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    assert!(
        typed.starts_with("/factory-build acme/widgets#7 /"),
        "{typed}"
    );
    f.assert_body_file(id, &typed, "the first rules");
    f.until_turn(id, 1, 1).await;

    let before = f
        .sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH}"), "more rules".into()),
            None,
        )
        .await;

    assert_eq!(before, Ok(1));
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
    assert!(line.starts_with("/continue /"), "{line}");
    f.assert_body_file(id, &line, "more rules");
}

#[tokio::test]
async fn send_factory_to_a_p1_session_or_an_unknown_one_is_no_such_session() {
    let f = Fx::new("- wait_input\n").await;
    let p1 = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();

    for id in [p1, SessionId::random()] {
        let sent = f
            .sessions
            .send_factory(id, Fx::message("hello"), None)
            .await;
        assert_eq!(sent, Err(SendRefused::NoSuchSession));
    }
}

#[tokio::test]
async fn a_factory_sessions_files_go_when_its_workspace_is_archived() {
    let f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
    ))
    .await;
    let project = ProjectId::random();
    let (archived, kept, live) = (
        WorkspaceId::random(),
        WorkspaceId::random(),
        WorkspaceId::random(),
    );
    let gone = f.start_factory(archived, project).await;
    let stays = f.start_factory(kept, project).await;
    let running = f.start_factory(live, project).await;
    for id in [gone, stays, running] {
        f.until_turn(id, 1, 0).await;
    }
    for workspace in [archived, kept] {
        f.sessions.end_factory(workspace).await.unwrap();
    }
    for id in [gone, stays] {
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
    }
    f.archive(kept, project, false);
    f.archive(live, project, true);
    let folder = |id: SessionId| f.sessions_dir().join(id.to_string());
    assert!(folder(gone).exists());
    assert!(f.sessions.turn_text(gone, 1).await.is_some());

    f.archive(archived, project, true);

    until("the folder to go", || !folder(gone).exists()).await;
    tokio::time::sleep(SWEEP_EVERY * 2).await;
    assert!(folder(stays).exists());
    assert!(folder(running).exists());
    assert_eq!(f.sessions.is_factory(gone), Some(project));
    assert_eq!(f.sessions.turn_text(gone, 1).await, None);
}

#[tokio::test]
async fn a_workspace_archived_after_a_restart_still_clears_the_folder_of_an_ended_session() {
    let mut f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
    ))
    .await;
    let project = ProjectId::random();
    let (before, after, kept) = (
        WorkspaceId::random(),
        WorkspaceId::random(),
        WorkspaceId::random(),
    );
    let gone_before = f.start_factory(before, project).await;
    let gone_after = f.start_factory(after, project).await;
    let stays = f.start_factory(kept, project).await;
    for workspace in [before, after, kept] {
        f.sessions.end_factory(workspace).await.unwrap();
    }
    for id in [gone_before, gone_after, stays] {
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
    }
    f.archive(before, project, true);
    f.restart().await;

    f.archive(after, project, true);

    let folder = |id: SessionId| f.sessions_dir().join(id.to_string());
    until("the folders to go", || {
        !folder(gone_before).exists() && !folder(gone_after).exists()
    })
    .await;
    tokio::time::sleep(SWEEP_EVERY * 2).await;
    assert!(folder(stays).exists());
    assert_eq!(f.sessions.is_factory(gone_after), Some(project));
}

#[tokio::test]
async fn a_stop_whose_record_cannot_be_written_once_gives_turn_one_not_two() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"the message\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.fail_turn_writes(1);

    f.type_keys(id, b"\n".to_vec()).await;

    f.until_turn(id, 1, 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.turn_of(id).unwrap().turn, 1);
    assert_eq!(
        std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
        "the message"
    );
    assert!(!f.turn_file(id, 2).exists());
}

#[tokio::test]
async fn a_prompt_whose_record_cannot_be_written_once_adds_exactly_one() {
    let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
    f.fail_turn_writes(1);
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the prompt", || {
        f.turn_of(id).is_some_and(|t| t.prompts == 1)
    })
    .await;

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.turn_of(id).unwrap().prompts, 1);
}

#[tokio::test]
async fn a_notification_whose_record_cannot_be_written_once_still_ends_with_the_question() {
    let f = Fx::new("- notify: \"May I?\"\n- wait_input\n").await;
    f.fail_turn_writes(1);
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("May I?"));
    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
}

#[tokio::test]
async fn a_record_that_cannot_be_written_past_the_hooks_time_is_stored_by_the_sweeper() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"late\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.fail_turn_writes(8);

    f.type_keys(id, b"\n".to_vec()).await;

    f.until_turn(id, 1, 0).await;
    assert_eq!(std::fs::read_to_string(f.turn_file(id, 1)).unwrap(), "late");
}

#[tokio::test]
async fn a_notification_while_the_session_is_starting_sets_the_question() {
    let f = Fx::new("- notify: \"Trust this folder?\"\n- wait_input\n").await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Trust this folder?"));
}

#[tokio::test]
async fn a_question_holding_the_gateway_key_and_a_token_is_kept_with_both_hidden() {
    let f = Fx::new("- wait_input\n").await;
    f.rescript(&format!(
        "- notify: \"key {} token {TOKEN} end\"\n- wait_input\n",
        f.key
    ));
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    let question = f.sessions.turn_text(id, 0).await.unwrap().question.unwrap();
    assert_eq!(question, "key *** token *** end");
    let file = std::fs::read_to_string(f.sessions_dir().join(id.to_string()).join("question.txt"))
        .unwrap();
    assert!(!file.contains(TOKEN) && !file.contains(&f.key));
}

#[tokio::test]
async fn a_body_holding_a_token_and_the_gateway_key_is_written_with_both_hidden() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let body = format!("key {} token {TOKEN} end", f.key);
    let id = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(ProjectId::random()),
            Message::new(format!("/factory-build {BODY_PATH}"), body.clone()),
        )
        .await
        .unwrap();
    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    f.assert_body_file(id, &typed, "key *** token *** end");
    f.until_turn(id, 1, 1).await;

    f.sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH}"), body),
            None,
        )
        .await
        .unwrap();

    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
    f.assert_body_file(id, &line, "key *** token *** end");
}

#[tokio::test]
async fn a_body_whose_line_names_no_file_is_refused_and_nothing_is_written_or_typed() {
    let f = Fx::new(&format!("{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n- wait_line: \"\"\n- wait_input\n")).await;
    let project = ProjectId::random();
    let refused = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            Message::new("/factory-build no placeholder".into(), "body".into()),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SessionError::BodyWithoutPath),
        "{refused}"
    );
    f.assert_nothing_left(&f.sessions, project);

    let id = f.start_factory(WorkspaceId::random(), project).await;
    f.until_turn(id, 1, 1).await;
    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new("no placeholder".into(), "body".into()),
            None,
        )
        .await;

    assert_eq!(sent, Err(SendRefused::BodyWithoutPath));
    assert!(
        !f.sessions_dir()
            .join(id.to_string())
            .join("messages")
            .exists()
    );
}

#[tokio::test]
async fn a_send_before_the_first_message_is_typed_is_not_idle_and_types_nothing() {
    let f = Fx::new(&format!("{IDLE}- wait_line: \"\"\n")).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    let sent = f
        .sessions
        .send_factory(id, Fx::message("too soon"), None)
        .await;

    assert_eq!(sent, Err(SendRefused::NotIdle));
    f.type_keys(id, claude::typed_prompt("marker")).await;
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE=")[0], "\"marker\"");
    assert!(!seen.contains("too soon"), "{seen}");
}

#[tokio::test]
async fn wait_line_with_an_argument_skips_lines_that_do_not_start_with_it() {
    let f = Fx::new(
            "- print: \"LISTENING\"\n- wait_line: \"/factory-build\"\n- print: \"MATCHED\"\n- wait_input\n",
        )
        .await;
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    f.shown(id, |t| !all_values(t, "LISTENING").is_empty())
        .await;

    f.type_keys(id, claude::typed_prompt("something else"))
        .await;
    f.type_keys(id, claude::typed_prompt("/factory-build x"))
        .await;

    let seen = f.shown(id, |t| !all_values(t, "MATCHED").is_empty()).await;
    assert_eq!(
        all_values(&seen, "LINE="),
        ["\"something else\"", "\"/factory-build x\""]
    );
    let second = seen.find("LINE=\"/factory-build x\"").unwrap();
    assert!(seen.find("MATCHED").unwrap() > second, "{seen}");
}

#[tokio::test]
async fn a_record_that_cannot_be_written_when_the_session_exits_is_still_stored() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"last words\"}}\n- exit: 0\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.fail_turn_writes(6);

    f.type_keys(id, b"\n".to_vec()).await;

    until("the session to end", || {
        matches!(
            f.state(id),
            Some(SessionState::Finished | SessionState::Failed)
        )
    })
    .await;
    f.until_turn(id, 1, 0).await;
}

#[tokio::test]
async fn records_that_could_not_be_written_are_stored_after_a_restart_and_the_next_turn_carries_on()
{
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"three\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.fail_turn_writes(1000);

    f.sessions
        .send_factory(id, Fx::message("go on"), None)
        .await
        .unwrap();

    until("turn 2 on disk", || f.turn_file(id, 2).exists()).await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    assert_eq!(f.turn_of(id).unwrap().turn, 1);

    f.restart().await;

    f.until_turn(id, 2, 2).await;
    let before = f
        .sessions
        .send_factory(id, Fx::message("and again"), None)
        .await;
    assert_eq!(before, Ok(2));
    f.until_turn(id, 3, 3).await;
    assert_eq!(f.sessions.turn_text(id, 3).await.unwrap().message, "three");
}

#[tokio::test]
async fn a_second_notification_while_the_session_waits_leaves_the_first_question() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n\
             - notify: \"Claude is waiting for your input\"\n\
             - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;

    assert!(f.turn_of(id).unwrap().question);
    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which branch?"));
}

const DONE: &str = "built it\nFACTORY-DONE: https://github.com/o/r/pull/1";

#[tokio::test]
async fn the_idle_notice_while_the_session_works_asks_nothing_and_the_turn_ends_done() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- hook: {{event: PreToolUse, tool_name: Bash}}\n\
             - notify: \"Claude is waiting for your input\"\n\
             - hook: {{event: PostToolUse, tool_name: Bash}}\n\
             - stop: {{last_assistant_message: {DONE:?}}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;

    assert!(!f.turn_of(id).unwrap().question);
    let ended = f.sessions.turn_text(id, 1).await.unwrap();
    assert_eq!(ended.question, None);
    assert!(
        ended
            .message
            .ends_with("FACTORY-DONE: https://github.com/o/r/pull/1")
    );
    assert_eq!(f.state(id), Some(SessionState::Idle));
    let question = f.sessions_dir().join(id.to_string()).join("question.txt");
    assert!(!question.exists());
}

#[tokio::test]
async fn an_idle_notice_is_known_by_its_kind_whatever_its_words() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: Notification, notification_type: idle_prompt, message: \"Idle.\"}}\n\
             - stop: {{last_assistant_message: {DONE:?}}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;

    assert!(!f.turn_of(id).unwrap().question);
    assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().question, None);
}

#[tokio::test]
async fn a_notification_that_asks_while_the_session_works_still_waits_with_its_question() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

    assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which branch?"));
}

const AGENT_IN_FLIGHT: &str =
    "[{id: a1, type: subagent, status: running, agent_type: general-purpose}]";

#[tokio::test]
async fn a_turn_that_ends_while_its_own_background_work_runs_leaves_the_session_working() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: Stop, last_assistant_message: \"The worker is still running.\", \
             background_tasks: {AGENT_IN_FLIGHT}}}\n\
             - wait_line: \"\"\n\
             - hook: {{event: UserPromptSubmit, prompt: \"<task-notification>\"}}\n\
             - hook: {{event: Stop, last_assistant_message: {DONE:?}, background_tasks: []}}\n\
             - wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;

    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        "The worker is still running."
    );
    assert!(!f.turn_of(id).unwrap().question);
    assert_eq!(f.state(id), Some(SessionState::Working));
    let sent = f
        .sessions
        .send_factory(id, Fx::message("end with a result line"), None)
        .await;
    assert_eq!(sent, Err(SendRefused::NotIdle));

    f.type_keys(id, claude::typed_prompt("marker")).await;

    f.until_turn(id, 2, 2).await;
    assert_eq!(f.state(id), Some(SessionState::Idle));
    let ended = f.sessions.turn_text(id, 2).await.unwrap();
    assert!(
        ended
            .message
            .ends_with("FACTORY-DONE: https://github.com/o/r/pull/1")
    );
}

#[tokio::test]
async fn a_turn_that_ends_on_its_result_line_with_background_work_running_is_idle() {
    for last in [DONE, "Nothing to build.\nFACTORY-STOP: needs-info"] {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
                 - hook: {{event: Stop, last_assistant_message: {last:?}, \
                 background_tasks: {AGENT_IN_FLIGHT}}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert_eq!(f.state(id), Some(SessionState::Idle), "{last}");
    }
}

#[tokio::test]
async fn a_turn_that_ends_with_only_a_background_shell_running_is_idle() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n\
             - hook: {{event: Stop, last_assistant_message: \"The server is up on :3000.\", \
             background_tasks: [{{id: b1, type: shell, status: running, command: npm run dev}}]}}\n\
             - wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;

    assert_eq!(f.state(id), Some(SessionState::Idle));
}

#[tokio::test]
async fn a_second_question_while_the_session_waits_leaves_the_first_question() {
    let f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n\
             - notify: \"Claude needs your permission to use Bash\"\n\
             - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 1).await;

    assert!(f.turn_of(id).unwrap().question);
    let asked = f.sessions.turn_text(id, 0).await.unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which branch?"));
}

#[tokio::test]
async fn a_body_is_not_written_or_typed_when_the_secret_store_cannot_be_read() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.restart_using(Some(Arc::new(Unlistable))).await;

    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH}"), "the rules".into()),
            None,
        )
        .await;

    assert_eq!(sent, Err(SendRefused::SecretsUnreadable));
    assert!(
        !f.sessions_dir()
            .join(id.to_string())
            .join("messages")
            .exists()
    );
    f.sessions
        .send_factory(id, Fx::message("probe"), None)
        .await
        .unwrap();
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert!(!seen.contains("/continue"), "{seen}");
}

#[tokio::test]
async fn a_start_with_a_body_fails_and_leaves_nothing_when_the_secret_store_cannot_be_read() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let sessions = f.again_using(Some(Arc::new(Unlistable)));

    let error = sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            Message::new(format!("/factory-build {BODY_PATH}"), "rules".into()),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::SecretsUnreadable), "{error}");
    f.assert_nothing_left(&sessions, project);
}

async fn ended_with_a_record_behind(
    f: &mut Fx,
    workspace: WorkspaceId,
    archive: bool,
    reads: usize,
) -> SessionId {
    let project = ProjectId::random();
    let id = f.start_factory(workspace, project).await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.fail_turn_writes(1000);
    f.type_keys(id, b"\n".to_vec()).await;
    until("the session to end", || {
        matches!(
            f.state(id),
            Some(SessionState::Finished | SessionState::Failed)
        )
    })
    .await;
    assert!(f.turn_file(id, 1).exists());
    assert_eq!(f.turn_of(id), None);
    if archive {
        f.archive(workspace, project, true);
    }
    f.restart_failing_turn_reads(reads).await;
    id
}

const STOPS_THEN_EXITS: &str = "- hook: {event: SessionStart}\n- wait_input\n- stop: {last_assistant_message: \"last\"}\n- exit: 0\n";

#[tokio::test]
async fn a_record_behind_whose_first_read_after_a_restart_fails_is_still_stored() {
    let mut f = Fx::new(STOPS_THEN_EXITS).await;

    let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), false, 1).await;

    f.until_turn(id, 1, 0).await;
}

#[tokio::test]
async fn the_folder_of_an_archived_workspace_stays_until_its_record_is_stored() {
    let mut f = Fx::new(STOPS_THEN_EXITS).await;

    let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), true, 2).await;

    let folder = f.sessions_dir().join(id.to_string());
    until("the folder to go", || !folder.exists()).await;
    assert_eq!(f.turn_of(id).map(|t| t.turn), Some(1));
}

#[tokio::test]
async fn prompt_and_question_records_that_failed_are_stored_after_a_restart_and_a_send_sees_the_count()
 {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- notify: \"Which?\"\n- wait_input\n\
             - stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.fail_turn_writes(1000);
    f.sessions
        .send_factory(id, Fx::message("go on"), None)
        .await
        .unwrap();
    until("the question", || {
        f.state(id) == Some(SessionState::WaitingForYou)
    })
    .await;
    assert_eq!(f.turn_of(id).unwrap().prompts, 1);

    f.restart().await;

    until("the record to catch up", || {
        f.turn_of(id).is_some_and(|t| t.prompts == 2 && t.question)
    })
    .await;
    f.type_keys(id, b"\n".to_vec()).await;
    f.until_turn(id, 2, 2).await;
    assert!(f.turn_of(id).unwrap().question);
    let sent = f
        .sessions
        .send_factory(id, Fx::message("late"), Some(1))
        .await;
    assert_eq!(sent, Err(SendRefused::CountRose { now: 2 }));
}

#[tokio::test]
async fn a_tally_that_cannot_be_read_is_warned_of_once_in_a_row_not_at_every_look() {
    let mut f = Fx::new(STOPS_THEN_EXITS).await;
    let logs = Logged::everywhere();

    let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), false, 1000).await;
    tokio::time::sleep(SWEEP_EVERY * 3 + Duration::from_secs(1)).await;

    let warned = logs
        .warnings()
        .into_iter()
        .filter(|line| line.contains("counts were not read") && line.contains(&id.to_string()))
        .count();
    assert_eq!(warned, 2, "{:?}", logs.warnings());
}

#[tokio::test]
async fn a_prompt_whose_record_failed_is_stored_after_a_restart_with_no_further_hook() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.fail_turn_writes(1000);
    f.sessions
        .send_factory(id, Fx::message("go on"), None)
        .await
        .unwrap();
    let counts = f.sessions_dir().join(id.to_string()).join("counts");
    until("the counts file to say prompts 2", || {
        std::fs::read_to_string(&counts).is_ok_and(|text| text == "1 2 0")
    })
    .await;
    until("the session to be working", || {
        f.state(id) == Some(SessionState::Working)
    })
    .await;
    assert_eq!(f.turn_of(id).unwrap().prompts, 1);

    f.restart().await;

    until("the record to catch up", || {
        f.turn_of(id).is_some_and(|t| t.prompts == 2)
    })
    .await;
    let sent = f
        .sessions
        .send_factory(id, Fx::message("late"), Some(1))
        .await;
    assert!(
        matches!(
            sent,
            Err(SendRefused::CountRose { .. } | SendRefused::NotIdle)
        ),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_folder_goes_once_a_look_at_the_workspaces_that_failed_is_tried_again() {
    let f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
    ))
    .await;
    let project = ProjectId::random();
    let (archived, kept, live) = (
        WorkspaceId::random(),
        WorkspaceId::random(),
        WorkspaceId::random(),
    );
    let gone = f.start_factory(archived, project).await;
    let stays = f.start_factory(kept, project).await;
    let running = f.start_factory(live, project).await;
    for id in [gone, stays, running] {
        f.until_turn(id, 1, 0).await;
    }
    for workspace in [archived, kept] {
        f.sessions.end_factory(workspace).await.unwrap();
    }
    for id in [gone, stays] {
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
    }
    f.store.lock().unwrap().fail(Op::Workspace, 9);
    f.archive(kept, project, false);
    f.archive(live, project, true);
    f.archive(archived, project, true);
    let folder = |id: SessionId| f.sessions_dir().join(id.to_string());

    until("the folder to go", || !folder(gone).exists()).await;

    assert_eq!(f.store.lock().unwrap().failing(Op::Workspace), 0);
    tokio::time::sleep(SWEEP_EVERY * 2).await;
    assert!(folder(stays).exists());
    assert!(folder(running).exists());
}

#[tokio::test]
async fn a_body_is_not_written_or_typed_when_there_is_no_secret_store() {
    let mut f = Fx::new(&format!(
        "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
    ))
    .await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    f.until_turn(id, 1, 1).await;
    f.restart_with(false).await;

    let sent = f
        .sessions
        .send_factory(
            id,
            Message::new(format!("/continue {BODY_PATH}"), "the rules".into()),
            None,
        )
        .await;

    assert_eq!(sent, Err(SendRefused::SecretsUnreadable));
    assert!(
        !f.sessions_dir()
            .join(id.to_string())
            .join("messages")
            .exists()
    );
    f.sessions
        .send_factory(id, Fx::message("probe"), None)
        .await
        .unwrap();
    let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
    assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
    assert!(!seen.contains("/continue"), "{seen}");
}

#[tokio::test]
async fn the_folder_of_an_ended_session_stays_while_its_tally_is_in_memory_and_behind() {
    let f = Fx::new(STOPS_THEN_EXITS).await;
    let project = ProjectId::random();
    let workspace = WorkspaceId::random();
    let id = f.start_factory(workspace, project).await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    f.fail_turn_writes(1_000_000);
    f.type_keys(id, b"\n".to_vec()).await;
    until("the session to end", || {
        matches!(
            f.state(id),
            Some(SessionState::Finished | SessionState::Failed)
        )
    })
    .await;
    assert_eq!(f.turn_of(id), None);
    let folder = f.sessions_dir().join(id.to_string());

    f.archive(workspace, project, true);

    tokio::time::sleep(SWEEP_EVERY * 3 + Duration::from_secs(1)).await;
    assert!(folder.exists());
    assert_eq!(f.turn_of(id), None);
    f.fail_turn_writes(0);
    f.until_turn(id, 1, 0).await;
    until("the folder to go", || !folder.exists()).await;
}

#[tokio::test]
async fn a_p1_sessions_stop_writes_no_turn_file_and_no_factory_record() {
    let f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"p1 done\"}}\n\
             - hook: {{event: UserPromptSubmit}}\n- wait_input\n"
    ))
    .await;
    std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();

    until("the later hook", || {
        f.state(id) == Some(SessionState::Working)
    })
    .await;

    assert!(!f.sessions_dir().join(id.to_string()).exists());
    assert_eq!(f.turn_of(id), None);
    assert_eq!(f.sessions.turn_text(id, 1).await, None);
    let store = f.store.lock().unwrap();
    assert!(store.factory_since(f.me, 0, 100).unwrap().is_empty());
}

#[tokio::test]
async fn after_adopt_a_factory_session_is_still_one_and_a_p1_session_is_not() {
    let mut f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let id = f.start_factory(WorkspaceId::random(), project).await;
    let p1 = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();
    let junk = SessionId::random();
    let junk_dir = f.sessions_dir().join(junk.to_string());
    std::fs::create_dir_all(&junk_dir).unwrap();
    std::fs::write(junk_dir.join("factory"), "not a project").unwrap();

    let again = f.again(true);
    drop(std::mem::replace(&mut f.sessions, again));
    f.sessions.adopt().await;

    assert_eq!(f.sessions.is_factory(id), Some(project));
    assert_eq!(f.sessions.factory_sessions(project), [id]);
    assert_eq!(f.sessions.is_factory(p1), None);
    assert_eq!(f.sessions.is_factory(junk), None);
}

#[tokio::test]
async fn end_factory_ends_only_factory_sessions_of_that_workspace() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let (a, b) = (WorkspaceId::random(), WorkspaceId::random());
    let in_a = f.start_factory(a, project).await;
    let in_b = f.start_factory(b, project).await;
    let p1_in_a = f.sessions.start(a, f.worktree.path(), MODEL).await.unwrap();

    f.sessions.end_factory(a).await.unwrap();

    until("the factory session of A to end", || {
        matches!(
            f.state(in_a),
            Some(SessionState::Finished | SessionState::Failed)
        )
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for other in [in_b, p1_in_a] {
        assert!(
            !matches!(
                f.state(other),
                Some(SessionState::Finished | SessionState::Failed)
            ),
            "{other} ended: {:?}",
            f.state(other)
        );
    }
    assert_eq!(f.sessions.factory_sessions(project), [in_b]);
    assert_eq!(f.sessions.is_factory(in_a), Some(project));
    f.sessions.end_factory(a).await.unwrap();
    f.sessions.end_factory(WorkspaceId::random()).await.unwrap();
}

#[test]
fn every_variable_factory_env_gives_is_one_the_test_binaries_drop() {
    let data = tempfile::tempdir().unwrap();
    let secrets = MemorySecrets::default();
    secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
    let own = data.path().join("own");
    let env = factory_env(&secrets, LOGIN, data.path(), &own, &Identities::default()).unwrap();
    assert!(
        env.iter().any(|(name, _)| name == "GH_TOKEN"),
        "{:?}",
        names(&env)
    );
    let cached = local_env(data.path(), &data.path().join("own"));
    let kept: Vec<&str> = names(&env)
        .into_iter()
        .filter(|name| *name != "GH_CONFIG_DIR" && !cached.iter().any(|(own, _)| own == name))
        .filter(|name| !crate::test_env::carried(std::ffi::OsStr::new(name)))
        .collect();
    assert!(kept.is_empty(), "the test binaries keep {kept:?}");

    fn names(env: &[(String, String)]) -> Vec<&str> {
        env.iter().map(|(name, _)| name.as_str()).collect()
    }
}

#[tokio::test]
async fn a_p1_start_has_no_factory_flag_key_token_or_folder() {
    let f = Fx::new("- print_env: GH_TOKEN\n- wait_input\n").await;

    std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();
    let id = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();

    let seen = f
        .shown(id, |t| {
            value(t, "GH_TOKEN=").is_some() || t.lines().any(|l| l.trim_end() == "GH_TOKEN unset")
        })
        .await;
    let args = args(&seen);
    assert!(args.contains(&"--model".to_string()), "{args:?}");
    let factory_flags: Vec<String> = claude::local_factory_args("high")
        .into_iter()
        .filter(|a| a.starts_with("--") && a != "--dangerously-skip-permissions")
        .collect();
    assert!(!args.iter().any(|a| factory_flags.contains(a)), "{args:?}");
    let unasked = args
        .iter()
        .filter(|a| *a == "--dangerously-skip-permissions");
    assert_eq!(unasked.count(), 1, "{args:?}");
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
    assert_eq!(settings["enableAllProjectMcpServers"], true, "{settings}");
    assert_eq!(
        settings["attribution"],
        serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
        "{settings}"
    );
    assert!(
        value(&seen, "ASKPASS=").is_none_or(|a| a.is_empty()),
        "{seen}"
    );
    assert_ne!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
    assert!(!f.sessions_dir().join(id.to_string()).exists());
    assert_eq!(f.sessions.is_factory(id), None);
}

#[tokio::test]
async fn a_start_that_fails_after_its_folder_is_written_removes_the_folder_too() {
    let logged = Logged::everywhere();
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    std::fs::write(&f.config.claude_json, "not json").unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::ClaudeState { .. }), "{error}");
    assert!(!format!("{error} {error:?}").contains(TOKEN));
    assert!(!logged.text().contains(TOKEN));
    f.assert_nothing_left(&f.sessions, project);
    assert_eq!(f.sessions.is_factory(SessionId::random()), None);
}

fn hold_trust(f: &Fx) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let inner = f.sessions.inner.clone();
    let holder = std::thread::spawn(move || {
        let _held = crate::sessions::lock(&inner.trust);
        held_tx.send(()).unwrap();
        let _ = release_rx.recv();
    });
    held_rx.recv().unwrap();
    (release_tx, holder)
}

fn settings_files(f: &Fx) -> usize {
    std::fs::read_dir(f.sessions_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_that_comes_while_a_start_waits_for_the_trust_lock_wins() {
    let f = Arc::new(Fx::new("- wait_input\n").await);
    let project = ProjectId::random();
    let w = WorkspaceId::random();
    let (release, holder) = hold_trust(&f);
    let start = tokio::spawn({
        let f = f.clone();
        async move {
            f.sessions
                .start_factory(w, f.worktree.path(), f.start_for(project), f.line())
                .await
        }
    });
    until("the start's settings file", || settings_files(&f) == 1).await;

    f.sessions.end_factory(w).await.unwrap();
    release.send(()).unwrap();
    holder.join().unwrap();

    let result = start.await.unwrap();
    assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
    f.assert_nothing_left(&f.sessions, project);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_for_one_workspace_leaves_a_start_for_another_alone() {
    let f = Arc::new(Fx::new("- wait_input\n").await);
    let project = ProjectId::random();
    let (w, other) = (WorkspaceId::random(), WorkspaceId::random());
    let (release, holder) = hold_trust(&f);
    let starts = [w, other].map(|workspace| {
        tokio::spawn({
            let f = f.clone();
            async move {
                f.sessions
                    .start_factory(workspace, f.worktree.path(), f.start_for(project), f.line())
                    .await
            }
        })
    });
    until("both settings files", || settings_files(&f) == 2).await;

    f.sessions.end_factory(w).await.unwrap();
    release.send(()).unwrap();
    holder.join().unwrap();

    let [ended, kept] = starts;
    let ended = ended.await.unwrap();
    assert!(matches!(ended, Err(SessionError::Ended)), "{ended:?}");
    let kept = kept.await.unwrap().unwrap();
    assert_eq!(f.sessions.factory_sessions(project), [kept]);
    assert_eq!(f.session_records(), 1);
    f.start_factory(w, project).await;
}

#[tokio::test]
async fn a_factory_start_whose_record_cannot_be_written_errs_and_leaves_nothing() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    f.store.lock().unwrap().fail(Op::Apply("session"), 1);

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::Store(_)), "{error}");
    f.assert_nothing_left(&f.sessions, project);
}

const SECRET: &str = "SECRETPW-4f9a1c";

fn owner_git(home: &Path) -> impl Fn() -> Command + '_ {
    move || {
        let git = Command::new("git");
        check_git(git, Some(home))
    }
}

fn setup(global: &str) -> (TempDir, TempDir) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".gitconfig"), global).unwrap();
    let repo = tempfile::tempdir().unwrap();
    run(owner_git(home.path()), repo.path(), &["init", "-q"]);
    (home, repo)
}

fn run(git: impl Fn() -> Command, repo: &Path, args: &[&str]) {
    let out = git().args(args).current_dir(repo).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn check(home: &Path, repo: &Path) -> Result<(), SessionError> {
    owner_setup_refusal(Some(home), repo)
}

fn said(result: Result<(), SessionError>) -> String {
    let error = result.expect_err("the start should be refused");
    assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
    format!("{error} | {error:?}")
}

#[test]
fn a_global_insteadof_that_rewrites_github_refuses_and_names_the_key_and_file() {
    let (home, repo) = setup(&format!(
        "[url \"https://other:{SECRET}@mirror.example/\"]\n\tinsteadOf = https://github.com/\n"
    ));

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("url.https://***@mirror.example/.insteadof"),
        "{said}"
    );
    assert!(said.contains(".gitconfig"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn a_global_pushinsteadof_that_rewrites_github_refuses() {
    let (home, repo) =
        setup("[url \"https://push.example/\"]\n\tpushInsteadOf = https://github.com/org/\n");

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("url.https://push.example/.pushinsteadof"),
        "{said}"
    );
    assert!(said.contains(".gitconfig"), "{said}");
}

#[test]
fn a_system_insteadof_that_rewrites_github_refuses() {
    let (home, repo) = setup("");
    let system = home.path().join("system-gitconfig");
    std::fs::write(
        &system,
        "[url \"https://sys.example/\"]\n\tinsteadOf = https://\n",
    )
    .unwrap();
    let git = || {
        let mut git = owner_git(home.path())();
        git.env_remove("GIT_CONFIG_NOSYSTEM")
            .env("GIT_CONFIG_SYSTEM", &system);
        git
    };

    let said = said(git_refusal(git, None, repo.path()));

    assert!(
        said.contains("url.https://sys.example/.insteadof"),
        "{said}"
    );
    assert!(said.contains("system-gitconfig"), "{said}");
}

#[test]
fn a_repo_insteadof_that_rewrites_github_refuses() {
    let (home, repo) = setup("");
    run(
        owner_git(home.path()),
        repo.path(),
        &[
            "config",
            "url.https://repo.example/.insteadOf",
            "https://github.com",
        ],
    );

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("url.https://repo.example/.insteadof"),
        "{said}"
    );
    assert!(said.contains(".git/config"), "{said}");
}

#[test]
fn an_insteadof_in_an_included_file_refuses_and_names_that_file() {
    let home = tempfile::tempdir().unwrap();
    let extra = home.path().join("extra-config");
    std::fs::write(
        &extra,
        "[url \"https://inc.example/\"]\n\tinsteadOf = https://github.com/\n",
    )
    .unwrap();
    let (home_with, repo) = {
        std::fs::write(
            home.path().join(".gitconfig"),
            format!("[include]\n\tpath = {}\n", extra.display()),
        )
        .unwrap();
        let repo = tempfile::tempdir().unwrap();
        run(owner_git(home.path()), repo.path(), &["init", "-q"]);
        (home, repo)
    };

    let said = said(check(home_with.path(), repo.path()));

    assert!(
        said.contains("url.https://inc.example/.insteadof"),
        "{said}"
    );
    assert!(said.contains("extra-config"), "{said}");
}

#[test]
fn a_global_extraheader_refuses_and_does_not_print_it() {
    let (home, repo) = setup(&format!(
        "[http]\n\textraHeader = Authorization: Basic {SECRET}\n"
    ));

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("http.extraheader"), "{said}");
    assert!(said.contains(".gitconfig"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn an_extraheader_for_github_com_refuses_and_does_not_print_it() {
    let (home, repo) = setup(&format!(
        "[http \"https://github.com/\"]\n\textraHeader = Authorization: Basic {SECRET}\n"
    ));

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("http.https://github.com/.extraheader"),
        "{said}"
    );
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn an_origin_url_with_a_password_refuses_and_does_not_print_it() {
    let (home, repo) = setup("");
    run(
        owner_git(home.path()),
        repo.path(),
        &[
            "remote",
            "add",
            "origin",
            &format!("https://bob:{SECRET}@example.com/o/r.git"),
        ],
    );

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("remote.origin.url"), "{said}");
    assert!(!said.contains("remote.origin.pushurl"), "{said}");
    assert!(said.contains(".git/config"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn an_origin_rewritten_to_carry_a_user_name_names_the_rewrite_key() {
    let (home, repo) = setup(&format!(
        "[url \"https://bob:{SECRET}@github.com/\"]\n\tinsteadOf = gh:\n"
    ));
    run(
        owner_git(home.path()),
        repo.path(),
        &["remote", "add", "origin", "gh:o/r.git"],
    );

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("url.https://***@github.com/.insteadof"),
        "{said}"
    );
    assert!(said.contains(".gitconfig"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn an_origin_scp_url_with_a_user_name_refuses() {
    let (home, repo) = setup("");
    run(
        owner_git(home.path()),
        repo.path(),
        &["remote", "add", "origin", "bob@example.com:o/r.git"],
    );

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("remote.origin.url"), "{said}");
    assert!(!said.contains("bob"), "{said}");
}

#[test]
fn an_extraheader_for_a_url_that_covers_github_com_in_another_spelling_refuses() {
    for section in [
        "https://github.com:443/",
        "https://GitHub.com/",
        "https://bob@github.com/",
    ] {
        let (home, repo) = setup(&format!(
            "[http \"{section}\"]\n\textraHeader = Authorization: Basic {SECRET}\n"
        ));

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains(".extraheader"), "{section} {said}");
        assert!(said.contains(".gitconfig"), "{section} {said}");
        assert!(!said.contains(SECRET), "{section} {said}");
    }
}

#[test]
fn an_empty_insteadof_refuses() {
    let (home, repo) = setup("[url \"https://rewrite.example/\"]\n\tinsteadOf =\n");

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("url.https://rewrite.example/.insteadof"),
        "{said}"
    );
}

#[test]
fn a_netrc_that_cannot_be_read_refuses_naming_the_file() {
    let (home, repo) = setup("");
    std::fs::create_dir(home.path().join(".netrc")).unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains(".netrc"), "{said}");
}

#[test]
fn a_netrc_that_names_github_com_or_default_anywhere_refuses() {
    for netrc in [
        format!("MACHINE github.com LOGIN bob PASSWORD {SECRET}\n"),
        format!("machine \"github.com\" login bob password {SECRET}\n"),
        format!("Machine GITHUB.COM login bob password {SECRET}\n"),
        format!("Default login bob password {SECRET}\n"),
        format!("machine example.com login a\\ machine github.com password {SECRET}\n"),
        format!("machine example.com login machine github.com password {SECRET}\n"),
        format!("machine example.com password machine github.com login {SECRET}\n"),
        format!("machine example.com account machine github.com password {SECRET}\n"),
        format!("# GitHub login\nmachine github.com login bob password {SECRET}\n"),
        format!("machine example.com\n  login a\nmachine\ngithub.com password {SECRET}\n"),
        format!("machine macdef login a\nmachine github.com password {SECRET}\n"),
        format!("\"machine\"Xgithub.com password {SECRET}\n"),
        format!("machine example.com login \"a\\\"\" machine github.com password {SECRET}\n"),
        format!("machine \"git\\hub.com\" password {SECRET}\n"),
        format!("machine \"github.com\"x login bob password {SECRET}\n"),
        format!("# machine github.com login u password {SECRET}\n"),
        format!("machine example.com password {SECRET}\n# default\n"),
        format!("machine example.com password {SECRET}\n\"default\"\n"),
        format!(
            "machine example.com login a\nmacdef init\nmachine github.com\n\nmachine other.example password {SECRET}\n"
        ),
    ] {
        let (home, repo) = setup("");
        std::fs::write(home.path().join(".netrc"), &netrc).unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains(".netrc"), "{netrc:?} {said}");
        assert!(!said.contains(SECRET), "{said}");
    }
}

#[test]
fn a_netrc_that_names_neither_github_com_nor_default_is_not_refused() {
    for netrc in [
        format!("machine example.com login u password {SECRET}\n"),
        format!("machine gitlab.com login a password {SECRET}\n"),
        format!("machine api.github.com login u password {SECRET}\n"),
        format!("machine gist.github.com login u password {SECRET}\n"),
        format!("machine github.com.example login u password {SECRET}\n"),
    ] {
        let (home, repo) = setup("");
        std::fs::write(home.path().join(".netrc"), &netrc).unwrap();

        check(home.path(), repo.path()).unwrap_or_else(|e| panic!("{netrc:?}: {e}"));
    }
}

#[test]
fn a_git_config_variable_in_the_environment_does_not_hide_the_owners_config() {
    let (home, repo) =
        setup("[url \"https://rewrite.example/\"]\n\tinsteadOf = https://github.com/\n");
    let empty = home.path().join("empty-config");
    std::fs::write(&empty, "").unwrap();
    let git = || {
        let mut base = Command::new("git");
        base.env("GIT_CONFIG", &empty);
        let mut git = check_git(base, Some(home.path()));
        git.env("HOME", home.path());
        git
    };

    let said = said(git_refusal(git, None, repo.path()));

    assert!(
        said.contains("url.https://rewrite.example/.insteadof"),
        "{said}"
    );
}

#[test]
fn the_netrc_is_in_the_test_home_or_the_env_home_or_the_passwd_home() {
    let some = |p: &str| Some(PathBuf::from(p));
    let os = |p: &str| Some(std::ffi::OsString::from(p));
    assert_eq!(
        owner_netrc(None, os("/home/o"), None),
        some("/home/o/.netrc")
    );
    assert_eq!(
        owner_netrc(Some(Path::new("/t")), os("/home/o"), some("/pw")),
        some("/t/.netrc")
    );
    assert_eq!(
        owner_netrc(None, os("/home/o"), some("/pw")),
        some("/home/o/.netrc")
    );
    assert_eq!(owner_netrc(None, None, some("/pw")), some("/pw/.netrc"));
    assert_eq!(owner_netrc(None, os(""), some("/pw")), some("/pw/.netrc"));
    assert_eq!(owner_netrc(None, None, None), None);
}

#[test]
fn a_legacy_remote_file_with_a_user_name_refuses_and_names_the_file() {
    let (home, repo) = setup("");
    let remotes = repo.path().join(".git/remotes");
    std::fs::create_dir_all(&remotes).unwrap();
    std::fs::write(
        remotes.join("origin"),
        format!("URL: https://bob:{SECRET}@github.com/o/r.git\n"),
    )
    .unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("remotes/origin"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
    assert!(!said.contains("after a URL rewrite"), "{said}");
}

#[test]
fn a_legacy_branches_file_with_a_user_name_refuses_and_names_the_file() {
    let (home, repo) = setup("");
    let dir = repo.path().join(".git/branches");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("origin"),
        format!("https://bob:{SECRET}@github.com/o/r.git#main\n"),
    )
    .unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("branches/origin"), "{said}");
    assert!(said.contains("the file's URL"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn a_legacy_remote_file_is_found_from_a_linked_worktree() {
    let (home, repo) = setup("");
    let git = owner_git(home.path());
    run(
        &git,
        repo.path(),
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
    let linked = tempfile::tempdir().unwrap();
    let tree = linked.path().join("tree");
    run(
        &git,
        repo.path(),
        &["worktree", "add", "-q", tree.to_str().unwrap()],
    );
    let remotes = repo.path().join(".git/remotes");
    std::fs::create_dir_all(&remotes).unwrap();
    std::fs::write(
        remotes.join("origin"),
        format!("URL: https://bob:{SECRET}@github.com/o/r.git\n"),
    )
    .unwrap();

    let said = said(check(home.path(), &tree));

    assert!(said.contains(".git/remotes/origin"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn a_legacy_file_without_a_user_name_is_not_named_when_a_rewrite_adds_one() {
    let (home, repo) =
        setup("[url \"https://bob@github.com/\"]\n\tinsteadOf = https://gh.example/\n");
    let remotes = repo.path().join(".git/remotes");
    std::fs::create_dir_all(&remotes).unwrap();
    std::fs::write(remotes.join("origin"), "URL: https://gh.example/o/r.git\n").unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(!said.contains("remotes/origin"), "{said}");
    assert!(said.contains("git remote get-url origin"), "{said}");
}

#[tokio::test]
async fn a_start_with_a_netrc_entry_for_github_com_is_refused_and_leaves_nothing() {
    let logged = Logged::everywhere();
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    std::fs::write(
        f.git_home.path().join(".netrc"),
        format!("machine github.com login x password {SECRET}\n"),
    )
    .unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
    let said = format!("{error} {error:?}");
    assert!(said.contains(".netrc"), "{said}");
    assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
    assert!(!logged.text().contains(SECRET) && !logged.text().contains(TOKEN));
    f.assert_nothing_left(&f.sessions, project);
}

#[tokio::test]
async fn a_start_in_a_worktree_whose_origin_carries_a_password_is_refused_and_leaves_nothing() {
    let logged = Logged::everywhere();
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let git = owner_git(f.git_home.path());
    run(&git, f.worktree.path(), &["init", "-q"]);
    run(
        &git,
        f.worktree.path(),
        &[
            "remote",
            "add",
            "origin",
            &format!("https://bob:{SECRET}@github.com/o/r.git"),
        ],
    );

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
    let said = format!("{error} {error:?}");
    assert!(said.contains("remote.origin.url"), "{said}");
    assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
    assert!(!logged.text().contains(SECRET) && !logged.text().contains(TOKEN));
    f.assert_nothing_left(&f.sessions, project);
}

#[test]
fn an_origin_push_url_with_a_user_name_refuses() {
    let (home, repo) = setup("");
    let git = owner_git(home.path());
    run(
        &git,
        repo.path(),
        &["remote", "add", "origin", "https://example.com/o/r.git"],
    );
    run(
        &git,
        repo.path(),
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://bob@example.com/o/r.git",
        ],
    );

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("remote.origin.pushurl"), "{said}");
    assert!(!said.contains("bob"), "{said}");
}

#[test]
fn a_netrc_entry_for_github_com_refuses_and_does_not_print_the_password() {
    let (home, repo) = setup("");
    std::fs::write(
            home.path().join(".netrc"),
            format!("machine example.com login a password b\nmachine GitHub.com login bob password {SECRET}\n"),
        )
        .unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(
        said.contains("a netrc entry for github.com (github.com in "),
        "{said}"
    );
    assert!(said.contains(".netrc"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn a_netrc_default_entry_refuses() {
    let (home, repo) = setup("");
    std::fs::write(
        home.path().join(".netrc"),
        format!("default login bob password {SECRET}\n"),
    )
    .unwrap();

    let said = said(check(home.path(), repo.path()));

    assert!(said.contains("default"), "{said}");
    assert!(said.contains(".netrc"), "{said}");
    assert!(!said.contains(SECRET), "{said}");
}

#[test]
fn a_git_that_cannot_read_the_config_refuses() {
    let (home, _repo) = setup("");
    let missing = home.path().join("no-such-worktree");

    let said = said(check(home.path(), &missing));

    assert!(said.contains("could not be read"), "{said}");
}

#[test]
fn setups_that_do_not_answer_github_com_are_not_refused() {
    let hooks = tempfile::tempdir().unwrap();
    let (home, repo) = setup(&format!(
        "[user]\n\tname = Owner\n\temail = o@example.com\n\
             [core]\n\texcludesFile = ~/ignore\n\thooksPath = {}\n\
             [url \"https://github.com/\"]\n\tinsteadOf = git@github.com:\n\
             [url \"http://plain.example/\"]\n\tinsteadOf = http://\n\
             [http \"https://example.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"http://github.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"https://github.com:8443/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"https://*.github.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [credential]\n\thelper = store\n",
        hooks.path().display()
    ));
    std::fs::write(
        home.path().join(".netrc"),
        "machine example.com login u password pw\n",
    )
    .unwrap();
    run(
        owner_git(home.path()),
        repo.path(),
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );

    check(home.path(), repo.path()).unwrap();
}

#[test]
fn a_wildcard_extraheader_url_that_covers_github_com_refuses() {
    let (home, repo) = setup("[http \"https://*.com/\"]\n\textraHeader = X: y\n");
    assert!(said(check(home.path(), repo.path())).contains("http.https://*.com/.extraheader"));
}

#[tokio::test]
async fn a_start_whose_owner_setup_would_answer_github_com_is_refused_and_leaves_nothing() {
    let logged = Logged::everywhere();
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    std::fs::write(
        f.git_home.path().join(".gitconfig"),
        format!(
            "[url \"https://other:{SECRET}@github.com/\"]\n\tinsteadOf = https://github.com/\n"
        ),
    )
    .unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
    let said = format!("{error} {error:?}");
    assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
    assert!(!logged.text().contains(TOKEN));
    assert!(!logged.text().contains(SECRET));
    f.assert_nothing_left(&f.sessions, project);
}

mod stop_failure {
    use super::*;

    #[tokio::test]
    async fn a_turn_that_ends_on_an_api_error_is_written_with_its_error_and_the_session_idles() {
        let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        let turn = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(turn.message, "API Error: Request rejected (429)");
        assert_eq!(turn.api_error.as_deref(), Some("rate_limit"));
        assert_eq!(f.state(id), Some(SessionState::Idle));
    }

    #[tokio::test]
    async fn its_turn_is_not_read_while_the_turns_error_file_cannot_be_read() {
        let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        let error = f.turn_file(id, 1).with_extension("error");
        std::fs::remove_file(&error).unwrap();
        std::fs::create_dir(&error).unwrap();

        assert!(f.sessions.turn_text(id, 1).await.is_none());
        std::fs::remove_dir(&error).unwrap();
        let turn = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(turn.api_error, None);
    }

    #[tokio::test]
    async fn one_that_leaves_a_background_agent_at_work_is_written_with_no_error_and_the_session_works()
     {
        let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: 500\", error: server_error, \
                 background_tasks: {AGENT_IN_FLIGHT}}}\n\
                 - wait_input\n"
            ))
            .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        let turn = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(turn.message, "API Error: 500");
        assert_eq!(turn.api_error, None);
        assert_eq!(f.state(id), Some(SessionState::Working));
    }

    #[tokio::test]
    async fn a_turn_that_ends_on_a_stop_has_no_api_error() {
        let f = Fx::new(&format!(
            "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        let turn = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(turn.message, "done");
        assert_eq!(turn.api_error, None);
    }

    #[tokio::test]
    async fn its_turn_is_not_counted_while_the_turns_error_cannot_be_written() {
        let f = Fx::new(&format!(
                "{IDLE}- wait_input\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let error = f.turn_file(id, 1).with_extension("error");
        std::fs::create_dir_all(&error).unwrap();
        let tried = f.turn_file(id, 1).with_extension("error.new");

        f.type_keys(id, b"\n".to_vec()).await;
        until("a try at the turn's error file", || tried.exists()).await;

        let counts = turns::counts_file(&f.sessions_dir().join(id.to_string()));
        let counted = std::fs::read_to_string(&counts)
            .ok()
            .and_then(|text| turns::Counts::parse(&text))
            .map(|counts| counts.turn);
        assert!(!f.turn_file(id, 1).exists());
        assert_ne!(counted, Some(1));
        assert_ne!(f.turn_of(id).map(|turn| turn.turn), Some(1));
    }

    #[tokio::test]
    async fn a_stop_drops_an_error_left_for_its_turn_by_a_failure_that_was_not_counted() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let left = f.turn_file(id, 1).with_extension("error");
        std::fs::create_dir_all(left.parent().unwrap()).unwrap();
        std::fs::write(&left, "rate_limit").unwrap();

        f.type_keys(id, b"\n".to_vec()).await;
        f.until_turn(id, 1, 0).await;

        let turn = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(turn.message, "done");
        assert_eq!(turn.api_error, None);
    }
}

mod optional_gateway {
    use super::*;

    const LOGGED_OUT: &str = "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)";

    async fn own_login(script: &str, answer: &str) -> Fx {
        let mut f = Fx::new(script).await;
        let seen = f.data.path().join("auth-gh-token");
        let check = format!(
            "case \"$*\" in *\"auth status --json\") echo \"${{GH_TOKEN-unset}}\" > '{}'; {answer} ;; esac\nexec \"$@\"",
            seen.display()
        );
        f.config.claude = ["sh".to_owned(), "-c".to_owned(), check, "sh".to_owned()]
            .into_iter()
            .chain(f.config.claude.clone())
            .collect();
        f.config.gateway_url = None;
        f.restart().await;
        f
    }

    async fn logged_in(script: &str) -> Fx {
        own_login(script, "printf '{\"loggedIn\": true}'; exit 0").await
    }

    fn given(f: &Fx, id: SessionId) -> serde_json::Value {
        let given = f.sessions_dir().join(format!("{id}.given"));
        serde_json::from_str(&std::fs::read_to_string(given).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn a_start_with_no_gateway_gives_only_gh_token_and_a_final_message_still_hides_it() {
        let f = logged_in(&format!(
                "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- stop: {{last_assistant_message: \"token {TOKEN} end\"}}\n- wait_input\n"
            ))
            .await;

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
        f.until_turn(id, 1, 0).await;
        assert_eq!(
            f.sessions.turn_text(id, 1).await.unwrap().message,
            "token *** end"
        );
        let seen = f.shown(id, |t| t.contains("ANTHROPIC_AUTH_TOKEN")).await;
        assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
        let checked = std::fs::read_to_string(f.data.path().join("auth-gh-token")).unwrap();
        assert_eq!(checked.trim(), "unset");
    }

    #[tokio::test]
    async fn a_refused_login_ends_the_start_as_a_missing_gateway_key_does() {
        let f = own_login("- wait_input\n", "printf '{\"loggedIn\": false}'; exit 1").await;

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                f.line(),
            )
            .await
            .unwrap_err();

        let SessionError::Refused(said) = error else {
            panic!("{error:?}");
        };
        assert_eq!(said, LOGGED_OUT);
        assert_eq!(f.session_records(), 0);
        let left = std::fs::read_dir(f.sessions_dir())
            .map(|dir| dir.flatten().count())
            .unwrap_or(0);
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn a_session_started_with_no_gateway_and_adopted_holds_its_given_values_and_no_key() {
        let mut f = logged_in(&format!("{IDLE}- wait_input\n")).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;

        f.restart().await;

        let held = crate::sessions::lock(&f.sessions.inner.live)[&id]
            .given
            .clone();
        assert_eq!(held, [TOKEN.to_owned()]);
        assert!(!held.contains(&f.key));
        assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
    }

    mod inherited_credentials {
        use super::*;

        const AUTH: &str = "sk-ant-oat-inherited-auth-7716";
        const API: &str = "sk-ant-api-inherited-key-3094";

        #[tokio::test]
        async fn a_start_with_no_gateway_hides_the_inherited_auth_token_in_a_final_message() {
            let f = logged_in(&format!(
                "{IDLE}- stop: {{last_assistant_message: \"auth {AUTH} end\"}}\n- wait_input\n"
            ))
            .await;
            f.sessions.set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH)]);

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            assert_eq!(
                given(&f, id),
                serde_json::json!({
                    "ANTHROPIC_AUTH_TOKEN": AUTH,
                    "GH_TOKEN": TOKEN,
                    "auth_token_inherited": true,
                })
            );
            f.until_turn(id, 1, 0).await;
            assert_eq!(
                f.sessions.turn_text(id, 1).await.unwrap().message,
                "auth *** end"
            );
        }

        #[tokio::test]
        async fn a_session_started_with_inherited_credentials_and_adopted_holds_them_again() {
            let mut f = logged_in(&format!("{IDLE}- wait_input\n")).await;
            f.sessions
                .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;

            let fresh = Arc::new(Kept::new(MemorySecrets::default()));
            f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
                .await;

            let mut held = crate::sessions::lock(&f.sessions.inner.live)[&id]
                .given
                .clone();
            held.sort();
            let mut want = [API.to_owned(), AUTH.to_owned(), TOKEN.to_owned()];
            want.sort();
            assert_eq!(held, want);
            let hidden = fresh.hidden().unwrap();
            assert!(
                hidden.contains(&AUTH.to_owned()),
                "auth token not held again"
            );
            assert!(hidden.contains(&API.to_owned()), "api key not held again");
        }
    }
}

mod account_at_start;

mod long_prompts {
    use super::*;

    fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
        let mut settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
        settings.as_object_mut().unwrap().remove("permissions");
        settings.as_object_mut().unwrap().remove("sandbox");
        settings
    }

    fn curl_of(f: &Fx, id: SessionId) -> PathBuf {
        f.sessions_dir().join(format!("{id}.curl"))
    }

    #[tokio::test]
    async fn a_factory_sessions_long_first_line_is_typed_as_it_is_with_its_settings_unchanged() {
        let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
        let line = format!("/factory-build {}", "a".repeat(600));
        let id = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                Message {
                    line: line.clone(),
                    body: None,
                },
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert_eq!(typed, line);
        assert_eq!(
            settings_of(&f, id),
            claude::factory_settings_json(&curl_of(&f, id), None)
        );
        assert!(!crate::sessions::prompt_file(&f.sessions_dir(), id).exists());
    }

    #[tokio::test]
    async fn a_factory_sessions_first_message_with_a_body_names_its_own_file() {
        let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
        let body = format!("/x {}\nmore", "b".repeat(600));
        let id = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                Message::new(
                    format!("/factory-build acme/widgets#7 {BODY_PATH}"),
                    body.clone(),
                ),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        let path = typed
            .strip_prefix("/factory-build acme/widgets#7 ")
            .unwrap();
        assert!(
            path.starts_with(&*f.sessions_dir().join(id.to_string()).to_string_lossy()),
            "{typed}"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), body);
        assert_eq!(
            settings_of(&f, id),
            claude::factory_settings_json(&curl_of(&f, id), None)
        );
        assert!(!crate::sessions::prompt_file(&f.sessions_dir(), id).exists());
    }
}

mod skill_delivery {
    use super::*;
    const BYE: &str = "- print_args\n- print: args-done\n- hook: {event: SessionStart}\n- stop: {last_assistant_message: \"bye\"}\n- wait_input\n";

    fn skills_of(f: &Fx, id: SessionId) -> PathBuf {
        crate::skills::folder(f.data.path(), id)
    }

    async fn ended(f: &Fx, id: SessionId) {
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
    }

    #[tokio::test]
    async fn an_ended_factory_session_loses_its_skills_folder_and_keeps_its_own() {
        let f = Fx::new(BYE).await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        let id = f.start_factory(workspace, project).await;
        f.until_turn(id, 1, 0).await;
        assert!(skills_of(&f, id).is_dir());

        f.sessions.end_factory(workspace).await.unwrap();

        ended(&f, id).await;
        until("the skills folder to go", || !skills_of(&f, id).exists()).await;
        assert!(
            f.mark_file(id).is_file(),
            "the session's own folder went too"
        );
    }

    #[tokio::test]
    async fn the_sweeper_leaves_a_session_whose_skills_folder_is_still_there() {
        let f = Fx::new(BYE).await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        let id = f.start_factory(workspace, project).await;
        f.until_turn(id, 1, 0).await;
        f.sessions.end_factory(workspace).await.unwrap();
        ended(&f, id).await;
        until("the skills folder to go", || !skills_of(&f, id).exists()).await;
        std::fs::create_dir_all(skills_of(&f, id).join("foundry")).unwrap();

        f.archive(workspace, project, true);

        tokio::time::sleep(SWEEP_EVERY * 3).await;
        let folder = f.sessions_dir().join(id.to_string());
        assert!(
            folder.is_dir(),
            "the sweeper removed a folder with skills in it"
        );
        std::fs::remove_dir_all(skills_of(&f, id)).unwrap();
        until("the folder to go", || !folder.exists()).await;
    }

    #[tokio::test]
    async fn the_sweeper_leaves_a_session_that_was_sent_a_message_in_the_last_day() {
        let f = Fx::new(BYE).await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        let id = f.start_factory(workspace, project).await;
        f.until_turn(id, 1, 0).await;
        f.sessions.end_factory(workspace).await.unwrap();
        ended(&f, id).await;
        until("the skills folder to go", || !skills_of(&f, id).exists()).await;
        let folder = f.sessions_dir().join(id.to_string());
        let sent_at = |at: u64| {
            let told = folder.join("told");
            std::fs::create_dir_all(&told).unwrap();
            let record =
                serde_json::json!({"at": at, "wants": true, "prompts": 1, "answer": "7000"});
            std::fs::write(told.join("next"), record.to_string()).unwrap();
            std::fs::rename(told.join("next"), told.join("a.json")).unwrap();
        };
        sent_at(crate::wall::system_ms());

        f.archive(workspace, project, true);

        tokio::time::sleep(SWEEP_EVERY * 3).await;
        assert!(
            folder.is_dir(),
            "the sweeper removed an answer that is not read yet"
        );
        sent_at(1);
        until("the folder to go", || !folder.exists()).await;
    }
}

mod field_lessons {
    use super::*;
    use crate::lessons::Queue;
    use crate::lessons::fixture::Recorder;
    #[tokio::test]
    async fn a_factory_turn_end_harvest_hides_the_hook_token_and_the_given_values() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
        ))
        .await;
        let skill = f.git_home.path().join(".claude/skills/triage");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
        let queue = Queue::new();
        assert!(f.sessions.inner.lessons.set(queue.sender()).is_ok());
        let recorder = Arc::new(Recorder::default());
        tokio::spawn(queue.run(recorder.clone()));
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let (_, curl, _) = f.sessions.inner.files(id);
        let hook = claude::curl_token(&curl).unwrap();
        let file =
            crate::lessons::lessons_file(&crate::skills::folder(f.data.path(), id), "triage");
        let now = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            format!("{now}- hook {hook} key {} token {TOKEN} end\n", f.key),
        )
        .unwrap();

        f.type_keys(id, b"\n".to_vec()).await;

        until("the lesson to be sent", || !recorder.texts().is_empty()).await;
        assert_eq!(recorder.texts(), ["- hook *** key *** token *** end"]);
    }
}

mod ended_on_purpose {
    use super::*;

    async fn ended(f: &Fx, id: SessionId) -> Option<SessionState> {
        until("the session to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;
        f.state(id)
    }

    #[tokio::test]
    async fn a_factory_session_end_factory_closes_ends_finished() {
        let f = Fx::new("- wait_input\n").await;
        let w = WorkspaceId::random();
        let id = f.start_factory(w, ProjectId::random()).await;

        f.sessions.end_factory(w).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
    }

    #[tokio::test]
    async fn a_factory_session_whose_child_exits_non_zero_still_fails() {
        let f = Fx::new("- wait_input\n- exit: 3\n").await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.type_keys(id, b"\n".to_vec()).await;

        assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
    }

    #[tokio::test]
    async fn a_factory_session_whose_terminal_closes_without_end_factory_still_fails() {
        let f = Fx::new("- wait_input\n").await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.terminals.close(f.terminal_of(id)).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
    }

    #[tokio::test]
    async fn a_session_ended_on_purpose_whose_child_reports_a_non_zero_code_reads_finished() {
        let f = Fx::new("- wait_input\n- exit: 3\n").await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.sessions
            .inner
            .live(id)
            .unwrap()
            .ended_on_purpose
            .store(true, Ordering::Release);

        f.type_keys(id, b"\n".to_vec()).await;

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
    }

    #[tokio::test]
    async fn an_exit_read_while_a_close_on_purpose_is_in_flight_reads_finished() {
        let f = Fx::new("- wait_input\n").await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.sessions
            .inner
            .live(id)
            .unwrap()
            .ending_on_purpose
            .fetch_add(1, Ordering::SeqCst);

        f.terminals.close(f.terminal_of(id)).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
    }

    #[tokio::test]
    async fn a_terminal_closed_by_hand_before_end_factory_still_fails() {
        let f = Fx::new("- wait_input\n").await;
        let w = WorkspaceId::random();
        let id = f.start_factory(w, ProjectId::random()).await;

        f.terminals.close(f.terminal_of(id)).await.unwrap();
        f.sessions.end_factory(w).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
    }

    #[tokio::test]
    async fn a_child_that_exited_badly_before_end_factory_still_fails() {
        let f = Fx::new("- wait_input\n- exit: 3\n").await;
        let w = WorkspaceId::random();
        let id = f.start_factory(w, ProjectId::random()).await;
        let terminal = f.terminal_of(id);

        f.type_keys(id, b"\n".to_vec()).await;
        until("the terminal's exit to be recorded", || {
            f.store
                .lock()
                .unwrap()
                .terminal(terminal)
                .unwrap()
                .is_some_and(|r| r.body.state == foundry_proto::state::TerminalState::Exited)
        })
        .await;
        f.sessions.end_factory(w).await.unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
    }

    #[tokio::test]
    async fn a_close_end_factory_could_not_record_leaves_the_session_to_fail() {
        let f = Fx::new("- wait_input\n").await;
        let w = WorkspaceId::random();
        let id = f.start_factory(w, ProjectId::random()).await;

        f.store.lock().unwrap().refuse_writes(true);
        let refused = f.sessions.end_factory(w).await;
        f.store.lock().unwrap().refuse_writes(false);

        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
    }

    #[tokio::test]
    async fn an_end_factory_dropped_mid_close_still_lowers_the_count_and_ends_finished() {
        let f = Fx::new("- wait_input\n").await;
        let w = WorkspaceId::random();
        let id = f.start_factory(w, ProjectId::random()).await;
        let live = f.sessions.inner.live(id).unwrap();
        let (entered, keeping) = tokio::sync::oneshot::channel::<()>();
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let kept = tokio::spawn({
            let terminals = f.terminals.clone();
            let terminal = f.terminal_of(id);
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

        let mut end = Box::pin(f.sessions.end_factory(w));
        let mut raised = false;
        for _ in 0..2000 {
            let polled =
                std::future::poll_fn(|cx| std::task::Poll::Ready(end.as_mut().poll(cx))).await;
            assert!(
                polled.is_pending(),
                "end_factory ended while its close was held"
            );
            if live.ending_on_purpose.load(Ordering::SeqCst) > 0 {
                raised = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(raised, "end_factory never raised the count");
        drop(end);
        assert_eq!(live.ending_on_purpose.load(Ordering::SeqCst), 1);
        release.send(()).unwrap();
        kept.await.unwrap().unwrap().unwrap();

        assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
        until("the count to fall back", || {
            live.ending_on_purpose.load(Ordering::SeqCst) == 0
        })
        .await;
    }

    #[tokio::test]
    async fn end_factory_ends_on_purpose_only_the_sessions_of_its_workspace() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let (w1, w2) = (WorkspaceId::random(), WorkspaceId::random());
        let mine = f.start_factory(w1, project).await;
        let other = f.start_factory(w2, project).await;

        f.sessions.end_factory(w1).await.unwrap();
        f.terminals.close(f.terminal_of(other)).await.unwrap();

        assert_eq!(ended(&f, mine).await, Some(SessionState::Finished));
        assert_eq!(ended(&f, other).await, Some(SessionState::Failed));
    }
}

mod sandbox {
    use super::*;
    use crate::sandbox::{SANDBOX_REASON, SandboxCheck};

    fn script(path: &Path, text: &str) -> PathBuf {
        std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
    }

    fn sandboxed(f: &Fx, bwrap: &str) -> Sessions {
        let check = SandboxCheck {
            bwrap: script(&f.data.path().join("bwrap"), bwrap),
            socat: script(&f.data.path().join("socat"), "exit 0"),
        };
        f.again_checking(Some(check))
    }

    fn gate(project: ProjectId) -> GateStart {
        GateStart {
            project,
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
        }
    }

    fn refused_for_the_sandbox(error: &SessionError) {
        assert!(matches!(error, SessionError::Sandbox(_)), "{error:?}");
        assert!(error.to_string().starts_with(SANDBOX_REASON), "{error}");
    }

    #[tokio::test]
    async fn a_build_start_is_refused_with_the_reason_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let sessions = sandboxed(&f, "echo no namespaces >&2; exit 1");
        let project = ProjectId::random();
        let error = sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();
        refused_for_the_sandbox(&error);
        assert!(error.to_string().contains("no namespaces"), "{error}");
        f.assert_nothing_left(&sessions, project);
    }

    #[tokio::test]
    async fn a_resumed_build_start_is_refused_with_the_reason_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let sessions = sandboxed(&f, "exit 1");
        let project = ProjectId::random();
        let resume = crate::sessions::Resume {
            workspace: WorkspaceId::random(),
            model: MODEL.into(),
            from: SessionId::random(),
            name: None,
            folder: None,
            conversation: "conv-a".into(),
            transcript: None,
            account: None,
            provider: foundry_proto::factory::Provider::Claude,
            review: None,
            gate: None,
        };
        let error = sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                None,
            )
            .await
            .unwrap_err();
        refused_for_the_sandbox(&error);
        f.assert_nothing_left(&sessions, project);
    }

    #[tokio::test]
    async fn a_gate_session_start_is_refused_with_the_reason_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let sessions = sandboxed(&f, "exit 1");
        let project = ProjectId::random();
        let error = sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap_err();
        refused_for_the_sandbox(&error);
        f.assert_nothing_left(&sessions, project);
    }

    #[tokio::test]
    async fn a_review_a_council_seat_an_arbiter_a_director_and_a_release_manager_start_without_it()
    {
        let f = Fx::new("- wait_input\n").await;
        let sessions = sandboxed(&f, "exit 1");
        let project = ProjectId::random();
        let arbiter = || ArbiterStart {
            project,
            effort: EFFORT.into(),
        };
        sessions
            .start_review_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                None,
                f.line(),
            )
            .await
            .unwrap();
        sessions
            .start_council_session(
                WorkspaceId::random(),
                f.worktree.path(),
                CouncilStart {
                    provider: Provider::Claude,
                    project,
                    lens: Some(foundry_proto::settings::CouncilLens::Correctness),
                    label: "correctness".into(),
                    model: "opus".into(),
                    effort: EFFORT.into(),
                    account: None,
                    added: None,
                    repo: None,
                },
                f.line(),
            )
            .await
            .unwrap();
        sessions
            .start_arbiter_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(),
                f.line(),
            )
            .await
            .unwrap();
        sessions
            .start_director_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(),
                f.line(),
            )
            .await
            .unwrap();
        sessions
            .start_release_manager_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(),
                f.line(),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_build_and_a_gate_session_start_where_the_check_passes() {
        let f = Fx::new("- wait_input\n").await;
        let sessions = sandboxed(&f, "exit 0");
        let project = ProjectId::random();
        sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap();
        sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();
    }
}

mod credential_links {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::sandbox::{CREDENTIALS_REASON, SANDBOX_REASON, SandboxCheck};

    fn linked(f: &Fx) -> PathBuf {
        let home = f.git_home.path();
        std::fs::create_dir_all(home.join(".aws")).unwrap();
        std::fs::create_dir_all(home.join("dotfiles")).unwrap();
        std::fs::write(home.join("dotfiles/hidden-name"), "made-up").unwrap();
        let link = home.join(".aws/credentials");
        symlink(home.join("dotfiles/hidden-name"), &link).unwrap();
        link
    }

    fn gate(project: ProjectId) -> GateStart {
        GateStart {
            project,
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
        }
    }

    fn refused_for_the_link(error: &SessionError) {
        assert!(matches!(error, SessionError::Sandbox(_)), "{error:?}");
        assert_eq!(
            error.to_string(),
            format!(
                "{CREDENTIALS_REASON}: the link ~/.aws/credentials leads out to a place the sandbox does not close"
            )
        );
    }

    #[tokio::test]
    async fn a_build_start_is_refused_for_a_link_made_after_the_last_start_until_it_is_gone() {
        let f = Fx::new("- wait_input\n").await;
        let start = |project| {
            f.sessions.start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
        };
        start(ProjectId::random()).await.unwrap();

        let link = linked(&f);
        let project = ProjectId::random();
        refused_for_the_link(&start(project).await.unwrap_err());
        assert_eq!(f.session_records(), 1);
        assert_eq!(crate::sessions::lock(&f.sessions.inner.live).len(), 1);
        assert!(f.sessions.factory_sessions(project).is_empty());

        std::fs::remove_file(link).unwrap();
        start(project).await.unwrap();
    }

    #[tokio::test]
    async fn a_resumed_build_start_is_refused_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        linked(&f);
        let project = ProjectId::random();
        let resume = crate::sessions::Resume {
            workspace: WorkspaceId::random(),
            model: MODEL.into(),
            from: SessionId::random(),
            name: None,
            folder: None,
            conversation: "conv-a".into(),
            transcript: None,
            account: None,
            provider: foundry_proto::factory::Provider::Claude,
            review: None,
            gate: None,
        };
        let error = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                None,
            )
            .await
            .unwrap_err();
        refused_for_the_link(&error);
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn a_gate_session_start_is_refused_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        linked(&f);
        let project = ProjectId::random();
        let error = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap_err();
        refused_for_the_link(&error);
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn a_sandbox_that_cannot_start_is_the_reason_before_a_link() {
        let f = Fx::new("- wait_input\n").await;
        linked(&f);
        let missing = f.data.path().join("missing");
        let sessions = f.again_checking(Some(SandboxCheck {
            bwrap: missing.clone(),
            socat: missing,
        }));
        let error = sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                f.line(),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().starts_with(SANDBOX_REASON), "{error}");
    }

    #[tokio::test]
    async fn a_review_a_council_seat_an_arbiter_and_a_director_start_beside_a_link() {
        let f = Fx::new("- wait_input\n").await;
        linked(&f);
        let project = ProjectId::random();
        let arbiter = || ArbiterStart {
            project,
            effort: EFFORT.into(),
        };
        let (at, line) = (f.worktree.path(), || f.line());
        f.sessions
            .start_review_session(WorkspaceId::random(), at, gate(project), None, line())
            .await
            .unwrap();
        f.sessions
            .start_council_session(
                WorkspaceId::random(),
                at,
                CouncilStart {
                    provider: Provider::Claude,
                    project,
                    lens: Some(foundry_proto::settings::CouncilLens::Correctness),
                    label: "correctness".into(),
                    model: "opus".into(),
                    effort: EFFORT.into(),
                    account: None,
                    added: None,
                    repo: None,
                },
                line(),
            )
            .await
            .unwrap();
        f.sessions
            .start_arbiter_session(WorkspaceId::random(), at, arbiter(), line())
            .await
            .unwrap();
        f.sessions
            .start_director_session(WorkspaceId::random(), at, arbiter(), line())
            .await
            .unwrap();
    }
}

mod gate_session {
    use super::*;

    const GATE_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- wait_input
";

    fn gate(project: ProjectId) -> GateStart {
        GateStart {
            project,
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
        }
    }

    #[tokio::test]
    async fn a_gate_start_with_a_netrc_entry_for_github_com_is_refused_and_leaves_nothing() {
        let logged = Logged::everywhere();
        let f = Fx::new(GATE_SCRIPT).await;
        let project = ProjectId::random();
        std::fs::write(
            f.git_home.path().join(".netrc"),
            format!("machine github.com login x password {SECRET}\n"),
        )
        .unwrap();

        let error = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
        let said = format!("{error} {error:?}");
        assert!(said.contains(".netrc"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
        assert!(!logged.text().contains(SECRET));
        f.assert_nothing_left(&f.sessions, project);
        assert!(
            crate::sessions::lock(&f.sessions.inner.factory)
                .gate
                .is_empty()
        );
    }

    #[tokio::test]
    async fn the_terminal_of_a_gate_session_waits_from_the_time_its_run_started() {
        let f = Fx::new(
            "
- print_env: FOUNDRY_PLACE
- print_env: FOUNDRY_PLACE_SINCE
- print_env: DONE_PRINTING
- wait_input
",
        )
        .await;
        let run = crate::sessions::tests::compile_queue::begin_a_run(&f.store, f.me);
        let start = GateStart {
            run: Some(run),
            ..gate(ProjectId::random())
        };

        let id = f
            .sessions
            .start_gate_session(WorkspaceId::random(), f.worktree.path(), start, f.line())
            .await
            .unwrap();

        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        assert_eq!(
            value(&seen, "FOUNDRY_PLACE=").as_deref(),
            Some("gate"),
            "{seen}"
        );
        assert_eq!(
            value(&seen, "FOUNDRY_PLACE_SINCE=").as_deref(),
            Some("1234"),
            "{seen}"
        );
        let record = f.store.lock().unwrap().session(id).unwrap().unwrap();
        assert_eq!(record.body.run, None, "its record would call it a build");
    }

    #[tokio::test]
    async fn a_gate_start_has_blank_github_tokens_and_still_has_the_model_access() {
        let f = Fx::new(GATE_SCRIPT).await;
        let project = ProjectId::random();

        let id = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();

        let seen = f
            .shown(id, |t| value(t, "ANTHROPIC_BASE_URL=").is_some())
            .await;
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
        assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
        assert!(
            seen.contains(&format!("ANTHROPIC_AUTH_TOKEN={}", f.key)),
            "{seen}"
        );
        assert!(seen.contains("ANTHROPIC_BASE_URL=http"), "{seen}");
        assert_eq!(f.sessions.is_factory(id), Some(project));
    }

    #[tokio::test]
    async fn a_review_session_has_only_the_read_tool_and_no_project_settings_and_a_gate_session_keeps_them()
     {
        let f = Fx::new(GATE_SCRIPT).await;
        let project = ProjectId::random();
        let review = f
            .sessions
            .start_review_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                None,
                f.line(),
            )
            .await
            .unwrap();
        let gated = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();
        for (id, sources, tools) in [(review, "", Some("Read")), (gated, "project,local", None)] {
            let seen = f
                .shown(id, |t| value(t, "ANTHROPIC_BASE_URL=").is_some())
                .await;
            let args = args(&seen);
            let at = |flag: &str| args.iter().position(|a| a == flag);
            assert_eq!(
                at("--setting-sources").map(|i| args[i + 1].as_str()),
                Some(sources),
                "{args:?}"
            );
            assert_eq!(
                at("--tools").map(|i| args[i + 1].as_str()),
                tools,
                "{args:?}"
            );
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(f.sessions.is_gate_session(id));
        }
    }

    #[tokio::test]
    async fn the_gate_mark_is_written_with_the_other_session_files_before_any_launch() {
        let f = Fx::new("- wait_input\n").await;
        let dir = tempfile::tempdir().unwrap();
        let (gated, logged) = (dir.path().join("gated"), dir.path().join("logged"));

        for (folder, gate) in [(&gated, true), (&logged, false)] {
            write_files(
                folder,
                Mark {
                    owner: MarkOwner::Project(ProjectId::random()),
                    kind: Some(MarkKind::Gate),
                },
                WorkspaceId::random(),
                None,
                &f.sessions.inner.hider(),
                gate,
            )
            .unwrap();
        }

        assert!(gated.join(GATE).is_file() && gated.join(MARK).is_file());
        assert!(!logged.join(GATE).exists() && logged.join(MARK).is_file());
    }

    #[tokio::test]
    async fn a_gate_session_is_a_gate_session_and_a_login_session_is_not() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let gated = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();
        let logged = f.start_factory(WorkspaceId::random(), project).await;

        assert!(f.sessions.is_gate_session(gated));
        assert!(!f.sessions.is_gate_session(logged));
        assert!(!f.sessions.is_gate_session(SessionId::random()));
        assert!(f.mark_file(gated).with_file_name("gate").is_file());
        assert!(!f.mark_file(logged).with_file_name("gate").exists());
    }

    #[tokio::test]
    async fn the_gate_kind_is_still_known_after_adopt_and_a_login_session_stays_a_login_one() {
        let mut f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let gated = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();
        let logged = f.start_factory(WorkspaceId::random(), project).await;

        let again = f.again(true);
        drop(std::mem::replace(&mut f.sessions, again));
        f.sessions.adopt().await;

        assert!(f.sessions.is_gate_session(gated));
        assert!(!f.sessions.is_gate_session(logged));
        assert_eq!(f.sessions.is_factory(gated), Some(project));
    }

    #[test]
    fn forgetting_a_session_drops_its_gate_kind() {
        let mut state = FactoryState::default();
        let id = SessionId::random();
        state.marks.insert(
            id,
            Mark {
                owner: MarkOwner::Project(ProjectId::random()),
                kind: Some(MarkKind::Gate),
            },
        );
        state.gate.insert(id);

        state.forget(id);

        assert!(!state.gate.contains(&id));
    }
}

mod arbiter {
    use super::*;

    const ARBITER_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
    const ARBITER_LINE: &str = "Rule on f1 and f3 as the body file says.";

    fn arbiter(project: ProjectId) -> ArbiterStart {
        ArbiterStart {
            project,
            effort: EFFORT.into(),
        }
    }

    fn review(project: ProjectId) -> GateStart {
        GateStart {
            project,
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
        }
    }

    fn flag(args: &[String], name: &str) -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .map(|i| args[i + 1].clone())
    }

    #[tokio::test]
    async fn an_arbiter_starts_on_fable_with_read_grep_and_glob_no_settings_and_model_access_only()
    {
        let f = Fx::new(ARBITER_SCRIPT).await;
        let project = ProjectId::random();

        let id = f
            .sessions
            .start_arbiter_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(project),
                Fx::message(ARBITER_LINE),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let args = args(&seen);
        assert_eq!(flag(&args, "--model").as_deref(), Some("fable"), "{args:?}");
        assert_eq!(
            flag(&args, "--tools").as_deref(),
            Some("Read,Grep,Glob"),
            "{args:?}"
        );
        assert_eq!(
            flag(&args, "--setting-sources").as_deref(),
            Some(""),
            "{args:?}"
        );
        assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
        assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
        assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
        assert!(
            seen.contains(&format!("ANTHROPIC_AUTH_TOKEN={}", f.key)),
            "{seen}"
        );
        assert!(seen.contains("ANTHROPIC_BASE_URL=http"), "{seen}");
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert_eq!(typed, ARBITER_LINE);
        assert_eq!(f.sessions.is_factory(id), Some(project));
        assert!(f.sessions.is_gate_session(id));
    }

    #[test]
    fn only_the_release_manager_reads_on_opus() {
        assert_eq!(reader_model(MarkKind::ReleaseManager), "opus");
        assert_eq!(reader_model(MarkKind::Ruling), "fable");
        assert_eq!(reader_model(MarkKind::Draft), "fable");
    }

    #[tokio::test]
    async fn a_release_manager_starts_on_opus_read_only_with_no_settings_and_no_github_token() {
        let f = Fx::new(ARBITER_SCRIPT).await;
        let project = ProjectId::random();

        let id = f
            .sessions
            .start_release_manager_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(project),
                Fx::message("Order what waits."),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let args = args(&seen);
        for (name, given) in [
            ("--model", "opus"),
            ("--tools", "Read,Grep,Glob"),
            ("--setting-sources", ""),
            ("--effort", EFFORT),
        ] {
            assert_eq!(flag(&args, name).as_deref(), Some(given), "{args:?}");
        }
        for absent in ["--add-dir", "--plugin-dir", "--append-system-prompt"] {
            assert!(!args.iter().any(|a| a == absent), "{args:?}");
        }
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
        assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert_eq!(typed, "Order what waits.");
        assert_eq!(f.sessions.is_factory(id), Some(project));
        assert!(f.sessions.is_gate_session(id));
    }

    #[tokio::test]
    async fn an_arbiter_on_a_machine_with_no_gateway_uses_its_own_login_and_holds_no_github_token()
    {
        let mut f = Fx::new(ARBITER_SCRIPT).await;
        f.config.claude = [
                "sh".to_owned(),
                "-c".to_owned(),
                "case \"$*\" in *\"auth status --json\") printf '{\"loggedIn\": true}'; exit 0 ;; esac\nexec \"$@\"".to_owned(),
                "sh".to_owned(),
            ]
            .into_iter()
            .chain(f.config.claude.clone())
            .collect();
        f.config.gateway_url = None;
        f.restart().await;

        let id = f
            .sessions
            .start_arbiter_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(ProjectId::random()),
                Fx::message(ARBITER_LINE),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        assert_eq!(flag(&args(&seen), "--model").as_deref(), Some("fable"));
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
        assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
        assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
        assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
        assert!(!seen.contains(&f.key), "{seen}");
    }

    #[tokio::test]
    async fn a_review_session_beside_an_arbiter_keeps_the_fleet_model_and_the_read_tool() {
        let f = Fx::new(ARBITER_SCRIPT).await;
        let project = ProjectId::random();

        let id = f
            .sessions
            .start_review_session(
                WorkspaceId::random(),
                f.worktree.path(),
                review(project),
                None,
                f.line(),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let args = args(&seen);
        assert_eq!(flag(&args, "--model").as_deref(), Some(MODEL), "{args:?}");
        assert_eq!(flag(&args, "--tools").as_deref(), Some("Read"), "{args:?}");
    }
}

mod director {
    use super::*;

    const DIRECTOR_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";

    fn flag(args: &[String], name: &str) -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .map(|i| args[i + 1].clone())
    }

    #[tokio::test]
    async fn a_director_starts_as_an_arbiter_does_with_its_own_first_message() {
        let f = Fx::new(DIRECTOR_SCRIPT).await;
        let project = ProjectId::random();
        let line = crate::factory::director::first_message();

        let id = f
            .sessions
            .start_director_session(
                WorkspaceId::random(),
                f.worktree.path(),
                ArbiterStart {
                    project,
                    effort: EFFORT.into(),
                },
                Fx::message(&line),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let args = args(&seen);
        assert_eq!(flag(&args, "--model").as_deref(), Some("fable"), "{args:?}");
        assert_eq!(
            flag(&args, "--tools").as_deref(),
            Some("Read,Grep,Glob"),
            "{args:?}"
        );
        assert_eq!(
            flag(&args, "--setting-sources").as_deref(),
            Some(""),
            "{args:?}"
        );
        assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
        assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
        assert!(!seen.contains(TOKEN), "{seen}");
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert_eq!(typed, line);
        assert_eq!(f.sessions.is_factory(id), Some(project));
        assert!(f.sessions.is_gate_session(id));
    }
}

mod director_thread;

mod told;

mod thread_start;

mod agent_credit {
    use super::*;

    fn credit_once(f: &Fx, id: SessionId) {
        let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
        assert_eq!(text.matches("\"attribution\"").count(), 1, "{text}");
        let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            settings["attribution"],
            serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{settings}"
        );
    }

    #[tokio::test]
    async fn a_manual_start_writes_settings_that_credit_no_agent_once() {
        let f = Fx::new("- wait_input\n").await;

        let id = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();

        credit_once(&f, id);
    }

    #[tokio::test]
    async fn a_scheduled_start_writes_settings_that_credit_no_agent_once() {
        let f = Fx::new("- wait_input\n").await;

        let id = f
            .sessions
            .start_with(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                Some("update the dependencies"),
            )
            .await
            .unwrap();

        credit_once(&f, id);
    }

    #[tokio::test]
    async fn a_factory_start_writes_settings_that_credit_no_agent_once() {
        let f = Fx::new("- wait_input\n").await;

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        credit_once(&f, id);
    }
}

mod settled_sessions {
    use super::*;

    fn bodies(f: &Fx, id: SessionId) -> Vec<Session> {
        let store = f.store.lock().unwrap();
        store
            .since(f.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Session(r) if r.body.id == id => Some(r.body),
                _ => None,
            })
            .collect()
    }

    fn kept(f: &Fx, id: SessionId) -> Session {
        f.store.lock().unwrap().session(id).unwrap().unwrap().body
    }

    fn run() -> RunId {
        RunId::new("acme/widgets", 2056, 1).unwrap()
    }

    async fn start_build(f: &Fx) -> SessionId {
        f.sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                FactoryStart {
                    run: Some(run()),
                    ..f.start_for(ProjectId::random())
                },
                f.line(),
            )
            .await
            .unwrap()
    }

    fn worktree(f: &Fx) -> String {
        f.worktree.path().to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn a_factory_session_with_no_run_records_no_folder_and_no_conversation() {
        let f = Fx::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- exit: 0
",
        )
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the session to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;

        let bodies = bodies(&f, id);
        assert!(!bodies.is_empty());
        for body in bodies {
            assert_eq!(
                (body.folder, body.conversation, body.transcript, body.run),
                (None, None, None, None)
            );
        }
    }

    #[tokio::test]
    async fn a_build_sessions_first_record_names_its_run_and_its_worktree() {
        let f = Fx::new("- wait_input\n").await;

        let id = start_build(&f).await;

        let first = bodies(&f, id).into_iter().next().unwrap();
        assert_eq!(
            (first.run, first.folder, first.conversation),
            (Some(run()), Some(worktree(&f)), None)
        );
    }

    #[tokio::test]
    async fn a_build_session_records_its_newest_conversation_and_keeps_it_past_exit_and_a_restart()
    {
        let mut f = Fx::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: UserPromptSubmit, session_id: '', transcript_path: /t/c.jsonl}
- hook: {event: UserPromptSubmit, session_id: '-x', transcript_path: /t/d.jsonl}
- exit: 0
",
        )
        .await;
        let id = start_build(&f).await;

        until("the session to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;

        let ended = kept(&f, id);
        assert_eq!(
            (
                ended.conversation.as_deref(),
                ended.transcript.as_deref(),
                ended.folder.clone(),
                ended.run.clone()
            ),
            (
                Some("conv-b"),
                Some("/t/b.jsonl"),
                Some(worktree(&f)),
                Some(run())
            )
        );

        f.restart().await;

        let after = kept(&f, id);
        assert_eq!(
            (
                after.conversation,
                after.transcript,
                after.folder,
                after.run
            ),
            (
                Some("conv-b".to_owned()),
                Some("/t/b.jsonl".to_owned()),
                Some(worktree(&f)),
                Some(run())
            )
        );
    }

    #[tokio::test]
    async fn a_build_sessions_prompt_is_written_when_its_state_stays_and_keeps_its_since() {
        let f = Fx::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
        )
        .await;
        let id = start_build(&f).await;
        f.shown(id, |text| text.contains("SAW-A")).await;
        until("the first prompt's conversation", || {
            kept(&f, id).conversation.as_deref() == Some("conv-a")
        })
        .await;
        let a = kept(&f, id);

        f.terminals
            .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
            .await
            .unwrap();
        until("the second prompt's conversation", || {
            kept(&f, id).conversation.as_deref() == Some("conv-b")
        })
        .await;

        let b = kept(&f, id);
        assert_eq!(
            (b.state, b.since, b.transcript.as_deref()),
            (a.state, a.since, Some("/t/b.jsonl"))
        );
    }

    #[tokio::test]
    async fn a_build_sessions_prompt_whose_capture_cannot_be_written_at_first_is_written_on_the_next_try_after_one_step()
     {
        let f = Fx::new(
            "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
        )
        .await;
        let id = start_build(&f).await;
        f.shown(id, |text| text.contains("SAW-A")).await;
        until("the first prompt's conversation and turn", || {
            kept(&f, id).conversation.as_deref() == Some("conv-a")
                && f.turn_of(id).is_some_and(|t| t.prompts == 1)
        })
        .await;
        let a = kept(&f, id);
        f.store.lock().unwrap().fail(Op::Apply("session"), 1);

        f.terminals
            .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
            .await
            .unwrap();
        until("the second prompt's conversation and turn", || {
            kept(&f, id).conversation.as_deref() == Some("conv-b")
                && f.turn_of(id).is_some_and(|t| t.prompts == 2)
        })
        .await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
        let b = kept(&f, id);
        assert_eq!(
            (b.state, b.since, b.transcript.as_deref()),
            (a.state, a.since, Some("/t/b.jsonl"))
        );
        assert_eq!(f.turn_of(id).unwrap().prompts, 2);
        assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 2);
    }

    #[tokio::test]
    async fn a_build_sessions_prompt_that_starts_its_turn_writes_one_record_with_its_state_and_conversation()
     {
        let f = Fx::new(
            "
- hook: {event: SessionStart}
- print: READY
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
",
        )
        .await;
        let id = start_build(&f).await;
        f.shown(id, |text| text.contains("READY")).await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let before = f
            .store
            .lock()
            .unwrap()
            .session(id)
            .unwrap()
            .unwrap()
            .version;

        f.terminals
            .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
            .await
            .unwrap();
        f.shown(id, |text| text.contains("SAW-A")).await;
        until("the prompt's conversation", || {
            kept(&f, id).conversation.as_deref() == Some("conv-a")
        })
        .await;

        let after = f.store.lock().unwrap().session(id).unwrap().unwrap();
        assert_eq!(
            (
                after.version,
                after.body.state,
                after.body.transcript.as_deref()
            ),
            (before + 1, SessionState::Working, Some("/t/a.jsonl"))
        );
    }
}

mod project_builder;

mod skills_hub;

mod sandboxed;

#[cfg(target_os = "linux")]
mod two_terminals;

mod factory_resume {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider, RunId,
    };
    use foundry_proto::ids::AccountId;
    use foundry_proto::record::SessionAccount;

    use super::*;
    use crate::accounts::key_name;
    use crate::sessions::Resume;

    pub(super) fn resume_of(workspace: WorkspaceId, from: SessionId) -> Resume {
        Resume {
            workspace,
            model: "old-model".into(),
            from,
            name: Some("kept".into()),
            folder: Some("/work/folder".into()),
            conversation: "conv-a".into(),
            transcript: None,
            account: None,
            provider: Provider::Claude,
            review: None,
            gate: None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_end_that_comes_while_a_resumed_start_waits_for_the_trust_lock_wins() {
        let f = Arc::new(Fx::new("- wait_input\n").await);
        let project = ProjectId::random();
        let resume = resume_of(WorkspaceId::random(), SessionId::random());
        let (release, holder) = hold_trust(&f);
        let start = tokio::spawn({
            let (f, resume) = (f.clone(), resume.clone());
            async move {
                f.sessions
                    .start_factory_resumed(
                        f.worktree.path(),
                        &resume,
                        f.start_for(project),
                        f.line(),
                        None,
                    )
                    .await
            }
        });
        until("the start's settings file", || settings_files(&f) == 1).await;

        f.sessions.end_factory(resume.workspace).await.unwrap();
        release.send(()).unwrap();
        holder.join().unwrap();

        let result = start.await.unwrap();
        assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn an_antigravity_session_is_not_resumed_as_a_build_session() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let resume = Resume {
            provider: Provider::Antigravity,
            account: None,
            ..resume_of(WorkspaceId::random(), SessionId::random())
        };

        let refused = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                None,
            )
            .await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            said,
            "this build cannot start or resume a session on this agent here."
        );
        f.assert_nothing_left(&f.sessions, project);
        assert!(!f.data.path().join("agy").exists());
        let written = f.store.lock().unwrap().since(f.me, 0).unwrap();
        assert!(
            !written
                .iter()
                .any(|record| matches!(record, AnyRecord::Session(_) | AnyRecord::Terminal(_)))
        );
    }

    #[tokio::test]
    async fn a_grok_session_is_not_resumed_as_a_build_session() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let resume = Resume {
            provider: Provider::Grok,
            account: None,
            ..resume_of(WorkspaceId::random(), SessionId::random())
        };

        let refused = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                None,
            )
            .await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(said, "This build cannot run Grok yet.");
        f.assert_nothing_left(&f.sessions, project);
        let written = f.store.lock().unwrap().since(f.me, 0).unwrap();
        assert!(
            !written
                .iter()
                .any(|record| matches!(record, AnyRecord::Session(_) | AnyRecord::Terminal(_)))
        );
    }

    #[tokio::test]
    async fn a_codex_build_is_resumed_on_its_agent_and_account() {
        let f = Fx::new("- hook: {event: SessionStart}\n- print_args\n- wait_input\n").await;
        f.sessions.login().hold(f.me, f.store.clone(), None);
        let home = tempfile::tempdir().unwrap();
        let id = AccountId::random();
        let key = AccountRecord {
            kind: AccountKind::ApiKey,
            id,
            owner: f.me,
            provider: Provider::Codex,
            identity: IdentityKey::new("key", &id.to_string()),
            email: "Work key".into(),
            plan: Plan::default(),
            directory: home.path().display().to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(key.clone()))
            .unwrap();
        f.secrets.set(&key_name(id), "a-stored-key").unwrap();
        let project = ProjectId::random();
        let resume = Resume {
            provider: Provider::Codex,
            account: Some(SessionAccount {
                identity: key.identity.clone(),
                directory: key.directory.clone(),
                past_gateway: false,
            }),
            ..resume_of(WorkspaceId::random(), SessionId::random())
        };

        let (id, _) = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                Some(31),
            )
            .await
            .unwrap();

        let session = f.store.lock().unwrap().session(id).unwrap().unwrap().body;
        assert_eq!(session.provider, Provider::Codex);
        assert_eq!(session.account, resume.account);
        assert_eq!(f.sessions.factory_sessions(project), [id]);
        assert!(codex::is_a_builds(&codex::profile_path(home.path(), id)));
        assert_eq!(asking_comment(&folder(&f.sessions.inner.dir, id)), Some(31));
    }

    #[tokio::test]
    async fn an_end_that_comes_before_a_resumed_start_has_its_launch_wins() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let resume = resume_of(WorkspaceId::random(), SessionId::random());
        let start = f.sessions.start_factory_resumed(
            f.worktree.path(),
            &resume,
            f.start_for(project),
            f.line(),
            None,
        );
        tokio::pin!(start);
        assert!(futures::poll!(&mut start).is_pending());
        assert_eq!(settings_files(&f), 0);

        f.sessions.end_factory(resume.workspace).await.unwrap();

        let result = start.await;
        assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn a_resumed_build_session_reopens_its_conversation_with_the_factory_flags_as_the_named_attempt()
     {
        let f = Fx::new(ENV_SCRIPT).await;
        let project = ProjectId::random();
        let workspace = WorkspaceId::random();
        let from = SessionId::random();
        let attempt = RunId::new("acme/widgets", 2057, 2).unwrap();

        let (id, terminal) = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume_of(workspace, from),
                FactoryStart {
                    run: Some(attempt.clone()),
                    ..f.start_for(project)
                },
                Fx::message("You were stopped as stuck. A person has resumed you."),
                Some(31),
            )
            .await
            .unwrap();

        let seen = f
            .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
            .await;
        let args = args(&seen);
        let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
        assert_eq!(args[at("--resume") + 1], "conv-a", "{args:?}");
        assert_eq!(args[at("--model") + 1], "old-model", "{args:?}");
        assert_eq!(args[at("--effort") + 1], EFFORT, "{args:?}");
        assert!(
            args.contains(&"--dangerously-skip-permissions".to_string()),
            "{args:?}"
        );
        assert!(args.contains(&"--add-dir".to_string()), "{args:?}");
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
        assert_eq!(value(&seen, "ASKPASS=").as_deref(), Some(TOKEN), "{seen}");

        assert_eq!(
            std::fs::read_to_string(f.mark_file(id)).unwrap(),
            format!("{project}\nbuild\n")
        );
        assert_eq!(asking_comment(f.mark_file(id).parent().unwrap()), Some(31));
        assert_eq!(f.sessions.is_factory(id), Some(project));
        let record = f.store.lock().unwrap().session(id).unwrap().unwrap();
        assert_eq!(record.body.terminal, terminal);
        assert_eq!(record.body.workspace, workspace);
        assert_eq!(record.body.run, Some(attempt));
        assert_eq!(record.body.resumed_from, Some(from));
        assert_eq!(record.body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(record.body.model, "old-model");
    }

    #[tokio::test]
    async fn a_resumed_build_session_is_refused_without_the_token_and_leaves_nothing() {
        let f = Fx::new(ENV_SCRIPT).await;
        let project = ProjectId::random();

        let refused = f
            .sessions
            .start_factory_resumed(
                f.worktree.path(),
                &resume_of(WorkspaceId::random(), SessionId::random()),
                FactoryStart {
                    login: "nobody".into(),
                    run: Some(RunId::new("acme/widgets", 2057, 2).unwrap()),
                    ..f.start_for(project)
                },
                Fx::message("You were stopped as stuck."),
                None,
            )
            .await
            .unwrap_err();

        assert!(!format!("{refused} {refused:?}").contains(TOKEN));
        f.assert_nothing_left(&f.sessions, project);
    }
}

mod council_seat;

mod gate_kept;

mod review_seat;

mod review_session;

mod seat_saved_output {
    use foundry_proto::factory::AccountStatus;
    use foundry_proto::settings::CouncilLens;

    use super::*;

    const IDLE: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";
    const OWN: &str = "0b7f3c52-6a0e-4a53-9a39-0a1b2c3d4e5f";
    const OTHER: &str = "9d2e8f10-1c4b-4c57-8f0e-6f7a8b9c0d1e";
    const ALLOW: &str = r#""permissionDecision":"allow""#;
    const DENY: &str = r#""permissionDecision":"deny""#;

    async fn seat(f: &Fx) -> SessionId {
        let start = CouncilStart {
            project: ProjectId::random(),
            lens: Some(CouncilLens::Correctness),
            label: "correctness".into(),
            provider: Provider::Claude,
            model: MODEL.into(),
            effort: EFFORT.into(),
            account: None,
            added: None,
            repo: None,
        };
        let line = Fx::message("Review the change.");
        let id = f
            .sessions
            .start_council_session(WorkspaceId::random(), f.worktree.path(), start, line)
            .await
            .unwrap();
        f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        id
    }

    fn saved(config: &Path, worktree: &Path, conversation: &str) -> PathBuf {
        let project = std::fs::canonicalize(worktree)
            .unwrap()
            .to_str()
            .unwrap()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        let folder = config
            .join("projects")
            .join(project)
            .join(conversation)
            .join("tool-results");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("toolu_1.txt");
        std::fs::write(&file, "kept").unwrap();
        file
    }

    fn hold_default(f: &Fx, config: &Path) {
        f.sessions
            .login()
            .hold(f.me, f.store.clone(), Some(config.to_path_buf()));
    }

    async fn read(f: &Fx, id: SessionId, file: &Path) -> String {
        read_since(f, id, file, Instant::now()).await
    }

    async fn read_since(f: &Fx, id: SessionId, file: &Path, started: Instant) -> String {
        let inner = f.sessions.inner.clone();
        let live = inner.live(id).unwrap();
        let call = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": OWN,
            "tool_name": "Read",
            "tool_input": {"file_path": file},
        });
        let response = crate::sessions::hooks::answered(
            inner,
            live,
            crate::sessions::state::Hook::PreToolUse,
            call,
            started,
        )
        .await;
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    async fn allows(f: &Fx, id: SessionId, file: &Path) {
        let before = f.sessions.seat_reads_refused(id);
        let answer = read(f, id, file).await;
        assert!(answer.contains(ALLOW), "{answer}");
        assert_eq!(f.sessions.seat_reads_refused(id), before);
    }

    async fn refuses(f: &Fx, id: SessionId, file: &Path) {
        let before = f.sessions.seat_reads_refused(id);
        let answer = read(f, id, file).await;
        assert!(answer.contains(DENY), "{answer}");
        assert_eq!(f.sessions.seat_reads_refused(id), before + 1);
    }

    #[tokio::test]
    async fn a_seat_reads_its_own_under_the_daemons_default_folder_before_and_after_a_restart() {
        let mut f = Fx::new(IDLE).await;
        let config = f.data.path().join("claude-config");
        hold_default(&f, &config);
        let id = seat(&f).await;
        let own = saved(&config, f.worktree.path(), OWN);
        let other = saved(&config, f.worktree.path(), OTHER);
        let home = saved(&f.git_home.path().join(".claude"), f.worktree.path(), OWN);

        allows(&f, id, &own).await;
        refuses(&f, id, &other).await;
        refuses(&f, id, &home).await;
        f.restart().await;
        hold_default(&f, &config);
        allows(&f, id, &own).await;
        refuses(&f, id, &other).await;
        refuses(&f, id, &home).await;
    }

    #[tokio::test]
    async fn a_seat_on_an_account_reads_its_own_under_that_accounts_folder_only() {
        let mut f = Fx::new(IDLE).await;
        account_at_start::held(&mut f).await;
        let account = account_at_start::account(&f, "a@example.com", AccountStatus::Ready);
        let id = seat(&f).await;
        let default = f.data.path().join("default-login");
        let directory = Path::new(&account.directory);
        let own = saved(directory, f.worktree.path(), OWN);
        let other = saved(directory, f.worktree.path(), OTHER);
        let at_default = saved(&default, f.worktree.path(), OWN);

        allows(&f, id, &own).await;
        refuses(&f, id, &other).await;
        refuses(&f, id, &at_default).await;
        f.restart().await;
        hold_default(&f, &default);
        allows(&f, id, &own).await;
        refuses(&f, id, &other).await;
        refuses(&f, id, &at_default).await;
    }

    #[tokio::test]
    async fn a_read_is_answered_while_the_sessions_record_is_being_written() {
        let f = Fx::new(IDLE).await;
        let config = f.data.path().join("claude-config");
        hold_default(&f, &config);
        let id = seat(&f).await;
        let own = saved(&config, f.worktree.path(), OWN);
        let in_worktree = f.worktree.path().join("a.rs");
        std::fs::write(&in_worktree, "kept").unwrap();
        let live = f.sessions.inner.live(id).unwrap();
        let _written = live.body.lock().await;
        let almost_over = Instant::now()
            .checked_sub(Duration::from_millis(3500))
            .unwrap();

        for file in [&in_worktree, &own] {
            let answer = tokio::time::timeout(
                Duration::from_secs(10),
                read_since(&f, id, file, almost_over),
            )
            .await
            .expect("the read waits for the record's lock");
            assert!(answer.contains(ALLOW), "{answer}");
        }
        assert_eq!(f.sessions.seat_reads_refused(id), 0);
    }

    #[tokio::test]
    async fn a_director_thread_reads_its_own_and_no_other_sessions() {
        let f = Fx::new(IDLE).await;
        let folder = f.data.path().join("director/conversation");
        std::fs::create_dir_all(&folder).unwrap();
        let start = ThreadSessionStart {
            kind: ThreadSessionKind::Conversation,
            effort: EFFORT.into(),
        };
        let id = f
            .sessions
            .start_thread_session(WorkspaceId::random(), &folder, start, "Read and answer.")
            .await
            .unwrap();
        f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let config = f.data.path().join("claude-config");
        hold_default(&f, &config);
        let own = saved(&config, &folder, OWN);
        let other = saved(&config, &folder, OTHER);

        allows(&f, id, &own).await;
        refuses(&f, id, &other).await;
    }
}

mod issued_keys;

mod commit_identity;

mod project_login;

mod whole_suite_elsewhere {
    use super::*;

    const ALLOW: &str = r#""permissionDecision":"allow""#;
    const DENY: &str = r#""permissionDecision":"deny""#;
    const REASON: &str = "This session does not run the whole suite: it runs outside the \
                              session after you push. Run only the tests that cover what you \
                              changed, with `-p <crate> -E 'test(<name>)'`.";
    const RUNS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run --workspace > full.log 2>&1"}}
- print: asked-whole
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run -p foundryd -E 'test(x)'"}}
- print: asked-narrowed
- wait_input
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run --workspace > full.log 2>&1"}}
- print: asked-again
- wait_input
"#;

    fn between<'a>(seen: &'a str, from: &str, to: &str) -> &'a str {
        let (_, rest) = seen.split_once(from).unwrap();
        rest.split_once(to).unwrap().0
    }

    fn refused(answer: &str) {
        assert!(answer.contains(DENY), "{answer}");
        assert!(answer.contains(REASON), "{answer}");
        assert!(!answer.contains(ALLOW), "{answer}");
    }

    fn allowed(answer: &str) {
        assert!(answer.contains(ALLOW), "{answer}");
        assert!(!answer.contains(DENY), "{answer}");
    }

    fn build(f: &Fx, suite_elsewhere: bool) -> FactoryStart {
        FactoryStart {
            suite_elsewhere,
            ..f.start_for(ProjectId::random())
        }
    }

    async fn started(f: &Fx, suite_elsewhere: bool) -> SessionId {
        let start = build(f, suite_elsewhere);
        f.sessions
            .start_factory(WorkspaceId::random(), f.worktree.path(), start, f.line())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_build_told_so_is_refused_the_whole_suite_before_and_after_a_restart() {
        let mut f = Fx::new(RUNS).await;
        let id = started(&f, true).await;

        let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
        refused(between(&seen, "PROMPT=", "asked-whole"));
        allowed(between(&seen, "asked-whole", "asked-narrowed"));
        assert_eq!(f.state(id), Some(SessionState::Working));

        f.restart().await;
        f.type_keys(id, b"\n".to_vec()).await;
        let seen = f.shown(id, |t| t.contains("asked-again")).await;
        refused(between(&seen, "asked-narrowed", "asked-again"));
    }

    #[tokio::test]
    async fn a_resumed_build_told_so_is_refused_the_whole_suite() {
        let f = Fx::new(RUNS).await;
        let resume = factory_resume::resume_of(WorkspaceId::random(), SessionId::random());
        let start = build(&f, true);
        let (id, _) = f
            .sessions
            .start_factory_resumed(f.worktree.path(), &resume, start, f.line(), None)
            .await
            .unwrap();

        let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
        refused(between(&seen, "PROMPT=", "asked-whole"));
        allowed(between(&seen, "asked-whole", "asked-narrowed"));
    }

    #[tokio::test]
    async fn a_build_whose_suite_is_its_own_is_allowed_it() {
        let f = Fx::new(RUNS).await;
        let id = started(&f, false).await;

        let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
        allowed(between(&seen, "PROMPT=", "asked-whole"));
    }

    #[tokio::test]
    async fn a_gate_session_is_allowed_it() {
        let f = Fx::new(RUNS).await;
        let gate = GateStart {
            project: ProjectId::random(),
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
        };
        let id = f
            .sessions
            .start_gate_session(WorkspaceId::random(), f.worktree.path(), gate, f.line())
            .await
            .unwrap();

        let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
        allowed(between(&seen, "PROMPT=", "asked-whole"));
    }
}

mod ran_model {
    use super::*;

    #[tokio::test]
    async fn a_factory_session_records_the_version_that_ran_and_never_a_subagents() {
        let f = Fx::new(
            "
- hook: {event: SessionStart}
- hook: {event: PostToolUse, tool_name: Bash}
- wait_input
- hook: {event: PostToolUse, tool_name: Bash, model: claude-opus-5-6}
- wait_input
- hook: {event: PostToolUse, tool_name: Bash, model: claude-sonnet-5-6, agent_id: a2b86f9ab36581028}
- hook: {event: Stop, last_assistant_message: done, model: claude-opus-5-6}
- wait_input
",
        )
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let body = || {
            let store = f.store.lock().unwrap();
            let mine = store.sessions_of(f.me).unwrap();
            mine.into_iter().find(|r| r.body.id == id).unwrap().body
        };
        until("the first tool", || body().state == SessionState::Working).await;
        let since = body().since;
        assert_eq!(body().ran_model, None);

        f.type_keys(id, b"\r".to_vec()).await;
        until("the version", || body().ran_model.is_some()).await;
        assert_eq!(body().ran_model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(body().state, SessionState::Working);
        assert_eq!(body().since, since);

        f.type_keys(id, b"\r".to_vec()).await;
        until("the turn to end", || body().state == SessionState::Idle).await;
        assert_eq!(body().ran_model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(body().model, MODEL);
    }
}

mod factory_session_tools {
    use super::*;

    const ALLOW: &str = r#""permissionDecision":"allow""#;
    const DENY: &str = r#""permissionDecision":"deny""#;
    const CALLS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-inside
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran
- hook: {event: PreToolUse, tool_name: Write, tool_input: {file_path: ../sibling.rs}}
- print: wrote-outside
- hook: {event: PreToolUse, tool_name: Teleport, tool_input: {}}
- print: unknown-tool
- hook: {event: PreSkillShellCommand, tool_name: Bash, tool_input: {command: ls}}
- print: skill-command
- wait_input
- hook: {event: PreToolUse, tool_name: Write, tool_input: {file_path: ../sibling.rs}}
- print: after-restart
- wait_input
"#;

    fn after<'a>(seen: &'a str, from: &str, to: &str) -> &'a str {
        let rest = seen.split_once(from).map_or(seen, |(_, rest)| rest);
        rest.split_once(to).map_or(rest, |(before, _)| before)
    }

    #[tokio::test]
    async fn a_builds_calls_are_answered_through_its_own_hook_and_after_a_restart() {
        let mut f = Fx::new(CALLS).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f.shown(id, |t| t.contains("skill-command")).await;
        for (from, to) in [
            ("PROMPT=", "read-inside"),
            ("read-inside", "ran"),
            ("unknown-tool", "skill-command"),
        ] {
            let printed = after(&seen, from, to);
            assert!(printed.contains(ALLOW), "{to}: {seen}");
            assert!(!printed.contains(DENY), "{to}: {seen}");
        }
        let wrote = after(&seen, "ran", "wrote-outside");
        assert!(wrote.contains(DENY), "{seen}");
        assert!(wrote.contains("../sibling.rs"), "{seen}");
        let unknown = after(&seen, "wrote-outside", "unknown-tool");
        assert!(unknown.contains(DENY), "{seen}");
        assert!(unknown.contains("Teleport"), "{seen}");
        assert_eq!(f.sessions.seat_reads_refused(id), 0);

        f.restart().await;
        f.type_keys(id, b"\n".to_vec()).await;
        let seen = f.shown(id, |t| t.contains("after-restart")).await;
        let wrote = after(&seen, "skill-command", "after-restart");
        assert!(wrote.contains(DENY), "{seen}");
    }

    #[tokio::test]
    async fn a_review_session_reads_its_worktree_and_runs_and_writes_nothing() {
        let f = Fx::new(CALLS).await;
        let id = f
            .sessions
            .start_review_session(
                WorkspaceId::random(),
                f.worktree.path(),
                GateStart {
                    project: ProjectId::random(),
                    model: MODEL.into(),
                    effort: EFFORT.into(),
                    run: None,
                },
                None,
                f.line(),
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| t.contains("skill-command")).await;
        assert!(
            after(&seen, "PROMPT=", "read-inside").contains(ALLOW),
            "{seen}"
        );
        let refused = after(&seen, "read-inside", "skill-command");
        assert_eq!(refused.matches(DENY).count(), 4, "{seen}");
        assert!(!refused.contains(ALLOW), "{seen}");
        assert!(refused.contains("inline shell command"), "{seen}");
    }

    const FETCHES: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://127.0.0.1/", prompt: p}}
- print: by-loopback
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://localhost/", prompt: p}}
- print: by-localhost
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://worker-one/", prompt: p}}
- print: by-fleet-name
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://192.0.2.7/", prompt: p}}
- print: by-fleet-address
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://198.51.100.4/", prompt: p}}
- print: by-outside
- wait_input
"#;

    #[tokio::test]
    async fn a_builds_fetch_of_the_fleet_or_this_machine_is_refused_and_an_outside_one_allowed() {
        let f = Fx::new(FETCHES).await;
        {
            let mut store = f.store.lock().unwrap();
            let mut shared = store.settings().unwrap();
            shared.seq += 1;
            shared.machines = vec![foundry_proto::settings::Machine {
                id: MachineId::random(),
                name: "worker-one".into(),
                address: "192.0.2.7".into(),
                key: foundry_proto::hex::Hex::default(),
            }];
            store.apply_settings(shared).unwrap();
        }
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f.shown(id, |t| t.contains("by-outside")).await;
        for (from, to, host) in [
            ("PROMPT=", "by-loopback", "127.0.0.1 is this machine"),
            ("by-loopback", "by-localhost", "localhost is this machine"),
            (
                "by-localhost",
                "by-fleet-name",
                "worker-one is this machine",
            ),
            (
                "by-fleet-name",
                "by-fleet-address",
                "192.0.2.7 is this machine",
            ),
        ] {
            let printed = after(&seen, from, to);
            assert!(printed.contains(DENY), "{to}: {seen}");
            assert!(printed.contains(host), "{to}: {seen}");
            assert!(!printed.contains(ALLOW), "{to}: {seen}");
        }
        let outside = after(&seen, "by-fleet-address", "by-outside");
        assert!(outside.contains(ALLOW), "{seen}");
        assert!(!outside.contains(DENY), "{seen}");
    }

    const UNCHECKED: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- print: started
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-damaged
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran-damaged
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-missing
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran-missing
- wait_input
"#;

    #[tokio::test]
    async fn a_build_whose_roots_are_damaged_or_gone_is_allowed_nothing() {
        let f = Fx::new(UNCHECKED).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.shown(id, |t| t.contains("started")).await;
        let roots = folder(&f.sessions_dir(), id).join(claude::REACH);

        std::fs::write(&roots, r#"{"worktree":"#).unwrap();
        f.type_keys(id, b"\n".to_vec()).await;
        let seen = f.shown(id, |t| t.contains("ran-damaged")).await;
        for (from, to) in [("started", "read-damaged"), ("read-damaged", "ran-damaged")] {
            let printed = after(&seen, from, to);
            assert!(printed.contains(DENY), "{to}: {seen}");
            assert!(
                printed.contains("could not read this session's roots"),
                "{to}: {seen}"
            );
            assert!(!printed.contains(ALLOW), "{to}: {seen}");
        }

        std::fs::remove_file(&roots).unwrap();
        f.type_keys(id, b"\n".to_vec()).await;
        let seen = f.shown(id, |t| t.contains("ran-missing")).await;
        for (from, to) in [
            ("ran-damaged", "read-missing"),
            ("read-missing", "ran-missing"),
        ] {
            let printed = after(&seen, from, to);
            assert!(printed.contains(DENY), "{to}: {seen}");
            assert!(!printed.contains(ALLOW), "{to}: {seen}");
        }
    }
}

mod the_starts_provider {
    use super::*;
    use foundry_proto::factory::Provider;

    #[tokio::test]
    async fn a_launch_carries_the_agent_its_start_named() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let skill = at("home/.claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::create_dir_all(at("work")).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(Store::open(at("foundry.db")).unwrap()));
        let terminals = Terminals::new(me, store.clone(), dir.path(), "no-holder".into());
        let config = Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["claude".into()],
            claude_json: at("home/.claude.json"),
            hook_port: 0,
            gateway_url: None,
            sandbox: None,
        };
        let secrets = Arc::new(Kept::new(MemorySecrets::default()));
        secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        let sessions = Sessions::new(me, store, Arc::new(terminals), dir.path(), config)
            .with_git_home(at("home"))
            .with_secrets(secrets);
        for provider in [Provider::Codex, Provider::Claude] {
            let start = FactoryStart {
                builder: String::new(),
                project: ProjectId::random(),
                login: LOGIN.into(),
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
                suite_elsewhere: false,
                provider,
            };
            let launch = local_launch(&sessions.inner, &at("work"), start, 0, None)
                .await
                .unwrap();
            assert_eq!(launch.provider, provider);
        }
    }
}

mod codex_builds;
