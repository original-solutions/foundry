use std::sync::atomic::Ordering;

use super::*;

const A_FAILED_COMMAND: &str = "
- hook: {event: UserPromptSubmit, prompt: \"run it\"}
- hook: {event: PreToolUse, tool_name: Bash, tool_use_id: one, tool_input: {command: \"make\"}}
- hook: {event: PostToolUseFailure, tool_name: Bash, tool_use_id: one, error: \"Exit code 2\\nboom\", is_interrupt: false}
- hook: {event: Stop, last_assistant_message: \"It failed.\\n\\nSee above.\"}
- wait_input
";

#[tokio::test]
async fn the_trail_route_tells_a_failed_step_and_answers_503_while_the_store_cannot_be_read() {
    let daemon = Daemon::new(A_FAILED_COMMAND).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "stepped").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    let path = format!("/api/sessions/{session}/trail");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut steps = loop {
        let reply = daemon.call("GET", &path, None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let steps = reply.json()["steps"].clone();
        if steps.as_array().is_some_and(|steps| steps.len() == 3) {
            break steps;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not three steps in {steps}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    for step in steps.as_array_mut().unwrap() {
        assert!(step.as_object_mut().unwrap().remove("at").is_some());
    }
    assert_eq!(
        steps,
        serde_json::json!([
            {"kind": "prompt", "text": "run it"},
            {"kind": "tool", "text": "$ make", "tool": "Bash",
             "outcome": "failed", "code": 2, "error": "Exit code 2\nboom"},
            {"kind": "done", "text": "", "said": "It failed.\n\nSee above."},
        ])
    );

    daemon.unreadable.store(true, Ordering::SeqCst);
    for method in ["GET", "POST"] {
        let reply = daemon.call(method, &path, None).await;
        assert_eq!(reply.status, 503, "{method}: {}", reply.body);
        assert!(
            reply
                .body
                .contains("the secret store could not be read, so the answer"),
            "{}",
            reply.body
        );
        assert!(!reply.body.contains("make"), "{}", reply.body);
    }
    daemon.unreadable.store(false, Ordering::SeqCst);
    assert_eq!(daemon.call("GET", &path, None).await.status, 200);
}
