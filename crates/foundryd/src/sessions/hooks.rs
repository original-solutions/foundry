//! `POST /hooks/{session}`: where Claude Code's hooks, and the fake agent's, post their events.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use foundry_proto::factory::{AccountRecord, AccountStatus, AtLimit, FactoryBody};
use foundry_proto::ids::SessionId;
use foundry_proto::record::SessionAccount;

use super::brief::acts_on;
use super::claude::live_here;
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
    let api_error = api_error_of(hook, &payload);
    let at_rest = at_rest_after(hook, &payload);
    let prompted = prompted_of(hook, &payload);
    let said = Said {
        text,
        api_error,
        prompted,
    };
    tokio::spawn(async move {
        let status = apply(&inner, &live, hook, &said, at_rest).await;
        mark_account(&inner, &live, hook, said.api_error.as_deref()).await;
        status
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

fn api_error_of(hook: Hook, payload: &serde_json::Value) -> Option<String> {
    if hook != Hook::StopFailure {
        return None;
    }
    let error = payload.get("error").and_then(|error| error.as_str());
    Some(error.unwrap_or("unknown").to_owned())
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
    lock(&live.brief).note(payload, &secrets, super::wall_ms());
}

/// Applies `hook` until the store takes it, for [`KEEP_TRYING_FOR`]. A factory session's hook is
/// prepared once; a person's prompt also records its conversation, transcript and missing folder.
async fn apply(
    inner: &Inner,
    live: &Arc<Live>,
    hook: Hook,
    said: &Said,
    at_rest: Option<bool>,
) -> StatusCode {
    let give_up_at = tokio::time::Instant::now() + KEEP_TRYING_FOR;
    let mut backoff = Backoff::new();
    let mut prepared = false;
    let factory = lock(&inner.factory).marks.contains_key(&live.id);
    loop {
        let kept = match at_rest {
            Some(at_rest) => inner.mark_at_rest(live, at_rest).await,
            None => Ok(()),
        };
        let tried = if let Err(error) = kept {
            Err(error)
        } else if factory {
            inner
                .hook_step(
                    live,
                    hook,
                    &said.text,
                    said.api_error.as_deref(),
                    &mut prepared,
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
        let wait = backoff.next_wait();
        if tokio::time::Instant::now() + wait >= give_up_at {
            tracing::error!(session = %live.id, %error, "hook not recorded");
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        if backoff.first_failure() {
            tracing::warn!(session = %live.id, %error, "hook not recorded; trying again");
        }
        tokio::time::sleep(wait).await;
    }
}

const RATE_LIMIT: &str = "rate_limit";

fn limit_by(session: SessionId, name: Option<&str>) -> AtLimit {
    let name = name.filter(|name| !name.is_empty()).map_or_else(
        || session.to_string().chars().take(8).collect(),
        str::to_owned,
    );
    AtLimit { session, name }
}

fn account_after(
    record: &AccountRecord,
    on: &SessionAccount,
    hook: Hook,
    api_error: Option<&str>,
    by: &AtLimit,
) -> Option<AccountRecord> {
    if record.identity != on.identity {
        return None;
    }
    let after = match hook {
        Hook::StopFailure if api_error == Some(RATE_LIMIT) => AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by.clone()),
            ..record.clone()
        },
        Hook::Stop | Hook::StopAwaitingBackground if record.status == AccountStatus::AtLimit => {
            AccountRecord {
                status: AccountStatus::Ready,
                at_limit: None,
                ..record.clone()
            }
        }
        _ => return None,
    };
    (after != *record).then_some(after)
}

async fn mark_account(inner: &Inner, live: &Live, hook: Hook, api_error: Option<&str>) {
    if !matches!(
        hook,
        Hook::StopFailure | Hook::Stop | Hook::StopAwaitingBackground
    ) {
        return;
    }
    let (on, by) = {
        let body = live.body.lock().await;
        let Some(on) = body.account.clone() else {
            return;
        };
        (on, limit_by(body.id, body.name.as_deref()))
    };
    let (me, api_error) = (inner.me, api_error.map(str::to_owned));
    let written = inner
        .on_store(move |store| {
            let owed: Vec<AccountRecord> = store
                .accounts()?
                .into_iter()
                .filter(live_here(me))
                .filter_map(|record| account_after(&record, &on, hook, api_error.as_deref(), &by))
                .collect();
            for record in owed {
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(())
        })
        .await;
    if let Err(error) = written {
        tracing::warn!(session = %live.id, %error, "the session's account status could not be written");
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

        #[test]
        fn keeps_the_last_message_and_the_error() {
            let payload = failed(Some("rate_limit"));
            assert_eq!(
                text_of(Hook::StopFailure, &payload),
                "API Error: Request rejected (429)"
            );
            assert_eq!(
                api_error_of(Hook::StopFailure, &payload).as_deref(),
                Some("rate_limit")
            );
        }

        #[test]
        fn a_failure_that_names_no_error_is_still_one() {
            assert_eq!(
                api_error_of(Hook::StopFailure, &failed(None)).as_deref(),
                Some("unknown")
            );
        }

        #[test]
        fn one_that_leaves_a_background_agent_at_work_has_no_api_error() {
            let mut payload = failed(Some("server_error"));
            payload["background_tasks"] =
                json!([{"id": "a1", "type": "subagent", "status": "running"}]);
            let hook = Hook::from_payload(&payload).unwrap();
            assert_eq!(api_error_of(hook, &payload), None);
            assert_eq!(text_of(hook, &payload), "API Error: Request rejected (429)");
        }

        #[test]
        fn no_other_hook_has_an_api_error() {
            let payload = failed(Some("rate_limit"));
            for hook in [Hook::Stop, Hook::StopAwaitingBackground, Hook::Notification] {
                assert_eq!(api_error_of(hook, &payload), None, "{hook:?}");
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
    use foundry_proto::factory::{
        AccountRecord, AccountStatus, AtLimit, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::{AccountId, MachineId, SessionId};
    use foundry_proto::record::SessionAccount;

    use super::*;

    const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000004";

    fn record(email: &str, status: AccountStatus) -> AccountRecord {
        AccountRecord {
            id: AccountId::random(),
            owner: MachineId::random(),
            provider: Provider::Claude,
            identity: IdentityKey::new(ORG, email),
            email: email.into(),
            plan: Plan::default(),
            directory: format!("/accounts/{email}"),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        }
    }

    fn on(record: &AccountRecord) -> SessionAccount {
        SessionAccount {
            identity: record.identity.clone(),
            directory: record.directory.clone(),
        }
    }

    fn by() -> AtLimit {
        AtLimit {
            session: SessionId::random(),
            name: "fix-login-redirect".into(),
        }
    }

    #[test]
    fn a_rate_limit_stop_failure_marks_the_account_at_limit_naming_the_session() {
        let ready = record("a@example.com", AccountStatus::Ready);
        let by = by();

        let after = account_after(
            &ready,
            &on(&ready),
            Hook::StopFailure,
            Some("rate_limit"),
            &by,
        );

        assert_eq!(
            after,
            Some(AccountRecord {
                status: AccountStatus::AtLimit,
                at_limit: Some(by),
                ..ready
            })
        );
    }

    #[test]
    fn another_stop_failure_error_leaves_the_account_as_it_was() {
        let ready = record("a@example.com", AccountStatus::Ready);

        for error in [
            "unknown",
            "server_error",
            "authentication_failed",
            "rate_limited",
        ] {
            assert_eq!(
                account_after(&ready, &on(&ready), Hook::StopFailure, Some(error), &by()),
                None,
                "{error}"
            );
        }
    }

    #[test]
    fn a_rate_limit_on_an_account_already_at_limit_names_the_latest_session() {
        let first = by();
        let held = AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(first),
            ..record("a@example.com", AccountStatus::Ready)
        };
        let second = by();

        let after = account_after(
            &held,
            &on(&held),
            Hook::StopFailure,
            Some("rate_limit"),
            &second,
        );

        assert_eq!(after.and_then(|after| after.at_limit), Some(second));
    }

    #[test]
    fn a_completed_turn_clears_at_limit() {
        let held = AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by()),
            ..record("a@example.com", AccountStatus::Ready)
        };

        for hook in [Hook::Stop, Hook::StopAwaitingBackground] {
            assert_eq!(
                account_after(&held, &on(&held), hook, None, &by()),
                Some(AccountRecord {
                    status: AccountStatus::Ready,
                    at_limit: None,
                    ..held.clone()
                }),
                "{hook:?}"
            );
        }
    }

    #[test]
    fn a_completed_turn_on_an_account_not_at_limit_writes_nothing() {
        for status in [
            AccountStatus::Ready,
            AccountStatus::SignedOut,
            AccountStatus::Failed,
        ] {
            let held = record("a@example.com", status);

            assert_eq!(
                account_after(&held, &on(&held), Hook::Stop, None, &by()),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_session_on_another_account_neither_marks_nor_clears_this_one() {
        let ready = record("a@example.com", AccountStatus::Ready);
        let held = AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by()),
            ..record("a@example.com", AccountStatus::Ready)
        };
        let other = on(&record("b@example.com", AccountStatus::Ready));

        assert_eq!(
            account_after(&ready, &other, Hook::StopFailure, Some("rate_limit"), &by()),
            None
        );
        assert_eq!(account_after(&held, &other, Hook::Stop, None, &by()), None);
    }

    #[test]
    fn a_prompt_or_tool_hook_does_not_clear_at_limit() {
        let held = AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by()),
            ..record("a@example.com", AccountStatus::Ready)
        };

        for hook in [Hook::UserPromptSubmit, Hook::PreToolUse, Hook::SessionStart] {
            assert_eq!(
                account_after(&held, &on(&held), hook, None, &by()),
                None,
                "{hook:?}"
            );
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
