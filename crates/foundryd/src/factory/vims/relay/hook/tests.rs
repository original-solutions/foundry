use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use foundry_proto::ids::{MachineId, SessionId};
use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::factory::text::for_comment;
use crate::factory::vims::Exec;
use crate::factory::vims::relay::scripts::{self, Caller, Kind, Owner};
use crate::sessions::claude;
use crate::sessions::result_line::{
    self, NEEDS_INFO_LINE, STUCK_LINE, SessionResult, split_last_line,
};
use crate::sessions::state::Hook;

const REPO: &str = "acme/widgets";
const KEY: &str = "sk9aB3dE5fG7hJ9kL1mN3pQ5rS7";
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const LONG_REPO: &str = "widgets-service-2024-api-v2";

const FIXTURES: [&str; 15] = [
    "notification_idle_prompt",
    "permission_request_bash",
    "post_tool_use_agent",
    "post_tool_use_bash",
    "pre_tool_use_agent",
    "pre_tool_use_bash",
    "session_end",
    "session_start",
    "stop",
    "stop_background_shell_running",
    "stop_result_line",
    "subagent_stop",
    "user_prompt_submit",
    "user_prompt_submit_task_notification_agent",
    "user_prompt_submit_task_notification_shell",
];

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/fixtures/vims/hooks")
        .join(format!("{name}.json"));
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn with(name: &str, key: &str, value: Value) -> Value {
    let mut event = fixture(name);
    event[key] = value;
    event
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn piped(mut command: Command, stdin: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

const HIDE_TEXT: &str = concat!(
    hider!(),
    r#"
import sys

text = sys.stdin.buffer.read().decode("utf-8")
sys.stdout.buffer.write(hide(text, sys.argv[1]).encode("utf-8"))
"#
);

fn python(program: &str, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let mut command = Command::new("python3");
    command.args(["-I", "-c", program]).args(args);
    let out = piped(command, stdin);
    assert!(out.status.success(), "{}", text(&out));
    out.stdout
}

fn hide(text: &str, repo: &str) -> String {
    String::from_utf8(python(HIDE_TEXT, &[repo], text.as_bytes())).unwrap()
}

fn samples() -> Vec<String> {
    let sha256 = "0123456789abcdef".repeat(4);
    vec![
        format!("the key is {KEY}, from .env"),
        format!("Opened https://github.com/o/r/pull/123 for {KEY}."),
        format!("https://github.com/o/r/pull/1/commits/{SHA} and {SHA}"),
        format!("https://github.com/o/r/pull/12/files/{SHA}..{SHA}"),
        format!("https://github.com/o/r/pull/12/files#diff-{sha256}L3-R20."),
        "https://github.com/o/r/pull/123#pullrequestreview-12345678901234".into(),
        "https://github.com/o/r/pull/123#discussion_r1234567890123!".into(),
        format!("https://github.com/o/r/pull/123#{KEY}"),
        format!("https://github.com/o/r/pull/123?token={KEY}"),
        format!("https://github.com/acme/{LONG_REPO}/pull/7"),
        format!("https://github.com/o/r/compare/{SHA}...main"),
        format!("HTTPS://GitHub.com/o/r/commit/{SHA}.patch"),
        format!("https://github.com/o/r/blob/{SHA}/a.rs#L12"),
        format!("https://github.com/o/r/tree/{KEY}/docs"),
        format!("https://user:{KEY}@github.com/o/r/pull/1"),
        "https://user:short-pass@example.com/x".into(),
        "https://user:pw\u{1c}more@host/x".into(),
        "https://bob:hunter2\u{1f}@github.com/o/r".into(),
        format!("http\u{17f}://github.com/o/r/commit/{SHA}"),
        "git clone https://x-access-token:abc@github.com/o/r.git".into(),
        format!("https://hooks.example.com/services/{KEY}"),
        format!("see {KEY}https://github.com/o/r/pull/1"),
        format!("https://github.com/o/r/pull/1{KEY}"),
        format!("(https://github.com/o/r/commit/{SHA}), \"{KEY}\""),
        format!("naïve {KEY}é https://github.com/o/r/pull/1\u{2028}{SHA}"),
        "a_b-c_d-e_f-g_h-i_j-k_l-m_n-1".into(),
        "at 24 ab1cd2ef3gh4ij5kl6mn7op8 and at 23 ab1cd2ef3gh4ij5kl6mn7op".into(),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1111111111111111111111111111".into(),
        "FACTORY-DONE: https://github.com/acme/widgets/pull/12 trailing".into(),
        "https://".into(),
        String::new(),
    ]
}

struct Journal {
    root: tempfile::TempDir,
    repo: String,
}

impl Journal {
    fn new() -> Self {
        Self::on(REPO)
    }

    fn on(repo: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("session")).unwrap();
        fs::create_dir(root.path().join("checkout")).unwrap();
        Self {
            root,
            repo: repo.to_owned(),
        }
    }

    fn folder(&self) -> String {
        self.root
            .path()
            .join("session")
            .to_string_lossy()
            .into_owned()
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("session").join(scripts::JOURNAL)
    }

    fn run(&self, command: &str, stdin: &[u8]) -> Output {
        let mut sh = Command::new("sh");
        sh.arg("-c")
            .arg(command)
            .current_dir(self.root.path().join("checkout"));
        piped(sh, stdin)
    }

    fn append_bytes(&self, stdin: &[u8]) -> Output {
        let out = self.run(&command(&self.folder(), &self.repo), stdin);
        assert!(out.status.success(), "{}", text(&out));
        assert!(out.stdout.is_empty(), "{}", text(&out));
        out
    }

    fn append(&self, event: &Value) -> Value {
        let before = self.lines().len();
        self.append_bytes(event.to_string().as_bytes());
        let lines = self.lines();
        assert_eq!(lines.len(), before + 1, "{}", self.raw());
        lines.last().unwrap().clone()
    }

    fn raw(&self) -> String {
        fs::read_to_string(self.path()).unwrap_or_default()
    }

    fn lines(&self) -> Vec<Value> {
        let raw = self.raw();
        assert!(raw.is_empty() || raw.ends_with('\n'), "{raw}");
        raw.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn read(line: &Value) -> JournalLine {
    let read: JournalLine = serde_json::from_value(line.clone()).unwrap();
    assert_eq!(&serde_json::to_value(&read).unwrap(), line);
    read
}

mod settings_files {
    use super::*;

    const CURL: &str = "/c/curl.conf";
    const POST: &str = "p=$(cat); n=0; while printf '%s' \"$p\" | curl -q -sS -m 5 -K '/c/curl.conf' -X POST --data-binary @- >/dev/null 2>&1; [ $? -eq 7 ] && [ $n -lt 10 ]; do n=$((n+1)); sleep 1; done; true";

    fn plain(command: &str) -> Value {
        let one = json!([{"hooks": [{"type": "command", "command": command}]}]);
        let tool = json!([{"matcher": "*", "hooks": [{"type": "command", "command": command}]}]);
        json!({
            "hooks": {
                "SessionStart": one,
                "UserPromptSubmit": one,
                "PreToolUse": tool,
                "PostToolUse": tool,
                "PostToolUseFailure": tool,
                "Notification": one,
                "Stop": one,
                "StopFailure": one,
                "SessionEnd": one,
            },
            "enableAllProjectMcpServers": true,
            "attribution": {"commit": "", "pr": "", "sessionUrl": false},
        })
    }

    fn refusal() -> String {
        json!({"hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": {"behavior": "deny", "message": claude::PERMISSION_REFUSED},
        }})
        .to_string()
    }

    fn factory(command: &str) -> Value {
        let mut settings = plain(command);
        settings["enableAllProjectMcpServers"] = json!(false);
        settings["skipDangerousModePermissionPrompt"] = json!(true);
        let refuse = format!("{command}; printf '%s' {}", claude::shell_quote(&refusal()));
        settings["hooks"]["PermissionRequest"] =
            json!([{"matcher": "*", "hooks": [{"type": "command", "command": refuse}]}]);
        settings
    }

    #[test]
    fn a_machine_session_s_settings_are_unchanged() {
        assert_eq!(claude::settings_json(Path::new(CURL)), plain(POST));
        let mut settings = claude::factory_settings_json(Path::new(CURL), None);
        let hooks = settings["hooks"].as_object_mut().unwrap();
        for event in ["PreToolUse", "PreSkillShellCommand"] {
            let check = hooks.remove(event).unwrap();
            assert_eq!(check[0]["hooks"][0]["onFailure"], "block", "{event}");
        }
        let mut wanted = factory(POST);
        wanted["hooks"]
            .as_object_mut()
            .unwrap()
            .remove("PreToolUse");
        assert_eq!(settings, wanted);
    }

    #[test]
    fn both_settings_files_are_built_around_any_hook_command() {
        let command = "echo any > /dev/null; true";
        assert_eq!(claude::settings_around(command), plain(command));
        assert_eq!(
            claude::factory_settings_around(command, None),
            factory(command)
        );
    }

    #[test]
    fn a_manual_session_s_settings_append_to_the_journal_and_hold_no_permission_flag() {
        let settings = settings(&Kind::Manual, "/root/.foundry/s", REPO);
        assert_eq!(settings, plain(&command("/root/.foundry/s", REPO)));
        assert_eq!(settings["enableAllProjectMcpServers"], json!(true));
        assert!(settings.get("skipDangerousModePermissionPrompt").is_none());
        assert!(settings["hooks"].get("PermissionRequest").is_none());
        assert_eq!(
            settings["attribution"],
            json!({"commit": "", "pr": "", "sessionUrl": false})
        );
    }

    #[test]
    fn a_factory_session_s_settings_append_to_the_journal_and_refuse_a_permission_request() {
        let kind = Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
            builder: String::new(),
        };
        let settings = settings(&kind, "/root/.foundry/s", REPO);
        assert_eq!(settings, factory(&command("/root/.foundry/s", REPO)));
        assert!(settings.get("sandbox").is_none());
        assert!(settings.get("permissions").is_none());
        assert_eq!(settings["skipDangerousModePermissionPrompt"], json!(true));
        assert_eq!(settings["enableAllProjectMcpServers"], json!(false));
        assert_eq!(
            settings["attribution"],
            json!({"commit": "", "pr": "", "sessionUrl": false})
        );
    }

    #[test]
    fn a_factory_session_s_permission_request_appends_its_line_hidden_then_prints_the_refusal() {
        let journal = Journal::new();
        let kind = Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
            builder: String::new(),
        };
        let settings = settings(&kind, &journal.folder(), REPO);
        let hook = settings["hooks"]["PermissionRequest"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let input = json!({
            "command": format!("curl -H 'Authorization: Bearer {KEY}' https://api.example.com"),
            "description": "Call the API",
        });
        let event = with("permission_request_bash", "tool_input", input);
        let out = journal.run(hook, event.to_string().as_bytes());
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(String::from_utf8(out.stdout).unwrap(), refusal());
        assert!(!journal.raw().contains(KEY), "{}", journal.raw());
        let line = read(&journal.lines()[0]);
        assert_eq!(line.hook_event_name, "PermissionRequest");
        assert_eq!(line.tool_name.as_deref(), Some("Bash"));
        assert_eq!(
            line.tool_input,
            Some(json!({
                "command": "curl -H 'Authorization: Bearer •••' https://api.example.com",
                "description": "Call the API",
            }))
        );
    }
}

mod append {
    use super::*;

    fn allowed(hook: &str) -> Vec<&'static str> {
        let mut keys = vec!["hook_event_name", "background_tasks"];
        keys.extend(match hook {
            "SessionStart" => vec!["session_id"],
            "SessionEnd" => vec!["reason"],
            "Notification" => vec!["notification_type", "message"],
            "Stop" => vec!["last_assistant_message"],
            "PermissionRequest" => vec!["tool_name", "tool_input"],
            "UserPromptSubmit" => vec!["marker", "task_notification"],
            _ => vec![],
        });
        keys
    }

    #[test]
    fn every_hook_fixture_is_one_line_with_only_the_fields_the_spec_lists() {
        let journal = Journal::new();
        for name in FIXTURES {
            let event = fixture(name);
            let line = journal.append(&event);
            let hook = event["hook_event_name"].as_str().unwrap();
            let keys = allowed(hook);
            for key in line.as_object().unwrap().keys() {
                assert!(keys.contains(&key.as_str()), "{name}: {key} in {line}");
            }
            assert_eq!(read(&line).hook_event_name, hook, "{name}");
            assert_eq!(
                Hook::from_payload(&line),
                Hook::from_payload(&event),
                "{name}: {line}"
            );
        }
        assert_eq!(journal.lines().len(), FIXTURES.len());
        assert!(!journal.raw().contains("transcript_path"));
        assert!(!journal.raw().contains("hookcap"));
    }

    #[test]
    fn a_failed_tool_is_one_line_and_one_a_person_interrupted_is_none() {
        let journal = Journal::new();
        let mut failure = json!({
            "hook_event_name": "PostToolUseFailure",
            "tool_name": "Bash",
            "tool_use_id": "toolu_1",
            "error": "Exit code 1\nno such file",
            "is_interrupt": false,
        });
        let line = journal.append(&failure);
        assert_eq!(line["hook_event_name"], "PostToolUseFailure", "{line}");
        assert!(!journal.raw().contains("no such file"), "{}", journal.raw());

        failure["is_interrupt"] = json!(true);
        journal.append_bytes(failure.to_string().as_bytes());
        assert_eq!(journal.lines().len(), 1, "{}", journal.raw());
    }

    #[test]
    fn a_line_keeps_each_background_task_s_kind_and_state_and_nothing_else() {
        let journal = Journal::new();
        let line = read(&journal.append(&fixture("stop_background_shell_running")));
        assert_eq!(
            line.background_tasks,
            Some(vec![BackgroundTask {
                kind: Some("shell".into()),
                status: Some("running".into()),
            }])
        );
        assert!(!journal.raw().contains("bg-done"), "{}", journal.raw());
    }

    #[test]
    fn a_stop_with_a_subagent_at_work_is_read_as_one_from_its_line() {
        let journal = Journal::new();
        let tasks = json!([
            {"id": "a1fb86d7b817d3a3f", "type": "subagent", "status": "running", "description": "Reply with hi"},
            {"id": "bt5c8fuom", "type": "shell", "status": "completed", "description": "Sleep", "command": "sleep 20"},
        ]);
        let event = with("stop", "background_tasks", tasks);
        let line = journal.append(&event);
        assert_eq!(
            Hook::from_payload(&line),
            Some(Hook::StopAwaitingBackground)
        );
        assert_eq!(
            read(&line).background_tasks,
            Some(vec![
                BackgroundTask {
                    kind: Some("subagent".into()),
                    status: Some("running".into()),
                },
                BackgroundTask {
                    kind: Some("shell".into()),
                    status: Some("completed".into()),
                },
            ])
        );
    }

    #[test]
    fn a_permission_prompt_notice_keeps_its_type_and_its_message_hidden() {
        let journal = Journal::new();
        let mut event = with(
            "notification_idle_prompt",
            "notification_type",
            json!("permission_prompt"),
        );
        event["message"] = json!(format!("Claude needs your permission to use {KEY}"));
        let line = journal.append(&event);
        assert_eq!(Hook::from_payload(&line), Some(Hook::Notification));
        let line = read(&line);
        assert_eq!(line.notification_type.as_deref(), Some("permission_prompt"));
        assert_eq!(
            line.message.as_deref(),
            Some("Claude needs your permission to use •••")
        );
    }

    #[test]
    fn session_start_s_line_holds_its_session_id_and_session_end_s_its_reason() {
        let journal = Journal::new();
        let start = read(&journal.append(&fixture("session_start")));
        assert_eq!(
            start.session_id.as_deref(),
            Some("1ccbc607-6ff8-4e68-87ab-ff2ce6d77a38")
        );
        let end = read(&journal.append(&fixture("session_end")));
        assert_eq!(end.reason.as_deref(), Some("prompt_input_exit"));
        assert_eq!(end.session_id, None);
        let resumed = read(&journal.append(&with("session_end", "reason", json!("resume"))));
        assert_eq!(resumed.reason.as_deref(), Some("resume"));
    }

    #[test]
    fn a_session_id_that_is_not_an_id_is_left_out() {
        let journal = Journal::new();
        let line = read(&journal.append(&with(
            "session_start",
            "session_id",
            json!(format!("{KEY} and more")),
        )));
        assert_eq!(line.session_id, None);
        assert!(!journal.raw().contains(KEY));
    }

    #[test]
    fn a_stop_s_message_is_written_with_its_secret_hidden_and_its_link_and_result_line_whole() {
        let journal = Journal::new();
        let message = format!(
            "Pushed with {KEY}.\nOpened https://github.com/acme/widgets/pull/12/commits/{SHA}\nFACTORY-DONE: https://github.com/acme/widgets/pull/12"
        );
        let line = read(&journal.append(&with("stop", "last_assistant_message", json!(message))));
        assert_eq!(
            line.last_assistant_message,
            Some(format!(
                "Pushed with •••.\nOpened https://github.com/acme/widgets/pull/12/commits/{SHA}\nFACTORY-DONE: https://github.com/acme/widgets/pull/12"
            ))
        );
        assert!(!journal.raw().contains(KEY));
    }

    #[test]
    fn a_fake_factory_done_line_is_hidden_like_any_other_line() {
        let journal = Journal::new();
        let message =
            format!("done\nFACTORY-DONE: https://example.com/acme/widgets/pull/12?t={KEY}");
        let line = read(&journal.append(&with("stop", "last_assistant_message", json!(message))));
        assert_eq!(
            line.last_assistant_message.as_deref(),
            Some("done\nFACTORY-DONE: https://example.com/acme/widgets/pull/12?t=•••")
        );
    }

    #[test]
    fn a_prompt_s_line_holds_its_marker_and_never_the_prompt_s_text() {
        let journal = Journal::new();
        let body = format!("{}/body-3", journal.folder());
        let prompt = format!("/factory-build acme/widgets#7 {body} with {KEY} in it");
        let line = journal.append(&with("user_prompt_submit", "prompt", json!(prompt)));
        assert_eq!(
            line,
            json!({"hook_event_name": "UserPromptSubmit", "marker": 3})
        );
        let read = read(&line);
        assert_eq!(read.marker, Some(3));
        assert!(!read.task_notification);
        for word in ["factory-build", "acme/widgets", "body-3", KEY, "with"] {
            assert!(!journal.raw().contains(word), "{word}: {}", journal.raw());
        }
    }

    #[test]
    fn the_reminder_s_marker_is_read_from_its_line() {
        let journal = Journal::new();
        let line = journal.append(&with(
            "user_prompt_submit",
            "prompt",
            json!("Your last message had no result line. End with one. [foundry message 12]"),
        ));
        assert_eq!(read(&line).marker, Some(12));
    }

    #[test]
    fn a_prompt_with_no_marker_carries_none() {
        let journal = Journal::new();
        let other = format!("Read /elsewhere/body-3 and {}/body-3x", journal.folder());
        for prompt in [
            json!("Run the tests, please."),
            json!(other),
            json!("[foundry message 0] [foundry message 99999999999] [foundry message x]"),
            json!("[foundry message 4294967296] [foundry message 05]"),
            json!(format!("{}/body-4294967296", journal.folder())),
            json!(7),
        ] {
            let line = journal.append(&with("user_prompt_submit", "prompt", prompt));
            assert_eq!(line, json!({"hook_event_name": "UserPromptSubmit"}));
        }
        let line = journal.append(&fixture("user_prompt_submit"));
        assert_eq!(read(&line).marker, None);
    }

    #[test]
    fn the_largest_marker_a_journal_line_holds_reads_back() {
        let journal = Journal::new();
        for prompt in [
            "[foundry message 4294967295]".to_owned(),
            format!("Read {}/body-4294967295", journal.folder()),
        ] {
            let line = journal.append(&with("user_prompt_submit", "prompt", json!(prompt)));
            assert_eq!(read(&line).marker, Some(u32::MAX), "{prompt}");
        }
    }

    #[test]
    fn the_last_marker_a_prompt_names_is_its_marker() {
        let journal = Journal::new();
        let prompt = format!("[foundry message 2] then Read {}/body-3", journal.folder());
        let line = journal.append(&with("user_prompt_submit", "prompt", json!(prompt)));
        assert_eq!(read(&line).marker, Some(3));
    }

    #[test]
    fn a_result_line_on_a_token_shaped_project_repo_comes_through_the_hook_whole() {
        let repo = format!("acme/{LONG_REPO}");
        let journal = Journal::on(&repo);
        let url = format!("https://github.com/{repo}/pull/12");
        let message = format!("Opened {url} with {KEY}\nFACTORY-DONE: {url}");
        let line = read(&journal.append(&with("stop", "last_assistant_message", json!(message))));
        assert_eq!(
            line.last_assistant_message,
            Some(format!(
                "Opened https://github.com/acme/•••/pull/12 with •••\nFACTORY-DONE: {url}"
            ))
        );
        let other = Journal::new();
        let line = read(&other.append(&with("stop", "last_assistant_message", json!(message))));
        assert!(
            !line.last_assistant_message.unwrap().contains(LONG_REPO),
            "{}",
            other.raw()
        );
    }

    #[test]
    fn a_permission_request_s_nested_input_and_its_keys_are_hidden() {
        let journal = Journal::new();
        let input = json!({
            "edits": [{"old_string": "x", "new_string": KEY}],
            "args": {"deep": [KEY, 7, true, null]},
            KEY: 1,
        });
        let line = read(&journal.append(&with("permission_request_bash", "tool_input", input)));
        assert_eq!(
            line.tool_input,
            Some(json!({
                "edits": [{"old_string": "x", "new_string": "•••"}],
                "args": {"deep": ["•••", 7, true, null]},
                "•••": 1,
            }))
        );
        assert!(!journal.raw().contains(KEY), "{}", journal.raw());
    }

    #[test]
    fn a_task_notification_prompt_that_quotes_a_marker_carries_none() {
        let journal = Journal::new();
        for name in [
            "user_prompt_submit_task_notification_agent",
            "user_prompt_submit_task_notification_shell",
        ] {
            let mut event = fixture(name);
            let quoted = format!(
                "{}\n<result>[foundry message 5] {}/body-5</result>",
                event["prompt"].as_str().unwrap(),
                journal.folder()
            );
            event["prompt"] = json!(quoted);
            let line = journal.append(&event);
            assert_eq!(
                line,
                json!({"hook_event_name": "UserPromptSubmit", "task_notification": true})
            );
            let read = read(&line);
            assert!(read.task_notification);
            assert_eq!(read.marker, None);
        }
    }

    #[test]
    fn a_line_appended_after_half_a_line_starts_on_a_line_of_its_own() {
        let journal = Journal::new();
        fs::write(journal.path(), "{\"hook_event_name\":\"Sto").unwrap();
        journal.append_bytes(fixture("stop").to_string().as_bytes());
        let raw = journal.raw();
        let mut lines = raw.lines();
        assert_eq!(lines.next(), Some("{\"hook_event_name\":\"Sto"));
        let line: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(line["hook_event_name"], "Stop");
        assert!(raw.ends_with('\n'));
    }

    #[test]
    fn appends_from_many_hooks_at_once_each_land_whole() {
        let journal = Journal::new();
        fs::write(journal.path(), "{\"hook_event_name\":\"Sto").unwrap();
        let message = format!("{}\n", "a line of the message ".repeat(4000));
        let event = with("stop", "last_assistant_message", json!(message));
        let hook = command(&journal.folder(), REPO);
        let children: Vec<_> = (0..16)
            .map(|_| {
                let mut child = Command::new("sh")
                    .arg("-c")
                    .arg(&hook)
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut stdin = child.stdin.take().unwrap();
                let bytes = event.to_string();
                std::thread::spawn(move || stdin.write_all(bytes.as_bytes()).unwrap());
                child
            })
            .collect();
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        let raw = journal.raw();
        let (half, rest) = raw.split_once('\n').unwrap();
        assert_eq!(half, "{\"hook_event_name\":\"Sto");
        assert!(rest.ends_with('\n'));
        let lines: Vec<Value> = rest
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 16);
        for line in lines {
            assert_eq!(
                read(&line).last_assistant_message.as_deref(),
                Some(&*message)
            );
        }
    }

    #[test]
    fn an_append_waits_for_the_journal_s_lock() {
        let journal = Journal::new();
        fs::write(journal.path(), "").unwrap();
        let mut holder = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import fcntl, sys\nf = open(sys.argv[1], 'a')\nfcntl.flock(f, fcntl.LOCK_EX)\nprint('held', flush=True)\nsys.stdin.read()\n",
            ])
            .arg(journal.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut held = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(holder.stdout.take().unwrap()),
            &mut held,
        )
        .unwrap();
        assert_eq!(held, "held\n");
        let mut hook = Command::new("sh")
            .arg("-c")
            .arg(command(&journal.folder(), REPO))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        hook.stdin
            .take()
            .unwrap()
            .write_all(fixture("stop").to_string().as_bytes())
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            hook.try_wait().unwrap().is_none(),
            "the append did not wait"
        );
        assert_eq!(journal.raw(), "");
        drop(holder.stdin.take());
        assert!(holder.wait().unwrap().success());
        assert!(hook.wait().unwrap().success());
        assert_eq!(journal.lines().len(), 1);
    }

    #[test]
    fn the_journal_is_private_to_its_user() {
        let journal = Journal::new();
        journal.append(&fixture("stop"));
        let mode = fs::metadata(journal.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }

    #[test]
    fn a_hook_input_that_is_not_an_event_writes_nothing_and_never_fails_the_hook() {
        let journal = Journal::new();
        for input in [&b"not json"[..], b"[1, 2]", b"{\"prompt\": \"x\"}", b""] {
            journal.append_bytes(input);
        }
        assert!(!journal.path().exists());
        let gone = command(&format!("{}/gone", journal.folder()), REPO);
        let out = journal.run(&gone, fixture("stop").to_string().as_bytes());
        assert!(out.status.success(), "{}", text(&out));
        assert!(out.stdout.is_empty());
    }

    #[test]
    fn a_message_with_half_a_character_is_still_a_line_json_reads() {
        let journal = Journal::new();
        let input = br#"{"hook_event_name": "Stop", "last_assistant_message": "a \ud800 b", "background_tasks": []}"#;
        journal.append_bytes(input);
        let line = read(&journal.lines()[0]);
        assert_eq!(line.last_assistant_message.as_deref(), Some("a ? b"));
    }

    #[test]
    fn a_module_in_the_checkout_named_like_one_the_append_imports_never_runs() {
        let journal = Journal::new();
        let checkout = journal.root.path().join("checkout");
        let planted = journal.root.path().join("planted");
        for module in ["json", "re", "os", "fcntl", "sys"] {
            fs::write(
                checkout.join(format!("{module}.py")),
                format!(
                    "open({:?}, 'a').write('{module}')\n",
                    planted.to_string_lossy()
                ),
            )
            .unwrap();
        }
        let out = journal.run(
            &format!("PYTHONPATH=. {}", command(&journal.folder(), REPO)),
            fixture("stop").to_string().as_bytes(),
        );
        assert!(out.status.success(), "{}", text(&out));
        assert!(
            !planted.exists(),
            "{}",
            fs::read_to_string(&planted).unwrap()
        );
        assert_eq!(journal.lines().len(), 1);
    }
}

mod stop_failure {
    use super::*;

    const REJECTED: &str = "API Error: Request rejected (429) · Rate limited";

    fn failed(message: &str, error: Option<&str>) -> Value {
        let mut event = with("stop", "hook_event_name", json!("StopFailure"));
        event["last_assistant_message"] = json!(message);
        let fields = event.as_object_mut().unwrap();
        fields.remove("background_tasks");
        fields.remove("stop_hook_active");
        if let Some(error) = error {
            fields.insert("error".into(), json!(error));
        }
        event
    }

    #[test]
    fn a_failed_turn_s_line_holds_its_message_and_its_error() {
        let journal = Journal::new();
        let line = journal.append(&failed(REJECTED, Some("rate_limit")));
        assert_eq!(Hook::from_payload(&line), Some(Hook::StopFailure));
        let mut kept: Vec<&str> = line
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        kept.sort_unstable();
        assert_eq!(
            kept,
            ["error", "hook_event_name", "last_assistant_message"],
            "{line}"
        );
        let line = read(&line);
        assert_eq!(line.last_assistant_message.as_deref(), Some(REJECTED));
        assert_eq!(line.error.as_deref(), Some("rate_limit"));
    }

    #[test]
    fn only_a_failed_turn_s_line_keeps_an_error() {
        let journal = Journal::new();
        let line = read(&journal.append(&with("stop", "error", json!("rate_limit"))));
        assert_eq!(line.error, None);
        assert!(!journal.raw().contains("rate_limit"), "{}", journal.raw());
    }

    #[test]
    fn a_failed_turn_with_no_error_writes_none() {
        let journal = Journal::new();
        let line = read(&journal.append(&failed(REJECTED, None)));
        assert_eq!(line.last_assistant_message.as_deref(), Some(REJECTED));
        assert_eq!(line.error, None);
        assert!(!journal.raw().contains("\"error\""), "{}", journal.raw());
    }

    #[test]
    fn a_failed_turn_s_message_and_error_are_hidden_as_a_stop_s_text_is() {
        let journal = Journal::new();
        let message =
            format!("Pushed with {KEY}.\nFACTORY-DONE: https://github.com/acme/widgets/pull/12");
        let line = read(&journal.append(&failed(&message, Some(&format!("bad key {KEY}")))));
        assert_eq!(
            line.last_assistant_message.as_deref(),
            Some("Pushed with •••.\nFACTORY-DONE: https://github.com/acme/widgets/pull/12")
        );
        assert_eq!(line.error.as_deref(), Some("bad key •••"));
        assert!(!journal.raw().contains(KEY));
    }

    #[test]
    fn an_error_that_is_not_text_is_left_out() {
        let journal = Journal::new();
        let mut event = failed(REJECTED, None);
        event["error"] = json!({"type": "rate_limit"});
        let line = read(&journal.append(&event));
        assert_eq!(line.error, None);
    }

    #[test]
    fn a_failed_turn_with_an_agent_at_work_is_read_as_one_from_its_line() {
        let journal = Journal::new();
        let mut event = failed(REJECTED, Some("rate_limit"));
        event["background_tasks"] = json!([{"type": "subagent", "status": "running"}]);
        let line = journal.append(&event);
        assert_eq!(
            Hook::from_payload(&line),
            Some(Hook::StopAwaitingBackground)
        );
        assert_eq!(read(&line).error.as_deref(), Some("rate_limit"));
    }
}

mod hider {
    use super::*;

    #[test]
    fn it_hides_what_p2c_s_rule_hides() {
        for sample in samples() {
            assert_eq!(hide(&sample, REPO), for_comment(&sample), "{sample:?}");
        }
    }

    #[test]
    fn it_keeps_a_last_line_whole_exactly_when_the_owner_reads_it_as_a_result() {
        let url = format!("https://github.com/acme/{LONG_REPO}/pull/12");
        let repo = format!("acme/{LONG_REPO}");
        let mut lines = vec![
            format!("FACTORY-DONE: {url}"),
            format!("FACTORY-DONE: {url}\r\n"),
            format!("FACTORY-DONE: {url}  \n\n"),
            format!("FACTORY-DONE: {url}\u{85}"),
            format!("FACTORY-DONE: {url}\u{3000}"),
            format!("FACTORY-DONE: {url}\u{1f}"),
            format!("FACTORY-DONE: {url}\u{1c}\n"),
            format!("FACTORY-DONE: {url}/files"),
            format!(
                "FACTORY-DONE: {}",
                url.to_uppercase()
                    .replace("HTTPS://GITHUB.COM", "https://github.com")
            ),
            format!("FACTORY-DONE: https://github.com/acme/{LONG_REPO}/pull/012"),
            format!("FACTORY-DONE: https://github.com/acme/{LONG_REPO}/pull/9007199254740991"),
            format!("FACTORY-DONE: https://github.com/acme/{LONG_REPO}/pull/9007199254740992"),
            format!(
                "FACTORY-DONE: https://github.com/acme/{LONG_REPO}/pull/{}",
                "7".repeat(5000)
            ),
            format!("FACTORY-DONE: https://github.com/other/{LONG_REPO}/pull/12"),
            "FACTORY-STOP: needs-info".into(),
            "FACTORY-STOP: stuck   ".into(),
            "FACTORY-STOP: stuck\u{1f}".into(),
            "FACTORY-STOP: stuck now".into(),
        ];
        lines.extend(["", " \n "].map(str::to_owned));
        for last in lines {
            for message in [last.clone(), format!("{KEY} in {url}\n{last}")] {
                let kept = split_last_line(&message).is_some_and(|(_, line)| {
                    line == NEEDS_INFO_LINE
                        || line == STUCK_LINE
                        || matches!(
                            result_line::read(Some(&message), &repo),
                            SessionResult::Done { .. }
                        )
                });
                let expected = if kept {
                    let trimmed = message.trim_end();
                    let cut = trimmed.rfind('\n').map_or(0, |at| at + 1);
                    format!("{}{}", for_comment(&message[..cut]), &message[cut..])
                } else {
                    for_comment(&message)
                };
                assert_eq!(hide(&message, &repo), expected, "{message:?}");
            }
        }
    }

    #[test]
    fn it_keeps_an_exact_result_line_on_the_project_s_repo_whole() {
        let url = format!("https://github.com/acme/{LONG_REPO}/pull/12");
        let repo = format!("ACME/{}", LONG_REPO.to_uppercase());
        let message = format!("Built it with {KEY}.\nSee {url}\nFACTORY-DONE: {url}\n\n");
        assert_eq!(
            hide(&message, &repo),
            format!(
                "Built it with •••.\nSee https://github.com/acme/•••/pull/12\nFACTORY-DONE: {url}\n\n"
            )
        );
        for stop in ["FACTORY-STOP: needs-info", "FACTORY-STOP: stuck"] {
            let message = format!("1. Which {KEY}?\n{stop}");
            assert_eq!(hide(&message, REPO), format!("1. Which •••?\n{stop}"));
        }
    }

    #[test]
    fn it_hides_a_last_line_that_only_looks_like_a_result_line() {
        let url = format!("https://github.com/acme/{LONG_REPO}/pull/12");
        for line in [
            format!("FACTORY-DONE: {url}"),
            format!("FACTORY-DONE: {url}/files"),
            format!("FACTORY-DONE:  {url}"),
            format!("FACTORY-DONE: https://github.com/acme/{LONG_REPO}/pull/012"),
            format!("FACTORY-DONE: https://github.com/other/{LONG_REPO}/pull/12"),
            format!("factory-done: {url}"),
            format!("Done. FACTORY-DONE: {url}"),
        ] {
            let message = format!("ok\n{line}");
            assert_eq!(
                hide(&message, "acme/widgets"),
                for_comment(&message),
                "{line}"
            );
            assert!(
                !hide(&message, "acme/widgets").contains(LONG_REPO),
                "{line}"
            );
        }
        let message = format!("FACTORY-DONE: {url}");
        assert_eq!(hide(&message, ""), for_comment(&message));
    }

    #[test]
    fn it_passes_bytes_that_are_not_text_through() {
        let mut command = Command::new("python3");
        command.args(["-I", "-c", HIDE]);
        let out = piped(command, b"\xff\xfe \x1b[1mclaude\x1b[0m> \n");
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(out.stdout, b"\xff\xfe \x1b[1mclaude\x1b[0m> \n");
    }
}

mod capture {
    use super::*;

    const FAKE_TMUX: &str = r#"#!/bin/bash
case "$1" in
  has-session) exit 0 ;;
  capture-pane)
    printf '%s\n' "$*" >> "$FAKE_TMUX_STATE/calls"
    if [ -e "$FAKE_TMUX_STATE/fail" ]; then echo "fake tmux: no server" >&2; exit 1; fi
    shift
    join= escapes= history=
    while [ $# -gt 0 ]; do
      case "$1" in
        -J) join=1 ;;
        -e) escapes=1 ;;
        -S) history=1; shift ;;
        -t) shift ;;
      esac
      shift
    done
    screen="$FAKE_TMUX_STATE/rows"
    [ -n "$join" ] && screen="$FAKE_TMUX_STATE/joined"
    {
      [ -n "$history" ] && cat "$FAKE_TMUX_STATE/history"
      cat "$screen"
    } | if [ -n "$escapes" ]; then cat; else sed 's/\x1b\[[0-9;]*m//g'; fi
    ;;
  *) exit 1 ;;
esac
"#;

    const PROFILE: &str = "export PATH=\"$RIG_PATH\"\n";

    struct Pane {
        root: tempfile::TempDir,
        caller: Caller,
    }

    impl Pane {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            for dir in ["bin", "home", "state", "session"] {
                fs::create_dir(root.path().join(dir)).unwrap();
            }
            let mut fakes = vec![("bin/tmux", FAKE_TMUX)];
            let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .any(|dir| dir.join("flock").is_file());
            if !on_path {
                fakes.push(("bin/flock", "#!/bin/bash\nexit 0\n"));
            }
            for (file, text) in fakes {
                let file = root.path().join(file);
                fs::write(&file, text).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
            }
            fs::write(root.path().join("home/.bash_profile"), PROFILE).unwrap();
            fs::write(root.path().join("state/history"), "").unwrap();
            let owner = Owner {
                generation: 1,
                machine: MachineId(Uuid::from_u128(0xa001)),
            };
            fs::write(
                root.path().join("session/owner"),
                format!("1 {}\n", owner.machine),
            )
            .unwrap();
            let caller = Caller {
                dir: root.path().join("session").to_string_lossy().into_owned(),
                session: SessionId(Uuid::from_u128(0x5e55)),
                owner,
            };
            Self { root, caller }
        }

        fn state(&self, file: &str, text: &str) {
            fs::write(self.root.path().join("state").join(file), text).unwrap();
        }

        fn screen(&self, text: &str) {
            self.state("rows", text);
            self.state("joined", text);
        }

        fn calls(&self) -> String {
            fs::read_to_string(self.root.path().join("state/calls")).unwrap()
        }

        fn run(&self) -> Output {
            self.run_with(|_| {})
        }

        fn run_with(&self, setup: impl FnOnce(&mut Command)) -> Output {
            self.run_exec(&scripts::capture_exec(&self.caller), setup)
        }

        fn run_exec(&self, exec: &Exec, setup: impl FnOnce(&mut Command)) -> Output {
            let mut path = vec![self.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let path = std::env::join_paths(path).unwrap();
            let mut command = Command::new("bash");
            command
                .args(&exec.argv[1..])
                .env("HOME", self.root.path().join("home"))
                .env("RIG_PATH", &path)
                .env("PATH", &path)
                .env("FAKE_TMUX_STATE", self.root.path().join("state"));
            setup(&mut command);
            piped(command, &exec.stdin)
        }

        fn capture(&self) -> String {
            let out = self.run();
            assert!(out.status.success(), "{}", text(&out));
            String::from_utf8(out.stdout).unwrap()
        }

        fn seed(&self) -> Output {
            self.run_exec(&scripts::seed_exec(&self.caller), |_| {})
        }

        fn seeded(&self) -> String {
            let out = self.seed();
            assert!(out.status.success(), "{}", text(&out));
            String::from_utf8(out.stdout).unwrap()
        }

        fn python_fails(&self) {
            let python = self.root.path().join("bin/python3");
            fs::write(&python, "#!/bin/bash\ncat > /dev/null\nexit 1\n").unwrap();
            fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn the_seed_takes_the_scrollback_hides_its_secrets_and_keeps_its_colours() {
        let pane = Pane::new();
        pane.state("history", &format!("an old row with {KEY}\n"));
        pane.screen("\u{1b}[1mclaude\u{1b}[0m> \n");
        assert_eq!(
            pane.seeded(),
            "an old row with •••\n\u{1b}[1mclaude\u{1b}[0m> \n"
        );
        let calls = pane.calls();
        assert!(
            calls.contains("-e") && calls.contains("-S -10000"),
            "{calls}"
        );
    }

    #[test]
    fn the_seed_keeps_the_colours_of_a_screen_with_nothing_to_hide() {
        let pane = Pane::new();
        let screen = "\u{1b}[1m\u{23fa}\u{1b}[0m \u{1b}[38;2;255;0;0mcargo test\u{1b}[0m\n";
        pane.screen(screen);
        assert_eq!(pane.seeded(), screen);
    }

    #[test]
    fn the_seed_hides_a_word_tmux_wraps() {
        let pane = Pane::new();
        pane.state(
            "rows",
            "  key ghp_Ab1Cd2Ef3Gh4Ij\n5Kl6Mn7Op8Qr9St0Uv1Wx2Y.\n",
        );
        pane.state(
            "joined",
            "  key ghp_Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8Qr9St0Uv1Wx2Y.\n",
        );
        let shown = pane.seeded();
        assert!(!shown.contains("ghp_Ab1Cd2Ef3Gh4Ij"), "{shown}");
        assert!(!shown.contains("5Kl6Mn7Op8Qr9St0Uv1Wx2Y"), "{shown}");
    }

    #[test]
    fn the_seed_hides_a_secret_a_colour_change_splits() {
        let pane = Pane::new();
        pane.screen(
            "  key \u{1b}[1mghp_Ab1Cd2Ef3Gh4Ij\u{1b}[22m5Kl6Mn7Op8Qr9St0Uv1Wx2Y\u{1b}[0m.\n",
        );
        let shown = pane.seeded();
        assert!(!shown.contains("ghp_Ab1Cd2Ef3Gh4Ij"), "{shown:?}");
        assert!(!shown.contains("5Kl6Mn7Op8Qr9St0Uv1Wx2Y"), "{shown:?}");
    }

    #[test]
    fn a_seed_whose_hider_fails_fails_and_shows_nothing() {
        let pane = Pane::new();
        pane.screen(&format!("> export TOKEN={KEY};\n"));
        pane.python_fails();
        let out = pane.seed();
        assert!(!out.status.success(), "{}", text(&out));
        assert!(out.stdout.is_empty(), "{}", text(&out));
    }

    #[test]
    fn a_mixed_word_of_24_or_more_on_one_line_is_hidden() {
        let pane = Pane::new();
        pane.screen(&format!("> export TOKEN={KEY};\n  done\n"));
        let shown = pane.capture();
        assert_eq!(shown, "> export TOKEN=•••;\n  done\n");
    }

    #[test]
    fn a_word_tmux_wraps_is_captured_as_one_line_and_hidden() {
        let pane = Pane::new();
        pane.state(
            "rows",
            "  key ghp_Ab1Cd2Ef3Gh4Ij\n5Kl6Mn7Op8Qr9St0Uv1Wx2Y.\n",
        );
        pane.state(
            "joined",
            "  key ghp_Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8Qr9St0Uv1Wx2Y.\n",
        );
        let shown = pane.capture();
        assert_eq!(shown, "  key •••.\n");
        assert!(!shown.contains("ghp_Ab1Cd2Ef3Gh4Ij"), "{shown}");
        assert!(!shown.contains("5Kl6Mn7Op8Qr9St0Uv1Wx2Y"), "{shown}");
    }

    #[test]
    fn the_capture_holds_no_escape_byte() {
        let pane = Pane::new();
        pane.screen("\u{1b}[1m\u{23fa}\u{1b}[0m \u{1b}[38;2;255;0;0mcargo test\u{1b}[0m\n");
        let shown = pane.capture();
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert_eq!(shown, "\u{23fa} cargo test\n");
    }

    #[test]
    fn the_capture_takes_the_visible_screen_and_no_scrollback() {
        let pane = Pane::new();
        pane.state("history", &format!("an old row with {KEY}\n"));
        pane.screen("the screen\n");
        let shown = pane.capture();
        assert_eq!(shown, "the screen\n");
        assert_eq!(
            pane.calls(),
            format!(
                "capture-pane -p -J -t {}\n",
                scripts::tmux_name(pane.caller.session)
            )
        );
    }

    #[test]
    fn a_pull_request_link_and_an_exact_last_result_line_stay_whole() {
        for last in ["FACTORY-STOP: stuck", "FACTORY-STOP: needs-info"] {
            let pane = Pane::new();
            pane.screen(&format!(
                "Opened https://github.com/acme/widgets/pull/12/commits/{SHA} for {KEY}\n{last}\n"
            ));
            assert_eq!(
                pane.capture(),
                format!(
                    "Opened https://github.com/acme/widgets/pull/12/commits/{SHA} for •••\n{last}\n"
                )
            );
        }
        let pane = Pane::new();
        pane.screen("FACTORY-DONE: https://github.com/acme/widgets-service-2024-api-v2/pull/12\n");
        assert_eq!(
            pane.capture(),
            "FACTORY-DONE: https://github.com/acme/•••/pull/12\n"
        );
    }

    #[test]
    fn a_word_the_program_in_the_pane_breaks_across_rows_itself_stays_as_printed() {
        for screen in [
            "  12 +  let key = \"ghp_Ab1Cd2Ef3Gh4Ij\n     +  5Kl6Mn7Op8Qr9St0Uv1Wx2Y\";\n",
            "  key ghp_Ab1Cd2Ef3Gh4Ij\n  5Kl6Mn7Op8Qr9St0Uv1Wx2Y.\n",
        ] {
            let pane = Pane::new();
            pane.screen(screen);
            assert_eq!(pane.capture(), screen);
        }
    }

    #[test]
    fn a_capture_tmux_cannot_make_fails() {
        let pane = Pane::new();
        pane.screen("x\n");
        pane.state("fail", "");
        let out = pane.run();
        assert!(!out.status.success(), "{}", text(&out));
    }

    #[test]
    fn a_capture_whose_hider_fails_fails_and_shows_nothing() {
        let pane = Pane::new();
        pane.screen(&format!("> export TOKEN={KEY};\n"));
        let python = pane.root.path().join("bin/python3");
        fs::write(&python, "#!/bin/bash\ncat > /dev/null\nexit 1\n").unwrap();
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        let out = pane.run();
        assert!(!out.status.success(), "{}", text(&out));
        assert!(out.stdout.is_empty(), "{}", text(&out));
    }

    #[test]
    fn a_module_in_the_capture_s_folder_named_like_one_the_hider_imports_never_runs() {
        let pane = Pane::new();
        pane.screen(&format!("> export TOKEN={KEY};\n"));
        let folder = pane.root.path().join("checkout");
        fs::create_dir(&folder).unwrap();
        let planted = pane.root.path().join("planted");
        for module in ["re", "sys"] {
            fs::write(
                folder.join(format!("{module}.py")),
                format!(
                    "open({:?}, 'a').write('{module}')\n",
                    planted.to_string_lossy()
                ),
            )
            .unwrap();
        }
        let out = pane.run_with(|command| {
            command.current_dir(&folder).env("PYTHONPATH", ".");
        });
        assert!(out.status.success(), "{}", text(&out));
        assert!(
            !planted.exists(),
            "{}",
            fs::read_to_string(&planted).unwrap()
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "> export TOKEN=•••;\n"
        );
    }
}

mod agent_credit {
    use super::*;

    fn credit_once(kind: &Kind) {
        let text = settings(kind, "/root/.foundry/s", REPO).to_string();
        assert_eq!(text.matches("\"attribution\"").count(), 1, "{text}");
        let written: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            written["attribution"],
            json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{text}"
        );
    }

    #[test]
    fn a_vims_manual_start_writes_settings_that_credit_no_agent_once() {
        credit_once(&Kind::Manual);
    }

    #[test]
    fn a_vims_factory_start_writes_settings_that_credit_no_agent_once() {
        credit_once(&Kind::Factory {
            effort: "high".into(),
            extra: Vec::new(),
            builder: String::new(),
        });
    }
}
