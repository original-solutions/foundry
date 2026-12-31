use super::*;

fn sign_in_path(daemon: &Daemon) -> String {
    daemon.store_path("accounts/sign-in")
}

#[tokio::test]
async fn a_carried_sign_in_naming_another_machine_is_421_and_makes_no_folder() {
    let daemon = Daemon::new(TURN).await;
    let other = MachineId::random();
    for path in [
        format!("/api/machines/{other}/accounts/sign-in"),
        format!(
            "/api/machines/{other}/accounts/sign-in/{}",
            MachineId::random()
        ),
    ] {
        let reply = daemon
            .settings(&path, r#"{"provider":"claude"}"#, true)
            .await;
        assert_eq!(reply.status, 421, "{path}: {}", reply.body);
    }
    assert!(!daemon.data.path().join("accounts").exists());
}

#[tokio::test]
async fn a_sign_in_body_that_is_not_the_claude_provider_is_400_with_one_fixed_text() {
    let daemon = Daemon::new(TURN).await;
    let mut texts = Vec::new();
    for body in [
        "",
        "not json",
        "{}",
        r#"{"provider":"gemini"}"#,
        r#"{"provider":"claude","extra":1}"#,
        r#"{"provider":3}"#,
    ] {
        let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
        texts.push(reply.json()["error"].as_str().unwrap().to_owned());
    }
    assert!(texts.iter().all(|t| t == &texts[0]), "{texts:?}");
    assert!(!texts[0].contains("gemini"), "{}", texts[0]);
    assert!(!daemon.data.path().join("accounts").exists());
}

#[tokio::test]
async fn a_session_start_on_codex_with_no_codex_account_says_so_and_starts_nothing() {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "fix login").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({ "model": "gpt-5.5", "provider": "codex" })),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "No Codex account is on studio.");
    let snapshot = daemon.call("GET", "/api/state", None).await;
    assert!(!snapshot.body.contains("gpt-5.5"), "{}", snapshot.body);
}

#[tokio::test]
async fn a_codex_sign_in_starts_a_terminal_in_a_folder_of_its_own() {
    let daemon = Daemon::new(TURN).await;
    daemon.list_me("studio");
    for body in [
        r#"{"provider":"codex","label":"work"}"#,
        r#"{"provider":"codex","label":"home","device_auth":true}"#,
    ] {
        let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
        assert_eq!(reply.status, 200, "{body}: {}", reply.body);
        let started = reply.json();
        assert!(started["terminal"].is_string(), "{body}: {started}");
        let folder = daemon
            .data
            .path()
            .join("accounts")
            .join(started["sign_in"].as_str().unwrap());
        assert!(folder.is_dir(), "{body}: {}", folder.display());
    }
}

#[tokio::test]
async fn a_claude_sign_in_that_carries_a_codex_field_is_refused_as_any_other_extra() {
    let daemon = Daemon::new(TURN).await;
    for body in [
        r#"{"provider":"claude","label":"work"}"#,
        r#"{"provider":"claude","device_auth":true}"#,
    ] {
        let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
        assert_eq!(
            reply.json()["error"],
            r#"the body must be exactly {"provider": "claude"}"#,
            "{body}"
        );
    }
    assert!(!daemon.data.path().join("accounts").exists());
}

#[tokio::test]
async fn the_outcome_of_a_sign_in_this_machine_never_started_is_404() {
    let daemon = Daemon::new(TURN).await;
    for sign_in in [MachineId::random().to_string(), "not-an-id".to_owned()] {
        let path = format!("{}/{sign_in}", sign_in_path(&daemon));
        let reply = daemon.settings(&path, "", false).await;
        assert_eq!(reply.status, 404, "{sign_in}: {}", reply.body);
    }
}

#[tokio::test]
async fn a_sign_in_whose_login_cannot_be_read_ends_failed_with_the_unchecked_sentence() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon
        .settings(&sign_in_path(&daemon), r#"{"provider":"claude"}"#, false)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let started = reply.json();
    let mut keys: Vec<_> = started.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["sign_in", "terminal"]);
    let path = format!(
        "{}/{}",
        sign_in_path(&daemon),
        started["sign_in"].as_str().unwrap()
    );
    let ended = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let reply = daemon.settings(&path, "", false).await;
            assert_eq!(reply.status, 200, "{}", reply.body);
            let outcome = reply.json();
            if outcome["state"] != "pending" {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the sign-in ends within the wait");
    assert_eq!(
        ended,
        serde_json::json!({
            "state": "failed",
            "reason": crate::accounts::NOT_CHECKED,
        })
    );
}
