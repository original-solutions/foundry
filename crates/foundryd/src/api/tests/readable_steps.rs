use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::*;

const SECRET: &str = "zq7Kw2mPx9Rt4Lv8Bn3Yc6Hd";
const NOT_SHOWN: &str = "the secret store could not be read, so the answer, which must have the known secrets hidden, is not shown";

fn hook(payload: Value) -> String {
    format!("- hook: {payload}\n")
}

fn prompt() -> String {
    hook(json!({"event": "UserPromptSubmit", "prompt": "fix it"}))
}

fn runs(tool: &str, call: &str) -> String {
    hook(
        json!({"event": "PreToolUse", "tool_name": tool, "tool_use_id": call,
        "tool_input": {"command": format!("run {tool} {call}")}}),
    )
}

fn ran(call: &str) -> String {
    hook(json!({"event": "PostToolUse", "tool_name": "Bash", "tool_use_id": call}))
}

fn failed(tool: &str, call: &str, error: &str) -> String {
    hook(
        json!({"event": "PostToolUseFailure", "tool_name": tool, "tool_use_id": call,
        "error": error, "is_interrupt": false}),
    )
}

fn stop(said: &str) -> String {
    hook(json!({"event": "Stop", "last_assistant_message": said}))
}

async fn started(daemon: &Daemon) -> (SessionId, String) {
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "readable").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    (session, format!("/api/sessions/{session}/trail"))
}

async fn trail(daemon: &Daemon, path: &str) -> (String, Vec<Value>) {
    let reply = daemon.call("GET", path, None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let steps = reply.json()["steps"].as_array().unwrap().clone();
    (reply.body, steps)
}

async fn acted_out(script: String) -> (Daemon, String, String, Vec<Value>) {
    let daemon = Daemon::new(&format!("{script}- wait_input\n")).await;
    daemon.secrets.set("deploy_key", SECRET).unwrap();
    let (session, path) = started(&daemon).await;
    daemon.until_session(session, SessionState::Idle).await;
    let (body, steps) = trail(&daemon, &path).await;
    (daemon, path, body, steps)
}

#[tokio::test]
async fn of_two_commands_side_by_side_only_the_failed_one_is_marked_whichever_ends_first() {
    let output: String = (0..10_000u32)
        .map(|n| char::from_digit(n % 10, 10).unwrap())
        .collect();
    let error = format!("Exit code 3\n{output}");
    let results = [ran("toolu_good"), failed("Bash", "toolu_bad", &error)];
    for order in [[0, 1], [1, 0]] {
        let script = [
            prompt(),
            runs("Bash", "toolu_good"),
            runs("Bash", "toolu_bad"),
            results[order[0]].clone(),
            results[order[1]].clone(),
            stop("One failed.\nOne passed."),
        ]
        .concat();
        let (_daemon, _, body, steps) = acted_out(script).await;

        assert_eq!(steps.len(), 4, "{body}");
        assert_eq!(steps[1]["text"], "$ run Bash toolu_good");
        for field in ["outcome", "code", "error"] {
            assert_eq!(steps[1].get(field), None, "{order:?} {body}");
        }
        assert_eq!(steps[2]["outcome"], "failed");
        assert_eq!(steps[2]["code"], 3);
        assert_eq!(steps[2]["error"], output[9_000..]);
        assert_eq!(steps[3]["said"], "One failed.\nOne passed.");
        assert_eq!(steps[3]["text"], "");
        for step in &steps {
            for field in ["call", "tool_use_id", "id"] {
                assert_eq!(step.get(field), None, "{body}");
            }
        }
    }
}

#[tokio::test]
async fn a_failed_tool_that_is_no_command_has_no_error() {
    let script = [
        prompt(),
        hook(
            json!({"event": "PreToolUse", "tool_name": "Read", "tool_use_id": "r",
            "tool_input": {"file_path": "notes.md"}}),
        ),
        failed("Read", "r", "File does not exist."),
        stop("Gone."),
    ]
    .concat();
    let (_daemon, _, body, steps) = acted_out(script).await;
    assert_eq!(steps[1]["outcome"], "failed", "{body}");
    assert_eq!(steps[1].get("error"), None);
    assert!(!body.contains("does not exist"), "{body}");
}

#[tokio::test]
async fn a_secret_with_a_colour_code_in_it_that_crosses_the_cut_leaves_no_part_of_itself() {
    let (head, tail) = SECRET.split_at(10);
    let after = "x".repeat(990);
    let error = format!(
        "Exit code 1\n{}\n{head}\u{1b}[31m{tail}{after}",
        "y".repeat(500)
    );
    let script = [
        prompt(),
        runs("Bash", "a"),
        failed("Bash", "a", &error),
        stop("No."),
    ]
    .concat();
    let (_daemon, _, body, steps) = acted_out(script).await;
    let shown = steps[1]["error"].as_str().unwrap();
    assert!(shown.ends_with(&after), "{shown}");
    assert!(!shown.contains('\u{1b}'), "{shown}");
    for part in SECRET.as_bytes().windows(4) {
        let part = std::str::from_utf8(part).unwrap();
        assert!(!body.contains(part), "{part} is in {body}");
    }
}

#[tokio::test]
async fn a_secret_stored_after_its_step_was_kept_is_hidden_in_the_next_answer() {
    const LATER: &str = "Jf5Gs1Wq8Xe3Zu7Ao2Ti9Mb";
    let said = format!("The key is\n{LATER}");
    let script = [
        prompt(),
        runs("Bash", "a"),
        failed("Bash", "a", &format!("Exit code 1\n{LATER}")),
        stop(&said),
    ]
    .concat();
    let (daemon, path, body, _) = acted_out(script).await;
    assert!(body.contains(LATER), "{body}");

    daemon.secrets.set("later_key", LATER).unwrap();

    let (body, steps) = trail(&daemon, &path).await;
    assert!(!body.contains(LATER), "{body}");
    assert_eq!(steps[1]["error"], "Exit code 1\n***");
    assert_eq!(steps[2]["said"], "The key is\n***");
}

#[tokio::test]
async fn a_trail_is_refused_while_the_store_cannot_be_read_and_keeps_placeholders_after() {
    let script = [
        prompt(),
        runs("Bash", "a"),
        failed("Bash", "a", "Exit code 3\nno such file"),
        stop("Read me."),
    ]
    .concat();
    let daemon = Daemon::new(&format!("- sleep_ms: 1500\n{script}- wait_input\n")).await;
    let (session, path) = started(&daemon).await;
    daemon.unreadable.store(true, Ordering::SeqCst);
    daemon.until_session(session, SessionState::Idle).await;

    for reply in [
        daemon.call("GET", &path, None).await,
        carried(&daemon, &path, None).await,
    ] {
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(reply.json()["error"], NOT_SHOWN);
    }

    daemon.unreadable.store(false, Ordering::SeqCst);
    let (body, steps) = trail(&daemon, &path).await;
    let placeholder = "[hidden: the secret store could not be read]";
    assert_eq!(steps[1]["text"], placeholder, "{body}");
    assert_eq!(steps[1]["tool"], placeholder);
    assert_eq!(steps[1]["outcome"], "failed");
    assert_eq!(steps[1]["code"], 3);
    assert_eq!(steps[1].get("error"), None);
    assert_eq!(steps[2]["text"], "");
    assert_eq!(steps[2].get("said"), None);
}
