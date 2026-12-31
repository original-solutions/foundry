use super::*;
use crate::secrets::GATEWAY_URL;

const URL: &str = "https://gw-unique.example.test/v1";
const NOT_URL: &str = "the gateway URL must be an http or https URL with a host, on one line";
const FROM_INSTALL: &str = "the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here";

fn clear(name: &str) -> String {
    serde_json::json!({ "name": name }).to_string()
}

#[tokio::test]
async fn a_gateway_url_stored_here_is_204_and_lands_in_the_store_and_in_no_answer() {
    let daemon = Daemon::without_install_url().await;
    for url in [URL, "http://10.0.0.7:8080", "HTTPS://Gw.Test/"] {
        let reply = daemon
            .settings(
                &daemon.store_path("secrets"),
                &secret(GATEWAY_URL, url),
                false,
            )
            .await;
        assert_eq!(reply.status, 204, "{url}: {}", reply.body);
        assert_eq!(reply.body, "");
        assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(url));
    }
}

#[tokio::test]
async fn a_gateway_url_that_is_not_an_http_or_https_url_on_one_line_is_400_and_stores_nothing() {
    let daemon = Daemon::without_install_url().await;
    for url in [
        "ftp://gw.test",
        "gw.test",
        "http://",
        "https://",
        "http://gw test",
        "http:/gw.test",
        "file:///etc/passwd",
        "javascript:alert(1)",
    ] {
        let reply = daemon
            .settings(
                &daemon.store_path("secrets"),
                &secret(GATEWAY_URL, url),
                false,
            )
            .await;
        assert_eq!(reply.status, 400, "{url}: {}", reply.body);
        assert_eq!(reply.json()["error"], NOT_URL, "{url}");
        assert_eq!(daemon.held(GATEWAY_URL), None, "{url}");
    }
    let reply = daemon
        .settings(
            &daemon.store_path("secrets"),
            &secret(GATEWAY_URL, "http://gw.test\nx"),
            false,
        )
        .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(daemon.held(GATEWAY_URL), None);
}

#[tokio::test]
async fn a_clear_with_no_install_url_is_204_and_empties_the_stored_url() {
    let daemon = Daemon::without_install_url().await;
    daemon.secrets.set(GATEWAY_URL, URL).unwrap();
    let reply = daemon
        .settings(
            &daemon.store_path("secrets/clear"),
            &clear(GATEWAY_URL),
            false,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(reply.body, "");
    assert_eq!(daemon.held(GATEWAY_URL).as_deref().unwrap_or(""), "");
    let again = daemon
        .settings(
            &daemon.store_path("secrets/clear"),
            &clear(GATEWAY_URL),
            false,
        )
        .await;
    assert_eq!(again.status, 204, "{}", again.body);
}

#[tokio::test]
async fn a_clear_while_the_install_url_is_set_is_409_and_leaves_the_store() {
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
    assert_eq!(reply.json()["error"], FROM_INSTALL);
    assert!(!reply.body.contains(URL), "{}", reply.body);
    assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
}

#[tokio::test]
async fn a_clear_of_any_other_name_or_a_bad_body_is_400_and_clears_nothing() {
    let daemon = Daemon::without_install_url().await;
    daemon.secrets.set("github:octocat", TOKEN).unwrap();
    for body in [
        clear("github:octocat"),
        clear("vims"),
        "not json".to_owned(),
        r#"{"name":"gateway-url","value":"x"}"#.to_owned(),
    ] {
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &body, false)
            .await;
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
    }
    assert_eq!(daemon.held("github:octocat").as_deref(), Some(TOKEN));
    assert!(daemon.held(GATEWAY).is_some());
}

#[tokio::test]
async fn a_carried_clear_naming_another_machine_is_421() {
    let daemon = Daemon::without_install_url().await;
    daemon.secrets.set(GATEWAY_URL, URL).unwrap();
    let path = format!("/api/machines/{}/secrets/clear", MachineId::random());
    let reply = daemon.settings(&path, &clear(GATEWAY_URL), true).await;
    assert_eq!(reply.status, 421, "{}", reply.body);
    assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
}
