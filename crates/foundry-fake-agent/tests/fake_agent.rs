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
fn a_script_that_names_its_conversation_sends_it_with_every_hook() {
    let dir = Scratch::new("conversation");
    let log = dir.path().join("log");
    let settings = settings(dir.path(), &["SessionStart", "Stop"], &log);
    let script = "conversation: /kept/one.jsonl\nsteps:\n- hook: {event: SessionStart}\n- stop: {last_assistant_message: done}\n";
    let output = run(&dir, script, &settings, &[]);
    assert!(output.status.success(), "{output:?}");
    let sent = payloads(&log);
    assert_eq!(sent.len(), 2);
    for payload in sent {
        assert_eq!(payload["session_id"], "one");
        assert_eq!(payload["transcript_path"], "/kept/one.jsonl");
    }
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

mod auth {
    use super::*;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(20);

    fn agent(args: &[&std::ffi::OsStr], config: Option<&Path>, home: &Path) -> Command {
        let mut command = Command::new(AGENT);
        command
            .args(args)
            .env("HOME", home)
            .env_remove("CLAUDE_CONFIG_DIR");
        if let Some(config) = config {
            command.env("CLAUDE_CONFIG_DIR", config);
        }
        command
    }

    fn output_with_stdin_held_open(mut command: Command) -> Output {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let held = child.stdin.take();
        let deadline = Instant::now() + WAIT;
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the agent is still running with stdin open: it waits for input");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(held);
        child.wait_with_output().unwrap()
    }

    fn status(config: Option<&Path>, home: &Path, json: bool) -> Output {
        let mut args: Vec<&std::ffi::OsStr> = vec!["auth".as_ref(), "status".as_ref()];
        if json {
            args.push("--json".as_ref());
        }
        output_with_stdin_held_open(agent(&args, config, home))
    }

    fn login(dir: &Scratch, script: &str, config: Option<&Path>, home: &Path) -> Output {
        let script_path = dir.path().join("login.yaml");
        std::fs::write(&script_path, script).unwrap();
        let args: Vec<&std::ffi::OsStr> = vec![
            "--script".as_ref(),
            script_path.as_os_str(),
            "auth".as_ref(),
            "login".as_ref(),
        ];
        output_with_stdin_held_open(agent(&args, config, home))
    }

    fn printed_json(output: &Output) -> serde_json::Value {
        let stdout = String::from_utf8_lossy(&output.stdout);
        serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout:?}"))
    }

    const SIGNED_IN: &str = "
login:
  loggedIn: true
  authMethod: claude.ai
  email: person@example.com
  orgId: org-1
  subscriptionType: max
steps:
  - print: the steps are not run by a login
";

    fn signed_in() -> serde_json::Value {
        serde_json::json!({
            "loggedIn": true,
            "authMethod": "claude.ai",
            "email": "person@example.com",
            "orgId": "org-1",
            "subscriptionType": "max",
        })
    }

    #[test]
    fn status_with_an_empty_config_dir_prints_logged_out_and_exits_1() {
        let dir = Scratch::new("auth-empty");
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        for json in [true, false] {
            let output = status(Some(&config), dir.path(), json);

            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "{\"loggedIn\": false}"
            );
        }
    }

    #[test]
    fn login_writes_the_script_login_without_reading_stdin_and_status_then_prints_it() {
        let dir = Scratch::new("auth-login");
        let config = dir.path().join("made").join("config");
        let output = login(&dir, SIGNED_IN, Some(&config), dir.path());

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Paste this code: FAKE-LOGIN-CODE"),
            "{stdout}"
        );
        assert!(!stdout.contains("the steps are not run"), "{stdout}");

        for json in [true, false] {
            let output = status(Some(&config), dir.path(), json);

            assert_eq!(output.status.code(), Some(0), "{output:?}");
            assert_eq!(printed_json(&output), signed_in());
        }
    }

    #[test]
    fn with_claude_config_dir_unset_or_empty_the_status_lands_under_home_dot_claude() {
        let dir = Scratch::new("auth-home");
        let output = login(&dir, SIGNED_IN, None, dir.path());

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let written = dir.path().join(".claude").join("fake-auth-status.json");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&written).unwrap()).unwrap();
        assert_eq!(file, signed_in());

        let output = status(None, dir.path(), true);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(printed_json(&output), signed_in());

        let output = status(Some(Path::new("")), dir.path(), true);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(printed_json(&output), signed_in());
    }

    #[test]
    fn login_with_no_login_key_exits_1_and_status_stays_logged_out() {
        let dir = Scratch::new("auth-none");
        let config = dir.path().join("config");
        for script in [
            "- print: a list has no login\n",
            "steps:\n  - print: no login\n",
        ] {
            let output = login(&dir, script, Some(&config), dir.path());

            assert_eq!(output.status.code(), Some(1), "{script}: {output:?}");
            assert!(!config.join("fake-auth-status.json").exists());

            let output = status(Some(&config), dir.path(), true);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert_eq!(
                printed_json(&output),
                serde_json::json!({"loggedIn": false})
            );
        }
    }

    #[test]
    fn a_status_file_whose_logged_in_is_not_true_reads_as_logged_out() {
        let dir = Scratch::new("auth-false");
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        for written in [
            "{\"loggedIn\": false, \"email\": \"a@b\"}",
            "{}",
            "not json",
        ] {
            std::fs::write(config.join("fake-auth-status.json"), written).unwrap();
            let output = status(Some(&config), dir.path(), true);

            assert_eq!(output.status.code(), Some(1), "{written}: {output:?}");
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "{\"loggedIn\": false}"
            );
        }
    }

    #[test]
    fn status_given_a_script_and_settings_runs_none_of_its_steps() {
        let dir = Scratch::new("auth-steps");
        let log = dir.path().join("log");
        let settings = settings(dir.path(), &["Stop"], &log);
        let script_path = dir.path().join("script.yaml");
        std::fs::write(
            &script_path,
            "- print: a step ran\n- hook: {event: Stop}\n- exit: 7\n",
        )
        .unwrap();
        let config = dir.path().join("config");
        let args: Vec<&std::ffi::OsStr> = vec![
            "--script".as_ref(),
            script_path.as_os_str(),
            "--settings".as_ref(),
            settings.as_os_str(),
            "auth".as_ref(),
            "status".as_ref(),
            "--json".as_ref(),
        ];
        let output = output_with_stdin_held_open(agent(&args, Some(&config), dir.path()));

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("a step ran"));
        assert!(!log.exists());
    }

    #[test]
    fn a_list_form_session_script_still_fires_its_hooks() {
        let dir = Scratch::new("auth-list");
        let log = dir.path().join("log");
        let settings = settings(dir.path(), &["Stop"], &log);
        let output = run(
            &dir,
            "- stop: {last_assistant_message: done}\n",
            &settings,
            &[],
        );

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = payloads(&log);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "Stop");
        assert_eq!(got[0]["last_assistant_message"], "done");
    }

    #[test]
    fn a_mapping_form_session_script_runs_its_steps_and_ignores_its_login() {
        let dir = Scratch::new("auth-mapping");
        let log = dir.path().join("log");
        let settings = settings(dir.path(), &["Stop"], &log);
        let script = "
login: {loggedIn: true}
steps:
  - print: from the steps
  - stop: {last_assistant_message: done}
  - exit: 5
";
        let config = dir.path().join("config");
        let config = config.to_str().unwrap();
        let output = run(&dir, script, &settings, &[("CLAUDE_CONFIG_DIR", config)]);

        assert_eq!(output.status.code(), Some(5), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("from the steps"));
        assert_eq!(payloads(&log).len(), 1);
        assert!(!Path::new(config).join("fake-auth-status.json").exists());
    }
}

mod codex {
    use super::*;
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(20);

    const EVENTS: [&str; 10] = [
        "SessionStart",
        "UserPromptSubmit",
        "PreModelRequest",
        "PreToolUse",
        "PostToolUse",
        "PermissionRequest",
        "Stop",
        "PostModelRequest",
        "Interrupt",
        "SessionEnd",
    ];

    const PROFILE_HEAD: &str = "model_reasoning_effort = \"high\"
check_for_update_on_startup = false
approval_policy = \"on-request\"
sandbox_mode = \"workspace-write\"
developer_instructions = \"If this folder has an AGENTS.md, read it first and follow it.\"

[projects.\"/some/worktree\"]
trust_level = \"untrusted\"
";

    const SIGNED_IN: &str = "
login:
  loggedIn: true
  email: person@example.com
  orgId: org-1
steps:
  - print: the steps are not run by a login
";

    struct Codex {
        dir: Scratch,
        home: PathBuf,
        log: PathBuf,
    }

    impl Codex {
        fn new(name: &str) -> Self {
            let dir = Scratch::new(&format!("codex-{name}"));
            let home = dir.path().join("codex-home");
            let log = dir.path().join("log");
            Codex { dir, home, log }
        }

        fn profile(&self, name: &str, events: &[&str]) {
            let command = serde_json::Value::from(format!(
                "cat >> '{0}'; printf '\\n' >> '{0}'",
                self.log.display()
            ));
            let mut text = PROFILE_HEAD.to_string();
            for event in events {
                text.push_str(&format!(
                    "\n[[hooks.{event}]]\n[[hooks.{event}.hooks]]\ntype = \"command\"\ncommand = {command}\n"
                ));
            }
            std::fs::create_dir_all(&self.home).unwrap();
            std::fs::write(self.home.join(format!("{name}.config.toml")), text).unwrap();
        }

        fn run(&self, script: Option<&str>, args: &[&str], stdin: &str) -> Output {
            self.run_with(script, args, stdin, &[])
        }

        fn run_with(
            &self,
            script: Option<&str>,
            args: &[&str],
            stdin: &str,
            env: &[(&str, &str)],
        ) -> Output {
            let mut command = Command::new(AGENT);
            command.arg("codex");
            if let Some(script) = script {
                let script_path = self.dir.path().join("script.yaml");
                std::fs::write(&script_path, script).unwrap();
                command.args(["--script".as_ref(), script_path.as_os_str()]);
            }
            let mut child = command
                .args(args)
                .env("CODEX_HOME", &self.home)
                .envs(env.iter().copied())
                .current_dir(self.dir.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut held = child.stdin.take().unwrap();
            held.write_all(stdin.as_bytes()).unwrap();
            let deadline = Instant::now() + WAIT;
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the agent is still running with stdin open: it waits for input");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(held);
            child.wait_with_output().unwrap()
        }

        fn payloads(&self) -> Vec<serde_json::Value> {
            payloads(&self.log)
        }
    }

    fn start(prompt: Option<&str>) -> Vec<&str> {
        let mut args = vec![
            "-p",
            "foundry-s1",
            "-m",
            "gpt-5.5",
            "--no-daemon",
            "--dangerously-bypass-hook-trust",
        ];
        if let Some(prompt) = prompt {
            args.extend(["--", prompt]);
        }
        args
    }

    fn resume_flags() -> Vec<&'static str> {
        vec![
            "resume",
            "-p",
            "foundry-s1",
            "-m",
            "gpt-5.5",
            "--no-daemon",
            "--dangerously-bypass-hook-trust",
        ]
    }

    fn resume<'a>(id: &'a str, prompt: Option<&'a str>) -> Vec<&'a str> {
        let mut args = resume_flags();
        args.push(id);
        if let Some(prompt) = prompt {
            args.extend(["--", prompt]);
        }
        args
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn a_start_posts_every_codex_event_to_the_profile_hooks_with_one_session_id() {
        let codex = Codex::new("events");
        codex.profile("foundry-s1", &EVENTS);
        let script: String = EVENTS
            .iter()
            .enumerate()
            .map(|(n, event)| format!("- hook: {{event: {event}, step: {n}}}\n"))
            .collect();
        let output = codex.run(Some(&script), &start(Some("first words")), "");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = codex.payloads();
        assert_eq!(got.len(), EVENTS.len(), "{got:?}");
        let id = got[0]["session_id"].as_str().unwrap().to_string();
        assert!(!id.is_empty());
        let cwd = codex.dir.path().canonicalize().unwrap();
        for (n, (payload, event)) in got.iter().zip(EVENTS).enumerate() {
            assert_eq!(payload["hook_event_name"], event, "{payload}");
            assert_eq!(payload["session_id"], id.as_str(), "{payload}");
            let at = Path::new(payload["cwd"].as_str().unwrap());
            assert_eq!(at.canonicalize().unwrap(), cwd, "{payload}");
            assert!(payload["transcript_path"].is_string(), "{payload}");
            assert_eq!(payload["step"], n, "{payload}");
        }
    }

    #[test]
    fn two_starts_get_two_session_ids_and_a_script_key_can_replace_a_payload_key() {
        let codex = Codex::new("ids");
        codex.profile("foundry-s1", &["Stop"]);
        let script = "- hook: {event: Stop, transcript_path: null}\n";
        for _ in 0..2 {
            let output = codex.run(Some(script), &start(None), "");
            assert_eq!(output.status.code(), Some(0), "{output:?}");
        }

        let got = codex.payloads();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_ne!(got[0]["session_id"], got[1]["session_id"]);
        assert!(got[0]["transcript_path"].is_null(), "{}", got[0]);
    }

    #[test]
    fn resume_takes_the_same_flags_and_posts_the_conversation_id_it_was_given() {
        let codex = Codex::new("resume");
        codex.profile("foundry-s1", &["UserPromptSubmit", "Stop"]);
        let script = "- first_prompt\n- stop: {last_assistant_message: resumed}\n";

        let output = codex.run(Some(script), &resume("conv-123", Some("go on")), "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = codex.payloads();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "UserPromptSubmit");
        assert_eq!(got[0]["prompt"], "go on");
        assert_eq!(got[1]["hook_event_name"], "Stop");
        assert_eq!(got[1]["last_assistant_message"], "resumed");
        for payload in &got {
            assert_eq!(payload["session_id"], "conv-123", "{payload}");
        }

        std::fs::remove_file(&codex.log).unwrap();
        let output = codex.run(Some(script), &resume("conv-456", None), "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!stdout(&output).contains("PROMPT="), "{output:?}");
        let got = codex.payloads();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "Stop");
        assert_eq!(got[0]["session_id"], "conv-456");
    }

    #[test]
    fn first_prompt_prints_and_posts_the_prompt_argument_and_without_one_does_nothing() {
        let codex = Codex::new("first");
        codex.profile("foundry-s1", &["UserPromptSubmit"]);
        let prompt = "-x review \"quoted\"\nsecond line";

        let output = codex.run(Some("- first_prompt\n"), &start(Some(prompt)), "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let printed = stdout(&output);
        let line = printed
            .lines()
            .find_map(|line| line.strip_prefix("PROMPT="))
            .unwrap_or_else(|| panic!("no PROMPT= line: {printed:?}"));
        assert_eq!(serde_json::from_str::<String>(line).unwrap(), prompt);
        let got = codex.payloads();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "UserPromptSubmit");
        assert_eq!(got[0]["prompt"], prompt);

        std::fs::remove_file(&codex.log).unwrap();
        let output = codex.run(Some("- first_prompt\n"), &start(None), "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!stdout(&output).contains("PROMPT="), "{output:?}");
        assert!(!codex.log.exists(), "{:?}", codex.payloads());
    }

    #[test]
    fn a_failed_request_then_stop_is_posted_with_its_status_and_error() {
        let codex = Codex::new("failed");
        codex.profile("foundry-s1", &["PostModelRequest", "Stop"]);
        let script = "
- hook: {event: PostModelRequest, status: 429, error: \"You exceeded your current quota\"}
- stop: {last_assistant_message: \"\"}
";
        let output = codex.run(Some(script), &start(Some("work")), "");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = codex.payloads();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "PostModelRequest");
        assert_eq!(got[0]["status"], 429);
        assert_eq!(got[0]["error"], "You exceeded your current quota");
        assert_eq!(got[1]["hook_event_name"], "Stop");
        assert_eq!(got[1]["session_id"], got[0]["session_id"]);
    }

    #[test]
    fn an_ended_model_request_names_its_own_thread_and_a_script_can_name_another() {
        let codex = Codex::new("thread");
        codex.profile("foundry-s1", &["PostModelRequest", "Stop"]);
        let script = "
- hook: {event: PostModelRequest, status: failed}
- hook: {event: PostModelRequest, status: failed, thread_id: elsewhere}
- stop: {last_assistant_message: \"\"}
";
        let output = codex.run(Some(script), &start(Some("work")), "");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = codex.payloads();
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0]["session_id"].is_string(), "{}", got[0]);
        assert_eq!(got[0]["thread_id"], got[0]["session_id"]);
        assert_eq!(got[1]["thread_id"], "elsewhere");
        assert_eq!(got[2].get("thread_id"), None, "{}", got[2]);
    }

    #[test]
    fn any_other_flag_or_word_is_refused_with_a_non_zero_exit_and_runs_no_step() {
        let codex = Codex::new("refused");
        codex.profile("foundry-s1", &["SessionStart"]);
        let script = "- print: a step ran\n- hook: {event: SessionStart}\n";
        let wrong: Vec<Vec<&str>> = vec![
            [start(Some("hi")), vec!["-c"]].concat(),
            [vec!["-c", "model=\"x\""], start(Some("hi"))].concat(),
            [vec!["--json"], start(Some("hi"))].concat(),
            [vec!["--model", "gpt-5.5"], start(Some("hi"))].concat(),
            [vec!["--settings", "settings.json"], start(Some("hi"))].concat(),
            [vec!["--device-auth"], start(Some("hi"))].concat(),
            [vec!["--yolo"], start(None)].concat(),
            [vec!["review"], start(None)].concat(),
            [start(None), vec!["review"]].concat(),
            [start(None), vec!["--", "one", "two"]].concat(),
            [start(None), vec!["-p"]].concat(),
            vec!["resume", "-p", "foundry-s1"],
            vec!["resume", "-p", "foundry-s1", "conv-1", "conv-2"],
            [resume("conv-1", Some("hi")), vec!["--last"]].concat(),
            [resume_flags(), vec!["--last"]].concat(),
            vec!["--version", "resume", "conv-1"],
            vec!["--version", "-p", "foundry-s1"],
            vec!["login", "-m", "gpt-5.5"],
            vec!["login", "--", "hi"],
            vec!["login", "status", "--device-auth"],
            vec!["login", "status", "--no-daemon"],
            vec!["debug", "models", "--no-daemon"],
            vec!["debug", "models", "--dangerously-bypass-hook-trust"],
            vec!["exec", "hi"],
            vec!["-m", "gpt-5.5", "--", "no profile named"],
        ];
        for args in wrong {
            let output = codex.run(Some(script), &args, "");

            assert!(
                output.status.code().is_some_and(|code| code != 0),
                "{args:?}: {output:?}"
            );
            assert!(
                !stdout(&output).contains("a step ran"),
                "{args:?}: {output:?}"
            );
            assert!(!codex.log.exists(), "{args:?}: {:?}", codex.payloads());
        }
    }

    #[test]
    fn a_flag_where_a_word_goes_is_refused_as_an_unknown_flag() {
        let codex = Codex::new("unknown-flag");
        codex.profile("foundry-s1", &["SessionStart"]);
        let script = "- print: a step ran\n- hook: {event: SessionStart}\n";
        for args in [
            [resume_flags(), vec!["--last"]].concat(),
            [vec!["--yolo"], start(None)].concat(),
            [vec!["login"], vec!["--with-api-key"]].concat(),
        ] {
            let output = codex.run(Some(script), &args, "");

            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("unknown flag: --"), "{args:?}: {stderr}");
            assert!(!codex.log.exists(), "{args:?}: {:?}", codex.payloads());
        }
    }

    #[test]
    fn a_flag_with_no_value_is_refused_and_never_takes_the_next_flag_as_its_value() {
        let codex = Codex::new("no-value");
        codex.profile("foundry-s1", &["SessionStart"]);
        let script = "- print: a step ran\n- hook: {event: SessionStart}\n";
        for (script, args, flag) in [
            (
                Some(script),
                vec![
                    "-p",
                    "foundry-s1",
                    "-m",
                    "--no-daemon",
                    "--dangerously-bypass-hook-trust",
                    "--",
                    "hi",
                ],
                "-m",
            ),
            (
                Some(script),
                vec!["-p", "--no-daemon", "--dangerously-bypass-hook-trust"],
                "-p",
            ),
            (Some(script), vec!["-p", "foundry-s1", "-m"], "-m"),
            (None, vec!["--script", "-p", "foundry-s1"], "--script"),
        ] {
            let output = codex.run(script, &args, "");

            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains(&format!("{flag} needs a value")),
                "{args:?}: {stderr}"
            );
            assert!(
                !stdout(&output).contains("a step ran"),
                "{args:?}: {output:?}"
            );
            assert!(!codex.log.exists(), "{args:?}: {:?}", codex.payloads());
        }
    }

    #[test]
    fn a_flag_given_twice_is_refused_and_runs_no_step() {
        let codex = Codex::new("twice");
        codex.profile("foundry-s1", &["SessionStart"]);
        codex.profile("foundry-s2", &["SessionStart"]);
        let script = "- print: a step ran\n- hook: {event: SessionStart}\n";
        for (args, flag) in [
            ([vec!["-p", "foundry-s2"], start(Some("hi"))].concat(), "-p"),
            ([vec!["-m", "gpt-5.4"], start(Some("hi"))].concat(), "-m"),
            (
                [vec!["--script", "other.yaml"], start(Some("hi"))].concat(),
                "--script",
            ),
            (
                [vec!["--no-daemon"], start(Some("hi"))].concat(),
                "--no-daemon",
            ),
            (
                [vec!["--dangerously-bypass-hook-trust"], start(Some("hi"))].concat(),
                "--dangerously-bypass-hook-trust",
            ),
            (
                [resume_flags(), vec!["--no-daemon", "conv-1"]].concat(),
                "--no-daemon",
            ),
            (
                vec!["login", "--device-auth", "--device-auth"],
                "--device-auth",
            ),
            (vec!["--version", "--version"], "--version"),
        ] {
            let output = codex.run(Some(script), &args, "");

            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains(&format!("{flag} is given twice")),
                "{args:?}: {stderr}"
            );
            assert!(
                !stdout(&output).contains("a step ran"),
                "{args:?}: {output:?}"
            );
            assert!(!codex.log.exists(), "{args:?}: {:?}", codex.payloads());
        }
    }

    #[test]
    fn login_status_and_debug_models_with_a_flag_they_do_not_take_are_unknown_commands() {
        let codex = Codex::new("sign-in-flags");
        let refused = |args: &[&str]| {
            let output = codex.run(Some(SIGNED_IN), args, "");
            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("unknown command"), "{args:?}: {stderr}");
        };

        refused(&["login", "-m", "gpt-5.5"]);
        refused(&["login", "--", "hi"]);
        let output = codex.run(Some(SIGNED_IN), &["login", "status"], "");
        assert_eq!(output.status.code(), Some(1), "{output:?}");

        let output = codex.run(Some(SIGNED_IN), &["login"], "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        refused(&["login", "status", "--device-auth"]);
        refused(&["login", "status", "--no-daemon"]);
        refused(&["debug", "models", "--device-auth"]);
    }

    #[test]
    fn every_hook_registered_for_an_event_gets_the_payload() {
        let codex = Codex::new("two-hooks");
        let second = codex.dir.path().join("second-log");
        let third = codex.dir.path().join("third-log");
        let command = |log: &Path| {
            serde_json::Value::from(format!(
                "cat >> '{0}'; printf '\\n' >> '{0}'",
                log.display()
            ))
        };
        let text = format!(
            "{PROFILE_HEAD}\n[[hooks.SessionStart]]\n[[hooks.SessionStart.hooks]]\ntype = \"command\"\ncommand = {}\n[[hooks.SessionStart.hooks]]\ntype = \"command\"\ncommand = {}\n[[hooks.SessionStart]]\n[[hooks.SessionStart.hooks]]\ntype = \"command\"\ncommand = {}\n",
            command(&codex.log),
            command(&second),
            command(&third)
        );
        std::fs::create_dir_all(&codex.home).unwrap();
        std::fs::write(codex.home.join("foundry-s1.config.toml"), text).unwrap();

        let output = codex.run(Some("- hook: {event: SessionStart}\n"), &start(None), "");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        for log in [&codex.log, &second, &third] {
            let payloads = payloads(log);
            assert_eq!(payloads.len(), 1, "{}: {payloads:?}", log.display());
            assert_eq!(payloads[0]["hook_event_name"], "SessionStart");
        }
    }

    #[test]
    fn a_profile_that_is_not_toml_is_an_error_on_stderr_and_runs_no_step() {
        let codex = Codex::new("broken-profile");
        std::fs::create_dir_all(&codex.home).unwrap();
        std::fs::write(
            codex.home.join("foundry-s1.config.toml"),
            "[[hooks.Stop\ncommand = \"true\"\n",
        )
        .unwrap();
        let script = "- print: a step ran\n- stop: {last_assistant_message: done}\n";
        for args in [start(Some("hi")), resume("conv-1", None)] {
            let output = codex.run(Some(script), &args, "");

            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("foundry-s1.config.toml"), "{stderr}");
            assert!(!stdout(&output).contains("a step ran"), "{output:?}");
        }
    }

    #[test]
    fn a_missing_profile_file_is_an_error_on_stderr_and_a_non_zero_exit() {
        let codex = Codex::new("no-profile");
        codex.profile("foundry-other", &["SessionStart"]);
        let script = "- print: a step ran\n- hook: {event: SessionStart}\n";
        for args in [start(Some("hi")), resume("conv-1", None)] {
            let output = codex.run(Some(script), &args, "");

            assert!(
                output.status.code().is_some_and(|code| code != 0),
                "{args:?}: {output:?}"
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("foundry-s1.config.toml"), "{stderr}");
            assert!(!stdout(&output).contains("a step ran"), "{output:?}");
            assert!(!codex.log.exists());
        }
    }

    #[test]
    fn print_env_print_args_sleep_ms_wait_prompt_and_exit_work_in_codex_mode() {
        let codex = Codex::new("steps");
        codex.profile("foundry-s1", &["UserPromptSubmit"]);
        let script = "
- print_env: FAKE_AGENT_SET
- print_env: FAKE_AGENT_UNSET_VARIABLE
- print_args
- sleep_ms: 300
- wait_prompt
- exit: 3
";
        let started = Instant::now();
        let output = codex.run_with(
            Some(script),
            &start(Some("first words")),
            "a typed prompt\n",
            &[("FAKE_AGENT_SET", "value-1")],
        );

        assert_eq!(output.status.code(), Some(3), "{output:?}");
        assert!(started.elapsed() >= Duration::from_millis(300));
        let printed = stdout(&output);
        for line in [
            "FAKE_AGENT_SET=value-1",
            "FAKE_AGENT_UNSET_VARIABLE unset",
            "ARG=codex",
            "ARG=-m",
            "ARG=gpt-5.5",
            "ARG=--no-daemon",
            "ARG=--dangerously-bypass-hook-trust",
            "ARG=--",
            "ARG=first words",
            "PROMPT=\"a typed prompt\"",
        ] {
            assert!(printed.lines().any(|l| l == line), "{line}: {printed}");
        }
        let got = codex.payloads();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["hook_event_name"], "UserPromptSubmit");
        assert_eq!(got[0]["prompt"], "a typed prompt");
    }

    #[test]
    fn login_and_device_login_mark_codex_home_signed_in_and_status_names_no_account() {
        for (name, args) in [
            ("login", vec!["login"]),
            ("device", vec!["login", "--device-auth"]),
        ] {
            let codex = Codex::new(name);
            let other = Codex::new(&format!("{name}-other"));

            let output = codex.run(Some(SIGNED_IN), &["login", "status"], "");
            assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");

            let output = codex.run(Some(SIGNED_IN), &args, "");
            assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
            assert!(
                !stdout(&output).contains("the steps are not run"),
                "{name}: {output:?}"
            );

            let output = codex.run(Some(SIGNED_IN), &["login", "status"], "");
            assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
            let printed = format!(
                "{}{}",
                stdout(&output),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!printed.contains("person@example.com"), "{printed}");
            assert!(!printed.contains("org-1"), "{printed}");

            let output = other.run(Some(SIGNED_IN), &["login", "status"], "");
            assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        }
    }

    #[test]
    fn with_codex_home_unset_or_empty_login_and_status_use_home_dot_codex() {
        for (name, unset) in [("unset", true), ("empty", false)] {
            let codex = Codex::new(&format!("fallback-{name}"));
            let script = codex.dir.path().join("script.yaml");
            std::fs::write(&script, SIGNED_IN).unwrap();
            let run = |args: &[&str]| {
                let mut command = Command::new(AGENT);
                command
                    .arg("codex")
                    .arg("--script")
                    .arg(&script)
                    .args(args)
                    .env("HOME", codex.dir.path())
                    .current_dir(codex.dir.path())
                    .stdin(Stdio::null());
                if unset {
                    command.env_remove("CODEX_HOME");
                } else {
                    command.env("CODEX_HOME", "");
                }
                command.output().unwrap()
            };

            let output = run(&["login", "status"]);
            assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");

            let output = run(&["login"]);
            assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
            let written = codex
                .dir
                .path()
                .join(".codex")
                .join("fake-auth-status.json");
            assert!(written.exists(), "{name}: {written:?}");
            assert!(!codex.home.exists(), "{name}");

            let output = run(&["login", "status"]);
            assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        }
    }

    #[test]
    fn login_and_device_login_print_different_codes() {
        let codex = Codex::new("codes");
        let browser = codex.run(Some(SIGNED_IN), &["login"], "");
        let device = codex.run(Some(SIGNED_IN), &["login", "--device-auth"], "");

        assert!(stdout(&browser).contains("FAKE-LOGIN-CODE"), "{browser:?}");
        assert!(stdout(&device).contains("FAKE-DEVICE-CODE"), "{device:?}");
        assert!(
            !stdout(&browser).contains("FAKE-DEVICE-CODE"),
            "{browser:?}"
        );
    }

    #[test]
    fn a_login_with_no_login_key_exits_1_and_status_stays_signed_out() {
        let codex = Codex::new("login-none");
        for script in [
            "- print: a list has no login\n",
            "steps:\n  - print: no login\n",
        ] {
            for args in [vec!["login"], vec!["login", "--device-auth"]] {
                let output = codex.run(Some(script), &args, "");
                assert_eq!(output.status.code(), Some(1), "{script}: {output:?}");

                let output = codex.run(Some(script), &["login", "status"], "");
                assert_eq!(output.status.code(), Some(1), "{script}: {output:?}");
            }
        }
    }

    #[test]
    fn version_prints_the_codex_cli_version() {
        let codex = Codex::new("version");
        for script in [Some("- print: a step ran\n"), None] {
            let output = codex.run(script, &["--version"], "");

            assert_eq!(output.status.code(), Some(0), "{output:?}");
            assert_eq!(stdout(&output), "codex-cli 0.179.0\n");
        }
    }

    #[test]
    fn debug_models_prints_the_script_models_or_an_empty_list() {
        let codex = Codex::new("models");
        let script = "
models:
  models:
    - slug: gpt-5.5
      visibility: list
      supported_reasoning_levels:
        - {effort: high, description: Deep}
        - {effort: ultra, description: Deeper}
steps:
  - print: a step ran
";
        let output = codex.run(Some(script), &["debug", "models"], "");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let printed: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(
            printed,
            serde_json::json!({"models": [{
                "slug": "gpt-5.5",
                "visibility": "list",
                "supported_reasoning_levels": [
                    {"effort": "high", "description": "Deep"},
                    {"effort": "ultra", "description": "Deeper"},
                ],
            }]})
        );

        for script in [Some("- print: a step ran\n"), Some("steps: []\n"), None] {
            let output = codex.run(script, &["debug", "models"], "");

            assert_eq!(output.status.code(), Some(0), "{script:?}: {output:?}");
            let printed: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
            assert_eq!(printed, serde_json::json!({"models": []}), "{script:?}");
        }
    }

    #[test]
    fn a_claude_script_with_a_models_key_is_still_refused() {
        let dir = Scratch::new("claude-models");
        let settings = settings(dir.path(), &[], &dir.path().join("log"));
        let output = super::run(
            &dir,
            "models: {models: []}\nsteps:\n  - print: a step ran\n",
            &settings,
            &[],
        );

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(!stdout(&output).contains("a step ran"), "{output:?}");
    }

    #[test]
    fn a_claude_script_with_a_first_prompt_step_is_refused() {
        let dir = Scratch::new("claude-first-prompt");
        let log = dir.path().join("log");
        let settings = settings(dir.path(), &["UserPromptSubmit"], &log);
        let output = super::run(
            &dir,
            "- print: a step ran\n- first_prompt\n",
            &settings,
            &[],
        );

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(!stdout(&output).contains("a step ran"), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("first_prompt"), "{stderr}");
        assert!(!log.exists());
    }

    #[test]
    fn a_claude_payload_still_has_no_transcript_path() {
        let dir = Scratch::new("claude-no-transcript");
        let log = dir.path().join("log");
        let settings = settings(dir.path(), &["Stop"], &log);
        let output = super::run(
            &dir,
            "- stop: {last_assistant_message: done}\n",
            &settings,
            &[],
        );

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let got = payloads(&log);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["session_id"], "fake-session");
        assert!(got[0].get("transcript_path").is_none(), "{got:?}");
    }
}

mod key_helper {
    use super::*;

    fn helper_settings(dir: &Path, helper: &str) -> PathBuf {
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            serde_json::json!({ "hooks": {}, "apiKeyHelper": helper }).to_string(),
        )
        .unwrap();
        path
    }

    #[test]
    fn key_helper_runs_the_settings_helper_and_prints_its_output_length_never_the_output() {
        let dir = Scratch::new("helper");
        let settings = helper_settings(dir.path(), "printf 'fsk_secret-key-text-9921'");

        let output = run(&dir, "- key_helper\n", &settings, &[]);

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{stdout}");
        assert!(stdout.contains("KEY_LENGTH=24"), "{stdout}");
        assert!(!stdout.contains("fsk_secret-key-text-9921"), "{stdout}");
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("fsk_secret-key-text-9921"),
            "the key reached stderr"
        );
    }

    #[test]
    fn key_helper_with_a_helper_that_prints_nothing_prints_a_zero_length() {
        let dir = Scratch::new("helper-empty");
        let settings = helper_settings(dir.path(), "exit 22");

        let output = run(&dir, "- key_helper\n", &settings, &[]);

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("KEY_LENGTH=0"), "{stdout}");
    }
}
