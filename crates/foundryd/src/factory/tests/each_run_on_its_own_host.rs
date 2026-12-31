
use foundry_proto::factory::{
    HostRun, HostRunBody, RunEvent, RunId, TurnMode, VimsRun, VimsWorkspace, WorkspaceRole,
};
use serde_json::json;

use super::*;
use crate::factory::ledger::events::names::FINISHED;
use crate::factory::vims::FakeVims;

fn put(store: &Mutex<Store>, body: FactoryBody) {
    let mut store = store.lock().unwrap();
    let record = FactoryRecord {
        owner: me(),
        version: store.own_next_factory_version().unwrap(),
        body,
    };
    store.apply_factory(&record, me()).unwrap();
}

fn run() -> RunId {
    RunId::new("rawphp/softfac", 8, 1).unwrap()
}

fn host_run(workspaces: Vec<VimsWorkspace>) -> FactoryBody {
    FactoryBody::HostRun(HostRun {
        run: run(),
        generation: 1,
        body: HostRunBody::Vims(VimsRun {
            workspaces,
            excused: Vec::new(),
            turn_mode: TurnMode::Headless,
            placed_by: None,
        }),
    })
}

fn build_workspace() -> VimsWorkspace {
    serde_json::from_value(json!({
        "role": WorkspaceRole::Build,
        "source": "golden:abc",
        "commit": "1111111111111111111111111111111111111111",
        "vims_id": "wsp_1",
    }))
    .unwrap()
}

fn finished() -> FactoryBody {
    FactoryBody::RunEvent(RunEvent {
        run: run(),
        generation: 1,
        ts: "2026-12-16T00:00:00Z".into(),
        ms: 0,
        event: FINISHED.into(),
        data: json!({}),
        cause: None,
    })
}

async fn vims_read(records: Vec<FactoryBody>) -> bool {
    let (_dir, store) = open_store();
    let mut settings = settings_with(&[(1, LOGIN)]);
    let mut off = vims_host(LOGIN);
    off.on = false;
    settings.project_host.insert(project(1), off);
    store.lock().unwrap().apply_settings(settings).unwrap();
    for body in records {
        put(&store, body);
    }
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let vims = Arc::new(FakeVims::new());
    *host.vims.lock().unwrap() = Some(vims.clone());
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let watched = vims.clone();
    let read = tokio::task::spawn_blocking(move || {
        let mut moved_after = 0;
        came(|| {
            if !watched.calls().is_empty() {
                return true;
            }
            let Some(status) = status_of(&store, project(1)) else {
                return false;
            };
            if status.pass > moved_after {
                moved_after = status.pass;
                clock.advance(Duration::from_secs(3600));
            }
            status.pass >= 3
        });
        !watched.calls().is_empty()
    })
    .await
    .unwrap();
    running.abort();
    read
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_while_a_vims_run_has_not_ended() {
    assert!(vims_read(vec![host_run(Vec::new()), stepped()]).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_while_a_vims_workspace_is_left() {
    assert!(vims_read(vec![host_run(vec![build_workspace()]), finished()]).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_with_no_vims_run_left_builds_no_vims_worker() {
    assert!(!vims_read(Vec::new()).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_whose_vims_runs_ended_with_no_workspace_builds_no_vims_worker() {
    assert!(!vims_read(vec![host_run(Vec::new()), finished()]).await);
}

fn stepped() -> FactoryBody {
    FactoryBody::RunEvent(RunEvent {
        run: run(),
        generation: 1,
        ts: "2026-12-16T00:00:00Z".into(),
        ms: 0,
        event: crate::factory::ledger::events::names::STEP_CHANGED.into(),
        data: json!({ "step": "build-session-launched" }),
        cause: None,
    })
}

fn claimed_at_vims() -> FactoryBody {
    FactoryBody::RunEvent(RunEvent {
        run: run(),
        generation: 1,
        ts: "2026-12-16T00:00:00Z".into(),
        ms: 0,
        event: crate::factory::ledger::events::names::CLAIMED.into(),
        data: json!({
            "machine": foundry_proto::factory::Target::Host(foundry_proto::factory::HostKind::Vims).to_string(),
            "github_user": LOGIN,
        }),
        cause: None,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_for_a_run_claimed_there_with_no_host_run()
 {
    assert!(vims_read(vec![claimed_at_vims()]).await);
}

mod each_run_as_its_own_hosts_login {
    use super::*;

    async fn asked_past_the_login(named: &str) -> bool {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN)]);
        settings
            .project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins = vec!["edited".into()];
        let mut off = vims_host("vims-login");
        off.on = false;
        settings.project_host.insert(project(1), off);
        store.lock().unwrap().apply_settings(settings).unwrap();
        put(&store, host_run(Vec::new()));
        put(&store, stepped());
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert("edited".into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let vims = Arc::new(FakeVims::new());
        for _ in 0..200 {
            vims.on(
                "github",
                crate::factory::vims::fake::Reply::ok(crate::factory::vims::fake::real::github(&[
                    ("rawphp", named),
                ])),
            );
        }
        *host.vims.lock().unwrap() = Some(vims.clone());
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let watched = vims.clone();
        let asked = tokio::task::spawn_blocking(move || {
            let templates = || {
                watched
                    .calls()
                    .iter()
                    .any(|call| call.command() == "templates show")
            };
            let mut moved_after = 0;
            came(|| {
                if templates() {
                    return true;
                }
                let Some(status) = status_of(&store, project(1)) else {
                    return false;
                };
                if status.pass > moved_after {
                    moved_after = status.pass;
                    clock.advance(Duration::from_secs(3600));
                }
                status.pass >= 3
            });
            templates()
        })
        .await
        .unwrap();
        running.abort();
        asked
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_finishing_vims_run_has_vims_asked_as_the_hosts_login_after_a_logins_edit() {
        assert!(asked_past_the_login("vims-login").await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_finishing_vims_run_has_vims_asked_as_no_fleet_login() {
        assert!(!asked_past_the_login("edited").await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fleet_project_s_passes_go_on_past_a_host_run_this_build_cannot_read() {
    let (dir, store) = open_store();
    store
        .lock()
        .unwrap()
        .apply_settings(settings_with(&[(1, LOGIN)]))
        .unwrap();
    let mut body = serde_json::to_value(match host_run(Vec::new()) {
        FactoryBody::HostRun(host_run) => host_run,
        _ => unreachable!(),
    })
    .unwrap();
    body["generation"] = json!("from a newer build");
    let record = json!({
        "owner": me().to_string(),
        "version": 1,
        "kind": "host_run",
        "body": body,
    });
    rusqlite::Connection::open(dir.path().join("foundry.db"))
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "host_run",
                format!("{}/1", run()),
                me().to_string(),
                1,
                record.to_string()
            ],
        )
        .unwrap();
    let host = fake_host();
    host.trackers
        .lock()
        .unwrap()
        .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
    let clock = Arc::new(FakeClock::new());
    let freshness = Arc::new(Freshness::new(clock.clone()));
    let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
    let running = tokio::spawn(service.serve());
    let status = tokio::task::spawn_blocking(move || {
        let mut moved_after = 0;
        let mut last = None;
        came(|| {
            let Some(status) = status_of(&store, project(1)) else {
                return false;
            };
            if status.pass > moved_after {
                moved_after = status.pass;
                clock.advance(Duration::from_secs(3600));
            }
            let done = status.pass >= 4;
            last = Some(status);
            done
        });
        last
    })
    .await
    .unwrap();
    running.abort();
    let status = status.expect("a status");
    assert!(status.pass >= 4, "{status:?}");
    assert_eq!(status.idle, None, "{status:?}");
}
