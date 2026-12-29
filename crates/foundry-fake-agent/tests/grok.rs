use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

const AGENT: &str = env!("CARGO_BIN_EXE_foundry-fake-agent");
const PAGE: &str = include_str!("../../../docs/grok-contract.md");
const FOUNDRY_HOOKS: &str = include_str!("../../foundryd/tests/fixtures/grok/hooks/foundry.json");
const WAIT: Duration = Duration::from_secs(20);
const HELD: &str = "a process that grok left still holds its output";
const ID: &str = "11111111-2222-3333-4444-555555555555";
const BYPASS: [&str; 3] = ["--trust", "--permission-mode", "bypassPermissions"];
const ASKS: [&str; 3] = ["--trust", "--permission-mode", "default"];

struct Grok {
    root: PathBuf,
}

impl Drop for Grok {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Grok {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("fake-grok-{name}-{}-{nanos}", std::process::id()));
        for dir in ["home/hooks", "ws", "seen"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let grok = Grok {
            root: root.canonicalize().unwrap(),
        };
        std::fs::write(grok.path("home/hooks/foundry.json"), FOUNDRY_HOOKS).unwrap();
        grok.write_hook_script(&grok.record());
        grok
    }

    fn sign_in(self) -> Self {
        std::fs::write(self.sign_in_file(), "{\"a\": \"sign-in\"}").unwrap();
        self
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_string_lossy().into_owned()
    }

    fn sign_in_file(&self) -> PathBuf {
        self.path("home/auth.json")
    }

    fn record(&self) -> String {
        let seen = self.text("seen");
        format!("n=$(ls '{seen}' | wc -l); cat > '{seen}/'$((n))")
    }

    fn write_hook_script(&self, body: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = self.path("home/hooks/foundry.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn write_hooks(&self, hooks: &Value) {
        let text = json!({ "hooks": hooks }).to_string();
        std::fs::write(self.path("home/hooks/foundry.json"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(AGENT);
        command
            .arg("grok")
            .args(args)
            .env("GROK_HOME", self.path("home"))
            .env("HOME", self.path("person"))
            .current_dir(self.path("ws"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn output(&self, args: &[&str], input: &str) -> Output {
        run(&mut self.command(args), input)
    }

    fn script(&self, script: &str) -> String {
        std::fs::write(self.path("script.yaml"), script).unwrap();
        self.text("script.yaml")
    }

    fn session(&self, script: &str, flags: &[&str], input: &str) -> Output {
        let script = self.script(script);
        self.output(&[&["--script", &script], flags].concat(), input)
    }

    fn payloads(&self) -> Vec<Value> {
        let count = std::fs::read_dir(self.path("seen")).unwrap().count();
        (0..count)
            .map(|n| std::fs::read(self.path(&format!("seen/{n}"))).unwrap())
            .map(|payload| serde_json::from_slice(&payload).unwrap())
            .collect()
    }

    fn names(&self) -> Vec<String> {
        self.payloads().iter().map(name).collect()
    }

    fn all(&self, wanted: &str) -> Vec<Value> {
        self.payloads()
            .into_iter()
            .filter(|payload| name(payload) == wanted)
            .collect()
    }

    #[track_caller]
    fn only(&self, wanted: &str) -> Value {
        let mut found = self.all(wanted);
        assert_eq!(found.len(), 1, "{wanted}: {:?}", self.names());
        found.remove(0)
    }
}

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = read_all(child.stdout.take().unwrap());
    let stderr = read_all(child.stderr.take().unwrap());
    let _ = stdin.write_all(input.as_bytes());
    wait(&mut child);
    drop(stdin);
    Output {
        status: child.wait().unwrap(),
        stdout: stdout.recv_timeout(WAIT).expect(HELD),
        stderr: stderr.recv_timeout(WAIT).expect(HELD),
    }
}

fn read_all(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let mut read = Vec::new();
        pipe.read_to_end(&mut read).unwrap();
        let _ = send.send(read);
    });
    receive
}

fn wait(child: &mut Child) {
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("grok still runs after {WAIT:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn name(payload: &Value) -> String {
    let event = payload["hook_event_name"].as_str().unwrap();
    let of = if event == "Notification" {
        &payload["notification_type"]
    } else {
        &payload["tool_name"]
    };
    match of.as_str() {
        Some(of) => format!("{event} {of}"),
        None => event.to_string(),
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[track_caller]
fn assert_ok(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    assert_eq!(stderr(output), "");
}

#[track_caller]
fn assert_refused(output: &Output, why: &str) {
    assert_eq!(output.status.code(), Some(2), "{}", stdout(output));
    assert_eq!(stderr(output), format!("foundry-fake-agent: {why}\n"));
}

fn transcript(payload: &Value) -> Vec<Value> {
    let path = payload["transcript_path"].as_str().unwrap();
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

mod command_line {
    use super::*;

    #[test]
    fn every_flag_foundry_passes_is_taken_in_one_start() {
        let grok = Grok::new("flags").sign_in();
        let flags = [
            &BYPASS[..],
            &["-m", "grok-4.7", "--effort", "high", "--rules", "Be brief."],
            &["--resume", ID, "Say hi."],
        ]
        .concat();
        let output = grok.session("[print_args, wait_prompt]", &flags, "");
        assert_ok(&output);
        let printed = stdout(&output);
        for flag in flags {
            assert!(printed.contains(&format!("ARG={flag}\n")), "{printed}");
        }
        assert!(printed.contains("PROMPT=\"Say hi.\"\n"), "{printed}");
        assert_eq!(grok.only("UserPromptSubmit")["prompt"], "Say hi.");
    }

    #[test]
    fn a_council_seats_flags_run_its_prompt() {
        let grok = Grok::new("seat-flags").sign_in();
        let flags = [
            &BYPASS[..],
            &["--tools", "read_file,grep,list_dir"],
            &["--disable-web-search", "--no-memory"],
            &["--no-subagents", "--no-plan"],
            &["--sandbox", "foundry-seat", "-m", "grok-5"],
            &["--effort", "high", "Say hi."],
        ]
        .concat();
        let output = grok.session("[wait_prompt]", &flags, "");
        assert_ok(&output);
        assert_eq!(stdout(&output), "PROMPT=\"Say hi.\"\n");
        assert_eq!(grok.only("UserPromptSubmit")["prompt"], "Say hi.");
    }

    #[test]
    fn an_unknown_flag_is_refused_and_runs_no_step() {
        for flag in ["--yolo", "-p", "--model", "--resume=x", "--"] {
            let grok = Grok::new("unknown-flag").sign_in();
            let output = grok.session("[{print: RAN}]", &[flag], "");
            assert_refused(&output, &format!("unknown flag: {flag}"));
            assert_eq!(stdout(&output), "");
            assert!(grok.payloads().is_empty());
        }
    }

    #[test]
    fn a_repeated_flag_is_refused_and_runs_no_step() {
        for flag in [
            "--permission-mode",
            "-m",
            "--effort",
            "--rules",
            "--resume",
            "--tools",
            "--sandbox",
            "--script",
        ] {
            let grok = Grok::new("repeated").sign_in();
            let output = grok.output(&[flag, "default", flag, "default"], "");
            assert_refused(&output, &format!("{flag} is given twice"));
        }
        for flag in [
            "--trust",
            "--disable-web-search",
            "--no-memory",
            "--no-subagents",
            "--no-plan",
            "--version",
            "--oauth",
            "--device-auth",
        ] {
            let grok = Grok::new("repeated").sign_in();
            let output = grok.session("[{print: RAN}]", &[flag, flag], "");
            assert_refused(&output, &format!("{flag} is given twice"));
            assert_eq!(stdout(&output), "");
        }
    }

    #[test]
    fn a_flag_with_no_value_is_refused() {
        for flag in [
            "--permission-mode",
            "-m",
            "--effort",
            "--rules",
            "--resume",
            "--tools",
            "--sandbox",
        ] {
            let grok = Grok::new("no-value").sign_in();
            for args in [&[flag][..], &[flag, "--trust"]] {
                let output = grok.session("[{print: RAN}]", args, "");
                assert_refused(&output, &format!("{flag} needs a value"));
            }
        }
    }

    #[test]
    fn a_permission_mode_that_no_run_recorded_is_refused() {
        let grok = Grok::new("mode").sign_in();
        let output = grok.session("[{print: RAN}]", &["--permission-mode", "ask"], "");
        assert_refused(&output, "--permission-mode does not take ask");
        assert_eq!(stdout(&output), "");
    }

    #[test]
    fn a_single_word_is_a_command_and_not_a_prompt() {
        let grok = Grok::new("unknown-command").sign_in();
        for args in [
            &["models"][..],
            &["login"],
            &["login", "--oauth", "--device-auth"],
            &["login", "--oauth", "--trust"],
            &["login", "--device-auth", "-m", "x"],
            &["login", "--oauth", "--resume", "x"],
            &["login", "--oauth", "--version"],
            &["login", "--oauth", "extra"],
            &["Say hi.", "Say more."],
            &["--trust", "--oauth"],
            &["--version", "--trust"],
            &["--version", "--rules", "x"],
            &["--version", "--effort", "x"],
            &["--version", "--permission-mode", "default"],
            &["--version", "login"],
        ] {
            let output = grok.output(args, "");
            assert_refused(
                &output,
                &format!("unknown command: grok {}", args.join(" ")),
            );
        }
        let grok_home = std::fs::read_to_string(grok.sign_in_file()).unwrap();
        assert_eq!(grok_home, "{\"a\": \"sign-in\"}");
    }

    #[test]
    fn a_session_needs_a_script_of_known_keys_and_steps() {
        let grok = Grok::new("script").sign_in();
        assert_refused(&grok.output(&BYPASS, ""), "--script is required");
        for script in [
            "[sign_in]",
            "{steps: [], models: {}}",
            "{version: 1.2}",
            "{login: maybe}",
            "[{stop: {last_assistant_message: x, more: y}}]",
        ] {
            let output = grok.session(script, &BYPASS, "");
            assert_eq!(output.status.code(), Some(2), "{script}");
            assert!(stderr(&output).contains("cannot parse"), "{script}");
        }
    }

    #[test]
    fn a_session_needs_grok_home_and_a_sign_in() {
        let grok = Grok::new("signed-out");
        let why = "a session needs a signed-in account";
        assert_refused(&grok.session("[{print: RAN}]", &BYPASS, ""), why);
        std::fs::write(grok.sign_in_file(), "{}").unwrap();
        assert_refused(&grok.session("[{print: RAN}]", &BYPASS, ""), why);
        assert!(grok.payloads().is_empty());

        let script = grok.script("[]");
        for args in [&["--script", &script][..], &["login", "--oauth"]] {
            for home in [None, Some("")] {
                let mut command = grok.command(args);
                match home {
                    Some(home) => command.env("GROK_HOME", home),
                    None => command.env_remove("GROK_HOME"),
                };
                assert_refused(&run(&mut command, ""), "GROK_HOME is not set");
            }
        }
        assert!(!grok.path("person").exists());
    }

    #[test]
    fn the_version_has_the_recorded_form_and_a_test_can_set_it() {
        let (_, after) = PAGE.split_once("\n### `grok --version`\n").unwrap();
        let (_, after) = after.split_once("```text\n").unwrap();
        let (recorded, _) = after.split_once("```").unwrap();

        let grok = Grok::new("version");
        let mut command = grok.command(&["--version"]);
        let output = run(command.env_remove("GROK_HOME"), "");
        assert_ok(&output);
        assert_eq!(stdout(&output), recorded);

        let script = grok.script("version: 1.2.0");
        let output = grok.output(&["--script", &script, "--version"], "");
        assert_ok(&output);
        assert_eq!(stdout(&output), recorded.replace("1.0.116", "1.2.0"));
    }
}

mod sign_in {
    use super::*;

    #[test]
    fn each_login_writes_a_new_sign_in_that_a_session_can_use() {
        use std::os::unix::fs::PermissionsExt as _;
        let grok = Grok::new("login");
        std::fs::remove_dir_all(grok.path("home")).unwrap();
        let mut before = String::new();
        for way in ["--oauth", "--device-auth"] {
            assert_ok(&grok.output(&["login", way], ""));
            let written = std::fs::read_to_string(grok.sign_in_file()).unwrap();
            assert!(written.len() > 2, "{written}");
            assert_ne!(written, before);
            let mode = std::fs::metadata(grok.sign_in_file()).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
            before = written;
        }
        let output = grok.session("[{print: RAN}]", &BYPASS, "");
        assert_ok(&output);
        assert_eq!(stdout(&output), "RAN\n");
    }

    #[test]
    fn a_cancelled_login_ends_with_130_and_no_sign_in() {
        let left = [("--oauth", Some(2)), ("--device-auth", None)];
        for (way, left) in left {
            let grok = Grok::new("cancelled");
            let script = grok.script("login: cancelled");
            let output = grok.output(&["login", way, "--script", &script], "");
            assert_eq!(output.status.code(), Some(130), "{}", stderr(&output));
            let size = std::fs::metadata(grok.sign_in_file()).map(|file| file.len());
            assert_eq!(size.ok(), left, "{way}");
        }
    }

    #[test]
    fn a_cancelled_login_leaves_the_sign_in_that_was_there() {
        for way in ["--oauth", "--device-auth"] {
            let grok = Grok::new("cancelled-again").sign_in();
            let script = grok.script("login: cancelled");
            let modified = || {
                let file = std::fs::metadata(grok.sign_in_file()).unwrap();
                (file.modified().unwrap(), file.len())
            };
            let before = modified();
            let output = grok.output(&["login", way, "--script", &script], "");
            assert_eq!(output.status.code(), Some(130), "{}", stderr(&output));
            assert_eq!(modified(), before, "{way}");
        }
    }
}

mod recorded_session {
    use super::*;

    fn recorded(event: &str) -> Vec<Value> {
        let (_, after) = PAGE
            .split_once(&format!("\n### `{event}`\n"))
            .unwrap_or_else(|| panic!("the page has no {event}"));
        let section = after.split("\n#").next().unwrap();
        let (mac, linux) = section.split_once("\nLinux:\n").unwrap();
        let system = if cfg!(target_os = "macos") {
            mac
        } else {
            linux
        };
        system
            .split("```json\n")
            .skip(1)
            .map(|block| serde_json::from_str(block.split("```").next().unwrap()).unwrap())
            .collect()
    }

    fn page_payload(name: &str) -> Value {
        let (event, kind) = name.split_once(' ').unwrap_or((name, ""));
        recorded(event)
            .into_iter()
            .find(|payload| event != "Notification" || payload["notification_type"] == kind)
            .unwrap_or_else(|| panic!("the page has no payload for {name}"))
    }

    #[track_caller]
    fn assert_shape(recorded: &Value, sent: &Value, place: &str) {
        match (recorded, sent) {
            (Value::Object(recorded), Value::Object(sent)) => {
                let keys = |object: &serde_json::Map<String, Value>| {
                    object.keys().cloned().collect::<Vec<_>>()
                };
                assert_eq!(keys(sent), keys(recorded), "{place}");
                for (key, recorded) in recorded {
                    assert_shape(recorded, &sent[key], &format!("{place}/{key}"));
                }
            }
            (Value::String(text), _) if text == "<number>" => {
                assert!(sent.is_number(), "{place}: {sent}");
            }
            (Value::String(text), _) if text.starts_with('<') => {
                let sent = sent.as_str().unwrap_or_else(|| panic!("{place}: {sent}"));
                assert!(!sent.is_empty() && !sent.starts_with('<'), "{place}");
                for fixed in ["timestamp", "type", "level", "cancelTrigger", "cancelledBy"] {
                    if place.ends_with(&format!("/{fixed}")) {
                        let form = format!("<text, {} characters>", sent.chars().count());
                        assert_eq!(&form, text, "{place}");
                    }
                }
            }
            _ => assert_eq!(sent, recorded, "{place}"),
        }
    }

    fn snake(key: &str) -> String {
        key.chars()
            .flat_map(|letter| {
                let split = letter.is_uppercase().then_some('_');
                split.into_iter().chain(letter.to_lowercase())
            })
            .collect()
    }

    fn assert_spellings_agree(payload: &Value) {
        for (key, value) in payload.as_object().unwrap() {
            let other = if key == "toolResult" {
                "tool_response".to_string()
            } else {
                snake(key)
            };
            if key != "hookEventName"
                && other != *key
                && let Some(twin) = payload.get(&other)
            {
                assert_eq!(twin, value, "{key}");
            }
        }
        assert_eq!(
            snake(payload["hook_event_name"].as_str().unwrap()).trim_start_matches('_'),
            payload["hookEventName"].as_str().unwrap()
        );
    }

    #[test]
    fn one_session_through_each_kind_of_step_has_the_payloads_of_the_contract_page() {
        let grok = Grok::new("each-step").sign_in();
        let script = "
- wait_prompt
- run: ls
- approval: cp a b
- failed_tool: missing-tool
- question: {question: 'Red or blue?', options: [Red, Blue]}
- spawn_subagent: explore
- subagent: {subagent_type: explore, tools: [run: ls, approval: cp c d]}
- stop: {last_assistant_message: DONE}
- idle_prompt
- wait_prompt
- cancel
- wait_prompt
- fail: {error: authentication_failed, message: 'Sign in again.'}
- wait_prompt
- end_turn
- wait_prompt
- late_report: {stop: {last_assistant_message: LATE}}
- stop: {last_assistant_message: LAST}
- new_session
- wait_prompt
- stop: {last_assistant_message: FRESH}
";
        let flags = [&ASKS[..], &["Do the work."]].concat();
        assert_ok(&grok.session(
            script,
            &flags,
            "y\nRed\ny\ny\ntwo\nthree\nfour\nfive\nsix\n",
        ));
        assert_eq!(
            grok.names(),
            [
                "SessionStart",
                "UserPromptSubmit",
                "PreToolUse run_terminal_command",
                "PostToolUse run_terminal_command",
                "PreToolUse run_terminal_command",
                "Notification permission_prompt",
                "PostToolUse run_terminal_command",
                "PreToolUse missing-tool",
                "PostToolUseFailure missing-tool",
                "PreToolUse ask_user_question",
                "Notification elicitation_dialog",
                "PostToolUse ask_user_question",
                "PreToolUse spawn_subagent",
                "Notification permission_prompt",
                "PostToolUse spawn_subagent",
                "PreToolUse run_terminal_command",
                "PostToolUse run_terminal_command",
                "PreToolUse run_terminal_command",
                "Notification permission_prompt",
                "PostToolUse run_terminal_command",
                "Stop",
                "Notification idle_prompt",
                "UserPromptSubmit",
                "StopCancelled",
                "UserPromptSubmit",
                "StopFailure",
                "UserPromptSubmit",
                "UserPromptSubmit",
                "Stop",
                "Stop",
                "UserPromptSubmit",
                "Stop",
                "Stop",
                "SessionEnd",
            ]
        );
        let payloads = grok.payloads();
        for payload in &payloads {
            assert_spellings_agree(payload);
        }
        for (at, name) in grok.names().iter().enumerate() {
            let payload = &payloads[at];
            let is_recorded = [
                "SessionStart",
                "UserPromptSubmit",
                "PreToolUse run_terminal_command",
                "PostToolUse run_terminal_command",
                "Notification permission_prompt",
                "Notification idle_prompt",
                "Stop",
                "StopCancelled",
                "SessionEnd",
            ]
            .contains(&name.as_str());
            let is_last_stop = at == payloads.len() - 2;
            if is_recorded && !is_last_stop && payload.get("subagentType").is_none() {
                let mut recorded = page_payload(name);
                for mode in ["permissionMode", "permission_mode"] {
                    recorded[mode] = json!("default");
                }
                assert_shape(&recorded, payload, name);
            }
        }
        let (own, main): (Vec<&Value>, Vec<&Value>) = payloads
            .iter()
            .partition(|payload| payload.get("subagentType").is_some());
        assert_eq!(own.len(), 4);
        for payload in &own {
            assert_eq!(payload["subagentType"], "explore");
            assert_eq!(payload["session_id"], own[0]["session_id"]);
            assert_ne!(payload["session_id"], main[0]["session_id"]);
        }
        let prompts = grok.all("UserPromptSubmit");
        let (new, old) = prompts.split_last().unwrap();
        for payload in old {
            assert_eq!(payload["session_id"], main[0]["session_id"]);
        }
        assert_ne!(new["session_id"], main[0]["session_id"]);
        for payload in grok.all("Notification permission_prompt") {
            assert_eq!(payload["session_id"], main[0]["session_id"]);
        }
    }

    #[test]
    fn the_events_nobody_recorded_have_the_common_fields_of_the_others() {
        let grok = Grok::new("described").sign_in();
        let script = "
- wait_prompt
- failed_tool: missing-tool
- question: {question: 'Red or blue?', options: [Red, Blue]}
- fail: {error: rate_limit, message: 'Too many.'}
";
        assert_ok(&grok.session(script, &BYPASS, "go\nRed\n"));

        let without = |mut payload: Value, fields: &[&str]| {
            for field in fields {
                assert!(
                    payload.as_object_mut().unwrap().remove(*field).is_some(),
                    "no {field}"
                );
            }
            payload
        };
        let keys = |payload: &Value| {
            let keys = payload.as_object().unwrap().keys();
            keys.cloned().collect::<Vec<_>>()
        };
        let common = keys(&without(page_payload("SessionEnd"), &["reason"]));

        let failed = grok.only("PostToolUseFailure missing-tool");
        assert_ne!(failed["error"], "");
        assert_eq!(
            keys(&without(failed, &["error", "durationMs", "duration_ms"])),
            keys(&page_payload("PreToolUse"))
        );
        let asked = grok.only("Notification elicitation_dialog");
        assert_eq!(
            keys(&asked),
            keys(&page_payload("Notification idle_prompt"))
        );
        let stop = grok.only("StopFailure");
        assert_eq!(stop["error"], "rate_limit");
        assert_eq!(stop["errorDetails"], "Too many.");
        assert_eq!(stop["lastAssistantMessage"], "Too many.");
        let own = [
            "error",
            "errorDetails",
            "error_details",
            "lastAssistantMessage",
            "last_assistant_message",
            "promptId",
        ];
        assert_eq!(keys(&without(stop, &own)), common);
    }
}

mod steps {
    use super::*;

    fn with_steps(name: &str, steps: &str, flags: &[&str], input: &str) -> Grok {
        let grok = Grok::new(name).sign_in();
        assert_ok(&grok.session(steps, flags, input));
        grok
    }

    #[test]
    fn a_resume_keeps_its_session_id_and_its_transcript() {
        let steps = "[wait_prompt, {stop: {last_assistant_message: DONE}}]";
        let flags = [&BYPASS[..], &["--resume", ID]].concat();
        let grok = with_steps("resume", steps, &flags, "first\n");
        assert_ok(&grok.session(steps, &flags, "second\n"));
        for payload in grok.payloads() {
            assert_eq!(payload["session_id"], ID, "{}", name(&payload));
        }
        let end = &grok.all("SessionEnd")[1];
        let path = end["transcript_path"].as_str().unwrap();
        assert!(Path::new(path).starts_with(grok.path("home")), "{path}");
        let said: Vec<Value> = transcript(end)
            .iter()
            .filter(|line| line["type"] == "user")
            .map(|line| line["content"].clone())
            .collect();
        assert_eq!(said, ["first", "second"]);
    }

    #[test]
    fn a_start_without_a_resume_has_an_id_of_its_own() {
        let ids: Vec<Value> = (0..2)
            .map(|_| with_steps("own-id", "[]", &BYPASS, ""))
            .map(|grok| grok.only("SessionStart")["session_id"].clone())
            .collect();
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_payload_has_the_time_that_it_was_sent() {
        let now = || {
            let mut date = Command::new("date");
            let output = date.args(["-u", "+%Y-%m-%dT%H:%M:%S"]).output().unwrap();
            stdout(&output).trim_end().to_string()
        };
        let before = now();
        let grok = with_steps("time", "[]", &BYPASS, "");
        let after = now();
        let sent = grok.only("SessionStart")["timestamp"].clone();
        let sent = sent.as_str().unwrap();
        assert!((&*before..=&*after).contains(&&sent[..19]), "{sent}");
        assert!(sent.ends_with("+00:00"), "{sent}");
    }

    #[test]
    fn the_transcript_is_at_the_path_that_every_event_sends() {
        let grok = Grok::new("transcript").sign_in();
        let seen = grok.text("seen");
        grok.write_hook_script(&format!(
            "p=$(cat); t=$(printf '%s' \"$p\" | sed -n 's/.*\"transcript_path\":\"\\([^\"]*\\)\".*/\\1/p')
[ -z \"$t\" ] || [ -s \"$t\" ] || touch '{seen}/missing'"
        ));
        let steps = "
- wait_prompt
- run: ls
- spawn_subagent: explore
- subagent: {subagent_type: explore, tools: [run: pwd]}
- stop: {last_assistant_message: DONE}
- new_session
";
        assert_ok(&grok.session(steps, &BYPASS, "go\n"));
        assert!(!grok.path("seen/missing").exists());

        grok.write_hook_script(&grok.record());
        assert_ok(&grok.session(steps, &BYPASS, "go\n"));
        let lines = transcript(&grok.only("UserPromptSubmit"));
        let said = |kind: &str| {
            let of = lines.iter().filter(|line| line["type"] == kind);
            of.map(|line| line["content"].clone()).collect::<Vec<_>>()
        };
        assert_eq!(said("user"), ["go"]);
        assert_eq!(said("assistant"), ["DONE"]);
        assert_eq!(said("tool"), ["ls", "explore"]);
    }

    #[test]
    fn the_start_names_no_transcript_on_linux_and_the_mode_is_the_one_given() {
        for (flags, mode) in [
            (&BYPASS[..], "bypassPermissions"),
            (&ASKS, "default"),
            (&["--trust"], "default"),
        ] {
            let grok = with_steps("start", "[]", flags, "");
            let start = grok.only("SessionStart");
            let named = start.get("transcript_path").is_some();
            assert_eq!(named, !cfg!(target_os = "linux"));
            assert_eq!(start["permission_mode"], mode);
            assert_eq!(start["cwd"], grok.text("ws"));
        }
    }

    #[test]
    fn no_hook_runs_in_a_folder_that_is_not_trusted() {
        let steps = "[wait_prompt, {stop: {last_assistant_message: DONE}}]";
        let grok = with_steps("untrusted", steps, &BYPASS[1..], "go\n");
        assert!(grok.payloads().is_empty());
    }

    #[test]
    fn a_tool_has_one_id_before_and_after_and_no_other_tool_has_it() {
        let steps = "[wait_prompt, {run: ls}, {run: pwd}, cancel]";
        let grok = with_steps("tool-ids", steps, &BYPASS, "go\n");
        let before = grok.all("PreToolUse run_terminal_command");
        let after = grok.all("PostToolUse run_terminal_command");
        for (at, command) in ["ls", "pwd"].into_iter().enumerate() {
            assert_eq!(before[at]["tool_input"]["command"], command);
            assert_eq!(after[at]["tool_response"]["command"], command);
            assert_eq!(before[at]["tool_use_id"], after[at]["tool_use_id"]);
        }
        assert_ne!(before[0]["tool_use_id"], before[1]["tool_use_id"]);
    }

    #[test]
    fn an_approval_waits_for_a_yes() {
        let grok = Grok::new("approval").sign_in();
        let steps = "[wait_prompt, {approval: cp a b}, cancel]";
        let output = grok.session(steps, &ASKS, "go\nno\n");
        assert_refused(&output, "the approval was not answered with y or yes");
        assert!(stdout(&output).contains("Allow this command? cp a b\n"));
        assert_eq!(
            grok.names().last().unwrap(),
            "Notification permission_prompt"
        );
    }

    #[test]
    fn a_question_is_answered_with_a_line() {
        let grok = Grok::new("question").sign_in();
        let steps = "[wait_prompt, {question: {question: Which?, options: [Red, Blue]}}, cancel]";
        let output = grok.session(steps, &BYPASS, "go\nBlue\n");
        assert_ok(&output);
        assert!(stdout(&output).contains("Which? [Red / Blue]\n"));
        let before = grok.only("PreToolUse ask_user_question");
        let after = grok.only("PostToolUse ask_user_question");
        assert_eq!(before["tool_use_id"], after["tool_use_id"]);
        let asked = json!({"questions": [{"question": "Which?", "options": ["Red", "Blue"]}]});
        assert_eq!(before["tool_input"], asked);
        assert_eq!(after["tool_response"], json!({"answer": "Blue"}));
        for payload in [before, after, grok.only("Notification elicitation_dialog")] {
            assert!(payload.get("subagentType").is_none());
        }
    }

    #[test]
    fn a_subagent_has_a_type_and_a_session_of_its_own_and_its_request_has_neither() {
        let steps = "
- wait_prompt
- spawn_subagent: explore
- subagent: {subagent_type: explore, tools: [approval: cp a b]}
- stop: {last_assistant_message: DONE}
- subagent:
    subagent_type: explore
    tools: [failed_tool: gone, question: {question: Which?, options: [A, B]}]
";
        let grok = with_steps("subagent", steps, &BYPASS, "go\ny\nA\n");
        let of_main = grok.only("UserPromptSubmit")["session_id"].clone();
        let payloads = grok.payloads();
        let (own, main): (Vec<&Value>, Vec<&Value>) = payloads
            .iter()
            .partition(|payload| payload.get("subagentType").is_some());
        let names: Vec<String> = own.iter().map(|payload| name(payload)).collect();
        assert_eq!(
            names,
            [
                "PreToolUse run_terminal_command",
                "PostToolUse run_terminal_command",
                "PreToolUse gone",
                "PostToolUseFailure gone",
                "PreToolUse ask_user_question",
                "PostToolUse ask_user_question",
            ]
        );
        for payload in &own {
            assert_eq!(payload["subagentType"], "explore");
            assert_eq!(payload["subagent_type"], "explore");
            assert_eq!(payload["session_id"], own[0]["session_id"]);
            assert_ne!(payload["session_id"], of_main);
            assert_ne!(payload["transcript_path"], main[1]["transcript_path"]);
        }
        for payload in main {
            assert_eq!(payload["session_id"], of_main, "{}", name(payload));
        }
        for payload in &payloads {
            assert!(payload.get("subagentId").is_none());
            assert!(payload.get("subagent_id").is_none());
        }
        grok.only("Notification permission_prompt");
    }

    #[test]
    fn a_session_that_asks_also_asks_before_it_starts_a_subagent() {
        let steps = "[wait_prompt, {spawn_subagent: explore}, cancel]";
        let grok = with_steps("spawn", steps, &ASKS, "go\ny\n");
        assert_eq!(
            grok.names()[2..5],
            [
                "PreToolUse spawn_subagent",
                "Notification permission_prompt",
                "PostToolUse spawn_subagent",
            ]
        );
    }

    #[test]
    fn a_turn_that_only_idle_prompt_follows_sent_no_report() {
        let steps = "[wait_prompt, {run: ls}, idle_prompt, wait_prompt, cancel]";
        let grok = with_steps("idle", steps, &BYPASS, "go\nmore\n");
        assert_eq!(
            grok.names()[3..6],
            [
                "PostToolUse run_terminal_command",
                "Notification idle_prompt",
                "UserPromptSubmit",
            ]
        );
    }

    #[test]
    fn a_report_has_the_id_of_its_own_prompt() {
        let steps = "
- wait_prompt
- stop: {last_assistant_message: DONE}
- wait_prompt
- cancel
- wait_prompt
- fail: {error: server_error, message: Broken.}
";
        let grok = with_steps("prompt-ids", steps, &BYPASS, "a\nb\nc\n");
        let ids: Vec<Value> = grok
            .all("UserPromptSubmit")
            .iter()
            .map(|payload| payload["promptId"].clone())
            .collect();
        let reports = [
            grok.all("Stop").remove(0),
            grok.only("StopCancelled"),
            grok.only("StopFailure"),
        ];
        let reported: Vec<Value> = reports.map(|payload| payload["promptId"].clone()).to_vec();
        assert_eq!(ids, reported);
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
    }

    #[test]
    fn a_late_report_of_each_kind_has_the_old_prompt_id_and_leaves_the_turn_open() {
        for (report, event) in [
            ("{stop: {last_assistant_message: LATE}}", "Stop"),
            ("cancel", "StopCancelled"),
            ("{fail: {error: rate_limit, message: Wait.}}", "StopFailure"),
        ] {
            for lost in ["end_turn", "idle_prompt"] {
                let steps =
                    format!("[wait_prompt, {lost}, wait_prompt, late_report: {report}, run: ls]");
                let grok = with_steps("late", &steps, &BYPASS, "a\nb\n");
                let prompts = grok.all("UserPromptSubmit");
                let late = &grok.all(event)[0];
                assert_eq!(late["promptId"], prompts[0]["promptId"], "{report}");
                assert_ne!(late["promptId"], prompts[1]["promptId"], "{report}");
            }
        }
    }

    #[test]
    fn a_new_session_has_a_new_id_and_transcript_and_a_late_report_keeps_the_old_id() {
        let steps = "
- wait_prompt
- end_turn
- new_session
- wait_prompt
- late_report: {stop: {last_assistant_message: LATE}}
- stop: {last_assistant_message: DONE}
";
        let flags = [&BYPASS[..], &["--resume", ID]].concat();
        let grok = with_steps("new", steps, &flags, "a\nb\n");
        let prompts = grok.all("UserPromptSubmit");
        assert_eq!(prompts[0]["session_id"], ID);
        assert_ne!(prompts[1]["session_id"], ID);
        assert_ne!(prompts[0]["transcript_path"], prompts[1]["transcript_path"]);
        assert_eq!(grok.only("SessionStart")["session_id"], ID);
        let stops = grok.all("Stop");
        assert_eq!(stops[0]["session_id"], ID);
        assert_eq!(stops[1]["session_id"], prompts[1]["session_id"]);
    }

    #[test]
    fn new_clear_and_quit_typed_at_a_prompt_are_commands() {
        let steps = "[wait_prompt, cancel, wait_prompt, {print: RAN}]";
        let grok = Grok::new("typed").sign_in();
        let output = grok.session(steps, &BYPASS, "/new\n\n/clear\ngo\n/quit\n");
        assert_ok(&output);
        assert!(!stdout(&output).contains("RAN"));
        assert_eq!(
            grok.names(),
            [
                "SessionStart",
                "UserPromptSubmit",
                "StopCancelled",
                "Stop",
                "SessionEnd",
            ]
        );
        assert_ne!(
            grok.only("UserPromptSubmit")["session_id"],
            grok.only("SessionStart")["session_id"]
        );
    }

    #[test]
    fn a_session_that_closes_sends_a_last_stop_that_ends_no_turn() {
        let steps = "[wait_prompt, {stop: {last_assistant_message: DONE}}]";
        let grok = with_steps("closes", steps, &BYPASS, "go\n");
        let reasons: Vec<Value> = grok
            .all("Stop")
            .iter()
            .map(|payload| payload["reason"].clone())
            .collect();
        assert_eq!(reasons[0], "end_turn");
        assert_ne!(reasons[1], "end_turn");
        assert_eq!(
            grok.all("Stop")[1]["promptId"],
            grok.only("UserPromptSubmit")["promptId"]
        );

        let steps = "[wait_prompt, cancel, new_session]";
        let grok = with_steps("closes-new", steps, &BYPASS, "go\n");
        assert_eq!(grok.only("Stop").get("promptId"), None);

        let grok = Grok::new("exits").sign_in();
        let output = grok.session("[{exit: 7}]", &BYPASS, "");
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(grok.names(), ["SessionStart"]);
    }

    #[test]
    fn a_step_that_its_place_in_the_script_does_not_allow_is_refused() {
        for (steps, why) in [
            ("[run: ls]", "run needs a turn"),
            ("[approval: ls]", "approval needs a turn"),
            ("[failed_tool: x]", "failed_tool needs a turn"),
            ("[spawn_subagent: x]", "spawn_subagent needs a turn"),
            (
                "[question: {question: Which?, options: []}]",
                "question needs a turn",
            ),
            ("[stop: {last_assistant_message: x}]", "stop needs a turn"),
            ("[cancel]", "cancel needs a turn"),
            ("[fail: {error: x, message: y}]", "fail needs a turn"),
            ("[end_turn]", "end_turn needs a turn"),
            (
                "[late_report: cancel]",
                "late_report needs a turn that sent no report",
            ),
            (
                "[wait_prompt, end_turn, late_report: cancel, late_report: cancel]",
                "late_report needs a turn that sent no report",
            ),
            ("[wait_prompt, wait_prompt]", "wait_prompt inside a turn"),
            ("[wait_prompt, new_session]", "new_session inside a turn"),
            (
                "[subagent: {subagent_type: x, tools: []}]",
                "no subagent x was started",
            ),
            (
                "[wait_prompt, cancel, wait_prompt]",
                "the input ended at a prompt",
            ),
            (
                "[wait_prompt, approval: ls]",
                "the input ended at an approval",
            ),
            (
                "[wait_prompt, question: {question: Which?, options: []}]",
                "the input ended at a question",
            ),
        ] {
            let grok = Grok::new("misplaced").sign_in();
            let mut child = grok
                .command(&["--script", &grok.script(steps), "--trust", "Do it."])
                .spawn()
                .unwrap();
            drop(child.stdin.take());
            wait(&mut child);
            assert_refused(&child.wait_with_output().unwrap(), why);
        }
    }

    #[test]
    fn the_steps_every_mode_has_work_here_too() {
        let grok = Grok::new("shared").sign_in();
        let script = grok.script(
            "[wait_line: go, print_env: GROK_SHARED_DAEMON, print_env: UNSET_HERE, sleep_ms: 1]",
        );
        let mut command = grok.command(&["--script", &script]);
        let output = run(command.env("GROK_SHARED_DAEMON", "0"), "no\ngo on\n");
        assert_ok(&output);
        assert_eq!(
            stdout(&output),
            "LINE=\"no\"\nLINE=\"go on\"\nGROK_SHARED_DAEMON=0\nUNSET_HERE unset\n"
        );
    }

    #[test]
    fn print_cwd_says_the_folder_it_runs_in() {
        let grok = Grok::new("cwd").sign_in();
        let folder = grok.root.clone();
        let script = grok.script("[print_cwd]");
        let mut command = grok.command(&["--script", &script]);
        let output = run(command.current_dir(&folder), "");
        assert_ok(&output);
        assert_eq!(stdout(&output), format!("CWD={}\n", folder.display()));
    }
}

mod hooks {
    use super::*;

    fn entry(command: &str, timeout: &Value) -> Value {
        json!({"hooks": [{"type": "command", "command": command, "timeout": timeout}]})
    }

    #[test]
    fn a_hook_past_its_timeout_is_stopped_with_what_it_started_and_the_next_one_runs() {
        let grok = Grok::new("timeout").sign_in();
        let pid = grok.text("pid");
        let slow = format!("sleep 600 & echo $! > '{pid}'; wait");
        grok.write_hooks(&json!({
            "SessionStart": [entry(&slow, &json!(1)), entry(&grok.record(), &json!(3))]
        }));
        let started = Instant::now();
        let output = grok.session("[{print: RAN}]", &BYPASS, "");
        let took = started.elapsed();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(stdout(&output), "RAN\n");
        assert_eq!(
            stderr(&output),
            "foundry-fake-agent: hook SessionStart: the command ran past its timeout of 1 s\n"
        );
        assert!(took >= Duration::from_secs(1), "{took:?}");
        assert!(took < Duration::from_secs(10), "{took:?}");
        assert_eq!(grok.names(), ["SessionStart"]);

        let pid: i32 = std::fs::read_to_string(pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = nix::unistd::Pid::from_raw(pid);
        let deadline = Instant::now() + WAIT;
        while nix::sys::signal::kill(pid, None).is_ok() {
            assert!(Instant::now() < deadline, "the hook's child still runs");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_hook_inside_its_timeout_is_left_to_end() {
        let grok = Grok::new("in-time").sign_in();
        let slow = format!("sleep 1.2; {}", grok.record());
        grok.write_hooks(&json!({"SessionStart": [entry(&slow, &json!(15))]}));
        assert_ok(&grok.session("[]", &BYPASS, ""));
        assert_eq!(grok.names(), ["SessionStart"]);
    }

    #[test]
    fn a_hook_that_reads_nothing_does_not_hold_a_long_prompt() {
        let grok = Grok::new("reads-nothing").sign_in();
        grok.write_hooks(&json!({"UserPromptSubmit": [entry("sleep 600", &json!(1))]}));
        let prompt = format!("{}\n", "word ".repeat(60_000));
        let output = grok.session("[wait_prompt, cancel, {print: RAN}]", &BYPASS, &prompt);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert!(stdout(&output).ends_with("RAN\n"));
    }

    #[test]
    fn a_hook_that_fails_is_reported_and_the_session_goes_on() {
        let grok = Grok::new("fails").sign_in();
        grok.write_hooks(&json!({"SessionStart": [entry("exit 3", &json!(3))]}));
        let output = grok.session("[{print: RAN}]", &BYPASS, "");
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(stdout(&output), "RAN\n");
        assert_eq!(
            stderr(&output),
            "foundry-fake-agent: hook SessionStart: the command exit status: 3\n"
        );
    }

    #[test]
    fn a_hooks_file_that_grok_could_not_use_is_refused() {
        let grok = Grok::new("bad-hooks").sign_in();
        let path = grok.text("home/hooks/foundry.json");
        for timeout in [Value::Null, json!(1.5), json!("3")] {
            grok.write_hooks(&json!({"SessionStart": [entry("true", &timeout)]}));
            let output = grok.session("[{print: RAN}]", &BYPASS, "");
            assert_eq!(output.status.code(), Some(2), "{timeout}");
            assert!(stderr(&output).contains(&format!("cannot parse {path}")));
            assert_eq!(stdout(&output), "");
        }
        std::fs::remove_file(path).unwrap();
        assert_ok(&grok.session("[]", &BYPASS, ""));
        assert!(grok.payloads().is_empty());
    }
}

mod terminal {
    use super::*;
    use nix::sys::termios::{self, LocalFlags};
    use std::fs::File;
    use std::sync::mpsc;

    struct Screen {
        master: File,
        terminal: std::os::fd::OwnedFd,
        chunks: mpsc::Receiver<Vec<u8>>,
        seen: Vec<u8>,
    }

    impl Screen {
        fn start(command: &mut Command) -> (Self, Child) {
            let pty = nix::pty::openpty(None, None).unwrap();
            let terminal = pty.slave.try_clone().unwrap();
            let child = command
                .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
                .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
                .stderr(Stdio::from(pty.slave))
                .spawn()
                .unwrap();
            let master = File::from(pty.master);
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
            let screen = Screen {
                master,
                terminal,
                chunks,
                seen: Vec::new(),
            };
            (screen, child)
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.seen).into_owned()
        }

        #[track_caller]
        fn until(&mut self, wanted: &str) {
            let deadline = Instant::now() + WAIT;
            while !self.text().contains(wanted) {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.chunks.recv_timeout(left) {
                    Ok(bytes) => self.seen.extend(bytes),
                    Err(e) => panic!("{wanted:?} never came ({e}): {:?}", self.text()),
                }
            }
        }

        #[track_caller]
        fn type_when_raw(&mut self, keys: &str) {
            let cooked = LocalFlags::ECHO | LocalFlags::ICANON;
            let deadline = Instant::now() + WAIT;
            while termios::tcgetattr(&self.terminal)
                .unwrap()
                .local_flags
                .intersects(cooked)
            {
                assert!(Instant::now() < deadline, "not raw: {:?}", self.text());
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut master = self.master.try_clone().unwrap();
            let keys = keys.to_string();
            std::thread::spawn(move || master.write_all(keys.as_bytes()));
        }
    }

    #[test]
    fn a_paste_and_the_answers_are_read_whole_and_not_echoed() {
        let grok = Grok::new("terminal").sign_in();
        let script = grok.script(
            "
- wait_prompt
- approval: ls
- question: {question: Which?, options: [Red, Blue]}
- stop: {last_assistant_message: done}
- print: NEXT-LINE
- wait_line: ''
- print: THE-END
",
        );
        let mut command = grok.command(&[&["--script", &script], &ASKS[..]].concat());
        let (mut screen, mut child) = Screen::start(&mut command);
        let pasted = format!("{}\n\nsecond paragraph", "pasted words ".repeat(400));

        screen.until("\x1b[?2004h");
        screen.type_when_raw(&format!("\x1b[200~{pasted}\x1b[201~\r"));
        screen.until("Allow this command? ls");
        screen.type_when_raw("yes\r");
        screen.until("Which? [Red / Blue]");
        screen.type_when_raw("typed-answer\r");
        screen.until("NEXT-LINE");
        screen.type_when_raw("typed-line\r");
        screen.until("THE-END");
        wait(&mut child);

        let text = screen.text();
        let shown: Vec<&str> = text.lines().map(str::trim_end).collect();
        assert_eq!(
            shown,
            [
                "\x1b[?2004h",
                &format!("PROMPT={}", Value::from(pasted.as_str())),
                "Allow this command? ls",
                "Which? [Red / Blue]",
                "done",
                "NEXT-LINE",
                "LINE=\"typed-line\"",
                "THE-END",
            ]
        );
        assert_eq!(grok.only("UserPromptSubmit")["prompt"], pasted);
        let answered = grok.only("PostToolUse ask_user_question");
        assert_eq!(answered["tool_response"], json!({"answer": "typed-answer"}));
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}
