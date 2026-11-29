//! The rules that turn what a session's agent does into the session's state. Pure: no clock,
//! no I/O, so every row of the spec's state table is a unit test.

use foundry_proto::state::SessionState;

/// What Claude Code says in the notice it sends a minute after a turn ends, once no background
/// agent of the session is at work. It asks nothing.
pub const IDLE_MESSAGE: &str = "Claude is waiting for your input";

/// The `notification_type` of that notice.
const IDLE_KIND: &str = "idle_prompt";

/// A Claude Code hook event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    /// A notification that asks something: a permission prompt, or any other message.
    Notification,
    /// Claude Code's notice that the session has been idle for a minute: a `Notification` of
    /// kind `idle_prompt`, or one that says [`IDLE_MESSAGE`]. It asks nothing.
    IdleNotice,
    Stop,
    /// A subagent of the session began, in the background or not.
    SubagentStart,
    /// A subagent of the session ended its turn.
    SubagentStop,
    SessionEnd,
    /// Any event the session state does not depend on.
    Other,
}

impl Hook {
    /// The hook a `hook_event_name` names. An unknown name is [`Hook::Other`].
    pub fn from_name(name: &str) -> Self {
        match name {
            "SessionStart" => Self::SessionStart,
            "UserPromptSubmit" => Self::UserPromptSubmit,
            "PreToolUse" => Self::PreToolUse,
            "PostToolUse" => Self::PostToolUse,
            "Notification" => Self::Notification,
            "Stop" => Self::Stop,
            "SubagentStart" => Self::SubagentStart,
            "SubagentStop" => Self::SubagentStop,
            "SessionEnd" => Self::SessionEnd,
            _ => Self::Other,
        }
    }

    /// The hook a posted payload is, or `None` when it names none. `SessionEnd` with reason
    /// `clear` or `resume` is [`Hook::Other`]: on `/clear` and `/resume` Claude Code sends it,
    /// then `SessionStart` with the same word as its source, and keeps running. A
    /// `Notification` of kind `idle_prompt`, or one that says [`IDLE_MESSAGE`], is
    /// [`Hook::IdleNotice`].
    pub fn from_payload(payload: &serde_json::Value) -> Option<Self> {
        let hook = Self::from_name(payload.get("hook_event_name")?.as_str()?);
        let text = |key: &str| payload.get(key).and_then(|v| v.as_str());
        let continues = matches!(text("reason"), Some("clear" | "resume"));
        let idle =
            text("notification_type") == Some(IDLE_KIND) || text("message") == Some(IDLE_MESSAGE);
        Some(match hook {
            Self::SessionEnd if continues => Self::Other,
            Self::Notification if idle => Self::IdleNotice,
            hook => hook,
        })
    }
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
            // Any event clears stuck, as output does.
            Hook::SessionStart
            | Hook::IdleNotice
            | Hook::SubagentStart
            | Hook::SubagentStop
            | Hook::Other
                if state == Stuck =>
            {
                Working
            }
            Hook::UserPromptSubmit | Hook::PreToolUse | Hook::PostToolUse => Working,
            // A session that is idle, or waits on a question already, is not waiting on a new
            // one: the question it waits on stays.
            Hook::Notification if matches!(state, Starting | Working | Stuck) => WaitingForYou,
            Hook::Stop => Idle,
            Hook::SessionStart
            | Hook::Notification
            | Hook::IdleNotice
            | Hook::SubagentStart
            | Hook::SubagentStop
            | Hook::Other => state,
        },
        Event::Output if state == Stuck => Working,
        Event::Stalled if state == Working => Stuck,
        Event::Output | Event::Stalled => state,
    }
}

/// As [`next_state`], for a session that has a subagent of its own at work when
/// `subagents_at_work`. Its `Stop` ends only the main thread's turn: Claude Code holds the idle
/// notice back while a background agent works, and tells the main thread when the agent ends,
/// so the session works on until a `Stop` comes with no subagent at work.
pub fn next_state_with_subagents(
    state: SessionState,
    event: Event,
    subagents_at_work: bool,
) -> SessionState {
    let next = next_state(state, event);
    if subagents_at_work && event == Event::Hook(Hook::Stop) && next == SessionState::Idle {
        SessionState::Working
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use SessionState::*;
    use foundry_proto::state::SessionState;

    use super::*;

    const HOOKS: [Hook; 11] = [
        Hook::SessionStart,
        Hook::UserPromptSubmit,
        Hook::PreToolUse,
        Hook::PostToolUse,
        Hook::Notification,
        Hook::IdleNotice,
        Hook::Stop,
        Hook::SubagentStart,
        Hook::SubagentStop,
        Hook::SessionEnd,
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
        for hook in [Hook::SessionStart, Hook::Other] {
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
    fn the_idle_notice_asks_nothing_from_any_state() {
        for state in [Starting, Working, WaitingForYou, Idle] {
            assert_eq!(next_state(state, Event::Hook(Hook::IdleNotice)), state);
        }
        // As any event does, it clears stuck.
        assert_eq!(next_state(Stuck, Event::Hook(Hook::IdleNotice)), Working);
    }

    #[test]
    fn subagent_hooks_are_named_and_change_nothing_but_stuck() {
        assert_eq!(Hook::from_name("SubagentStart"), Hook::SubagentStart);
        assert_eq!(Hook::from_name("SubagentStop"), Hook::SubagentStop);
        for hook in [Hook::SubagentStart, Hook::SubagentStop] {
            for state in STATES.into_iter().filter(|s| *s != Stuck) {
                assert_eq!(next_state(state, Event::Hook(hook)), state, "{hook:?}");
            }
            assert_eq!(next_state(Stuck, Event::Hook(hook)), Working, "{hook:?}");
        }
    }

    #[test]
    fn a_stop_while_the_sessions_own_subagents_work_leaves_it_working() {
        for state in [Starting, Working, WaitingForYou, Idle, Stuck] {
            assert_eq!(
                next_state_with_subagents(state, Event::Hook(Hook::Stop), true),
                Working,
                "{state:?}"
            );
            assert_eq!(
                next_state_with_subagents(state, Event::Hook(Hook::Stop), false),
                Idle,
                "{state:?}"
            );
        }
    }

    #[test]
    fn subagents_at_work_change_no_other_rule() {
        for state in STATES {
            for event in events() {
                if event == Event::Hook(Hook::Stop) && is_live(state) {
                    continue;
                }
                assert_eq!(
                    next_state_with_subagents(state, event, true),
                    next_state(state, event),
                    "{state:?} {event:?}"
                );
            }
        }
    }

    /// Whether `state` is one a hook can still move.
    fn is_live(state: SessionState) -> bool {
        !matches!(state, Finished | Failed | Unreachable)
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

    #[test]
    fn the_owner_never_produces_unreachable() {
        for state in STATES.into_iter().filter(|s| *s != Unreachable) {
            for event in events() {
                assert_ne!(next_state(state, event), Unreachable, "{state:?} {event:?}");
            }
        }
    }
}
