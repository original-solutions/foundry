use std::os::unix::fs::PermissionsExt as _;

use super::*;
use crate::github_http::{Http, Reply as GithubReply, Request as GithubRequest};
use crate::github_sign_in::{NO_GH, NOT_FINISHED, UNREACHABLE};

const KNOWN: &str = "gho_RouteFixtureToken0123456789abcde";

pub(super) struct Offline;

impl Http for Offline {
    fn send(&self, request: &GithubRequest) -> Result<GithubReply, String> {
        if request.path == "/user" && request.bearer == KNOWN {
            return Ok(GithubReply {
                status: 200,
                body: r#"{"login":"octocat"}"#.into(),
                more: false,
            });
        }
        Err("no test calls GitHub".into())
    }

    fn api(&self) -> &str {
        "http://github.test"
    }
}

async fn daemon(script: &str) -> (Daemon, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(&gh)).await;
    (daemon, dir)
}

fn folders(daemon: &Daemon) -> usize {
    std::fs::read_dir(daemon.data.path().join("github-sign-ins"))
        .map_or(0, |entries| entries.flatten().count())
}

async fn started(daemon: &Daemon) -> String {
    let reply = daemon
        .call("POST", &daemon.store_path("github/sign-in"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(keys_of(&reply.json()), ["sign_in", "terminal"]);
    format!(
        "{}/{}",
        daemon.store_path("github/sign-in"),
        reply.json()["sign_in"].as_str().unwrap()
    )
}

async fn ended(daemon: &Daemon, method: &str, path: &str) -> serde_json::Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let reply = daemon.call(method, path, None).await;
            assert_eq!(reply.status, 200, "{}", reply.body);
            let outcome = reply.json();
            if outcome["state"] != "pending" {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the sign-in ends within the wait")
}

#[tokio::test]
async fn a_sign_in_answers_its_terminal_and_then_its_outcome_to_a_read() {
    let (daemon, _gh) = daemon("exit 1").await;
    let path = started(&daemon).await;
    let failed = serde_json::json!({ "state": "failed", "reason": UNREACHABLE });
    assert_eq!(ended(&daemon, "GET", &path).await, failed);
    assert_eq!(ended(&daemon, "POST", &path).await, failed);
    assert_eq!(folders(&daemon), 0);
}

#[tokio::test]
async fn a_cancelled_sign_in_ends_and_leaves_no_folder() {
    let (daemon, _gh) = daemon("case \"$*\" in *--help*) exit 0 ;; esac\nsleep 60").await;
    let path = started(&daemon).await;
    assert_eq!(folders(&daemon), 1);
    let pending = daemon.call("GET", &path, None).await;
    assert_eq!(pending.json(), serde_json::json!({ "state": "pending" }));
    let reply = daemon.call("POST", &format!("{path}/cancel"), None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        ended(&daemon, "GET", &path).await,
        serde_json::json!({ "state": "failed", "reason": NOT_FINISHED })
    );
    assert_eq!(folders(&daemon), 0);
}

#[tokio::test]
async fn a_cancel_after_the_account_signed_in_is_409_and_says_the_token_is_stored_or_being_stored()
{
    let hosts = format!("github.com:\\n    user: octocat\\n    oauth_token: {KNOWN}\\n");
    let (daemon, _gh) = daemon(&format!(
        "case \"$*\" in *--help*) exit 0 ;; esac\nprintf '{hosts}' > \"$GH_CONFIG_DIR/hosts.yml\""
    ))
    .await;
    let path = started(&daemon).await;
    let signed_in = serde_json::json!({
        "state": "signed_in",
        "login": "octocat",
        "no_push": [],
        "unchecked": [],
    });
    assert_eq!(ended(&daemon, "GET", &path).await, signed_in);
    let reply = daemon.call("POST", &format!("{path}/cancel"), None).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        "it is too late to cancel this sign-in: its account signed in, and this machine is storing its token or has stored it"
    );
    assert_eq!(ended(&daemon, "GET", &path).await, signed_in);
}

#[tokio::test]
async fn a_machine_without_gh_is_503_and_says_to_install_it() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon
        .call("POST", &daemon.store_path("github/sign-in"), None)
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], NO_GH);
    assert_eq!(folders(&daemon), 0);
}

#[tokio::test]
async fn a_sign_in_that_cannot_start_is_500_and_points_at_the_log() {
    let (daemon, gh) = daemon("exit 1").await;
    std::fs::set_permissions(gh.path().join("gh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let reply = daemon
        .call("POST", &daemon.store_path("github/sign-in"), None)
        .await;
    assert_eq!(reply.status, 500, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        "the sign-in could not start; see the daemon log"
    );
}

#[tokio::test]
async fn a_sign_in_this_machine_never_started_is_404() {
    let daemon = Daemon::new(TURN).await;
    for sign_in in [MachineId::random().to_string(), "not-an-id".to_owned()] {
        let path = format!("{}/{sign_in}", daemon.store_path("github/sign-in"));
        for (method, path) in [("GET", path.clone()), ("POST", format!("{path}/cancel"))] {
            let reply = daemon.call(method, &path, None).await;
            assert_eq!(reply.status, 404, "{method} {path}: {}", reply.body);
        }
    }
}

#[tokio::test]
async fn a_carried_call_naming_another_machine_is_421_and_makes_no_folder() {
    let (daemon, _gh) = daemon("exit 1").await;
    let start = format!("/api/machines/{}/github/sign-in", MachineId::random());
    let outcome = format!("{start}/{}", MachineId::random());
    for path in [&start, &outcome, &format!("{outcome}/cancel")] {
        let reply = daemon.settings(path, "", true).await;
        assert_eq!(reply.status, 421, "{path}: {}", reply.body);
    }
    assert_eq!(folders(&daemon), 0);
}
