use super::*;

const TOKEN: &str = "glpat-unique-0123456789";

#[tokio::test]
async fn a_host_token_is_stored_replaced_and_cleared_by_the_routes() {
    let daemon = Daemon::new(TURN).await;
    for name in ["gitlab:alice", "bitbucket:acme", "service:git.example.test"] {
        for value in [TOKEN, "glpat-second-0123456789"] {
            let body = serde_json::json!({ "name": name, "value": value }).to_string();
            let reply = daemon
                .settings(&daemon.store_path("secrets"), &body, false)
                .await;
            assert_eq!(reply.status, 204, "{name}: {}", reply.body);
            assert_eq!(daemon.held(name).as_deref(), Some(value), "{name}");
        }
        for _ in 0..2 {
            let body = serde_json::json!({ "name": name }).to_string();
            let reply = daemon
                .settings(&daemon.store_path("secrets/clear"), &body, false)
                .await;
            assert_eq!(reply.status, 204, "{name}: {}", reply.body);
            assert_eq!(daemon.held(name), None, "{name}");
        }
    }
}

const NAMED: &str =
    "a token for a git host is named gitlab:<login>, bitbucket:<account> or service:<hostname>";

#[tokio::test]
async fn a_name_that_is_no_host_token_is_400_and_repeats_neither_it_nor_the_value() {
    let daemon = Daemon::new(TURN).await;
    for name in [
        "gitlab:Alice",
        "service:github.com",
        "service:git.test:8443",
    ] {
        let body = serde_json::json!({ "name": name, "value": TOKEN }).to_string();
        let reply = daemon
            .settings(&daemon.store_path("secrets"), &body, false)
            .await;
        assert_eq!(reply.status, 400, "{name}: {}", reply.body);
        assert!(!reply.body.contains(name), "{}", reply.body);
        assert!(!reply.body.contains(TOKEN), "{}", reply.body);
        assert!(reply.body.contains(NAMED), "{}", reply.body);
        assert_eq!(daemon.held(name), None, "{name}");

        let body = serde_json::json!({ "name": name }).to_string();
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &body, false)
            .await;
        assert_eq!(reply.status, 400, "{name}: {}", reply.body);
        assert!(!reply.body.contains(name), "{}", reply.body);
        assert!(reply.body.contains(NAMED), "{}", reply.body);
    }
}
