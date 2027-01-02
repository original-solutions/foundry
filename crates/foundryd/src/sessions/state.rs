//! The rules that turn what a session's agent does into the session's state. Pure: no clock,
//! no I/O, so every row of the spec's state table is a unit test.

use foundry_proto::state::SessionState;

use super::result_line;

/// What Claude Code says in the notice it sends a minute after a turn ends, once no background
/// agent of the session is at work. It asks nothing.
pub const IDLE_MESSAGE: &str = "Claude is waiting for your input";

/// The `notification_type` of that notice.
pub const IDLE_KIND: &str = "idle_prompt";

/// The kinds of background work, as a `Stop`'s `background_tasks` names them, that hold a
/// session at work: background agents that end on their own and then wake the main thread. A
/// shell or a monitor can run for the session's life (a dev server, a watcher) and wakes no one.
/// Claude Code also holds its idle notice for a teammate or a cloud session, but not for an idle
/// teammate or a long-running cloud session, and the `Stop` does not say which one it is, so
/// neither is counted: one could hold the session at work for good.
const AGENT_KINDS: [&str; 2] = ["subagent", "workflow"];

const AMBIENT_KINDS: [&str; 2] = ["dream", "auto-mode scan"];

/// The statuses of a task in `background_tasks` that is at work.
const AT_WORK: [&str; 2] = ["running", "pending"];

const EVENT_NAMES: [(Hook, &str); 11] = [
    (Hook::SessionStart, "SessionStart"),
    (Hook::UserPromptSubmit, "UserPromptSubmit"),
    (Hook::PreToolUse, "PreToolUse"),
    (Hook::PostToolUse, "PostToolUse"),
    (Hook::PostToolUseFailure, "PostToolUseFailure"),
    (Hook::Notification, "Notification"),
    (Hook::Stop, "Stop"),
    (Hook::StopFailure, "StopFailure"),
    (Hook::SessionEnd, "SessionEnd"),
    (Hook::PermissionRequest, "PermissionRequest"),
    (Hook::PreSkillShellCommand, "PreSkillShellCommand"),
];

pub const INTERRUPT: &str = "Interrupt";

const CODEX_ONLY_EVENT_NAMES: [(Hook, &str); 3] = [
    (Hook::PreModelRequest, "PreModelRequest"),
    (Hook::PostModelRequest, "PostModelRequest"),
    (Hook::Interrupt, INTERRUPT),
];

/// A Claude Code hook event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PostToolUseFailure,
    /// A notification that asks something: a permission prompt, or any other message.
    Notification,
    /// Claude Code's notice that the session has been idle for a minute: a `Notification` of
    /// kind `idle_prompt`, or one that says [`IDLE_MESSAGE`]. It asks nothing.
    IdleNotice,
    /// The main thread's turn ended, with no background agent of the session at work, or on its
    /// result line, which is the session's last word whatever it left running.
    Stop,
    /// The main thread's turn ended while a background agent it began is still at work: a `Stop`
    /// or `StopFailure` whose `background_tasks` lists a running or pending subagent or workflow,
    /// and whose last line is not a result line. Claude Code wakes the main thread when the agent
    /// ends, so the session is still at work.
    StopAwaitingBackground,
    StopFailure,
    SessionEnd,
    /// Claude Code is about to show a permission dialog. A factory session's hook refuses the
    /// request, so no dialog shows and nothing waits; a `Notification` follows only when the
    /// dialog shows after all, and that is what makes the session wait. The request says what
    /// is asked: the tool and its input.
    PermissionRequest,
    PreSkillShellCommand,
    PreModelRequest,
    PostModelRequest,
    Interrupt,
    CodexPermissionRequest,
    CodexSessionEnd,
    IdlePrompt,
    GrokQuestion,
    GrokWaitEnded,
    /// Any event the session state does not depend on.
    Other,
}

impl Hook {
    /// The hook a `hook_event_name` names. An unknown name is [`Hook::Other`].
    pub fn from_name(name: &str) -> Self {
        named_in(&EVENT_NAMES, name)
    }

    pub fn name(self) -> Option<&'static str> {
        EVENT_NAMES
            .iter()
            .find(|(hook, _)| *hook == self)
            .map(|(_, name)| *name)
    }

    /// The hook a posted payload is, or `None` when it names none. `SessionEnd` with reason
    /// `clear` or `resume` is [`Hook::Other`]: on `/clear` and `/resume` Claude Code sends it,
    /// then `SessionStart` with the same word as its source, and keeps running. A
    /// `Notification` of kind `idle_prompt`, or one that says [`IDLE_MESSAGE`], is
    /// [`Hook::IdleNotice`]. A `Stop` or `StopFailure` whose `background_tasks` lists a
    /// background agent at work is [`Hook::StopAwaitingBackground`], unless its
    /// `last_assistant_message` ends on a result line. Claude Code 2.1.322 sends that list on
    /// every `Stop`, empty when nothing is in flight; an older one sends none.
    pub fn from_payload(payload: &serde_json::Value) -> Option<Self> {
        let hook = Self::from_name(payload.get("hook_event_name")?.as_str()?);
        let text = |key: &str| payload.get(key).and_then(|v| v.as_str());
        let continues = matches!(text("reason"), Some("clear" | "resume"));
        let idle =
            text("notification_type") == Some(IDLE_KIND) || text("message") == Some(IDLE_MESSAGE);
        let in_flight = payload
            .get("background_tasks")
            .and_then(|tasks| tasks.as_array())
            .is_some_and(|tasks| tasks.iter().any(is_agent_at_work));
        let last_word =
            text("last_assistant_message").is_some_and(result_line::ends_on_result_line);
        Some(match hook {
            Self::SessionEnd if continues => Self::Other,
            Self::Notification if idle => Self::IdleNotice,
            Self::Stop | Self::StopFailure if in_flight && !last_word => {
                Self::StopAwaitingBackground
            }
            hook => hook,
        })
    }

    pub fn from_codex_payload(payload: &serde_json::Value) -> Option<Self> {
        let name = payload.get("hook_event_name")?.as_str()?;
        Some(match Self::from_name(name) {
            Self::PermissionRequest => Self::CodexPermissionRequest,
            Self::SessionEnd => Self::CodexSessionEnd,
            shared @ (Self::SessionStart
            | Self::UserPromptSubmit
            | Self::PreToolUse
            | Self::PostToolUse
            | Self::Stop) => shared,
            _ => named_in(&CODEX_ONLY_EVENT_NAMES, name),
        })
    }
}

fn named_in(names: &[(Hook, &str)], name: &str) -> Hook {
    names
        .iter()
        .find(|(_, named)| *named == name)
        .map_or(Hook::Other, |(hook, _)| *hook)
}

pub fn at_rest_after(hook: Hook, payload: &serde_json::Value) -> Option<bool> {
    let list = |key: &str| payload.get(key).and_then(|v| v.as_array());
    match hook {
        Hook::Stop | Hook::StopAwaitingBackground | Hook::StopFailure => Some(
            list("background_tasks").is_some_and(|tasks| {
                !tasks
                    .iter()
                    .any(|task| is_at_work(task) && !is_ambient(task))
            }) && list("session_crons").is_none_or(|crons| crons.is_empty()),
        ),
        Hook::UserPromptSubmit
        | Hook::PreToolUse
        | Hook::PostToolUse
        | Hook::PostToolUseFailure
        | Hook::GrokQuestion => Some(false),
        _ => None,
    }
}

/// Whether `task`, one entry of a `Stop`'s `background_tasks`, is a background agent at work.
fn is_agent_at_work(task: &serde_json::Value) -> bool {
    AGENT_KINDS.contains(&text_in(task, "type")) && is_at_work(task)
}

fn is_at_work(task: &serde_json::Value) -> bool {
    AT_WORK.contains(&text_in(task, "status"))
}

fn is_ambient(task: &serde_json::Value) -> bool {
    AMBIENT_KINDS.contains(&text_in(task, "type"))
}

fn text_in<'a>(task: &'a serde_json::Value, key: &str) -> &'a str {
    task.get(key).and_then(|v| v.as_str()).unwrap_or_default()
}

/// Something that happened to a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The agent posted a hook.
    Hook(Hook),
    /// The terminal wrote output.
    Output,
    /// Nothing was heard from a working session for the stuck time.
    Stalled,
    /// The child exited with this code, or none known.
    Exited(Option<i32>),
    Journal {
        state: SessionState,
        new_lines: bool,
    },
}

/// The state after `event`. The owner never produces `Unreachable`: only a receiver shows it,
/// and a state that is `Unreachable` on the way in is left alone.
pub fn next_state(state: SessionState, event: Event) -> SessionState {
    use SessionState::{
        Failed, Finished, Idle, Starting, Stuck, Unreachable, WaitingForYou, Working,
    };
    match state {
        Unreachable | Failed => return state,
        // Finished is final, except that the child can still turn out to have exited badly.
        Finished => {
            return match event {
                Event::Exited(code) if code != Some(0) => Failed,
                _ => Finished,
            };
        }
        _ => {}
    }
    match event {
        Event::Exited(Some(0)) => Finished,
        Event::Exited(_) => Failed,
        Event::Hook(hook) => match hook {
            Hook::SessionEnd => Finished,
            // It also fires on /clear, resume and compact, sometimes mid-turn.
            Hook::SessionStart if state == Starting => Idle,
            // Any event clears stuck, as output does, but the idle notice, which says nothing
            // of what the session does.
            Hook::SessionStart
            | Hook::PermissionRequest
            | Hook::PreSkillShellCommand
            | Hook::Other
                if state == Stuck =>
            {
                Working
            }
            Hook::UserPromptSubmit
            | Hook::PreModelRequest
            | Hook::PreToolUse
            | Hook::PostToolUse
            | Hook::PostToolUseFailure => Working,
            Hook::CodexPermissionRequest | Hook::GrokQuestion => WaitingForYou,
            // A session that is idle, or waits on a question already, is not waiting on a new
            // one: the question it waits on stays.
            Hook::Notification if matches!(state, Starting | Working | Stuck) => WaitingForYou,
            Hook::GrokWaitEnded if matches!(state, WaitingForYou | Stuck) => Working,
            Hook::Stop | Hook::StopFailure | Hook::Interrupt => Idle,
            Hook::StopAwaitingBackground => Working,
            Hook::IdlePrompt if matches!(state, Working | Stuck) => Idle,
            Hook::SessionStart
            | Hook::Notification
            | Hook::IdleNotice
            | Hook::PermissionRequest
            | Hook::PreSkillShellCommand
            | Hook::PostModelRequest
            | Hook::CodexSessionEnd
            | Hook::IdlePrompt
            | Hook::GrokWaitEnded
            | Hook::Other => state,
        },
        Event::Journal {
            state: Starting, ..
        } => state,
        Event::Journal {
            new_lines: false, ..
        } if state == Stuck => state,
        Event::Journal { state: read, .. } => read,
        Event::Output if state == Stuck => Working,
        Event::Stalled if state == Working => Stuck,
        Event::Output | Event::Stalled => state,
    }
}

#[cfg(test)]
mod tests {
    use SessionState::*;
    use foundry_proto::state::SessionState;

    use super::*;

    const HOOKS: [Hook; 13] = [
        Hook::SessionStart,
        Hook::UserPromptSubmit,
        Hook::PreToolUse,
        Hook::PostToolUse,
        Hook::Notification,
        Hook::IdleNotice,
        Hook::Stop,
        Hook::StopFailure,
        Hook::StopAwaitingBackground,
        Hook::SessionEnd,
        Hook::PermissionRequest,
        Hook::PreSkillShellCommand,
        Hook::Other,
    ];

    const STATES: [SessionState; 8] = [
        Starting,
        Working,
        WaitingForYou,
        Idle,
        Finished,
        Failed,
        Stuck,
        Unreachable,
    ];

    fn events() -> Vec<Event> {
        let mut events: Vec<Event> = HOOKS.iter().copied().map(Event::Hook).collect();
        events.extend([
            Event::Output,
            Event::Stalled,
            Event::Exited(Some(0)),
            Event::Exited(Some(3)),
            Event::Exited(None),
        ]);
        events
    }

    #[test]
    fn hook_names_map_to_their_hooks_and_unknown_names_to_other() {
        assert_eq!(Hook::from_name("SessionStart"), Hook::SessionStart);
        assert_eq!(Hook::from_name("UserPromptSubmit"), Hook::UserPromptSubmit);
        assert_eq!(Hook::from_name("PreToolUse"), Hook::PreToolUse);
        assert_eq!(Hook::from_name("PostToolUse"), Hook::PostToolUse);
        assert_eq!(Hook::from_name("Notification"), Hook::Notification);
        assert_eq!(Hook::from_name("Stop"), Hook::Stop);
        assert_eq!(Hook::from_name("SessionEnd"), Hook::SessionEnd);
        assert_eq!(
            Hook::from_name("PermissionRequest"),
            Hook::PermissionRequest
        );
        assert_eq!(
            Hook::from_name("PreSkillShellCommand"),
            Hook::PreSkillShellCommand
        );
        assert_eq!(Hook::from_name("PreCompact"), Hook::Other);
        assert_eq!(Hook::from_name(""), Hook::Other);
    }

    #[test]
    fn session_start_moves_starting_to_idle_and_changes_nothing_else() {
        assert_eq!(next_state(Starting, Event::Hook(Hook::SessionStart)), Idle);
        for state in [Working, WaitingForYou, Idle] {
            assert_eq!(next_state(state, Event::Hook(Hook::SessionStart)), state);
        }
    }

    #[test]
    fn any_hook_clears_stuck() {
        // The spec: stuck clears when output or an event arrives.
        for hook in [Hook::SessionStart, Hook::PermissionRequest, Hook::Other] {
            assert_eq!(next_state(Stuck, Event::Hook(hook)), Working, "{hook:?}");
        }
    }

    #[test]
    fn a_session_end_that_continues_is_not_an_end() {
        let payload = |reason: Option<&str>| {
            let mut v = serde_json::json!({"hook_event_name": "SessionEnd"});
            if let Some(reason) = reason {
                v["reason"] = reason.into();
            }
            Hook::from_payload(&v)
        };
        assert_eq!(payload(Some("clear")), Some(Hook::Other));
        assert_eq!(payload(Some("resume")), Some(Hook::Other));
        for reason in [
            None,
            Some("logout"),
            Some("other"),
            Some("prompt_input_exit"),
        ] {
            assert_eq!(payload(reason), Some(Hook::SessionEnd), "{reason:?}");
        }
        let named = |name: &str| Hook::from_payload(&serde_json::json!({"hook_event_name": name}));
        assert_eq!(named("Stop"), Some(Hook::Stop));
        let stop_resume = serde_json::json!({"hook_event_name": "Stop", "reason": "resume"});
        assert_eq!(Hook::from_payload(&stop_resume), Some(Hook::Stop));
        assert_eq!(named("Whatever"), Some(Hook::Other));
        assert_eq!(Hook::from_payload(&serde_json::json!({"a": 1})), None);
        assert_eq!(
            Hook::from_payload(&serde_json::json!({"hook_event_name": 7})),
            None
        );
    }

    #[test]
    fn prompts_and_tool_hooks_mean_working_from_every_live_state() {
        for hook in [Hook::UserPromptSubmit, Hook::PreToolUse, Hook::PostToolUse] {
            for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
                assert_eq!(next_state(state, Event::Hook(hook)), Working, "{hook:?}");
            }
        }
    }

    #[test]
    fn a_notification_means_waiting_only_while_the_agent_is_busy() {
        for state in [Starting, Working, Stuck] {
            assert_eq!(
                next_state(state, Event::Hook(Hook::Notification)),
                WaitingForYou
            );
        }
        // Claude Code also notifies after 60 seconds idle.
        for state in [Idle, WaitingForYou] {
            assert_eq!(next_state(state, Event::Hook(Hook::Notification)), state);
        }
    }

    #[test]
    fn claude_codes_idle_notice_is_its_own_hook_and_any_other_notification_is_not() {
        let notification = |extra: serde_json::Value| {
            let mut v = serde_json::json!({"hook_event_name": "Notification"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Hook::from_payload(&v)
        };
        // What 2.1.322 sends 60 seconds after a turn ends, once no background agent is at work.
        assert_eq!(
            notification(serde_json::json!({
                "message": "Claude is waiting for your input",
                "notification_type": "idle_prompt",
            })),
            Some(Hook::IdleNotice)
        );
        // The kind decides, whatever the words, and the words alone do too.
        assert_eq!(
            notification(serde_json::json!({"message": "x", "notification_type": "idle_prompt"})),
            Some(Hook::IdleNotice)
        );
        assert_eq!(
            notification(serde_json::json!({"message": "Claude is waiting for your input"})),
            Some(Hook::IdleNotice)
        );
        for asks in [
            serde_json::json!({"message": "Which branch?"}),
            serde_json::json!({
                "message": "Claude needs your permission to use Bash",
                "notification_type": "permission_prompt",
            }),
            serde_json::json!({"message": "Claude is waiting for your input now?"}),
            serde_json::json!({}),
        ] {
            assert_eq!(
                notification(asks.clone()),
                Some(Hook::Notification),
                "{asks}"
            );
        }
    }

    #[test]
    fn the_idle_notice_asks_nothing_and_changes_no_state() {
        for state in STATES {
            assert_eq!(next_state(state, Event::Hook(Hook::IdleNotice)), state);
        }
    }

    #[test]
    fn a_stop_that_reports_a_background_agent_at_work_is_its_own_hook() {
        let stop = |tasks: Option<serde_json::Value>| {
            let mut v =
                serde_json::json!({"hook_event_name": "Stop", "last_assistant_message": "x"});
            if let Some(tasks) = tasks {
                v["background_tasks"] = tasks;
            }
            Hook::from_payload(&v)
        };
        let task = |kind: &str, status: &str| serde_json::json!({"id": "t1", "type": kind, "status": status, "description": "d"});
        // What 2.1.322 sent for a turn that ended with a background shell and agent at work.
        let in_flight = serde_json::json!([
            {"id": "bace0o8xj", "type": "shell", "status": "running", "command": "sleep 20"},
            {"id": "a27d7d6b6", "type": "subagent", "status": "running", "agent_type": "general-purpose"},
        ]);
        assert_eq!(stop(Some(in_flight)), Some(Hook::StopAwaitingBackground));
        for (kind, status) in [("subagent", "pending"), ("workflow", "running")] {
            assert_eq!(
                stop(Some(serde_json::json!([task(kind, status)]))),
                Some(Hook::StopAwaitingBackground),
                "{kind} {status}"
            );
        }
        // Work that need never end, and wakes no one when it does, leaves the turn ended: a dev
        // server, a watcher, a monitor. So does an agent that is not at work.
        for (kind, status) in [
            ("shell", "running"),
            ("monitor", "running"),
            // Claude Code's own ambient work, which ends without telling the main thread.
            ("dream", "running"),
            ("auto-mode scan", "running"),
            ("subagent", "paused"),
            ("subagent", "completed"),
        ] {
            assert_eq!(
                stop(Some(serde_json::json!([task(kind, status)]))),
                Some(Hook::Stop),
                "{kind} {status}"
            );
        }
        // Nothing in flight, an older Claude Code that sends no list, and a list that is not one.
        for tasks in [
            Some(serde_json::json!([])),
            None,
            Some(serde_json::json!("x")),
        ] {
            assert_eq!(stop(tasks.clone()), Some(Hook::Stop), "{tasks:?}");
        }
    }

    #[test]
    fn a_session_is_at_rest_only_after_a_stop_that_lists_nothing_running_or_scheduled() {
        let after = |hook: &str, fields: serde_json::Value| {
            let mut payload = fields;
            payload["hook_event_name"] = hook.into();
            at_rest_after(Hook::from_payload(&payload).unwrap(), &payload)
        };
        for (kind, status, rest) in [
            ("shell", "running", false),
            ("shell", "pending", false),
            ("monitor", "running", false),
            ("subagent", "running", false),
            ("workflow", "running", false),
            ("teammate", "running", false),
            ("shell", "completed", true),
            ("monitor", "killed", true),
            ("dream", "running", true),
            ("auto-mode scan", "running", true),
        ] {
            let tasks = serde_json::json!([{"id": "t1", "type": kind, "status": status}]);
            assert_eq!(
                after("Stop", serde_json::json!({"background_tasks": tasks})),
                Some(rest),
                "{kind} {status}"
            );
        }
        for (fields, rest) in [
            (serde_json::json!({"background_tasks": []}), true),
            (
                serde_json::json!({"background_tasks": [], "session_crons": []}),
                true,
            ),
            (
                serde_json::json!({"background_tasks": [], "session_crons": [{"id": "c1"}]}),
                false,
            ),
            (serde_json::json!({}), false),
            (serde_json::json!({"background_tasks": "x"}), false),
        ] {
            for hook in ["Stop", "StopFailure"] {
                assert_eq!(after(hook, fields.clone()), Some(rest), "{hook} {fields}");
            }
        }
        for (hook, rest) in [
            ("UserPromptSubmit", Some(false)),
            ("PreToolUse", Some(false)),
            ("PostToolUse", Some(false)),
            ("SessionStart", None),
            ("Notification", None),
            ("PermissionRequest", None),
        ] {
            assert_eq!(after(hook, serde_json::json!({})), rest, "{hook}");
        }
    }

    #[test]
    fn a_stop_that_ends_on_its_result_line_is_a_plain_stop_whatever_is_in_flight() {
        let in_flight = serde_json::json!([
            {"id": "a1", "type": "subagent", "status": "running", "agent_type": "general-purpose"},
        ]);
        let stop = |message: &str| {
            Hook::from_payload(&serde_json::json!({
                "hook_event_name": "Stop",
                "last_assistant_message": message,
                "background_tasks": in_flight,
            }))
        };
        for said_its_last_word in [
            "built it\nFACTORY-DONE: https://github.com/o/r/pull/1",
            "Nothing to build.\nFACTORY-STOP: needs-info",
        ] {
            assert_eq!(
                stop(said_its_last_word),
                Some(Hook::Stop),
                "{said_its_last_word}"
            );
        }
        for still_at_work in [
            "The worker is still running.",
            "FACTORY-DONE: https://github.com/o/r/pull/1\nonce the worker ends",
        ] {
            assert_eq!(
                stop(still_at_work),
                Some(Hook::StopAwaitingBackground),
                "{still_at_work}"
            );
        }
    }

    #[test]
    fn a_stop_while_background_work_is_in_flight_leaves_the_session_working() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(
                next_state(state, Event::Hook(Hook::StopAwaitingBackground)),
                Working,
                "{state:?}"
            );
        }
    }

    #[test]
    fn stop_means_idle() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(next_state(state, Event::Hook(Hook::Stop)), Idle);
        }
    }

    #[test]
    fn session_end_means_finished() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(next_state(state, Event::Hook(Hook::SessionEnd)), Finished);
        }
    }

    #[test]
    fn an_other_hook_changes_nothing_but_stuck() {
        for state in STATES.into_iter().filter(|s| *s != Stuck) {
            assert_eq!(next_state(state, Event::Hook(Hook::Other)), state);
        }
    }

    /// A factory session's hook refuses every permission request, so the request asks nothing:
    /// only a `Notification` that follows it, when the dialog shows after all, makes the session
    /// wait.
    #[test]
    fn a_permission_request_changes_nothing_but_stuck() {
        for state in STATES.into_iter().filter(|s| *s != Stuck) {
            assert_eq!(
                next_state(state, Event::Hook(Hook::PermissionRequest)),
                state
            );
        }
    }

    #[test]
    fn output_clears_stuck_and_changes_nothing_else() {
        assert_eq!(next_state(Stuck, Event::Output), Working);
        for state in [Starting, Working, WaitingForYou, Idle, Finished, Failed] {
            assert_eq!(next_state(state, Event::Output), state);
        }
    }

    #[test]
    fn stalled_turns_working_into_stuck_and_changes_nothing_else() {
        assert_eq!(next_state(Working, Event::Stalled), Stuck);
        for state in [Starting, WaitingForYou, Idle, Stuck, Finished, Failed] {
            assert_eq!(next_state(state, Event::Stalled), state);
        }
    }

    #[test]
    fn an_exit_with_code_zero_finishes_and_any_other_exit_fails() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(next_state(state, Event::Exited(Some(0))), Finished);
            assert_eq!(next_state(state, Event::Exited(Some(3))), Failed);
            assert_eq!(next_state(state, Event::Exited(None)), Failed);
        }
    }

    #[test]
    fn failed_is_final() {
        for event in events() {
            assert_eq!(next_state(Failed, event), Failed, "{event:?}");
        }
    }

    #[test]
    fn finished_is_final_except_that_a_bad_exit_after_it_fails() {
        for event in events() {
            let want = match event {
                Event::Exited(Some(3) | None) => Failed,
                _ => Finished,
            };
            assert_eq!(next_state(Finished, event), want, "{event:?}");
        }
    }

    #[test]
    fn unreachable_in_is_unchanged() {
        for event in events() {
            assert_eq!(next_state(Unreachable, event), Unreachable, "{event:?}");
        }
    }

    mod stop_failure {
        use super::*;

        #[test]
        fn its_name_is_its_own_hook() {
            assert_eq!(Hook::from_name("StopFailure"), Hook::StopFailure);
            let payload = serde_json::json!({
                "hook_event_name": "StopFailure",
                "error": "rate_limit",
                "last_assistant_message": "API Error: Request rejected (429)",
            });
            assert_eq!(Hook::from_payload(&payload), Some(Hook::StopFailure));
        }

        #[test]
        fn one_that_reports_a_background_agent_at_work_is_read_as_a_stop_awaiting_it() {
            let failed = |tasks: serde_json::Value, message: &str| {
                Hook::from_payload(&serde_json::json!({
                    "hook_event_name": "StopFailure",
                    "error": "server_error",
                    "last_assistant_message": message,
                    "background_tasks": tasks,
                }))
            };
            let agent = serde_json::json!([
                {"id": "a1", "type": "subagent", "status": "running", "agent_type": "general-purpose"},
            ]);
            let shell = serde_json::json!([
                {"id": "b1", "type": "shell", "status": "running", "command": "sleep 20"},
            ]);
            assert_eq!(
                failed(agent.clone(), "API Error: 500"),
                Some(Hook::StopAwaitingBackground)
            );
            assert_eq!(failed(shell, "API Error: 500"), Some(Hook::StopFailure));
            assert_eq!(
                failed(serde_json::json!([]), "API Error: 500"),
                Some(Hook::StopFailure)
            );
            assert_eq!(
                failed(agent, "done\nFACTORY-STOP: stuck"),
                Some(Hook::StopFailure)
            );
        }

        #[test]
        fn a_working_session_becomes_idle() {
            assert_eq!(next_state(Working, Event::Hook(Hook::StopFailure)), Idle);
        }

        #[test]
        fn it_moves_every_state_as_stop_does() {
            for state in STATES {
                assert_eq!(
                    next_state(state, Event::Hook(Hook::StopFailure)),
                    next_state(state, Event::Hook(Hook::Stop)),
                    "{state:?}"
                );
            }
        }
    }

    #[test]
    fn the_owner_never_produces_unreachable() {
        for state in STATES.into_iter().filter(|s| *s != Unreachable) {
            for event in events() {
                assert_ne!(next_state(state, event), Unreachable, "{state:?} {event:?}");
            }
        }
    }

    mod hook_names {
        use super::*;

        mod readable_steps {
            use super::*;

            #[test]
            fn a_failed_tool_is_told_apart_by_name_and_counts_as_a_used_one() {
                let failed = Hook::from_name("PostToolUseFailure");
                assert_eq!(failed, Hook::PostToolUseFailure);
                assert_eq!(failed.name(), Some("PostToolUseFailure"));
                for state in STATES {
                    assert_eq!(
                        next_state(state, Event::Hook(failed)),
                        next_state(state, Event::Hook(Hook::PostToolUse)),
                        "{state:?}"
                    );
                }
                assert_eq!(
                    at_rest_after(failed, &serde_json::json!({})),
                    at_rest_after(Hook::PostToolUse, &serde_json::json!({}))
                );
            }
        }

        const NAMED: [Hook; 9] = [
            Hook::SessionStart,
            Hook::UserPromptSubmit,
            Hook::PreToolUse,
            Hook::PostToolUse,
            Hook::Notification,
            Hook::Stop,
            Hook::StopFailure,
            Hook::SessionEnd,
            Hook::PermissionRequest,
        ];

        #[test]
        fn each_named_hook_reads_back_from_its_name() {
            for hook in NAMED {
                let name = hook.name().unwrap();
                assert_eq!(Hook::from_name(name), hook, "{name}");
            }
            assert_eq!(Hook::StopFailure.name(), Some("StopFailure"));
        }

        #[test]
        fn a_hook_the_state_works_out_has_no_name_of_its_own() {
            for hook in [Hook::IdleNotice, Hook::StopAwaitingBackground, Hook::Other] {
                assert_eq!(hook.name(), None, "{hook:?}");
            }
            assert_eq!(Hook::from_name("Elicitation"), Hook::Other);
        }
    }
}

#[cfg(test)]
mod codex_events {
    use SessionState::*;
    use serde_json::{Value, json};

    use super::*;

    const LIVE: [SessionState; 5] = [Starting, Working, WaitingForYou, Idle, Stuck];

    mod recorded {
        pub const SESSION_START: &str =
            include_str!("../fixtures/codex/hooks/recorded/session_start.json");
        pub const USER_PROMPT_SUBMIT: &str =
            include_str!("../fixtures/codex/hooks/recorded/user_prompt_submit.json");
        pub const PRE_MODEL_REQUEST: &str =
            include_str!("../fixtures/codex/hooks/recorded/pre_model_request.json");
        pub const POST_MODEL_REQUEST: &str =
            include_str!("../fixtures/codex/hooks/recorded/post_model_request.json");
        pub const STOP: &str = include_str!("../fixtures/codex/hooks/recorded/stop.json");
        pub const PRE_TOOL_USE: &str =
            include_str!("../fixtures/codex/hooks/recorded/pre_tool_use.json");
        pub const POST_TOOL_USE: &str =
            include_str!("../fixtures/codex/hooks/recorded/post_tool_use.json");
        pub const PERMISSION_REQUEST: &str =
            include_str!("../fixtures/codex/hooks/recorded/permission_request.json");
        pub const INTERRUPT: &str = include_str!("../fixtures/codex/hooks/recorded/interrupt.json");
        pub const SESSION_END: &str =
            include_str!("../fixtures/codex/hooks/recorded/session_end.json");
    }

    fn payload(fixture: &str) -> Value {
        serde_json::from_str(fixture).unwrap()
    }

    #[test]
    fn every_fixture_is_a_payload_the_contract_page_records() {
        let page = include_str!("../../../../docs/codex-contract.md");
        let recordings: Vec<Value> = page
            .lines()
            .filter(|line| line.starts_with("{\"") && line.contains("\"hook_event_name\""))
            .map(payload)
            .collect();
        for fixture in [
            recorded::SESSION_START,
            recorded::USER_PROMPT_SUBMIT,
            recorded::PRE_MODEL_REQUEST,
            recorded::POST_MODEL_REQUEST,
            recorded::STOP,
            recorded::PRE_TOOL_USE,
            recorded::POST_TOOL_USE,
            recorded::PERMISSION_REQUEST,
            recorded::INTERRUPT,
            recorded::SESSION_END,
        ] {
            let fixture = payload(fixture);
            assert!(recordings.contains(&fixture), "not on the page: {fixture}");
        }
    }

    fn after(state: SessionState, payload: &Value) -> SessionState {
        next_state(
            state,
            Event::Hook(Hook::from_codex_payload(payload).unwrap()),
        )
    }

    fn every_live_state_becomes(fixture: &str, want: SessionState) {
        for state in LIVE {
            assert_eq!(after(state, &payload(fixture)), want, "{state:?} {fixture}");
        }
    }

    fn no_live_state_changes(payload: &Value) {
        for state in LIVE {
            assert_eq!(after(state, payload), state, "{payload}");
        }
    }

    #[test]
    fn session_start_is_idle_when_starting_and_ends_no_turn() {
        let start = payload(recorded::SESSION_START);
        assert_eq!(after(Starting, &start), Idle);
        for state in [Working, WaitingForYou, Idle] {
            assert_eq!(after(state, &start), state);
        }
    }

    #[test]
    fn a_prompt_a_model_request_and_a_tool_call_are_working() {
        every_live_state_becomes(recorded::USER_PROMPT_SUBMIT, Working);
        every_live_state_becomes(recorded::PRE_MODEL_REQUEST, Working);
        every_live_state_becomes(recorded::PRE_TOOL_USE, Working);
        every_live_state_becomes(recorded::POST_TOOL_USE, Working);
    }

    #[test]
    fn a_permission_request_waits_for_you() {
        every_live_state_becomes(recorded::PERMISSION_REQUEST, WaitingForYou);
    }

    #[test]
    fn a_question_that_is_not_an_approval_stays_working() {
        let mut asks = payload(recorded::PRE_TOOL_USE);
        asks["tool_name"] = json!("request_user_input_async");
        asks["tool_input"] = json!({"questions": [{"question": "Which colour?"}]});
        let mut asked = payload(recorded::POST_TOOL_USE);
        asked["tool_name"] = asks["tool_name"].clone();
        asked["tool_input"] = asks["tool_input"].clone();
        asked["tool_response"] = json!({"accepted": true});
        let mut waits = payload(recorded::PRE_TOOL_USE);
        waits["tool_name"] = json!("clocksleep");
        waits["tool_input"] = json!({"duration_ms": 43_200_000});
        let mut state = Working;
        for call in [asks, asked, waits] {
            state = after(state, &call);
            assert_eq!(state, Working, "{call}");
        }
    }

    #[test]
    fn a_stop_and_an_interrupt_are_idle() {
        every_live_state_becomes(recorded::STOP, Idle);
        every_live_state_becomes(recorded::INTERRUPT, Idle);
    }

    #[test]
    fn a_model_request_that_ended_changes_no_state_whatever_its_status() {
        let mut ended = payload(recorded::POST_MODEL_REQUEST);
        no_live_state_changes(&ended);
        for status in [json!("failed"), json!("cancelled"), Value::Null] {
            ended["status"] = status;
            no_live_state_changes(&ended);
        }
    }

    #[test]
    fn a_session_end_changes_no_state_and_only_an_exit_finishes() {
        let end = payload(recorded::SESSION_END);
        no_live_state_changes(&end);
        let idle = after(Idle, &end);
        let working = after(idle, &payload(recorded::USER_PROMPT_SUBMIT));
        assert_eq!(working, Working);
        assert_eq!(
            after(working, &payload(recorded::PERMISSION_REQUEST)),
            WaitingForYou
        );
        assert_eq!(after(working, &payload(recorded::STOP)), Idle);
        assert_eq!(next_state(idle, Event::Exited(Some(0))), Finished);
    }

    #[test]
    fn no_event_brings_back_a_session_that_ended_or_cannot_be_reached() {
        for fixture in [
            recorded::USER_PROMPT_SUBMIT,
            recorded::PERMISSION_REQUEST,
            recorded::INTERRUPT,
        ] {
            for state in [Finished, Failed, Unreachable] {
                assert_eq!(after(state, &payload(fixture)), state);
            }
        }
    }

    #[test]
    fn a_name_only_claude_uses_and_an_unknown_one_are_other_and_no_name_is_no_hook() {
        for name in ["Notification", "StopFailure", "PreSkillShellCommand", "New"] {
            let payload = json!({"hook_event_name": name, "error": "rate_limit"});
            assert_eq!(Hook::from_codex_payload(&payload), Some(Hook::Other));
        }
        assert_eq!(Hook::from_codex_payload(&json!({"cwd": "/w"})), None);
    }

    #[test]
    fn claude_keeps_its_own_meaning_of_every_name() {
        let claude = |fixture: &str| Hook::from_payload(&payload(fixture));
        assert_eq!(claude(recorded::SESSION_END), Some(Hook::SessionEnd));
        assert_eq!(
            claude(recorded::PERMISSION_REQUEST),
            Some(Hook::PermissionRequest)
        );
        for fixture in [
            recorded::PRE_MODEL_REQUEST,
            recorded::POST_MODEL_REQUEST,
            recorded::INTERRUPT,
        ] {
            assert_eq!(claude(fixture), Some(Hook::Other));
        }
    }
}

#[cfg(test)]
mod antigravity_journal {
    use SessionState::*;

    use super::*;

    fn read(state: SessionState, says: SessionState, new_lines: bool) -> SessionState {
        next_state(
            state,
            Event::Journal {
                state: says,
                new_lines,
            },
        )
    }

    #[test]
    fn a_live_session_takes_the_state_the_reader_says() {
        for state in [Starting, Working, WaitingForYou, Idle] {
            for says in [Working, WaitingForYou, Idle] {
                for new_lines in [true, false] {
                    assert_eq!(read(state, says, new_lines), says, "{state:?} {says:?}");
                }
            }
        }
    }

    #[test]
    fn a_journal_with_no_activity_yet_changes_no_state() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(read(state, Starting, true), state);
        }
    }

    #[test]
    fn a_stuck_session_takes_the_state_only_of_a_new_line() {
        for says in [Working, WaitingForYou, Idle] {
            assert_eq!(read(Stuck, says, true), says);
            assert_eq!(read(Stuck, says, false), Stuck);
        }
    }

    #[test]
    fn an_ended_or_unreachable_session_is_left_as_it_is() {
        for state in [Finished, Failed, Unreachable] {
            for says in [Starting, Working, WaitingForYou, Idle] {
                assert_eq!(read(state, says, true), state);
            }
        }
    }
}

#[cfg(test)]
mod grok_idle_prompt {
    use SessionState::*;

    use super::*;

    fn after(state: SessionState) -> SessionState {
        next_state(state, Event::Hook(Hook::IdlePrompt))
    }

    #[test]
    fn a_working_or_stuck_session_is_idle() {
        for state in [Working, Stuck] {
            assert_eq!(after(state), Idle, "{state:?}");
        }
    }

    #[test]
    fn a_session_in_any_other_state_stays_in_it() {
        for state in [Starting, WaitingForYou, Idle, Finished, Failed, Unreachable] {
            assert_eq!(after(state), state);
        }
    }

    #[test]
    fn it_says_nothing_of_whether_the_session_is_at_rest() {
        let payload = serde_json::json!({"background_tasks": [], "session_crons": []});
        assert_eq!(at_rest_after(Hook::IdlePrompt, &payload), None);
    }

    #[test]
    fn claudes_idle_notice_still_changes_no_state() {
        let claude = serde_json::json!({
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
            "message": IDLE_MESSAGE,
        });
        let hook = Hook::from_payload(&claude).unwrap();
        assert_eq!(hook, Hook::IdleNotice);
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(next_state(state, Event::Hook(hook)), state);
        }
    }
}

#[cfg(test)]
mod grok_question {
    use SessionState::*;

    use super::*;

    #[test]
    fn a_live_session_waits_for_the_person_even_when_it_was_idle() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            let next = next_state(state, Event::Hook(Hook::GrokQuestion));
            assert_eq!(next, WaitingForYou, "{state:?}");
        }
    }

    #[test]
    fn a_session_that_is_over_or_out_of_reach_stays_so() {
        for state in [Finished, Failed, Unreachable] {
            assert_eq!(next_state(state, Event::Hook(Hook::GrokQuestion)), state);
        }
    }

    #[test]
    fn the_session_is_not_at_rest() {
        let payload = serde_json::json!({});
        assert_eq!(at_rest_after(Hook::GrokQuestion, &payload), Some(false));
    }
}

#[cfg(test)]
mod grok_wait_ended {
    use SessionState::*;

    use super::*;

    fn after(state: SessionState) -> SessionState {
        next_state(state, Event::Hook(Hook::GrokWaitEnded))
    }

    #[test]
    fn a_session_that_waits_or_is_stuck_is_working() {
        for state in [WaitingForYou, Stuck] {
            assert_eq!(after(state), Working, "{state:?}");
        }
    }

    #[test]
    fn a_session_in_any_other_state_stays_in_it() {
        for state in [Starting, Working, Idle, Finished, Failed, Unreachable] {
            assert_eq!(after(state), state);
        }
    }

    #[test]
    fn it_says_nothing_of_whether_the_session_is_at_rest() {
        let payload = serde_json::json!({});
        assert_eq!(at_rest_after(Hook::GrokWaitEnded, &payload), None);
    }
}
