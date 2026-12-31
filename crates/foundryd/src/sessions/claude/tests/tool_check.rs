use std::io::Read as _;

use super::*;

const EVENTS: [Hook; 2] = [Hook::PreToolUse, Hook::PreSkillShellCommand];

#[test]
fn a_factory_session_asks_before_every_tool_and_skill_command_and_a_failed_hook_blocks() {
    let settings = factory_settings_json(Path::new(CURL), None);
    for event in EVENTS {
        let entries = settings["hooks"][event_name(event)].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{settings}");
        assert_eq!(entries[0]["matcher"], "*");
        let hooks = entries[0]["hooks"].as_array().unwrap();
        assert_eq!(hooks.len(), 1, "{settings}");
        assert_eq!(hooks[0]["type"], "command");
        assert_eq!(hooks[0]["onFailure"], "block", "{event:?}");
    }
}

#[test]
fn a_council_seats_check_blocks_when_it_fails_too() {
    let settings = council_settings_json(Path::new(CURL), Path::new("/d/s/refused"));
    for event in EVENTS {
        let hook = &settings["hooks"][event_name(event)][0]["hooks"][0];
        assert_eq!(hook["onFailure"], "block", "{event:?}");
    }
}

#[test]
fn a_plain_session_and_a_relay_session_get_no_tool_check() {
    let relayed = factory_settings_around("relay it", None);
    for settings in [settings_json(Path::new(CURL)), relayed] {
        assert!(settings["hooks"]["PreSkillShellCommand"].is_null());
        assert!(settings["sandbox"].is_null());
        let hook = &settings["hooks"]["PreToolUse"][0]["hooks"][0];
        assert!(hook["onFailure"].is_null(), "{settings}");
        let command = hook["command"].as_str().unwrap();
        assert!(!command.contains("permissionDecision"), "{command}");
    }
}

fn unanswered(event: Hook) -> Value {
    tool_deny(event, UNANSWERED)
}

fn checked(event: Hook, curl: &Path, path: Option<&str>) -> Value {
    let check = command(&factory_settings_json(curl, None), event_name(event));
    let text = printed(&check, path);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
}

fn printed(check: &str, path: Option<&str>) -> String {
    let mut run = std::process::Command::new("sh");
    run.arg("-c")
        .arg(check)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(path) = path {
        run.env("PATH", path);
    }
    let mut child = run.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(br#"{"tool_name":"Read"}"#).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "the check fails");
    assert!(output.stderr.is_empty(), "the check complains");
    String::from_utf8(output.stdout).unwrap()
}

fn answered(event: Hook, status: &str, body: &str) -> Value {
    asked(status, body, |curl| checked(event, curl, None))
}

fn asked<T>(status: &str, body: &str, check: impl FnOnce(&Path) -> T) -> T {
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
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut seen = Vec::new();
        let mut chunk = [0u8; 4096];
        while !String::from_utf8_lossy(&seen).contains(r#""Read"}"#) {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "the request ended early");
            seen.extend_from_slice(&chunk[..n]);
        }
        stream.write_all(answer.as_bytes()).unwrap();
    });
    let printed = check(&curl);
    server.join().unwrap();
    printed
}

#[test]
fn it_prints_the_daemons_allow_and_its_deny() {
    for event in EVENTS {
        let allow = tool_allow(event);
        assert_eq!(answered(event, "200 OK", &allow.to_string()), allow);
        let deny = tool_deny(event, "It's \"outside\" $HOME `x` \\ %s\n200, so no.");
        assert_eq!(answered(event, "200 OK", &deny.to_string()), deny);
    }
}

#[test]
fn anything_but_a_well_formed_allow_or_deny_is_printed_as_unanswered() {
    for event in EVENTS {
        let other = EVENTS.into_iter().find(|other| *other != event).unwrap();
        let allow = tool_allow(event).to_string();
        let deny = tool_deny(event, "no").to_string();
        for (status, body) in [
            ("200 OK", ""),
            ("204 No Content", ""),
            ("200 OK", "{}"),
            ("200 OK", "allow"),
            ("200 OK", &allow[..allow.len() - 1]),
            ("200 OK", &format!("{allow}{allow}")),
            ("200 OK", &format!(" {allow}")),
            ("200 OK", &tool_allow(other).to_string()),
            ("200 OK", &deny[..deny.len() - 1]),
            ("500 Internal Server Error", &allow),
            ("500 Internal Server Error", &deny),
            ("403 Forbidden", ""),
            ("302 Found", &allow),
        ] {
            let printed = answered(event, status, body);
            assert_eq!(printed, unanswered(event), "{status} {body}");
        }
    }
}

fn standing_in(dir: &Path, program: &str, script: &str) -> String {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let stand_in = bin.join(program);
    std::fs::write(&stand_in, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

#[test]
fn nothing_listening_is_tried_again_and_then_printed_as_unanswered() {
    for event in EVENTS {
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let curl = dir.path().join("s.curl");
        write_curl_config(&curl, &format!("http://127.0.0.1:{port}/"), TOKEN).unwrap();
        let slept = dir.path().join("slept");
        let path = standing_in(
            dir.path(),
            "sleep",
            &format!("echo \"$1\" >> '{}'", slept.display()),
        );
        assert_eq!(checked(event, &curl, Some(&path)), unanswered(event));
        let waits = std::fs::read_to_string(&slept).unwrap();
        assert_eq!(waits, "1\n".repeat(HOOK_RETRIES as usize));
    }
}

#[test]
fn a_post_that_times_out_is_printed_as_unanswered_without_another_try() {
    for status in ["000", "200"] {
        let dir = tempfile::tempdir().unwrap();
        let posts = dir.path().join("posts");
        let script = format!(
            "echo \"$*\" >> '{}'; printf '%s{status}' '{}'; exit 28",
            posts.display(),
            tool_allow(Hook::PreToolUse)
        );
        let path = standing_in(dir.path(), "curl", &script);
        let printed = checked(Hook::PreToolUse, Path::new(CURL), Some(&path));
        assert_eq!(printed, unanswered(Hook::PreToolUse), "{status}");
        let posts = std::fs::read_to_string(&posts).unwrap();
        assert_eq!(posts.lines().count(), 1, "{posts}");
        assert!(
            posts.contains(&format!("-m {SEAT_CHECK_SECONDS} ")),
            "{posts}"
        );
    }
}

fn codex_answered(status: &str, body: &str) -> String {
    asked(status, body, |curl| {
        printed(&codex_check_command(curl), None)
    })
}

#[test]
fn a_codex_builds_check_is_silent_on_an_allow_alone_and_prints_the_daemons_deny() {
    let event = Hook::PreToolUse;
    let allow = tool_allow(event).to_string();
    let deny = tool_deny(event, "It's \"outside\" $HOME `x` \\ %s\n200, so no.").to_string();
    assert_eq!(codex_answered("200 OK", &allow), "");
    assert_eq!(codex_answered("200 OK", &deny), deny);
    for (status, body) in [
        ("204 No Content", ""),
        ("200 OK", ""),
        ("200 OK", "allow"),
        ("200 OK", &allow[..allow.len() - 1]),
        ("200 OK", &deny[..deny.len() - 1]),
        ("500 Internal Server Error", &allow),
        ("403 Forbidden", ""),
    ] {
        let said = codex_answered(status, body);
        assert_eq!(said, unanswered(event).to_string(), "{status} {body}");
    }
}

#[test]
fn a_codex_builds_check_refuses_when_its_post_fails() {
    let allow = tool_allow(Hook::PreToolUse);
    for (exit, tries) in [(28, 1), (7, HOOK_RETRIES as usize + 1)] {
        let dir = tempfile::tempdir().unwrap();
        let posts = dir.path().join("posts");
        let script = format!(
            "echo post >> '{}'; printf '%s200' '{allow}'; exit {exit}",
            posts.display()
        );
        standing_in(dir.path(), "sleep", "exit 0");
        let path = standing_in(dir.path(), "curl", &script);
        let said = printed(&codex_check_command(Path::new(CURL)), Some(&path));
        assert_eq!(said, unanswered(Hook::PreToolUse).to_string(), "{exit}");
        let posts = std::fs::read_to_string(&posts).unwrap();
        assert_eq!(posts.lines().count(), tries, "{exit}");
    }
}

#[test]
fn the_unanswered_reason_says_so_and_to_try_again_not_to_stop() {
    for words in [
        "daemon did not answer",
        "not a refusal of the path",
        "make the same call again",
    ] {
        assert!(UNANSWERED.contains(words), "{words}");
    }
    assert!(!UNANSWERED.contains("FACTORY-STOP"), "{UNANSWERED}");
}

#[test]
fn a_reach_is_kept_for_the_next_daemon_in_a_private_file_and_none_is_told_from_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("s");
    assert!(read_reach(&folder).unwrap().is_none());
    let reach = Reach {
        worktree: "/w".into(),
        sandboxed: true,
        write: vec!["/w".into()],
        closed: vec!["/w/.git".into()],
        lessons: Some("/s/skills/lessons".into()),
        read: vec!["/w".into(), "/s".into()],
        denied: vec!["/d".into()],
        hosts: vec!["beta".into()],
        suite_elsewhere: true,
    };
    write_reach(&folder, &reach).unwrap();
    assert_eq!(read_reach(&folder).unwrap(), Some(reach));
    let mode = std::fs::metadata(folder.join(REACH)).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
    std::fs::write(folder.join(REACH), "{\"worktree\":").unwrap();
    assert!(read_reach(&folder).is_err());
}

#[test]
fn a_reach_kept_by_an_older_build_is_read_and_its_suite_runs_in_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let kept = json!({
        "worktree": "/w",
        "sandboxed": true,
        "write": ["/w"],
        "closed": [],
        "lessons": null,
        "read": ["/w"],
        "denied": [],
        "hosts": ["beta"],
    });
    std::fs::write(dir.path().join(REACH), kept.to_string()).unwrap();
    let reach = read_reach(dir.path()).unwrap().unwrap();
    assert_eq!(reach.worktree, Path::new("/w"));
    assert!(!reach.suite_elsewhere);
}

#[test]
fn no_session_writes_a_reach_with_its_file_tools() {
    let mut settings = json!({});
    deny_foundry(&mut settings, Path::new("/d"));
    let denied = settings["permissions"]["deny"].as_array().unwrap();
    let rule = format!("Edit(//d/sessions/*/{REACH})");
    assert!(denied.contains(&json!(rule)), "{denied:?}");
}
