use super::*;

const PRINTS: &str = "- print_args\n- hook: {event: Stop}\n- wait_input\n";

async fn args_of(daemon: &Daemon, session: SessionId) -> Vec<String> {
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;
    let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
    screen
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("ARG="))
        .map(str::to_owned)
        .collect()
}

fn after(args: &[String], flag: &str) -> Option<String> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).cloned()
}

async fn placed_args(effort: Option<&str>, name: &str) -> Vec<String> {
    let daemon = Daemon::new(PRINTS).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 1, 1.8);
    let mut body = choose(project, name);
    if let Some(effort) = effort {
        body["effort"] = serde_json::json!(effort);
    }
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 202, "{}", reply.body);

    daemon.sample(daemon.me, 1, 0.4);
    let started = tokio::time::Instant::now();
    let made = loop {
        if let Some(made) = daemon.workspace_named(name)
            && !daemon.sessions_in(made.id).is_empty()
        {
            break made;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "not placed within 10 seconds of a machine qualifying"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let session = daemon.sessions_in(made.id)[0].id;
    args_of(&daemon, session).await
}

#[tokio::test]
async fn an_any_machine_start_that_waits_launches_with_its_effort_once_placed() {
    let args = placed_args(Some("high"), "effortful").await;
    assert_eq!(
        after(&args, "--effort").as_deref(),
        Some("high"),
        "{args:?}"
    );
}

#[tokio::test]
async fn an_any_machine_start_with_no_effort_launches_with_no_effort_flag() {
    let args = placed_args(None, "plain").await;
    assert!(!args.iter().any(|a| a == "--effort"), "{args:?}");
}

#[tokio::test]
async fn an_any_machine_start_with_an_unknown_effort_is_refused_on_the_effort_field() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let mut body = choose(project, "unknown");
    body["effort"] = serde_json::json!("ultra");
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.json()["field"], "effort", "{}", reply.body);
    assert!(daemon.workspace_named("unknown").is_none());
}

#[tokio::test]
async fn a_create_on_a_named_machine_takes_no_effort() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let body = serde_json::json!({
        "project": project, "base": "main", "name": "named", "machine": daemon.me,
        "effort": "high",
    });
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(daemon.workspace_named("named").is_none());
}

#[tokio::test]
async fn a_vims_start_with_an_unknown_effort_is_refused_on_the_effort_field() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let body = serde_json::json!({
        "project": project, "base": "main", "name": "remote", "machine": "vims",
        "model": MODEL, "prompt": "Fix the login page.", "effort": "ultra",
    });
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    let json: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(json["field"], "effort", "{}", reply.body);
}

#[tokio::test]
async fn a_vims_start_ignores_its_effort() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let body = serde_json::json!({
        "project": project, "base": "main", "name": "remote", "machine": "vims",
        "model": MODEL, "prompt": "Fix the login page.", "effort": "high",
    });
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(
        reply
            .body
            .contains(crate::factory::vims::rules::NOT_ON_GITHUB),
        "{}",
        reply.body
    );
    assert!(!reply.body.contains("effort"), "{}", reply.body);
}
