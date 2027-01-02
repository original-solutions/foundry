use std::collections::HashSet;

use serde_json::{Map, Value};

use super::brief::{is_a_failure, is_an_interrupt};
use super::state::{Hook, IDLE_KIND, INTERRUPT};

const QUESTIONS: [&str; 2] = ["ask_user_question", "AskQuestion"];

const ASKED: &str = "Grok asks a question";

const FAILURE: &str = "PostToolUseFailure";

const UNKNOWN: &str = "unknown";

const FAILURES: [&str; 5] = [
    "authentication_failed",
    "billing_error",
    "rate_limit",
    "server_error",
    UNKNOWN,
];

#[derive(Clone, PartialEq, Eq, Hash)]
enum Asker {
    Main,
    Subagent(String),
}

#[derive(Default, PartialEq, Eq)]
enum Turn {
    #[default]
    Unknown,
    Runs,
    Ended,
}

#[derive(Default)]
pub struct GrokEvents {
    conversation: Option<String>,
    prompts: Vec<String>,
    turn: Turn,
    waits: HashSet<Asker>,
}

impl GrokEvents {
    pub fn taken(&mut self, payload: Value) -> Option<(Hook, Value)> {
        let of_a_subagent = payload
            .get("subagentType")
            .is_some_and(|kind| !kind.is_null());
        if of_a_subagent || asks(&payload) {
            return self.translate(payload);
        }
        let mut for_the_trail = Map::new();
        copy_text(&mut for_the_trail, &payload, "tool_use_id");
        let failed = is_a_failure(&payload);
        if failed {
            for_the_trail.insert("event".into(), FAILURE.into());
            copy_text(&mut for_the_trail, &payload, "error");
            if is_an_interrupt(&payload) {
                for_the_trail.insert("is_interrupt".into(), true.into());
            }
        }
        let only_marks = failed && (self.turn == Turn::Ended || is_an_interrupt(&payload));
        let given = if only_marks {
            None
        } else {
            self.translate(payload)
        };
        match given {
            Some((hook @ (Hook::PreToolUse | Hook::PostToolUse), Value::Object(mut given))) => {
                given.extend(for_the_trail);
                Some((hook, given.into()))
            }
            None if failed => Some((Hook::Other, for_the_trail.into())),
            given => given,
        }
    }

    pub fn translate(&mut self, payload: Value) -> Option<(Hook, Value)> {
        let event = event_of(&payload)?;
        if payload
            .get("subagentType")
            .is_some_and(|kind| !kind.is_null())
        {
            return self.of_a_subagent(event, &payload);
        }
        match event {
            Hook::SessionStart => Some(self.started(&payload)),
            Hook::UserPromptSubmit => Some(self.prompted(&payload)),
            Hook::PreToolUse if asks(&payload) => {
                let hook = match self.turn {
                    Turn::Runs => Hook::Notification,
                    Turn::Unknown | Turn::Ended => Hook::GrokQuestion,
                };
                self.turn = Turn::Runs;
                self.wait(Asker::Main);
                let given = common(Hook::Notification, &payload);
                Some((hook, saying(given, ASKED)))
            }
            Hook::PreToolUse | Hook::PostToolUse => self.used_a_tool(event, &payload),
            Hook::Notification => self.notified(&payload),
            Hook::Stop if text(&payload, "reason") == Some("end_turn") => {
                self.ended(&payload)?;
                let mut given = common(Hook::Stop, &payload);
                copy_text(&mut given, &payload, "last_assistant_message");
                copy_background(&mut given, &payload);
                Some((Hook::Stop, given.into()))
            }
            Hook::StopFailure => {
                self.ended(&payload)?;
                let class = text(&payload, "error")
                    .filter(|class| FAILURES.contains(class))
                    .unwrap_or(UNKNOWN);
                let mut given = common(Hook::StopFailure, &payload);
                given.insert("error".into(), class.into());
                copy_background(&mut given, &payload);
                Some((Hook::StopFailure, given.into()))
            }
            Hook::Interrupt => {
                self.ended(&payload)?;
                let mut given = common(event, &payload);
                given.insert("hook_event_name".into(), INTERRUPT.into());
                Some((event, given.into()))
            }
            _ => None,
        }
    }

    fn started(&mut self, payload: &Value) -> (Hook, Value) {
        self.waits.remove(&Asker::Main);
        self.converse(payload);
        let mut given = common(Hook::SessionStart, payload);
        copy_text(&mut given, payload, "source");
        (Hook::SessionStart, given.into())
    }

    fn prompted(&mut self, payload: &Value) -> (Hook, Value) {
        self.converse(payload);
        if let Some(prompt) = text(payload, "promptId") {
            self.prompts.push(prompt.to_owned());
        }
        self.turn = Turn::Runs;
        self.waits.clear();
        let mut given = common(Hook::UserPromptSubmit, payload);
        copy_text(&mut given, payload, "prompt");
        (Hook::UserPromptSubmit, given.into())
    }

    fn converse(&mut self, payload: &Value) {
        let Some(id) = text(payload, "session_id") else {
            return;
        };
        if self.conversation.as_deref() != Some(id) {
            self.conversation = Some(id.to_owned());
            self.prompts.clear();
            self.waits.clear();
        }
    }

    fn used_a_tool(&mut self, hook: Hook, payload: &Value) -> Option<(Hook, Value)> {
        self.waits.remove(&Asker::Main);
        if !self.waits.is_empty() {
            return None;
        }
        self.turn = Turn::Runs;
        let mut given = common(hook, payload);
        copy_text(&mut given, payload, "tool_name");
        if let Some(input) = payload.get("tool_input").filter(|input| input.is_object()) {
            given.insert("tool_input".into(), input.clone());
        }
        Some((hook, given.into()))
    }

    fn notified(&mut self, payload: &Value) -> Option<(Hook, Value)> {
        let given = common(Hook::Notification, payload);
        match text(payload, "notification_type")? {
            "permission_prompt" => {
                self.wait(Asker::Main);
                let message = text(payload, "message").unwrap_or("Grok asks for approval");
                Some((Hook::Notification, saying(given, message)))
            }
            IDLE_KIND => {
                if self.waits.is_empty() {
                    self.turn = Turn::Ended;
                }
                Some((Hook::IdlePrompt, given.into()))
            }
            _ => None,
        }
    }

    fn ended(&mut self, payload: &Value) -> Option<()> {
        let replaced = text(payload, "session_id")
            .zip(self.conversation.as_deref())
            .is_some_and(|(reported, newest)| reported != newest);
        let late = text(payload, "promptId").is_some_and(|reported| {
            self.prompts.iter().any(|prompt| prompt == reported)
                && self.prompts.last().is_some_and(|newest| newest != reported)
        });
        if replaced || late {
            return None;
        }
        self.turn = Turn::Ended;
        self.waits.clear();
        Some(())
    }

    fn of_a_subagent(&mut self, event: Hook, payload: &Value) -> Option<(Hook, Value)> {
        let asker = text(payload, "session_id").map(|id| Asker::Subagent(id.to_owned()));
        match event {
            Hook::PreToolUse if asks(payload) => {
                self.wait(asker.unwrap_or(Asker::Main));
                let given = self.for_a_subagent(Hook::Notification);
                Some((Hook::Notification, saying(given, ASKED)))
            }
            Hook::SessionStart
            | Hook::UserPromptSubmit
            | Hook::PreToolUse
            | Hook::PostToolUse
            | Hook::Stop
            | Hook::StopFailure
            | Hook::Interrupt
            | Hook::SessionEnd => {
                let ended = self.waits.remove(&asker?);
                (ended && self.waits.is_empty()).then(|| {
                    (
                        Hook::GrokWaitEnded,
                        self.for_a_subagent(Hook::PostToolUse).into(),
                    )
                })
            }
            _ => None,
        }
    }

    fn for_a_subagent(&self, hook: Hook) -> Map<String, Value> {
        let mut given = named(hook);
        if let Some(conversation) = &self.conversation {
            given.insert("session_id".into(), conversation.as_str().into());
        }
        given
    }

    fn wait(&mut self, asker: Asker) {
        if self.turn != Turn::Ended {
            self.waits.insert(asker);
        }
    }
}

fn event_of(payload: &Value) -> Option<Hook> {
    Some(match text(payload, "hook_event_name")? {
        "PostToolUseFailure" => Hook::PostToolUse,
        "StopCancelled" => Hook::Interrupt,
        name => Hook::from_name(name),
    })
}

fn asks(payload: &Value) -> bool {
    text(payload, "tool_name").is_some_and(|tool| QUESTIONS.contains(&tool))
}

fn saying(mut given: Map<String, Value>, message: &str) -> Value {
    given.insert("message".into(), message.into());
    given.into()
}

fn named(hook: Hook) -> Map<String, Value> {
    Map::from_iter([("hook_event_name".to_owned(), hook.name().into())])
}

fn common(hook: Hook, payload: &Value) -> Map<String, Value> {
    let mut given = named(hook);
    for field in ["session_id", "transcript_path", "cwd"] {
        copy_text(&mut given, payload, field);
    }
    given
}

fn copy_text(given: &mut Map<String, Value>, payload: &Value, field: &str) {
    if let Some(value) = text(payload, field) {
        given.insert(field.to_owned(), value.into());
    }
}

fn copy_background(given: &mut Map<String, Value>, payload: &Value) {
    for (grok, claude) in [
        ("backgroundTasks", "background_tasks"),
        ("sessionCrons", "session_crons"),
    ] {
        if let Some(value) = payload.get(grok).filter(|value| value.is_array()) {
            given.insert(claude.to_owned(), value.clone());
        }
    }
}

fn text<'a>(payload: &'a Value, field: &str) -> Option<&'a str> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use SessionState::{Idle, Starting, Stuck, WaitingForYou, Working};
    use foundry_proto::state::SessionState;
    use serde_json::json;

    use super::*;
    use crate::sessions::state::{Event, at_rest_after, next_state};

    const MAIN: &str = "main-conversation";
    const OTHER: &str = "next-conversation";
    const A: &str = "subagent-a";
    const B: &str = "subagent-b";
    const TRANSCRIPT: &str = "/home/x/.grok/sessions/one/transcript.jsonl";
    const FOLDER: &str = "/home/x/work";

    fn with(mut payload: Value, fields: Value) -> Value {
        for (name, value) in fields.as_object().unwrap() {
            payload[name] = value.clone();
        }
        payload
    }

    fn event(name: &str, snake: &str, fields: Value) -> Value {
        with(
            json!({
                "cwd": FOLDER,
                "hookEventName": snake,
                "hook_event_name": name,
                "permissionMode": "bypassPermissions",
                "permission_mode": "bypassPermissions",
                "sessionId": MAIN,
                "session_id": MAIN,
                "timestamp": "2026-12-28T10:11:12.123456789Z",
                "transcriptPath": TRANSCRIPT,
                "transcript_path": TRANSCRIPT,
                "workspaceRoot": FOLDER,
            }),
            fields,
        )
    }

    fn of_conversation(id: &str, payload: Value) -> Value {
        with(payload, json!({"sessionId": id, "session_id": id}))
    }

    fn of_subagent(id: &str, payload: Value) -> Value {
        with(
            of_conversation(id, payload),
            json!({"subagentType": "explore"}),
        )
    }

    fn without(mut payload: Value, names: &[&str]) -> Value {
        for name in names {
            payload.as_object_mut().unwrap().remove(*name);
        }
        payload
    }

    fn session_start() -> Value {
        event("SessionStart", "session_start", json!({"source": "new"}))
    }

    fn prompt(id: &str) -> Value {
        event(
            "UserPromptSubmit",
            "user_prompt_submit",
            json!({"prompt": "Fix the build", "promptId": id}),
        )
    }

    fn tool_fields(tool: &str) -> Value {
        json!({
            "toolInput": {"command": "cargo test", "description": "Run the tests"},
            "tool_input": {"command": "cargo test", "description": "Run the tests"},
            "toolInputTruncated": false,
            "toolName": tool,
            "tool_name": tool,
            "toolUseId": "call-1",
            "tool_use_id": "call-1",
        })
    }

    fn before_tool(tool: &str) -> Value {
        event("PreToolUse", "pre_tool_use", tool_fields(tool))
    }

    fn after_tool(tool: &str) -> Value {
        let result = json!({
            "command": "cargo test",
            "current_dir": FOLDER,
            "description": "Run the tests",
            "exit_code": 0,
            "output": [],
            "output_file": "/tmp/out",
            "output_for_prompt": "ok",
            "signal": null,
            "timed_out": false,
            "total_bytes": 2,
            "truncated": false,
            "type": "Bash",
        });
        with(
            event("PostToolUse", "post_tool_use", tool_fields(tool)),
            json!({
                "durationMs": 12,
                "duration_ms": 12,
                "isBackgrounded": false,
                "toolResult": result,
                "tool_response": result,
                "toolResultTruncated": false,
            }),
        )
    }

    fn run_command() -> Value {
        before_tool("run_terminal_command")
    }

    fn command_ran() -> Value {
        after_tool("run_terminal_command")
    }

    fn question() -> Value {
        before_tool("ask_user_question")
    }

    fn answered() -> Value {
        after_tool("ask_user_question")
    }

    fn notification(kind: &str, message: &str) -> Value {
        event(
            "Notification",
            "notification",
            json!({
                "level": "info",
                "message": message,
                "notificationType": kind,
                "notification_type": kind,
            }),
        )
    }

    fn approval() -> Value {
        notification("permission_prompt", "Grok asks to run a command")
    }

    fn idle_prompt() -> Value {
        notification("idle_prompt", "Grok waits for your input")
    }

    fn stop(prompt: &str) -> Value {
        event(
            "Stop",
            "stop",
            json!({
                "backgroundTasks": [],
                "sessionCrons": [],
                "lastAssistantMessage": "The build is fixed.",
                "last_assistant_message": "The build is fixed.",
                "promptId": prompt,
                "reason": "end_turn",
                "stopHookActive": false,
                "stop_hook_active": false,
            }),
        )
    }

    fn made_up_stop_failure(prompt: &str, error: Value) -> Value {
        event(
            "StopFailure",
            "stop_failure",
            json!({"promptId": prompt, "error": error}),
        )
    }

    fn stop_cancelled(prompt: &str) -> Value {
        event(
            "StopCancelled",
            "stop_cancelled",
            json!({
                "cancelTrigger": "escape",
                "cancelledBy": "user",
                "promptId": prompt,
                "reason": "user_interrupt",
            }),
        )
    }

    fn session_end() -> Value {
        event("SessionEnd", "session_end", json!({"reason": "shutdown"}))
    }

    fn reports_with_a_made_up_failure(prompt: &str) -> [Value; 3] {
        [
            stop(prompt),
            made_up_stop_failure(prompt, json!("server_error")),
            stop_cancelled(prompt),
        ]
    }

    struct Session {
        events: GrokEvents,
        state: SessionState,
    }

    impl Session {
        fn new() -> Self {
            Self {
                events: GrokEvents::default(),
                state: Starting,
            }
        }

        fn working() -> Self {
            let mut session = Self::new();
            assert_eq!(session.take(session_start()), Idle);
            assert_eq!(session.take(prompt("p1")), Working);
            session
        }

        fn translate(&mut self, payload: Value) -> Option<(Hook, Value)> {
            let given = self.events.translate(payload);
            if let Some((hook, _)) = &given {
                self.state = next_state(self.state, Event::Hook(*hook));
            }
            given
        }

        fn take(&mut self, payload: Value) -> SessionState {
            self.translate(payload);
            self.state
        }

        fn hook(&mut self, payload: Value) -> Option<Hook> {
            self.translate(payload).map(|(hook, _)| hook)
        }
    }

    fn alone(payload: Value) -> Option<(Hook, Value)> {
        GrokEvents::default().translate(payload)
    }

    mod table {
        use super::*;

        fn common(name: &str, fields: Value) -> Value {
            with(
                json!({
                    "hook_event_name": name,
                    "session_id": MAIN,
                    "transcript_path": TRANSCRIPT,
                    "cwd": FOLDER,
                }),
                fields,
            )
        }

        #[test]
        fn a_session_start_makes_a_starting_session_idle() {
            assert_eq!(
                alone(session_start()),
                Some((
                    Hook::SessionStart,
                    common("SessionStart", json!({"source": "new"}))
                ))
            );
            assert_eq!(Session::new().take(session_start()), Idle);
        }

        #[test]
        fn a_session_start_without_a_transcript_leaves_it_to_a_later_event() {
            let mut events = GrokEvents::default();
            let linux = without(session_start(), &["transcriptPath", "transcript_path"]);
            let (_, started) = events.translate(linux).unwrap();
            assert_eq!(started.get("transcript_path"), None);
            let (_, prompted) = events.translate(prompt("p1")).unwrap();
            assert_eq!(prompted["transcript_path"], TRANSCRIPT);
        }

        #[test]
        fn a_prompt_makes_the_session_working() {
            assert_eq!(
                alone(prompt("p1")),
                Some((
                    Hook::UserPromptSubmit,
                    common("UserPromptSubmit", json!({"prompt": "Fix the build"}))
                ))
            );
            assert_eq!(Session::working().state, Working);
        }

        #[test]
        fn a_tool_event_makes_the_session_working_and_keeps_the_tool_and_its_input() {
            let tool = json!({
                "tool_name": "run_terminal_command",
                "tool_input": {"command": "cargo test", "description": "Run the tests"},
            });
            for (payload, hook, name) in [
                (run_command(), Hook::PreToolUse, "PreToolUse"),
                (command_ran(), Hook::PostToolUse, "PostToolUse"),
            ] {
                let mut session = Session::new();
                session.state = Stuck;
                assert_eq!(
                    session.translate(payload),
                    Some((hook, common(name, tool.clone())))
                );
                assert_eq!(session.state, Working);
            }
        }

        #[test]
        fn a_made_up_failure_of_a_tool_is_the_end_of_its_use() {
            let failed = with(
                event(
                    "PostToolUseFailure",
                    "post_tool_use_failure",
                    tool_fields("run_terminal_command"),
                ),
                json!({"error": "could not start"}),
            );
            let (hook, given) = alone(failed).unwrap();
            assert_eq!(hook, Hook::PostToolUse);
            assert_eq!(given["hook_event_name"], "PostToolUse");
            assert_eq!(given["tool_name"], "run_terminal_command");
            assert_eq!(given.get("error"), None);
        }

        #[test]
        fn a_question_waits_for_the_person_under_both_names_of_its_tool() {
            for tool in ["ask_user_question", "AskQuestion"] {
                for state in [Starting, Working, Stuck] {
                    let mut session = Session::new();
                    session.state = state;
                    assert_eq!(
                        session.translate(before_tool(tool)),
                        Some((
                            Hook::GrokQuestion,
                            common("Notification", json!({"message": "Grok asks a question"}))
                        ))
                    );
                    assert_eq!(session.state, WaitingForYou);
                    assert_eq!(session.hook(after_tool(tool)), Some(Hook::PostToolUse));
                    assert_eq!(session.state, Working);
                }
            }
        }

        #[test]
        fn a_request_for_approval_waits_for_the_person() {
            for state in [Starting, Working, Stuck] {
                let mut session = Session::new();
                session.state = state;
                assert_eq!(
                    session.translate(approval()),
                    Some((
                        Hook::Notification,
                        common(
                            "Notification",
                            json!({"message": "Grok asks to run a command"})
                        )
                    ))
                );
                assert_eq!(session.state, WaitingForYou);
            }
        }

        #[test]
        fn a_request_for_approval_without_a_message_still_says_what_it_is() {
            for message in [json!(null), json!(""), json!(7)] {
                let (hook, given) = alone(with(approval(), json!({"message": message}))).unwrap();
                assert_eq!(hook, Hook::Notification);
                assert_eq!(given["message"], "Grok asks for approval");
            }
        }

        #[test]
        fn an_idle_prompt_is_a_hook_of_its_own_and_asks_nothing() {
            assert_eq!(
                alone(idle_prompt()),
                Some((Hook::IdlePrompt, common("Notification", json!({}))))
            );
        }

        #[test]
        fn an_idle_prompt_ends_a_turn_whose_report_was_lost() {
            let mut session = Session::working();
            session.take(run_command());
            assert_eq!(session.take(idle_prompt()), Idle);
            assert_eq!(session.take(idle_prompt()), Idle);
        }

        #[test]
        fn a_completed_turn_is_idle_with_its_last_message() {
            let mut session = Session::working();
            assert_eq!(
                session.translate(stop("p1")),
                Some((
                    Hook::Stop,
                    common(
                        "Stop",
                        json!({
                            "last_assistant_message": "The build is fixed.",
                            "background_tasks": [],
                            "session_crons": [],
                        })
                    )
                ))
            );
            assert_eq!(session.state, Idle);
        }

        #[test]
        fn a_cancelled_turn_is_idle_and_neither_completed_nor_failed() {
            let mut session = Session::working();
            assert_eq!(
                session.translate(stop_cancelled("p1")),
                Some((Hook::Interrupt, common("Interrupt", json!({}))))
            );
            assert_eq!(session.state, Idle);
        }

        #[test]
        fn every_other_event_is_dropped() {
            for payload in [
                notification("elicitation_dialog", "Which one?"),
                notification("made_up", "Something"),
                without(approval(), &["notificationType", "notification_type"]),
                with(stop("p1"), json!({"reason": "shutdown"})),
                without(stop("p1"), &["reason"]),
                session_end(),
            ] {
                let mut session = Session::working();
                assert_eq!(session.translate(payload.clone()), None, "{payload}");
                assert_eq!(session.state, Working);
            }
        }

        #[test]
        fn a_made_up_event_is_dropped_and_leaves_a_wait_open() {
            for name in ["SubagentStop", "MadeUp"] {
                let mut session = Session::working();
                let made_up = event(name, "made_up", json!({}));
                assert_eq!(session.translate(made_up.clone()), None, "{name}");
                assert_eq!(session.state, Working);
                session.take(of_subagent(A, question()));
                session.take(question());
                assert_eq!(session.take(made_up), WaitingForYou, "{name}");
                assert_eq!(session.take(of_subagent(A, answered())), WaitingForYou);
                assert_eq!(session.take(answered()), Working, "{name}");
            }
        }

        #[test]
        fn a_dropped_report_or_notification_leaves_a_wait_open() {
            for payload in [
                notification("elicitation_dialog", "Which one?"),
                with(stop("p1"), json!({"reason": "shutdown"})),
            ] {
                let mut session = Session::working();
                session.take(of_subagent(A, question()));
                session.take(question());
                assert_eq!(session.take(payload.clone()), WaitingForYou, "{payload}");
                assert_eq!(
                    session.take(of_subagent(A, answered())),
                    WaitingForYou,
                    "{payload}"
                );
                assert_eq!(session.take(answered()), Working, "{payload}");
            }
        }
    }

    mod a_failed_turn {
        use super::*;

        const MARKER: &str = "marker-7f3a";

        #[test]
        fn a_made_up_failure_keeps_a_class_foundry_has() {
            for class in [
                "authentication_failed",
                "billing_error",
                "rate_limit",
                "server_error",
                "unknown",
            ] {
                let mut session = Session::working();
                let (hook, given) = session
                    .translate(made_up_stop_failure("p1", json!(class)))
                    .unwrap();
                assert_eq!(hook, Hook::StopFailure);
                assert_eq!(given["hook_event_name"], "StopFailure");
                assert_eq!(given["session_id"], MAIN);
                assert_eq!(given["transcript_path"], TRANSCRIPT);
                assert_eq!(given["error"], class);
                assert_eq!(session.state, Idle);
            }
        }

        #[test]
        fn a_made_up_failure_of_another_class_is_unknown() {
            for error in [
                json!("made_up"),
                json!(""),
                json!(null),
                json!(401),
                json!({"type": "server_error"}),
            ] {
                let (_, given) = alone(made_up_stop_failure("p1", error)).unwrap();
                assert_eq!(given["error"], "unknown");
            }
            let unnamed = without(made_up_stop_failure("p1", json!("")), &["error"]);
            assert_eq!(alone(unnamed).unwrap().1["error"], "unknown");
        }

        #[test]
        fn a_made_up_failure_drops_the_text_of_the_error() {
            for class in ["authentication_failed", MARKER] {
                let failed = with(
                    made_up_stop_failure("p1", json!(class)),
                    json!({
                        "errorDetails": MARKER,
                        "error_details": MARKER,
                        "lastAssistantMessage": MARKER,
                        "last_assistant_message": MARKER,
                        "backgroundTasks": [],
                        "sessionCrons": [],
                    }),
                );
                let (_, given) = alone(failed).unwrap();
                assert!(!given.to_string().contains(MARKER), "{given}");
                assert_eq!(at_rest_after(Hook::StopFailure, &given), Some(true));
            }
        }
    }

    mod subagents {
        use super::*;

        fn subagent_events_with_made_up_failures() -> [Value; 9] {
            [
                session_start(),
                prompt("sub-1"),
                run_command(),
                command_ran(),
                event("PostToolUseFailure", "post_tool_use_failure", json!({})),
                stop("sub-1"),
                made_up_stop_failure("sub-1", json!("server_error")),
                stop_cancelled("sub-1"),
                session_end(),
            ]
        }

        #[test]
        fn a_subagents_events_are_dropped_made_up_failures_included() {
            for payload in subagent_events_with_made_up_failures()
                .into_iter()
                .chain([approval(), idle_prompt()])
            {
                let mut session = Session::working();
                let payload = of_subagent(A, payload);
                assert_eq!(session.translate(payload.clone()), None, "{payload}");
                assert_eq!(session.state, Working);
            }
        }

        #[test]
        fn a_subagent_never_counts_as_the_newest_conversation_or_prompt() {
            for payload in [session_start(), prompt("sub-1")] {
                let mut session = Session::working();
                session.take(of_subagent(A, payload));
                assert_eq!(session.hook(stop("p1")), Some(Hook::Stop));
            }
        }

        #[test]
        fn a_subagents_question_acts_as_the_sessions_own() {
            let mut session = Session::working();
            assert_eq!(
                session.translate(of_subagent(A, question())),
                Some((
                    Hook::Notification,
                    json!({
                        "hook_event_name": "Notification",
                        "session_id": MAIN,
                        "message": "Grok asks a question",
                    })
                ))
            );
            assert_eq!(session.state, WaitingForYou);
        }

        #[test]
        fn a_subagents_next_event_ends_its_wait_and_makes_the_session_working_made_up_failures_included()
         {
            for payload in subagent_events_with_made_up_failures() {
                let mut session = Session::working();
                session.take(of_subagent(A, question()));
                assert_eq!(
                    session.translate(of_subagent(A, payload)),
                    Some((
                        Hook::GrokWaitEnded,
                        json!({"hook_event_name": "PostToolUse", "session_id": MAIN})
                    ))
                );
                assert_eq!(session.state, Working);
                assert_eq!(session.hook(of_subagent(A, command_ran())), None);
            }
        }

        #[test]
        fn a_notification_beside_a_subagents_question_leaves_the_wait_open() {
            for kind in ["elicitation_dialog", "permission_prompt", "idle_prompt"] {
                let mut session = Session::working();
                session.take(of_subagent(A, question()));
                let beside = of_subagent(A, notification(kind, "Which one?"));
                assert_eq!(session.hook(beside), None, "{kind}");
                assert_eq!(session.state, WaitingForYou);
                assert_eq!(session.take(of_subagent(A, answered())), Working);
            }
        }

        #[test]
        fn a_subagents_question_does_not_show_once_the_main_turn_is_idle_made_up_failures_included()
        {
            for ended in reports_with_a_made_up_failure("p1")
                .into_iter()
                .chain([idle_prompt()])
            {
                let mut session = Session::working();
                assert_eq!(session.take(ended), Idle);
                assert_eq!(session.take(of_subagent(A, question())), Idle);
                assert_eq!(session.take(of_subagent(A, answered())), Idle);
            }
        }

        #[test]
        fn a_question_before_the_first_prompt_does_not_show() {
            let mut session = Session::new();
            session.take(session_start());
            assert_eq!(session.take(of_subagent(A, question())), Idle);
            assert_eq!(session.take(of_subagent(A, answered())), Idle);
        }

        #[test]
        fn a_new_start_in_the_middle_of_a_turn_leaves_the_turn_running() {
            let mut session = Session::working();
            session.take(session_start());
            assert_eq!(session.take(of_subagent(A, question())), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_turn_that_ends_with_a_subagent_still_running_is_idle_until_the_next_event() {
            let mut session = Session::working();
            let tasks = json!([{"type": "subagent", "status": "running"}]);
            let ended = with(stop("p1"), json!({"backgroundTasks": tasks}));
            let (hook, given) = session.translate(ended).unwrap();
            assert_eq!(hook, Hook::Stop);
            assert_eq!(session.state, Idle);
            assert_eq!(given["background_tasks"], tasks);
            assert_eq!(given.get("backgroundTasks"), None);
            assert_eq!(at_rest_after(hook, &given), Some(false));
            assert_eq!(session.take(run_command()), Working);
            assert_eq!(session.take(of_subagent(A, question())), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn the_crons_come_out_in_claudes_spelling_and_choose_no_state() {
            let mut session = Session::working();
            let crons = json!([{"id": "cron-1"}]);
            let ended = with(stop("p1"), json!({"sessionCrons": crons}));
            let (hook, given) = session.translate(ended).unwrap();
            assert_eq!((hook, session.state), (Hook::Stop, Idle));
            assert_eq!(given["session_crons"], crons);
            assert_eq!(given.get("sessionCrons"), None);
            assert_eq!(at_rest_after(hook, &given), Some(false));
            let (hook, given) = alone(stop("p1")).unwrap();
            assert_eq!(at_rest_after(hook, &given), Some(true));
        }
    }

    mod readable_steps {
        use super::*;

        fn fails(tool: &str, fields: Value) -> Value {
            with(
                event(
                    "PostToolUseFailure",
                    "post_tool_use_failure",
                    tool_fields(tool),
                ),
                fields,
            )
        }

        fn running() -> GrokEvents {
            let mut events = GrokEvents::default();
            events.taken(prompt("p1")).unwrap();
            let (_, step) = events.taken(run_command()).unwrap();
            assert_eq!(step["tool_use_id"], "call-1");
            events
        }

        #[test]
        fn a_failure_in_a_turn_ends_its_tool_and_keeps_its_name_id_and_error() {
            let failure = fails("run_terminal_command", json!({"error": "Exit code 3\nno"}));
            let (hook, given) = running().taken(failure).unwrap();
            assert_eq!(hook, Hook::PostToolUse);
            assert_eq!(given["hook_event_name"], "PostToolUse");
            assert_eq!(given["event"], "PostToolUseFailure");
            assert_eq!(given["tool_use_id"], "call-1");
            assert_eq!(given["error"], "Exit code 3\nno");
            assert!(is_a_failure(&given));
        }

        #[test]
        fn a_used_tool_keeps_its_id_and_is_no_failure() {
            let (hook, given) = running().taken(command_ran()).unwrap();
            assert_eq!(hook, Hook::PostToolUse);
            assert_eq!(given["tool_use_id"], "call-1");
            assert!(!is_a_failure(&given));
        }

        #[test]
        fn a_failure_after_the_turn_ended_or_by_an_interrupt_is_for_the_trail_only() {
            let mut ended = running();
            ended.taken(stop("p1")).unwrap();
            let late = fails("run_terminal_command", json!({"error": "late"}));
            let (hook, given) = ended.taken(late).unwrap();
            assert_eq!(hook, Hook::Other);
            assert!(is_a_failure(&given));
            assert_eq!(given["tool_use_id"], "call-1");
            assert!(ended.turn == Turn::Ended);

            let mut waiting = running();
            waiting.taken(approval()).unwrap();
            let stopped = fails(
                "run_terminal_command",
                json!({"error": "stopped", "is_interrupt": true}),
            );
            let (hook, given) = waiting.taken(stopped).unwrap();
            assert_eq!(hook, Hook::Other);
            assert!(is_an_interrupt(&given));
            assert!(waiting.waits.contains(&Asker::Main));
        }

        #[test]
        fn a_failure_while_a_subagent_waits_marks_its_step_and_the_wait_stays() {
            let mut events = running();
            let subagent = Asker::Subagent("sub".into());
            events.waits.insert(subagent.clone());
            let failure = fails("run_terminal_command", json!({"error": "no"}));
            let (hook, given) = events.taken(failure).unwrap();
            assert_eq!(hook, Hook::Other);
            assert!(is_a_failure(&given));
            assert!(events.waits.contains(&subagent));
        }

        #[test]
        fn a_question_that_failed_still_ends_its_wait_and_a_subagents_failure_is_dropped() {
            let mut events = running();
            events.taken(question()).unwrap();
            let refused = fails("ask_user_question", json!({"error": "no answer"}));
            let (hook, given) = events.taken(refused).unwrap();
            assert_eq!(hook, Hook::PostToolUse);
            assert!(!is_a_failure(&given));
            assert!(events.waits.is_empty());

            let of_a_subagent = fails(
                "run_terminal_command",
                json!({"error": "no", "subagentType": "explore"}),
            );
            assert_eq!(events.taken(of_a_subagent), None);
        }
    }

    mod waits {
        use super::*;

        #[test]
        fn two_subagents_that_wait_at_once_both_have_to_end_their_wait() {
            for (first, second) in [(A, B), (B, A)] {
                let mut session = Session::working();
                session.take(of_subagent(A, question()));
                session.take(of_subagent(B, question()));
                assert_eq!(session.take(of_subagent(first, answered())), WaitingForYou);
                assert_eq!(session.take(of_subagent(second, answered())), Working);
            }
        }

        #[test]
        fn a_tool_event_of_one_subagent_leaves_the_wait_of_another() {
            let mut session = Session::working();
            session.take(of_subagent(A, question()));
            for payload in [run_command(), command_ran()] {
                assert_eq!(session.take(of_subagent(B, payload)), WaitingForYou);
            }
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_tool_event_of_the_main_agent_leaves_the_wait_of_a_subagent() {
            let mut session = Session::working();
            session.take(of_subagent(A, question()));
            for payload in [run_command(), command_ran()] {
                assert_eq!(session.translate(payload), None);
                assert_eq!(session.state, WaitingForYou);
            }
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_tool_event_of_a_subagent_leaves_the_wait_of_the_main_agent() {
            for asks in [question(), approval()] {
                let mut session = Session::working();
                session.take(asks);
                assert_eq!(session.take(of_subagent(A, command_ran())), WaitingForYou);
                assert_eq!(session.take(command_ran()), Working);
            }
        }

        #[test]
        fn the_main_agent_and_a_subagent_that_wait_at_once_both_have_to_end_their_wait() {
            let mut session = Session::working();
            session.take(question());
            session.take(of_subagent(A, question()));
            assert_eq!(session.take(of_subagent(A, answered())), WaitingForYou);
            assert_eq!(session.take(answered()), Working);

            let mut session = Session::working();
            session.take(of_subagent(A, question()));
            session.take(question());
            assert_eq!(session.take(answered()), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_main_turn_that_ends_ends_every_wait_made_up_failures_included() {
            for ended in reports_with_a_made_up_failure("p1") {
                for main_asks_too in [false, true] {
                    let mut session = Session::working();
                    if main_asks_too {
                        session.take(question());
                    }
                    session.take(of_subagent(A, question()));
                    assert_eq!(session.take(ended.clone()), Idle);
                    assert_eq!(session.hook(of_subagent(A, answered())), None);
                    assert_eq!(session.take(run_command()), Working);
                }
            }
        }

        #[test]
        fn a_main_turn_that_starts_ends_every_wait() {
            for main_asks_too in [false, true] {
                let mut session = Session::working();
                if main_asks_too {
                    session.take(question());
                }
                session.take(of_subagent(A, question()));
                assert_eq!(session.take(prompt("p2")), Working);
                assert_eq!(session.hook(of_subagent(A, answered())), None);
                assert_eq!(session.take(run_command()), Working);
            }
        }

        #[test]
        fn a_later_start_of_the_main_agent_ends_its_wait_alone() {
            let mut session = Session::working();
            session.take(question());
            session.take(of_subagent(A, question()));
            session.take(session_start());
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_replaced_conversation_takes_its_waits_with_it() {
            let mut session = Session::working();
            session.take(of_subagent(A, question()));
            let started = of_conversation(OTHER, session_start());
            assert_eq!(session.take(started), WaitingForYou);
            assert_eq!(session.hook(of_subagent(A, answered())), None);
            assert_eq!(session.take(run_command()), Working);
        }

        #[test]
        fn an_idle_prompt_ends_no_wait() {
            let mut session = Session::working();
            session.take(of_subagent(A, question()));
            session.take(question());
            assert_eq!(session.take(idle_prompt()), WaitingForYou);
            assert_eq!(session.take(answered()), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_subagents_question_that_does_not_say_who_asked_is_the_main_agents() {
            for id in [json!(null), json!(7)] {
                let mut session = Session::working();
                let nobody = with(of_subagent(A, question()), json!({"session_id": id}));
                assert_eq!(session.take(nobody.clone()), WaitingForYou);
                let later = with(of_subagent(A, answered()), json!({"session_id": id}));
                assert_eq!(session.take(later), WaitingForYou);
                assert_eq!(session.take(of_subagent(A, answered())), WaitingForYou);
                assert_eq!(session.take(run_command()), Working);
            }
        }

        #[test]
        fn a_request_for_approval_names_nobody_so_it_is_the_main_agents() {
            let mut session = Session::working();
            session.take(of_subagent(A, run_command()));
            assert_eq!(session.take(approval()), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, command_ran())), WaitingForYou);
            assert_eq!(session.take(run_command()), Working);
        }

        #[test]
        fn a_request_for_approval_does_not_show_once_the_main_turn_is_idle() {
            let mut session = Session::working();
            session.take(stop("p1"));
            assert_eq!(session.take(approval()), Idle);
        }

        #[test]
        fn a_wait_seen_first_after_a_restart_of_the_daemon_ends_too() {
            let mut session = Session::new();
            session.state = Working;
            let (_, asked) = session.translate(of_subagent(A, question())).unwrap();
            assert_eq!(asked.get("session_id"), None);
            assert_eq!(session.state, WaitingForYou);
            assert_eq!(session.take(command_ran()), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }
    }

    mod a_question_of_the_main_agent_after_its_turn_ended {
        use super::*;

        #[test]
        fn it_waits_for_the_person_until_it_is_answered_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("p1") {
                let mut session = Session::working();
                assert_eq!(session.take(report), Idle);
                assert_eq!(session.take(question()), WaitingForYou);
                assert_eq!(session.take(idle_prompt()), WaitingForYou);
                assert_eq!(session.take(answered()), Working);
            }
        }

        #[test]
        fn it_waits_after_an_idle_prompt_too() {
            let mut session = Session::working();
            assert_eq!(session.take(idle_prompt()), Idle);
            assert_eq!(session.take(question()), WaitingForYou);
            assert_eq!(session.take(answered()), Working);
        }

        #[test]
        fn it_is_not_at_rest_though_the_turn_before_it_was() {
            let mut session = Session::working();
            let ended = with(stop("p1"), json!({"backgroundTasks": []}));
            let (hook, given) = session.translate(ended).unwrap();
            assert_eq!(at_rest_after(hook, &given), Some(true));
            let (hook, given) = session.translate(question()).unwrap();
            assert_eq!(at_rest_after(hook, &given), Some(false));
        }

        #[test]
        fn it_shows_that_the_turn_runs_so_a_subagents_question_counts_again() {
            let mut session = Session::working();
            session.take(stop("p1"));
            session.take(question());
            session.take(of_subagent(A, question()));
            assert_eq!(session.take(answered()), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn it_waits_when_it_comes_first_after_a_restart_of_the_daemon() {
            let mut session = Session::new();
            session.state = Idle;
            assert_eq!(session.take(question()), WaitingForYou);
            assert_eq!(session.take(answered()), Working);
        }
    }

    mod a_question_of_the_main_agent_while_its_turn_runs {
        use super::*;

        fn is_a_notification(session: &mut Session) {
            assert_eq!(session.state, Working);
            let (hook, given) = session.translate(question()).unwrap();
            assert_eq!(hook, Hook::Notification);
            assert_eq!(given["message"], "Grok asks a question");
            assert_eq!(session.state, WaitingForYou);
            assert_eq!(session.take(answered()), Working);
        }

        #[test]
        fn it_is_a_notification_as_a_question_of_claude_is() {
            is_a_notification(&mut Session::working());
        }

        #[test]
        fn it_is_one_again_once_an_event_shows_that_a_new_turn_runs() {
            for shows in [prompt("p2"), run_command(), command_ran(), question()] {
                let mut session = Session::working();
                session.take(stop("p1"));
                session.take(shows);
                session.take(command_ran());
                is_a_notification(&mut session);
            }
        }
    }

    mod a_subagents_question_after_the_main_turn_ended {
        use super::*;

        #[test]
        fn it_does_not_hold_back_the_main_agents_next_tool_event() {
            for next in [run_command(), command_ran()] {
                let mut session = Session::working();
                assert_eq!(session.take(stop("p1")), Idle);
                assert_eq!(session.take(of_subagent(A, question())), Idle);
                assert_eq!(session.take(next), Working);
            }
        }
    }

    mod after_a_restart_of_the_daemon {
        use super::*;

        fn restarted(state: SessionState) -> Session {
            let mut session = Session::new();
            session.state = state;
            session
        }

        #[test]
        fn a_subagents_question_and_answer_leave_an_idle_session_idle_made_up_failures_included() {
            for answer in [
                answered(),
                stop("sub-1"),
                made_up_stop_failure("sub-1", json!("server_error")),
                session_end(),
            ] {
                let mut session = restarted(Idle);
                assert_eq!(session.take(of_subagent(A, question())), Idle);
                assert_eq!(session.take(of_subagent(A, answer)), Idle);
                assert_eq!(session.take(run_command()), Working);
            }
        }

        #[test]
        fn a_subagents_question_and_answer_show_while_the_main_turn_runs() {
            let mut session = restarted(Working);
            assert_eq!(session.take(of_subagent(A, question())), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_new_start_in_the_middle_of_a_turn_leaves_the_turn_running() {
            let mut session = restarted(Working);
            assert_eq!(session.take(session_start()), Working);
            assert_eq!(session.take(of_subagent(A, question())), WaitingForYou);
            assert_eq!(session.take(of_subagent(A, answered())), Working);
        }

        #[test]
        fn a_question_of_the_main_agent_waits_from_every_live_state() {
            for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
                let mut session = restarted(state);
                assert_eq!(session.hook(question()), Some(Hook::GrokQuestion));
                assert_eq!(session.state, WaitingForYou, "{state:?}");
            }
        }

        #[test]
        fn a_question_of_the_main_agent_waits_after_a_tool_event_that_was_dropped() {
            for dropped in [run_command(), command_ran()] {
                let mut session = restarted(Idle);
                assert_eq!(session.take(of_subagent(A, question())), Idle);
                assert_eq!(session.translate(dropped), None);
                assert_eq!(session.state, Idle);
                assert_eq!(session.take(question()), WaitingForYou);
            }
        }

        #[test]
        fn a_question_of_the_main_agent_waits_after_any_three_events_made_up_failures_included() {
            let events = [
                session_start(),
                of_conversation(OTHER, session_start()),
                prompt("p1"),
                run_command(),
                command_ran(),
                question(),
                approval(),
                idle_prompt(),
                stop("p1"),
                stop_cancelled("p0"),
                made_up_stop_failure("p1", json!("server_error")),
                of_subagent(A, question()),
                of_subagent(A, answered()),
                of_subagent(B, question()),
                of_subagent(B, session_end()),
            ];
            for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
                for first in &events {
                    for second in &events {
                        for third in &events {
                            let mut session = restarted(state);
                            for before in [first, second, third] {
                                session.take(before.clone());
                            }
                            assert_eq!(
                                session.take(question()),
                                WaitingForYou,
                                "{state:?}, {first}, {second}, {third}"
                            );
                        }
                    }
                }
            }
        }
    }

    mod late_reports {
        use super::*;

        #[test]
        fn a_report_with_an_older_known_prompt_is_dropped_made_up_failures_included() {
            for late in reports_with_a_made_up_failure("p1") {
                let mut session = Session::working();
                session.take(prompt("p2"));
                session.take(prompt("p3"));
                session.take(question());
                assert_eq!(session.translate(late), None);
                assert_eq!(session.take(of_subagent(A, answered())), WaitingForYou);
                assert_eq!(session.take(stop("p2")), WaitingForYou);
                assert_eq!(session.take(stop("p3")), Idle);
            }
        }

        #[test]
        fn a_report_with_the_newest_prompt_counts_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("p2") {
                let mut session = Session::working();
                session.take(prompt("p2"));
                assert_eq!(session.take(report), Idle);
            }
        }

        #[test]
        fn a_report_with_a_prompt_never_seen_counts_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("made-up") {
                assert_eq!(Session::working().take(report), Idle);
            }
        }

        #[test]
        fn a_report_with_no_prompt_counts_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("p1") {
                let mut session = Session::working();
                session.take(prompt("p2"));
                assert_eq!(session.take(without(report, &["promptId"])), Idle);
            }
        }

        #[test]
        fn a_changed_conversation_forgets_the_prompts_before_it_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("p1") {
                for again in [session_start(), prompt("p2")] {
                    let mut session = Session::working();
                    session.take(of_conversation(OTHER, again));
                    session.take(of_conversation(OTHER, prompt("p3")));
                    let report = of_conversation(OTHER, report.clone());
                    assert_eq!(session.take(report), Idle);
                }
            }
        }

        #[test]
        fn a_start_in_the_same_conversation_forgets_nothing() {
            let mut session = Session::working();
            session.take(session_start());
            session.take(prompt("p2"));
            assert_eq!(session.hook(stop("p1")), None);
        }

        #[test]
        fn a_report_of_a_replaced_conversation_is_dropped_first_made_up_failures_included() {
            for again in [session_start(), prompt("p2")] {
                for id in ["p1", "p2", "made-up"] {
                    for report in reports_with_a_made_up_failure(id) {
                        let mut session = Session::working();
                        session.take(of_conversation(OTHER, again.clone()));
                        assert_eq!(session.translate(report.clone()), None);
                        assert_eq!(session.translate(without(report, &["promptId"])), None);
                        assert_eq!(session.state, Working);
                    }
                }
            }
        }

        #[test]
        fn a_report_that_names_no_conversation_or_comes_first_counts_made_up_failures_included() {
            for report in reports_with_a_made_up_failure("p1") {
                let unnamed = without(report.clone(), &["session_id"]);
                assert_eq!(Session::working().take(unnamed), Idle);
                assert!(alone(report).is_some());
            }
        }
    }

    #[test]
    fn no_payload_with_a_missing_or_wrongly_typed_field_makes_it_panic_made_up_failures_included() {
        let payloads = [
            session_start(),
            prompt("p1"),
            run_command(),
            question(),
            command_ran(),
            approval(),
            idle_prompt(),
            stop("p1"),
            made_up_stop_failure("p1", json!("server_error")),
            stop_cancelled("p1"),
            session_end(),
        ];
        let wrong = [
            json!(null),
            json!(true),
            json!(7),
            json!(""),
            json!("word"),
            json!([1]),
            json!({"a": 1}),
        ];
        for payload in &payloads {
            for payload in [payload.clone(), of_subagent(A, payload.clone())] {
                for name in payload.as_object().unwrap().keys() {
                    Session::working().take(without(payload.clone(), &[name]));
                    for value in &wrong {
                        let mut broken = payload.clone();
                        broken[name] = value.clone();
                        Session::working().take(broken);
                    }
                }
            }
        }
        for payload in wrong {
            assert_eq!(alone(payload), None);
        }
    }

    #[test]
    fn a_text_field_of_another_type_is_left_out() {
        let broken = with(
            stop("p1"),
            json!({"last_assistant_message": 7, "transcript_path": [1], "cwd": null}),
        );
        assert_eq!(
            alone(broken).unwrap().1,
            json!({
                "hook_event_name": "Stop",
                "session_id": MAIN,
                "background_tasks": [],
                "session_crons": [],
            })
        );
    }
}
