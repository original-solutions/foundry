use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::*;

#[test]
fn a_seat_runs_with_the_arbiters_flags_read_grep_and_glob_only_and_no_setting_sources() {
    assert_eq!(council_factory_args("max"), arbiter_factory_args("max"));
    assert_eq!(
        council_factory_args("low"),
        [
            factory_args("low"),
            vec![
                "--setting-sources".into(),
                String::new(),
                "--tools".into(),
                "Read,Grep,Glob".into(),
            ],
        ]
        .concat()
    );
}

#[test]
fn a_seat_sees_no_hub() {
    use FactoryArgs::Council;
    assert!(!sees_hub(Some(Council)));
    assert!(!hub_flag(Some(Council), false));
    assert!(!hub_flag(Some(Council), true));
}

#[test]
fn the_seat_check_replaces_the_plain_pre_tool_use_post_and_nothing_else_changes() {
    let curl = Path::new(CURL);
    let seat = council_settings_json(curl, Path::new(REFUSALS));
    let factory = factory_settings_json(curl, None);
    let entries = seat["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{seat}");
    assert_eq!(entries[0]["matcher"], "*", "{seat}");
    let hooks = entries[0]["hooks"].as_array().unwrap();
    assert_eq!(hooks.len(), 1, "{seat}");
    assert_eq!(hooks[0]["type"], "command");
    let check = command(&seat, "PreToolUse");
    assert_ne!(check, command(&factory, "PreToolUse"));
    assert!(check.contains(&shell_quote(CURL)), "{check}");
    assert!(check.contains(&shell_quote(REFUSALS)), "{check}");
    assert_eq!(check.matches("curl ").count(), 1, "{check}");

    let mut rest = seat.clone();
    rest["hooks"]["PreToolUse"] = factory["hooks"]["PreToolUse"].clone();
    assert_eq!(rest, factory);
    assert_eq!(factory_settings_json(curl, None), factory);
    assert_ne!(
        command(&settings_json(curl), "PreToolUse"),
        command(&seat, "PreToolUse")
    );
}

#[test]
fn the_allow_and_the_deny_are_pre_tool_use_decisions() {
    assert_eq!(
        tool_allow(Hook::PreToolUse),
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
        }})
    );
    assert_eq!(
        tool_deny(Hook::PreToolUse, "/etc/passwd is outside"),
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "/etc/passwd is outside",
        }})
    );
}

fn unchecked() -> Value {
    tool_deny(Hook::PreToolUse, SEAT_UNCHECKED)
}

fn printed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
}

const REFUSALS: &str = "/data/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8/council-refused";

fn lines_in(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

fn checked_against(status: &str, body: &str) -> (usize, Value) {
    let dir = tempfile::tempdir().unwrap();
    let refusals = dir.path().join("refused");
    let (posts, decision) = checked_noting(status, body, &refusals);
    let noted = lines_in(&refusals);
    let expected = usize::from(decision == unchecked());
    assert_eq!(noted, expected, "{status} {body}: {decision}");
    (posts, decision)
}

fn checked_noting(status: &str, body: &str, refusals: &Path) -> (usize, Value) {
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let curl = dir.path().join("s.curl");
    let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
    write_curl_config(&curl, &url, TOKEN).unwrap();
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let payload = r#"{"hook_event_name":"PreToolUse","tool_name":"Read"}"#;
    listener.set_nonblocking(true).unwrap();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::clone(&done);
    let server = std::thread::spawn(move || {
        let (mut posts, end) = (
            0,
            std::time::Instant::now() + std::time::Duration::from_secs(4),
        );
        while std::time::Instant::now() < end && !finished.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let mut seen = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !String::from_utf8_lossy(&seen).contains(r#""Read"}"#) {
                        let n = stream.read(&mut chunk).unwrap();
                        assert!(n > 0, "the request ended early");
                        seen.extend_from_slice(&chunk[..n]);
                    }
                    stream.write_all(answer.as_bytes()).unwrap();
                    posts += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("accept: {e}"),
            }
        }
        posts
    });
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command(
            &council_settings_json(&curl, refusals),
            "PreToolUse",
        ))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(payload.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    done.store(true, Ordering::SeqCst);
    assert!(output.status.success(), "the check fails");
    assert!(
        output.stderr.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    (server.join().unwrap(), printed(&text))
}

#[test]
fn each_unchecked_deny_adds_a_line_to_the_refusals_and_a_daemons_answer_adds_none() {
    let dir = tempfile::tempdir().unwrap();
    let refusals = dir.path().join("refused");
    checked_noting("500 Internal Server Error", "", &refusals);
    checked_noting("200 OK", "allow", &refusals);
    assert_eq!(lines_in(&refusals), 2);
    checked_noting(
        "200 OK",
        &tool_allow(Hook::PreToolUse).to_string(),
        &refusals,
    );
    checked_noting(
        "200 OK",
        &tool_deny(Hook::PreToolUse, "outside").to_string(),
        &refusals,
    );
    assert_eq!(lines_in(&refusals), 2);
}

#[test]
fn the_check_gives_the_daemon_the_seconds_the_walk_is_held_under() {
    let command = check_command(
        Path::new("curl"),
        Hook::PreToolUse,
        SEAT_UNCHECKED,
        Some(Path::new("refused")),
    );
    assert!(
        command.contains(&format!(" -m {SEAT_CHECK_SECONDS} ")),
        "{command}"
    );
}

#[test]
fn an_unchecked_deny_appends_the_line_the_daemon_writes_for_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let refusals = dir.path().join("refused");
    checked_noting("500 Internal Server Error", "", &refusals);
    checked_noting("200 OK", "allow", &refusals);
    assert_eq!(
        std::fs::read_to_string(&refusals).unwrap(),
        crate::sessions::factory::SEAT_REFUSAL.repeat(2)
    );
}

#[test]
fn a_refusals_file_that_cannot_be_written_still_leaves_the_deny_printed() {
    let dir = tempfile::tempdir().unwrap();
    let refusals = dir.path().join("missing").join("refused");
    let (_, decision) = checked_noting("500 Internal Server Error", "", &refusals);
    assert_eq!(decision, unchecked());
    assert!(!refusals.exists());
}

#[test]
fn the_check_prints_the_daemons_allow_when_it_answers_the_allow() {
    let (posts, decision) = checked_against("200 OK", &tool_allow(Hook::PreToolUse).to_string());
    assert_eq!(posts, 1);
    assert_eq!(decision, tool_allow(Hook::PreToolUse));
}

#[test]
fn the_check_prints_the_daemons_deny_with_its_reason() {
    let deny = tool_deny(
        Hook::PreToolUse,
        "/etc/passwd is outside the seat's workspace",
    );
    let (posts, decision) = checked_against("200 OK", &deny.to_string());
    assert_eq!(posts, 1);
    assert_eq!(decision, deny);
}

#[test]
fn the_check_denies_on_a_server_error_whatever_its_body() {
    for body in [String::new(), tool_allow(Hook::PreToolUse).to_string()] {
        let (posts, decision) = checked_against("500 Internal Server Error", &body);
        assert_eq!(posts, 1, "{body}");
        assert_eq!(decision, unchecked(), "{body}");
    }
}

#[test]
fn the_check_denies_when_the_daemon_answers_no_body_or_another_one() {
    for (status, body) in [
        ("204 No Content", String::new()),
        ("200 OK", String::new()),
        ("200 OK", "allow".to_owned()),
        ("200 OK", format!("{} ", tool_allow(Hook::PreToolUse))),
        ("200 OK", format!("x{}", tool_allow(Hook::PreToolUse))),
        (
            "200 OK",
            json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "ask",
            }})
            .to_string(),
        ),
        ("403 Forbidden", tool_allow(Hook::PreToolUse).to_string()),
        ("201 Created", tool_allow(Hook::PreToolUse).to_string()),
    ] {
        let (posts, decision) = checked_against(status, &body);
        assert_eq!(posts, 1, "{status} {body}");
        assert_eq!(decision, unchecked(), "{status} {body}");
    }
}

#[test]
fn the_check_denies_while_nothing_listens_after_the_retries() {
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let curl = dir.path().join("s.curl");
    let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
    write_curl_config(&curl, &url, TOKEN).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let slept = dir.path().join("slept");
    let stub = bin.join("sleep");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"$1\" >> {}\n",
            shell_quote(&slept.to_string_lossy())
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let refusals = dir.path().join("refused");
    let started = std::time::Instant::now();
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command(
            &council_settings_json(&curl, &refusals),
            "PreToolUse",
        ))
        .env("PATH", path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(br#"{"hook_event_name":"PreToolUse","tool_name":"Read"}"#)
        .unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success(), "the check fails");
    assert_eq!(
        printed(&String::from_utf8(output.stdout).unwrap()),
        unchecked()
    );
    assert_eq!(
        std::fs::read_to_string(&slept).unwrap(),
        "1\n".repeat(HOOK_RETRIES as usize),
        "the post was not tried again"
    );
    assert_eq!(lines_in(&refusals), 1);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn the_unchecked_reason_is_true_of_a_seat_and_of_a_director_session() {
    assert!(SEAT_UNCHECKED.contains("refused"), "{SEAT_UNCHECKED}");
    assert!(
        SEAT_UNCHECKED.contains("only inside the folders Foundry gave it"),
        "{SEAT_UNCHECKED}"
    );
    for of_a_seat_alone in ["council", "seat", "message"] {
        assert!(
            !SEAT_UNCHECKED.contains(of_a_seat_alone),
            "{SEAT_UNCHECKED}"
        );
    }
}
