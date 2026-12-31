use super::*;
use crate::store::cleanups::Cleaned;
use crate::store::{Measurement, NamedSize, WorkspaceSize};

const GB: u64 = 1_000_000_000;

fn measured(workspaces: Vec<WorkspaceSize>) -> Measurement {
    Measurement {
        at: 1_700_000_000,
        size: 1_000 * GB,
        free: 400 * GB,
        worktrees: 100 * GB,
        build_files: 200 * GB,
        clones: 50 * GB,
        foundry: 25 * GB,
        other: Some(225 * GB),
        unread: 3,
        workspaces,
        unclaimed: vec![NamedSize {
            name: "left-behind".into(),
            bytes: 7 * GB,
        }],
        outside: vec![NamedSize {
            name: ".cache".into(),
            bytes: 9 * GB,
        }],
    }
}

fn cleaned(name: &str) -> Cleaned {
    Cleaned {
        project: Some(ProjectId::random()),
        workspace: Some(WorkspaceId::random()),
        name: Some(name.into()),
        kind: "worktree",
        reason: "by_hand",
    }
}

async fn asked(daemon: &Daemon, call: &str, body: Option<serde_json::Value>) -> Reply {
    let me = daemon.me;
    daemon
        .call("POST", &format!("/api/machines/{me}/{call}"), body)
        .await
}

async fn answered(
    daemon: &Daemon,
    call: &str,
    body: Option<serde_json::Value>,
) -> serde_json::Value {
    let reply = asked(daemon, call, body).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

fn ids(answer: &serde_json::Value) -> Vec<i64> {
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn before_the_first_measurement_the_live_workspaces_are_answered_with_no_sizes() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let id = daemon.create_workspace(project, "fix-login").await;

    assert_eq!(
        answered(&daemon, "storage", None).await,
        serde_json::json!({
            "measured": null,
            "workspaces": [{
                "id": id,
                "project": project,
                "name": "fix-login",
                "worktree": null,
                "build_files": null,
                "reason": "Quiet",
                "large": false,
            }],
            "unclaimed": [],
            "outside": [],
        })
    );
}

#[tokio::test]
async fn the_newest_measurement_is_answered_with_each_live_workspaces_sizes() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let sized = daemon.create_workspace(project, "sized").await;
    let newer = daemon.create_workspace(project, "newer").await;
    daemon
        .store
        .lock()
        .unwrap()
        .keep_measurement(&measured(vec![
            WorkspaceSize {
                id: sized,
                worktree: 2 * GB,
                build_files: 40 * GB,
            },
            WorkspaceSize {
                id: WorkspaceId::random(),
                worktree: GB,
                build_files: GB,
            },
        ]))
        .unwrap();

    let answer = answered(&daemon, "storage", None).await;
    assert_eq!(
        answer["measured"],
        serde_json::json!({
            "at": 1_700_000_000,
            "size": 1_000 * GB,
            "free": 400 * GB,
            "worktrees": 100 * GB,
            "build_files": 200 * GB,
            "clones": 50 * GB,
            "foundry": 25 * GB,
            "other": 225 * GB,
            "unread": 3,
        })
    );
    assert_eq!(
        answer["unclaimed"],
        serde_json::json!([{ "name": "left-behind", "bytes": 7 * GB }])
    );
    assert_eq!(
        answer["outside"],
        serde_json::json!([{ "name": ".cache", "bytes": 9 * GB }])
    );
    let rows = answer["workspaces"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{answer}");
    let row = |id: WorkspaceId| {
        rows.iter()
            .find(|row| row["id"] == id.to_string())
            .unwrap_or_else(|| panic!("{id} is not in {answer}"))
    };
    assert_eq!(row(sized)["worktree"], 2 * GB);
    assert_eq!(row(sized)["build_files"], 40 * GB);
    assert_eq!(row(sized)["large"], false, "it is not in use");
    assert_eq!(row(newer)["worktree"], serde_json::Value::Null);
    assert_eq!(row(newer)["build_files"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_workspace_in_use_is_large_from_20_gb_of_build_files() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let id = daemon.create_workspace(project, "busy").await;
    let shell = daemon
        .call("POST", &format!("/api/workspaces/{id}/shells"), None)
        .await;
    assert_eq!(shell.status, 201, "{}", shell.body);
    for (build_files, large) in [(20 * GB - 1, false), (20 * GB, true)] {
        daemon
            .store
            .lock()
            .unwrap()
            .keep_measurement(&measured(vec![WorkspaceSize {
                id,
                worktree: 30 * GB,
                build_files,
            }]))
            .unwrap();
        let answer = answered(&daemon, "storage", None).await;
        assert_eq!(answer["workspaces"][0]["reason"], "In use", "{answer}");
        assert_eq!(answer["workspaces"][0]["large"], large, "{build_files}");
    }
}

#[tokio::test]
async fn a_factory_workspace_in_use_is_large_though_its_reason_is_the_factorys() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let id = daemon
        .workspaces
        .create_with(
            project,
            "built",
            crate::workspaces::Checkout::NewBranch {
                base: "main".into(),
                branch: None,
            },
            crate::workspaces::Setup::None,
            Some(crate::workspaces::FactoryTag {
                project,
                run: "o__r__1__1".into(),
            }),
        )
        .await
        .unwrap();
    daemon
        .store
        .lock()
        .unwrap()
        .keep_measurement(&measured(vec![WorkspaceSize {
            id,
            worktree: 30 * GB,
            build_files: 20 * GB,
        }]))
        .unwrap();
    let said = async || {
        let answer = answered(&daemon, "storage", None).await;
        let row = &answer["workspaces"][0];
        assert_eq!(
            row["reason"], "Factory workspace: the factory archives it",
            "{answer}"
        );
        row["large"].clone()
    };
    assert_eq!(said().await, false);

    let shell = daemon
        .call("POST", &format!("/api/workspaces/{id}/shells"), None)
        .await;
    assert_eq!(shell.status, 201, "{}", shell.body);

    assert_eq!(said().await, true);
}

#[tokio::test]
async fn an_archived_workspace_is_not_answered() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let id = daemon.create_workspace(project, "gone").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{id}/archive"),
            Some(serde_json::json!({ "force": true })),
        )
        .await;
    assert!(reply.status < 300, "{}", reply.body);
    daemon
        .store
        .lock()
        .unwrap()
        .keep_measurement(&measured(vec![WorkspaceSize {
            id,
            worktree: GB,
            build_files: GB,
        }]))
        .unwrap();
    assert_eq!(
        answered(&daemon, "storage", None).await["workspaces"],
        serde_json::json!([])
    );
}

#[tokio::test]
async fn the_first_cleanups_answer_leads_with_a_failed_row_older_than_100_done_ones() {
    let daemon = Daemon::new(TURN).await;
    let now = crate::usage::unix_now();
    let stuck = cleaned("stuck");
    let folder = WorkspaceId::random();
    let failed = {
        let mut store = daemon.store.lock().unwrap();
        let failed = store.start_cleanup(folder, now - 9_000, &stuck).unwrap();
        store.fail_cleanup(failed, "Permission denied").unwrap();
        for n in 0..205 {
            let id = store
                .start_cleanup(WorkspaceId::random(), now - 8_000 + n, &cleaned("done"))
                .unwrap();
            store.measure_cleanup(id, 10).unwrap();
            store.finish_cleanup(id, now - 100).unwrap();
        }
        failed
    };

    for nothing in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({ "before": null })),
    ] {
        let first = answered(&daemon, "cleanups", nothing).await;
        assert_eq!(
            first["rows"][0],
            serde_json::json!({
                "id": failed,
                "at": now - 9_000,
                "ended": null,
                "project": stuck.project,
                "workspace": stuck.workspace,
                "name": "stuck",
                "kind": "worktree",
                "reason": "by_hand",
                "state": "failed",
                "bytes": null,
                "tries": 1,
                "error": "Permission denied",
            })
        );
        let rows = ids(&first);
        assert_eq!(rows.len(), 101);
        assert_eq!(
            rows[1..],
            ((failed + 106)..=(failed + 205)).rev().collect::<Vec<_>>()
        );
        assert_eq!(first["freed"], 2_050);
        assert!(!first.to_string().contains(&folder.to_string()), "{first}");
    }

    let second = answered(
        &daemon,
        "cleanups",
        Some(serde_json::json!({ "before": failed + 106 })),
    )
    .await;
    assert_eq!(
        ids(&second),
        ((failed + 6)..=(failed + 105)).rev().collect::<Vec<_>>()
    );
    assert_eq!(keys_of(&second), ["rows"]);
    assert_eq!(second["rows"][0]["state"], "done");
    assert_eq!(second["rows"][0]["bytes"], 10);
    assert_eq!(second["rows"][0]["ended"], now - 100);

    let last = answered(
        &daemon,
        "cleanups",
        Some(serde_json::json!({ "before": failed + 6 })),
    )
    .await;
    assert_eq!(
        ids(&last),
        ((failed + 1)..=(failed + 5)).rev().collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn the_space_freed_counts_only_the_last_7_days() {
    let daemon = Daemon::new(TURN).await;
    let now = crate::usage::unix_now();
    {
        let mut store = daemon.store.lock().unwrap();
        for (ended, bytes) in [(now - 8 * 86_400, 1_000), (now - 6 * 86_400, 30)] {
            let id = store
                .start_cleanup(WorkspaceId::random(), ended, &cleaned("done"))
                .unwrap();
            store.measure_cleanup(id, bytes).unwrap();
            store.finish_cleanup(id, ended).unwrap();
        }
    }
    let answer = answered(&daemon, "cleanups", None).await;
    assert_eq!(answer["freed"], 30);
    assert_eq!(answer["rows"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_before_that_is_no_row_number_is_400() {
    let daemon = Daemon::new(TURN).await;
    for wrong in [
        serde_json::json!({ "before": "7" }),
        serde_json::json!({ "before": 1.5 }),
        serde_json::json!("7"),
    ] {
        let reply = asked(&daemon, "cleanups", Some(wrong.clone())).await;
        assert_eq!(reply.status, 400, "{wrong}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{}", reply.body);
        assert_eq!(reply.json()["reason"], "bad_before", "{wrong}");
    }
}

#[tokio::test]
async fn a_carried_call_naming_another_machine_is_404() {
    let daemon = Daemon::new(TURN).await;
    let stranger = MachineId::random();
    for call in ["storage", "cleanups"] {
        let reply = daemon
            .settings(&format!("/api/machines/{stranger}/{call}"), "", true)
            .await;
        assert_eq!(reply.status, 404, "{call}: {}", reply.body);
    }
}
