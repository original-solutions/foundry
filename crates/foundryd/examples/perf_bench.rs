use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use foundry_proto::factory::{
    FactoryBody, FactoryRecord, FactorySettings, FactoryStatus, MergeQueue, PoolMode, Priority,
    ProjectFactory, RunEvent, RunId,
};
use foundry_proto::hex::Hex;
use foundry_proto::ids::{
    LessonId, MachineId, ProjectId, ScheduleId, SessionId, SkillId, TerminalId, WorkspaceId,
};
use foundry_proto::messages::{TerminalSize, UiMessage};
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use foundry_proto::settings::{
    Hour, Lesson, Machine, Minute, Project, Schedule, SettingKey, SharedSettings, Skill, Stamp,
    StampKey, When,
};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::{Bytes as ProtoBytes, EpochMs};
use foundryd::api::{self, Api};
use foundryd::attention::Attention;
use foundryd::coordinator::{Coordinator, merge};
use foundryd::factory::ledger::Ledger;
use foundryd::factory::ledger::events::{Cause, CauseStep, Event};
use foundryd::factory::worker::StoreView;
use foundryd::secrets::{self, FileSecrets, Secrets};
use foundryd::sessions::{self, Sessions};
use foundryd::store::{Applied, Store};
use foundryd::sync::{Conn, Dialer, Peers};
use foundryd::terminals::Terminals;
use foundryd::workspaces::{Checkout, FactoryTag, Setup, Workspaces};
use futures::StreamExt as _;
use futures::future::BoxFuture;
use serde::Serialize;
use tempfile::TempDir;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[derive(Serialize)]
struct BenchResult {
    id: String,
    surface: String,
    unit: String,
    iterations: usize,
    p50_ms: f64,
    p95_ms: f64,
    mean_ms: f64,
    min_ms: f64,
    max_ms: f64,
    samples_ms: Vec<f64>,
}

struct Options {
    json: bool,
    only: Option<String>,
    scale: usize,
}

fn parse_options() -> Options {
    let mut json = false;
    let mut only = None;
    let mut scale = 1usize;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--only" => only = args.next(),
            "--scale" => {
                if let Some(v) = args.next() {
                    scale = v.parse().unwrap_or(1).max(1);
                }
            }
            _ => {}
        }
    }
    Options { json, only, scale }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn summarize(id: &str, surface: &str, mut samples: Vec<f64>) -> BenchResult {
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p50 = percentile(&samples, 0.50);
    let p95 = percentile(&samples, 0.95);
    let mean = samples.iter().sum::<f64>() / (n as f64);
    BenchResult {
        id: id.to_owned(),
        surface: surface.to_owned(),
        unit: "ms".to_owned(),
        iterations: n,
        p50_ms: round3(p50),
        p95_ms: round3(p95),
        mean_ms: round3(mean),
        min_ms: round3(samples[0]),
        max_ms: round3(samples[n - 1]),
        samples_ms: samples.into_iter().map(round3).collect(),
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

const STREAM_WAIT: Duration = Duration::from_secs(30);

fn short_tempdir() -> TempDir {
    tempfile::Builder::new()
        .prefix("fdpb")
        .tempdir_in("/tmp")
        .expect("tempdir")
}

fn release_bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    let target_dir = exe
        .parent()
        .and_then(|p| p.parent())
        .expect("target profile dir");
    target_dir.join(name)
}

struct NoopDialer;

impl Dialer for NoopDialer {
    fn dial(&self, _peer: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        Box::pin(async { Err(io::Error::other("offline")) })
    }
}

#[derive(Default)]
struct InProcNet {
    peers: Mutex<BTreeMap<MachineId, Peers>>,
}

#[derive(Clone)]
struct InProcDialer {
    net: Arc<InProcNet>,
}

impl Dialer for InProcDialer {
    fn dial(&self, peer: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        let net = self.net.clone();
        let to = peer.id;
        Box::pin(async move {
            let Some(target) = lock(&net.peers).get(&to).cloned() else {
                return Err(io::Error::other("missing peer"));
            };
            let (a, b) = Conn::pair();
            tokio::spawn(async move { target.accept(b).await });
            Ok(a)
        })
    }
}

fn seed_secrets(path: &Path) -> Arc<FileSecrets> {
    let secrets = Arc::new(FileSecrets::new(path));
    let pem = format!(
        "-----BEGIN RSA PRIVATE KEY-----\n{}-----END RSA PRIVATE KEY-----\n",
        "MIIEowIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7Mhg7P6H2x0q9b3V2\n".repeat(24)
    );
    secrets
        .set("github:app-key", &pem)
        .expect("store app key secret");
    for i in 0..10 {
        secrets
            .set(
                &format!("github:bot{i}"),
                &format!("ghp_benchTokenSecretValue{i:02}abcdefghijklmno123456"),
            )
            .expect("store github secret");
    }
    secrets
        .set("gateway", "sk-bench-gateway-secret-0123456789abcdef")
        .expect("store gateway secret");
    secrets
}

fn empty_factory_status(project: ProjectId, pass: u64) -> FactoryStatus {
    FactoryStatus {
        project,
        pass,
        holds: true,
        generation: 1,
        not_holding: None,
        idle: Some("watching acme/project".to_owned()),
        owner_ignored: false,
        ready: Vec::new(),
        feedback_waiting: Vec::new(),
        runs: Vec::new(),
        held_up: Vec::new(),
        gate_infra: Vec::new(),
        finished: Vec::new(),
        foreign: Vec::new(),
        to_remove: Vec::new(),
        credential: None,
        pool: None,
        typical_minutes: None,
        typical_build_minutes: None,
        typical_ready_minutes: None,
        unreadable: vec![],
        gate_infra_detail: vec![],
        director_token_missing: vec![],
        app_to_install: None,
        council: None,
        config_unread: false,
        runs_unlisted: false,
        config_missing: false,
        queue: None,
    }
}

fn seed_factory_records_fast(db_path: &Path, records: &[FactoryRecord], max_v: u64) {
    let mut conn = rusqlite::Connection::open(db_path).expect("open sqlite for seed");
    let tx = conn.transaction().expect("begin tx");
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO factory_records (kind, id, owner, version, record) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .expect("prepare factory insert");
        for rec in records {
            let key = rec.key();
            let owner = rec.owner.to_string();
            let json = serde_json::to_string(rec).expect("serialize factory record");
            stmt.execute(rusqlite::params![
                key.kind,
                key.id,
                owner,
                rec.version as i64,
                json
            ])
            .expect("insert factory record");
        }
    }
    tx.execute(
        "INSERT INTO own_factory_version (only, version) VALUES (1, ?1) \
         ON CONFLICT (only) DO UPDATE SET version = excluded.version",
        [max_v as i64],
    )
    .expect("seed own_factory_version");
    tx.commit().expect("commit factory seed");
}

fn seed_usage_rows_fast(db_path: &Path, days: usize, now: i64) {
    let mut conn = rusqlite::Connection::open(db_path).expect("open sqlite for usage seed");
    let total_minutes = days * 1440;
    let start_ts = now - (total_minutes as i64) * 60;
    let tx = conn.transaction().expect("begin usage tx");
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO usage (at, cpu, memory) VALUES (?1, ?2, ?3)")
            .expect("prepare usage insert");
        for m in 0..total_minutes {
            let at = start_ts + (m as i64) * 60;
            let cpu = ((m % 100) as f64) / 100.0;
            let mem = 0.45 + ((m % 40) as f64) / 100.0;
            stmt.execute(rusqlite::params![at, cpu, mem])
                .expect("insert usage row");
        }
    }
    tx.commit().expect("commit usage seed");
}

struct FleetShape {
    live_workspaces: usize,
    deleted_workspaces: usize,
    runs: usize,
    events_per_run: usize,
    active_runs: usize,
}

fn build_heavy_fleet(
    db_path: &Path,
    machines: &[MachineId],
    projects: &[ProjectId],
    shape: FleetShape,
) -> (Store, SharedSettings, Vec<RunId>) {
    let FleetShape {
        live_workspaces,
        deleted_workspaces,
        runs,
        events_per_run,
        active_runs,
    } = shape;
    let mut store = Store::open(db_path).expect("open store");
    let mut settings = SharedSettings {
        seq: 1,
        machines: machines
            .iter()
            .enumerate()
            .map(|(i, id)| Machine {
                id: *id,
                name: format!("machine-{i}"),
                address: format!("100.64.0.{}", i + 1),
                key: Hex::default(),
            })
            .collect(),
        priority: machines.to_vec(),
        projects: projects
            .iter()
            .enumerate()
            .map(|(i, id)| Project {
                id: *id,
                name: format!("project-{i}"),
                repo: format!("https://github.com/acme/project-{i}.git"),
                login: None,
            })
            .collect(),
        factory: Some(FactorySettings {
            project_defaults: None,
            codex: None,
            paused: false,
            poll_seconds: 30,
            feedback_seconds: 30,
            max_runs: 4,
            max_gates: 2,
            model: "sonnet".to_owned(),
            effort: "medium".to_owned(),
            pool: PoolMode::Ignore,
        }),
        ..SharedSettings::default()
    };
    for (i, pid) in projects.iter().enumerate() {
        if i < 5 {
            settings.project_factory.insert(
                *pid,
                ProjectFactory {
                    follows: Default::default(),
                    on: true,
                    logins: vec!["bot0".to_owned()],
                    paused: false,
                    priority: Priority::Normal,
                    arbiter: String::new(),
                    director: String::new(),
                    machines: Default::default(),
                    legacy_login: false,
                    merge_queue: MergeQueue::Off,
                    release_manager: true,
                    tracker: None,
                    model: String::new(),
                    effort: String::new(),
                    builder: String::new(),
                    plain: false,
                    council_gate: None,
                    director_responses: Default::default(),
                },
            );
        }
    }
    store
        .apply_settings(settings.clone())
        .expect("apply settings");

    let mut versions: BTreeMap<MachineId, u64> = BTreeMap::new();
    let mut next_ver = |owner: MachineId| -> u64 {
        let v = versions.entry(owner).or_insert(0);
        *v += 1;
        *v
    };

    let mut by_owner: BTreeMap<MachineId, Vec<AnyRecord>> = BTreeMap::new();
    for (i, &m) in machines.iter().enumerate() {
        let v = next_ver(m);
        by_owner
            .entry(m)
            .or_default()
            .push(AnyRecord::MachineSample(Record {
                owner: m,
                version: v,
                deleted: false,
                body: MachineSample {
                    load_per_core: 0.4 + (i as f64) * 0.1,
                    free_memory: ProtoBytes(16 * 1024 * 1024 * 1024),
                    free_data_volume: ProtoBytes(200 * 1024 * 1024 * 1024),
                    sessions: 25,
                    update_refused: None,
                    version: Some("0.36.0".to_owned()),
                    update_ready: None,
                    archive_refused: Vec::new(),
                    cleanup_failed: 0,
                    compiles_waiting: 0,
                    longest_wait_secs: 0,
                },
            }));
    }

    for i in 0..(live_workspaces + deleted_workspaces) {
        let owner = machines[i % machines.len()];
        let project = projects[i % projects.len()];
        let deleted = i >= live_workspaces;
        let wid = WorkspaceId::random();
        let wv = next_ver(owner);
        let list = by_owner.entry(owner).or_default();
        list.push(AnyRecord::Workspace(Record {
            owner,
            version: wv,
            deleted,
            body: Workspace {
                id: wid,
                project,
                name: format!("ws-{i}"),
                branch: format!("feat/ws-{i}"),
                base: "main".to_owned(),
                setup: None,
            },
        }));
        for s in 0..2 {
            let tid = TerminalId::random();
            let sid = SessionId::random();
            let tv = next_ver(owner);
            let sv = next_ver(owner);
            let tstate = if deleted {
                TerminalState::Exited
            } else {
                TerminalState::Running
            };
            let sstate = if deleted {
                SessionState::Finished
            } else if (i + s) % 4 == 0 {
                SessionState::WaitingForYou
            } else {
                SessionState::Working
            };
            list.push(AnyRecord::Terminal(Record {
                owner,
                version: tv,
                deleted,
                body: Terminal {
                    id: tid,
                    workspace: wid,
                    state: tstate,
                    exit_code: deleted.then_some(0),
                },
            }));
            list.push(AnyRecord::Session(Record {
                owner,
                version: sv,
                deleted,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id: sid,
                    workspace: wid,
                    terminal: tid,
                    model: "sonnet".to_owned(),
                    ran_model: None,
                    state: sstate,
                    name: Some(format!("session-{i}-{s}")),
                    since: Some(1_730_000_000_000),
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
                    review: None,
                },
            }));
        }
    }
    for (owner, batch) in by_owner {
        store
            .apply_batch(&batch, owner, |_| {})
            .expect("seed P1 batch");
    }

    let me = machines[0];
    let me_ver = *versions.get(&me).unwrap_or(&0);
    drop(store);

    {
        let conn = rusqlite::Connection::open(db_path).expect("open own_version");
        conn.execute("UPDATE own_version SET version = ?1", [me_ver as i64])
            .expect("set own_version");
    }

    let mut fver = 0u64;
    let mut factory_records = Vec::new();
    let mut active_ids = Vec::new();
    for r in 0..(runs + active_runs) {
        let is_active = r >= runs;
        let run_id = RunId::new("acme/project-0", (r + 1) as u64, 1).expect("run id");
        if is_active {
            active_ids.push(run_id.clone());
        }
        for e in 0..events_per_run {
            fver += 1;
            let is_last = e + 1 == events_per_run;
            let (ev_name, data) = if is_last && !is_active {
                (
                    "finished",
                    serde_json::json!({"outcome": "pr-open", "total_ms": 120000, "gate_attempts": 1}),
                )
            } else if e == 0 {
                (
                    "claimed",
                    serde_json::json!({"machine": "machine-0", "github_user": "bot0"}),
                )
            } else {
                (
                    "gate_command",
                    serde_json::json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 4200}),
                )
            };
            factory_records.push(FactoryRecord {
                owner: me,
                version: fver,
                body: FactoryBody::RunEvent(RunEvent {
                    run: run_id.clone(),
                    generation: 1,
                    ts: "2026-12-10T00:00:00Z".to_owned(),
                    ms: 1_730_000_000_000 + (r as u64) * 10_000 + (e as u64) * 100,
                    event: ev_name.to_owned(),
                    data,
                    cause: Some(serde_json::json!({"step": "advance", "reason": "bench"})),
                }),
            });
        }
    }

    for &pid in projects.iter().take(5) {
        fver += 1;
        factory_records.push(FactoryRecord {
            owner: me,
            version: fver,
            body: FactoryBody::Status(empty_factory_status(pid, 1)),
        });
    }

    seed_factory_records_fast(db_path, &factory_records, fver);
    let store = Store::open(db_path).expect("reopen store");
    (store, settings, active_ids)
}

async fn bench_s2_terminal_attach_redraw(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.path().join("store.sqlite")).expect("open store"),
    ));
    let terminals = Arc::new(Terminals::new(
        me,
        store,
        dir.path(),
        release_bin("foundry-holder"),
    ));
    let wid = WorkspaceId::random();

    let payload_script = dir.path().join("emit.sh");
    let mut chunk = String::new();
    for i in 0..200 {
        let color = 31 + (i % 6);
        let bg = 40 + (i % 5);
        chunk.push_str(&format!(
            "\x1b[1;{color};{bg}m[build {i:04}]\x1b[0m \x1b[38;5;{}mcompiling\x1b[0m crates/foundryd/src/module_{i:03}.rs -> target/release/deps/libfoundry_{i:03}.rlib (ok 14ms)\n",
            20 + (i % 200)
        ));
    }
    let data_file = dir.path().join("ansi.txt");
    std::fs::write(&data_file, chunk.repeat(30)).expect("write ansi payload");
    let expected_len = std::fs::metadata(&data_file).expect("stat").len() as usize;
    std::fs::write(
        &payload_script,
        format!(
            "#!/bin/sh\ncat {}\nprintf '__READY__\\n'\nwhile true; do sleep 60; done\n",
            data_file.display()
        ),
    )
    .expect("write emit script");
    std::fs::set_permissions(&payload_script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod");

    let tid = terminals
        .start(
            wid,
            dir.path(),
            &["/bin/sh".to_owned(), payload_script.display().to_string()],
            &[],
        )
        .await
        .expect("start terminal");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (snap, _out) = terminals.attach(tid).await.expect("attach wait");
        if snap.bytes.len() >= expected_len && snap.bytes.windows(9).any(|w| w == b"__READY__") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for ansi output"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let size = Some(TerminalSize {
        cols: 120,
        rows: 40,
    });
    let total = 1 + 5 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let start = Instant::now();
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let t = terminals.clone();
            tasks.push(tokio::spawn(async move {
                let open = t.open(None, tid).await.expect("open");
                let redrawn = open.redrawn(size).await;
                assert!(!redrawn.snapshot.bytes.is_empty());
                redrawn.snapshot.bytes.len()
            }));
        }
        for task in tasks {
            task.await.expect("join attach");
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 1 {
            samples.push(elapsed);
        }
    }

    let _ = terminals.close(tid).await;
    summarize("s2_terminal_attach_redraw", "surface2_terminal", samples)
}

async fn bench_s2_terminal_streaming_fanout(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.path().join("store.sqlite")).expect("open store"),
    ));
    let terminals = Arc::new(Terminals::new(
        me,
        store,
        dir.path(),
        release_bin("foundry-holder"),
    ));
    let wid = WorkspaceId::random();

    let payload_file = dir.path().join("stream.txt");
    let line = "2026-12-10T10:00:00Z INFO foundryd::worker processing workspace build step output stream line payload 0123456789abcdef\n";
    std::fs::write(&payload_file, line.repeat(24_000)).expect("write stream payload");

    let script = dir.path().join("stream.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nstty -echo 2>/dev/null || true\nprintf '__STREAM_READY__\\n'\nwhile IFS= read -r token; do\n  cat {}\n  printf 'END_%s\\n' \"$token\"\ndone\n",
            payload_file.display()
        ),
    )
    .expect("write stream script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let tid = terminals
        .start(
            wid,
            dir.path(),
            &["/bin/sh".to_owned(), script.display().to_string()],
            &[],
        )
        .await
        .expect("start stream terminal");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (snap, _) = terminals.attach(tid).await.expect("attach ready");
        if snap.bytes.windows(16).any(|w| w == b"__STREAM_READY__") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for stream ready"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let mut viewers = Vec::new();
    for _ in 0..12 {
        let (_snap, out) = terminals.attach(tid).await.expect("attach viewer");
        viewers.push(out);
    }

    let total = 1 + 5 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let marker = format!("END_ITER{iter}");
        let start = Instant::now();
        terminals
            .input(tid, Bytes::from(format!("ITER{iter}\n")))
            .await
            .expect("send trigger");

        let mut futs = Vec::new();
        for mut out in viewers.drain(..) {
            let needle = marker.as_bytes().to_vec();
            futs.push(tokio::spawn(async move {
                let mut tail = Vec::new();
                while let Some(item) = out.next().await {
                    let chunk = item.expect("stream chunk");
                    let keep = needle.len().saturating_sub(1);
                    let tail_len = tail.len();
                    if tail_len > keep {
                        tail.drain(..tail_len - keep);
                    }
                    tail.extend_from_slice(&chunk);
                    if tail.windows(needle.len()).any(|w| w == needle.as_slice()) {
                        return out;
                    }
                }
                panic!("stream ended before marker");
            }));
        }
        for (i, f) in futs.into_iter().enumerate() {
            let out = tokio::time::timeout(STREAM_WAIT, f)
                .await
                .unwrap_or_else(|_| panic!("viewer {i} never saw {marker}"));
            viewers.push(out.expect("viewer join"));
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 1 {
            samples.push(elapsed);
        }
    }

    drop(viewers);
    let _ = terminals.close(tid).await;
    summarize("s2_terminal_streaming_fanout", "surface2_terminal", samples)
}

async fn start_api_server(
    dir: &Path,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    secrets: Arc<dyn Secrets>,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let peers = Peers::new(me, store.clone(), Arc::new(NoopDialer));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    let terminals = Arc::new(Terminals::new(
        me,
        store.clone(),
        dir,
        release_bin("foundry-holder"),
    ));
    let workspaces = Arc::new(
        Workspaces::new(me, store.clone(), dir, terminals.clone()).with_secrets(secrets.clone()),
    );
    let sessions = Arc::new(
        Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir,
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".to_owned()],
                claude_json: dir.join("claude.json"),
                hook_port: 0,
                gateway_url: Some("http://gateway.invalid:8317".to_owned()),
                sandbox: None,
            },
        )
        .with_secrets(secrets.clone()),
    );
    let mut api = Api::new(
        store.clone(),
        peers.clone(),
        terminals,
        workspaces,
        sessions,
        vec![],
    );
    api.secrets = Some(secrets);
    let attention = Arc::new(Attention::new(me, store, peers.clone(), coordinator));
    let app = api::router(api).merge(api::attention::router(attention, peers));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

async fn bench_s3_api_state_and_attention(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let db_path = dir.path().join("store.sqlite");
    let machines: Vec<MachineId> = (0..4).map(|_| MachineId::random()).collect();
    let projects: Vec<ProjectId> = (0..10).map(|_| ProjectId::random()).collect();
    let me = machines[0];
    let (raw_store, _, _) = build_heavy_fleet(
        &db_path,
        &machines,
        &projects,
        FleetShape {
            live_workspaces: 100,
            deleted_workspaces: 300,
            runs: 150,
            events_per_run: 10,
            active_runs: 10,
        },
    );
    let store = Arc::new(Mutex::new(raw_store));
    let secrets = seed_secrets(&dir.path().join("secrets.json"));
    let (addr, server) = start_api_server(dir.path(), me, store, secrets).await;

    let total = 2 + 6 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let start = Instant::now();
        let mut tasks = Vec::new();
        for req in 0..16 {
            let url = if req % 2 == 0 {
                format!("http://{addr}/api/state")
            } else {
                format!("http://{addr}/api/attention")
            };
            tasks.push(tokio::task::spawn_blocking(move || {
                let mut resp = ureq::get(&url).call().expect("http get");
                assert_eq!(resp.status(), 200);
                let body = resp.body_mut().read_to_string().expect("read body");
                assert!(!body.is_empty());
            }));
        }
        for t in tasks {
            t.await.expect("join http");
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 2 {
            samples.push(elapsed);
        }
    }
    server.abort();
    summarize(
        "s3_api_state_and_attention",
        "surface3_api_store_sync",
        samples,
    )
}

async fn bench_s3_api_ws_event_fanout(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let db_path = dir.path().join("store.sqlite");
    let machines: Vec<MachineId> = (0..4).map(|_| MachineId::random()).collect();
    let projects: Vec<ProjectId> = (0..10).map(|_| ProjectId::random()).collect();
    let me = machines[0];
    let (raw_store, _, _) = build_heavy_fleet(
        &db_path,
        &machines,
        &projects,
        FleetShape {
            live_workspaces: 100,
            deleted_workspaces: 300,
            runs: 100,
            events_per_run: 8,
            active_runs: 5,
        },
    );
    let store = Arc::new(Mutex::new(raw_store));
    let secrets = seed_secrets(&dir.path().join("secrets.json"));
    let (addr, server) = start_api_server(dir.path(), me, store.clone(), secrets).await;

    let mut clients = Vec::new();
    let ws_url = format!("ws://{addr}/api/events");
    for _ in 0..25 {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .expect("ws connect");
        loop {
            let msg = tokio::time::timeout(STREAM_WAIT, ws.next())
                .await
                .expect("no initial ws message in time")
                .expect("initial msg")
                .expect("ws ok");
            if let WsMessage::Text(text) = msg {
                let parsed: UiMessage = serde_json::from_str(&text).expect("parse ui msg");
                if matches!(parsed, UiMessage::State { .. }) {
                    break;
                }
            }
        }
        clients.push(ws);
    }

    let wid = WorkspaceId::random();
    let tid = TerminalId::random();
    let sid = SessionId::random();
    let total = 2 + 6 * scale;
    let mut samples = Vec::new();

    for iter in 0..total {
        let sentinel = format!("fanout-sentinel-{iter}");
        let start = Instant::now();
        {
            let mut st = lock(&store);
            for step in 0..9 {
                let v = st.own_next_version().expect("next ver");
                let rec = AnyRecord::MachineSample(Record {
                    owner: me,
                    version: v,
                    deleted: false,
                    body: MachineSample {
                        load_per_core: 0.5 + (step as f64) * 0.05,
                        free_memory: ProtoBytes(16 * 1024 * 1024 * 1024),
                        free_data_volume: ProtoBytes(200 * 1024 * 1024 * 1024),
                        sessions: 25 + step,
                        update_refused: None,
                        version: Some("0.36.0".to_owned()),
                        update_ready: None,
                        archive_refused: Vec::new(),
                        cleanup_failed: 0,
                        compiles_waiting: 0,
                        longest_wait_secs: 0,
                    },
                });
                st.apply(&rec, me).expect("apply sample");
            }
            let fver = st.own_next_factory_version().expect("next factory ver");
            let status = FactoryRecord {
                owner: me,
                version: fver,
                body: FactoryBody::Status(empty_factory_status(projects[0], (iter + 2) as u64)),
            };
            let applied = st.apply_factory(&status, me).expect("apply factory status");
            assert!(
                matches!(applied, Applied::Stored),
                "factory status write was not stored: {applied:?}"
            );
            let v = st.own_next_version().expect("next ver");
            let rec = AnyRecord::Session(Record {
                owner: me,
                version: v,
                deleted: false,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id: sid,
                    workspace: wid,
                    terminal: tid,
                    model: "sonnet".to_owned(),
                    ran_model: None,
                    state: SessionState::Working,
                    name: Some(sentinel.clone()),
                    since: Some(1_730_000_000_000 + (iter as u64)),
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
                    review: None,
                },
            });
            st.apply(&rec, me).expect("apply sentinel");
        }

        let mut waits = Vec::new();
        for mut ws in clients.drain(..) {
            let expected = sentinel.clone();
            waits.push(tokio::spawn(async move {
                loop {
                    let msg = ws.next().await.expect("ws frame").expect("ws ok");
                    if let WsMessage::Text(text) = msg
                        && text.contains(&expected)
                    {
                        return ws;
                    }
                }
            }));
        }
        for (i, w) in waits.into_iter().enumerate() {
            let ws = tokio::time::timeout(STREAM_WAIT, w)
                .await
                .unwrap_or_else(|_| panic!("ws client {i} never saw {sentinel}"));
            clients.push(ws.expect("join ws"));
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 2 {
            samples.push(elapsed);
        }
    }

    for mut ws in clients {
        let _ = ws.close(None).await;
    }
    server.abort();
    summarize("s3_api_ws_event_fanout", "surface3_api_store_sync", samples)
}

async fn bench_s3_sqlite_queries_and_usage(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let db_path = dir.path().join("store.sqlite");
    let machines: Vec<MachineId> = (0..4).map(|_| MachineId::random()).collect();
    let projects: Vec<ProjectId> = (0..10).map(|_| ProjectId::random()).collect();
    let me = machines[0];
    let (raw_store, mut settings_a, _) = build_heavy_fleet(
        &db_path,
        &machines,
        &projects,
        FleetShape {
            live_workspaces: 100,
            deleted_workspaces: 300,
            runs: 200,
            events_per_run: 12,
            active_runs: 10,
        },
    );
    drop(raw_store);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_secs() as i64;
    seed_usage_rows_fast(&db_path, 90, now);

    for i in 0..40 {
        let sid = ScheduleId::random();
        settings_a.schedules.insert(
            sid,
            Schedule {
                id: sid,
                name: format!("sched-{i}"),
                project: projects[i % projects.len()],
                base: Some("main".to_owned()),
                model: "sonnet".to_owned(),
                prompt: "x".repeat(2048),
                when: When::Day {
                    hour: Hour::new(9).expect("hour"),
                    minute: Minute::new(0).expect("minute"),
                },
                zone: "UTC".to_owned(),
                paused: false,
                armed: EpochMs(1_730_000_000_000),
                fired: None,
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: foundry_proto::settings::Stamp::NONE,
            },
        );
        settings_a.stamps.insert(
            StampKey::Setting(SettingKey::Schedule(sid)),
            Stamp { seq: 1, by: me },
        );
    }
    let settings_b = settings_a.clone();

    let store = Arc::new(Mutex::new(Store::open(&db_path).expect("reopen store")));
    let secrets = seed_secrets(&dir.path().join("secrets.json"));
    let (addr, server) = start_api_server(dir.path(), me, store.clone(), secrets).await;
    let usage_url = format!("http://{addr}/api/machines/{me}/usage");

    let total = 2 + 6 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let start = Instant::now();
        let url = usage_url.clone();
        let st_ref = store.clone();
        let sa = settings_a.clone();
        let sb = settings_b.clone();
        tokio::task::spawn_blocking(move || {
            let st = lock(&st_ref);
            let _ = st.relay_versions().expect("relay_versions");
            let count = st.live_session_count(me).expect("live_session_count");
            assert!(count > 0);
            let live_ws = st.live_workspaces().expect("live_workspaces");
            assert_eq!(live_ws.len(), 100);
            let runs = st.runs_of("acme/project-0").expect("runs_of");
            let mut unfinished = 0usize;
            for r in &runs {
                if !st.run_has_event(r, "finished").expect("run_has_event") {
                    unfinished += 1;
                }
            }
            assert_eq!(unfinished, 10);
            drop(st);

            let mut resp = ureq::post(&url)
                .header("content-type", "application/json")
                .send(r#"{"days":90}"#)
                .expect("usage post");
            assert_eq!(resp.status(), 200);
            let body = resp.body_mut().read_to_string().expect("usage body");
            assert!(body.contains("points"));

            for _ in 0..10 {
                let merged = merge(&sa, &sb);
                assert_eq!(merged.schedules.len(), 40);
            }
        })
        .await
        .expect("join queries");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 2 {
            samples.push(elapsed);
        }
    }
    server.abort();
    summarize(
        "s3_sqlite_queries_and_usage",
        "surface3_api_store_sync",
        samples,
    )
}

async fn bench_s3_peer_sync_factory_catchup(scale: usize) -> BenchResult {
    let total = 1 + 4 * scale;
    let mut samples = Vec::new();
    let batch_size = 1000usize;

    for iter in 0..total {
        let dir_a = short_tempdir();
        let dir_b = short_tempdir();
        let db_a = dir_a.path().join("a.sqlite");
        let db_b = dir_b.path().join("b.sqlite");
        let id_a = MachineId::random();
        let id_b = MachineId::random();
        let settings = SharedSettings {
            seq: 1,
            machines: vec![
                Machine {
                    id: id_a,
                    name: "node-a".to_owned(),
                    address: "100.64.0.1".to_owned(),
                    key: Hex::default(),
                },
                Machine {
                    id: id_b,
                    name: "node-b".to_owned(),
                    address: "100.64.0.2".to_owned(),
                    key: Hex::default(),
                },
            ],
            priority: vec![id_a, id_b],
            ..SharedSettings::default()
        };

        {
            let mut sa = Store::open(&db_a).expect("open a");
            sa.apply_settings(settings.clone()).expect("settings a");
        }
        let run = RunId::new("acme/sync", (iter + 1) as u64, 1).expect("run");
        let mut records = Vec::with_capacity(batch_size);
        for i in 0..batch_size {
            records.push(FactoryRecord {
                owner: id_a,
                version: (i + 1) as u64,
                body: FactoryBody::RunEvent(RunEvent {
                    run: run.clone(),
                    generation: 1,
                    ts: "2026-12-10T00:00:00Z".to_owned(),
                    ms: 1_730_000_000_000 + (i as u64),
                    event: "gate_command".to_owned(),
                    data: serde_json::json!({
                        "attempt": 1,
                        "command": format!("cargo test step-{i}"),
                        "exit_code": 0,
                        "duration_ms": 150
                    }),
                    cause: Some(serde_json::json!({"step": "gate", "reason": "bench"})),
                }),
            });
        }
        seed_factory_records_fast(&db_a, &records, batch_size as u64);
        let target_version = batch_size as u64;

        let sa = Store::open(&db_a).expect("reopen a");
        let mut sb = Store::open(&db_b).expect("open b");
        sb.apply_settings(settings).expect("settings b");

        let store_a = Arc::new(Mutex::new(sa));
        let store_b = Arc::new(Mutex::new(sb));
        let net = Arc::new(InProcNet::default());
        let peers_a = Peers::new(
            id_a,
            store_a.clone(),
            Arc::new(InProcDialer { net: net.clone() }),
        );
        let peers_b = Peers::new(
            id_b,
            store_b.clone(),
            Arc::new(InProcDialer { net: net.clone() }),
        );
        lock(&net.peers).insert(id_a, peers_a.clone());
        lock(&net.peers).insert(id_b, peers_b.clone());

        let start = Instant::now();
        let pa = peers_a.clone();
        let pb = peers_b.clone();
        let task_a = tokio::spawn(async move { pa.run().await });
        let task_b = tokio::spawn(async move { pb.run().await });

        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let got = lock(&store_b)
                .factory_versions()
                .expect("fvers")
                .get(&id_a)
                .copied()
                .unwrap_or(0);
            if got >= target_version {
                break;
            }
            assert!(Instant::now() < deadline, "sync catchup timed out at {got}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        task_a.abort();
        task_b.abort();
        if iter >= 1 {
            samples.push(elapsed);
        }
    }
    summarize(
        "s3_peer_sync_factory_catchup",
        "surface3_api_store_sync",
        samples,
    )
}

fn git_cmd(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Bench",
            "-c",
            "user.email=bench@foundry.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn make_git_remote(base: &Path) -> PathBuf {
    let remote = base.join("remote.git");
    let src = base.join("src");
    std::fs::create_dir_all(&remote).expect("mkdir remote");
    git_cmd(&remote, &["init", "-q", "--bare"]);
    git_cmd(
        base,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            src.to_str().unwrap(),
        ],
    );
    for f in 0..80 {
        let subdir = src.join(format!("pkg/mod_{}", f / 10));
        std::fs::create_dir_all(&subdir).expect("mkdir pkg");
        std::fs::write(
            subdir.join(format!("file_{f}.rs")),
            format!("pub fn f_{f}() -> usize {{ {f} }}\n").repeat(80),
        )
        .expect("write file");
    }
    git_cmd(&src, &["add", "."]);
    git_cmd(&src, &["commit", "-q", "-m", "initial tree"]);
    for c in 0..30 {
        std::fs::write(
            src.join(format!("pkg/mod_0/file_{}.rs", c % 10)),
            format!("pub fn updated_{c}() -> usize {{ {c} }}\n").repeat(80),
        )
        .expect("update file");
        git_cmd(&src, &["add", "."]);
        git_cmd(&src, &["commit", "-q", "-m", &format!("commit {c}")]);
        if c % 5 == 0 {
            git_cmd(&src, &["tag", &format!("v0.{c}.0")]);
        }
    }
    git_cmd(&src, &["push", "-q", "origin", "main", "--tags"]);
    for b in 0..6 {
        let name = format!("topic/branch-{b}");
        git_cmd(&src, &["checkout", "-q", "-b", &name]);
        std::fs::write(src.join(format!("branch_{b}.txt")), format!("b{b}\n")).expect("write");
        git_cmd(&src, &["add", "."]);
        git_cmd(&src, &["commit", "-q", "-m", &format!("branch {b}")]);
        git_cmd(&src, &["push", "-q", "origin", &name]);
        git_cmd(&src, &["checkout", "-q", "main"]);
    }
    remote
}

async fn bench_s4_workspace_create(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let remote = make_git_remote(dir.path());
    let me = MachineId::random();
    let pid = ProjectId::random();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).expect("mkdir data");
    let secrets = seed_secrets(&data.join("secrets.json"));

    let mut raw_store = Store::open(data.join("store.sqlite")).expect("open store");
    let mut settings = SharedSettings {
        seq: 1,
        machines: vec![Machine {
            id: me,
            name: "bench".to_owned(),
            address: "100.64.0.1".to_owned(),
            key: Hex::default(),
        }],
        priority: vec![me],
        projects: vec![Project {
            id: pid,
            name: "demo".to_owned(),
            repo: remote.to_str().unwrap().to_owned(),
            login: None,
        }],
        factory: Some(FactorySettings {
            project_defaults: None,
            codex: None,
            paused: false,
            poll_seconds: 30,
            feedback_seconds: 30,
            max_runs: 4,
            max_gates: 2,
            model: "sonnet".to_owned(),
            effort: "medium".to_owned(),
            pool: PoolMode::Ignore,
        }),
        ..SharedSettings::default()
    };
    settings.project_factory.insert(
        pid,
        ProjectFactory {
            follows: Default::default(),
            on: true,
            logins: vec!["bot0".to_owned()],
            paused: false,
            priority: Priority::Normal,
            arbiter: String::new(),
            director: String::new(),
            machines: Default::default(),
            legacy_login: false,
            merge_queue: MergeQueue::Off,
            release_manager: true,
            tracker: None,
            model: String::new(),
            effort: String::new(),
            builder: String::new(),
            plain: false,
            council_gate: None,
            director_responses: Default::default(),
        },
    );
    raw_store.apply_settings(settings).expect("apply settings");
    let store = Arc::new(Mutex::new(raw_store));
    let terminals = Arc::new(Terminals::new(
        me,
        store.clone(),
        &data,
        release_bin("foundry-holder"),
    ));
    let workspaces = Arc::new(Workspaces::new(me, store, &data, terminals).with_secrets(secrets));

    let warm = workspaces
        .create_with(
            pid,
            "warm-0",
            Checkout::NewBranch {
                base: "main".to_owned(),
                branch: None,
            },
            Setup::None,
            Some(FactoryTag {
                project: pid,
                run: "bench/warm-0".to_owned(),
            }),
        )
        .await
        .expect("warm create");
    let _ = workspaces.archive(warm, true).await;

    let total = 1 + 6 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let name = format!("bench-ws-{iter}");
        let tag = FactoryTag {
            project: pid,
            run: format!("bench/run-{iter}"),
        };
        let start = Instant::now();
        let wid = workspaces
            .create_with(
                pid,
                &name,
                Checkout::NewBranch {
                    base: "main".to_owned(),
                    branch: None,
                },
                Setup::None,
                Some(tag),
            )
            .await
            .expect("create workspace");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let _ = workspaces.archive(wid, true).await;
        if iter >= 1 {
            samples.push(elapsed);
        }
    }
    summarize("s4_workspace_create", "surface4_startup", samples)
}

async fn bench_s4_session_skills_startup(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let data = dir.path().join("data");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&data).expect("mkdir data");
    std::fs::create_dir_all(&worktree).expect("mkdir worktree");
    let me = MachineId::random();
    let pid = ProjectId::random();
    let wid = WorkspaceId::random();

    let claude_json = dir.path().join("claude.json");
    let mut projects_map = serde_json::Map::new();
    for i in 0..250 {
        projects_map.insert(
            format!("/Users/dev/repos/historical-project-{i}"),
            serde_json::json!({
                "hasTrustDialogAccepted": true,
                "allowedTools": ["Bash", "Read", "Edit", "Grep", "Glob"],
                "lastCost": 1.23,
                "history": vec!["previous prompt entry text for realistic json size"; 12]
            }),
        );
    }
    let claude_doc = serde_json::json!({
        "numStartups": 42,
        "projects": projects_map
    });
    std::fs::write(
        &claude_json,
        serde_json::to_string_pretty(&claude_doc).expect("serialize claude.json"),
    )
    .expect("write claude.json");

    let mut raw_store = Store::open(data.join("store.sqlite")).expect("open store");
    let mut settings = SharedSettings {
        seq: 1,
        machines: vec![Machine {
            id: me,
            name: "bench".to_owned(),
            address: "100.64.0.1".to_owned(),
            key: Hex::default(),
        }],
        priority: vec![me],
        projects: vec![Project {
            id: pid,
            name: "demo".to_owned(),
            repo: "https://github.com/acme/demo.git".to_owned(),
            login: None,
        }],
        ..SharedSettings::default()
    };

    for s in 0..24 {
        let name = format!("bench-skill-{s:02}");
        let skill_id = SkillId::random();
        settings.skills.insert(
            skill_id,
            Skill {
                id: skill_id,
                name: name.clone(),
                description: format!("Benchmark skill {name} for repeatable release profiling."),
                digest: format!("{s:064x}"),
                size: 1,
                files: 1,
            },
        );
        for l in 0..40 {
            let mut raw_id = [0u8; 16];
            raw_id[0] = s as u8;
            raw_id[1] = l as u8;
            raw_id[15] = 1;
            let lid = LessonId(raw_id);
            settings.lessons.insert(
                lid,
                Lesson {
                    id: lid,
                    skill: name.clone(),
                    text: format!(
                        "- 2026-12-{:02} Lesson {l:02} for {name}: ensure deterministic local execution and full cleanup.",
                        (l % 28) + 1
                    ),
                    session: SessionId::random(),
                    project: Some(pid),
                    at: 1_730_000_000_000 + (l as u64),
                    exported: false,
                },
            );
        }
    }
    raw_store.apply_settings(settings).expect("apply settings");
    let wv = raw_store.own_next_version().expect("own_next_version");
    raw_store
        .apply(
            &AnyRecord::Workspace(Record {
                owner: me,
                version: wv,
                deleted: false,
                body: Workspace {
                    id: wid,
                    project: pid,
                    name: "ws-bench".to_owned(),
                    branch: "main".to_owned(),
                    base: "main".to_owned(),
                    setup: None,
                },
            }),
            me,
        )
        .expect("apply workspace");

    let store = Arc::new(Mutex::new(raw_store));
    let secrets = seed_secrets(&data.join("secrets.json"));
    let terminals = Arc::new(Terminals::new(
        me,
        store.clone(),
        &data,
        release_bin("foundry-holder"),
    ));

    let agent_yaml = dir.path().join("agent.yaml");
    std::fs::write(
        &agent_yaml,
        "- hook: {event: SessionStart}\n- print: \"ready\"\n- wait_prompt\n- notify: \"ready\"\n- wait_input\n",
    )
    .expect("write agent.yaml");

    let hook_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind hook listener");
    let hook_port = hook_listener.local_addr().expect("hook addr").port();

    let sessions = Arc::new(
        Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            &data,
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec![
                    release_bin("foundry-fake-agent").display().to_string(),
                    "--script".to_owned(),
                    agent_yaml.display().to_string(),
                ],
                claude_json,
                hook_port,
                gateway_url: Some("http://gateway.invalid:8317".to_owned()),
                sandbox: None,
            },
        )
        .with_secrets(secrets),
    );
    let hook_router = sessions
        .router()
        .into_make_service_with_connect_info::<SocketAddr>();
    let hook_server = tokio::spawn(async move {
        let _ = axum::serve(hook_listener, hook_router).await;
    });

    let total = 1 + 4 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let start = Instant::now();
        let sid = sessions
            .start_with(wid, &worktree, "sonnet", Some("run bench verification"))
            .await
            .expect("start session");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut tid = None;
        loop {
            let done = {
                let st = lock(&store);
                st.sessions_of(me)
                    .expect("sessions_of")
                    .into_iter()
                    .find(|s| s.body.id == sid)
                    .map(|s| {
                        tid = Some(s.body.terminal);
                        s.body.state == SessionState::WaitingForYou || s.body.state.is_ended()
                    })
                    .unwrap_or(false)
            };
            if done {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "session did not reach WaitingForYou"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if let Some(tid) = tid {
            let _ = terminals.close(tid).await;
        }
        if iter >= 1 {
            samples.push(elapsed);
        }
    }
    hook_server.abort();
    summarize("s4_session_skills_startup", "surface4_startup", samples)
}

async fn bench_s4_factory_pass_and_ledger(scale: usize) -> BenchResult {
    let dir = short_tempdir();
    let db_path = dir.path().join("store.sqlite");
    let machines: Vec<MachineId> = (0..4).map(|_| MachineId::random()).collect();
    let projects: Vec<ProjectId> = (0..10).map(|_| ProjectId::random()).collect();
    let me = machines[0];
    let (raw_store, _, active_runs) = build_heavy_fleet(
        &db_path,
        &machines,
        &projects,
        FleetShape {
            live_workspaces: 100,
            deleted_workspaces: 300,
            runs: 150,
            events_per_run: 10,
            active_runs: 10,
        },
    );
    let store = Arc::new(Mutex::new(raw_store));
    let secrets = seed_secrets(&dir.path().join("secrets.json"));
    let hide_secrets: Arc<dyn Secrets> = secrets;
    let hide: foundryd::factory::ledger::Hide =
        Arc::new(move |text: &str| secrets::hide_known(text, &*hide_secrets));
    let ledger = Ledger::new(store.clone(), me, 1, hide);
    let online: BTreeSet<MachineId> = machines.iter().copied().collect();

    let total = 2 + 6 * scale;
    let mut samples = Vec::new();
    for iter in 0..total {
        let start = Instant::now();
        let st_ref = store.clone();
        let led = ledger.clone();
        let on = online.clone();
        let target_run = active_runs[iter % active_runs.len()].clone();
        tokio::task::spawn_blocking(move || {
            for _ in 0..3 {
                {
                    let st = lock(&st_ref);
                    let _view =
                        StoreView::read(&st, me, on.clone(), BTreeMap::new()).expect("StoreView");
                }
                let runs = led.runs("acme/project-0").expect("ledger.runs");
                assert_eq!(runs.len(), 10);
                for info in &runs {
                    let read = led.read(&info.id).expect("ledger.read");
                    assert!(!read.is_empty());
                }
            }
            for step in 0..15 {
                let ev = Event::GateCommand {
                    attempt: 1,
                    command: format!("cargo nextest run --step {step}"),
                    exit_code: 0,
                    duration_ms: 1200,
                };
                let cause = Cause::new(CauseStep::Gate, format!("gate command step {step}"))
                    .actor("foundry-bench")
                    .command("cargo nextest run")
                    .attempt(1);
                led.write(&target_run, &ev, &cause).expect("ledger.write");
            }
        })
        .await
        .expect("join factory pass");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if iter >= 2 {
            samples.push(elapsed);
        }
    }
    summarize("s4_factory_pass_and_ledger", "surface4_startup", samples)
}

#[tokio::main]
async fn main() {
    let opts = parse_options();
    let wants = |id: &str| {
        opts.only
            .as_deref()
            .is_none_or(|filter| id.contains(filter))
    };

    let mut results = Vec::new();
    if wants("s2_terminal_attach_redraw") {
        results.push(bench_s2_terminal_attach_redraw(opts.scale).await);
    }
    if wants("s2_terminal_streaming_fanout") {
        results.push(bench_s2_terminal_streaming_fanout(opts.scale).await);
    }
    if wants("s3_api_state_and_attention") {
        results.push(bench_s3_api_state_and_attention(opts.scale).await);
    }
    if wants("s3_api_ws_event_fanout") {
        results.push(bench_s3_api_ws_event_fanout(opts.scale).await);
    }
    if wants("s3_sqlite_queries_and_usage") {
        results.push(bench_s3_sqlite_queries_and_usage(opts.scale).await);
    }
    if wants("s3_peer_sync_factory_catchup") {
        results.push(bench_s3_peer_sync_factory_catchup(opts.scale).await);
    }
    if wants("s4_workspace_create") {
        results.push(bench_s4_workspace_create(opts.scale).await);
    }
    if wants("s4_session_skills_startup") {
        results.push(bench_s4_session_skills_startup(opts.scale).await);
    }
    if wants("s4_factory_pass_and_ledger") {
        results.push(bench_s4_factory_pass_and_ledger(opts.scale).await);
    }

    if opts.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&results).expect("serialize results")
        );
    } else {
        for r in &results {
            println!(
                "{:<32} {:<24} p50={:>8.2}ms  p95={:>8.2}ms  mean={:>8.2}ms  (n={})",
                r.id, r.surface, r.p50_ms, r.p95_ms, r.mean_ms, r.iterations
            );
        }
    }
}
