use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use foundry_proto::factory::{AccountRecord, IdentityKey, Provider};
use foundry_proto::ids::MachineId;
use foundry_proto::messages::{ACCOUNTS_SINCE, PeerMessage};
use foundry_proto::settings::Machine;
use foundryd::accounts::{GrokHome, SignIns};
use foundryd::api::{self, Api};
use foundryd::coordinator::Coordinator;
use foundryd::secrets::{FileSecrets, Secrets as _};
use foundryd::sessions::{self, Sessions};
use foundryd::store::Store;
use foundryd::sync::{Conn, Dialer, Peers};
use foundryd::terminals::Terminals;
use foundryd::workspaces::Workspaces;
use futures::future::BoxFuture;
use serde_json::Value;
use tempfile::TempDir;
use tokio::task::JoinHandle;

use crate::*;

const WAIT: Duration = Duration::from_secs(20);

const TOKEN: &str = "sk-ant-oat01-FleetSignInFixture0123456789abcdefABCDEF";

const CODEX_SCRIPT: &str = "
- hook: {event: SessionStart}
- first_prompt
- wait_input
";

const AGY_SCRIPT: &str = "
- sign_in
- wait_prompt
";

const GROK_SCRIPT: &str = "
- wait_prompt
";

const GROK: &str = r#"#!/bin/sh
here=$(dirname "$0")
{ printf 'GROK RUN %s\n' "$(printf '%s' "$*" | tr '\n' ' ')"; env; } >> "$here/grok-env"
exec 'AGENT' grok --script "$here/../grok.yaml" "$@"
"#;

pub(crate) fn built(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().and_then(Path::parent).unwrap().join(name);
    assert!(
        path.exists(),
        "{} is not built: run `cargo test --workspace`",
        path.display()
    );
    path
}

fn status(email: &str) -> String {
    serde_json::json!({
        "loggedIn": true,
        "authMethod": "claude.ai",
        "apiProvider": "firstParty",
        "email": email,
        "orgId": "ORG",
        "orgName": "Org",
        "subscriptionType": "max",
        "planTier": "default_claude_max_5x",
        "accessToken": TOKEN,
    })
    .to_string()
}

pub(crate) struct Served {
    addr: SocketAddr,
    pub(crate) data: TempDir,
    pub(crate) terminals: Arc<Terminals>,
    pub(crate) sessions: Arc<Sessions>,
    server: JoinHandle<()>,
    hooks: JoinHandle<()>,
    marking: JoinHandle<()>,
    secrets: Arc<FileSecrets>,
}

impl Drop for Served {
    fn drop(&mut self) {
        use std::io::Write as _;
        self.server.abort();
        self.hooks.abort();
        self.marking.abort();
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals").join("held")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
            }
        }
    }
}

impl Served {
    pub(crate) async fn of(daemon: &Daemon, email: &str) -> Self {
        Self::over(
            daemon.id,
            daemon.store.clone(),
            daemon.peers.clone(),
            daemon.coordinator(),
            email,
        )
        .await
    }

    pub(crate) async fn over(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
        email: &str,
    ) -> Self {
        let data = tempfile::Builder::new()
            .prefix("fs")
            .tempdir_in("/tmp")
            .unwrap();
        let bin = data.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("answer"), status(email)).unwrap();
        let claude = bin.join("claude");
        std::fs::write(
            &claude,
            "#!/bin/sh\n\
             here=$(dirname \"$0\")\n\
             case \"$1 $2\" in\n\
             \"auth login\")\n\
               while [ -f \"$here/waits\" ]; do sleep 0.05; done\n\
               cp \"$here/answer\" \"$CLAUDE_CONFIG_DIR/status.json\"\n\
               printf 'signed in\\n'\n\
               exit 0 ;;\n\
             \"auth status\")\n\
               if [ -f \"$CLAUDE_CONFIG_DIR/status.json\" ]; then cat \"$CLAUDE_CONFIG_DIR/status.json\"; exit 0; fi\n\
               printf '{\"loggedIn\": false}'\n\
               exit 1 ;;\n\
             esac\n\
             exit 2\n",
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = data.path().join("codex.yaml");
        std::fs::write(&script, CODEX_SCRIPT).unwrap();
        let codex = vec![
            built("foundry-fake-agent").display().to_string(),
            "codex".into(),
            "--script".into(),
            script.display().to_string(),
        ];
        let script = data.path().join("agy.yaml");
        std::fs::write(&script, AGY_SCRIPT).unwrap();
        let agy = vec![
            "env".into(),
            format!("HOME={}", data.path().join("agy-home").display()),
            built("foundry-fake-agent").display().to_string(),
            "agy".into(),
            "--script".into(),
            script.display().to_string(),
        ];
        std::fs::write(data.path().join("grok.yaml"), GROK_SCRIPT).unwrap();
        let grok = bin.join("grok");
        let agent = built("foundry-fake-agent").display().to_string();
        std::fs::write(&grok, GROK.replace("AGENT", &agent)).unwrap();
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
        let grok = vec![grok.display().to_string()];
        let hook_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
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
                codex,
                agy: agy.clone(),
                grok: grok.clone(),
                foundryd: built("foundryd"),
                claude: vec!["false".into()],
                claude_json: data.path().join(".claude.json"),
                hook_port: hook_listener.local_addr().unwrap().port(),
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            },
        ));
        let sign_ins = SignIns::new(
            me,
            &data.path().join("home"),
            vec![claude.display().to_string()],
            store.clone(),
            terminals.clone(),
            coordinator,
        )
        .with_agy(agy)
        .with_grok(
            grok,
            GrokHome {
                env: sessions::grok::env,
                wrapped: sessions::grok::wrapped,
                write_hooks: |home| {
                    sessions::grok::write_hooks(home).map_err(std::io::Error::other)
                },
            },
        );
        let secrets = Arc::new(FileSecrets::new(data.path().join("secrets.json")));
        let keys = api::accounts::provider_keys(
            me,
            &data.path().join("home"),
            store.clone(),
            secrets.clone(),
        );
        let login = sessions.login();
        login.hold(me, store.clone(), None);
        login.set_keys(keys.clone());
        login.set_secrets(secrets.clone());
        let marking = tokio::spawn(login.run());
        let hook_router = sessions.router();
        let hooks = tokio::spawn(async move {
            axum::serve(
                hook_listener,
                hook_router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let api = Api::new(
            store,
            peers.clone(),
            terminals.clone(),
            workspaces,
            sessions.clone(),
            Vec::new(),
        );
        let app = api::accounts::sign_in_router(api.clone(), sign_ins)
            .merge(api::accounts::key_router(api.clone(), keys, true))
            .merge(api::router(api));
        let listener = api::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        peers.serve_calls(addr, foundryd::api::carries);
        Self {
            addr,
            data,
            terminals,
            sessions,
            server,
            hooks,
            marking,
            secrets,
        }
    }

    fn waits(&self) {
        std::fs::write(self.data.path().join("bin").join("waits"), "").unwrap();
    }

    fn goes_on(&self) {
        std::fs::remove_file(self.data.path().join("bin").join("waits")).unwrap();
    }

    fn terminals_held(&self) -> usize {
        std::fs::read_dir(self.data.path().join("terminals").join("held")).map_or(0, |entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|end| end == "sock"))
                .count()
        })
    }

    fn accounts(&self) -> PathBuf {
        self.data.path().join("home").join("accounts")
    }

    pub(crate) async fn post(&self, path: &str, body: &str) -> (u16, String) {
        let url = format!("http://{}{path}", self.addr);
        let body = body.to_owned();
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build()
                .into();
            let mut answer = agent
                .post(url)
                .header("content-type", "application/json")
                .send(body.as_bytes())
                .unwrap();
            let text = answer.body_mut().read_to_string().unwrap();
            (answer.status().as_u16(), text)
        })
        .await
        .unwrap()
    }

    async fn sign_in(&self, machine: MachineId) -> (String, String) {
        let (status, text) = self
            .post(
                &format!("/api/machines/{machine}/accounts/sign-in"),
                r#"{"provider":"claude"}"#,
            )
            .await;
        assert_eq!(status, 200, "{text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["sign_in", "terminal"], "{text}");
        (
            answer["sign_in"].as_str().unwrap().to_owned(),
            answer["terminal"].as_str().unwrap().to_owned(),
        )
    }

    pub(crate) async fn ended(&self, machine: MachineId, sign_in: &str) -> Value {
        let path = format!("/api/machines/{machine}/accounts/sign-in/{sign_in}");
        let started = tokio::time::Instant::now();
        loop {
            let (status, text) = self.post(&path, "").await;
            assert_eq!(status, 200, "{text}");
            let answer: Value = serde_json::from_str(&text).unwrap();
            if answer["state"] != "pending" {
                return answer;
            }
            assert!(started.elapsed() < WAIT, "the sign-in is still pending");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn accounts_held(daemon: &Daemon) -> Vec<AccountRecord> {
    lock(&daemon.store).accounts().unwrap()
}

fn order(daemon: &Daemon) -> Vec<IdentityKey> {
    daemon
        .settings()
        .accounts
        .providers
        .get(&Provider::Claude)
        .map(|held| held.order.clone())
        .unwrap_or_default()
}

fn signed_in(email: &str) -> Value {
    serde_json::json!({
        "state": "signed_in",
        "email": email,
        "plan": { "subscription": "max", "tier": "default_claude_max_5x" },
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_on_the_machine_serving_the_call_ends_in_its_own_record() {
    let logged = Logged::everywhere();
    let fleet = Fleet::start_coordinated(2);
    let a = &fleet.daemons[0];
    let served = Served::of(a, "here@example.com").await;

    let (sign_in, _terminal) = served.sign_in(a.id).await;
    assert_eq!(
        served.ended(a.id, &sign_in).await,
        signed_in("here@example.com")
    );

    let held = accounts_held(a);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].owner, a.id);
    assert_eq!(held[0].email, "here@example.com");
    assert_eq!(held[0].id.to_string(), sign_in);
    assert!(served.accounts().join(&sign_in).is_dir());
    until(WAIT, "the identity is in the shared order", || {
        order(a) == [IdentityKey::new("ORG", "here@example.com")]
    })
    .await;
    for record in a.dump() {
        assert!(!record.contains(TOKEN), "{record}");
    }
    assert!(!logged.text().contains(TOKEN), "the log holds the token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_naming_another_machine_runs_there_and_its_record_reaches_every_machine() {
    let logged = Logged::everywhere();
    let fleet = Fleet::start_coordinated(3);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    let on_b = Served::of(b, "b@example.com").await;
    until(WAIT, "A links to B", || {
        a.peers.linked().contains(&b.id) && a.peers.online().contains(&b.id)
    })
    .await;

    let (sign_in, _terminal) = on_a.sign_in(b.id).await;
    assert_eq!(on_a.ended(b.id, &sign_in).await, signed_in("b@example.com"));

    assert!(on_b.accounts().join(&sign_in).is_dir());
    assert!(!on_a.accounts().join(&sign_in).exists());
    for (i, daemon) in fleet.daemons.iter().enumerate() {
        until(WAIT, &format!("machine {i} holds B's account"), || {
            accounts_held(daemon)
                .iter()
                .any(|r| r.owner == b.id && r.email == "b@example.com")
        })
        .await;
    }
    let (status, text) = on_a
        .post(
            &format!(
                "/api/machines/{}/accounts/sign-in/{}",
                b.id,
                uuid::Uuid::new_v4()
            ),
            "",
        )
        .await;
    assert_eq!(status, 404, "{text}");
    for (i, daemon) in fleet.daemons.iter().enumerate() {
        for record in daemon.dump() {
            assert!(!record.contains(TOKEN), "machine {i}: {record}");
        }
    }
    assert!(!logged.text().contains(TOKEN), "the log holds the token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_naming_a_machine_that_is_cut_off_is_503_with_the_cause() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::of(a, "a@example.com").await;
    until(WAIT, "A links to B", || a.peers.online().contains(&b.id)).await;
    fleet.cut(1);
    until(WAIT, "A sees B's link down", || {
        !a.peers.linked().contains(&b.id)
    })
    .await;

    for (path, body) in [
        (
            format!("/api/machines/{}/accounts/sign-in", b.id),
            r#"{"provider":"claude"}"#,
        ),
        (
            format!(
                "/api/machines/{}/accounts/sign-in/{}",
                b.id,
                uuid::Uuid::new_v4()
            ),
            "",
        ),
    ] {
        let (status, text) = on_a.post(&path, body).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
    }
}

pub(crate) struct Counted(pub(crate) Arc<AtomicUsize>);

impl Dialer for Counted {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(io::Error::other("no links in this test")) })
    }
}

pub(crate) async fn speaks(peers: &Peers, old: MachineId, protocol: u16) -> Conn {
    let (near, far) = Conn::pair();
    let accepting = peers.clone();
    tokio::spawn(async move { accepting.accept(far).await });
    for message in [
        PeerMessage::Hello {
            protocol,
            machine: old,
            versions: Default::default(),
            factory_versions: Default::default(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol,
            records: Vec::new(),
        },
    ] {
        near.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    until(WAIT, "the old peer is heard from", || {
        peers.online().contains(&old)
    })
    .await;
    near
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_naming_a_peer_older_than_accounts_is_503_and_never_dialled() {
    let (me, old) = (MachineId::random(), MachineId::random());
    let dir = tempfile::tempdir().unwrap();
    let dials = Arc::new(AtomicUsize::new(0));
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    assert!(store.apply_settings(settings_for(&[me, old])).unwrap());
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(Counted(dials.clone())));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    peers.coordinate(coordinator.clone());
    let served = Served::over(me, store, peers.clone(), coordinator, "a@example.com").await;
    let _near = speaks(&peers, old, ACCOUNTS_SINCE - 1).await;

    for (path, body) in [
        (
            format!("/api/machines/{old}/accounts/sign-in"),
            r#"{"provider":"claude"}"#,
        ),
        (
            format!(
                "/api/machines/{old}/accounts/sign-in/{}",
                uuid::Uuid::new_v4()
            ),
            "",
        ),
    ] {
        let (status, text) = served.post(&path, body).await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
    }
    assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
    assert!(!served.accounts().exists());
}

mod cancelled_sign_in {
    use foundryd::accounts::NOT_SIGNED_IN;

    use super::*;

    fn path(machine: MachineId, sign_in: &str) -> String {
        format!("/api/machines/{machine}/accounts/sign-in/{sign_in}/cancel")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_sign_in_on_another_machine_is_cancelled_through_this_one_and_its_terminal_ends() {
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        until(WAIT, "A links to B", || {
            a.peers.linked().contains(&b.id) && a.peers.online().contains(&b.id)
        })
        .await;
        on_b.waits();
        let (sign_in, _terminal) = on_a.sign_in(b.id).await;
        until(WAIT, "B holds the sign-in's terminal", || {
            on_b.terminals_held() == 1
        })
        .await;
        assert_eq!(on_a.terminals_held(), 0);
        assert!(on_b.accounts().join(&sign_in).is_dir());

        let (status, text) = on_a.post(&path(b.id, &sign_in), "").await;

        assert_eq!(status, 200, "{text}");
        assert_eq!(
            on_a.ended(b.id, &sign_in).await,
            serde_json::json!({ "state": "failed", "reason": NOT_SIGNED_IN })
        );
        until(WAIT, "the terminal is gone from B", || {
            on_b.terminals_held() == 0
        })
        .await;
        assert!(!on_b.accounts().join(&sign_in).exists());
        assert!(accounts_held(b).is_empty());
        assert!(order(b).is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancel_that_names_an_ended_or_unknown_sign_in_on_another_machine_changes_nothing() {
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        until(WAIT, "A links to B", || {
            a.peers.linked().contains(&b.id) && a.peers.online().contains(&b.id)
        })
        .await;
        let (sign_in, _terminal) = on_a.sign_in(b.id).await;
        assert_eq!(on_a.ended(b.id, &sign_in).await, signed_in("b@example.com"));
        let held = accounts_held(b);
        assert_eq!(held.len(), 1, "{held:?}");
        on_b.waits();
        let (running, _terminal) = on_a.sign_in(b.id).await;

        let unknown = uuid::Uuid::new_v4().to_string();
        let (status, text) = on_a.post(&path(b.id, &unknown), "").await;
        assert_eq!(status, 404, "{text}");
        assert!(text.contains(&unknown), "{text}");
        let (status, text) = on_a.post(&path(b.id, &sign_in), "").await;
        assert_eq!(status, 409, "{text}");

        assert_eq!(on_a.ended(b.id, &sign_in).await, signed_in("b@example.com"));
        assert_eq!(accounts_held(b), held);
        assert!(on_b.accounts().join(&sign_in).is_dir());
        on_b.goes_on();
        assert_eq!(
            on_a.ended(b.id, &running).await,
            serde_json::json!({ "state": "duplicate", "email": "b@example.com" })
        );
    }
}

pub(crate) mod provider_keys {
    use foundry_proto::factory::AccountKind;
    use foundry_proto::messages::AGENT_PROVIDERS_SINCE;
    use foundry_proto::settings::{Edit, ReAddId};
    use foundryd::lister::Lister;
    use uuid::Uuid;

    use super::*;

    const KEY: &str = "sk-ant-api03-FleetMarkerKeyOne0123456789abcdef";
    const SECOND_KEY: &str = "sk-ant-api03-FleetMarkerKeyTwo0123456789abcdef";
    const PROXY: &str = "https://fleet-proxy-marker.test/v1";

    fn asks(id: Uuid, key: &str) -> String {
        serde_json::json!({
            "provider": "claude",
            "id": id,
            "label": "Work key",
            "key": key,
        })
        .to_string()
    }

    pub(super) fn path(machine: MachineId) -> String {
        format!("/api/machines/{machine}/accounts/key")
    }

    async fn add(from: &Served, machine: MachineId, id: Uuid, key: &str) -> AccountRecord {
        let (status, text) = from.post(&path(machine), &asks(id, key)).await;
        assert_eq!(status, 200, "{text}");
        assert!(!text.contains(key), "{text}");
        serde_json::from_str(&text).unwrap()
    }

    fn stored(on: &Served) -> Vec<String> {
        on.secrets
            .names()
            .unwrap()
            .into_iter()
            .filter(|name| name.starts_with("provider-"))
            .collect()
    }

    pub(super) fn held_key(on: &Served, record: &AccountRecord) -> Option<String> {
        on.secrets
            .get(&format!("provider-key:{}", record.id))
            .unwrap()
    }

    async fn remove(daemon: &Daemon, provider: Provider, identity: &IdentityKey) {
        daemon
            .coordinator()
            .edit(Edit::RemoveAccount {
                provider,
                identity: identity.clone(),
                removed: true,
                re_add: None::<ReAddId>,
            })
            .await
            .unwrap();
    }

    fn is_marked(daemon: &Daemon, record: &AccountRecord) -> bool {
        accounts_held(daemon)
            .iter()
            .any(|held| held.id == record.id && held.removed)
    }

    pub(crate) async fn linked(fleet: &Fleet) {
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        until(WAIT, "the machines link and know each other", || {
            a.peers.linked().contains(&b.id)
                && b.peers.linked().contains(&a.id)
                && a.peers.online().contains(&b.id)
                && b.peers.online().contains(&a.id)
        })
        .await;
    }

    fn holds_no_key(fleet: &Fleet, logged: &Logged) {
        for key in [KEY, SECOND_KEY, PROXY] {
            for (i, daemon) in fleet.daemons.iter().enumerate() {
                for record in daemon.dump() {
                    assert!(!record.contains(key), "machine {i}: {record}");
                }
            }
            assert!(!logged.text().contains(key), "the log holds a key");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_key_added_on_both_machines_and_removed_is_gone_from_both() {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let id = Uuid::new_v4();

        let here = add(&on_a, a.id, id, KEY).await;
        let there = add(&on_a, b.id, id, KEY).await;

        assert_eq!((here.owner, there.owner), (a.id, b.id));
        assert_eq!(here.identity, there.identity);
        assert_eq!(there.kind, AccountKind::ApiKey);
        assert_eq!(held_key(&on_a, &here).as_deref(), Some(KEY));
        assert_eq!(held_key(&on_b, &there).as_deref(), Some(KEY));
        assert_eq!((stored(&on_a).len(), stored(&on_b).len()), (1, 1));
        assert!(order(a).is_empty(), "adding a key changed the order");
        until(WAIT, "every machine holds both records", || {
            fleet.daemons.iter().all(|d| accounts_held(d).len() == 2)
        })
        .await;

        remove(a, Provider::Claude, &here.identity).await;

        until(WAIT, "both rows are marked and both keys are gone", || {
            is_marked(a, &here)
                && is_marked(b, &there)
                && stored(&on_a).is_empty()
                && stored(&on_b).is_empty()
        })
        .await;
        holds_no_key(&fleet, &logged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_machine_offline_at_the_removal_deletes_its_key_when_it_joins_and_a_new_account_stays()
     {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let id = Uuid::new_v4();
        let here = add(&on_a, a.id, id, KEY).await;
        let there = add(&on_a, b.id, id, KEY).await;
        fleet.cut(1);
        until(WAIT, "A sees B's link down", || {
            !a.peers.linked().contains(&b.id)
        })
        .await;

        remove(a, Provider::Claude, &here.identity).await;
        until(WAIT, "A deletes its key", || stored(&on_a).is_empty()).await;
        assert_eq!(held_key(&on_b, &there).as_deref(), Some(KEY));
        assert!(!is_marked(b, &there));
        let again = add(&on_a, a.id, Uuid::new_v4(), SECOND_KEY).await;
        assert_eq!(again.email, here.email);
        assert_ne!(again.identity, here.identity);

        fleet.heal(1);

        until(WAIT, "B marks its row and deletes its key", || {
            is_marked(b, &there) && stored(&on_b).is_empty()
        })
        .await;
        assert_eq!(stored(&on_a), [format!("provider-key:{}", again.id)]);
        assert_eq!(held_key(&on_a, &again).as_deref(), Some(SECOND_KEY));
        assert!(!is_marked(a, &again));
        holds_no_key(&fleet, &logged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_key_for_a_machine_that_is_cut_off_is_503_and_stored_nowhere() {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        fleet.cut(1);
        until(WAIT, "A sees B's link down", || {
            !a.peers.linked().contains(&b.id)
        })
        .await;

        let (status, text) = on_a.post(&path(b.id), &asks(Uuid::new_v4(), KEY)).await;

        assert_eq!(status, 503, "{text}");
        assert!(!text.contains(KEY), "{text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert!(answer["error"].is_string(), "{text}");
        assert!(stored(&on_a).is_empty() && stored(&on_b).is_empty());
        assert!(accounts_held(a).is_empty() && accounts_held(b).is_empty());
        holds_no_key(&fleet, &logged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_add_that_fails_on_one_machine_leaves_the_others_key_and_the_settings_as_they_were()
    {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let id = Uuid::new_v4();
        let here = add(&on_a, a.id, id, KEY).await;
        until(WAIT, "both machines hold A's record", || {
            fleet.daemons.iter().all(|d| accounts_held(d).len() == 1)
        })
        .await;
        fleet.cut(1);
        until(WAIT, "A sees B's link down", || {
            !a.peers.linked().contains(&b.id)
        })
        .await;
        let settings = (a.settings(), b.settings());

        let (status, text) = on_a.post(&path(b.id), &asks(id, KEY)).await;

        assert_eq!(status, 503, "{text}");
        assert!(!text.contains(KEY), "{text}");
        assert_eq!(held_key(&on_a, &here).as_deref(), Some(KEY));
        assert_eq!(stored(&on_a).len(), 1);
        assert!(stored(&on_b).is_empty());
        for daemon in [a, b] {
            assert_eq!(accounts_held(daemon), std::slice::from_ref(&here));
        }
        assert_eq!((a.settings(), b.settings()), settings);

        fleet.heal(1);
        linked(&fleet).await;
        let there = add(&on_a, b.id, id, KEY).await;
        assert_eq!(there.identity, here.identity);
        assert_eq!(held_key(&on_b, &there).as_deref(), Some(KEY));
        assert_eq!(held_key(&on_a, &here).as_deref(), Some(KEY));
        holds_no_key(&fleet, &logged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_endpoint_is_disabled_and_removed_as_a_key_is_and_its_url_is_in_no_record_or_answer()
    {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let body = serde_json::json!({
            "provider": "codex",
            "id": Uuid::new_v4(),
            "label": "Work proxy",
            "key": KEY,
            "url": PROXY,
        })
        .to_string();
        let mut added = Vec::new();
        for machine in [a.id, b.id] {
            let (status, text) = on_a.post(&path(machine), &body).await;
            assert_eq!(status, 200, "{text}");
            assert!(!text.contains(KEY) && !text.contains(PROXY), "{text}");
            added.push(serde_json::from_str::<AccountRecord>(&text).unwrap());
        }
        let (here, there) = (&added[0], &added[1]);
        assert_eq!(here.kind, AccountKind::Endpoint);
        for (on, record) in [(&on_a, here), (&on_b, there)] {
            let url = on.secrets.get(&format!("provider-url:{}", record.id));
            assert_eq!(url.unwrap().as_deref(), Some(PROXY));
            assert_eq!(held_key(on, record).as_deref(), Some(KEY));
        }
        until(WAIT, "every machine holds both records", || {
            fleet.daemons.iter().all(|d| accounts_held(d).len() == 2)
        })
        .await;

        a.coordinator()
            .edit(Edit::DisableAccount {
                provider: Provider::Codex,
                identity: here.identity.clone(),
                disabled: true,
            })
            .await
            .unwrap();
        until(WAIT, "every machine holds the endpoint as disabled", || {
            fleet.daemons.iter().all(|d| {
                d.settings()
                    .accounts
                    .providers
                    .get(&Provider::Codex)
                    .is_some_and(|held| held.disabled.contains(&here.identity))
            })
        })
        .await;
        assert_eq!((stored(&on_a).len(), stored(&on_b).len()), (2, 2));
        assert!(!is_marked(a, here) && !is_marked(b, there));

        remove(a, Provider::Codex, &here.identity).await;
        until(
            WAIT,
            "both rows are marked, both keys and URLs gone",
            || {
                is_marked(a, here)
                    && is_marked(b, there)
                    && stored(&on_a).is_empty()
                    && stored(&on_b).is_empty()
            },
        )
        .await;

        for machine in [a.id, b.id] {
            let (status, text) = on_a.post(&path(machine), &body).await;
            assert_eq!(status, 409, "{text}");
            assert!(!text.contains(KEY) && !text.contains(PROXY), "{text}");
        }
        assert!(stored(&on_a).is_empty() && stored(&on_b).is_empty());
        holds_no_key(&fleet, &logged);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_key_for_a_peer_older_than_agent_providers_is_503_and_never_sent() {
        let (me, old) = (MachineId::random(), MachineId::random());
        let dir = tempfile::tempdir().unwrap();
        let dials = Arc::new(AtomicUsize::new(0));
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert!(store.apply_settings(settings_for(&[me, old])).unwrap());
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(Counted(dials.clone())));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let served = Served::over(me, store, peers.clone(), coordinator, "a@example.com").await;
        let _near = speaks(&peers, old, AGENT_PROVIDERS_SINCE - 1).await;

        let (status, text) = served.post(&path(old), &asks(Uuid::new_v4(), KEY)).await;

        assert_eq!(status, 503, "{text}");
        assert!(!text.contains(KEY), "{text}");
        assert_eq!(dials.load(Ordering::SeqCst), 0, "a link was dialled");
        assert!(stored(&served).is_empty());
        assert!(!served.accounts().exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_machine_older_than_agent_providers_is_not_listed_once_a_key_is_added() {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let _on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let studio = Machine {
            id: MachineId::random(),
            name: "studio-mac".into(),
            address: "100.64.0.72".into(),
            key: Default::default(),
        };
        let lists = |daemon: &Daemon, machine: &Machine| {
            daemon
                .settings()
                .machines
                .iter()
                .any(|listed| listed.id == machine.id)
        };
        let keyless = Fleet::start_coordinated(1);
        let alone = &keyless.daemons[0];
        Lister::new(alone.coordinator(), alone.store.clone())
            .list(studio.clone(), Some(AGENT_PROVIDERS_SINCE - 1))
            .await
            .unwrap();
        assert!(lists(alone, &studio));

        add(&on_a, b.id, Uuid::new_v4(), KEY).await;
        until(WAIT, "both machines hold the key's record", || {
            fleet.daemons.iter().all(|d| accounts_held(d).len() == 1)
        })
        .await;

        let lister = Lister::new(a.coordinator(), a.store.clone());
        for older in [Some(AGENT_PROVIDERS_SINCE - 1), None] {
            let why = lister.list(studio.clone(), older).await.unwrap_err();
            assert!(
                why.ends_with("studio-mac runs an older Foundry. Update it, then add it again."),
                "{older:?}: {why}"
            );
            assert!(!lists(a, &studio) && !lists(b, &studio));
        }

        lister
            .list(studio.clone(), Some(AGENT_PROVIDERS_SINCE))
            .await
            .unwrap();
        until(WAIT, "both machines list the updated one", || {
            lists(a, &studio) && lists(b, &studio)
        })
        .await;
        holds_no_key(&fleet, &logged);
    }
}

pub(crate) mod codex_sessions {
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::{Edit, Project};
    use uuid::Uuid;

    use super::provider_keys::{held_key, linked, path};
    use super::*;

    const KEY: &str = "sk-fleet-codex-marker-0123456789abcdef";

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=Foundry Test",
                "-c",
                "user.email=test@foundry.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub(crate) async fn project(fleet: &Fleet, remotes: &Path) -> ProjectId {
        git(remotes, &["init", "-q", "--bare", "remote.git"]);
        git(remotes, &["clone", "-q", "remote.git", "src"]);
        let src = remotes.join("src");
        std::fs::write(src.join("README"), "demo\n").unwrap();
        git(&src, &["add", "."]);
        git(&src, &["commit", "-q", "-m", "first"]);
        git(&src, &["push", "-q", "origin", "main"]);
        let id = ProjectId::random();
        fleet.daemons[0]
            .coordinator()
            .edit(Edit::SetProject {
                project: Project {
                    id,
                    name: "demo".into(),
                    repo: remotes.join("remote.git").to_string_lossy().into_owned(),
                },
            })
            .await
            .unwrap();
        until(WAIT, "every machine holds the project", || {
            fleet
                .daemons
                .iter()
                .all(|d| d.settings().projects.iter().any(|held| held.id == id))
        })
        .await;
        id
    }

    pub(crate) async fn made(on: &Served, path: &str, body: Value) -> String {
        let (status, text) = on.post(path, &body.to_string()).await;
        assert_eq!(status, 201, "{path}: {text}");
        assert!(!text.contains(KEY), "{text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        answer["id"].as_str().unwrap().to_owned()
    }

    pub(crate) fn session(on: &Daemon, id: &str) -> Option<Record<Session>> {
        on.held(
            |record| matches!(record, AnyRecord::Session(held) if held.body.id.to_string() == id),
        )
        .map(|record| match record {
            AnyRecord::Session(held) => held,
            other => panic!("{other:?}"),
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_codex_session_starts_on_the_other_machine_on_the_key_that_machine_holds() {
        let logged = Logged::everywhere();
        let fleet = Fleet::start_coordinated(2);
        let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
        let on_a = Served::of(a, "a@example.com").await;
        let on_b = Served::of(b, "b@example.com").await;
        linked(&fleet).await;
        let remotes = tempfile::tempdir().unwrap();
        let project = project(&fleet, remotes.path()).await;
        let asks = serde_json::json!({
            "provider": "codex",
            "id": Uuid::new_v4(),
            "label": "Work key",
            "key": KEY,
        });
        let (status, text) = on_a.post(&path(b.id), &asks.to_string()).await;
        assert_eq!(status, 200, "{text}");
        assert!(!text.contains(KEY), "{text}");
        let account: AccountRecord = serde_json::from_str(&text).unwrap();
        assert_eq!((account.owner, account.provider), (b.id, Provider::Codex));
        assert_eq!(held_key(&on_b, &account).as_deref(), Some(KEY));
        assert_eq!(held_key(&on_a, &account), None);

        let workspace = made(
            &on_a,
            "/api/workspaces",
            serde_json::json!({
                "project": project,
                "base": "main",
                "name": "far work",
                "machine": b.id,
            }),
        )
        .await;
        let id = made(
            &on_a,
            &format!("/api/workspaces/{workspace}/sessions"),
            serde_json::json!({
                "model": "gpt-5.5",
                "provider": "codex",
                "prompt": "say hello",
            }),
        )
        .await;

        until(
            WAIT,
            "A shows the first prompt's hook was heard on B",
            || session(a, &id).is_some_and(|held| held.body.conversation.is_some()),
        )
        .await;
        let held = session(a, &id).unwrap();
        assert_eq!(held.owner, b.id);
        assert_eq!(held.body.provider, Provider::Codex);
        assert_eq!(
            held.body.account.map(|on| on.identity),
            Some(account.identity)
        );
        assert!(
            a.held(|r| r.owner() == a.id && matches!(r, AnyRecord::Session(_)))
                .is_none(),
            "A wrote no session record"
        );
        for daemon in &fleet.daemons {
            for record in daemon.dump() {
                assert!(!record.contains(KEY), "{record}");
            }
        }
        assert!(!logged.text().contains(KEY), "the log holds the key");
    }
}
