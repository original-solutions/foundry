use super::*;
use crate::gateway::Health;
use crate::secrets::{GATEWAY_MANAGEMENT, GATEWAY_URL};

const URL: &str = "https://gw-unique.example.test/v1";

fn clear(name: &str) -> String {
    serde_json::json!({ "name": name }).to_string()
}

#[tokio::test]
async fn a_clear_of_either_gateway_key_is_204_and_empties_it_while_the_install_url_is_set() {
    let daemon = Daemon::new(TURN).await;
    assert!(daemon.reader.install_set());
    daemon
        .secrets
        .set(GATEWAY_MANAGEMENT, "mgmt-unique-0123456789")
        .unwrap();
    assert_eq!(daemon.held(GATEWAY).map(|key| key.is_empty()), Some(false));
    for name in [GATEWAY, GATEWAY_MANAGEMENT] {
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
            .await;
        assert_eq!(reply.status, 204, "{name}: {}", reply.body);
        assert_eq!(reply.body, "");
        assert_eq!(daemon.held(name).as_deref(), Some(""), "{name}");
    }
}

#[tokio::test]
async fn a_clear_of_a_gateway_key_that_is_not_set_is_204() {
    let daemon = Daemon::without_install_url().await;
    for name in [GATEWAY_MANAGEMENT, GATEWAY_MANAGEMENT, GATEWAY, GATEWAY] {
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
            .await;
        assert_eq!(reply.status, 204, "{name}: {}", reply.body);
        assert_eq!(daemon.held(name).as_deref().unwrap_or(""), "", "{name}");
    }
}

#[tokio::test]
async fn the_install_url_still_refuses_a_gateway_url_clear_alone() {
    let daemon = Daemon::new(TURN).await;
    daemon.secrets.set(GATEWAY_URL, URL).unwrap();
    let reply = daemon
        .settings(
            &daemon.store_path("secrets/clear"),
            &clear(GATEWAY_URL),
            false,
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
    let reply = daemon
        .settings(&daemon.store_path("secrets/clear"), &clear(GATEWAY), false)
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
}

#[tokio::test]
async fn a_management_key_cleared_here_is_dropped_by_the_reader_that_held_it() {
    let daemon = Daemon::new(TURN).await;
    daemon
        .secrets
        .set(GATEWAY_MANAGEMENT, "mgmt-held-0123456789")
        .unwrap();
    let reader = daemon.reader.clone();
    reader.read_once().await;
    assert!(
        !matches!(reader.health(), Some(Health::NotSet)),
        "{:?}",
        reader.health()
    );
    let reply = daemon
        .settings(
            &daemon.store_path("secrets/clear"),
            &clear(GATEWAY_MANAGEMENT),
            false,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!reply.body.contains("mgmt-"), "{}", reply.body);
    reader.read_once().await;
    assert!(
        matches!(reader.health(), Some(Health::NotSet)),
        "{:?}",
        reader.health()
    );
}

#[tokio::test]
async fn a_clear_of_any_other_name_is_still_400() {
    let daemon = Daemon::new(TURN).await;
    daemon
        .secrets
        .set("vims", "vims-unique-0123456789")
        .unwrap();
    for name in ["vims", "github:octocat", "gateway-other"] {
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
            .await;
        assert_eq!(reply.status, 400, "{name}: {}", reply.body);
        assert_eq!(
            reply.json()["error"],
            "only gateway, gateway-management and gateway-url can be cleared",
            "{name}"
        );
    }
    assert_eq!(
        daemon.held("vims").as_deref(),
        Some("vims-unique-0123456789")
    );
}

#[tokio::test]
async fn a_body_it_cannot_read_is_told_the_three_names() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon
        .settings(
            &daemon.store_path("secrets/clear"),
            r#"{"name":"gateway","extra":1}"#,
            false,
        )
        .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        r#"the body must be exactly {"name": "<gateway, gateway-management or gateway-url>"}"#
    );
}

#[tokio::test]
async fn a_body_it_cannot_read_that_may_name_a_git_host_is_told_those_names_too() {
    let daemon = Daemon::new(TURN).await;
    for body in [
        r#"{"name":"gitlab:alice","extra":1}"#,
        r#"{"name":"GitLab:alice","extra":1}"#,
        r#"{"token":"gitlab:alice"}"#,
        "not json",
    ] {
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), body, false)
            .await;
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert_eq!(
            reply.json()["error"],
            r#"the body must be exactly {"name": "<gateway, gateway-management, gateway-url, gitlab:<login>, bitbucket:<account> or service:<hostname>>"}"#
        );
    }
}
