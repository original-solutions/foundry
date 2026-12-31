use foundry_proto::factory::{IdentityKey, Provider};
use serde_json::{Value, json};

use super::*;

const SHUT: &str = "This build cannot run Grok yet.";

fn scheduled() -> Value {
    json!({
        "origin": {
            "kind": "scheduled",
            "schedule": foundry_proto::ids::ScheduleId::random(),
            "slot": 1_766_400_000_000_u64,
        },
        "limit_minutes": 30,
        "on_limit": "stop",
    })
}

async fn refused(more: Value) -> (u16, Value) {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "fix login").await;
    let mut body = json!({ "model": "grok-marker", "provider": "grok" });
    for (field, value) in more.as_object().unwrap() {
        body[field] = value.clone();
    }
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(body),
        )
        .await;
    let snapshot = daemon.call("GET", "/api/state", None).await;
    assert!(!snapshot.body.contains("grok-marker"), "{}", snapshot.body);
    (reply.status, reply.json())
}

#[tokio::test]
async fn a_start_that_names_no_account_is_refused_and_no_session_is_recorded() {
    for more in [json!({}), json!({ "effort": "high" })] {
        assert_eq!(
            refused(more).await,
            (
                422,
                json!({
                    "error": "A Grok session must name its account.",
                    "field": "account",
                })
            )
        );
    }
}

#[tokio::test]
async fn a_start_on_an_account_this_machine_does_not_hold_says_so() {
    let (status, said) = refused(json!({ "account": IdentityKey::new("grok", "work") })).await;
    assert_eq!(status, 503, "{said}");
    assert_eq!(
        said,
        json!({ "error": "No Grok account on studio.", "reason": "no_account" })
    );
}

#[tokio::test]
async fn a_start_from_a_schedule_is_refused() {
    let mut more = scheduled();
    more["account"] = json!(IdentityKey::new("grok", "work"));
    assert_eq!(
        refused(more).await,
        (
            422,
            json!({
                "error": "A Grok session cannot start from a schedule.",
                "field": "origin",
            })
        )
    );
}

#[tokio::test]
async fn a_build_on_it_is_still_refused() {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "fix login").await;
    let before = daemon.records();
    let build = json!({
        "project": project,
        "model": "grok-marker",
        "effort": "high",
        "message": { "line": "Read the brief" },
        "login": "octocat",
        "run": "octocat__spoon-knife__9__1",
        "provider": "grok",
    });
    let path = format!("/api/workspaces/{workspace}/factory/session");
    let reply = daemon.settings(&path, &build.to_string(), true).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.json()["error"], SHUT);
    assert_eq!(daemon.records(), before);
}

#[tokio::test]
async fn a_sign_in_that_names_no_label_is_refused_and_makes_no_folder() {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    let path = daemon.store_path("accounts/sign-in");
    let reply = daemon
        .settings(&path, r#"{"provider":"grok"}"#, false)
        .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_ne!(reply.json()["error"], SHUT);
    assert!(!daemon.data.path().join("accounts").exists());
}

#[tokio::test]
async fn a_remove_of_an_account_this_machine_does_not_hold_says_so() {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    let account = foundry_proto::ids::AccountId::random();
    let path = daemon.store_path(&format!("accounts/{account}/remove"));
    let reply = daemon.settings(&path, "", false).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    assert_eq!(
        reply.json(),
        json!({ "error": format!("this machine holds no account {account}") })
    );
}

#[tokio::test]
async fn a_resume_with_no_account_on_record_is_refused_and_nothing_is_changed() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "resumed").await;
    let transcript = daemon.data.path().join("conv-a.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let id = {
        let mut store = daemon.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let mut record = peer_session(daemon.me, version, SessionState::Finished);
        let AnyRecord::Session(session) = &mut record else {
            unreachable!()
        };
        session.body.provider = Provider::Grok;
        session.body.workspace = workspace;
        session.body.since = Some(
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap()
                .as_millis()
                .try_into()
                .unwrap(),
        );
        session.body.conversation = Some("conv-a".into());
        session.body.transcript = Some(transcript.to_string_lossy().into_owned());
        let id = session.body.id;
        store.apply(&record, daemon.me).unwrap();
        id
    };
    let before = daemon.records();

    let reply = daemon
        .call("POST", &format!("/api/sessions/{id}/unsettle"), None)
        .await;

    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(
        reply.json(),
        json!({
            "error": "this Grok session has no account on record, so it cannot be resumed.",
        })
    );
    assert_eq!(daemon.records(), before);
}
