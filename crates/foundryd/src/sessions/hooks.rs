//! `POST /hooks/{session}`: where Claude Code's hooks, and the fake agent's, post their events.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use foundry_proto::factory::AtLimit;
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;
use tokio::time::Instant;

use super::brief::acts_on;
use super::claude::TurnEnd;
use super::state::{Event, Hook, at_rest_after};
use super::{Backoff, Inner, Live, lock};

/// How long a hook whose record cannot be written is tried again for, with a growing wait. No
/// try starts after it, so the answer usually reaches the hook command within the 5 seconds it
/// waits; a store that is slow to answer can make it later.
const KEEP_TRYING_FOR: Duration = Duration::from_secs(3);

/// Takes one hook call. Only loopback callers, and only with the session's own token, change
/// anything: a caller from another address, an unknown session and a wrong token all get 403,
/// and none of them is told which it was. Warnings name the session or the peer address, never
/// a token. A hook the store does not take is tried again for [`KEEP_TRYING_FOR`], then is 500.
/// The hook is applied in a task of its own: a caller that stops waiting drops this request,
/// and that must not stop a write between the record and the state kept in memory.
pub(super) async fn hook(
    State(inner): State<Arc<Inner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(session): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    if !peer.ip().to_canonical().is_loopback() {
        tracing::warn!(peer = %peer, "hook refused: not from this machine");
        return StatusCode::FORBIDDEN;
    }
    let Some(live) = session
        .parse::<uuid::Uuid>()
        .ok()
        .and_then(|id| inner.live(SessionId(id)))
    else {
        tracing::warn!(session = %session, "hook refused: no such session or wrong token");
        return StatusCode::FORBIDDEN;
    };
    let wanted = format!("Bearer {}", live.token);
    let presented = headers.get(AUTHORIZATION).map_or(&[][..], |v| v.as_bytes());
    if !ct_eq(presented, wanted.as_bytes()) {
        tracing::warn!(session = %session, "hook refused: no such session or wrong token");
        return StatusCode::FORBIDDEN;
    }
    let payload = serde_json::from_slice::<serde_json::Value>(&body).ok();
    let Some((payload, hook)) = payload.and_then(|p| Hook::from_payload(&p).map(|hook| (p, hook)))
    else {
        return StatusCode::BAD_REQUEST;
    };
    note(&inner, &live, &payload);
    let text = text_of(hook, &payload);
    let ending = Ending::of(hook, &payload);
    let api_error = ending
        .as_ref()
        .and_then(Ending::api_error)
        .map(str::to_owned);
    let ended = ending.as_ref().and_then(Ending::turn);
    let at_rest = at_rest_after(hook, &payload);
    let prompted = prompted_of(hook, &payload);
    let said = Said {
        text,
        api_error,
        prompted,
    };
    tokio::spawn(async move {
        let give_up_at = Instant::now() + KEEP_TRYING_FOR;
        let status = apply(&inner, &live, hook, &said, at_rest, give_up_at).await;
        match ended {
            Some(end) if status == StatusCode::NO_CONTENT => {
                mark_account(&inner, &live, end, give_up_at).await
            }
            _ => status,
        }
    })
    .await
    .unwrap_or_else(|error| {
        tracing::error!(session = %session, %error, "hook not recorded");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

/// The text a hook carries that is kept whole for a factory session: a `Stop`'s or `StopFailure`'s
/// `last_assistant_message`, a `Notification`'s `message`, and the call a `PermissionRequest`
/// asks about or a `PreToolUse` makes, in the same words ([`asked`]), empty when absent.
fn text_of(hook: Hook, payload: &serde_json::Value) -> String {
    let key = match hook {
        Hook::Stop | Hook::StopAwaitingBackground | Hook::StopFailure => "last_assistant_message",
        Hook::Notification => "message",
        Hook::PermissionRequest | Hook::PreToolUse => return asked(payload),
        _ => return String::new(),
    };
    payload
        .get(key)
        .and_then(|text| text.as_str())
        .unwrap_or_default()
        .to_owned()
}

struct Prompted {
    conversation: String,
    transcript: Option<String>,
}

struct Said {
    text: String,
    api_error: Option<String>,
    prompted: Option<Prompted>,
}

fn prompted_of(hook: Hook, payload: &serde_json::Value) -> Option<Prompted> {
    if hook != Hook::UserPromptSubmit {
        return None;
    }
    let conversation = payload.get("session_id")?.as_str()?;
    if conversation.is_empty() || conversation.starts_with('-') {
        return None;
    }
    let transcript = payload
        .get("transcript_path")
        .and_then(|path| path.as_str())
        .filter(|path| !path.is_empty());
    Some(Prompted {
        conversation: conversation.to_owned(),
        transcript: transcript.map(str::to_owned),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Ending {
    Completed,
    Failed { error: String, agent_at_work: bool },
}

impl Ending {
    fn of(hook: Hook, payload: &serde_json::Value) -> Option<Self> {
        let text = |key: &str| payload.get(key).and_then(|value| value.as_str());
        match Hook::from_name(text("hook_event_name")?) {
            Hook::Stop => Some(Self::Completed),
            Hook::StopFailure => Some(Self::Failed {
                error: text("error").unwrap_or("unknown").to_owned(),
                agent_at_work: hook == Hook::StopAwaitingBackground,
            }),
            _ => None,
        }
    }

    fn turn(&self) -> Option<TurnEnd> {
        match self {
            Self::Completed => Some(TurnEnd::Completed),
            Self::Failed { error, .. } if error == RATE_LIMIT => Some(TurnEnd::RateLimited),
            Self::Failed { .. } => None,
        }
    }

    fn api_error(&self) -> Option<&str> {
        match self {
            Self::Failed {
                error,
                agent_at_work: false,
            } => Some(error),
            _ => None,
        }
    }
}

/// What a `PermissionRequest` asks about, one fact a line: `Tool:` and the tool's name, then
/// `Command:` and a `Bash` command, or `Input:` and what another tool acts on ([`acts_on`], as
/// the brief shows a call), or `Input fields:` and only the names of its input's fields when it
/// names none of those, since the values can be anything, then `Asked by:` when a subagent made
/// the call.
fn asked(payload: &serde_json::Value) -> String {
    let field = |key: &str| {
        payload
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|text| !text.is_empty())
    };
    let name = field("tool_name").unwrap_or("unknown");
    let mut lines = vec![format!("Tool: {name}")];
    if let Some(input) = payload.get("tool_input").filter(|input| !input.is_null()) {
        lines.push(match acts_on(name, input).filter(|on| !on.is_empty()) {
            Some(command) if name == "Bash" => format!("Command: {command}"),
            Some(on) => format!("Input: {on}"),
            None => {
                let keys: Vec<&str> = input
                    .as_object()
                    .map(|fields| fields.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                format!("Input fields: {}", keys.join(", "))
            }
        });
    }
    if let Some(kind) = field("agent_type") {
        lines.push(format!("Asked by: a {kind} subagent"));
    }
    lines.join("\n")
}

/// Takes `payload` into the session's brief, with every live session's token and what it was
/// given (its gateway key and, on a factory session, `GH_TOKEN`) hidden in what it keeps. Those
/// are held in memory, so a hook never reads the secret store.
fn note(inner: &Inner, live: &Live, payload: &serde_json::Value) {
    let memory = inner.live_secrets();
    let secrets: Vec<&str> = memory.iter().map(String::as_str).collect();
    lock(&live.brief).note(payload, &secrets, crate::wall::system_ms());
}

/// Applies `hook` until the store takes it, for [`KEEP_TRYING_FOR`]. A factory session's hook is
/// prepared once; a person's prompt also records its conversation, transcript and missing folder.
async fn apply(
    inner: &Inner,
    live: &Arc<Live>,
    hook: Hook,
    said: &Said,
    at_rest: Option<bool>,
    give_up_at: Instant,
) -> StatusCode {
    let mut backoff = Backoff::new();
    let mut prepared = false;
    let mut stepped = None;
    let factory = lock(&inner.factory).marks.contains_key(&live.id);
    let captured = match &said.prompted {
        Some(prompted) if factory && live.body.lock().await.run.is_some() => Some(prompted),
        _ => None,
    };
    loop {
        let kept = match at_rest {
            Some(at_rest) => inner.mark_at_rest(live, at_rest).await,
            None => Ok(()),
        };
        let tried = if let Err(error) = kept {
            Err(error)
        } else if factory {
            step_and_capture(
                inner,
                live,
                hook,
                said,
                captured,
                &mut prepared,
                &mut stepped,
            )
            .await
        } else if let Some(prompted) = &said.prompted {
            inner
                .prompted(live, &prompted.conversation, prompted.transcript.as_deref())
                .await
        } else {
            inner.event(live, Event::Hook(hook)).await
        };
        let error = match tried {
            Ok(_) => return StatusCode::NO_CONTENT,
            Err(error) => error,
        };
        if !again(&mut backoff, give_up_at, live.id, &error).await {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
}

async fn step_and_capture(
    inner: &Inner,
    live: &Arc<Live>,
    hook: Hook,
    said: &Said,
    captured: Option<&Prompted>,
    prepared: &mut bool,
    stepped: &mut Option<SessionState>,
) -> Result<SessionState, super::SessionError> {
    let state = match *stepped {
        Some(state) => state,
        None => {
            inner
                .hook_step(live, hook, &said.text, said.api_error.as_deref(), prepared)
                .await?
        }
    };
    *stepped = Some(state);
    if let Some(prompted) = captured {
        inner
            .capture(live, &prompted.conversation, prompted.transcript.as_deref())
            .await?;
    }
    Ok(state)
}

async fn again(
    backoff: &mut Backoff,
    give_up_at: Instant,
    session: SessionId,
    error: &super::SessionError,
) -> bool {
    let wait = backoff.next_wait();
    if Instant::now() + wait >= give_up_at {
        tracing::error!(session = %session, %error, "hook not recorded");
        return false;
    }
    if backoff.first_failure() {
        tracing::warn!(session = %session, %error, "hook not recorded; trying again");
    }
    tokio::time::sleep(wait).await;
    true
}

const RATE_LIMIT: &str = "rate_limit";

fn limit_by(session: SessionId, name: Option<&str>) -> AtLimit {
    let name = name.filter(|name| !name.is_empty()).map_or_else(
        || session.to_string().chars().take(8).collect(),
        str::to_owned,
    );
    AtLimit { session, name }
}

async fn mark_account(inner: &Inner, live: &Live, end: TurnEnd, give_up_at: Instant) -> StatusCode {
    let (on, by) = {
        let body = live.body.lock().await;
        let Some(on) = body.account.clone() else {
            return StatusCode::NO_CONTENT;
        };
        (on, limit_by(body.id, body.name.as_deref()))
    };
    let mut backoff = Backoff::new();
    loop {
        let error = match inner.login.turn_ended(&on, end, &by).await {
            Ok(()) => return StatusCode::NO_CONTENT,
            Err(error) => error,
        };
        if !again(&mut backoff, give_up_at, live.id, &error).await {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
    }
}

/// Whether `a` and `b` are equal bytes, taking the same time for any two of one length.
pub(super) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    fn asked(payload: serde_json::Value) -> String {
        text_of(Hook::PermissionRequest, &payload)
    }

    #[test]
    fn a_permission_request_keeps_the_tool_and_its_command() {
        assert_eq!(
            asked(json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "Bash",
                "tool_input": {"command": "rm -rf \"$(cat .factory/warp-dir)\"", "description": "Clean up"},
                "permission_suggestions": [],
            })),
            "Tool: Bash\nCommand: rm -rf \"$(cat .factory/warp-dir)\""
        );
    }

    #[test]
    fn a_permission_request_from_a_subagent_says_which_kind_asked() {
        assert_eq!(
            asked(json!({
                "tool_name": "Bash",
                "tool_input": {"command": "cd $W && python3 - <<'EOF'\nprint(1)\nEOF"},
                "agent_id": "a2b86f9ab36581028",
                "agent_type": "general-purpose",
            })),
            "Tool: Bash\nCommand: cd $W && python3 - <<'EOF'\nprint(1)\nEOF\nAsked by: a general-purpose subagent"
        );
    }

    #[test]
    fn a_permission_request_for_another_tool_keeps_what_it_acts_on() {
        assert_eq!(
            asked(
                json!({"tool_name": "Write", "tool_input": {"file_path": "/w/.claude/settings.json", "content": "{}"}})
            ),
            "Tool: Write\nInput: /w/.claude/settings.json"
        );
        assert_eq!(
            asked(
                json!({"tool_name": "WebFetch", "tool_input": {"url": "https://example.com", "prompt": "read"}})
            ),
            "Tool: WebFetch\nInput: https://example.com"
        );
        // What a tool acts on is chosen by its name, as the brief shows a call: a Grep's
        // pattern, not the folder it searches.
        assert_eq!(
            asked(json!({"tool_name": "Grep", "tool_input": {"pattern": "TODO", "path": "src"}})),
            "Tool: Grep\nInput: TODO"
        );
        // A tool whose input has none of the known fields names only its fields, never their
        // values, which can hold anything.
        assert_eq!(
            asked(
                json!({"tool_name": "mcp__x__deploy", "tool_input": {"endpoint": "e", "api_key": "sk-live-1"}})
            ),
            "Tool: mcp__x__deploy\nInput fields: api_key, endpoint"
        );
        // A payload with no tool says so rather than nothing.
        assert_eq!(
            asked(json!({"hook_event_name": "PermissionRequest"})),
            "Tool: unknown"
        );
    }

    mod stop_failure {
        use super::*;

        fn failed(error: Option<&str>) -> serde_json::Value {
            let mut payload = json!({
                "hook_event_name": "StopFailure",
                "last_assistant_message": "API Error: Request rejected (429)",
                "error_details": "All credentials are cooling down",
            });
            if let Some(error) = error {
                payload["error"] = error.into();
            }
            payload
        }

        fn api_error_of(payload: &serde_json::Value) -> Option<String> {
            let hook = Hook::from_payload(payload).unwrap();
            Ending::of(hook, payload).and_then(|ending| ending.api_error().map(str::to_owned))
        }

        #[test]
        fn keeps_the_last_message_and_the_error() {
            let payload = failed(Some("rate_limit"));
            assert_eq!(
                text_of(Hook::StopFailure, &payload),
                "API Error: Request rejected (429)"
            );
            assert_eq!(api_error_of(&payload).as_deref(), Some("rate_limit"));
        }

        #[test]
        fn a_failure_that_names_no_error_is_still_one() {
            assert_eq!(api_error_of(&failed(None)).as_deref(), Some("unknown"));
        }

        #[test]
        fn one_that_leaves_a_background_agent_at_work_has_no_api_error() {
            let mut payload = failed(Some("server_error"));
            payload["background_tasks"] =
                json!([{"id": "a1", "type": "subagent", "status": "running"}]);
            let hook = Hook::from_payload(&payload).unwrap();
            assert_eq!(api_error_of(&payload), None);
            assert_eq!(text_of(hook, &payload), "API Error: Request rejected (429)");
        }

        #[test]
        fn no_other_hook_has_an_api_error() {
            for event in ["Stop", "Notification", "UserPromptSubmit"] {
                let mut payload = failed(Some("rate_limit"));
                payload["hook_event_name"] = event.into();
                assert_eq!(api_error_of(&payload), None, "{event}");
                payload["background_tasks"] =
                    json!([{"id": "a1", "type": "subagent", "status": "running"}]);
                assert_eq!(
                    api_error_of(&payload),
                    None,
                    "{event} with an agent at work"
                );
            }
        }
    }

    #[test]
    fn ct_eq_is_true_only_for_equal_bytes() {
        assert!(ct_eq(b"", b""));
        assert!(ct_eq(b"Bearer abc", b"Bearer abc"));
        assert!(!ct_eq(b"Bearer abc", b"Bearer abd"));
        assert!(!ct_eq(b"Bearer abc", b"Bearer ab"));
        assert!(!ct_eq(b"Bearer ab", b"Bearer abc"));
        assert!(!ct_eq(b"a", b""));
    }
}

#[cfg(test)]
mod at_limit {
    use foundry_proto::ids::SessionId;
    use serde_json::json;

    use super::*;

    const AT_WORK: &str = r#"[{"id": "a1", "type": "subagent", "status": "running"}]"#;

    fn ended(event: &str, error: Option<&str>, at_work: bool) -> Option<TurnEnd> {
        let mut payload = json!({"hook_event_name": event, "last_assistant_message": "x"});
        if let Some(error) = error {
            payload["error"] = error.into();
        }
        if at_work {
            payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
        }
        Ending::of(Hook::from_payload(&payload).unwrap(), &payload).and_then(|ending| ending.turn())
    }

    #[test]
    fn a_rate_limit_with_an_agent_at_work_is_one_failure_that_marks_the_account_and_holds_its_api_error_while_the_agent_works()
     {
        let mut payload = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
        let hook = Hook::from_payload(&payload).unwrap();
        let ending = Ending::of(hook, &payload).unwrap();

        assert_eq!(hook, Hook::StopAwaitingBackground);
        assert_eq!(
            ending,
            Ending::Failed {
                error: RATE_LIMIT.to_owned(),
                agent_at_work: true,
            }
        );
        assert_eq!(ending.turn(), Some(TurnEnd::RateLimited));
        assert_eq!(ending.api_error(), None);
    }

    #[test]
    fn a_rate_limit_with_nothing_at_work_is_one_failure_that_marks_the_account_and_is_its_api_error()
     {
        let payload = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        let hook = Hook::from_payload(&payload).unwrap();
        let ending = Ending::of(hook, &payload).unwrap();

        assert_eq!(
            ending,
            Ending::Failed {
                error: RATE_LIMIT.to_owned(),
                agent_at_work: false,
            }
        );
        assert_eq!(ending.turn(), Some(TurnEnd::RateLimited));
        assert_eq!(ending.api_error(), Some(RATE_LIMIT));
    }

    #[test]
    fn a_stop_is_one_completed_ending_with_no_api_error_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            let mut payload = json!({"hook_event_name": "Stop", "error": "rate_limit"});
            if at_work {
                payload["background_tasks"] = serde_json::from_str(AT_WORK).unwrap();
            }
            let ending = Ending::of(Hook::from_payload(&payload).unwrap(), &payload).unwrap();

            assert_eq!(ending, Ending::Completed, "{at_work}");
            assert_eq!(ending.api_error(), None, "{at_work}");
        }
    }

    #[test]
    fn a_rate_limit_stop_failure_is_a_rate_limited_turn_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            assert_eq!(
                ended("StopFailure", Some("rate_limit"), at_work),
                Some(TurnEnd::RateLimited),
                "{at_work}"
            );
        }
    }

    #[test]
    fn another_stop_failure_ends_no_turn_with_or_without_an_agent_at_work() {
        for error in [
            None,
            Some("unknown"),
            Some("server_error"),
            Some("authentication_failed"),
            Some("rate_limited"),
        ] {
            for at_work in [false, true] {
                assert_eq!(
                    ended("StopFailure", error, at_work),
                    None,
                    "{error:?} {at_work}"
                );
            }
        }
    }

    #[test]
    fn a_stop_is_a_completed_turn_with_or_without_an_agent_at_work() {
        for at_work in [false, true] {
            assert_eq!(
                ended("Stop", None, at_work),
                Some(TurnEnd::Completed),
                "{at_work}"
            );
        }
    }

    #[test]
    fn a_prompt_or_tool_hook_ends_no_turn() {
        for event in [
            "UserPromptSubmit",
            "PreToolUse",
            "SessionStart",
            "Notification",
        ] {
            assert_eq!(ended(event, Some("rate_limit"), false), None, "{event}");
        }
    }

    #[test]
    fn the_session_is_named_by_its_name_or_else_its_short_id() {
        let id = SessionId::random();

        assert_eq!(
            limit_by(id, Some("fix-login-redirect")),
            AtLimit {
                session: id,
                name: "fix-login-redirect".into()
            }
        );
        assert_eq!(limit_by(id, None).name, id.to_string()[..8]);
        assert_eq!(limit_by(id, Some("")).name, id.to_string()[..8]);
    }
}
