use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

const AGENT: &str = env!("CARGO_BIN_EXE_foundry-fake-agent");
const PAGE: &str = include_str!("../../../docs/antigravity-contract.md");
const WAIT: Duration = Duration::from_secs(20);
const ID: &str = "11111111-2222-3333-4444-555555555555";
const RECORDED_PROMPT: &str = "Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.";
const HOOK_EVENTS: [&str; 6] = [
    "SessionStart",
    "PreInvocation",
    "PreToolUse",
    "PostToolUse",
    "PostInvocation",
    "Stop",
];

struct Agy {
    root: PathBuf,
}

impl Drop for Agy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Agy {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("fake-agy-{name}-{}-{nanos}", std::process::id()));
        for dir in ["h", "ws", "A/.agents", "seen"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let agy = Agy {
            root: root.canonicalize().unwrap(),
        };
        agy.write_settings(&json!({
            "type": "command", "command": agy.record(), "stack_with_default": true
        }));
        let command = json!({"type": "command", "command": agy.record()});
        let mut hooks = serde_json::Map::new();
        for event in HOOK_EVENTS {
            let entry = if event.ends_with("ToolUse") {
                json!({"matcher": "*", "hooks": [command]})
            } else {
                command.clone()
            };
            hooks.insert(event.to_string(), json!([entry]));
        }
        agy.write_hooks(&json!({ "foundry": hooks }));
        agy
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_string_lossy().into_owned()
    }

    fn record(&self) -> String {
        let seen = self.text("seen");
        format!("n=$(ls '{seen}' | wc -l); cat > '{seen}/'$((n))")
    }

    fn write_settings(&self, status_line: &Value) {
        let settings = json!({"trustedWorkspaces": [], "statusLine": status_line});
        std::fs::write(self.path("settings.json"), settings.to_string()).unwrap();
    }

    fn write_hooks(&self, hooks: &Value) {
        std::fs::write(self.path("A/.agents/hooks.json"), hooks.to_string()).unwrap();
    }

    fn state_file(&self) -> PathBuf {
        self.path("h/.gemini/antigravity-cli/fake-auth-status.json")
    }

    fn sign_in(self) -> Self {
        std::fs::create_dir_all(self.state_file().parent().unwrap()).unwrap();
        std::fs::write(self.state_file(), "{\"loggedIn\": true}").unwrap();
        self
    }

    fn output(&self, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(AGENT)
            .arg("agy")
            .args(args)
            .env("HOME", self.path("h"))
            .current_dir(self.path("ws"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let _ = stdin.write_all(input.as_bytes());
        wait(&mut child, &args.join(" "));
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn script(&self, script: &str) -> String {
        std::fs::write(self.path("script.yaml"), script).unwrap();
        self.text("script.yaml")
    }

    fn session(&self, script: &str, flags: &[&str], input: &str) -> Output {
        let script = self.script(script);
        let settings = self.text("settings.json");
        let folder = self.text("A");
        let mut args = vec!["--script", &script, "--no-server", "--settings", &settings];
        args.extend(["--add-dir", &folder]);
        args.extend(flags);
        self.output(&args, input)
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

    fn only(&self, wanted: &str) -> Value {
        let mut found: Vec<Value> = self
            .payloads()
            .into_iter()
            .filter(|payload| name(payload) == wanted)
            .collect();
        assert_eq!(found.len(), 1, "{wanted}: {:?}", self.names());
        found.remove(0)
    }

    fn transcript(&self, id: &str) -> Vec<Value> {
        let path = format!(
            "h/.gemini/antigravity-cli/brain/{id}/.system_generated/logs/transcript_full.jsonl"
        );
        lines(&self.path(&path))
    }
}

fn wait(child: &mut Child, what: &str) {
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("still running after {WAIT:?}: agy {what}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn name(payload: &Value) -> String {
    match payload["hookEventName"].as_str() {
        Some(event) => match payload["toolCall"]["name"].as_str() {
            Some(tool) => format!("{event} {tool}"),
            None => event.to_string(),
        },
        None => {
            let state = payload["agent_state"].as_str().unwrap();
            match payload.get("tool_confirmation_pending") {
                Some(pending) => format!("status {state} pending={pending}"),
                None => format!("status {state}"),
            }
        }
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

mod command_line {
    use super::*;

    const SKIP_PERMISSIONS: &str = "--dangerously-skip-permissions";

    #[test]
    fn every_flag_foundry_passes_is_taken_in_one_start() {
        let agy = Agy::new("flags").sign_in();
        let flags = ["--model", "gemini-4-neon-low", "--conversation", ID];
        let last = [SKIP_PERMISSIONS, "-i", "hi"];
        let output = agy.session("[print_args]", &[&flags[..], &last].concat(), "");
        assert_ok(&output);
        let printed = stdout(&output);
        for flag in [
            "--no-server",
            SKIP_PERMISSIONS,
            "--add-dir",
            "--conversation",
            "-i",
            "hi",
        ] {
            assert!(printed.contains(&format!("ARG={flag}\n")), "{printed}");
        }
    }

    #[test]
    fn an_unknown_flag_is_refused_and_runs_no_step() {
        for flag in ["--mode", "-p", "--print", "--model=x", "--"] {
            let agy = Agy::new("unknown-flag").sign_in();
            let output = agy.session("[{print: RAN}]", &[flag], "");
            assert_refused(&output, &format!("unknown flag: {flag}"));
            assert_eq!(stdout(&output), "");
        }
    }

    #[test]
    fn a_repeated_flag_is_refused_and_runs_no_step() {
        let with_values = [
            "--script",
            "--model",
            "--settings",
            "--add-dir",
            "--conversation",
            "-i",
        ];
        for flag in with_values {
            let agy = Agy::new("repeated").sign_in();
            let twice = [flag, "x", flag, "x"];
            let flags = if ["--script", "--settings", "--add-dir"].contains(&flag) {
                &twice[..2]
            } else {
                &twice[..]
            };
            let output = agy.session("[{print: RAN}]", flags, "");
            assert_refused(&output, &format!("{flag} is given twice"));
            assert_eq!(stdout(&output), "");
        }
        let agy = Agy::new("repeated").sign_in();
        let output = agy.session("[{print: RAN}]", &["--no-server"], "");
        assert_refused(&output, "--no-server is given twice");
        let twice = [SKIP_PERMISSIONS, SKIP_PERMISSIONS];
        let output = agy.session("[{print: RAN}]", &twice, "");
        assert_refused(&output, &format!("{SKIP_PERMISSIONS} is given twice"));
    }

    #[test]
    fn a_flag_with_no_value_is_refused_and_only_the_message_may_start_with_a_dash() {
        for flag in ["--model", "--conversation", "-i"] {
            let agy = Agy::new("no-value").sign_in();
            let output = agy.session("[{print: RAN}]", &[flag], "");
            assert_refused(&output, &format!("{flag} needs a value"));
        }
        let agy = Agy::new("dash-value").sign_in();
        let output = agy.session("[{print: RAN}]", &["--model", "-i", "hi"], "");
        assert_refused(&output, "--model needs a value");
        let output = agy.session("[wait_prompt, cancel]", &["-i", "- a list item"], "");
        assert_ok(&output);
        assert!(stdout(&output).contains("PROMPT=\"- a list item\""));
    }

    #[test]
    fn a_word_or_a_flag_a_command_does_not_take_is_an_unknown_command() {
        let agy = Agy::new("unknown-command").sign_in();
        for args in [
            &["resume"][..],
            &["login"],
            &["login", "--status", "--no-server"],
            &["login", "--status", SKIP_PERMISSIONS],
            &["login", "--status", "--conversation", "x"],
            &["models", "-i", "x"],
            &["models", "--status"],
            &["models", "extra"],
            &["--version", "--add-dir", "x"],
            &["--version", "models"],
            &["--status"],
        ] {
            let output = agy.output(args, "");
            assert_refused(&output, &format!("unknown command: agy {}", args.join(" ")));
        }
    }

    #[test]
    fn a_session_needs_a_script_of_known_keys_and_steps() {
        let agy = Agy::new("script").sign_in();
        assert_refused(&agy.output(&["--no-server"], ""), "--script is required");
        for script in [
            "[first_prompt]",
            "{steps: [], login: {}}",
            "[{at_once: [cancel]}]",
        ] {
            let output = agy.session(script, &[], "");
            assert_eq!(output.status.code(), Some(2), "{script}");
            assert!(stderr(&output).contains("cannot parse"), "{script}");
        }
    }
}

mod recorded_session {
    use super::*;

    const SCRIPT: &str = "
- wait_prompt
- approval: touch l.txt
- question: {question: 'Do you prefer red or blue?', options: [Red, Blue]}
- stop: {last_assistant_message: PROBE-DONE}
";

    fn page_payload(heading: &str) -> Value {
        let (_, after) = PAGE
            .split_once(&format!("\n### {heading}\n"))
            .unwrap_or_else(|| panic!("the page has no {heading}"));
        let (_, after) = after.split_once("```json\n").unwrap();
        let (payload, _) = after.split_once("\n```").unwrap();
        serde_json::from_str(payload).unwrap()
    }

    fn heading(event: &str) -> String {
        match event.split_once(' ') {
            Some((event, tool)) => format!("`{event}`, `{tool}`"),
            None => format!("`{event}`"),
        }
    }

    fn with_places_of(agy: &Agy, recorded: &Value) -> Value {
        let id = recorded["conversationId"]
            .as_str()
            .or(recorded["conversation_id"].as_str())
            .unwrap();
        let text = recorded
            .to_string()
            .replace(id, ID)
            .replace("/private/tmp/agyprobe", "/tmp/agyprobe")
            .replace("/tmp/agyprobe", &agy.root.to_string_lossy());
        serde_json::from_str(&text).unwrap()
    }

    fn without_chance(mut payload: Value) -> Value {
        for (pointer, start) in [("/toolCall/id", "call_"), ("/result", "Duration: ")] {
            if let Some(value) = payload.pointer_mut(pointer) {
                let text = value.as_str().unwrap();
                if let Some(rest) = text.strip_prefix(start) {
                    let digits = rest.chars().take_while(char::is_ascii_digit).count();
                    assert_ne!(digits, 0, "{text}");
                    *value = format!("{start}N{}", &rest[digits..]).into();
                }
            }
        }
        for free in ["/toolCall/args/toolSummary", "/conversation_title"] {
            if let Some(value) = payload.pointer_mut(free) {
                assert_ne!(value.as_str().unwrap(), "");
                *value = "<free>".into();
            }
        }
        for personal in ["email", "plan_tier", "quota"] {
            if let Some(value) = payload.get_mut(personal) {
                assert!(!value.is_null());
                *value = "<removed>".into();
            }
        }
        payload
    }

    #[test]
    fn the_events_and_the_approval_status_are_the_ones_on_the_contract_page() {
        let agy = Agy::new("recorded").sign_in();
        let flags = ["--model", "gemini-4-neon-low", "--conversation", ID];
        let flags = [&flags[..], &["-i", RECORDED_PROMPT]].concat();
        assert_ok(&agy.session(SCRIPT, &flags, "y\nRed\n"));

        assert_eq!(
            agy.names(),
            [
                "status working",
                "SessionStart",
                "PreInvocation",
                "PreToolUse run_command",
                "status tool_use pending=true",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "PreToolUse ask_question",
                "status tool_use",
                "PostToolUse ask_question",
                "status working",
                "PostInvocation",
                "Stop",
                "status idle",
            ]
        );
        let payloads = agy.payloads();
        let hooks: Vec<&Value> = payloads
            .iter()
            .filter(|payload| payload.get("hookEventName").is_some())
            .collect();
        assert_eq!(hooks.len(), 8);
        for payload in hooks {
            let recorded = page_payload(&heading(&name(payload)));
            assert_eq!(
                without_chance(payload.clone()),
                without_chance(with_places_of(&agy, &recorded)),
                "{}",
                name(payload)
            );
        }
        let recorded = page_payload("The status line's input at an approval prompt");
        assert_eq!(
            without_chance(agy.only("status tool_use pending=true")),
            without_chance(with_places_of(&agy, &recorded))
        );
    }

    fn fields(payload: &Value) -> Vec<String> {
        let mut fields = Vec::new();
        for place in ["", "/toolCall", "/toolCall/args"] {
            if let Some(Value::Object(object)) = payload.pointer(place) {
                fields.extend(object.keys().map(|key| format!("{place}/{key}")));
            }
        }
        for key in [
            "hookEventName",
            "error",
            "terminationReason",
            "fullyIdle",
            "continuationActive",
        ] {
            fields.push(format!("{key}={}", payload[key]));
        }
        fields.retain(|field| field != "/tool_confirmation_pending");
        fields.sort();
        fields
    }

    #[test]
    fn one_session_through_each_kind_of_step_has_the_fields_of_the_contract_page() {
        let agy = Agy::new("each-step");
        let script = "
- sign_in
- wait_prompt
- approval: touch l.txt
- question: {question: 'Do you prefer red or blue?', options: [Red, Blue]}
- at_once: [approval: first, run: second]
- wait_line: go
- stop: {last_assistant_message: PROBE-DONE}
- wait_prompt
- run: ls
- cancel
- wait_prompt
";
        let input = "hello\ny\nRed\ny\ngo on\nagain\n/exit\n";
        assert_ok(&agy.session(script, &[], input));

        assert_eq!(
            agy.names(),
            [
                "SessionStart",
                "status idle",
                "status working",
                "PreInvocation",
                "PreToolUse run_command",
                "status tool_use pending=true",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "PreToolUse ask_question",
                "status tool_use",
                "PostToolUse ask_question",
                "status working",
                "PreToolUse run_command",
                "PreToolUse run_command",
                "status tool_use pending=true",
                "PostToolUse run_command",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "PostInvocation",
                "Stop",
                "status idle",
                "status working",
                "PreInvocation",
                "PreToolUse run_command",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "status idle",
            ]
        );
        for payload in agy.payloads() {
            let name = name(&payload);
            let recorded = if name.starts_with("status ") {
                page_payload("The status line's input at an approval prompt")
            } else {
                page_payload(&heading(&name))
            };
            assert_eq!(fields(&payload), fields(&recorded), "{name}");
        }
    }

    #[test]
    fn a_tool_has_one_call_id_before_and_after_and_no_other_tool_has_it() {
        let agy = Agy::new("call-ids").sign_in();
        assert_ok(&agy.session(SCRIPT, &["-i", "go"], "y\nRed\n"));
        let id = |event: &str| agy.only(event)["toolCall"]["id"].clone();
        assert_eq!(id("PreToolUse run_command"), id("PostToolUse run_command"));
        assert_eq!(
            id("PreToolUse ask_question"),
            id("PostToolUse ask_question")
        );
        assert_ne!(id("PreToolUse run_command"), id("PreToolUse ask_question"));
    }

    #[test]
    fn every_status_names_the_person_so_that_a_leak_shows() {
        let agy = Agy::new("canary").sign_in();
        assert_ok(&agy.session(SCRIPT, &["-i", "go"], "y\nRed\n"));
        let mut statuses = 0;
        for payload in agy.payloads() {
            let personal = [
                ("email", "person@example.com"),
                ("plan_tier", "fake-plan-tier"),
                ("quota", "fake-quota"),
            ];
            if payload.get("agent_state").is_some() {
                statuses += 1;
                for (key, value) in personal {
                    assert_eq!(payload[key], value);
                }
            } else {
                for (_, value) in personal {
                    assert!(!payload.to_string().contains(value));
                }
            }
        }
        assert_eq!(statuses, 7);
    }
}

mod steps {
    use super::*;

    #[test]
    fn an_approval_is_pending_until_the_person_answers_it() {
        let agy = Agy::new("approval").sign_in();
        let script = agy.script("[wait_prompt, approval: ls, cancel]");
        let settings = agy.text("settings.json");
        let folder = agy.text("A");
        let mut child = Command::new(AGENT)
            .args(["agy", "--script", &script, "--settings", &settings])
            .args(["--add-dir", &folder, "-i", "go"])
            .env("HOME", agy.path("h"))
            .current_dir(agy.path("ws"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pending = agy.path("seen/4");
        let deadline = Instant::now() + WAIT;
        while !std::fs::read(&pending).is_ok_and(|text| !text.is_empty()) {
            assert!(Instant::now() < deadline, "no pending status");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(400));
        let waiting = agy.names();
        child.stdin.as_mut().unwrap().write_all(b"y\n").unwrap();
        wait(&mut child, "approval");
        assert_eq!(waiting.last().unwrap(), "status tool_use pending=true");
        assert_eq!(waiting.len(), 5);
        assert_eq!(
            agy.names()[5..],
            [
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "status idle"
            ]
        );
    }

    #[test]
    fn a_question_carries_its_options_and_then_the_persons_answer() {
        let agy = Agy::new("question").sign_in();
        let script = "[wait_prompt, question: {question: Tabs?, options: [Yes, No]}, cancel]";
        let output = agy.session(script, &["-i", "go"], "No, spaces\n");
        assert_ok(&output);
        assert!(stdout(&output).contains("Tabs?"), "{}", stdout(&output));
        let asked = &agy.only("PreToolUse ask_question")["toolCall"]["args"]["questions"][0];
        assert_eq!(asked["question"], "Tabs?");
        assert_eq!(asked["options"], json!(["Yes", "No"]));
        let result = agy.only("PostToolUse ask_question")["result"].clone();
        assert!(result.as_str().unwrap().ends_with("s\nA1: No, spaces"));
    }

    #[test]
    fn a_cancelled_turn_goes_idle_with_no_stop() {
        let agy = Agy::new("cancel").sign_in();
        assert_ok(&agy.session("[wait_prompt, run: ls, cancel]", &["-i", "go"], ""));
        assert_eq!(
            agy.names(),
            [
                "status working",
                "SessionStart",
                "PreInvocation",
                "PreToolUse run_command",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "status idle",
            ]
        );
    }

    #[test]
    fn an_approval_runs_its_tool_on_a_yes_and_on_nothing_else() {
        let ran = |name: &str, typed: &str| {
            let agy = Agy::new(name).sign_in();
            let script = "[wait_prompt, approval: ls, cancel]";
            let output = agy.session(script, &["-i", "go"], &format!("{typed}\n"));
            let names = agy.names();
            assert!(names.contains(&"PreToolUse run_command".to_string()));
            let ended = names.iter().any(|name| name.starts_with("PostToolUse"));
            (output, ended)
        };
        std::thread::scope(|scope| {
            for (at, yes) in ["y", "Y", "yes", " Yes "].into_iter().enumerate() {
                scope.spawn(move || {
                    let (output, ended) = ran(&format!("yes-{at}"), yes);
                    assert_ok(&output);
                    assert!(ended, "{yes:?}");
                });
            }
            for (at, no) in ["", "n", "no", "yes but wait"].into_iter().enumerate() {
                scope.spawn(move || {
                    let (output, ended) = ran(&format!("no-{at}"), no);
                    assert_refused(&output, "the approval was not answered with y or yes");
                    assert!(!ended, "{no:?}");
                });
            }
        });
    }

    #[test]
    fn tools_at_once_are_all_open_before_the_first_ends_and_pend_until_the_last_approval() {
        let agy = Agy::new("at-once").sign_in();
        let script = "
- wait_prompt
- at_once: [approval: first, run: second, approval: third]
- cancel
";
        assert_ok(&agy.session(script, &["-i", "go"], "y\ny\n"));
        assert_eq!(
            agy.names()[3..],
            [
                "PreToolUse run_command",
                "PreToolUse run_command",
                "PreToolUse run_command",
                "status tool_use pending=true",
                "PostToolUse run_command",
                "status tool_use pending=true",
                "PostToolUse run_command",
                "status tool_use",
                "PostToolUse run_command",
                "status working",
                "status idle",
            ]
        );
        let tools = |event: &str| -> Vec<(String, u64)> {
            agy.payloads()
                .iter()
                .filter(|payload| payload["hookEventName"] == event)
                .map(|payload| {
                    let command = payload["toolCall"]["args"]["CommandLine"].as_str();
                    (
                        command.unwrap().to_string(),
                        payload["stepIdx"].as_u64().unwrap(),
                    )
                })
                .collect()
        };
        let tool = |command: &str, step| (command.to_string(), step);
        assert_eq!(
            tools("PreToolUse"),
            [tool("first", 2), tool("second", 3), tool("third", 4)]
        );
        assert_eq!(
            tools("PostToolUse"),
            [tool("second", 3), tool("first", 2), tool("third", 4)]
        );
    }

    #[test]
    fn a_start_with_no_message_is_idle_until_the_person_types_one() {
        let agy = Agy::new("typed").sign_in();
        let script = "
- wait_prompt
- stop: {last_assistant_message: one}
- wait_prompt
- stop: {last_assistant_message: two}
- wait_prompt
- print: NOT-REACHED
";
        let output = agy.session(script, &[], "\nhello\nagain\n/exit\n");
        assert_ok(&output);
        assert!(!stdout(&output).contains("NOT-REACHED"));
        let turn = [
            "status working",
            "PreInvocation",
            "PostInvocation",
            "Stop",
            "status idle",
        ];
        assert_eq!(
            agy.names(),
            [&["SessionStart", "status idle"][..], &turn, &turn].concat()
        );
        let inputs: Vec<Value> = agy
            .payloads()
            .iter()
            .filter(|payload| ["SessionStart", "PreInvocation"].contains(&name(payload).as_str()))
            .map(|payload| payload["lastUserInput"].clone())
            .collect();
        assert_eq!(inputs, ["", "hello", "again"]);
        let counters = |event: &str, key: &str| -> Vec<Value> {
            agy.payloads()
                .iter()
                .filter(|payload| name(payload) == event)
                .map(|payload| payload[key].clone())
                .collect()
        };
        assert_eq!(counters("PreInvocation", "invocationNum"), [0, 1]);
        assert_eq!(counters("PreInvocation", "initialNumSteps"), [1, 3]);
        assert_eq!(counters("Stop", "executionNum"), [0, 1]);
    }

    #[test]
    fn a_wait_for_the_persons_next_line_sends_nothing() {
        let agy = Agy::new("wait-line").sign_in();
        let script = "[wait_line: go, print: AFTER, print_env: HOME, sleep_ms: 1, exit: 7]";
        let output = agy.session(script, &[], "not yet\ngo on\nunread\n");
        assert_eq!(output.status.code(), Some(7), "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            format!(
                "LINE=\"not yet\"\nLINE=\"go on\"\nAFTER\nHOME={}\n",
                agy.text("h")
            )
        );
        assert_eq!(agy.names(), [""; 0]);
    }

    #[test]
    fn a_status_starts_at_least_300_ms_after_the_command_before_it() {
        let agy = Agy::new("spacing").sign_in();
        let script = "
- wait_prompt
- sleep_ms: 300
- run: ls
- sleep_ms: 300
- stop: {last_assistant_message: done}
";
        let started = Instant::now();
        assert_ok(&agy.session(script, &["-i", "go"], ""));
        let took = started.elapsed();
        let names = agy.names();
        let spaced = names[1..].iter().filter(|name| name.starts_with("status "));
        assert_eq!(spaced.count(), 3, "{names:?}");
        assert!(took >= Duration::from_millis((3 + 2) * 300), "{took:?}");
    }

    #[test]
    fn a_status_with_no_hook_before_it_is_spaced_from_the_status_before_it() {
        let agy = Agy::new("status-spacing").sign_in();
        agy.write_hooks(&json!({}));
        let started = Instant::now();
        assert_ok(&agy.session("[wait_prompt, run: ls, cancel]", &["-i", "go"], ""));
        let took = started.elapsed();
        let states = ["working", "tool_use", "working", "idle"];
        assert_eq!(agy.names(), states.map(|state| format!("status {state}")));
        assert!(took >= Duration::from_millis(3 * 300), "{took:?}");
    }

    #[test]
    fn input_that_ends_at_a_typed_prompt_is_an_error_and_not_a_clean_exit() {
        let agy = Agy::new("prompt-end").sign_in();
        let script = agy.script("[wait_prompt]");
        let output = Command::new(AGENT)
            .args(["agy", "--script", &script])
            .env("HOME", agy.path("h"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_refused(&output, "the input ended at a prompt");
    }

    #[test]
    fn a_step_out_of_place_is_an_error() {
        for (script, why) in [
            ("[run: ls]", "run needs a turn"),
            ("[approval: ls]", "approval needs a turn"),
            (
                "[question: {question: q, options: []}]",
                "question needs a turn",
            ),
            ("[at_once: [run: ls]]", "at_once needs a turn"),
            ("[stop: {last_assistant_message: x}]", "stop needs a turn"),
            ("[cancel]", "cancel needs a turn"),
            ("[wait_prompt, wait_prompt]", "wait_prompt inside a turn"),
            (
                "[wait_prompt, approval: ls]",
                "the input ended at an approval",
            ),
            (
                "[wait_prompt, question: {question: q, options: []}]",
                "the input ended at a question",
            ),
        ] {
            let agy = Agy::new("out-of-place").sign_in();
            let script = agy.script(script);
            let output = Command::new(AGENT)
                .args(["agy", "--script", &script, "-i", "go"])
                .env("HOME", agy.path("h"))
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert_refused(&output, why);
        }
    }
}

mod terminal {
    use super::*;
    use nix::sys::termios::{self, LocalFlags};
    use std::fs::File;
    use std::io::Read as _;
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
    fn a_long_paste_an_answer_and_a_line_are_read_whole_and_not_echoed() {
        let agy = Agy::new("terminal").sign_in();
        let script = agy.script(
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
        let settings = agy.text("settings.json");
        let folder = agy.text("A");
        let (mut screen, mut child) = Screen::start(
            Command::new(AGENT)
                .args(["agy", "--script", &script, "--settings", &settings])
                .args(["--add-dir", &folder])
                .env("HOME", agy.path("h"))
                .current_dir(agy.path("ws")),
        );
        let long = "pasted words ".repeat(400);
        let pasted = format!("{long}\n\nsecond paragraph");

        screen.until("\x1b[?2004h");
        screen.type_when_raw(&format!("\x1b[200~{pasted}\x1b[201~\r"));
        screen.until("Allow this command? ls");
        screen.type_when_raw("yes\r");
        screen.until("Which? [Red / Blue]");
        screen.type_when_raw("typed-answer\r");
        screen.until("NEXT-LINE");
        screen.type_when_raw("typed-line\r");
        screen.until("THE-END");
        wait(&mut child, "on a terminal");

        let text = screen.text();
        let prompt = format!("PROMPT={}", Value::from(pasted.as_str()));
        let shown: Vec<&str> = text.lines().map(|line| line.trim_end()).collect();
        assert_eq!(
            shown,
            [
                "\x1b[?2004h",
                &prompt,
                "Allow this command? ls",
                "Which? [Red / Blue]",
                "done",
                "NEXT-LINE",
                "LINE=\"typed-line\"",
                "THE-END",
            ]
        );
        let answered = agy.only("PostToolUse ask_question")["result"].clone();
        assert!(answered.as_str().unwrap().ends_with("A1: typed-answer"));
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}

mod files {
    use super::*;

    #[test]
    fn the_last_transcript_line_is_the_turns_answer_when_stop_runs() {
        let agy = Agy::new("transcript").sign_in();
        let copy = agy.text("at-stop");
        let transcript = agy.text(&format!(
            "h/.gemini/antigravity-cli/brain/{ID}/.system_generated/logs/transcript_full.jsonl"
        ));
        agy.write_hooks(&json!({"foundry": {"Stop": [{
            "type": "command",
            "command": format!("tail -n 1 '{transcript}' >> '{copy}'")
        }]}}));
        let script = "
- wait_prompt
- run: ls
- stop: {last_assistant_message: \"first\\nanswer\"}
- wait_prompt
- stop: {last_assistant_message: second answer}
";
        let output = agy.session(script, &["--conversation", ID, "-i", "go"], "more\n");
        assert_ok(&output);
        assert!(stdout(&output).contains("second answer"));
        let answer = |content: &str| {
            json!({
                "type": "PLANNER_RESPONSE", "source": "MODEL", "status": "DONE", "content": content
            })
        };
        assert_eq!(
            lines(&agy.path("at-stop")),
            [answer("first\nanswer"), answer("second answer")]
        );
        let kinds: Vec<Value> = agy
            .transcript(ID)
            .iter()
            .map(|line| line["type"].clone())
            .collect();
        assert_eq!(
            kinds,
            [
                "USER_INPUT",
                "PLANNER_RESPONSE",
                "PLANNER_RESPONSE",
                "USER_INPUT",
                "PLANNER_RESPONSE"
            ]
        );
    }

    #[test]
    fn a_resumed_conversation_keeps_its_id_and_its_transcript_and_a_new_one_gets_its_own() {
        let agy = Agy::new("resume").sign_in();
        let script = "[wait_prompt, stop: {last_assistant_message: done}]";
        assert_ok(&agy.session(script, &["-i", "go"], ""));
        let first = agy.only("Stop")["conversationId"].clone();
        let first = first.as_str().unwrap();
        assert_eq!(first.len(), 36);
        assert_ok(&agy.session(script, &["--conversation", first, "-i", "on"], ""));
        let resumed = agy.payloads();
        for payload in &resumed {
            let keys = match payload.get("hookEventName") {
                Some(_) => ["conversationId", "rootConversationId"],
                None => ["conversation_id", "session_id"],
            };
            for key in keys {
                assert_eq!(payload[key], first);
            }
        }
        assert_eq!(agy.transcript(first).len(), 4);
        assert_ok(&agy.session(script, &["-i", "go"], ""));
        let last = agy.payloads().pop().unwrap();
        assert_ne!(last["conversation_id"], first);
    }

    #[test]
    fn a_turned_off_status_line_and_a_folder_with_no_hooks_run_nothing() {
        let agy = Agy::new("off").sign_in();
        agy.write_settings(&json!({
            "type": "command", "command": agy.record(), "enabled": false
        }));
        std::fs::remove_file(agy.path("A/.agents/hooks.json")).unwrap();
        let script = "[wait_prompt, stop: {last_assistant_message: done}]";
        assert_ok(&agy.session(script, &["-i", "go"], ""));
        assert_eq!(agy.names(), [""; 0]);
    }

    #[test]
    fn a_tool_hook_runs_only_for_the_tool_its_matcher_names() {
        let agy = Agy::new("matcher").sign_in();
        let hooks = json!([{"type": "command", "command": agy.record()}]);
        agy.write_settings(&json!({}));
        agy.write_hooks(&json!({"foundry": {
            "PreToolUse": [{"matcher": "ask_question", "hooks": hooks}],
            "PostToolUse": [{"matcher": "run_command", "hooks": hooks}],
        }}));
        let script = "
- wait_prompt
- run: ls
- question: {question: q, options: [a]}
- cancel
";
        assert_ok(&agy.session(script, &["-i", "go"], "a\n"));
        assert_eq!(
            agy.names(),
            ["PostToolUse run_command", "PreToolUse ask_question"]
        );
    }

    #[test]
    fn settings_or_hooks_that_cannot_be_read_are_an_error() {
        let agy = Agy::new("bad-files").sign_in();
        std::fs::write(agy.path("A/.agents/hooks.json"), "{").unwrap();
        let output = agy.session("[{print: RAN}]", &[], "");
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output).contains("hooks.json"),
            "{}",
            stderr(&output)
        );
        std::fs::remove_file(agy.path("settings.json")).unwrap();
        let output = agy.session("[{print: RAN}]", &[], "");
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output).contains("settings.json"),
            "{}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "");
    }

    #[test]
    fn a_command_that_fails_is_reported_and_the_script_carries_on() {
        let agy = Agy::new("failing").sign_in();
        agy.write_settings(&json!({"type": "command", "command": "exit 3"}));
        agy.write_hooks(&json!({"foundry": {
            "Stop": [{"type": "command", "command": "exit 4"}]
        }}));
        let script = "[wait_prompt, stop: {last_assistant_message: done}, exit: 5]";
        let output = agy.session(script, &["-i", "go"], "");
        assert_eq!(output.status.code(), Some(5));
        let reported = stderr(&output);
        assert!(reported.contains("status line: "), "{reported}");
        assert!(reported.contains("hook Stop: "), "{reported}");
    }
}

mod account {
    use super::*;

    #[test]
    fn login_status_exits_by_the_state_a_test_sets() {
        let agy = Agy::new("status");
        let output = agy.output(&["login", "--status"], "");
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        let agy = agy.sign_in();
        let output = agy.output(&["login", "--status"], "");
        assert_ok(&output);
        assert!(stdout(&output).contains("person@example.com"));
        std::fs::write(agy.state_file(), "{\"loggedIn\": false}").unwrap();
        let output = agy.output(&["login", "--status"], "");
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    }

    #[test]
    fn a_signed_out_start_signs_in_when_its_script_says_so_and_ends_at_exit() {
        let agy = Agy::new("sign-in");
        let script = agy.script("[wait_line: code, sign_in, wait_prompt, print: NOT-REACHED]");
        let settings = agy.text("settings.json");
        let args = ["--script", &script, "--no-server", "--settings", &settings];
        let output = agy.output(&args, "code 123\n/exit\n");
        assert_ok(&output);
        assert!(!stdout(&output).contains("NOT-REACHED"));
        let status = agy.output(&["login", "--status"], "");
        assert_eq!(status.status.code(), Some(0));
    }

    #[test]
    fn a_signed_out_start_takes_no_message_and_can_still_end_at_exit() {
        let agy = Agy::new("signed-out");
        let output = agy.session("[wait_prompt, cancel]", &["-i", "go"], "");
        assert_refused(&output, "a turn needs a signed-in account");
        let output = agy.session("[wait_prompt, cancel]", &[], "/exit\n");
        assert_ok(&output);
        assert_eq!(agy.names(), [""; 0]);
        let status = agy.output(&["login", "--status"], "");
        assert_eq!(status.status.code(), Some(1));
    }

    #[test]
    fn models_are_an_id_a_tab_and_a_name() {
        let agy = Agy::new("models").sign_in();
        let output = agy.output(&["models"], "");
        assert_ok(&output);
        assert!(
            stdout(&output)
                .lines()
                .any(|line| line == "gemini-4-neon-low\tGemini Neon (Low)")
        );
        for line in stdout(&output).lines() {
            assert_eq!(line.split('\t').count(), 2, "{line}");
        }
        let script = agy.script("{models: {z-high: Zed (High), a-low: Ay (Low)}}");
        let output = agy.output(&["--script", &script, "models"], "");
        assert_ok(&output);
        assert_eq!(stdout(&output), "z-high\tZed (High)\na-low\tAy (Low)\n");
    }

    #[test]
    fn a_session_shows_the_name_and_effort_of_its_model() {
        let agy = Agy::new("model").sign_in();
        let script = "{models: {z-high: Zed (High)}, steps: [wait_prompt, cancel]}";
        assert_ok(&agy.session(script, &["--model", "z-high", "-i", "go"], ""));
        assert_eq!(agy.only("PreInvocation")["modelName"], "z-high");
        assert_eq!(
            agy.only("status working")["model"],
            json!({"id": "z-high", "display_name": "Zed (High)", "effort": "high"})
        );
    }

    #[test]
    fn version_is_the_recorded_one_or_the_one_a_test_sets() {
        let agy = Agy::new("version");
        let output = agy.output(&["--version"], "");
        assert_ok(&output);
        assert_eq!(stdout(&output), "1.6.4\n");
        let script = agy.script("{version: 1.6.0}");
        let output = agy.output(&["--script", &script, "--version"], "");
        assert_ok(&output);
        assert_eq!(stdout(&output), "1.6.0\n");
    }
}
