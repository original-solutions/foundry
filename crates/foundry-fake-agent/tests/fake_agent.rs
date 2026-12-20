//! The `foundry-fake-agent` binary, run the way the sessions tests run it: a script of steps,
//! and a settings file whose command hooks receive each payload on stdin.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const AGENT: &str = env!("CARGO_BIN_EXE_foundry-fake-agent");

/// A scratch directory, removed on drop. This crate declares no temp-dir dependency.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("fake-agent-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Settings with one command hook for each of `events`, each appending its stdin to `log`
/// followed by a newline, as Claude Code would hand it the payload.
fn settings(dir: &Path, events: &[&str], log: &Path) -> PathBuf {
    let command = format!("cat >> '{0}'; printf '\\n' >> '{0}'", log.display());
    let hooks: serde_json::Map<String, serde_json::Value> = events
        .iter()
        .map(|event| {
            (
                (*event).to_string(),
                serde_json::json!([{"hooks": [{"type": "command", "command": command}]}]),
            )
        })
        .collect();
    let path = dir.join("settings.json");
    std::fs::write(&path, serde_json::json!({ "hooks": hooks }).to_string()).unwrap();
    path
}

fn run(dir: &Scratch, script: &str, settings: &Path, env: &[(&str, &str)]) -> Output {
    let script_path = dir.path().join("script.yaml");
    std::fs::write(&script_path, script).unwrap();
    Command::new(AGENT)
        .args(["--script".as_ref(), script_path.as_os_str()])
        .args(["--settings".as_ref(), settings.as_os_str()])
        .args(["--model", "fake-model"])
        .envs(env.iter().copied())
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn payloads(log: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn hooks_are_posted_in_order_with_their_extra_fields_then_the_script_exit_code_is_the_exit() {
    let dir = Scratch::new("order");
    let log = dir.path().join("log");
    let settings = settings(dir.path(), &["PreToolUse", "Stop"], &log);
    let script = "
- hook: {event: PreToolUse, tool_name: Bash}
- print: hello from the agent
- hook: {event: Stop}
- exit: 4
";
    let output = run(&dir, script, &settings, &[]);

    assert_eq!(output.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&output.stdout).contains("hello from the agent"));
    let got = payloads(&log);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0]["hook_event_name"], "PreToolUse");
    assert_eq!(got[0]["tool_name"], "Bash");
    assert!(got[0]["session_id"].is_string());
    assert!(got[0]["cwd"].is_string());
    assert_eq!(got[1]["hook_event_name"], "Stop");
    assert!(got[1].get("tool_name").is_none());
}

#[test]
fn an_event_with_no_registered_hook_posts_nothing_and_the_end_of_the_script_exits_zero() {
    let dir = Scratch::new("none");
    let log = dir.path().join("log");
    let settings = settings(dir.path(), &["Stop"], &log);
    let script = "
- hook: {event: SessionEnd}
- wait_input
";
    let output = run(&dir, script, &settings, &[]);

    assert_eq!(output.status.code(), Some(0));
    assert!(!log.exists(), "something was posted: {:?}", payloads(&log));
}

#[test]
fn a_failing_hook_command_is_reported_on_stderr_and_the_script_carries_on() {
    let dir = Scratch::new("fails");
    let log = dir.path().join("log");
    let path = dir.path().join("settings.json");
    let good = format!("cat >> '{0}'; printf '\\n' >> '{0}'", log.display());
    std::fs::write(
        &path,
        serde_json::json!({"hooks": {
            "PreToolUse": [{"hooks": [{"type": "command", "command": "exit 1"}]}],
            "Stop": [{"hooks": [{"type": "command", "command": good}]}],
        }})
        .to_string(),
    )
    .unwrap();
    let script = "
- hook: {event: PreToolUse}
- hook: {event: Stop}
";
    let output = run(&dir, script, &path, &[]);

    assert_eq!(output.status.code(), Some(0));
    assert!(!output.stderr.is_empty());
    assert_eq!(payloads(&log).len(), 1);
}

#[test]
fn print_env_prints_a_set_variable_and_says_an_unset_one_is_unset() {
    let dir = Scratch::new("env");
    let settings = settings(dir.path(), &[], &dir.path().join("log"));
    let script = "
- print_env: FAKE_AGENT_SET
- print_env: FAKE_AGENT_UNSET_VARIABLE
- print_args
";
    let output = run(&dir, script, &settings, &[("FAKE_AGENT_SET", "value-1")]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAKE_AGENT_SET=value-1"), "{stdout}");
    assert!(
        stdout.contains("FAKE_AGENT_UNSET_VARIABLE unset"),
        "{stdout}"
    );
    assert!(stdout.contains("ARG=--model"), "{stdout}");
    assert!(stdout.contains("ARG=fake-model"), "{stdout}");
}

#[test]
fn sleep_ms_waits_at_least_that_long() {
    let dir = Scratch::new("sleep");
    let settings = settings(dir.path(), &[], &dir.path().join("log"));
    let started = std::time::Instant::now();
    let output = run(&dir, "- sleep_ms: 300\n", &settings, &[]);

    assert_eq!(output.status.code(), Some(0));
    assert!(started.elapsed() >= std::time::Duration::from_millis(300));
}

mod pasted_prompt {
    use super::*;
    use nix::sys::termios::{self, LocalFlags};
    use std::io::{Read as _, Write as _};
    use std::sync::mpsc;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(20);

    fn screen_until(
        chunks: &mpsc::Receiver<Vec<u8>>,
        seen: &mut Vec<u8>,
        done: impl Fn(&str) -> bool,
    ) -> String {
        let deadline = std::time::Instant::now() + WAIT;
        while !done(&String::from_utf8_lossy(seen)) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match chunks.recv_timeout(left) {
                Ok(bytes) => seen.extend_from_slice(&bytes),
                Err(e) => panic!(
                    "no more output ({e}); seen: {:?}",
                    String::from_utf8_lossy(seen)
                ),
            }
        }
        String::from_utf8_lossy(seen).into_owned()
    }

    fn typed_into(name: &str, script: &str, keys: Vec<u8>, key: &str) -> String {
        let dir = Scratch::new(name);
        let settings = settings(dir.path(), &[], &dir.path().join("log"));
        let script_path = dir.path().join("script.yaml");
        std::fs::write(&script_path, script).unwrap();
        let pty = nix::pty::openpty(None, None).unwrap();
        let terminal = pty.slave.try_clone().unwrap();
        let mut child = Command::new(AGENT)
            .args(["--script".as_ref(), script_path.as_os_str()])
            .args(["--settings".as_ref(), settings.as_os_str()])
            .current_dir(dir.path())
            .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
            .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
            .stderr(Stdio::from(pty.slave))
            .spawn()
            .unwrap();
        let mut master = std::fs::File::from(pty.master);
        let mut reader = master.try_clone().unwrap();
        let (tx, chunks) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut seen = Vec::new();
        screen_until(&chunks, &mut seen, |t| t.contains("\x1b[?2004h"));
        let deadline = std::time::Instant::now() + WAIT;
        while std::time::Instant::now() < deadline
            && termios::tcgetattr(&terminal).is_ok_and(|t| {
                t.local_flags
                    .contains(LocalFlags::ECHO | LocalFlags::ICANON)
            })
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::spawn(move || {
            let _ = master.write_all(&keys);
        });
        let screen = screen_until(&chunks, &mut seen, |t| {
            t.find(key).is_some_and(|at| t[at..].contains('\n'))
        });
        let _ = child.kill();
        let _ = child.wait();
        screen
    }

    #[test]
    fn a_pasted_prompt_with_a_line_over_4096_bytes_is_not_echoed_and_its_prompt_starts_a_line() {
        let long = "pasted words ".repeat(400);
        let pasted = format!("{long}\n\nsecond paragraph of the paste");
        let mut keys = b"\x1b[200~".to_vec();
        keys.extend_from_slice(pasted.as_bytes());
        keys.extend_from_slice(b"\x1b[201~\r");
        let screen = typed_into(
            "paste",
            "- print: READY\n- wait_prompt\n- wait_input\n",
            keys,
            "PROMPT=",
        );

        let at = screen.find("PROMPT=").unwrap();
        let before = &screen[..at];
        assert!(
            !before.contains("[200~") && !before.contains("pasted words"),
            "the paste is echoed ahead of PROMPT=: {screen:?}"
        );
        assert!(
            before.ends_with('\n'),
            "PROMPT= does not start a line: {screen:?}"
        );
        let json = screen[at + "PROMPT=".len()..].lines().next().unwrap();
        let typed: String = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(typed, pasted);
    }

    #[test]
    fn a_line_typed_to_wait_line_is_not_echoed_as_a_prompt_is_not() {
        let screen = typed_into(
            "line",
            "- print: \"\\x1b[?2004h\"\n- wait_line: \"\"\n- wait_input\n",
            b"a typed line\r".to_vec(),
            "LINE=",
        );

        let at = screen.find("LINE=").unwrap();
        assert!(
            !screen[..at].contains("a typed line"),
            "the line is echoed ahead of LINE=: {screen:?}"
        );
        assert!(
            screen[at..].starts_with("LINE=\"a typed line\""),
            "{screen:?}"
        );
    }
}
