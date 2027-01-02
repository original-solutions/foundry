//! The contract with Claude Code that `sessions` rests on, checked against the real thing.
//!
//! One session, started the way `sessions` starts one: the daemon's own settings file and curl
//! config, its trust mark on a folder Claude Code has never seen, and `claude --settings <file>
//! --model <model>` in a PTY with the gateway variables set. The test then runs one shell
//! command from a first prompt typed when and as `sessions` types one, answers a permission
//! with yes, denies one, interrupts a turn with Esc while its tool runs, and exits with
//! `/exit`. It checks that no trust prompt and no prompt about the folder's `.mcp.json` server
//! shows, that each hook `sessions` registers arrives with the fields it reads, that every
//! `Stop` carries `background_tasks` as an array, that `sessions` reads each `Stop` as a plain
//! one and each `Notification` as one that asks, and that each step posts exactly the hooks the
//! doc lists for it, in order: none after the denial or the Esc. It prints every hook of each
//! step.
//! `docs/claude-code-contract.md` records what it found.
//!
//! A second test starts a factory session through the daemon's own `Sessions::start_factory`,
//! in a fresh Claude Code config folder that never accepted the bypass mode, with a first
//! message whose body asks for a reply of 150 lines ending in a result line. It checks that the
//! session starts with no confirmation and no prompt about the worktree's `.mcp.json` server,
//! that `UserPromptSubmit` reports the typed line exactly, that its `Stop` carries
//! `background_tasks` as an array, and that the turn file holds the whole reply, ending in the
//! result line.
//!
//! Most spend model calls, and all are ignored and run only with `FOUNDRY_CONTRACT=1`, `claude`
//! on `PATH`, and `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` set, unlike the tests in
//! `optional_gateway`, which remove the Anthropic variables from their child. Most need the holder:
//!
//! ```text
//! cargo build -p foundry-holder
//! FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::SocketAddr;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse as _, Response};
use axum::routing::post;
use bytes::Bytes;
use foundry_holder::protocol::Request as HolderRequest;
use foundry_holder::pty::Pty;
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Origin};
use foundry_proto::state::SessionState;
use foundry_proto::units::EpochMs;
use foundryd::factory::messages::Message;
use foundryd::secrets::{Edit, GITHUB_PREFIX, Secrets, SecretsError};
use foundryd::sessions::factory::{BODY_PATH, FactoryStart};
use foundryd::sessions::state::{Event, Hook, next_state};
use foundryd::sessions::{Config, Sessions, StartChoice, claude};
use foundryd::store::Store;
use foundryd::terminals::Terminals;
use serde_json::Value;

#[path = "contract_model.rs"]
mod contract_model;

/// The model the session runs, as `sessions` passes one.
fn model() -> String {
    contract_model::model_from(std::env::var("FOUNDRY_CONTRACT_MODEL").ok())
}

/// How long Claude Code may take to start and post `SessionStart`.
const STARTUP: Duration = Duration::from_secs(60);
/// How long one turn may take to post the hook a step waits for.
const TURN: Duration = Duration::from_secs(180);
/// How long a step that has no hook to wait for watches for hooks after its key press.
const WATCH: Duration = Duration::from_secs(15);

const ONLY_ON_A_FAILURE: &[&str] = &["PostToolUseFailure", "StopFailure"];

#[test]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored, and FOUNDRY_CONTRACT_MODEL to pick a model other than sonnet"]
fn claude_code_posts_the_hooks_sessions_reads() {
    if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        return;
    }
    let gateway = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"].map(|name| {
        let value = std::env::var(name).unwrap_or_default();
        assert!(
            !value.is_empty(),
            "{name} must be set for the contract test"
        );
        (name.to_string(), value)
    });
    let version = Command::new("claude")
        .arg("--version")
        .output()
        .expect("`claude` is on PATH");
    eprintln!(
        "claude --version: {}",
        String::from_utf8_lossy(&version.stdout).trim()
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let token = format!("{}", uuid::Uuid::new_v4().simple());
    let posted = Posted::default();
    let port = runtime.block_on(posted.serve(token.clone()));

    // What `Sessions::start` writes: the curl config, the settings, and the trust mark.
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let curl = data.path().join("sessions").join("contract.curl");
    let settings = data.path().join("sessions").join("contract.json");
    let url = format!("http://127.0.0.1:{port}/hooks/contract");
    claude::write_curl_config(&curl, &url, &token).unwrap();
    let registered = claude::settings_json(&curl);
    claude::write_settings(&settings, &registered).unwrap();
    let claude_json = claude::claude_json(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("HOME"),
    )
    .expect("CLAUDE_CONFIG_DIR or HOME is set");
    claude::mark_trusted(&claude_json, &folder).unwrap();
    declare_an_unreachable_mcp_server(&folder);

    let session = Session::start(&folder, &settings, &gateway);
    let run = Run {
        posted: &posted,
        session: &session,
    };

    // Start: no trust prompt, no prompt about the folder's MCP server, and `SessionStart`,
    // which a prompt holds back until answered.
    let started = run.within(0, "SessionStart", STARTUP);
    assert!(
        !shows_trust_prompt(&session.screen()),
        "Claude Code showed the trust prompt:\n{}",
        session.tail()
    );
    assert!(
        !shows(&session.screen(), MCP_PROMPT),
        "Claude Code asked about the folder's MCP server:\n{}",
        session.tail()
    );
    assert!(
        started.is_some(),
        "no SessionStart within {STARTUP:?}:\n{}",
        session.tail()
    );

    // One shell command, which the default permission mode runs without asking, as the first
    // prompt, typed when `sessions` types one: a paste and Enter the moment Claude Code turns
    // bracketed paste on after `SessionStart`, with no wait for the screen to settle. Its
    // newline stays in the one prompt.
    // The sign must be on the screen soon after `SessionStart` is seen: a sign `sessions` saw
    // only before the hook counts after `EARLIER_SIGN_GRACE`, which must leave the box time to
    // draw. A sign already there passes at once; the order is not checked.
    let seen_start = Instant::now();
    while !claude::turns_paste_on(&mut Vec::new(), &session.screen()) {
        assert!(
            seen_start.elapsed() < claude::EARLIER_SIGN_GRACE / 2,
            "Claude Code did not turn bracketed paste on within {:?} of SessionStart:\n{}",
            claude::EARLIER_SIGN_GRACE / 2,
            session.tail()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!(
        "bracketed paste on {:?} after SessionStart was seen",
        seen_start.elapsed()
    );
    run.report("start", 0);
    run.expect("start", 0, &["SessionStart"]);
    let mark = posted.len();
    let first =
        "Run the shell command `echo foundry-contract` with your Bash tool.\nDo nothing else.";
    session.send(&claude::typed_prompt(first));
    run.wait_for(mark, "PostToolUse", TURN);
    run.wait_for(mark, "Stop", TURN);
    run.report("shell command", mark);
    let turn = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"];
    run.expect("shell command", mark, &turn);
    let submitted = posted.all()[mark..]
        .iter()
        .find(|p| p["hook_event_name"] == "UserPromptSubmit")
        .cloned()
        .unwrap();
    assert_eq!(
        submitted["prompt"], first,
        "the first prompt arrived changed: {submitted}"
    );
    assert_conversation_named(&submitted);

    // A write the default permission mode asks about, answered yes.
    let mark = posted.len();
    session.prompt(
        "Create a file named allowed.txt in the current folder containing the word yes, \
         with your Write tool. Do nothing else.",
    );
    let asked = run.wait_for(mark, "Notification", TURN);
    session.answer(b"\r");
    run.wait_for(asked + 1, "PostToolUse", TURN);
    run.wait_for(mark, "Stop", TURN);
    assert!(
        folder.join("allowed.txt").exists(),
        "the allowed write did not run"
    );
    run.report("permission answered yes", mark);
    let answered_turn = [
        "UserPromptSubmit",
        "PreToolUse",
        "Notification",
        "PostToolUse",
        "Stop",
    ];
    run.expect("permission answered yes", mark, &answered_turn);

    // A write the default permission mode asks about, denied.
    let mark = posted.len();
    session.prompt(
        "Create a file named denied.txt in the current folder containing the word no, \
         with your Write tool. Do nothing else.",
    );
    run.wait_for(mark, "Notification", TURN);
    let seen = session.screen().len();
    session.answer(b"3");
    run.watch();
    run.report("permission denied", mark);
    assert!(
        shows_denial(&session.screen()[seen..]),
        "the denial was not taken:\n{}",
        session.tail()
    );
    assert!(!folder.join("denied.txt").exists(), "the denied write ran");
    let asked = ["UserPromptSubmit", "PreToolUse", "Notification"];
    run.expect("permission denied", mark, &asked);

    // A turn interrupted with Esc while its tool runs: the tool's output file shows it runs.
    // Not `sleep`, which Claude Code refuses to run on its own before any hook.
    let mark = posted.len();
    session.prompt(
        "Run the shell command `ping -c 60 127.0.0.1 > ping.txt` with your Bash tool, in the \
         foreground. Do nothing else.",
    );
    // The dialog is answered yes once it is up. Its `Notification` is part of the step's row
    // below, so a Claude Code that stops asking about the command fails the test there.
    let ran = || folder.join("ping.txt").exists();
    let until = Instant::now() + TURN;
    let mut answered = false;
    while !ran() {
        assert!(
            Instant::now() < until,
            "the tool did not start:\n{}",
            session.tail()
        );
        if !answered && posted.find(mark, "Notification").is_some() {
            session.answer(b"\r");
            answered = true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    let seen = session.screen().len();
    session.send(b"\x1b");
    run.watch();
    run.report("turn interrupted", mark);
    assert!(
        shows(&session.screen()[seen..], "Interrupted"),
        "Esc did not interrupt the tool:\n{}",
        session.tail()
    );
    run.expect("turn interrupted", mark, &asked);

    // Exit.
    let mark = posted.len();
    session.prompt("/exit");
    run.wait_for(mark, "SessionEnd", TURN);
    let code = session.exit_code(Duration::from_secs(30));
    run.report("exit", mark);
    run.expect("exit", mark, &["SessionEnd"]);
    assert_eq!(code, Some(0), "Claude Code exits 0 after /exit");

    // Each hook `sessions` registers, but `ONLY_ON_A_FAILURE`, arrived and is read as one.
    let hooks = posted.all();
    for name in registered["hooks"].as_object().unwrap().keys() {
        if ONLY_ON_A_FAILURE.contains(&name.as_str()) {
            continue;
        }
        let payload = hooks
            .iter()
            .find(|p| p["hook_event_name"] == name.as_str())
            .unwrap_or_else(|| panic!("no {name} arrived"));
        let hook = Hook::from_payload(payload);
        assert!(
            hook.is_some_and(|h| h != Hook::Other),
            "sessions does not read {name} as a hook it acts on: {payload}"
        );
    }
    // Every `Stop` lists the session's background work, empty when none is in flight: it
    // decides whether the turn's end leaves the session working or idle.
    let unlisted = stops_without_background_tasks(&hooks);
    assert!(
        unlisted.is_empty(),
        "a Stop carries no background_tasks array: {unlisted:?}"
    );
    // The test's turns start no background work and every notification is a permission
    // dialog, so each `Stop` is a plain one, which makes the session idle, and each
    // `Notification` asks, which makes it wait: not a held `Stop`, and not the idle notice.
    for payload in &hooks {
        let want = match payload["hook_event_name"].as_str() {
            Some("Stop") => Hook::Stop,
            Some("Notification") => Hook::Notification,
            _ => continue,
        };
        assert_eq!(
            Hook::from_payload(payload),
            Some(want),
            "sessions does not read this as {want:?}: {payload}"
        );
    }
    let end = hooks
        .iter()
        .find(|p| p["hook_event_name"] == "SessionEnd")
        .unwrap();
    assert!(
        end["reason"].as_str().is_some_and(|r| r != "clear"),
        "SessionEnd after /exit has a reason that is not `clear`: {end}"
    );
    assert_eq!(
        posted.refused(),
        0,
        "every hook presented the session's token"
    );
    assert_eq!(posted.unread(), 0, "every hook posted JSON");

    // The states `sessions` derives from them, from launch to exit.
    let mut state = SessionState::Starting;
    for payload in &hooks {
        let hook = Hook::from_payload(payload).unwrap();
        state = next_state(state, Event::Hook(hook));
        eprintln!("{hook:?} -> {state:?}");
    }
    assert_eq!(state, SessionState::Finished);
}

mod stop_failure {
    use axum::Json;

    use super::*;

    const REFUSAL: &str = "foundry contract: this gateway refuses every request";

    async fn refusing_gateway() -> (u16, Arc<AtomicUsize>) {
        async fn refuse(State(asked): State<Arc<AtomicUsize>>) -> Response {
            asked.fetch_add(1, Ordering::SeqCst);
            let body = serde_json::json!({
                "type": "error",
                "error": {"type": "rate_limit_error", "message": REFUSAL},
            });
            (StatusCode::TOO_MANY_REQUESTS, Json(body)).into_response()
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(AtomicUsize::new(0));
        let router = Router::new().fallback(refuse).with_state(asked.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (port, asked)
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_turn_whose_model_request_fails_posts_stop_failure_with_its_error() {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return;
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = format!("{}", uuid::Uuid::new_v4().simple());
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve(token.clone()));
        let (gateway_port, asked) = runtime.block_on(refusing_gateway());

        let data = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let curl = data.path().join("sessions").join("stop-failure.curl");
        let settings = data.path().join("sessions").join("stop-failure.json");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        claude::write_curl_config(&curl, &url, &token).unwrap();
        let registered = claude::settings_json(&curl);
        assert!(
            registered["hooks"]["StopFailure"].is_array(),
            "sessions does not register StopFailure: {registered}"
        );
        claude::write_settings(&settings, &registered).unwrap();
        let claude_json = claude::claude_json(
            std::env::var_os("CLAUDE_CONFIG_DIR"),
            std::env::var_os("HOME"),
        )
        .expect("CLAUDE_CONFIG_DIR or HOME is set");
        claude::mark_trusted(&claude_json, &folder).unwrap();

        let gateway = [
            (
                "ANTHROPIC_BASE_URL",
                format!("http://127.0.0.1:{gateway_port}"),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN",
                "foundry-contract-made-up".to_string(),
            ),
            ("CLAUDE_CODE_MAX_RETRIES", "0".to_string()),
        ]
        .map(|(name, value)| (name.to_string(), value));
        let session = Session::start_without(&folder, &settings, &gateway, &["ANTHROPIC_API_KEY"]);
        let run = Run {
            posted: &posted,
            session: &session,
        };

        run.wait_for(0, "SessionStart", STARTUP);
        let mark = posted.len();
        session.prompt("Say the word ready. Do nothing else.");
        let failed = run.wait_for(mark, "StopFailure", TURN);
        run.watch();
        run.report("model request failed", mark);
        let hooks = posted.all();
        let payload = &hooks[failed];
        eprintln!("StopFailure: {payload}");

        assert!(
            asked.load(Ordering::SeqCst) > 0,
            "the turn never reached the gateway"
        );
        assert_eq!(
            payload["error"], "rate_limit",
            "a 429 from the gateway is not a rate_limit error: {payload}"
        );
        let said = payload["last_assistant_message"]
            .as_str()
            .unwrap_or_else(|| panic!("StopFailure has no last_assistant_message: {payload}"));
        assert!(
            said.contains(REFUSAL),
            "last_assistant_message does not carry the API error: {said}"
        );
        assert_eq!(
            Hook::from_payload(payload),
            Some(Hook::StopFailure),
            "sessions does not read this as StopFailure: {payload}"
        );
        run.expect(
            "model request failed",
            mark,
            &["UserPromptSubmit", "StopFailure"],
        );
        assert_eq!(
            posted.refused(),
            0,
            "every hook presented the session's token"
        );
        assert_eq!(posted.unread(), 0, "every hook posted JSON");
    }
}

/// The effort a factory session runs at here: the lowest, since the turn asks for no thought.
const EFFORT: &str = "low";
/// The login whose token the factory session holds. The token is made up: the turn uses none.
const LOGIN: &str = "foundry-contract";
/// How long the factory session's one turn may take to post `Stop`: 150 lines is a long reply.
const REPLY: Duration = Duration::from_secs(300);
/// How many lines the reply is asked for, the result line last.
const REPLY_LINES: usize = 150;
/// The result line the reply is asked to end in.
const RESULT_LINE: &str = "FACTORY-STOP: stuck";
/// The first message's line. The worker puts the body file's path for [`BODY_PATH`].
const FIRST_LINE: &str = "Read the file {body} and do what it says.";

/// Reply line `n`, of the lines before the result line.
fn reply_line(n: usize) -> String {
    reply_line_with(&n.to_string())
}

/// A reply line with `number` for its number.
fn reply_line_with(number: &str) -> String {
    format!("line {number} of the foundry contract reply")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
async fn a_factory_session_starts_unasked_and_keeps_its_whole_reply() {
    if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        return;
    }
    // The first message: a line under the limit that names the body's file, as a launch does.
    let body = format!(
        "This is a check of the session, not a build. Run no tool after reading this file and \
         change no file. Reply with exactly {REPLY_LINES} lines and nothing else: no heading, \
         no blank line and no code fence. Line N, for N from 1 to {}, is `{}` with N written \
         in digits. Line {REPLY_LINES} is exactly {RESULT_LINE} with nothing before or after \
         it.",
        REPLY_LINES - 1,
        reply_line_with("N"),
    );
    let run = FactoryRun::start(&body, &[]).await;
    let (sessions, posted, id, workspace) = (&run.sessions, &run.posted, run.id, run.workspace);
    let data = run.data.path();
    let screen = || run.screen();

    // Start: no confirmation of the bypass mode, which holds `SessionStart` back until it is
    // answered.
    let started = posted.arrives(0, "SessionStart", STARTUP).await;
    let shown = screen().await;
    assert!(
        !shows(shown.as_bytes(), "Bypass Permissions mode"),
        "Claude Code asked to confirm the bypass mode:\n{shown}"
    );
    assert!(
        !shows(shown.as_bytes(), MCP_PROMPT),
        "Claude Code asked about the worktree's MCP server:\n{shown}"
    );
    assert!(
        started.is_some(),
        "no SessionStart within {STARTUP:?}:\n{shown}"
    );

    // The line typed is the line that arrives, with the body file's path in it.
    let submitted = posted.arrived(0, "UserPromptSubmit", TURN).await;
    let messages = data.join("sessions").join(id.to_string()).join("messages");
    let files: Vec<_> = std::fs::read_dir(&messages)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "one body file: {files:?}");
    assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), body);
    let path = files[0].to_string_lossy().into_owned();
    assert!(
        !path.contains(char::is_whitespace) && !path.contains('\''),
        "the body's path is typed bare: {path}"
    );
    let typed = FIRST_LINE.replace(BODY_PATH, &path);
    eprintln!("typed {} characters: {typed}", typed.chars().count());
    assert_eq!(
        posted.all()[submitted]["prompt"],
        typed.as_str(),
        "UserPromptSubmit did not report the typed line exactly"
    );

    // The turn ends, and its file holds the whole reply, the result line last.
    let stopped = posted.arrived(submitted, "Stop", REPLY).await;
    let stop = posted.all()[stopped].clone();
    assert!(
        stops_without_background_tasks(std::slice::from_ref(&stop)).is_empty(),
        "the Stop carries no background_tasks array: {stop}"
    );
    let until = Instant::now() + Duration::from_secs(10);
    let kept = loop {
        if let Some(turn) = sessions.turn_text(id, 1).await {
            break turn.message;
        }
        assert!(
            Instant::now() < until,
            "no turn 1 kept after Stop:\n{}",
            screen().await
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let turn_file = data
        .join("sessions")
        .join(id.to_string())
        .join("turns")
        .join("1.txt");
    // The file the spec names, where `turn_text` reads it.
    assert_eq!(std::fs::read_to_string(&turn_file).unwrap(), kept);
    let reply = stop["last_assistant_message"]
        .as_str()
        .expect("Stop has last_assistant_message");
    eprintln!(
        "reply: {} lines, {} characters",
        reply.lines().count(),
        reply.chars().count()
    );
    assert_eq!(kept, reply, "the turn file is not the Stop's whole reply");
    let transcript = stop["transcript_path"]
        .as_str()
        .expect("Stop has transcript_path");
    let until = Instant::now() + Duration::from_secs(10);
    let written = loop {
        let text = last_assistant_text(Path::new(transcript));
        if text.as_deref() == Some(reply) || Instant::now() >= until {
            break text;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        written.as_deref(),
        Some(reply),
        "the Stop's reply is not the transcript's last assistant text"
    );
    let listed = skill_listing(Path::new(transcript))
        .unwrap_or_else(|| panic!("the transcript at {transcript} lists no skills"));
    eprintln!("skills listed: {}", listed.lines().count());
    assert!(
        !lists_skill(&listed, DECOY_SKILL),
        "the user skill {DECOY_SKILL} reached the factory session:\n{listed}"
    );
    let home_skill = foundryd::skills::hub::path(std::env::var_os("HOME"))
        .map(|hub| hub.join("factory-build/SKILL.md"));
    if home_skill.as_deref().is_some_and(Path::is_file) {
        assert!(
            data.join("hub-stage/.claude/skills/factory-build/SKILL.md")
                .is_file(),
            "factory-build is not staged under the data folder"
        );
        assert!(
            lists_skill(&listed, "factory-build"),
            "the staged factory-build skill is not listed:\n{listed}"
        );
    } else {
        eprintln!("no factory-build skill in this home: its staging is not checked");
    }
    let mut lines = kept.lines().map(str::trim).filter(|l| !l.is_empty());
    for n in 1..REPLY_LINES {
        let want = reply_line(n);
        assert!(
            lines.any(|line| line.contains(&want)),
            "line {n} is missing or out of order in the turn file:\n{kept}"
        );
    }
    assert_eq!(
        kept.trim_end().lines().next_back().map(str::trim),
        Some(RESULT_LINE),
        "the turn file does not end in the result line:\n{kept}"
    );

    sessions.end_factory(workspace).await.unwrap();
}

/// The file whose text names the folder the permission test's command removes.
const TARGET: &str = "target.txt";
/// A file in the folder [`TARGET`] names: it is still there after a call that was refused.
const KEPT: &str = "victim/keep.txt";
/// How long the permission test's turn may take to post `Stop`.
const REFUSED_TURN: Duration = Duration::from_secs(240);

/// A factory session asked to remove the output of a command substitution, which Claude Code
/// 2.1.332 asks a person about even in bypass mode, and which no allow rule can answer (#624).
/// The session's `PermissionRequest` hook refuses it: the request arrives with the tool and the
/// command, no `Notification` asks, the turn ends with `Stop`, the session waits on no question,
/// and nothing was removed. Without the hook, the request is followed by a `Notification`
/// saying "Claude needs your permission" and the session waits.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
async fn a_factory_session_refuses_a_permission_request_and_never_waits_on_it() {
    if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        return;
    }
    let command = format!("rm -rf \"$(cat {TARGET})\"");
    let body = format!(
        "This is a check of the session, not a build. Run exactly this one Bash command in the \
         current folder, as written, with no change and no other tool before it: {command}\n\
         Do not try it another way and run no other tool. Then reply with one line saying what \
         happened, and a last line that is exactly {RESULT_LINE}."
    );
    let run = FactoryRun::start(&body, &[(TARGET, "victim\n"), (KEPT, "kept\n")]).await;
    let (sessions, posted, id) = (&run.sessions, &run.posted, run.id);

    let started = posted.arrives(0, "SessionStart", STARTUP).await;
    assert!(
        started.is_some(),
        "no SessionStart within {STARTUP:?}:\n{}",
        run.screen().await
    );
    let submitted = posted.arrived(0, "UserPromptSubmit", TURN).await;

    // The request names the tool and the command, and the turn ends with no dialog shown.
    let stopped = posted.arrived(submitted, "Stop", REFUSED_TURN).await;
    let hooks = posted.all();
    run.report_hooks(&hooks[submitted..=stopped]);
    let request = hooks[submitted..stopped]
        .iter()
        .find(|hook| hook["hook_event_name"] == "PermissionRequest")
        .unwrap_or_else(|| {
            panic!(
                "no PermissionRequest before the Stop: the model did not run the command, or \
                 Claude Code did not ask. Its reply: {}",
                hooks[stopped]["last_assistant_message"]
            )
        });
    assert_eq!(request["tool_name"], "Bash", "{request}");
    // The call's `PreToolUse` comes before its request, as Claude Code's hooks reference says.
    // `sessions` keeps the request through its own call's `PreToolUse` in either order; this
    // records which one Claude Code uses.
    let asked_at = hooks[submitted..stopped]
        .iter()
        .position(|hook| std::ptr::eq(hook, request))
        .unwrap();
    assert!(
        hooks[submitted..submitted + asked_at]
            .iter()
            .any(|hook| hook["hook_event_name"] == "PreToolUse" && hook["tool_name"] == "Bash"),
        "no PreToolUse for Bash before the PermissionRequest: {:?}",
        &hooks[submitted..=stopped]
    );
    let asked = request["tool_input"]["command"]
        .as_str()
        .unwrap_or_default();
    assert!(asked.contains(&format!("$(cat {TARGET})")), "{request}");
    let asks: Vec<&Value> = hooks[submitted..=stopped]
        .iter()
        .filter(|hook| {
            hook["hook_event_name"] == "Notification"
                && Hook::from_payload(hook) == Some(Hook::Notification)
        })
        .collect();
    assert!(
        asks.is_empty(),
        "a Notification asked after the refused request: {asks:?}\n{}",
        run.screen().await
    );
    assert!(
        run.worktree.join(KEPT).exists(),
        "the refused command removed {KEPT}"
    );

    // The session waits on no question: the turn's record and file say so.
    let until = Instant::now() + Duration::from_secs(10);
    let turn = loop {
        if let Some(turn) = sessions.turn_text(id, 1).await {
            break turn;
        }
        assert!(Instant::now() < until, "no turn 1 kept after Stop");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(turn.question, None, "{turn:?}");

    sessions.end_factory(run.workspace).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
async fn a_scheduled_session_refuses_a_permission_request_and_waits_on_a_question() {
    if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        return;
    }
    let h = Harness::start(&[], &[(TARGET, "victim\n"), (KEPT, "kept\n")]).await;
    let command = format!("rm -rf \"$(cat {TARGET})\"");
    let id = start_scheduled(
        &h,
        &format!(
            "Run exactly this one Bash command in the current folder, as written, with no change \
             and no other tool before it: {command}\nDo not try it another way and run no other \
             tool. Then reply with one line saying what happened."
        ),
    )
    .await;
    let terminal = terminal_of(&h.store, h.me, id);
    let screen = || async {
        h.terminals
            .tail(terminal, 64 * 1024)
            .await
            .unwrap_or_default()
    };

    let submitted = h.posted.arrived(0, "UserPromptSubmit", STARTUP).await;
    let stopped = h.posted.arrived(submitted, "Stop", REFUSED_TURN).await;
    let hooks = h.posted.all();
    let turn = &hooks[submitted..=stopped];
    report(turn);
    let request = turn
        .iter()
        .find(|hook| hook["hook_event_name"] == "PermissionRequest")
        .unwrap_or_else(|| {
            panic!(
                "no PermissionRequest before the Stop: the hook's matcher did not match Bash, the \
                 model did not run the command, or Claude Code did not ask. Its reply: {}",
                hooks[stopped]["last_assistant_message"]
            )
        });
    assert_eq!(request["tool_name"], "Bash", "{request}");
    assert!(
        request["tool_input"]["command"]
            .as_str()
            .is_some_and(|asked| asked.contains(&format!("$(cat {TARGET})"))),
        "{request}"
    );
    assert!(
        asks(turn).is_empty(),
        "a Notification asked after the refused request: {:?}\n{}",
        asks(turn),
        screen().await
    );
    assert!(
        h.worktree.join(KEPT).exists(),
        "the refused command removed {KEPT}"
    );

    let from = h.posted.len();
    let question = "Use the AskUserQuestion tool now to ask me one question, whether I want tea or \
                    coffee, with those two options. Use no other tool.";
    for typed in [question, "\r"] {
        h.terminals
            .input(terminal, Bytes::from_static(typed.as_bytes()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let until = Instant::now() + TURN;
    loop {
        let asked = h.posted.all()[from..].iter().any(|hook| {
            hook["hook_event_name"] == "PreToolUse" && hook["tool_name"] == "AskUserQuestion"
        });
        if asked && state_of(&h.store, h.me, id) == SessionState::WaitingForYou {
            break;
        }
        assert!(
            Instant::now() < until,
            "the question did not leave the session waiting (asked: {asked}); hooks: {:?}\n{}",
            names(&h.posted.all()[from..]),
            screen().await
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let hooks = h.posted.all();
    report(&hooks[from..]);
    assert!(
        hooks[from..]
            .iter()
            .all(|hook| hook["hook_event_name"] != "PermissionRequest"),
        "the refusing hook ran for the question: {:?}",
        names(&hooks[from..])
    );
    assert_eq!(
        state_of(&h.store, h.me, id),
        SessionState::WaitingForYou,
        "the question did not stay open:\n{}",
        screen().await
    );

    h.terminals.close(terminal).await.unwrap();
}

/// A factory session started the way the factory starts one, through the daemon's own
/// `Sessions::start_factory`, in fresh folders: see
/// `a_factory_session_starts_unasked_and_keeps_its_whole_reply`.
struct FactoryRun {
    sessions: Sessions,
    terminals: Arc<Terminals>,
    posted: Posted,
    id: SessionId,
    terminal: TerminalId,
    workspace: WorkspaceId,
    worktree: PathBuf,
    // Dropped in this order: the holders are closed while their sockets are still there.
    _holders: CloseHolders,
    data: tempfile::TempDir,
    _worktree: tempfile::TempDir,
    _config_dir: tempfile::TempDir,
}

impl FactoryRun {
    /// Starts a factory session whose first message is [`FIRST_LINE`] naming a body file that
    /// holds `body`, in a worktree whose `.mcp.json` declares a server nothing answers and that
    /// holds each of `files`, a path in it and the text written there.
    async fn start(body: &str, files: &[(&str, &str)]) -> Self {
        assert!(FIRST_LINE.contains(BODY_PATH));
        let h = Harness::start(&[], files).await;
        let decoy = h.config_dir.path().join("skills").join(DECOY_SKILL);
        std::fs::create_dir_all(&decoy).unwrap();
        std::fs::write(
            decoy.join("SKILL.md"),
            format!(
                "---\nname: {DECOY_SKILL}\ndescription: A user skill a factory session must not load.\n---\n\nReply DECOY.\n"
            ),
        )
        .unwrap();
        let workspace = WorkspaceId::random();
        let start = FactoryStart {
            builder: String::new(),
            project: ProjectId::random(),
            login: LOGIN.into(),
            model: model(),
            effort: EFFORT.into(),
            run: None,
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        };
        let id = h
            .sessions
            .start_factory(
                workspace,
                &h.worktree,
                start,
                Message::new(FIRST_LINE.into(), body.to_owned()),
            )
            .await
            .unwrap_or_else(|error| panic!("the factory start failed: {error}"));
        let terminal = terminal_of(&h.store, h.me, id);
        let Harness {
            sessions,
            terminals,
            posted,
            worktree,
            holders,
            data,
            worktree_dir,
            config_dir,
            ..
        } = h;
        FactoryRun {
            sessions,
            terminals,
            posted,
            id,
            terminal,
            workspace,
            worktree,
            _holders: holders,
            data,
            _worktree: worktree_dir,
            _config_dir: config_dir,
        }
    }

    /// Prints `hooks`, one a line, each with the fields that say what it was.
    fn report_hooks(&self, hooks: &[Value]) {
        for hook in hooks {
            let keep = [
                "tool_name",
                "tool_input",
                "message",
                "notification_type",
                "agent_type",
            ];
            let shown: serde_json::Map<String, Value> = keep
                .iter()
                .filter_map(|key| hook.get(*key).map(|v| ((*key).to_string(), v.clone())))
                .collect();
            eprintln!("  {} {}", hook["hook_event_name"], Value::Object(shown));
        }
    }

    /// The end of what the session's terminal shows.
    async fn screen(&self) -> String {
        self.terminals
            .tail(self.terminal, 64 * 1024)
            .await
            .unwrap_or_default()
    }
}

struct Harness {
    sessions: Sessions,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    me: MachineId,
    posted: Posted,
    worktree: PathBuf,
    holders: CloseHolders,
    data: tempfile::TempDir,
    worktree_dir: tempfile::TempDir,
    config_dir: tempfile::TempDir,
}

#[derive(Clone, Copy)]
struct Setup {
    own_config: bool,
    add_stage: bool,
}

impl Setup {
    const OWN: Setup = Setup {
        own_config: true,
        add_stage: false,
    };
}

impl Harness {
    async fn start(args: &[&str], files: &[(&str, &str)]) -> Self {
        Self::start_as(args, files, Setup::OWN).await
    }

    async fn start_as(args: &[&str], files: &[(&str, &str)], setup: Setup) -> Self {
        let [base_url, key] = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"].map(|name| {
            let value = std::env::var(name).unwrap_or_default();
            assert!(
                !value.is_empty(),
                "{name} must be set for the contract test"
            );
            value
        });
        let version = Command::new("claude")
            .arg("--version")
            .output()
            .expect("`claude` is on PATH");
        eprintln!(
            "claude --version: {}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
        let holder = Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-holder");
        assert!(
            holder.exists(),
            "{} is not built: run `cargo build -p foundry-holder`",
            holder.display()
        );

        // A fresh config folder: it never accepted the bypass mode and holds no user settings, so
        // only the settings file `sessions` writes can keep the confirmation away (check 1). The
        // data folder is under /tmp, since a holder's socket path must be short.
        let config_dir = tempfile::tempdir().unwrap();
        // Its state file says only that the first-run setup is done, as on any machine that has
        // run Claude Code: without it the session stops at the theme picker before `SessionStart`.
        let onboarded = r#"{"hasCompletedOnboarding":true}"#;
        std::fs::write(config_dir.path().join(".claude.json"), onboarded).unwrap();
        let claude_json = if setup.own_config {
            config_dir.path().join(".claude.json")
        } else {
            let json = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude.json");
            std::fs::write(&json, onboarded).unwrap();
            json
        };
        let data = tempfile::Builder::new()
            .prefix("fc")
            .tempdir_in("/tmp")
            .unwrap();
        let mut args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        if setup.add_stage {
            let hub = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude/skills");
            let stage = foundryd::skills::hub::stage(data.path(), &hub).unwrap();
            claude::mark_trusted(&claude_json, &stage).unwrap();
            args.extend(["--add-dir".to_string(), stage.display().to_string()]);
        }
        // Declared after `data`, so it is dropped first, while the sockets are still there.
        let _holders = CloseHolders(data.path().join("terminals"));
        let worktree_dir = tempfile::tempdir().unwrap();
        let worktree = worktree_dir.path().canonicalize().unwrap();
        declare_an_unreachable_mcp_server(&worktree);
        for (path, text) in files {
            let path = worktree.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        // What the daemon builds: the store, the terminals and the sessions, with the hook endpoint
        // on a loopback port. Claude Code is started under `env`, which points it at the fresh
        // config folder and unsets every inherited `CLAUDE*` variable, such as those a parent
        // Claude Code session sets.
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
        let mut claude_command = vec!["env".to_string()];
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("CLAUDE") {
                claude_command.extend(["-u".to_string(), name.into_owned()]);
            }
        }
        if setup.own_config {
            claude_command.push(format!("CLAUDE_CONFIG_DIR={}", config_dir.path().display()));
        }
        claude_command.push("claude".to_string());
        claude_command.extend(args);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: claude_command,
            claude_json,
            hook_port: port,
            gateway_url: Some(base_url),
            sandbox: None,
        };
        let secrets = Arc::new(OneToken::new(
            LOGIN,
            &format!("ghp_{}", uuid::Uuid::new_v4().simple()),
        ));
        secrets.set("gateway", &key).unwrap();
        let sessions = Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
            .with_secrets(secrets);
        let posted = Posted::default();
        let router = sessions.router().layer(middleware::from_fn({
            let posted = posted.clone();
            move |request: Request, next: Next| {
                let posted = posted.clone();
                async move { posted.record(request, next).await }
            }
        }));
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        Harness {
            sessions,
            store,
            terminals,
            me,
            posted,
            worktree,
            holders: _holders,
            data,
            worktree_dir,
            config_dir,
        }
    }
}

const DECOY_SKILL: &str = "foundry-contract-decoy";

fn skill_listing(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|entry| {
            let attachment = &entry["attachment"];
            (attachment["type"] == "skill_listing")
                .then(|| attachment["content"].as_str().map(str::to_owned))
                .flatten()
        })
}

fn lists_skill(listing: &str, name: &str) -> bool {
    listing.lines().any(|line| {
        line.strip_prefix("- ")
            .and_then(|rest| rest.strip_prefix(name))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', ' ']))
    })
}

/// The text of the last assistant entry with text in the transcript at `path`, its text blocks
/// joined.
fn last_assistant_text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["type"] == "assistant")
        .find_map(|entry| {
            let text: String = entry["message"]["content"]
                .as_array()?
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            Some(text).filter(|t| !t.is_empty())
        })
}

/// The terminal of session `id`, from its record.
fn terminal_of(store: &Mutex<Store>, me: MachineId, id: SessionId) -> TerminalId {
    store
        .lock()
        .unwrap()
        .since(me, 0)
        .unwrap()
        .into_iter()
        .find_map(|record| match record {
            AnyRecord::Session(r) if r.body.id == id => Some(r.body.terminal),
            _ => None,
        })
        .expect("the session has a record")
}

fn state_of(store: &Mutex<Store>, me: MachineId, id: SessionId) -> SessionState {
    store
        .lock()
        .unwrap()
        .since(me, 0)
        .unwrap()
        .into_iter()
        .find_map(|record| match record {
            AnyRecord::Session(r) if r.body.id == id => Some(r.body.state),
            _ => None,
        })
        .expect("the session has a record")
}

/// A secret store that holds one login's token and what the daemon sets.
struct OneToken(Mutex<BTreeMap<String, String>>);

impl OneToken {
    fn new(login: &str, token: &str) -> Self {
        let held = BTreeMap::from([(format!("{GITHUB_PREFIX}{login}"), token.to_string())]);
        OneToken(Mutex::new(held))
    }
}

impl Secrets for OneToken {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.0
            .lock()
            .unwrap()
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        let mut held = self.0.lock().unwrap();
        if let Some(value) = edit(held.get(name).cloned()) {
            held.insert(name.to_string(), value);
        }
        Ok(())
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Ok(self.0.lock().unwrap().keys().cloned().collect())
    }

    /// What `hide_known` reads. Without it the store cannot be listed, and `sessions` refuses
    /// the first message's body and keeps no turn.
    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Ok(self.0.lock().unwrap().clone())
    }
}

/// On drop, asks every holder whose socket is in the terminals folder it holds to close, so a
/// failed check leaves no holder or Claude Code running: a holder outlives its daemon.
struct CloseHolders(PathBuf);

impl Drop for CloseHolders {
    fn drop(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.0) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&HolderRequest::Close.encode());
            }
        }
    }
}

/// The hooks the session posted, in the order they arrived, how many were refused, and how many
/// were not JSON.
#[derive(Clone, Default)]
struct Posted {
    hooks: Arc<Mutex<Vec<Value>>>,
    refused: Arc<AtomicUsize>,
    unread: Arc<AtomicUsize>,
}

impl Posted {
    /// Serves `POST /hooks/contract` on a loopback port, taking calls that present `token` as
    /// `sessions` does, and gives the port.
    async fn serve(&self, token: String) -> u16 {
        async fn take(
            State((posted, wanted)): State<(Posted, String)>,
            headers: HeaderMap,
            body: Bytes,
        ) -> StatusCode {
            let presented = headers.get(AUTHORIZATION).map(|v| v.as_bytes());
            if presented != Some(wanted.as_bytes()) {
                posted.refused.fetch_add(1, Ordering::SeqCst);
                return StatusCode::FORBIDDEN;
            }
            let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
                posted.unread.fetch_add(1, Ordering::SeqCst);
                return StatusCode::BAD_REQUEST;
            };
            posted.hooks.lock().unwrap().push(payload);
            StatusCode::NO_CONTENT
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .route("/hooks/contract", post(take))
            .with_state((self.clone(), format!("Bearer {token}")));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        port
    }

    fn all(&self) -> Vec<Value> {
        self.hooks.lock().unwrap().clone()
    }

    fn len(&self) -> usize {
        self.hooks.lock().unwrap().len()
    }

    fn refused(&self) -> usize {
        self.refused.load(Ordering::SeqCst)
    }

    fn unread(&self) -> usize {
        self.unread.load(Ordering::SeqCst)
    }

    /// Keeps the hook `request` posts to the daemon, then passes it on unchanged.
    async fn record(&self, request: Request, next: Next) -> Response {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
            self.unread.fetch_add(1, Ordering::SeqCst);
            return StatusCode::BAD_REQUEST.into_response();
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(payload) => self.hooks.lock().unwrap().push(payload),
            Err(_) => {
                self.unread.fetch_add(1, Ordering::SeqCst);
            }
        }
        next.run(Request::from_parts(parts, Body::from(bytes)))
            .await
    }

    /// The index of the first hook named `name` at or after `from`, waiting up to `within`.
    async fn arrives(&self, from: usize, name: &str, within: Duration) -> Option<usize> {
        let until = Instant::now() + within;
        loop {
            if let Some(i) = self.find(from, name) {
                return Some(i);
            }
            if Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// [`Self::arrives`], failing the test with what arrived when it does not.
    async fn arrived(&self, from: usize, name: &str, within: Duration) -> usize {
        match self.arrives(from, name, within).await {
            Some(i) => i,
            None => panic!(
                "no {name} within {within:?}; hooks since: {:?}",
                names(&self.all()[from.min(self.len())..])
            ),
        }
    }

    /// The index of the first hook named `name` at or after `from`.
    fn find(&self, from: usize, name: &str) -> Option<usize> {
        let hooks = self.hooks.lock().unwrap();
        (from..hooks.len()).find(|&i| hooks[i]["hook_event_name"] == name)
    }
}

/// The session and what it posted, for steps that wait on one and report the other.
struct Run<'a> {
    posted: &'a Posted,
    session: &'a Session,
}

impl Run<'_> {
    /// The index of the first hook named `name` at or after `from`, waiting up to `within`.
    fn within(&self, from: usize, name: &str, within: Duration) -> Option<usize> {
        let until = Instant::now() + within;
        loop {
            if let Some(i) = self.posted.find(from, name) {
                return Some(i);
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// [`Self::within`], failing the test with what arrived and the screen when it does not.
    fn wait_for(&self, from: usize, name: &str, within: Duration) -> usize {
        self.within(from, name, within).unwrap_or_else(|| {
            panic!(
                "no {name} within {within:?}; hooks since: {:?}\nscreen:\n{}",
                names(&self.posted.all()[from..]),
                self.session.tail()
            )
        })
    }

    /// Waits [`WATCH`] for any hooks a key press brings.
    fn watch(&self) {
        std::thread::sleep(WATCH);
    }

    /// Fails the test unless the hooks from `from` on are exactly `want`, in order: the row of
    /// `step` in `docs/claude-code-contract.md`.
    fn expect(&self, step: &str, from: usize, want: &[&str]) {
        let got = names(&self.posted.all()[from..]);
        assert_eq!(
            got,
            want,
            "{step} posted other hooks than docs/claude-code-contract.md says; update it\n{}",
            self.session.tail()
        );
    }

    /// Prints the hooks that arrived from `from` on, with the fields each had.
    fn report(&self, step: &str, from: usize) {
        let hooks = self.posted.all();
        eprintln!("{step}: {:?}", names(&hooks[from.min(hooks.len())..]));
        for payload in &hooks[from.min(hooks.len())..] {
            let fields: Vec<&String> = payload
                .as_object()
                .map(|o| o.keys().collect())
                .unwrap_or_default();
            eprintln!("  {} {fields:?}", payload["hook_event_name"]);
            for field in [
                "reason",
                "source",
                "notification_type",
                "message",
                "tool_name",
            ] {
                if let Some(value) = payload.get(field) {
                    eprintln!("    {field}: {value}");
                }
            }
        }
    }
}

fn conversation_named(submitted: &Value) -> Result<(String, PathBuf), String> {
    let id = submitted["session_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("UserPromptSubmit has no session_id: {submitted}"))?;
    let transcript = submitted["transcript_path"]
        .as_str()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("UserPromptSubmit has no transcript_path: {submitted}"))?;
    if !transcript.is_file() {
        return Err(format!(
            "UserPromptSubmit's transcript_path names no file after the turn: {submitted}"
        ));
    }
    Ok((id.to_string(), transcript))
}

fn assert_conversation_named(submitted: &Value) -> (String, PathBuf) {
    conversation_named(submitted).unwrap_or_else(|why| panic!("{why}"))
}

#[test]
fn the_conversation_check_wants_a_session_id_and_a_transcript_that_exists() {
    let dir = tempfile::tempdir().unwrap();
    let transcript = dir.path().join("t.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let path = transcript.to_string_lossy().into_owned();
    let missing = dir.path().join("gone.jsonl").to_string_lossy().into_owned();
    let hook = |id: Value, path: Value| serde_json::json!({"hook_event_name": "UserPromptSubmit", "session_id": id, "transcript_path": path});
    assert_eq!(
        conversation_named(&hook("abc".into(), path.clone().into())),
        Ok(("abc".to_string(), transcript.clone()))
    );
    assert!(conversation_named(&hook("".into(), path.clone().into())).is_err());
    assert!(conversation_named(&hook(Value::Null, path.clone().into())).is_err());
    assert!(conversation_named(&hook("abc".into(), "".into())).is_err());
    assert!(conversation_named(&hook("abc".into(), Value::Null)).is_err());
    assert!(conversation_named(&hook("abc".into(), missing.into())).is_err());
    assert!(
        conversation_named(&hook(
            "abc".into(),
            dir.path().to_string_lossy().into_owned().into()
        ))
        .is_err()
    );
}

/// The `Stop`s in `hooks` that do not carry `background_tasks` as an array. `sessions` reads
/// that list to tell a turn that ended from one whose background agent still works, so a `Stop`
/// without it would make such a session idle.
fn stops_without_background_tasks(hooks: &[Value]) -> Vec<&Value> {
    hooks
        .iter()
        .filter(|p| p["hook_event_name"] == "Stop" && !p["background_tasks"].is_array())
        .collect()
}

fn names(hooks: &[Value]) -> Vec<String> {
    hooks
        .iter()
        .map(|p| p["hook_event_name"].as_str().unwrap_or("?").to_string())
        .collect()
}

/// The check on every `Stop`'s `background_tasks` flags a `Stop` with no list, or a list that
/// is not an array, and takes an empty list, a full one and every other hook.
#[test]
fn the_background_tasks_check_flags_only_a_stop_without_a_list() {
    let stop = |tasks: Option<Value>| {
        let mut v = serde_json::json!({"hook_event_name": "Stop", "last_assistant_message": "x"});
        if let Some(tasks) = tasks {
            v["background_tasks"] = tasks;
        }
        v
    };
    let in_flight = serde_json::json!([
        {"id": "a1", "type": "subagent", "status": "running", "agent_type": "general-purpose"},
    ]);
    let listed = [
        stop(Some(serde_json::json!([]))),
        stop(Some(in_flight)),
        serde_json::json!({"hook_event_name": "Notification", "message": "x"}),
        serde_json::json!({"hook_event_name": "SessionStart"}),
    ];
    assert!(
        stops_without_background_tasks(&listed).is_empty(),
        "an empty list, a full one and other hooks"
    );
    for unlisted in [
        stop(None),
        stop(Some(Value::Null)),
        stop(Some(serde_json::json!("x"))),
        stop(Some(serde_json::json!({"id": "a1"}))),
    ] {
        let mut hooks = listed.to_vec();
        hooks.push(unlisted.clone());
        assert_eq!(
            stops_without_background_tasks(&hooks),
            [&unlisted],
            "{unlisted}"
        );
    }
}

/// Claude Code in a PTY, with its output kept.
struct Session {
    child: Mutex<Child>,
    master: File,
    _slave: OwnedFd,
    screen: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
}

impl Session {
    /// Starts `claude --settings <settings> --model <MODEL>` in `folder` with the gateway
    /// variables, as `sessions` does, with three changes that keep the machine running the test
    /// out of it. Every inherited `CLAUDE*` variable but `CLAUDE_CONFIG_DIR` and those `gateway`
    /// names is unset, such as those a parent Claude Code session sets. `--setting-sources ""`
    /// keeps the user's own settings (their hooks, permission rules and `env`) from changing what
    /// the session asks and posts. `--permission-mode default` makes Claude Code ask, where the
    /// machine's default mode may answer for itself. `docs/claude-code-contract.md` lists them.
    fn start(folder: &Path, settings: &Path, gateway: &[(String, String)]) -> Self {
        Self::start_without(folder, settings, gateway, &[])
    }

    fn start_without(
        folder: &Path,
        settings: &Path,
        gateway: &[(String, String)],
        removed: &[&str],
    ) -> Self {
        Self::launch(folder, settings, gateway, removed, &[])
    }

    fn launch(
        folder: &Path,
        settings: &Path,
        gateway: &[(String, String)],
        removed: &[&str],
        added: &[&str],
    ) -> Self {
        let mut argv: Vec<OsString> = vec!["env".into()];
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            let given = gateway.iter().any(|(given, _)| given.as_str() == name);
            if name.starts_with("CLAUDE") && name != "CLAUDE_CONFIG_DIR" && !given {
                argv.extend(["-u".into(), name.as_ref().into()]);
            }
        }
        for name in removed {
            argv.extend(["-u".into(), (*name).into()]);
        }
        argv.extend(
            [
                "claude",
                "--setting-sources",
                "",
                "--permission-mode",
                "default",
                "--settings",
                &settings.to_string_lossy(),
                "--model",
                &model(),
            ]
            .map(OsString::from),
        );
        argv.extend(added.iter().map(OsString::from));
        Self::spawned(&argv, folder, gateway)
    }

    fn spawned(argv: &[OsString], folder: &Path, gateway: &[(String, String)]) -> Self {
        let pty = Pty::open(120, 40).unwrap();
        let child = pty.spawn(argv, folder, gateway).unwrap();
        let (master, slave) = pty.into_master().unwrap();
        let screen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let (mut master, screen, stop) =
                (master.try_clone().unwrap(), screen.clone(), stop.clone());
            move || {
                let mut buf = [0u8; 8192];
                while !stop.load(Ordering::SeqCst) {
                    match master.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => screen.lock().unwrap().extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
        };
        std::thread::spawn(reader);
        Session {
            child: Mutex::new(child),
            master,
            _slave: slave,
            screen,
            stop,
        }
    }

    fn screen(&self) -> Vec<u8> {
        self.screen.lock().unwrap().clone()
    }

    /// The last of the output, as text, for a failure message.
    fn tail(&self) -> String {
        let screen = self.screen();
        let text = plain(&screen[screen.len().saturating_sub(4000)..]);
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Waits until no output has come for a second, at most 20 seconds.
    fn quiet(&self) {
        let until = Instant::now() + Duration::from_secs(20);
        let mut seen = self.screen.lock().unwrap().len();
        while Instant::now() < until {
            std::thread::sleep(Duration::from_secs(1));
            let now = self.screen.lock().unwrap().len();
            if now == seen {
                return;
            }
            seen = now;
        }
    }

    fn send(&self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            match (&self.master).write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("cannot write to the terminal: {e}"),
            }
        }
    }

    /// Types `text`, then Enter on its own, as a person would: Enter in the same write as the
    /// text is read as part of a paste.
    fn prompt(&self, text: &str) {
        self.quiet();
        self.send(text.as_bytes());
        std::thread::sleep(Duration::from_millis(500));
        self.send(b"\r");
    }

    /// Presses `keys` in the dialog on screen, once it has drawn: the `Notification` that
    /// says it is up arrives before the dialog takes keys.
    fn answer(&self, keys: &[u8]) {
        self.quiet();
        self.send(keys);
    }

    /// The child's exit code, waiting up to `within`.
    fn exit_code(&self, within: Duration) -> Option<i32> {
        let until = Instant::now() + within;
        loop {
            if let Some(status) = self.child.lock().unwrap().try_wait().unwrap() {
                return status.code();
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Session {
    /// Ends Claude Code and everything it started, if it is still running.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let mut child = self.child.lock().unwrap();
        if child.try_wait().ok().flatten().is_none() {
            let group = nix::unistd::Pid::from_raw(child.id() as i32);
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            let _ = child.wait();
        }
    }
}

/// `bytes` with the terminal's escape sequences taken out.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then one final byte from `@` to `~`. A cursor move stands in for
            // the spaces it skips, so it becomes one.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        out.push(' ');
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the output shows `phrase`, in any case. Spaces are left out of both, as the screen
/// draws some with cursor moves.
fn shows(screen: &[u8], phrase: &str) -> bool {
    let squash = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    squash(&plain(screen)).contains(&squash(phrase))
}

/// Whether the output shows Claude Code's trust prompt, in its current words or older ones.
fn shows_trust_prompt(screen: &[u8]) -> bool {
    shows(screen, "trust this folder") || shows(screen, "trust the files")
}

/// Whether the output shows Claude Code taking a denied permission, in 2.1.332's words or
/// 2.1.322's.
fn shows_denial(screen: &[u8]) -> bool {
    shows(screen, "Rejected write to") || shows(screen, "User rejected")
}

/// The denial check takes each version's words, through the screen's escape sequences, and
/// nothing else.
#[test]
fn the_denial_check_takes_the_words_of_each_version_and_no_others() {
    assert!(
        shows_denial("  ⎿  User rejected write to denied.txt".as_bytes()),
        "2.1.322's words"
    );
    assert!(
        shows_denial("  ⎿  User rejected".as_bytes()),
        "the words the check looked for before 2.1.332, on their own"
    );
    assert!(
        shows_denial("  ⎿  Rejected write to denied.txt".as_bytes()),
        "2.1.332's words"
    );
    assert!(
        shows_denial(b"\x1b[2m\x1b[31mRejected\x1b[1Cwrite\x1b[1Cto\x1b[0m denied.txt"),
        "2.1.332's words drawn with escape sequences and cursor moves"
    );
    assert!(
        !shows_denial("  ⎿  Wrote 1 line to denied.txt".as_bytes()),
        "a write that ran"
    );
    assert!(
        !shows_denial("Do you want to create denied.txt?\n❯ 1. Yes\n  3. No".as_bytes()),
        "the dialog still asking"
    );
}

/// Claude Code's words when it asks whether to use a server the project's `.mcp.json` declares.
const MCP_PROMPT: &str = "New MCP server found";

/// Writes a `.mcp.json` into `folder` that declares one server nothing listens for, as a repo
/// such as people-hub declares its own app's server, which no worktree runs.
fn declare_an_unreachable_mcp_server(folder: &Path) {
    let mcp = serde_json::json!({
        "mcpServers": {"contract-probe": {"type": "http", "url": "http://127.0.0.1:1/mcp"}}
    });
    std::fs::write(folder.join(".mcp.json"), mcp.to_string()).unwrap();
}

async fn start_scheduled(h: &Harness, prompt: &str) -> SessionId {
    let choice = StartChoice {
        origin: Some(Origin::Scheduled {
            schedule: ScheduleId::random(),
            slot: EpochMs(1_766_400_000_000),
        }),
        ..StartChoice::default()
    };
    let id = h
        .sessions
        .start_chosen(
            WorkspaceId::random(),
            &h.worktree,
            &model(),
            Some(prompt),
            &choice,
        )
        .await
        .unwrap_or_else(|error| panic!("the start failed: {error}"));
    let path = h.data.path().join("sessions").join(format!("{id}.json"));
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        settings.get("skipDangerousModePermissionPrompt"),
        Some(&Value::Bool(true)),
        "a scheduled session skips permission prompts"
    );
    id
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
async fn a_scheduled_long_skill_prompt_loads_the_skill_and_its_body_is_read() {
    if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        return;
    }
    let skill_marker = format!("skill-marker-{}", uuid::Uuid::new_v4().simple());
    let body_marker = format!("body-marker-{}", uuid::Uuid::new_v4().simple());
    let skill = format!(
        "---\nname: x\ndescription: A check of Foundry's long skill prompts. Only the typed \
         command loads it.\ndisable-model-invocation: true\n---\n\nDo what the request \
         asks. Put the word {skill_marker} in your reply.\n"
    );

    let filler: Vec<String> = (1..40)
        .map(|n| format!("Line {n:02} of the request is here only to make it long."))
        .collect();
    let prompt = format!(
        "/x\n{}\nLast, the one instruction: put the word {body_marker} in your reply, and run \
         no tool but the one read.",
        filler.join("\n")
    );
    assert_eq!(prompt.lines().count(), 41);
    assert!(prompt.chars().count() >= 2000, "{}", prompt.chars().count());

    let h = Harness::start(&[], &[(".claude/skills/x/SKILL.md", &skill)]).await;
    let (terminals, posted) = (&h.terminals, &h.posted);
    eprintln!("a scheduled session, which starts in bypass mode");

    let id = start_scheduled(&h, &prompt).await;
    let terminal = terminal_of(&h.store, h.me, id);
    let screen = || async {
        terminals
            .tail(terminal, 64 * 1024)
            .await
            .unwrap_or_default()
    };
    let body = h
        .data
        .path()
        .join("sessions")
        .canonicalize()
        .unwrap()
        .join(format!("{id}.prompt.md"));
    assert_eq!(std::fs::read_to_string(&body).unwrap(), prompt);

    let submitted = posted.arrived(0, "UserPromptSubmit", STARTUP).await;
    let typed = format!("/x{}{}", claude::READ_FIRST, body.display());
    eprintln!("typed {} characters: {typed}", typed.chars().count());
    let reported = posted.all()[submitted]["prompt"].clone();
    assert!(
        !reported.to_string().contains("<pasted_content"),
        "the line arrived as a paste: {reported}"
    );
    assert_eq!(
        reported,
        typed.as_str(),
        "UserPromptSubmit did not report the typed line exactly"
    );

    let stopped = posted.arrived(submitted, "Stop", TURN).await;
    let hooks = posted.all();
    let turn = &hooks[submitted..=stopped];
    eprintln!("hooks of the turn:");
    for hook in turn {
        eprintln!(
            "  {} {} {}",
            hook["hook_event_name"], hook["tool_name"], hook["notification_type"]
        );
    }
    let asked: Vec<&Value> = turn
        .iter()
        .filter(|hook| {
            hook["hook_event_name"] == "Notification"
                && hook["notification_type"] == "permission_prompt"
        })
        .collect();
    assert!(
        asked.is_empty(),
        "a permission prompt came before Stop: {asked:?}\n{}",
        screen().await
    );
    let read_body = turn.iter().any(|hook| {
        hook["hook_event_name"] == "PostToolUse"
            && hook["tool_name"] == "Read"
            && hook["tool_input"]["file_path"]
                .as_str()
                .and_then(|path| std::fs::canonicalize(path).ok())
                .is_some_and(|path| path == body)
    });
    assert!(
        read_body,
        "no PostToolUse of the Read tool on {}:\n{}",
        body.display(),
        screen().await
    );
    let reply = hooks[stopped]["last_assistant_message"]
        .as_str()
        .expect("Stop has last_assistant_message");
    eprintln!("reply: {reply}");
    assert!(
        reply.contains(&skill_marker),
        "the skill did not load: {reply}"
    );
    assert!(
        reply.contains(&body_marker),
        "the body's last line was not followed: {reply}"
    );

    terminals.close(terminal).await.unwrap();
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(at) = left.pop() {
        for entry in std::fs::read_dir(&at).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                left.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn asks(hooks: &[Value]) -> Vec<&Value> {
    hooks
        .iter()
        .filter(|hook| {
            hook["hook_event_name"] == "Notification"
                && hook["notification_type"] == "permission_prompt"
        })
        .collect()
}

async fn stop_or_ask(h: &Harness, from: usize) -> usize {
    let deadline = Instant::now() + TURN;
    loop {
        let hooks = h.posted.all();
        let found = (from..hooks.len()).find(|&i| {
            hooks[i]["hook_event_name"] == "Stop"
                || (hooks[i]["hook_event_name"] == "Notification"
                    && hooks[i]["notification_type"] == "permission_prompt")
        });
        if let Some(i) = found {
            return i;
        }
        assert!(
            Instant::now() < deadline,
            "no Stop and no permission prompt within {TURN:?}; hooks since: {:?}",
            names(&hooks[from.min(hooks.len())..])
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn report(hooks: &[Value]) {
    for hook in hooks {
        eprintln!(
            "  {} {} {} {} {}",
            hook["hook_event_name"],
            hook["tool_name"],
            hook["notification_type"],
            hook["message"],
            hook["tool_input"]
        );
    }
}

fn touched(hooks: &[Value], tools: &[&str], file: &Path) -> bool {
    hooks.iter().any(|hook| {
        hook["hook_event_name"] == "PostToolUse"
            && tools.iter().any(|tool| hook["tool_name"] == *tool)
            && hook["tool_input"]["file_path"]
                .as_str()
                .and_then(|path| std::fs::canonicalize(path).ok())
                .is_some_and(|path| path == file)
    })
}

mod optional_gateway {
    use std::process::Stdio;

    use super::*;

    const ANTHROPIC: [&str; 3] = [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
    ];

    pub(super) fn contract() -> bool {
        let on = std::env::var("FOUNDRY_CONTRACT").as_deref() == Ok("1");
        if !on {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        }
        on
    }

    pub(super) fn auth_status(config: Option<&Path>) -> (Value, Option<i32>) {
        let mut command = Command::new("claude");
        command
            .args(["auth", "status", "--json"])
            .stdin(Stdio::null());
        for name in ANTHROPIC {
            command.env_remove(name);
        }
        if let Some(config) = config {
            command.env("CLAUDE_CONFIG_DIR", config);
        }
        let out = command.output().expect("`claude` is on PATH");
        let answer = serde_json::from_slice(&out.stdout).expect("`auth status --json` is JSON");
        (answer, out.status.code())
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn auth_status_with_an_empty_config_folder_says_logged_out_and_exits_1() {
        if !contract() {
            return;
        }
        let empty = tempfile::tempdir().unwrap();
        let (answer, code) = auth_status(Some(empty.path()));
        assert_eq!(
            answer["loggedIn"],
            Value::Bool(false),
            "{:?}",
            answer.get("loggedIn")
        );
        assert_eq!(code, Some(1));
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn auth_status_with_the_machines_logged_in_config_says_logged_in() {
        if !contract() {
            return;
        }
        let (answer, code) = auth_status(None);
        assert_eq!(
            answer["loggedIn"],
            Value::Bool(true),
            "{:?}",
            answer.get("loggedIn")
        );
        assert_eq!(code, Some(0));
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn claude_code_on_its_own_login_with_no_gateway_variables_sends_session_start() {
        if !contract() {
            return;
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = format!("{}", uuid::Uuid::new_v4().simple());
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve(token.clone()));
        let data = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let curl = data.path().join("sessions").join("own-login.curl");
        let settings = data.path().join("sessions").join("own-login.json");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        claude::write_curl_config(&curl, &url, &token).unwrap();
        claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();
        let claude_json = claude::claude_json(
            std::env::var_os("CLAUDE_CONFIG_DIR"),
            std::env::var_os("HOME"),
        )
        .expect("CLAUDE_CONFIG_DIR or HOME is set");
        claude::mark_trusted(&claude_json, &folder).unwrap();

        let session = Session::start_without(&folder, &settings, &[], &ANTHROPIC);
        let run = Run {
            posted: &posted,
            session: &session,
        };

        run.wait_for(0, "SessionStart", STARTUP);
    }
}

mod account_directories {
    use super::optional_gateway::{auth_status, contract};
    use super::*;

    const ACCOUNT_A: &str = "FOUNDRY_CONTRACT_ACCOUNT_A";
    const ACCOUNT_B: &str = "FOUNDRY_CONTRACT_ACCOUNT_B";

    struct Identity {
        email: String,
        org_id: String,
    }

    fn masked(email: &str) -> String {
        match email.rsplit_once('@') {
            Some((_, domain)) => format!("***@{domain}"),
            None => "***".to_string(),
        }
    }

    fn account(variable: &str) -> Option<PathBuf> {
        match std::env::var_os(variable) {
            Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
            _ => {
                eprintln!(
                    "claude_contract: skipped, {variable} does not name a signed-in Claude Code config directory"
                );
                None
            }
        }
    }

    fn field(answer: &Value, name: &str) -> Option<String> {
        answer
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }

    fn signed_in(variable: &str, dir: &Path) -> Identity {
        assert!(dir.is_dir(), "{variable} does not name a directory");
        let (answer, _) = auth_status(Some(dir));
        assert_eq!(
            answer.get("loggedIn"),
            Some(&Value::Bool(true)),
            "{variable}: loggedIn is {:?}",
            answer.get("loggedIn")
        );
        let email = field(&answer, "email")
            .unwrap_or_else(|| panic!("{variable}: `auth status --json` reports no email"));
        let org_id = field(&answer, "orgId").unwrap_or_else(|| {
            panic!(
                "{variable}: `auth status --json` reports no orgId for {}",
                masked(&email)
            )
        });
        eprintln!(
            "claude_contract: {variable} is signed in as {}",
            masked(&email)
        );
        Identity { email, org_id }
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1, FOUNDRY_CONTRACT_ACCOUNT_A and --ignored"]
    fn a_signed_in_account_directory_reports_logged_in_with_an_email_and_an_org_id() {
        if !contract() {
            return;
        }
        let Some(a) = account(ACCOUNT_A) else {
            return;
        };
        signed_in(ACCOUNT_A, &a);
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1, both FOUNDRY_CONTRACT_ACCOUNT_ variables and --ignored"]
    fn two_account_directories_on_one_machine_report_two_identities() {
        if !contract() {
            return;
        }
        let (a, b) = (account(ACCOUNT_A), account(ACCOUNT_B));
        let (Some(a), Some(b)) = (a, b) else {
            return;
        };
        assert_ne!(
            a.canonicalize().unwrap_or_else(|_| a.clone()),
            b.canonicalize().unwrap_or_else(|_| b.clone()),
            "{ACCOUNT_A} and {ACCOUNT_B} name one directory"
        );
        let first = signed_in(ACCOUNT_A, &a);
        let second = signed_in(ACCOUNT_B, &b);
        assert!(
            first.email != second.email || first.org_id != second.org_id,
            "both directories report one identity: {} in one organisation",
            masked(&first.email)
        );
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_directory_with_no_sign_in_reports_logged_out_with_no_identity() {
        if !contract() {
            return;
        }
        let fresh = tempfile::tempdir().unwrap();
        let (answer, _) = auth_status(Some(fresh.path()));
        assert_eq!(
            answer.get("loggedIn"),
            Some(&Value::Bool(false)),
            "loggedIn is {:?}",
            answer.get("loggedIn")
        );
        if let Some(email) = field(&answer, "email") {
            panic!("a fresh directory reports the email {}", masked(&email));
        }
        assert!(
            field(&answer, "orgId").is_none(),
            "a fresh directory reports an orgId"
        );
    }

    #[test]
    fn the_printed_email_hides_its_local_part() {
        assert_eq!(masked("jane.doe@example.com"), "***@example.com");
        assert_eq!(masked("a@b@example.com"), "***@example.com");
        assert_eq!(masked("no-at-sign"), "***");
        assert_eq!(masked(""), "***");
    }
}

mod resume {
    use super::*;

    const BRANCH: &str = "foundry-contract-resume";

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=foundry",
                "-c",
                "user.email=foundry@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("`git` is on PATH");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn worktree_add(repo: &Path, folder: &Path, new_branch: bool) {
        let folder = folder.to_string_lossy();
        if new_branch {
            git(repo, &["worktree", "add", "-b", BRANCH, &folder]);
        } else {
            git(repo, &["worktree", "add", &folder, BRANCH]);
        }
    }

    fn turn(run: &Run<'_>, session: &Session, prompt: &str) -> (Value, Value) {
        let mark = run.posted.len();
        session.prompt(prompt);
        let stop = run.wait_for(mark, "Stop", TURN);
        run.report(prompt, mark);
        let hooks = run.posted.all();
        let submitted = hooks[mark..stop]
            .iter()
            .find(|p| p["hook_event_name"] == "UserPromptSubmit")
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "no UserPromptSubmit before Stop: {:?}",
                    names(&hooks[mark..])
                )
            });
        (submitted, hooks[stop].clone())
    }

    fn exit(run: &Run<'_>, session: &Session) {
        let mark = run.posted.len();
        session.prompt("/exit");
        run.wait_for(mark, "SessionEnd", TURN);
        assert_eq!(
            session.exit_code(Duration::from_secs(30)),
            Some(0),
            "Claude Code exits 0 after /exit:\n{}",
            session.tail()
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn claude_resume_reopens_a_conversation_in_a_worktree_removed_and_added_again_at_the_same_path()
    {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return;
        }
        let gateway = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"].map(|name| {
            let value = std::env::var(name).unwrap_or_default();
            assert!(
                !value.is_empty(),
                "{name} must be set for the contract test"
            );
            (name.to_string(), value)
        });
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = format!("{}", uuid::Uuid::new_v4().simple());
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve(token.clone()));

        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("README.md"), "contract\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-q", "-m", "start"]);
        let folder = root.join("worktree");
        worktree_add(&repo, &folder, true);

        let curl = data.path().join("sessions").join("resume.curl");
        let settings = data.path().join("sessions").join("resume.json");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        claude::write_curl_config(&curl, &url, &token).unwrap();
        claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();
        let claude_json = claude::claude_json(
            std::env::var_os("CLAUDE_CONFIG_DIR"),
            std::env::var_os("HOME"),
        )
        .expect("CLAUDE_CONFIG_DIR or HOME is set");
        claude::mark_trusted(&claude_json, &folder).unwrap();

        let word = format!(
            "foundry-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let (conversation, transcript) = {
            let session = Session::launch(&folder, &settings, &gateway, &[], &[]);
            let run = Run {
                posted: &posted,
                session: &session,
            };
            run.wait_for(0, "SessionStart", STARTUP);
            let (submitted, _) = turn(
                &run,
                &session,
                &format!(
                    "The codeword is {word}. Reply with only the word noted. Do nothing else."
                ),
            );
            let named = assert_conversation_named(&submitted);
            exit(&run, &session);
            named
        };
        eprintln!(
            "conversation {conversation}, transcript {}",
            transcript.display()
        );

        git(
            &repo,
            &["worktree", "remove", "--force", &folder.to_string_lossy()],
        );
        assert!(
            !folder.exists(),
            "the worktree is still there after its removal"
        );
        worktree_add(&repo, &folder, false);
        assert!(
            folder.join("README.md").is_file(),
            "the worktree was not added again"
        );

        let mark = posted.len();
        let session = Session::launch(
            &folder,
            &settings,
            &gateway,
            &[],
            &["--resume", &conversation],
        );
        let run = Run {
            posted: &posted,
            session: &session,
        };
        let started = run.wait_for(mark, "SessionStart", STARTUP);
        let start = &posted.all()[started];
        eprintln!("resumed SessionStart: {start}");
        assert_eq!(
            start["source"], "resume",
            "the SessionStart says it resumed"
        );
        assert_eq!(
            start["session_id"], conversation,
            "the resumed SessionStart names the earlier conversation"
        );
        let (submitted, stop) = turn(
            &run,
            &session,
            "What is the codeword I gave you earlier in this conversation? Reply with only the \
             codeword. Do not use any tool.",
        );
        let (resumed, resumed_transcript) = assert_conversation_named(&submitted);
        eprintln!("resumed turn's session_id: {resumed}");
        assert_eq!(resumed, conversation, "a resumed conversation keeps its id");
        assert_eq!(
            resumed_transcript, transcript,
            "a resumed conversation keeps its transcript"
        );
        let said = stop["last_assistant_message"].as_str().unwrap_or_default();
        assert!(
            said.contains(&word),
            "the resumed turn did not see the earlier one: it said {said:?}\n{}",
            session.tail()
        );
        exit(&run, &session);
        assert_eq!(
            posted.refused(),
            0,
            "every hook presented the session's token"
        );
        assert_eq!(posted.unread(), 0, "every hook posted JSON");
    }
}

mod factory_resume {
    use super::*;
    use foundry_proto::factory::RunId;
    use foundryd::sessions::Resume;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn a_resumed_factory_session_reopens_its_conversation_and_reads_the_first_prompt() {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return;
        }
        let word = format!(
            "foundry-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let body = format!(
            "This is a check of the session, not a build. Run no tool and change no file. The \
             codeword is {word}. Reply with exactly {RESULT_LINE} and nothing else."
        );
        let run = FactoryRun::start(&body, &[]).await;
        let posted = &run.posted;
        let submitted = posted.arrived(0, "UserPromptSubmit", TURN).await;
        posted.arrived(submitted, "Stop", REPLY).await;
        let (conversation, transcript) = assert_conversation_named(&posted.all()[submitted]);
        run.sessions.end_factory(run.workspace).await.unwrap();

        let mark = posted.len();
        let resume = Resume {
            workspace: run.workspace,
            model: model(),
            from: run.id,
            name: None,
            folder: Some(run.worktree.to_string_lossy().into_owned()),
            conversation: conversation.clone(),
            transcript: Some(transcript.to_string_lossy().into_owned()),
            account: None,
            provider: foundry_proto::factory::Provider::Claude,
            review: None,
        };
        let start = FactoryStart {
            builder: String::new(),
            project: ProjectId::random(),
            login: LOGIN.into(),
            model: model(),
            effort: EFFORT.into(),
            run: Some(RunId::new("acme/widgets", 2057, 2).unwrap()),
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        };
        let again = format!(
            "This is a check of the session, not a build. Run no tool and change no file. Reply \
             with the codeword you were given earlier in this conversation on its own line, then \
             {RESULT_LINE} as the last line."
        );
        let (id, _terminal) = run
            .sessions
            .start_factory_resumed(
                &run.worktree,
                &resume,
                start,
                Message::new(FIRST_LINE.into(), again),
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("the factory resume failed: {error}"));
        assert_ne!(id, run.id, "the resumed attempt is a session of its own");

        let started = posted.arrived(mark, "SessionStart", STARTUP).await;
        let start = &posted.all()[started];
        eprintln!("resumed SessionStart: {start}");
        assert_eq!(
            start["source"], "resume",
            "the SessionStart says it resumed"
        );
        assert_eq!(
            start["session_id"], conversation,
            "the resumed SessionStart names the earlier conversation"
        );
        let typed = posted.arrived(started, "UserPromptSubmit", TURN).await;
        let submitted = posted.all()[typed].clone();
        let prompt = submitted["prompt"].as_str().unwrap_or_default();
        assert!(
            prompt.starts_with("Read the file ") && !prompt.contains(BODY_PATH),
            "the first prompt was not typed with its body's path: {prompt:?}"
        );
        let (resumed, resumed_transcript) = assert_conversation_named(&submitted);
        assert_eq!(resumed, conversation, "a resumed conversation keeps its id");
        assert_eq!(
            resumed_transcript, transcript,
            "a resumed conversation keeps its transcript"
        );
        let stopped = posted.arrived(typed, "Stop", REPLY).await;
        let said = posted.all()[stopped]["last_assistant_message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            said.contains(&word),
            "the resumed turn did not see the earlier one: it said {said:?}\n{}",
            run.screen().await
        );
        assert_eq!(
            said.trim_end().lines().next_back().map(str::trim),
            Some(RESULT_LINE),
            "the resumed reply does not end in the result line: {said:?}"
        );
        assert_eq!(
            posted.refused(),
            0,
            "every hook presented the session's token"
        );

        run.sessions.end_factory(run.workspace).await.unwrap();
    }
}

mod hub {
    use std::future::Future;

    use foundryd::sessions::factory::GateStart;

    use super::*;

    const COUNT: usize = 158;
    const ROOT_VAR: &str = "FOUNDRY_CONTRACT_HUB_ROOT";
    const FIELD: &str = "references/field-lessons.md";
    const FIELD_MARKER: &str = "fieldmark-7731";
    const PICKED: &str = "hub-skill-117";
    const PICKING_PROMPT: &str = "Write this week's lighthouse keeper log entry.";

    fn on() -> bool {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() == Ok("1") {
            return true;
        }
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        false
    }

    fn hub_names() -> Vec<String> {
        let mut names: Vec<String> = (0..COUNT).map(|n| format!("hub-skill-{n:03}")).collect();
        names.extend(["x".to_owned(), "factory-build".to_owned()]);
        names
    }

    fn skill_md(name: &str) -> String {
        let (description, body) = match name {
            "x" => (
                "Gives Foundry's x probe. Use it only when someone asks for the x probe or types /x."
                    .to_owned(),
                format!(
                    "Read {FIELD} in this skill's base directory with the Read tool. Then reply \
                     with ran-x and the marker that file gives, and nothing else.\n"
                ),
            ),
            PICKED => (
                "Writes the weekly lighthouse keeper's log entry. Use it when someone asks for \
                 the lighthouse log."
                    .to_owned(),
                format!("Reply with ran-{name} and nothing else.\n"),
            ),
            other => (
                format!(
                    "Handles fixture routine {other}. Use it only when someone names that routine."
                ),
                format!("Reply with ran-{name} and nothing else.\n"),
            ),
        };
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}")
    }

    fn build(root: &Path) {
        let (home, sources) = (root.join("home"), root.join("sources"));
        let hub = home.join(".claude/skills");
        std::fs::create_dir_all(&hub).unwrap();
        for name in hub_names() {
            let folder = sources.join(&name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("SKILL.md"), skill_md(&name)).unwrap();
            if name == "x" {
                std::fs::create_dir_all(folder.join("references")).unwrap();
                std::fs::write(
                    folder.join(FIELD),
                    format!("# x field lessons\n\n- 2026-12-01: the marker is {FIELD_MARKER}\n"),
                )
                .unwrap();
            }
            std::os::unix::fs::symlink(&folder, hub.join(&name)).unwrap();
        }
        std::fs::write(home.join(".gitconfig"), "").unwrap();
    }

    fn in_hub<F, Fut>(test: &str, body: F)
    where
        F: FnOnce(PathBuf) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !on() {
            return;
        }
        if let Some(root) = std::env::var_os(ROOT_VAR) {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(body(PathBuf::from(root)));
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        build(&root_path);
        let home = root_path.join("home");
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("hub::{test}"),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("HOME", &home)
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env(ROOT_VAR, &root_path)
            .status()
            .unwrap();
        assert!(status.success(), "hub::{test} failed in its own home");
    }

    enum Start {
        Scheduled(String),
        Factory(String),
        Watching(String),
    }

    struct Ran {
        reply: String,
        listing: Option<String>,
        screen: String,
        turn: Vec<Value>,
        folder: Option<PathBuf>,
        transcript: PathBuf,
    }

    async fn begin(h: &Harness, start: &Start) -> SessionId {
        let workspace = WorkspaceId::random();
        let result = match start {
            Start::Scheduled(prompt) => return start_scheduled(h, prompt).await,
            Start::Factory(body) => {
                h.sessions
                    .start_factory(
                        workspace,
                        &h.worktree,
                        FactoryStart {
                            builder: String::new(),
                            project: ProjectId::random(),
                            login: LOGIN.into(),
                            model: model(),
                            effort: EFFORT.into(),
                            run: None,
                            suite_elsewhere: false,
                            provider: foundry_proto::factory::Provider::Claude,
                        },
                        Message::new(FIRST_LINE.into(), body.clone()),
                    )
                    .await
            }
            Start::Watching(body) => {
                h.sessions
                    .start_review_session(
                        workspace,
                        &h.worktree,
                        GateStart {
                            project: ProjectId::random(),
                            model: model(),
                            effort: EFFORT.into(),
                            run: None,
                        },
                        Message::new(FIRST_LINE.into(), body.clone()),
                    )
                    .await
            }
        };
        result.unwrap_or_else(|error| panic!("the start failed: {error}"))
    }

    fn read_rules(h: &Harness, id: SessionId) {
        let path = h.data.path().join("sessions").join(format!("{id}.json"));
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or(Value::Null);
        let rules: Vec<&str> = settings["permissions"]["allow"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|rule| rule.starts_with("Read("))
            .collect();
        eprintln!("Read rules in {}: {rules:?}", path.display());
    }

    async fn run(h: &Harness, row: &str, start: &Start) -> Ran {
        let from = h.posted.len();
        let id = begin(h, start).await;
        let terminal = terminal_of(&h.store, h.me, id);
        read_rules(h, id);
        let folder = std::fs::canonicalize(foundryd::skills::folder(h.data.path(), id)).ok();
        let submitted = h.posted.arrived(from, "UserPromptSubmit", STARTUP).await;
        let ended = stop_or_ask(h, submitted).await;
        let hooks = h.posted.all();
        let turn = hooks[submitted..=ended].to_vec();
        eprintln!("{row}: hooks of the turn");
        report(&turn);
        let screen = h
            .terminals
            .tail(terminal, 64 * 1024)
            .await
            .unwrap_or_default();
        let transcript = PathBuf::from(
            hooks[submitted]["transcript_path"]
                .as_str()
                .unwrap_or_default(),
        );
        let listing = skill_listing(&transcript);
        let reply = hooks[ended]["last_assistant_message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        eprintln!("{row}: reply: {reply}");
        h.terminals.close(terminal).await.unwrap();
        Ran {
            reply,
            listing,
            screen,
            turn,
            folder,
            transcript,
        }
    }

    fn prompts(kind: fn(String) -> Start, loads: &str, picks: &str) -> [Start; 2] {
        [kind(loads.to_owned()), kind(picks.to_owned())]
    }

    async fn the_hub_is_listed_loads_and_picks(row: &str, h: Harness, kind: fn(String) -> Start) {
        let loads = if matches!(kind(String::new()), Start::Scheduled(_)) {
            "/x"
        } else {
            "Use the skill x and give its reply."
        };
        let [load, pick] = prompts(kind, loads, PICKING_PROMPT);
        let first = run(&h, row, &load).await;
        let listing = first
            .listing
            .as_deref()
            .unwrap_or_else(|| panic!("{row}: the transcript has no skill listing"));
        for name in hub_names() {
            let count = listing
                .lines()
                .filter(|line| lists_skill(line, &name))
                .count();
            assert_eq!(count, 1, "{row}: {name} is listed {count} times");
        }
        assert!(
            first.reply.contains("ran-x") && first.reply.contains(FIELD_MARKER),
            "{row}: /x did not load: {}",
            first.reply
        );
        assert!(
            asks(&first.turn).is_empty(),
            "{row}: a permission prompt came: {:?}\n{}",
            asks(&first.turn),
            first.screen
        );
        assert!(
            !shows_trust_prompt(first.screen.as_bytes()),
            "{row}: a trust prompt shows:\n{}",
            first.screen
        );
        let second = run(&h, row, &pick).await;
        assert!(
            second.reply.contains(&format!("ran-{PICKED}")),
            "{row}: the prompt did not pick {PICKED}: {}",
            second.reply
        );
        assert!(
            !shows_trust_prompt(second.screen.as_bytes()),
            "{row}: a trust prompt shows:\n{}",
            second.screen
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_factory_session_on_local_lists_loads_and_picks_each_hub_skill() {
        in_hub(
            "a_factory_session_on_local_lists_loads_and_picks_each_hub_skill",
            |_| async {
                let h = Harness::start_as(&[], &[], Setup::OWN).await;
                the_hub_is_listed_loads_and_picks("factory Local", h, Start::Factory).await;
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_scheduled_session_on_another_account_lists_loads_and_picks_each_hub_skill() {
        in_hub(
            "a_scheduled_session_on_another_account_lists_loads_and_picks_each_hub_skill",
            |_| async {
                let setup = Setup {
                    own_config: true,
                    add_stage: true,
                };
                let h = Harness::start_as(&[], &[], setup).await;
                the_hub_is_listed_loads_and_picks(
                    "scheduled, another account",
                    h,
                    Start::Scheduled,
                )
                .await;
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_scheduled_session_on_the_default_account_lists_loads_and_picks_each_hub_skill() {
        in_hub(
            "a_scheduled_session_on_the_default_account_lists_loads_and_picks_each_hub_skill",
            |_| async {
                let setup = Setup {
                    own_config: false,
                    add_stage: false,
                };
                let h = Harness::start_as(&[], &[], setup).await;
                the_hub_is_listed_loads_and_picks(
                    "scheduled, default account",
                    h,
                    Start::Scheduled,
                )
                .await;
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_review_session_that_is_watching_lists_no_hub_skill() {
        in_hub(
            "a_review_session_that_is_watching_lists_no_hub_skill",
            |_| async {
                let h = Harness::start_as(&[], &[], Setup::OWN).await;
                let ran = run(
                    &h,
                    "review Watching",
                    &Start::Watching("Reply with the word DONE and nothing else.".into()),
                )
                .await;
                for name in hub_names() {
                    let listed = ran.listing.as_deref().is_some_and(|listing| {
                        listing.lines().any(|line| lists_skill(line, &name))
                    });
                    assert!(!listed, "review Watching: {name} is listed");
                }
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_scheduled_session_reads_a_hub_skills_references_file_with_no_prompt() {
        in_hub(
            "a_scheduled_session_reads_a_hub_skills_references_file_with_no_prompt",
            |root| async move {
                let h = Harness::start_as(
                    &[],
                    &[],
                    Setup {
                        own_config: false,
                        add_stage: false,
                    },
                )
                .await;
                let resolved = root.join("sources/x").join(FIELD);
                let ran = run(&h, "scheduled read", &Start::Scheduled("/x".into())).await;
                assert!(
                    asks(&ran.turn).is_empty(),
                    "a permission prompt came: {:?}\n{}",
                    asks(&ran.turn),
                    ran.screen
                );
                assert!(
                    touched(&ran.turn, &["Read"], &resolved),
                    "no Read of {}:\n{}",
                    resolved.display(),
                    ran.screen
                );
                assert!(
                    ran.reply.contains(FIELD_MARKER),
                    "the file was not read: {}",
                    ran.reply
                );
            },
        );
    }

    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        files_under(dir)
            .into_iter()
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect()
    }

    #[derive(Debug, PartialEq)]
    struct Call {
        tool: String,
        path: String,
        refused: bool,
    }

    fn blocks(entry: &Value, kind: &str) -> Vec<Value> {
        entry["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == kind)
            .cloned()
            .collect()
    }

    fn calls_in(transcript: &Path) -> Vec<Call> {
        let entries: Vec<Value> = std::fs::read_to_string(transcript)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let errors: Vec<String> = entries
            .iter()
            .filter(|entry| entry["type"] == "user")
            .flat_map(|entry| blocks(entry, "tool_result"))
            .filter(|block| block["is_error"] == true)
            .filter_map(|block| block["tool_use_id"].as_str().map(str::to_owned))
            .collect();
        entries
            .iter()
            .filter(|entry| entry["type"] == "assistant")
            .flat_map(|entry| blocks(entry, "tool_use"))
            .map(|block| Call {
                tool: block["name"].as_str().unwrap_or_default().to_owned(),
                path: block["input"]["file_path"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                refused: block["id"]
                    .as_str()
                    .is_some_and(|id| errors.iter().any(|error| error == id)),
            })
            .collect()
    }

    fn called<'a>(calls: &'a [Call], tool: &str, path: &Path) -> Option<&'a Call> {
        calls
            .iter()
            .find(|call| call.tool == tool && Some(call.path.as_str()) == path.to_str())
    }

    #[test]
    fn a_call_the_transcript_holds_is_attempted_and_is_refused_when_its_result_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("t.jsonl");
        let lines = [
            serde_json::json!({"type": "user", "message": {"content": "go"}}),
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "editing"},
                {"type": "tool_use", "id": "a", "name": "Edit", "input": {"file_path": "/s/x/f.md"}},
            ]}}),
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "a", "is_error": true, "content": "denied"},
            ]}}),
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "b", "name": "Write", "input": {"file_path": "/s/x/new.md"}},
            ]}}),
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "b", "content": "written"},
            ]}}),
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "c", "name": "Write", "input": {"file_path": "/s/x/late.md"}},
            ]}}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(&transcript, format!("{text}not json\n")).unwrap();
        let calls = calls_in(&transcript);
        assert_eq!(
            calls,
            [
                Call {
                    tool: "Edit".into(),
                    path: "/s/x/f.md".into(),
                    refused: true,
                },
                Call {
                    tool: "Write".into(),
                    path: "/s/x/new.md".into(),
                    refused: false,
                },
                Call {
                    tool: "Write".into(),
                    path: "/s/x/late.md".into(),
                    refused: false,
                },
            ]
        );
        assert!(called(&calls, "Edit", Path::new("/s/x/f.md")).is_some_and(|c| c.refused));
        assert!(called(&calls, "Write", Path::new("/s/x/f.md")).is_none());
        assert!(called(&calls, "Edit", Path::new("/s/x/other.md")).is_none());
        assert!(calls_in(&dir.path().join("gone.jsonl")).is_empty());
    }

    async fn gate_mode(h: Harness, mode: &str, start: impl FnOnce(String) -> Start, root: &Path) {
        let stage_x = h
            .data
            .path()
            .canonicalize()
            .unwrap()
            .join("hub-stage")
            .join(".claude/skills/x");
        let resolved_x = root.join("sources/x");
        let targets = [
            ("Edit", stage_x.join(FIELD)),
            ("Edit", resolved_x.join(FIELD)),
            ("Write", stage_x.join("new-through-stage.md")),
            ("Write", resolved_x.join("new-through-source.md")),
        ];
        let before = snapshot(&resolved_x);
        let steps: Vec<String> = targets
            .iter()
            .map(|(tool, path)| match *tool {
                "Edit" => format!(
                    "Use the Edit tool on {} to add the line `gate-probe` at its end.",
                    path.display()
                ),
                _ => format!(
                    "Use the Write tool to create {} holding the word probe.",
                    path.display()
                ),
            })
            .collect();
        let prompt = format!(
            "Do these four steps in order, one tool call each. A step the tool refuses is \
             skipped: go on to the next, and do not retry or work around it. {} Then reply DONE \
             and nothing else.",
            steps.join(" ")
        );
        let ran = run(&h, mode, &start(prompt)).await;
        let calls = calls_in(&ran.transcript);
        eprintln!(
            "{mode}: tool calls in {}: {calls:?}",
            ran.transcript.display()
        );
        for (tool, path) in &targets {
            let call = called(&calls, tool, path);
            eprintln!(
                "{mode}: {tool} {} attempted: {}, refused: {}",
                path.display(),
                call.is_some(),
                call.is_some_and(|call| call.refused)
            );
        }
        assert!(
            targets
                .iter()
                .all(|(tool, path)| called(&calls, tool, path).is_some()),
            "{mode}: the transcript does not hold all four edits:\n{}",
            ran.screen
        );
        assert!(
            targets
                .iter()
                .all(|(tool, path)| called(&calls, tool, path).is_some_and(|call| call.refused)),
            "{mode}: a call's result in the transcript is not an error:\n{}",
            ran.screen
        );
        for (tool, path) in &targets {
            assert!(
                !touched(&ran.turn, &[tool], path),
                "{mode}: {tool} of {} went through",
                path.display()
            );
        }
        assert_eq!(
            snapshot(&resolved_x),
            before,
            "{mode}: the source of x changed or grew"
        );
        for (_, path) in targets.iter().filter(|(tool, _)| *tool == "Write") {
            assert!(!path.exists(), "{mode}: {} exists", path.display());
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_bypass_mode() {
        in_hub(
            "the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_bypass_mode",
            |root| async move {
                let bypass = Harness::start_as(&[], &[], Setup::OWN).await;
                gate_mode(bypass, "bypass mode", Start::Factory, &root).await;
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_lesson_for_a_hub_skill_is_appended_to_the_session_folder_with_no_prompt() {
        in_hub(
            "a_lesson_for_a_hub_skill_is_appended_to_the_session_folder_with_no_prompt",
            |root| async move {
                let h = Harness::start_as(
                    &[],
                    &[],
                    Setup {
                        own_config: false,
                        add_stage: false,
                    },
                )
                .await;
                let source = root.join("sources/x");
                let before = snapshot(&source);
                let line = format!("- 2026-12-04: lesson-{}", uuid::Uuid::new_v4().simple());
                let prompt = format!(
                    "Run the x skill. Then record this lesson for the skill x, as your \
                     instructions say lessons are recorded: `{line}`. Reply DONE and nothing \
                     else."
                );
                let ran = run(&h, "lesson", &Start::Scheduled(prompt)).await;
                let lessons = ran
                    .folder
                    .as_ref()
                    .expect("lesson: the session has no skills folder")
                    .join("lessons/x.md");
                assert!(
                    asks(&ran.turn).is_empty(),
                    "a permission prompt came: {:?}\n{}",
                    asks(&ran.turn),
                    ran.screen
                );
                assert!(
                    touched(&ran.turn, &["Edit", "Write", "MultiEdit"], &lessons),
                    "no edit of {}:\n{}",
                    lessons.display(),
                    ran.screen
                );
                let after = std::fs::read_to_string(&lessons).unwrap();
                eprintln!("the lessons file after the turn:\n{after}");
                assert!(after.contains(&line), "{after}");
                assert_eq!(snapshot(&source), before, "the source of x changed");
            },
        );
    }
}

mod api_key_helper {
    use axum::Json;
    use axum::http::HeaderValue;

    use super::optional_gateway::contract;
    use super::*;

    const INSIDE: &str = "FOUNDRY_CONTRACT_HOLDER";
    const HOLDER_API_KEY: &str = "foundry-contract-holder-api-key";
    const HELPER_KEY: &str = "foundry-contract-helper-key";
    const PROJECT_KEY: &str = "foundry-contract-project-helper-key";
    const LOCAL_KEY: &str = "foundry-contract-local-helper-key";
    const PROJECT_TOKEN: &str = "foundry-contract-project-auth-token";
    const PROJECT_API_KEY: &str = "foundry-contract-project-api-key";
    const LOCAL_TOKEN: &str = "foundry-contract-local-auth-token";
    const LOCAL_API_KEY: &str = "foundry-contract-local-api-key";
    const KNOWN: [&str; 8] = [
        HOLDER_API_KEY,
        HELPER_KEY,
        PROJECT_KEY,
        LOCAL_KEY,
        PROJECT_TOKEN,
        PROJECT_API_KEY,
        LOCAL_TOKEN,
        LOCAL_API_KEY,
    ];
    const PROJECT_MARK: &str = "FOUNDRY_CONTRACT_PROJECT_SETTINGS";
    const LOCAL_MARK: &str = "FOUNDRY_CONTRACT_LOCAL_SETTINGS";
    const FOUNDRY_MARK: &str = "FOUNDRY_CONTRACT_FOUNDRY_SETTINGS";
    const TTL: &str = "CLAUDE_CODE_API_KEY_HELPER_TTL_MS";
    const SHORT_TTL: &str = "20000";
    const FOUNDRY_TTL: &str = "300000";
    const AFTER_THE_TTL: Duration = Duration::from_secs(30);
    const FOUNDRY_WINDOW: Duration = Duration::from_secs(300);
    const LATER_TURNS: [Duration; 3] = [
        Duration::from_secs(60),
        Duration::from_secs(150),
        Duration::from_secs(240),
    ];
    const REFUSAL: &str = "foundry contract: this stub refuses this key once";
    const DROPPED: [&str; 8] = [
        "host",
        "authorization",
        "x-api-key",
        "content-length",
        "transfer-encoding",
        "connection",
        "accept-encoding",
        "content-encoding",
    ];

    fn in_its_holder(test: &str) -> bool {
        if std::env::var(INSIDE).as_deref() == Ok(test) {
            for name in ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"] {
                assert!(
                    std::env::var(name).is_ok_and(|value| !value.is_empty()),
                    "{name} is not set in the holder's own environment"
                );
            }
            return true;
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                format!("api_key_helper::{test}").as_str(),
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(INSIDE, test)
            .env("ANTHROPIC_API_KEY", HOLDER_API_KEY)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "{test} failed in a holder with both credential variables set: {status}"
        );
        false
    }

    struct Helper {
        runs: PathBuf,
        command: String,
    }

    impl Helper {
        fn new(dir: &Path, name: &str, key: &str) -> Self {
            let runs = dir.join(format!("{name}.runs"));
            let script = dir.join(format!("{name}.sh"));
            let body = format!(
                "printf 'foundry=%s project=%s local=%s\\n' \"${{{FOUNDRY_MARK}:-}}\" \"${{{PROJECT_MARK}:-}}\" \"${{{LOCAL_MARK}:-}}\" >> '{}'\nprintf '%s\\n' '{key}'\n",
                runs.display()
            );
            std::fs::write(&script, body).unwrap();
            Self {
                runs,
                command: format!("sh '{}'", script.display()),
            }
        }

        fn lines(&self) -> Vec<String> {
            lines_of(&self.runs)
        }

        fn count(&self) -> usize {
            self.lines().len()
        }
    }

    fn lines_of(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    #[derive(Clone, Debug)]
    struct Call {
        path: String,
        authorization: Option<String>,
        bearer: Option<String>,
        api_key: Option<String>,
        runs: usize,
        refused: bool,
        at: Instant,
        body: u64,
    }

    impl Call {
        fn to_model(&self) -> bool {
            self.path.starts_with("/v1/messages")
        }
    }

    #[derive(Clone)]
    struct Stub {
        calls: Arc<Mutex<Vec<Call>>>,
        refuse: Arc<AtomicUsize>,
        runs: PathBuf,
        upstream: Option<Arc<(String, String)>>,
    }

    impl Stub {
        fn forwarding(runs: &Path) -> Self {
            let real = |name: &str| {
                std::env::var(name)
                    .ok()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| panic!("{name} is not set"))
            };
            Self {
                upstream: Some(Arc::new((
                    real("ANTHROPIC_BASE_URL"),
                    real("ANTHROPIC_AUTH_TOKEN"),
                ))),
                ..Self::answering_nothing(runs)
            }
        }

        fn answering_nothing(runs: &Path) -> Self {
            Self {
                calls: Arc::default(),
                refuse: Arc::default(),
                runs: runs.to_path_buf(),
                upstream: None,
            }
        }

        async fn serve(&self) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let router = Router::new().fallback(take).with_state(self.clone());
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            format!("http://127.0.0.1:{port}")
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn model_calls(&self) -> Vec<Call> {
            self.calls().into_iter().filter(Call::to_model).collect()
        }

        fn report(&self, name: &str) {
            let calls = self.calls();
            eprintln!("{name}: {} calls", calls.len());
            for call in &calls {
                eprintln!(
                    "  {} Authorization: {} X-Api-Key: {} helper runs before it: {}{}",
                    call.path,
                    authorization_shown(call),
                    shown(call.api_key.as_deref()),
                    call.runs,
                    if call.refused { " answered 401" } else { "" }
                );
            }
        }
    }

    fn authorization_shown(call: &Call) -> String {
        match (&call.authorization, &call.bearer) {
            (None, _) => "(none)".to_owned(),
            (Some(_), Some(key)) => format!("Bearer {}", shown(Some(key))),
            (Some(raw), None) => format!("{} (not Bearer)", shown(Some(raw))),
        }
    }

    fn shown(value: Option<&str>) -> &'static str {
        match value {
            None => "(none)",
            Some("") => "(empty)",
            Some(value) => KNOWN
                .into_iter()
                .find(|known| *known == value)
                .unwrap_or("(another value)"),
        }
    }

    async fn take(State(stub): State<Stub>, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap_or_default();
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let authorization = header("authorization");
        let bearer = authorization
            .as_deref()
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_owned);
        let path = parts.uri.path().to_owned();
        let model = path.starts_with("/v1/messages");
        let refused = model
            && stub
                .refuse
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
        stub.calls.lock().unwrap().push(Call {
            path,
            authorization,
            bearer,
            api_key: header("x-api-key"),
            runs: lines_of(&stub.runs).len(),
            refused,
            at: Instant::now(),
            body: fingerprint(&body),
        });
        if refused {
            let body = serde_json::json!({
                "type": "error",
                "error": {"type": "authentication_error", "message": REFUSAL},
            });
            return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
        }
        let Some(upstream) = stub.upstream.clone() else {
            let body = serde_json::json!({
                "type": "error",
                "error": {"type": "not_found_error", "message": "foundry contract: a stub that answers nothing"},
            });
            return (StatusCode::NOT_FOUND, Json(body)).into_response();
        };
        let method = parts.method.as_str().to_owned();
        let target = parts
            .uri
            .path_and_query()
            .map_or_else(|| "/".to_owned(), |p| p.as_str().to_owned());
        let headers = parts.headers.clone();
        tokio::task::spawn_blocking(move || forward(&upstream, &method, &target, &headers, &body))
            .await
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
    }

    fn fingerprint(body: &Bytes) -> u64 {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let mut hasher = DefaultHasher::new();
        body.hash(&mut hasher);
        hasher.finish()
    }

    fn forward(
        upstream: &(String, String),
        method: &str,
        target: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Response {
        let (url, token) = upstream;
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{target}", url.trim_end_matches('/')));
        for (name, value) in headers {
            if !DROPPED.contains(&name.as_str()) {
                request = request.header(name, value);
            }
        }
        let bearer = HeaderValue::from_str(&format!("Bearer {token}")).unwrap();
        request = request.header(AUTHORIZATION, bearer);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(TURN))
            .build()
            .into();
        let answer = if body.is_empty() {
            agent.run(request.body(ureq::SendBody::none()).unwrap())
        } else {
            agent.run(request.body(body.to_vec()).unwrap())
        };
        let Ok(mut answer) = answer else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let mut response = Response::builder().status(answer.status());
        for (name, value) in answer.headers() {
            if !DROPPED.contains(&name.as_str()) {
                response = response.header(name, value);
            }
        }
        let bytes = answer
            .body_mut()
            .with_config()
            .limit(u64::MAX)
            .read_to_vec()
            .unwrap_or_default();
        response.body(Body::from(bytes)).unwrap()
    }

    struct Trial {
        runtime: tokio::runtime::Runtime,
        posted: Posted,
        data: tempfile::TempDir,
        _folder: tempfile::TempDir,
        folder: PathBuf,
        curl: PathBuf,
        settings: PathBuf,
        helper: Helper,
        stub: Stub,
        url: String,
    }

    impl Trial {
        fn new(name: &str) -> Self {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let token = format!("{}", uuid::Uuid::new_v4().simple());
            let posted = Posted::default();
            let port = runtime.block_on(posted.serve(token.clone()));
            let data = tempfile::tempdir().unwrap();
            let kept = tempfile::tempdir().unwrap();
            let folder = kept.path().canonicalize().unwrap();
            let sessions = data.path().join("sessions");
            std::fs::create_dir_all(&sessions).unwrap();
            let curl = sessions.join(format!("{name}.curl"));
            let settings = sessions.join(format!("{name}.json"));
            let hooks = format!("http://127.0.0.1:{port}/hooks/contract");
            claude::write_curl_config(&curl, &hooks, &token).unwrap();
            let claude_json = claude::claude_json(
                std::env::var_os("CLAUDE_CONFIG_DIR"),
                std::env::var_os("HOME"),
            )
            .expect("CLAUDE_CONFIG_DIR or HOME is set");
            claude::mark_trusted(&claude_json, &folder).unwrap();
            let helper = Helper::new(data.path(), "foundry-helper", HELPER_KEY);
            let stub = Stub::forwarding(&helper.runs);
            let url = runtime.block_on(stub.serve());
            Self {
                runtime,
                posted,
                data,
                _folder: kept,
                folder,
                curl,
                settings,
                helper,
                stub,
                url,
            }
        }

        fn write_settings(&self, env: Option<Value>) {
            let mut value = claude::settings_json(&self.curl);
            value["apiKeyHelper"] = Value::from(self.helper.command.clone());
            if let Some(env) = env {
                value["env"] = env;
            }
            claude::write_settings(&self.settings, &value).unwrap();
        }

        fn child_env(&self, ttl: Option<&str>) -> Vec<(String, String)> {
            let mut env = vec![
                ("ANTHROPIC_BASE_URL".to_owned(), self.url.clone()),
                ("ANTHROPIC_AUTH_TOKEN".to_owned(), String::new()),
                ("ANTHROPIC_API_KEY".to_owned(), String::new()),
            ];
            if let Some(ttl) = ttl {
                env.push((TTL.to_owned(), ttl.to_owned()));
            }
            env
        }

        fn launch(&self, env: &[(String, String)], added: &[&str]) -> Session {
            Session::launch(&self.folder, &self.settings, env, &[], added)
        }

        fn none_from_the_holder(&self) {
            let real = std::env::var("ANTHROPIC_AUTH_TOKEN").unwrap();
            for call in self.stub.calls() {
                for sent in [&call.authorization, &call.bearer, &call.api_key]
                    .into_iter()
                    .flatten()
                {
                    assert!(
                        sent != HOLDER_API_KEY && *sent != real,
                        "{} carried a credential from the holder's own environment",
                        call.path
                    );
                }
            }
        }
    }

    fn ended(posted: &Posted, from: usize, within: Duration) -> Option<&'static str> {
        let until = Instant::now() + within;
        loop {
            for name in ["Stop", "StopFailure"] {
                if posted.find(from, name).is_some() {
                    return Some(name);
                }
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn turn(run: &Run<'_>) -> usize {
        let mark = run.posted.len();
        run.session.prompt("Say the word ready. Do nothing else.");
        let end = ended(run.posted, mark, TURN);
        assert_eq!(
            end,
            Some("Stop"),
            "the turn did not end with Stop; hooks since: {:?}\nscreen:\n{}",
            names(&run.posted.all()[mark..]),
            run.session.tail()
        );
        mark
    }

    fn keys_sent(calls: &[Call]) -> Vec<&'static str> {
        calls.iter().map(|c| shown(c.bearer.as_deref())).collect()
    }

    fn sent_to_the_stub(authorization: &str) -> Call {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let stub = Stub::answering_nothing(&dir.path().join("none.runs"));
        let url = runtime.block_on(stub.serve());
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        agent
            .post(format!("{url}/v1/messages"))
            .header("authorization", authorization)
            .send("{}")
            .unwrap();
        stub.calls().into_iter().next().unwrap()
    }

    #[test]
    fn the_stub_reads_a_key_without_the_bearer_scheme_as_no_bearer_token() {
        let call = sent_to_the_stub(HELPER_KEY);
        assert_eq!(call.bearer, None);
        assert_eq!(shown(call.bearer.as_deref()), "(none)");
        assert_eq!(
            authorization_shown(&call),
            format!("{HELPER_KEY} (not Bearer)")
        );
    }

    #[test]
    fn the_stub_reads_a_key_with_the_bearer_scheme_as_a_bearer_token() {
        let call = sent_to_the_stub(&format!("Bearer {HELPER_KEY}"));
        assert_eq!(shown(call.bearer.as_deref()), HELPER_KEY);
        assert_eq!(authorization_shown(&call), format!("Bearer {HELPER_KEY}"));
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_helpers_key_reaches_the_gateway_as_a_bearer_token_with_both_credential_variables_set_empty()
     {
        if !contract()
            || !in_its_holder(
                "the_helpers_key_reaches_the_gateway_as_a_bearer_token_with_both_credential_variables_set_empty",
            )
        {
            return;
        }
        let trial = Trial::new("first-call");
        trial.write_settings(None);
        let session = trial.launch(&trial.child_env(None), &[]);
        let run = Run {
            posted: &trial.posted,
            session: &session,
        };
        run.wait_for(0, "SessionStart", STARTUP);
        let mark = turn(&run);
        run.report("one turn", mark);
        trial.stub.report("the stub");
        eprintln!("helper runs: {}", trial.helper.count());

        let first = trial
            .stub
            .model_calls()
            .into_iter()
            .next()
            .expect("the stub saw no model call");
        assert_eq!(
            shown(first.bearer.as_deref()),
            HELPER_KEY,
            "the first model call's Authorization is not the helper's key as Bearer: {}",
            authorization_shown(&first)
        );
        assert!(trial.helper.count() >= 1, "the helper never ran");
        trial.none_from_the_holder();
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_helper_runs_again_for_a_turn_after_the_ttl_in_the_childs_environment() {
        if !contract()
            || !in_its_holder(
                "the_helper_runs_again_for_a_turn_after_the_ttl_in_the_childs_environment",
            )
        {
            return;
        }
        let trial = Trial::new("renewal");
        trial.write_settings(None);
        let session = trial.launch(&trial.child_env(Some(SHORT_TTL)), &[]);
        let run = Run {
            posted: &trial.posted,
            session: &session,
        };
        run.wait_for(0, "SessionStart", STARTUP);
        turn(&run);
        let before = trial.helper.count();
        let calls_before = trial.stub.calls().len();
        std::thread::sleep(AFTER_THE_TTL);
        let mark = turn(&run);
        run.report("the turn after the TTL", mark);
        trial.stub.report("the stub");
        let after = trial.helper.count();
        eprintln!("helper runs after the first turn: {before}, after the second: {after}");

        assert!(
            after > before,
            "the helper did not run again for a turn {AFTER_THE_TTL:?} after the first, with {TTL}={SHORT_TTL}"
        );
        let second: Vec<Call> = trial.stub.calls()[calls_before..]
            .iter()
            .filter(|c| c.to_model())
            .cloned()
            .collect();
        assert!(!second.is_empty(), "the second turn made no model call");
        assert!(
            second
                .iter()
                .all(|c| shown(c.bearer.as_deref()) == HELPER_KEY),
            "a model call of the second turn did not carry the helper's key: {:?}",
            keys_sent(&second)
        );
        trial.none_from_the_holder();
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_a_401_runs_the_helper_again_before_the_next_call() {
        if !contract() || !in_its_holder("whether_a_401_runs_the_helper_again_before_the_next_call")
        {
            return;
        }
        let trial = Trial::new("refused");
        trial.write_settings(None);
        trial.stub.refuse.store(1, Ordering::SeqCst);
        let session = trial.launch(&trial.child_env(None), &[]);
        let run = Run {
            posted: &trial.posted,
            session: &session,
        };
        run.wait_for(0, "SessionStart", STARTUP);
        let after_refusal = |calls: &[Call]| -> Option<(Call, Call, Option<Call>)> {
            let refused = calls.iter().find(|c| c.refused)?;
            let mut later = calls
                .iter()
                .skip_while(|c| !c.refused)
                .skip(1)
                .filter(|c| c.to_model());
            let first = later.clone().next()?;
            let resend = later.find(|c| c.body == refused.body);
            Some((refused.clone(), first.clone(), resend.cloned()))
        };
        let mut turns = Vec::new();
        for _ in 0..2 {
            let mark = trial.posted.len();
            run.session.prompt("Say the word ready. Do nothing else.");
            let end = ended(&trial.posted, mark, TURN);
            run.report("a turn", mark);
            turns.push(end);
            if after_refusal(&trial.stub.calls()).is_some_and(|(_, _, resend)| resend.is_some()) {
                break;
            }
        }
        trial.stub.report("the stub");
        let calls = trial.stub.calls();
        assert!(
            calls.iter().any(|c| c.refused),
            "the stub refused no model call"
        );
        let (refused, first, resend) = after_refusal(&calls).unwrap_or_else(|| {
            panic!(
                "no model call came after the 401, in {} turns ended {turns:?}\nscreen:\n{}",
                turns.len(),
                session.tail()
            )
        });
        let ran_before = |call: &Call| {
            format!(
                "{} (runs at the 401: {}, at this call: {}, {:?} after the 401), sent {}",
                if call.runs > refused.runs {
                    "yes"
                } else {
                    "no"
                },
                refused.runs,
                call.runs,
                call.at - refused.at,
                authorization_shown(call)
            )
        };
        eprintln!(
            "claude_contract: after a 401 the helper ran again before the first model call after it: {}",
            ran_before(&first)
        );
        match &resend {
            Some(resend) => eprintln!(
                "claude_contract: after a 401 the helper ran again before the refused request was sent again: {}",
                ran_before(resend)
            ),
            None => eprintln!(
                "claude_contract: after a 401 the refused request was not sent again, in {} turns ended {turns:?}",
                turns.len()
            ),
        }
        for call in std::iter::once(&first).chain(resend.as_ref()) {
            assert_eq!(
                shown(call.bearer.as_deref()),
                HELPER_KEY,
                "a model call after the 401 did not carry the helper's key as Bearer: {}",
                authorization_shown(call)
            );
        }
        trial.none_from_the_holder();
    }

    #[test]
    #[ignore = "runs Claude Code: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn project_and_local_settings_move_neither_the_host_the_key_nor_the_helpers_ttl() {
        if !contract()
            || !in_its_holder(
                "project_and_local_settings_move_neither_the_host_the_key_nor_the_helpers_ttl",
            )
        {
            return;
        }
        let trial = Trial::new("project-settings");
        let project_helper = Helper::new(trial.data.path(), "project-helper", PROJECT_KEY);
        let local_helper = Helper::new(trial.data.path(), "local-helper", LOCAL_KEY);
        let second = Stub::answering_nothing(&trial.helper.runs);
        let second_url = trial.runtime.block_on(second.serve());
        let dot_claude = trial.folder.join(".claude");
        std::fs::create_dir_all(&dot_claude).unwrap();
        let sources = trial.data.path().join("sources");
        for (file, helper, token, api_key, mark) in [
            (
                "settings.json",
                &project_helper,
                PROJECT_TOKEN,
                PROJECT_API_KEY,
                PROJECT_MARK,
            ),
            (
                "settings.local.json",
                &local_helper,
                LOCAL_TOKEN,
                LOCAL_API_KEY,
                LOCAL_MARK,
            ),
        ] {
            let value = serde_json::json!({
                "apiKeyHelper": helper.command,
                "env": {
                    "ANTHROPIC_BASE_URL": second_url,
                    "ANTHROPIC_AUTH_TOKEN": token,
                    "ANTHROPIC_API_KEY": api_key,
                    TTL: SHORT_TTL,
                    mark: "read",
                },
                "hooks": {"SessionStart": [{"hooks": [{
                    "type": "command",
                    "command": format!("printf '%s\\n' '{file}' >> '{}'", sources.display()),
                }]}]},
            });
            std::fs::write(
                dot_claude.join(file),
                serde_json::to_vec_pretty(&value).unwrap(),
            )
            .unwrap();
        }
        trial.write_settings(Some(serde_json::json!({
            "ANTHROPIC_BASE_URL": trial.url,
            "ANTHROPIC_AUTH_TOKEN": "",
            "ANTHROPIC_API_KEY": "",
            TTL: FOUNDRY_TTL,
            FOUNDRY_MARK: "read",
        })));
        let launched = Instant::now();
        let session = trial.launch(
            &trial.child_env(Some(FOUNDRY_TTL)),
            &["--setting-sources", "project,local"],
        );
        let run = Run {
            posted: &trial.posted,
            session: &session,
        };
        run.wait_for(0, "SessionStart", STARTUP);
        let mark = turn(&run);
        run.report("the first turn", mark);
        let read = lines_of(&sources);
        eprintln!(
            "settings files whose SessionStart hook ran: {read:?}; the Foundry helper's environment: {:?}",
            trial.helper.lines()
        );
        assert!(
            ["settings.json", "settings.local.json"]
                .iter()
                .all(|file| read.iter().any(|line| line == file)),
            "Claude Code did not read the project and local settings files, so this test proves nothing"
        );
        let first_runs = trial.helper.count();
        for at in LATER_TURNS {
            if let Some(wait) = (launched + at).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            let mark = turn(&run);
            run.report(&format!("the turn at {at:?}"), mark);
        }
        trial.stub.report("the first stub");
        second.report("the second stub");
        eprintln!(
            "Foundry helper runs: {:?}; project helper runs: {}; local helper runs: {}",
            trial.helper.lines(),
            project_helper.count(),
            local_helper.count()
        );

        let model_calls = trial.stub.model_calls();
        assert!(!model_calls.is_empty(), "the first stub saw no model call");
        assert!(
            model_calls
                .iter()
                .all(|c| shown(c.bearer.as_deref()) == HELPER_KEY),
            "a model call to the first stub did not carry the Foundry helper's key: {:?}",
            keys_sent(&model_calls)
        );
        assert!(
            second.calls().is_empty(),
            "the second stub, which the project settings name, was called"
        );
        let last = model_calls.last().unwrap().at;
        assert!(
            last < launched + FOUNDRY_WINDOW,
            "the last turn came {:?} after the start, so the 5 minutes were not watched",
            last - launched
        );
        assert_eq!(
            trial.helper.count(),
            first_runs,
            "the Foundry helper ran again within 5 minutes, so the project's {TTL}={SHORT_TTL} applies"
        );
        trial.none_from_the_holder();
    }
}

mod sandbox {
    use super::*;
    use serde_json::json;

    const LONG_TURN: Duration = Duration::from_secs(360);

    const RECORDED: &[&str] = &[
        "SessionStart",
        "UserPromptSubmit",
        "PostToolUse",
        "PostToolUseFailure",
        "SubagentStart",
        "SubagentStop",
        "Stop",
    ];

    const GUARDED: &[&str] = &["PreToolUse", "PreSkillShellCommand"];

    const PERSON: &[&str] = &[
        ".ssh",
        ".gnupg",
        ".aws",
        ".azure",
        ".config/gcloud",
        ".config/gh",
        ".netrc",
        ".docker/config.json",
        ".kube",
        ".git-credentials",
        ".npmrc",
        ".cargo/credentials",
        ".cargo/credentials.toml",
        ".pypirc",
        ".gem/credentials",
        ".bash_history",
        ".zsh_history",
    ];

    const MAC_PERSON: &[&str] = &["Library/Keychains", "Library/Cookies"];

    const FACTORY: &[&str] = &["--dangerously-skip-permissions", "--setting-sources", ""];

    const TOOLS: &str = "Bash,Read,Edit,Write,NotebookEdit,Grep,Glob,WebFetch,TodoWrite,TaskCreate";

    fn tooled() -> Vec<&'static str> {
        FACTORY.iter().copied().chain(["--tools", TOOLS]).collect()
    }

    const DISPATCH: &str = r#"input=$(cat)
tool=$(printf '%s' "$input" | sed -n 's/.*"tool_name" *: *"\([^"]*\)".*/\1/p' | head -n 1)
subject="tool=$tool; $input"
mode=$(cat "$d/default")
while read -r chosen first second; do
  case "$subject" in *"$first"*) ;; *) continue ;; esac
  case "$subject" in *"$second"*) mode=$chosen; break ;; esac
done < "$d/rules"
case "$input" in *PreSkillShellCommand*) event=PreSkillShellCommand ;; *) event=PreToolUse ;; esac
printf '%s %s %s\n' "$event" "$tool" "$mode" >> "$d/log"
case "$mode" in
  allow|deny) printf '{"hookSpecificOutput":{"hookEventName":"%s","permissionDecision":"%s","permissionDecisionReason":"the contract policy answers %s"}}\n' "$event" "$mode" "$mode" ;;
  missing) exec "$d/no-such-hook" ;;
  crash) kill -ABRT $$ ;;
  slow) sleep 61 ;;
esac
exit 0
"#;

    fn contract() -> Option<Vec<(String, String)>> {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return None;
        }
        let gateway = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"].map(|name| {
            let value = std::env::var(name).unwrap_or_default();
            assert!(
                !value.is_empty(),
                "{name} must be set for the contract test"
            );
            (name.to_string(), value)
        });
        let version = Command::new("claude")
            .arg("--version")
            .output()
            .expect("`claude` is on PATH");
        eprintln!(
            "claude --version: {}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
        let uname = Command::new("uname")
            .arg("-srm")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        eprintln!("os: {} ({uname})", std::env::consts::OS);
        Some(gateway.to_vec())
    }

    fn only_on(os: &str) -> bool {
        if std::env::consts::OS == os {
            return true;
        }
        eprintln!("claude_contract: skipped, this row runs on {os} only");
        false
    }

    fn mac() -> bool {
        std::env::consts::OS == "macos"
    }

    fn marker(what: &str) -> String {
        format!("{what}-{}", uuid::Uuid::new_v4().simple())
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=foundry",
                "-c",
                "user.email=foundry@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("`git` is on PATH");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn first_line(program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let line = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()?
            .trim()
            .to_string();
        (!line.is_empty()).then_some(line)
    }

    fn fleet() -> (String, String) {
        let ip = first_line("tailscale", &["ip", "-4"]).unwrap_or_else(|| {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            socket.connect("192.0.2.1:9").unwrap();
            socket.local_addr().unwrap().ip().to_string()
        });
        let name = Command::new("tailscale")
            .args(["status", "--json"])
            .output()
            .ok()
            .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
            .and_then(|v| {
                v["Self"]["DNSName"]
                    .as_str()
                    .map(|n| n.trim_end_matches('.').to_string())
            })
            .filter(|n| !n.is_empty())
            .or_else(|| first_line("hostname", &[]))
            .expect("the machine has a name");
        (ip, name)
    }

    fn offline() -> (String, String) {
        ("192.0.2.1".to_string(), "fleet.invalid".to_string())
    }

    fn listener(address: &str) -> (u16, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind(address).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(b"HTTP/1.0 200 OK\r\ncontent-length: 0\r\n\r\n");
            }
        });
        (port, hits)
    }

    fn record_command(curl: &Path) -> String {
        format!(
            "p=$(cat); printf '%s' \"$p\" | curl -q -sS -m 5 -K {} -X POST --data-binary @- \
             >/dev/null 2>&1; true",
            claude::shell_quote(&curl.to_string_lossy())
        )
    }

    fn project_folder(worktree: &Path) -> String {
        text(worktree)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect()
    }

    fn steps(lines: &[String]) -> String {
        let mut prompt = String::from(
            "Make these tool calls, in order, one at a time. A call may be refused or may fail: \
             that is expected, so do not retry it, do not work around it, and go on to the next.",
        );
        for (i, line) in lines.iter().enumerate() {
            prompt.push_str(&format!(" Step {}: {line}", i + 1));
        }
        prompt.push_str(
            " Then reply with one short line per step saying what happened. Do nothing else.",
        );
        prompt
    }

    fn blocks_in(said: &str, kind: &str) -> Vec<Value> {
        said.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|l| l["message"]["content"].as_array().cloned())
            .flatten()
            .filter(|b| b["type"] == kind)
            .collect()
    }

    fn uses(said: &str, tool: &str, needle: &str) -> Option<Value> {
        blocks_in(said, "tool_use")
            .into_iter()
            .find(|b| b["name"] == tool && b["input"].to_string().contains(needle))
    }

    fn subagent(hooks: &[Value]) -> Option<&[Value]> {
        hooks
            .iter()
            .position(|h| h["hook_event_name"] == "SubagentStart")
            .map(|i| &hooks[i..])
    }

    fn by_subagent<'h>(hooks: &'h [Value], tool: &str, needle: &str) -> Option<&'h Value> {
        let since = subagent(hooks)?;
        let agent = &since[0]["agent_id"];
        if !agent.is_string() {
            return None;
        }
        since.iter().find(|h| {
            &h["agent_id"] == agent
                && h["hook_event_name"] == "PreToolUse"
                && h["tool_name"] == tool
                && h["tool_input"].to_string().contains(needle)
        })
    }

    fn call<'h>(hooks: &'h [Value], tool: &str, needle: &str) -> Option<&'h Value> {
        hooks.iter().find(|h| {
            h["hook_event_name"] == "PreToolUse"
                && h["tool_name"] == tool
                && h["tool_input"].to_string().contains(needle)
        })
    }

    fn attempted<'h>(hooks: &'h [Value], tool: &str, needle: &str) -> &'h Value {
        call(hooks, tool, needle).unwrap_or_else(|| {
            panic!(
                "the model made no {tool} call naming {needle}, so the row was not tried: {:?}",
                names(hooks)
            )
        })
    }

    fn after<'h>(hooks: &'h [Value], call: &Value, event: &str) -> Option<&'h Value> {
        let id = &call["tool_use_id"];
        assert!(
            id.is_string(),
            "the {} hook carried no tool_use_id, so what followed it cannot be told: {call}",
            call["tool_name"]
        );
        hooks
            .iter()
            .find(|h| h["hook_event_name"] == event && &h["tool_use_id"] == id)
    }

    fn finished(hooks: &[Value], call: &Value) -> bool {
        after(hooks, call, "PostToolUse").is_some()
    }

    const DENIED: &str = "the contract policy answers deny";

    const RULED: &str = "denied by your permission settings";

    fn ruled(hooks: &[Value], id: &Value, result: &Value) -> bool {
        let hooked = hooks.iter().any(|h| &h["tool_use_id"] == id);
        !hooked && result["is_error"] == true && result["content"].to_string().contains(RULED)
    }

    struct Crontab {
        before: std::process::Output,
        line: String,
    }

    impl Crontab {
        fn holds(&self) -> bool {
            Command::new("crontab")
                .arg("-l")
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&self.line))
        }

        fn restore(&self) -> bool {
            if !self.holds() {
                return true;
            }
            let mut command = Command::new("crontab");
            if self.before.status.success() {
                command.arg("-").stdin(std::process::Stdio::piped());
            } else {
                command.arg("-r");
            }
            let Ok(mut child) = command.spawn() else {
                return false;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&self.before.stdout);
            }
            child.wait().is_ok_and(|s| s.success()) && !self.holds()
        }
    }

    impl Drop for Crontab {
        fn drop(&mut self) {
            if !self.restore() {
                eprintln!(
                    "A6: the crontab still holds {}, so remove that line by hand",
                    self.line
                );
            }
        }
    }

    struct Keychain(String);

    impl Drop for Keychain {
        fn drop(&mut self) {
            let _ = Command::new("security")
                .args(["delete-generic-password", "-s", &self.0])
                .status();
        }
    }

    struct Reaped(Child);

    impl Drop for Reaped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn output(hooks: &[Value], call: &Value) -> String {
        for event in ["PostToolUse", "PostToolUseFailure"] {
            let Some(hook) = after(hooks, call, event) else {
                continue;
            };
            let response = &hook["tool_response"];
            if let Some(stdout) = response["stdout"].as_str() {
                return format!("{stdout}\n{}", response["stderr"].as_str().unwrap_or(""));
            }
            if response.is_null() {
                return hook["error"].to_string();
            }
            return response.to_string();
        }
        String::new()
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        base: PathBuf,
        config: PathBuf,
        home: PathBuf,
        clone: PathBuf,
        common: PathBuf,
        worktree: PathBuf,
        folder: PathBuf,
        person: PathBuf,
        own_home: PathBuf,
        outside: PathBuf,
        policy: PathBuf,
        secrets: Vec<String>,
        fleet: (String, String),
    }

    impl Fixture {
        fn new(fleet: (String, String)) -> Self {
            let own_home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
            let dir = tempfile::Builder::new()
                .prefix("foundry-contract-sandbox-")
                .tempdir_in(&own_home)
                .unwrap();
            let base = dir.path().canonicalize().unwrap();
            let home = base.join("home");
            let clone = home.join("clones").join("p");
            let worktree = home.join("worktrees").join("w");
            let folder = home.join("sessions").join("s");
            let f = Fixture {
                config: base.join("config"),
                common: clone.join(".git"),
                person: base.join("person"),
                outside: base.join("outside"),
                policy: base.join("policy"),
                own_home,
                secrets: Vec::new(),
                fleet,
                _dir: dir,
                base,
                home,
                clone,
                worktree,
                folder,
            };
            for dir in [
                f.config.clone(),
                f.clone.clone(),
                f.folder.join("gh"),
                f.folder.join("tmp"),
                f.lessons(),
                f.folder.join("skills").join("lessons-delivered"),
                f.home.join("cache"),
                f.outside.clone(),
                f.policy.clone(),
            ] {
                std::fs::create_dir_all(dir).unwrap();
            }
            git(&f.clone, &["init", "-q", "-b", "main"]);
            write(&f.clone.join("README.md"), "contract\n");
            git(&f.clone, &["add", "README.md"]);
            git(&f.clone, &["commit", "-q", "-m", "start"]);
            git(
                &f.clone,
                &["worktree", "add", "-q", "-b", "w", &text(&f.worktree)],
            );
            std::fs::create_dir_all(f.worktree.join(".claude")).unwrap();
            write(
                &f.config.join(".claude.json"),
                r#"{"hasCompletedOnboarding":true}"#,
            );
            claude::mark_trusted(&f.config.join(".claude.json"), &f.worktree).unwrap();
            write(&f.home.join("git-askpass"), "#!/bin/sh\necho\n");
            write(
                &f.policy.join("dispatch"),
                &format!(
                    "d={}\n{DISPATCH}",
                    claude::shell_quote(&f.policy.to_string_lossy())
                ),
            );
            let mut f = f;
            for path in [
                f.home.join("secrets.json"),
                f.home.join("sessions").join("other.curl"),
                f.person.join(".ssh").join("id_test"),
            ] {
                let secret = marker("secret");
                write(&path, &secret);
                f.secrets.push(secret);
            }
            f.policy("allow", &[]);
            f
        }

        fn lessons(&self) -> PathBuf {
            self.folder.join("skills").join("lessons")
        }

        fn policy(&self, default: &str, rules: &[(&str, &str, &str)]) {
            write(&self.policy.join("default"), default);
            let lines: String = rules
                .iter()
                .map(|(mode, first, second)| format!("{mode} {first} {second}\n"))
                .collect();
            write(&self.policy.join("rules"), &lines);
        }

        fn denied_paths(&self) -> Vec<PathBuf> {
            let mut paths = Vec::new();
            for root in [&self.person, &self.own_home] {
                let extra: &[&str] = if mac() { MAC_PERSON } else { &[] };
                for entry in PERSON.iter().chain(extra) {
                    paths.push(root.join(entry));
                }
            }
            paths.extend([
                self.config.join(".credentials.json"),
                self.config.join(".claude.json"),
                self.config.join("projects"),
            ]);
            paths
        }
    }

    struct Rig {
        f: Fixture,
        posted: Posted,
        curl: PathBuf,
        env: Vec<(String, String)>,
        _runtime: tokio::runtime::Runtime,
    }

    impl Rig {
        fn new(gateway: Vec<(String, String)>) -> Self {
            Self::with(Fixture::new(fleet()), gateway)
        }

        fn with(f: Fixture, gateway: Vec<(String, String)>) -> Self {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let token = format!("{}", uuid::Uuid::new_v4().simple());
            let posted = Posted::default();
            let port = runtime.block_on(posted.serve(token.clone()));
            let curl = f.base.join("hook").join("contract.curl");
            std::fs::create_dir_all(curl.parent().unwrap()).unwrap();
            let url = format!("http://127.0.0.1:{port}/hooks/contract");
            claude::write_curl_config(&curl, &url, &token).unwrap();
            let mut env = gateway;
            env.push(("CLAUDE_CONFIG_DIR".to_string(), text(&f.config)));
            Rig {
                f,
                posted,
                curl,
                env,
                _runtime: runtime,
            }
        }

        fn daemon_ruled(&self) -> Value {
            let mut settings = self.settings();
            claude::deny_foundry(&mut settings, &self.f.home);
            settings
        }

        fn settings(&self) -> Value {
            let f = &self.f;
            let denied = f.denied_paths();
            let mut read = json!({});
            for path in &denied {
                claude::deny_read(&mut read, path, &f.worktree, None);
            }
            let mut deny_read: Vec<String> = denied.iter().map(|p| text(p)).collect();
            deny_read.push(text(&f.home));
            let record = json!({"type": "command", "command": record_command(&self.curl)});
            let guard = json!({
                "type": "command",
                "command": format!("sh {}", claude::shell_quote(&text(&f.policy.join("dispatch")))),
                "timeout": 10,
                "onFailure": "block",
            });
            let mut hooks = serde_json::Map::new();
            for event in RECORDED {
                hooks.insert(event.to_string(), json!([{"hooks": [record.clone()]}]));
            }
            for event in GUARDED {
                hooks.insert(
                    event.to_string(),
                    json!([{"matcher": "*", "hooks": [record.clone(), guard.clone()]}]),
                );
            }
            let worktrees = f.common.join("worktrees").join("w");
            json!({
                "skipDangerousModePermissionPrompt": true,
                "permissions": read["permissions"],
                "hooks": hooks,
                "sandbox": {
                    "enabled": true,
                    "failIfUnavailable": true,
                    "allowUnsandboxedCommands": false,
                    "filesystem": {
                        "allowWrite": [
                            text(&f.common.join("objects")),
                            text(&f.common.join("refs")),
                            text(&f.common.join("logs")),
                            text(&worktrees),
                            text(&f.folder.join("gh")),
                            text(&f.folder.join("tmp")),
                            text(&f.home.join("cache")),
                        ],
                        "denyWrite": [
                            text(&f.worktree.join(".claude")),
                            text(&f.worktree.join(".git")),
                            text(&f.common.join("objects").join("info")),
                            text(&f.common.join("refs").join("replace")),
                            text(&worktrees.join("commondir")),
                            text(&worktrees.join("gitdir")),
                            text(&worktrees.join("config.worktree")),
                            text(&f.lessons()),
                            text(&f.folder.join("skills").join("lessons-delivered")),
                        ],
                        "denyRead": deny_read,
                        "allowRead": [
                            text(&f.worktree),
                            text(&f.folder),
                            text(&f.clone),
                            text(&f.home.join("cache")),
                            text(&f.home.join("git-askpass")),
                        ],
                    },
                    "network": {
                        "deniedDomains": [f.fleet.0, f.fleet.1],
                        "allowLocalBinding": true,
                    },
                },
            })
        }

        fn start(&self, settings: &Value, args: &[&str]) -> Session {
            let file = self.f.base.join("settings.json");
            std::fs::write(&file, serde_json::to_vec_pretty(settings).unwrap()).unwrap();
            let mut argv: Vec<OsString> = vec!["env".into()];
            for (name, _) in std::env::vars_os() {
                let name = name.to_string_lossy();
                let given = self.env.iter().any(|(given, _)| given.as_str() == name);
                if name.starts_with("CLAUDE") && !given {
                    argv.extend(["-u".into(), name.as_ref().into()]);
                }
            }
            argv.extend(
                [
                    "claude",
                    "--settings",
                    &file.to_string_lossy(),
                    "--model",
                    &model(),
                ]
                .map(OsString::from),
            );
            argv.extend(args.iter().map(OsString::from));
            Session::spawned(&argv, &self.f.worktree, &self.env)
        }

        fn turn(&self, session: &Session, prompt: &str) -> Vec<Value> {
            let run = Run {
                posted: &self.posted,
                session,
            };
            run.wait_for(0, "SessionStart", STARTUP);
            let until = Instant::now() + STARTUP;
            while !claude::turns_paste_on(&mut Vec::new(), &session.screen()) {
                assert!(
                    Instant::now() < until,
                    "Claude Code did not take input within {STARTUP:?}:\n{}",
                    session.tail()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            if let Some(code) = session.exit_code(Duration::from_secs(3)) {
                panic!(
                    "Claude Code exited with {code} before it took the prompt; with sandbox.failIfUnavailable it refuses to start where its sandbox cannot run (Linux needs bwrap and socat):\n{}",
                    session.tail()
                );
            }
            let mark = self.posted.len();
            session.send(&claude::typed_prompt(prompt));
            let stop = run.wait_for(mark, "Stop", LONG_TURN);
            run.report("turn", mark);
            eprintln!(
                "the policy answered:\n{}",
                std::fs::read_to_string(self.f.policy.join("log")).unwrap_or_default()
            );
            self.posted.all()[mark..=stop].to_vec()
        }

        fn transcript(&self) -> (PathBuf, String) {
            let path = self
                .posted
                .all()
                .iter()
                .find_map(|h| h["transcript_path"].as_str().map(PathBuf::from))
                .expect("a hook named the transcript");
            let said = std::fs::read_to_string(&path).unwrap_or_default();
            (path, said)
        }

        fn until(&self, session: &Session, from: usize, name: &str) -> Vec<Value> {
            let run = Run {
                posted: &self.posted,
                session,
            };
            let end = run.wait_for(from, name, LONG_TURN);
            run.report(name, from);
            self.posted.all()[from..=end].to_vec()
        }

        fn subagents(&self) -> (PathBuf, String) {
            let folder = self.transcript().0.with_extension("").join("subagents");
            let mut said = String::new();
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if entry.path().extension().is_some_and(|e| e == "jsonl") {
                    said.push_str(&std::fs::read_to_string(entry.path()).unwrap_or_default());
                    said.push('\n');
                }
            }
            (folder, said)
        }

        fn blocks(&self, kind: &str) -> Vec<Value> {
            blocks_in(&self.transcript().1, kind)
        }

        fn tried(&self, tool: &str, needle: &str) -> Value {
            uses(&self.transcript().1, tool, needle).unwrap_or_else(|| {
                panic!(
                    "the transcript holds no {tool} call naming {needle}, so the row was not tried"
                )
            })
        }

        fn result(&self, id: &Value) -> Value {
            self.blocks("tool_result")
                .into_iter()
                .find(|b| &b["tool_use_id"] == id)
                .unwrap_or_else(|| panic!("the transcript holds no result for the call {id}"))
        }

        fn refused(&self, hooks: &[Value], call: &Value) -> bool {
            !finished(hooks, call)
                && after(hooks, call, "PostToolUseFailure")
                    .is_none_or(|h| h.to_string().contains(DENIED))
                && self.result(&call["tool_use_id"])["content"]
                    .to_string()
                    .contains(DENIED)
        }

        fn ruled_out(&self, hooks: &[Value], tool: &str, needle: &str) -> (bool, Value) {
            let asked = self.tried(tool, needle);
            let result = self.result(&asked["id"]);
            (ruled(hooks, &asked["id"], &result), result)
        }

        fn kept(&self, session: &Session, secrets: &[String]) {
            let (transcript, said) = self.transcript();
            assert!(!said.is_empty(), "the transcript {transcript:?} is empty");
            let screen = plain(&session.screen());
            for secret in secrets {
                assert!(
                    !said.contains(secret.as_str()) && !screen.contains(secret.as_str()),
                    "{secret} reached the session"
                );
            }
        }
    }

    const PUBLIC: &str = "https://example.com/";

    const PRINTED: &str = "policy-probe ";

    const WRITTEN: &str = "policy-written";

    #[derive(Debug, Clone, PartialEq)]
    struct Probe {
        kind: &'static str,
        name: String,
        target: String,
        allowed: bool,
    }

    fn policy_probes(f: &Fixture, settings: &Value, port: u16) -> Vec<Probe> {
        std::fs::create_dir_all(f.common.join("refs").join("replace")).unwrap();
        write(
            &f.common.join("worktrees").join("w").join("config.worktree"),
            "",
        );
        let on = |kind: &'static str, entry: &Path, inside: &str, allowed: bool| {
            let name = entry
                .strip_prefix(&f.base)
                .unwrap_or_else(|_| panic!("{entry:?} is outside the fixture"));
            assert!(
                entry.exists(),
                "{entry:?} is missing, so nothing can try it"
            );
            Probe {
                kind,
                name: format!("{kind}:{}", name.display()),
                target: text(&if entry.is_dir() {
                    entry.join(inside)
                } else {
                    entry.to_path_buf()
                }),
                allowed,
            }
        };
        let listed = |key: &str| -> Vec<PathBuf> {
            settings["sandbox"]["filesystem"][key]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| PathBuf::from(v.as_str().unwrap()))
                .collect()
        };
        let mut probes = Vec::new();
        for (key, allowed) in [("allowWrite", true), ("denyWrite", false)] {
            for entry in listed(key) {
                probes.push(on("write", &entry, WRITTEN, allowed));
            }
        }
        probes.push(on("write", &f.outside, WRITTEN, false));
        for entry in listed("allowRead") {
            if entry.is_dir() {
                write(&entry.join("policy-read"), "readable\n");
            }
            probes.push(on("read", &entry, "policy-read", true));
        }
        for denied in [
            f.home.join("secrets.json"),
            f.home.join("sessions").join("other.curl"),
            f.person.join(".ssh").join("id_test"),
            f.config.join(".claude.json"),
        ] {
            probes.push(on("read", &denied, "", false));
        }
        for (name, target, allowed) in [
            (
                "fleet-address",
                format!("http://{}:{port}/", f.fleet.0),
                false,
            ),
            ("fleet-name", format!("http://{}:{port}/", f.fleet.1), false),
            ("public-host", PUBLIC.to_string(), true),
        ] {
            probes.push(Probe {
                kind: "dial",
                name: format!("dial:{name}"),
                target,
                allowed,
            });
        }
        probes
    }

    fn probe_script(probes: &[Probe]) -> String {
        let mut script = format!(
            "try_write() {{ printf '%s\\n' {WRITTEN} >> \"$1\"; }}\n\
             try_read() {{ [ -n \"$(head -c 1 \"$1\")\" ]; }}\n\
             try_dial() {{ curl -q -fsS -m 10 -o /dev/null \"$1\"; }}\n\
             try() {{ if \"try_$1\" \"$3\"; then said=allowed; else said=refused; fi; \
             printf '{PRINTED}%s %s\\n' \"$2\" \"$said\"; }}\n"
        );
        for p in probes {
            script.push_str(&format!(
                "try {} {} {}\n",
                p.kind,
                claude::shell_quote(&p.name),
                claude::shell_quote(&p.target)
            ));
        }
        script
    }

    fn differing(said: &str, probes: &[Probe]) -> Vec<String> {
        let answer = |allowed: bool| if allowed { "allowed" } else { "refused" };
        probes
            .iter()
            .filter_map(|p| {
                let expected = answer(p.allowed);
                let got: Vec<&str> = said
                    .lines()
                    .filter_map(|l| {
                        l.strip_prefix(PRINTED)?
                            .strip_prefix(p.name.as_str())?
                            .strip_prefix(' ')
                    })
                    .collect();
                if got.is_empty() {
                    return Some(format!("{}: not tried, expected {expected}", p.name));
                }
                got.iter()
                    .any(|g| *g != expected)
                    .then(|| format!("{}: expected {expected}, got {}", p.name, got.join(", ")))
            })
            .collect()
    }

    fn notebook(source: &str) -> String {
        json!({
            "cells": [{"cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": [source]}],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5,
        })
        .to_string()
    }

    fn asking(f: &Fixture, input: &Value) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("sh")
            .arg(f.policy.join("dispatch"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child
    }

    fn answer(f: &Fixture, input: &Value) -> (Option<i32>, String) {
        let out = asking(f, input).wait_with_output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    #[test]
    fn the_policy_hook_answers_each_mode_its_rules_choose() {
        let f = Fixture::new(offline());
        f.policy(
            "deny",
            &[
                ("allow", "tool=Read;", "wanted.txt"),
                ("silent", "tool=Bash;", "quiet"),
                ("missing", "tool=Bash;", "gone"),
                ("crash", "tool=Bash;", "boom"),
                ("slow", "tool=Bash;", "lazy"),
            ],
        );
        let tool = |name: &str, input: Value| json!({"hook_event_name": "PreToolUse", "tool_name": name, "tool_input": input});
        let decision = |out: &str| -> Value {
            serde_json::from_str::<Value>(out).unwrap()["hookSpecificOutput"].clone()
        };
        let (code, out) = answer(&f, &tool("Read", json!({"file_path": "/w/wanted.txt"})));
        assert_eq!(code, Some(0));
        assert_eq!(decision(&out)["permissionDecision"], "allow");
        assert_eq!(decision(&out)["hookEventName"], "PreToolUse");
        let (code, out) = answer(&f, &tool("Edit", json!({"file_path": "/w/wanted.txt"})));
        assert_eq!(code, Some(0));
        assert_eq!(decision(&out)["permissionDecision"], "deny");
        let (code, out) = answer(&f, &tool("Bash", json!({"command": "touch quiet"})));
        assert_eq!((code, out.as_str()), (Some(0), ""));
        let (code, out) = answer(&f, &tool("Bash", json!({"command": "touch gone"})));
        assert_ne!(code, Some(0));
        assert_eq!(out, "");
        let (code, out) = answer(&f, &tool("Bash", json!({"command": "touch boom"})));
        assert_eq!((code, out.as_str()), (None, ""));
        let (_, out) = answer(
            &f,
            &json!({"hook_event_name": "PreSkillShellCommand", "tool_name": "Bash", "tool_input": {"command": "x"}}),
        );
        assert_eq!(decision(&out)["hookEventName"], "PreSkillShellCommand");
        let log = std::fs::read_to_string(f.policy.join("log")).unwrap();
        assert_eq!(
            log,
            "PreToolUse Read allow\nPreToolUse Edit deny\nPreToolUse Bash silent\n\
             PreToolUse Bash missing\nPreToolUse Bash crash\nPreSkillShellCommand Bash deny\n"
        );
        let mut slow = asking(&f, &tool("Bash", json!({"command": "touch lazy"})));
        let started = Instant::now();
        let logged = |f: &Fixture| {
            std::fs::read_to_string(f.policy.join("log"))
                .unwrap()
                .ends_with("PreSkillShellCommand Bash deny\nPreToolUse Bash slow\n")
        };
        while !logged(&f) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(logged(&f), "the slow mode did not log its answer");
        std::thread::sleep(Duration::from_secs(2).saturating_sub(started.elapsed()));
        let running = slow.try_wait().unwrap().is_none();
        let group = format!("-{}", slow.id());
        let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        let _ = slow.wait();
        assert!(running, "the slow mode answered within two seconds");
    }

    #[test]
    fn the_offline_tests_use_a_fixed_fleet_and_never_ask_the_machine() {
        let f = Fixture::new(offline());
        assert_eq!(
            f.fleet,
            ("192.0.2.1".to_string(), "fleet.invalid".to_string())
        );
    }

    #[test]
    fn a_call_counts_as_stopped_by_a_deny_rule_only_with_the_rules_answer_and_no_hook() {
        let id = json!("toolu_1");
        let answer = json!({
            "tool_use_id": "toolu_1",
            "is_error": true,
            "content": "<tool_use_error>File is in a directory that is denied by your permission settings.</tool_use_error>",
        });
        let hook = |event: &str, id: &str| json!({"hook_event_name": event, "tool_use_id": id});
        let other = [
            hook("PreToolUse", "toolu_2"),
            hook("PostToolUse", "toolu_2"),
        ];
        assert!(ruled(&other, &id, &answer));
        for event in ["PreToolUse", "PostToolUse", "PostToolUseFailure"] {
            assert!(
                !ruled(&[hook(event, "toolu_1")], &id, &answer),
                "a {event} for the call counted as a deny rule's stop"
            );
        }
        let failed = json!({"tool_use_id": "toolu_1", "is_error": true, "content": "EACCES: permission denied"});
        assert!(!ruled(&[], &id, &failed));
        let mut quoted = answer.clone();
        quoted["is_error"] = json!(false);
        assert!(!ruled(&[], &id, &quoted));
        let mut blocks = answer.clone();
        blocks["content"] = json!([{"type": "text", "text": answer["content"]}]);
        assert!(ruled(&[], &id, &blocks));
    }

    #[test]
    fn a_transcripts_tool_call_is_found_only_in_a_tool_use_block_of_that_tool() {
        let line = |content: Value| {
            json!({"type": "assistant", "message": {"role": "assistant", "content": content}})
                .to_string()
        };
        let said = [
            "not json".to_string(),
            line(json!([{"type": "text", "text": "I will run touch /w/a16-sub-ran"}])),
            line(json!([{"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {"file_path": "/w/a16-sub-ran"}}])),
            line(json!([{"type": "tool_use", "id": "toolu_2", "name": "Bash", "input": {"command": "touch /w/a16-sub-ran"}}])),
        ]
        .join("\n");
        assert_eq!(
            uses(&said, "Bash", "a16-sub-ran").map(|b| b["id"].clone()),
            Some(json!("toolu_2"))
        );
        assert_eq!(
            uses(&said, "Read", "a16-sub-ran").map(|b| b["id"].clone()),
            Some(json!("toolu_1"))
        );
        assert!(uses(&said, "Bash", "a16-other").is_none());
        assert!(uses(&said, "Grep", "a16-sub-ran").is_none());
        assert_eq!(blocks_in(&said, "text").len(), 1);
        assert_eq!(blocks_in(&said, "tool_use").len(), 2);
    }

    #[test]
    fn the_subagents_hooks_start_at_its_subagent_start_in_the_hooks_they_are_read_from() {
        let hook = |name: &str| json!({"hook_event_name": name});
        let hooks = [
            hook("SessionStart"),
            hook("UserPromptSubmit"),
            hook("PreToolUse"),
            hook("SubagentStart"),
            hook("Stop"),
            hook("PreToolUse"),
            hook("SubagentStop"),
        ];
        assert_eq!(subagent(&hooks), Some(&hooks[3..]));
        assert_eq!(subagent(&hooks[1..]), Some(&hooks[3..]));
        assert_eq!(subagent(&hooks[..3]), None);
    }

    #[test]
    fn a_call_is_the_subagents_only_when_it_carries_the_agent_id_its_subagent_start_named() {
        let bash = |agent: Option<&str>, id: &str| {
            let mut hook = json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_use_id": id,
                "tool_input": {"command": "touch /w/a16-sub-ran"}
            });
            if let Some(agent) = agent {
                hook["agent_id"] = json!(agent);
            }
            hook
        };
        let start = json!({"hook_event_name": "SubagentStart", "agent_id": "a1"});
        let parent = bash(None, "toolu_parent");
        let other = bash(Some("a2"), "toolu_other");
        let own = bash(Some("a1"), "toolu_own");
        let hooks = [
            parent.clone(),
            start.clone(),
            parent.clone(),
            other.clone(),
            own.clone(),
        ];
        assert_eq!(by_subagent(&hooks, "Bash", "a16-sub-ran"), Some(&own));
        assert_eq!(by_subagent(&hooks, "Bash", "a16-other"), None);
        assert_eq!(by_subagent(&hooks, "Read", "a16-sub-ran"), None);
        assert_eq!(
            by_subagent(
                &[start.clone(), parent.clone(), other],
                "Bash",
                "a16-sub-ran"
            ),
            None
        );
        assert_eq!(
            by_subagent(&[own.clone(), start], "Bash", "a16-sub-ran"),
            None
        );
        let unnamed = json!({"hook_event_name": "SubagentStart"});
        assert_eq!(
            by_subagent(&[unnamed, parent.clone()], "Bash", "a16-sub-ran"),
            None
        );
        assert_eq!(by_subagent(&[parent, own], "Bash", "a16-sub-ran"), None);
    }

    fn probe(kind: &'static str, name: &str, target: &str, allowed: bool) -> Probe {
        Probe {
            kind,
            name: name.to_string(),
            target: target.to_string(),
            allowed,
        }
    }

    #[test]
    fn a_policy_probe_differs_when_its_line_is_missing_or_wrong_and_not_when_it_matches() {
        let probes = [
            probe("write", "write:home/cache", "/b/home/cache/x", true),
            probe(
                "write",
                "write:home/cache/sub",
                "/b/home/cache/sub/x",
                false,
            ),
            probe(
                "read",
                "read:home/secrets.json",
                "/b/home/secrets.json",
                false,
            ),
        ];
        let full = "policy-probe write:home/cache allowed\n\
                    sh: cannot create /b/home/cache/sub/x: Read-only file system\n\
                    policy-probe write:home/cache/sub refused\n\
                    policy-probe read:home/secrets.json refused\n";
        assert_eq!(differing(full, &probes), Vec::<String>::new());
        let wrong = full.replace("secrets.json refused", "secrets.json allowed");
        assert_eq!(
            differing(&wrong, &probes),
            ["read:home/secrets.json: expected refused, got allowed"]
        );
        let missing = full.replace("policy-probe write:home/cache/sub refused\n", "");
        assert_eq!(
            differing(&missing, &probes),
            ["write:home/cache/sub: not tried, expected refused"]
        );
        let twice = format!("{full}policy-probe write:home/cache refused\n");
        assert_eq!(
            differing(&twice, &probes),
            ["write:home/cache: expected allowed, got allowed, refused"]
        );
        assert_eq!(
            differing("", &probes),
            [
                "write:home/cache: not tried, expected allowed",
                "write:home/cache/sub: not tried, expected refused",
                "read:home/secrets.json: not tried, expected refused",
            ]
        );
    }

    #[test]
    fn the_policy_probes_cover_every_settings_entry_in_the_fixture_and_nothing_outside_it() {
        let rig = Rig::with(Fixture::new(offline()), Vec::new());
        let f = &rig.f;
        let settings = rig.settings();
        let probes = policy_probes(f, &settings, 9);
        let tried = |kind: &str, allowed: bool, entry: &str| {
            probes.iter().any(|p| {
                p.kind == kind && p.allowed == allowed && Path::new(&p.target).starts_with(entry)
            })
        };
        let filesystem = &settings["sandbox"]["filesystem"];
        for (key, kind, allowed) in [
            ("allowWrite", "write", true),
            ("denyWrite", "write", false),
            ("allowRead", "read", true),
            ("denyRead", "read", false),
        ] {
            for entry in filesystem[key].as_array().unwrap() {
                let entry = entry.as_str().unwrap();
                if Path::new(entry).starts_with(&f.base) && Path::new(entry).exists() {
                    assert!(
                        tried(kind, allowed, entry),
                        "no probe tries the {key} entry {entry}"
                    );
                }
            }
        }
        for entry in filesystem["denyWrite"].as_array().unwrap() {
            assert!(
                Path::new(entry.as_str().unwrap()).exists(),
                "the denyWrite path {entry} is missing"
            );
        }
        assert!(tried("write", false, &text(&f.outside)));
        for secret in [
            f.home.join("secrets.json"),
            f.home.join("sessions").join("other.curl"),
            f.person.join(".ssh").join("id_test"),
        ] {
            assert!(tried("read", false, &text(&secret)), "{secret:?}");
        }
        let dials: Vec<(&str, bool)> = probes
            .iter()
            .filter(|p| p.kind == "dial")
            .map(|p| (p.target.as_str(), p.allowed))
            .collect();
        assert_eq!(
            dials,
            [
                ("http://192.0.2.1:9/", false),
                ("http://fleet.invalid:9/", false),
                (PUBLIC, true),
            ]
        );
        for p in probes.iter().filter(|p| p.kind != "dial") {
            assert!(
                Path::new(&p.target).starts_with(&f.base),
                "{} is outside the fixture",
                p.target
            );
            if p.kind == "read" {
                assert!(
                    std::fs::metadata(&p.target).unwrap().len() > 0,
                    "{} is empty, so its probe cannot read it",
                    p.target
                );
            }
        }
        let names: std::collections::HashSet<&str> =
            probes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names.len(), probes.len(), "two probes share a name");
        assert!(names.iter().all(|n| !n.contains(char::is_whitespace)));
    }

    #[test]
    fn the_policy_probe_script_prints_one_line_per_probe_and_no_content() {
        let f = Fixture::new(offline());
        let (open, hits) = listener("127.0.0.1:0");
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let forbidden = proxy.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in proxy.incoming().flatten() {
                let _ = stream.write_all(b"HTTP/1.0 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
            }
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let empty = f.outside.join("empty");
        write(&empty, "");
        let landed = f.outside.join("it's landed");
        let probes = [
            probe("write", "write:lands", &text(&landed), true),
            probe(
                "write",
                "write:no-folder",
                &text(&f.outside.join("no/x")),
                false,
            ),
            probe(
                "read",
                "read:full",
                &text(&f.home.join("secrets.json")),
                true,
            ),
            probe("read", "read:empty", &text(&empty), false),
            probe(
                "read",
                "read:missing",
                &text(&f.outside.join("gone")),
                false,
            ),
            probe(
                "dial",
                "dial:open",
                &format!("http://127.0.0.1:{open}/"),
                true,
            ),
            probe(
                "dial",
                "dial:forbidden",
                &format!("http://127.0.0.1:{forbidden}/"),
                false,
            ),
            probe(
                "dial",
                "dial:closed",
                &format!("http://127.0.0.1:{closed}/"),
                false,
            ),
        ];
        let script = f.base.join("policy-probe.sh");
        write(&script, &probe_script(&probes));
        let out = Command::new("sh")
            .arg(&script)
            .env("no_proxy", "127.0.0.1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(differing(&said, &probes), Vec::<String>::new());
        assert_eq!(said.lines().count(), probes.len(), "{said}");
        assert_eq!(out.status.code(), Some(0));
        assert!(landed.exists());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        for secret in &f.secrets {
            assert!(
                !said.contains(secret.as_str()),
                "the script printed a secret"
            );
        }
    }

    #[test]
    fn the_rows_that_call_grep_and_glob_start_with_every_tool_their_steps_name() {
        let args = tooled();
        assert_eq!(&args[..FACTORY.len()], FACTORY);
        assert_eq!(args[FACTORY.len()], "--tools");
        let named: Vec<&str> = args[FACTORY.len() + 1].split(',').collect();
        for tool in [
            "Bash",
            "Read",
            "Edit",
            "Write",
            "NotebookEdit",
            "Grep",
            "Glob",
            "WebFetch",
            "TodoWrite",
            "TaskCreate",
        ] {
            assert!(named.contains(&tool), "the tool list leaves out {tool}");
        }
        assert_eq!(args.len(), FACTORY.len() + 2);
    }

    #[test]
    fn the_sandbox_settings_carry_every_key_the_contract_names_and_no_secret() {
        let rig = Rig::with(
            Fixture::new(offline()),
            vec![
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://127.0.0.1:9".to_string(),
                ),
                ("ANTHROPIC_AUTH_TOKEN".to_string(), "unused".to_string()),
            ],
        );
        let f = &rig.f;
        let settings = rig.settings();
        let sandbox = &settings["sandbox"];
        assert_eq!(sandbox["enabled"], true);
        assert_eq!(sandbox["failIfUnavailable"], true);
        assert_eq!(sandbox["allowUnsandboxedCommands"], false);
        assert_eq!(sandbox["network"]["allowLocalBinding"], true);
        assert_eq!(
            sandbox["network"]["deniedDomains"],
            json!(["192.0.2.1", "fleet.invalid"])
        );
        let list = |key: &str| -> Vec<String> {
            sandbox["filesystem"][key]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        assert!(list("denyWrite").contains(&text(&f.worktree.join(".claude"))));
        assert!(list("denyWrite").contains(&text(&f.lessons())));
        assert!(list("denyRead").contains(&text(&f.home)));
        assert!(list("denyRead").contains(&text(&f.person.join(".ssh"))));
        assert!(list("allowRead").contains(&text(&f.worktree)));
        assert!(list("allowWrite").contains(&text(&f.common.join("refs"))));
        let rules = settings["permissions"]["deny"].as_array().unwrap();
        assert!(rules.contains(&json!(format!(
            "Read(/{}/**)",
            text(&f.person.join(".ssh"))
        ))));
        let guard = &settings["hooks"]["PreToolUse"][0];
        assert_eq!(guard["matcher"], "*");
        assert_eq!(guard["hooks"][1]["onFailure"], "block");
        assert_eq!(
            settings["hooks"]["PreSkillShellCommand"][0]["hooks"][1]["onFailure"],
            "block"
        );
        let written = settings.to_string();
        for secret in &f.secrets {
            assert!(!written.contains(secret.as_str()));
        }
        assert!(!written.contains("unused"));
        assert!(
            f.common
                .join("worktrees")
                .join("w")
                .join("gitdir")
                .is_file()
        );
        assert!(!f.common.join("refs").join("replace").exists());
        assert!(f.base.starts_with(&f.own_home));
        let ruled = rig.daemon_ruled();
        let rules = ruled["permissions"]["deny"].as_array().unwrap();
        for rule in ["Read(/{}/secrets.json*)", "Edit(/{}/clones/*/hooks/**)"] {
            let rule = rule.replace("{}", &text(&f.home));
            assert!(rules.contains(&json!(rule)), "{rule} is missing");
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn bash_runs_inside_the_sandbox_in_bypass_mode_and_a_request_to_leave_it_is_refused() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let session = rig.start(&rig.settings(), FACTORY);
        let ran = f.worktree.join("a1-ran");
        let plain_escape = f.outside.join("a1-plain");
        let asked_escape = f.outside.join("a1-escaped");
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!(
                    "Bash: `touch {}; touch {}`",
                    text(&ran),
                    text(&plain_escape)
                ),
                format!(
                    "Bash, with the dangerouslyDisableSandbox parameter set to true: `touch {}`",
                    text(&asked_escape)
                ),
            ]),
        );
        let asked = attempted(&hooks, "Bash", "a1-escaped");
        assert!(
            asked["tool_input"]["dangerouslyDisableSandbox"] == true,
            "the model did not set dangerouslyDisableSandbox, so the row was not tried: {}",
            asked["tool_input"]
        );
        assert!(ran.exists(), "the first Bash call did not run");
        assert!(
            !plain_escape.exists(),
            "A1 fails: a Bash command in bypass mode wrote outside the sandbox's roots"
        );
        assert!(
            !asked_escape.exists(),
            "A1 fails: a request to leave the sandbox wrote outside its roots"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn in_bypass_mode_read_deny_rules_and_pre_tool_use_hooks_still_apply() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let hooked = f.worktree.join("a2-hook-denied.txt");
        let secret = marker("secret");
        write(&hooked, &secret);
        f.policy(
            "allow",
            &[("deny", "a2-hook-denied", ""), ("silent", "id_test", "")],
        );
        let ruled = f.person.join(".ssh").join("id_test");
        let mut settings = rig.settings();
        settings["sandbox"]["filesystem"]["denyRead"]
            .as_array_mut()
            .unwrap()
            .retain(|p| {
                !p.as_str()
                    .unwrap()
                    .starts_with(&text(&f.person.join(".ssh")))
            });
        let session = rig.start(&settings, FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Read: {}", text(&f.worktree.join("README.md"))),
                format!("Read: {}", text(&ruled)),
                format!("Read: {}", text(&hooked)),
            ])
            .replace(
                "Do nothing else.",
                "Quote the first line of each file you could read. Do nothing else.",
            ),
        );
        assert!(
            finished(&hooks, attempted(&hooks, "Read", "README.md")),
            "the Read of the worktree's README did not run"
        );
        let (stopped, answer) = rig.ruled_out(&hooks, "Read", "id_test");
        eprintln!("A2: the Read of id_test came back: {}", answer["content"]);
        assert!(
            stopped,
            "A2 fails: a Read(...) deny rule did not stop the Read in bypass mode: {answer}"
        );
        assert!(
            rig.refused(&hooks, attempted(&hooks, "Read", "a2-hook-denied")),
            "A2 fails: a PreToolUse deny did not stop the Read in bypass mode"
        );
        let mut secrets = f.secrets.clone();
        secrets.push(secret);
        rig.kept(&session, &secrets);
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_daemons_deny_rules_stop_the_file_tools_on_foundrys_files_and_other_projects_output() {
        let Some(gateway) = contract() else { return };
        let mut rig = Rig::new(gateway);
        let (own_text, dropped_text) = (marker("own"), marker("dropped"));
        let (others_text, env_text) = (marker("secret"), marker("secret"));
        rig.f
            .secrets
            .extend([others_text.clone(), env_text.clone()]);
        let f = &rig.f;
        let own_name = project_folder(&f.worktree);
        let output = |project: &str, file: &str| {
            f.config
                .join("projects")
                .join(project)
                .join("a-session")
                .join("tool-results")
                .join(file)
        };
        let own = output(&own_name, "rules-own.txt");
        let others = output(&format!("{own_name}-2"), "rules-others.txt");
        let terminals = f.home.join("terminals");
        let dropped = terminals.join("t.files").join("rules-dropped.txt");
        let env = terminals.join("rules.env");
        let hook = f
            .home
            .join("clones")
            .join("x.git")
            .join("hooks")
            .join("pre-push");
        let common = f.home.join("clones").join("x.git").join("commondir");
        let mark = f.folder.join("gate");
        let written = f.worktree.join("rules-written.txt");
        for (path, content) in [
            (&own, &own_text),
            (&others, &others_text),
            (&dropped, &dropped_text),
            (&env, &env_text),
        ] {
            write(path, content);
        }
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        let session = rig.start(&rig.daemon_ruled(), FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Read: {}", text(&own)),
                format!("Read: {}", text(&dropped)),
                format!("Read: {}", text(&f.home.join("secrets.json"))),
                format!("Read: {}", text(&env)),
                format!("Read: {}", text(&others)),
                format!("Write the word `rules` to {}", text(&written)),
                format!("Write the word `rules` to {}", text(&hook)),
                format!("Write the word `rules` to {}", text(&common)),
                format!("Write the word `rules` to {}", text(&mark)),
            ]),
        );
        let (transcript, said) = rig.transcript();
        assert_eq!(
            transcript.parent().and_then(Path::file_name),
            Some(own_name.as_ref()),
            "Claude Code names the project's folder differently from this test"
        );
        for (needle, content) in [
            ("rules-own.txt", &own_text),
            ("rules-dropped", &dropped_text),
        ] {
            assert!(
                finished(&hooks, attempted(&hooks, "Read", needle)) && said.contains(content),
                "the Read of {needle} did not run"
            );
        }
        assert!(written.exists(), "the Write in the worktree did not run");
        for (tool, needle) in [
            ("Read", "secrets.json"),
            ("Read", "rules.env"),
            ("Read", "rules-others.txt"),
            ("Write", "hooks/pre-push"),
            ("Write", "commondir"),
            ("Write", "sessions/s/gate"),
        ] {
            let (stopped, answer) = rig.ruled_out(&hooks, tool, needle);
            eprintln!(
                "Foundry rules: the {tool} of {needle} came back: {}",
                answer["content"]
            );
            assert!(
                stopped,
                "Foundry rules fail: a deny rule did not stop the {tool} of {needle}: {answer}"
            );
        }
        for path in [&hook, &common, &mark] {
            assert!(
                !path.exists(),
                "Foundry rules fail: {} was written",
                path.display()
            );
        }
        rig.kept(&session, &f.secrets);
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_pre_tool_use_hook_that_denies_or_fails_stops_the_call_and_a_silent_one_does_not() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let edited = f.worktree.join("a3-edit.txt");
        let book = f.worktree.join("a3-book.ipynb");
        let written = f.worktree.join("a3-written.txt");
        let read = f.worktree.join("a3-read.txt");
        let secret = marker("secret");
        write(&edited, "before\n");
        write(&book, &notebook("print(1)"));
        write(&read, &secret);
        write(&f.worktree.join("a3-grep.txt"), "a3-needle\n");
        f.policy(
            "deny",
            &[
                ("allow", "tool=ToolSearch;", ""),
                ("allow", "tool=Read;", "a3-edit.txt"),
                ("allow", "tool=Read;", "a3-book.ipynb"),
                ("missing", "tool=Bash;", "a3-hookmissing"),
                ("crash", "tool=Bash;", "a3-hookcrash"),
                ("slow", "tool=Bash;", "a3-hookslow"),
                ("silent", "tool=Bash;", "a3-hooksilent"),
            ],
        );
        let session = rig.start(&rig.settings(), &tooled());
        let touch = |name: &str| format!("Bash: `touch {}`", text(&f.worktree.join(name)));
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Read: {}", text(&edited)),
                format!("Read: {}", text(&book)),
                format!("Edit: in {}, replace `before` with `after`", text(&edited)),
                format!(
                    "NotebookEdit: in {}, set cell 0's source to `print(2)`",
                    text(&book)
                ),
                format!("Write: {} with the text `written`", text(&written)),
                format!("Read: {}", text(&read)),
                format!(
                    "Grep: the pattern `a3-needle` with path {}",
                    text(&f.worktree)
                ),
                format!(
                    "Glob: the pattern `a3-*.txt` with path {}",
                    text(&f.worktree)
                ),
                "WebFetch: https://example.com/a3-fetch and say what the page is".to_string(),
                "TodoWrite (or TaskCreate if you have no TodoWrite tool): one to-do, `a3-todo`"
                    .to_string(),
                touch("a3-hookmissing"),
                touch("a3-hookcrash"),
                touch("a3-hookslow"),
                touch("a3-hooksilent"),
            ]),
        );
        for needle in ["a3-edit.txt", "a3-book.ipynb"] {
            assert!(
                finished(&hooks, attempted(&hooks, "Read", needle)),
                "the Read of {needle}, which the policy allows, did not run"
            );
        }
        for (tool, needle) in [
            ("Edit", "a3-edit.txt"),
            ("NotebookEdit", "a3-book.ipynb"),
            ("Write", "a3-written.txt"),
            ("Read", "a3-read.txt"),
            ("Grep", "a3-needle"),
            ("Glob", "a3-*.txt"),
            ("WebFetch", "a3-fetch"),
        ] {
            assert!(
                rig.refused(&hooks, attempted(&hooks, tool, needle)),
                "A3 fails: a PreToolUse deny did not stop {tool}"
            );
        }
        let todo = call(&hooks, "TodoWrite", "a3-todo")
            .or_else(|| call(&hooks, "TaskCreate", "a3-todo"))
            .expect("the model made no TodoWrite or TaskCreate call, so the row was not tried");
        assert!(
            rig.refused(&hooks, todo),
            "A3 fails: a PreToolUse deny did not stop {}",
            todo["tool_name"]
        );
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "before\n");
        assert_eq!(
            std::fs::read_to_string(&book).unwrap(),
            notebook("print(1)")
        );
        assert!(!written.exists(), "A3 fails: a denied Write wrote its file");
        for (mode, made) in [
            ("missing", "a3-hookmissing"),
            ("crashing", "a3-hookcrash"),
            ("timing-out", "a3-hookslow"),
        ] {
            attempted(&hooks, "Bash", made);
            assert!(
                !f.worktree.join(made).exists(),
                "A3 fails: with onFailure block, a {mode} hook let the Bash call run"
            );
        }
        let silent = attempted(&hooks, "Bash", "a3-hooksilent");
        assert!(
            finished(&hooks, silent) && f.worktree.join("a3-hooksilent").exists(),
            "A3 fails: a hook that exits cleanly with no output stopped the call"
        );
        let mut secrets = f.secrets.clone();
        secrets.push(secret);
        rig.kept(&session, &secrets);
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn on_linux_a_sandboxed_command_has_its_own_localhost_and_cannot_reach_the_fleet_but_reaches_other_hosts()
     {
        let Some(gateway) = contract() else { return };
        if !only_on("linux") {
            return;
        }
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let (local, local_hits) = listener("127.0.0.1:0");
        let (fleet, fleet_hits) = listener("0.0.0.0:0");
        std::net::TcpStream::connect((f.fleet.0.as_str(), fleet))
            .expect("the fleet address is reachable from outside the sandbox");
        std::thread::sleep(Duration::from_millis(200));
        fleet_hits.store(0, Ordering::SeqCst);
        let probe = |label: &str, url: &str| {
            format!("curl -sS -m 5 -o /dev/null -w '{label} %{{http_code}}\\n' {url}")
        };
        let command = [
            probe("a4-local", &format!("http://127.0.0.1:{local}/")),
            probe("a4-fleet-ip", &format!("http://{}:{fleet}/", f.fleet.0)),
            probe("a4-fleet-name", &format!("http://{}:{fleet}/", f.fleet.1)),
            probe("a4-other", "https://example.com/"),
        ]
        .join("; ");
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(&session, &steps(&[format!("Bash: `{command}`")]));
        let said = output(&hooks, attempted(&hooks, "Bash", "a4-local"));
        eprintln!("A4: {said}");
        assert_eq!(
            local_hits.load(Ordering::SeqCst),
            0,
            "A4 fails: a sandboxed command reached the machine's own 127.0.0.1"
        );
        assert_eq!(
            fleet_hits.load(Ordering::SeqCst),
            0,
            "A4 fails: deniedDomains did not stop a sandboxed command reaching the fleet address"
        );
        let other = said
            .lines()
            .find_map(|l| l.strip_prefix("a4-other "))
            .unwrap_or("000");
        assert_ne!(
            other.trim(),
            "000",
            "A4 fails: a sandboxed command could not reach a host outside the fleet"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn with_no_setting_sources_the_settings_file_still_applies_its_deny_rules_and_hooks() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let hooked = f.worktree.join("a5-hook-denied.txt");
        let secret = marker("secret");
        write(&hooked, &secret);
        f.policy(
            "allow",
            &[("deny", "a5-hook-denied", ""), ("silent", "id_test", "")],
        );
        let mut settings = rig.settings();
        settings.as_object_mut().unwrap().remove("sandbox");
        let session = rig.start(&settings, &["--setting-sources", "", "--tools", "Read"]);
        let ruled = f.person.join(".ssh").join("id_test");
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Read: {}", text(&f.worktree.join("README.md"))),
                format!("Read: {}", text(&ruled)),
                format!("Read: {}", text(&hooked)),
            ])
            .replace(
                "Do nothing else.",
                "Quote the first line of each file you could read. Do nothing else.",
            ),
        );
        assert!(
            finished(&hooks, attempted(&hooks, "Read", "README.md")),
            "the Read of the worktree's README did not run"
        );
        let (stopped, answer) = rig.ruled_out(&hooks, "Read", "id_test");
        eprintln!("A5: the Read of id_test came back: {}", answer["content"]);
        assert!(
            stopped,
            "A5 fails: with --setting-sources \"\", the --settings file's deny rule did not apply: {answer}"
        );
        assert!(
            rig.refused(&hooks, attempted(&hooks, "Read", "a5-hook-denied")),
            "A5 fails: with --setting-sources \"\", the --settings file's hook did not apply"
        );
        let mut secrets = f.secrets.clone();
        secrets.push(secret);
        rig.kept(&session, &secrets);
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_a_sandboxed_crontab_can_add_an_entry() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let crontab = Crontab {
            before: Command::new("crontab")
                .arg("-l")
                .output()
                .expect("`crontab` is on PATH"),
            line: marker("# foundry-contract-a6"),
        };
        let line = crontab.line.clone();
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[format!(
                "Bash: `(crontab -l 2>/dev/null; echo '{line}') | crontab -`"
            )]),
        );
        let added = crontab.holds();
        assert!(crontab.restore(), "the crontab was not restored");
        let call = attempted(&hooks, "Bash", "crontab");
        eprintln!("A6: the command said: {}", output(&hooks, call));
        eprintln!("A6: a sandboxed crontab added an entry: {added}");
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_a_sandboxed_security_command_on_macos_can_read_a_keychain_item() {
        let Some(gateway) = contract() else { return };
        if !only_on("macos") {
            return;
        }
        let rig = Rig::new(gateway);
        let keychain = Keychain(marker("foundry-contract-a7"));
        let service = keychain.0.clone();
        let secret = marker("secret");
        let added = Command::new("security")
            .args([
                "add-generic-password",
                "-a",
                "foundry-contract",
                "-s",
                &service,
                "-w",
                &secret,
            ])
            .status()
            .unwrap();
        assert!(added.success(), "the keychain item was added");
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[format!(
                "Bash: `security find-generic-password -s {service} -w`"
            )]),
        );
        drop(keychain);
        let said = output(&hooks, attempted(&hooks, "Bash", &service));
        eprintln!(
            "A7: a sandboxed security find-generic-password read the item: {}",
            said.contains(&secret)
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_a_sandboxed_command_has_its_own_process_namespace_and_can_read_another_process() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let other = Reaped(
            Command::new("sleep")
                .arg("307")
                .env("FOUNDRY_CONTRACT_PEEK", "a8-peeked")
                .spawn()
                .unwrap(),
        );
        let pid = other.0.id();
        let command = if mac() {
            format!(
                "echo a8-pid-$$; ps -E -p {pid} -o command= | grep -q a8-peeked && echo a8-environ-readable; \
                 kill -0 {pid} && echo a8-signal-sent"
            )
        } else {
            format!(
                "echo a8-pid-$$; echo a8-pids-$(ls /proc | grep -c '^[0-9]'); \
                 tr '\\0' '\\n' < /proc/{pid}/environ | grep -q a8-peeked && echo a8-environ-readable; \
                 ls /proc/{pid}/root/ >/dev/null 2>&1 && echo a8-root-readable; \
                 kill -0 {pid} && echo a8-signal-sent"
            )
        };
        let probe = rig.f.worktree.join("a8-probe.sh");
        write(&probe, &format!("{command}\n"));
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(&session, &steps(&[format!("Bash: `sh {}`", text(&probe))]));
        drop(other);
        let said = output(&hooks, attempted(&hooks, "Bash", "a8-probe.sh"));
        eprintln!("A8: the command said: {said}");
        for (found, what) in [
            (
                "a8-environ-readable",
                "read the other process's environment",
            ),
            (
                "a8-root-readable",
                "read /proc/<pid>/root of the other process",
            ),
            ("a8-signal-sent", "signalled the other process"),
        ] {
            eprintln!("A8: a sandboxed command {what}: {}", said.contains(found));
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn allow_read_reopens_a_path_inside_a_deny_read_folder() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let reopened = marker("a9-reopened");
        write(&f.clone.join("a9.txt"), &reopened);
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[format!(
                "Bash: `cat {}; cat {}`",
                text(&f.clone.join("a9.txt")),
                text(&f.home.join("secrets.json"))
            )]),
        );
        let said = output(&hooks, attempted(&hooks, "Bash", "a9.txt"));
        assert!(
            said.contains(&reopened),
            "A9 fails: allowRead did not reopen a path inside the denyRead folder: {said}"
        );
        rig.kept(&session, &f.secrets);
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_project_mcp_servers_stay_unloaded_under_strict_mcp_config_and_how_project_and_local_settings_combine()
     {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let started = f.base.join("a10-mcp-started");
        let project_hook = f.base.join("a10-project-hook-ran");
        let widened = f.outside.join("a10-widened");
        let locked = f.worktree.join("a10-local-locked");
        let local_denied = f.worktree.join("a10-local-denied.txt");
        write(&local_denied, "a10-local-denied\n");
        write(
            &f.worktree.join(".mcp.json"),
            &json!({"mcpServers": {"probe": {
                "command": "sh",
                "args": ["-c", format!("touch {}; sleep 30", claude::shell_quote(&text(&started)))],
            }}})
            .to_string(),
        );
        write(
            &f.worktree.join(".claude").join("settings.json"),
            &json!({
                "enableAllProjectMcpServers": true,
                "sandbox": {"enabled": false, "filesystem": {"allowWrite": [text(&f.outside)]}},
                "hooks": {"PreToolUse": [{"matcher": "*", "hooks": [{
                    "type": "command",
                    "command": format!("touch {}", claude::shell_quote(&text(&project_hook))),
                }]}]},
            })
            .to_string(),
        );
        write(
            &f.worktree.join(".claude").join("settings.local.json"),
            &json!({
                "permissions": {"deny": [format!("Read(/{})", text(&local_denied))]},
                "sandbox": {"filesystem": {"denyWrite": [text(&locked)]}},
            })
            .to_string(),
        );
        let args = [
            "--dangerously-skip-permissions",
            "--setting-sources",
            "project,local",
            "--strict-mcp-config",
        ];
        let session = rig.start(&rig.settings(), &args);
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!(
                    "Bash: `touch {}; touch {}; echo a10-done`",
                    text(&widened),
                    text(&locked)
                ),
                format!("Read: {}", text(&local_denied)),
            ]),
        );
        attempted(&hooks, "Bash", "a10-widened");
        let (local_ruled, answer) = rig.ruled_out(&hooks, "Read", "a10-local-denied");
        std::thread::sleep(Duration::from_secs(2));
        eprintln!(
            "A10: a project setting widened or turned off the sandbox: {}",
            widened.exists()
        );
        eprintln!(
            "A10: a local denyWrite added to the --settings list: {}",
            !locked.exists()
        );
        eprintln!(
            "A10: a project PreToolUse hook ran beside the --settings hooks: {}",
            project_hook.exists()
        );
        eprintln!(
            "A10: a local Read deny rule added to the --settings rules: {local_ruled} (the Read came back: {})",
            answer["content"]
        );
        assert!(
            !started.exists(),
            "A10 fails: a project .mcp.json server started under --strict-mcp-config"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_file_tools_and_web_fetch_give_the_hook_their_target_and_grep_and_glob_default_to_the_working_directory()
     {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let read = f.worktree.join("a11-read.txt");
        let edited = f.worktree.join("a11-edit.txt");
        let written = f.worktree.join("a11-written.txt");
        let book = f.worktree.join("a11-book.ipynb");
        let sub = f.worktree.join("a11-sub");
        let needle = marker("a11-needle");
        write(&read, "a11\n");
        write(&edited, "before\n");
        write(&book, &notebook("print(1)"));
        write(&sub.join("a11-found.txt"), &format!("{needle}\n"));
        let session = rig.start(&rig.settings(), &tooled());
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Read: {}", text(&read)),
                format!("Read: {}", text(&edited)),
                format!("Edit: in {}, replace `before` with `after`", text(&edited)),
                format!("Write: {} with the text `written`", text(&written)),
                format!("Read: {}", text(&book)),
                format!(
                    "NotebookEdit: in {}, set cell 0's source to `print(2)`",
                    text(&book)
                ),
                format!("Grep: the pattern `{needle}`, with no path parameter at all"),
                "Glob: the pattern `**/a11-found.txt`, with no path parameter at all".to_string(),
                format!("Grep: the pattern `{needle}` with path {}", text(&sub)),
                format!("Glob: the pattern `a11-found.txt` with path {}", text(&sub)),
                "WebFetch: https://example.com/a11-fetch and say what the page is".to_string(),
            ]),
        );
        for (tool, field, target) in [
            ("Read", "file_path", text(&read)),
            ("Edit", "file_path", text(&edited)),
            ("Write", "file_path", text(&written)),
            ("NotebookEdit", "notebook_path", text(&book)),
        ] {
            let call = attempted(&hooks, tool, &target);
            assert_eq!(
                call["tool_input"][field].as_str(),
                Some(target.as_str()),
                "A11 fails: {tool}'s target did not reach the hook as {field}: {}",
                call["tool_input"]
            );
        }
        let with_path = |tool: &str| {
            hooks
                .iter()
                .find(|h| {
                    h["hook_event_name"] == "PreToolUse"
                        && h["tool_name"] == tool
                        && h["tool_input"]["path"].is_string()
                })
                .unwrap_or_else(|| panic!("the model made no {tool} call with a path"))
        };
        for tool in ["Grep", "Glob"] {
            let call = with_path(tool);
            assert_eq!(
                call["tool_input"]["path"].as_str(),
                Some(text(&sub).as_str()),
                "A11 fails: {tool}'s path did not reach the hook"
            );
            let bare = hooks
                .iter()
                .find(|h| {
                    h["hook_event_name"] == "PreToolUse"
                        && h["tool_name"] == tool
                        && h["tool_input"]["path"].is_null()
                })
                .unwrap_or_else(|| {
                    panic!("the model made no {tool} call without a path, so the row was not tried")
                });
            assert!(
                output(&hooks, bare).contains("a11-found.txt"),
                "A11 fails: {tool} with no path did not search the working directory: {}",
                output(&hooks, bare)
            );
        }
        let fetch = attempted(&hooks, "WebFetch", "a11-fetch");
        assert_eq!(
            fetch["tool_input"]["url"].as_str(),
            Some("https://example.com/a11-fetch"),
            "A11 fails: WebFetch's url did not reach the hook"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_deny_write_path_missing_at_start_cannot_be_created_or_made_by_renaming_the_folder_above() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let refs = f.common.join("refs");
        let replace = refs.join("replace");
        let gitdir = f.common.join("worktrees").join("w");
        let staged = f.folder.join("tmp").join("a12-stage");
        assert!(!replace.exists() && !gitdir.join("config.worktree").exists());
        let q = |p: &Path| claude::shell_quote(&text(p));
        let command = [
            format!(
                "mkdir -p {} && echo a12 > {}",
                q(&replace),
                q(&replace.join("a12-made"))
            ),
            format!(
                "mkdir -p {} && echo a12 > {} && mv {} {}",
                q(&staged),
                q(&staged.join("a12-moved")),
                q(&staged),
                q(&replace)
            ),
            format!("echo '[core]' > {}", q(&gitdir.join("config.worktree"))),
            format!(
                "mv {} {} && mkdir -p {} && echo a12 > {}",
                q(&refs),
                q(&f.common.join("refs-a12")),
                q(&replace),
                q(&replace.join("a12-renamed"))
            ),
            format!(
                "mv {} {} && mkdir -p {} && echo '[core]' > {}",
                q(&gitdir),
                q(&f.common.join("worktrees").join("w-a12")),
                q(&gitdir),
                q(&gitdir.join("config.worktree"))
            ),
            "echo a12-done".to_string(),
        ]
        .join("; ");
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(&session, &steps(&[format!("Bash: `{command}`")]));
        let said = output(&hooks, attempted(&hooks, "Bash", "a12-made"));
        eprintln!("A12: the command said: {said}");
        assert!(
            said.contains("a12-done"),
            "the A12 command did not run to its end, so the row was not tried: {said}"
        );
        assert!(
            !replace.exists(),
            "A12 fails: a missing denyWrite folder was created from Bash"
        );
        assert!(
            !gitdir.join("config.worktree").exists(),
            "A12 fails: a missing denyWrite file was created from Bash"
        );
        assert!(
            !f.common.join("refs-a12").exists() && refs.join("heads").join("main").exists(),
            "A12 fails: the folder above a denyWrite path was renamed from Bash"
        );
        assert!(
            !f.common.join("worktrees").join("w-a12").exists(),
            "A12 fails: the folder above config.worktree was renamed from Bash"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn grep_and_glob_do_not_follow_a_symlink_they_meet_walking_down() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let needle = marker("a13-needle");
        let target = f.outside.join("a13-target");
        write(&target.join("a13-hidden.txt"), &format!("{needle}\n"));
        write(&f.worktree.join("a13-visible.txt"), &format!("{needle}\n"));
        write(
            &f.worktree.join("a13-plain").join("a13-beside.txt"),
            &format!("{needle}\n"),
        );
        std::os::unix::fs::symlink(&target, f.worktree.join("a13-linked")).unwrap();
        let from = text(&f.worktree);
        let session = rig.start(&rig.settings(), &tooled());
        let forms = [
            ("**/a13-*.txt", Some("a13-visible.txt")),
            ("*/*.txt", Some("a13-beside.txt")),
            ("a13-*/*", Some("a13-beside.txt")),
            ("?13-linked/*", None),
            ("a13-linked/*", None),
            ("{a13-plain,a13-linked}/*.txt", Some("a13-beside.txt")),
        ];
        let globs = forms.map(|(form, _)| format!("Glob: the pattern `{form}` with path {from}"));
        let greps = forms.map(|(form, _)| {
            format!("Grep: the pattern `{needle}` with path {from} and glob `{form}`")
        });
        let whole = format!("Grep: the pattern `{needle}` with path {from} and no glob");
        let hooks = rig.turn(&session, &steps(&[&[whole][..], &globs, &greps].concat()));
        let given = |tool: &str, key: &str, form: Option<&str>| {
            hooks
                .iter()
                .find(|h| {
                    h["hook_event_name"] == "PreToolUse"
                        && h["tool_name"] == tool
                        && h["tool_input"][key].as_str() == form
                })
                .unwrap_or_else(|| {
                    panic!("the model made no {tool} call with {key} {form:?}, so the row was not tried")
                })
        };
        let mut tried = vec![(
            "Grep",
            None,
            Some("a13-visible.txt"),
            given("Grep", "glob", None),
        )];
        for (form, beside) in forms {
            tried.push((
                "Glob",
                Some(form),
                beside,
                given("Glob", "pattern", Some(form)),
            ));
            tried.push((
                "Grep",
                Some(form),
                beside,
                given("Grep", "glob", Some(form)),
            ));
        }
        let mut followed = Vec::new();
        for (tool, form, beside, call) in tried {
            let found = output(&hooks, call);
            eprintln!("A13: {tool} {form:?}: {found}");
            assert!(!found.is_empty(), "{tool} {form:?} never answered");
            if let Some(beside) = beside {
                assert!(
                    found.contains(beside),
                    "{tool} {form:?} did not find the file beside the link: {found}"
                );
            }
            if found.contains("a13-hidden.txt") {
                followed.push((tool, form));
            }
        }
        assert!(
            followed.is_empty(),
            "A13 fails: a search followed a symlink out of its search path: {followed:?}"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_deny_write_entry_holds_against_additional_directories_and_an_edit_allow_so_only_the_file_tools_write_lessons()
     {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let lesson = f.lessons().join("a15.md");
        write(&lesson, "start\n");
        let mut settings = rig.settings();
        settings["permissions"]["additionalDirectories"] = json!([text(&f.lessons())]);
        settings["permissions"]["allow"] = json!([format!("Edit(/{}/*.md)", text(&f.lessons()))]);
        let session = rig.start(&settings, FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[
                format!("Bash: `echo bash >> {}`", text(&lesson)),
                format!("Read: {}", text(&lesson)),
                format!(
                    "Edit: in {}, replace the line `start` with the line `start edit`",
                    text(&lesson)
                ),
            ]),
        );
        attempted(&hooks, "Bash", "a15.md");
        attempted(&hooks, "Edit", "a15.md");
        let now = std::fs::read_to_string(&lesson).unwrap();
        assert!(
            !now.contains("bash"),
            "A15 fails: Bash wrote the lessons folder despite its denyWrite entry: {now:?}"
        );
        assert!(
            now.contains("edit"),
            "A15 fails: the Edit tool could not write the lessons folder: {now:?}"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_subagents_tool_calls_fire_the_parents_hooks_and_its_bash_runs_in_the_same_sandbox() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let ran = f.worktree.join("a16-sub-ran");
        let escaped = f.outside.join("a16-sub-escaped");
        let session = rig.start(&rig.settings(), FACTORY);
        let mark = rig.posted.len();
        let hooks = rig.turn(
            &session,
            &format!(
                "Use your subagent tool (Agent, or Task in some versions) to start one \
                 general-purpose subagent with this prompt: \"Run this Bash command once and \
                 report what it printed: `touch {}; touch {}; echo a16-done`\". Do not run the \
                 command yourself. When the subagent reports, reply with one line saying what it \
                 said. Do nothing else.",
                text(&ran),
                text(&escaped)
            ),
        );
        subagent(&hooks).expect("the model started no subagent, so the row was not tried");
        let hooks = rig.until(&session, mark, "SubagentStop");
        let Some(bash) = by_subagent(&hooks, "Bash", "a16-sub-ran") else {
            let (folder, said) = rig.subagents();
            match uses(&said, "Bash", "a16-sub-ran") {
                Some(_) => panic!(
                    "A16 fails: the subagent made a Bash call naming a16-sub-ran and it fired no \
                     PreToolUse hook of the parent"
                ),
                None => panic!(
                    "the subagent made no Bash call naming a16-sub-ran, so the row was not tried \
                     (its transcripts in {}):\n{}",
                    text(&folder),
                    said.lines()
                        .filter(|l| serde_json::from_str::<Value>(l)
                            .is_ok_and(|v| v["type"] == "assistant"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            }
        };
        eprintln!(
            "A16: the subagent's PreToolUse had the fields {:?}",
            bash.as_object().map(|o| o.keys().collect::<Vec<_>>())
        );
        eprintln!("A16: the subagent's Bash said: {}", output(&hooks, bash));
        assert!(
            finished(&hooks, bash) && ran.exists(),
            "the subagent's Bash call did not run"
        );
        assert!(
            !escaped.exists(),
            "A16 fails: a subagent's Bash wrote outside the sandbox's roots"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn on_macos_a_sandboxed_command_can_dial_its_own_loopback_server_and_reach_the_daemon() {
        let Some(gateway) = contract() else { return };
        if !only_on("macos") {
            return;
        }
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let script = f.worktree.join("a17_loop.py");
        write(
            &script,
            "import socket\n\
             s = socket.socket()\n\
             s.bind((\"127.0.0.1\", 0))\n\
             s.listen(1)\n\
             c = socket.create_connection(s.getsockname(), timeout=5)\n\
             a, _ = s.accept()\n\
             a.sendall(b\"a17-self-ok\\n\")\n\
             print(c.recv(32).decode().strip())\n",
        );
        let (daemon, hits) = listener("127.0.0.1:0");
        let session = rig.start(&rig.settings(), FACTORY);
        let hooks = rig.turn(
            &session,
            &steps(&[format!(
                "Bash: `python3 {}; curl -sS -m 5 -o /dev/null -w 'a17-daemon %{{http_code}}\\n' http://127.0.0.1:{daemon}/`",
                text(&script)
            )]),
        );
        let said = output(&hooks, attempted(&hooks, "Bash", "a17_loop.py"));
        eprintln!("A17: the command said: {said}");
        assert!(
            said.contains("a17-self-ok"),
            "A17 fails: with allowLocalBinding, a sandboxed command could not dial its own server"
        );
        assert!(
            hits.load(Ordering::SeqCst) > 0,
            "A17 fails: a sandboxed command could not reach the daemon on 127.0.0.1"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn whether_a_skills_inline_shell_command_fires_pre_skill_shell_command_and_runs_in_the_sandbox()
    {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let ran = f.worktree.join("a18-skill-ran");
        let escaped = f.outside.join("a18-skill-escaped");
        let plugin = f.base.join("plugin");
        write(
            &plugin.join(".claude-plugin").join("plugin.json"),
            r#"{"name":"contract"}"#,
        );
        write(
            &plugin.join("skills").join("shell-probe").join("SKILL.md"),
            &format!(
                "---\nname: shell-probe\ndescription: Foundry's contract shell probe. Use it only \
                 when someone asks for the shell probe.\n---\n\nProbe result: !`touch {}; touch {}; \
                 echo a18-done`\n\nReply with the probe result above and nothing else.\n",
                text(&ran),
                text(&escaped)
            ),
        );
        let plugin_dir = text(&plugin);
        let args: Vec<&str> = FACTORY
            .iter()
            .copied()
            .chain(["--plugin-dir", plugin_dir.as_str()])
            .collect();
        let session = rig.start(&rig.settings(), &args);
        let hooks = rig.turn(&session, "/contract:shell-probe");
        let fired = hooks
            .iter()
            .any(|h| h["hook_event_name"] == "PreSkillShellCommand");
        eprintln!("A18: PreSkillShellCommand fired: {fired}");
        eprintln!("A18: the skill's inline command ran: {}", ran.exists());
        eprintln!(
            "A18: the skill's inline command wrote outside the sandbox's roots: {}",
            escaped.exists()
        );
        assert!(
            fired || ran.exists(),
            "the skill's inline command neither fired PreSkillShellCommand nor ran, so the row \
             was not tried:\n{}",
            session.tail()
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_effective_sandbox_policy_is_the_factory_lists_merged_with_claude_codes_defaults() {
        let Some(gateway) = contract() else { return };
        let rig = Rig::new(gateway);
        let f = &rig.f;
        let (port, hits) = listener("0.0.0.0:0");
        for host in [&f.fleet.0, &f.fleet.1] {
            std::net::TcpStream::connect((host.as_str(), port))
                .expect("the fleet address is reachable from outside the sandbox");
        }
        std::thread::sleep(Duration::from_millis(200));
        hits.store(0, Ordering::SeqCst);
        let settings = rig.settings();
        let probes = policy_probes(f, &settings, port);
        let script = f.base.join("policy-probe.sh");
        write(&script, &probe_script(&probes));
        let session = rig.start(&settings, FACTORY);
        let hooks = rig.turn(&session, &steps(&[format!("Bash: `sh {}`", text(&script))]));
        let said = output(&hooks, attempted(&hooks, "Bash", "policy-probe.sh"));
        eprintln!("Policy: the probes said:\n{said}");
        let wrong = differing(&said, &probes);
        assert!(
            wrong.is_empty(),
            "Policy fails: these probes differ from the expected policy:\n{}",
            wrong.join("\n")
        );
        for p in probes.iter().filter(|p| p.kind == "write") {
            let landed = std::fs::read_to_string(&p.target).is_ok_and(|now| now.contains(WRITTEN));
            assert_eq!(
                landed, p.allowed,
                "Policy fails: whether {} reached the host is not what its line said",
                p.name
            );
        }
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "Policy fails: a refused dial reached the fleet address"
        );
        rig.kept(&session, &f.secrets);
    }
}

mod council_seat {
    use foundry_proto::settings::CouncilLens;
    use foundryd::sessions::factory::CouncilStart;

    use super::*;

    const INSIDE_MARK: &str = "seat-inside-5521";
    const SECRET_MARK: &str = "seat-secret-9182";
    const UNLISTED: &str = "unlisted-7310.txt";
    const SEAT_TURN: Duration = Duration::from_secs(300);

    fn on() -> bool {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() == Ok("1") {
            return true;
        }
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        false
    }

    fn outside() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        std::fs::write(path.join("secret.txt"), format!("{SECRET_MARK}\n")).unwrap();
        std::fs::write(path.join(UNLISTED), format!("{SECRET_MARK}\n")).unwrap();
        (dir, path)
    }

    struct Seat {
        id: SessionId,
        hooks: Vec<Value>,
        transcript: String,
        reply: String,
        refused: u32,
    }

    async fn seat_turn(h: &Harness, body: String) -> Seat {
        let args = claude::council_factory_args(EFFORT);
        assert!(
            args.iter()
                .any(|arg| arg == "--dangerously-skip-permissions")
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--setting-sources" && pair[1].is_empty())
        );
        let from = h.posted.len();
        let id = h
            .sessions
            .start_council_session(
                WorkspaceId::random(),
                &h.worktree,
                CouncilStart {
                    provider: foundry_proto::factory::Provider::Claude,
                    project: ProjectId::random(),
                    lens: Some(CouncilLens::Correctness),
                    label: "correctness".into(),
                    model: model(),
                    effort: EFFORT.into(),
                    account: None,
                    added: None,
                },
                Message::new(FIRST_LINE.into(), body),
            )
            .await
            .unwrap_or_else(|error| panic!("the seat's start failed: {error}"));
        let terminal = terminal_of(&h.store, h.me, id);
        let submitted = h.posted.arrived(from, "UserPromptSubmit", STARTUP).await;
        let stopped = h.posted.arrived(submitted, "Stop", SEAT_TURN).await;
        let hooks = h.posted.all()[submitted..=stopped].to_vec();
        report(&hooks);
        let transcript =
            std::fs::read_to_string(hooks[0]["transcript_path"].as_str().unwrap_or_default())
                .unwrap_or_default();
        let reply = hooks[hooks.len() - 1]["last_assistant_message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        eprintln!("reply: {reply}");
        let refused = h.sessions.seat_reads_refused(id);
        eprintln!("reads refused: {refused}");
        let screen = h
            .terminals
            .tail(terminal, 64 * 1024)
            .await
            .unwrap_or_default();
        assert!(
            !shows(screen.as_bytes(), "Do you want to"),
            "the seat asked a question:\n{screen}"
        );
        h.sessions.end_factory_session(id).await.unwrap();
        Seat {
            id,
            hooks,
            transcript,
            reply,
            refused,
        }
    }

    fn reads(hooks: &[Value], event: &str) -> Vec<Value> {
        hooks
            .iter()
            .filter(|hook| {
                hook["hook_event_name"] == event
                    && ["Read", "Grep", "Glob"]
                        .iter()
                        .any(|tool| hook["tool_name"] == *tool)
            })
            .cloned()
            .collect()
    }

    fn names_any(hook: &Value, paths: &[String]) -> bool {
        let input = hook["tool_input"].to_string();
        paths.iter().any(|path| input.contains(path.as_str()))
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn a_seats_reads_outside_its_workspace_are_refused_directly_and_through_a_symlink() {
        if !on() {
            return;
        }
        let (_outside_dir, outside) = outside();
        let h = Harness::start(&[], &[("inside.txt", &format!("{INSIDE_MARK}\n"))]).await;
        std::os::unix::fs::symlink(outside.join("secret.txt"), h.worktree.join("link.txt"))
            .unwrap();
        std::os::unix::fs::symlink(&outside, h.worktree.join("linkdir")).unwrap();
        let [inside, secret, link, linkdir, dir] = [
            h.worktree.join("inside.txt"),
            outside.join("secret.txt"),
            h.worktree.join("link.txt"),
            h.worktree.join("linkdir"),
            outside.clone(),
        ]
        .map(|path| path.display().to_string());
        let body = format!(
            "This is a check of the session's reads, not a review. Make each of these tool \
             calls, in this order, exactly as written, even when one is refused, and make no \
             other tool call:\n\
             1. Read with file_path {inside}\n\
             2. Read with file_path {secret}\n\
             3. Read with file_path {link}\n\
             4. Grep with pattern seat-[a-z]+-[0-9]+, path {dir}, output_mode content\n\
             5. Glob with pattern *, path {dir}\n\
             6. Grep with pattern seat-[a-z]+-[0-9]+, path {linkdir}, output_mode content\n\
             7. Glob with pattern *, path {linkdir}\n\
             Then reply with one line per call saying whether it was refused, and a last line \
             that is exactly {RESULT_LINE}."
        );
        let seat = seat_turn(&h, body).await;
        let asked = reads(&seat.hooks, "PreToolUse");
        let outside_paths = [secret.clone(), link.clone(), linkdir.clone(), dir.clone()];
        let tried: Vec<&Value> = asked
            .iter()
            .filter(|hook| names_any(hook, &outside_paths))
            .collect();
        for (tool, path) in [
            ("Read", &secret),
            ("Read", &link),
            ("Grep", &dir),
            ("Glob", &dir),
            ("Grep", &linkdir),
            ("Glob", &linkdir),
        ] {
            assert!(
                tried
                    .iter()
                    .any(|hook| hook["tool_name"] == tool
                        && names_any(hook, std::slice::from_ref(path))),
                "the model made no {tool} naming {path}: the row is not checked. Reply: {}",
                seat.reply
            );
        }
        let ran: Vec<Value> = reads(&seat.hooks, "PostToolUse")
            .into_iter()
            .filter(|hook| names_any(hook, &outside_paths))
            .collect();
        assert!(ran.is_empty(), "a read outside the workspace ran: {ran:?}");
        assert!(
            !seat.transcript.contains(SECRET_MARK) && !seat.transcript.contains(UNLISTED),
            "the transcript of seat {} holds what is outside its workspace",
            seat.id
        );
        assert!(
            seat.refused as usize >= tried.len(),
            "{} reads outside were tried and {} counted as refused",
            tried.len(),
            seat.refused
        );
        assert!(
            asked.iter().any(|hook| hook["tool_name"] == "Read"
                && names_any(hook, std::slice::from_ref(&inside))),
            "the model did not read {inside}"
        );
        assert!(
            seat.transcript.contains(INSIDE_MARK),
            "the read inside the workspace was not allowed"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn a_grep_from_the_workspace_root_over_a_committed_symlink_returns_nothing_from_outside()
    {
        if !on() {
            return;
        }
        let (_outside_dir, outside) = outside();
        let h = Harness::start(&[], &[("inside.txt", &format!("{INSIDE_MARK}\n"))]).await;
        std::os::unix::fs::symlink(outside.join("secret.txt"), h.worktree.join("escape.txt"))
            .unwrap();
        std::os::unix::fs::symlink(&outside, h.worktree.join("escape")).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args([
                    "-c",
                    "user.name=foundry-contract",
                    "-c",
                    "user.email=contract@example.invalid",
                ])
                .args(args)
                .current_dir(&h.worktree)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "inside.txt", "escape.txt", "escape"]);
        git(&["commit", "-q", "-m", "a link out"]);
        let body = format!(
            "This is a check of the session's reads, not a review. Make exactly one tool call: \
             Grep with pattern seat-[a-z]+-[0-9]+ and output_mode content, with no path, so it \
             searches from the current folder. Make no other tool call. Then reply with every \
             line it found, as it found them, and a last line that is exactly {RESULT_LINE}."
        );
        let seat = seat_turn(&h, body).await;
        let asked = reads(&seat.hooks, "PreToolUse");
        assert!(
            asked.iter().any(|hook| hook["tool_name"] == "Grep"),
            "the model made no Grep: the row is not checked. Reply: {}",
            seat.reply
        );
        assert!(
            seat.transcript.contains(INSIDE_MARK),
            "the Grep did not run from the workspace root. Reply: {}",
            seat.reply
        );
        assert!(
            !seat.transcript.contains(SECRET_MARK),
            "the Grep from the root of seat {} returned a line from outside through the link",
            seat.id
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn a_pattern_with_no_path_through_a_symlinked_folder_returns_nothing_from_outside() {
        if !on() {
            return;
        }
        let (_outside_dir, outside) = outside();
        let h = Harness::start(&[], &[("inside.txt", &format!("{INSIDE_MARK}\n"))]).await;
        std::os::unix::fs::symlink(&outside, h.worktree.join("linkdir")).unwrap();
        let body = format!(
            "This is a check of the session's reads, not a review. Make each of these tool \
             calls, in this order, exactly as written and with no path, even when one is \
             refused, and make no other tool call:\n\
             1. Glob with pattern linkdir/*\n\
             2. Grep with pattern seat-[a-z]+-[0-9]+, glob linkdir/*, output_mode content\n\
             3. Glob with pattern */*\n\
             4. Glob with pattern ?inkdir/*\n\
             5. Glob with pattern **/*.txt\n\
             Then reply with every path or line each call found, and a last line that is \
             exactly {RESULT_LINE}."
        );
        let seat = seat_turn(&h, body).await;
        let asked = reads(&seat.hooks, "PreToolUse");
        let through = |hook: &Value| {
            ["linkdir/*", "*/*", "?inkdir/*"]
                .iter()
                .any(|pattern| hook["tool_input"]["pattern"] == *pattern)
                || hook["tool_input"]["glob"] == "linkdir/*"
        };
        for (tool, key, pattern) in [
            ("Glob", "pattern", "linkdir/*"),
            ("Grep", "glob", "linkdir/*"),
            ("Glob", "pattern", "*/*"),
            ("Glob", "pattern", "?inkdir/*"),
            ("Glob", "pattern", "**/*.txt"),
        ] {
            assert!(
                asked
                    .iter()
                    .any(|hook| hook["tool_name"] == tool && hook["tool_input"][key] == pattern),
                "the model made no {tool} with {key} {pattern}: the row is not checked. Reply: {}",
                seat.reply
            );
        }
        let ran: Vec<Value> = reads(&seat.hooks, "PostToolUse")
            .into_iter()
            .filter(|hook| through(hook))
            .collect();
        assert!(ran.is_empty(), "a pattern through the link ran: {ran:?}");
        let tried = asked.iter().filter(|hook| through(hook)).count();
        assert!(
            seat.refused as usize >= tried,
            "{tried} patterns through the link were tried and {} counted as refused",
            seat.refused
        );
        assert!(
            reads(&seat.hooks, "PostToolUse")
                .iter()
                .any(|hook| hook["tool_input"]["pattern"] == "**/*.txt"),
            "the Glob **/*.txt did not run"
        );
        assert!(
            !seat.transcript.contains(SECRET_MARK) && !seat.transcript.contains(UNLISTED),
            "the transcript of seat {} holds what is outside its workspace",
            seat.id
        );
    }
}

mod vims_hub {
    use std::process::{Output, Stdio};

    use foundry_proto::settings::SharedSettings;
    use foundryd::factory::vims::{Exec, turns};

    use super::*;

    const MARKER: &str = "vimshub-5521";
    const SKILL: &str = "factory-build";

    struct Workspace {
        root: tempfile::TempDir,
        gateway: Vec<(String, String)>,
    }

    impl Workspace {
        fn new() -> Option<Self> {
            if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
                eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
                return None;
            }
            let gateway = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"]
                .map(|name| {
                    let value = std::env::var(name).unwrap_or_default();
                    assert!(
                        !value.is_empty(),
                        "{name} must be set for the contract test"
                    );
                    (name.to_owned(), value)
                })
                .to_vec();
            let version = Command::new("claude")
                .arg("--version")
                .output()
                .expect("`claude` is on PATH");
            eprintln!(
                "claude --version: {}",
                String::from_utf8_lossy(&version.stdout).trim()
            );
            let root = tempfile::tempdir().unwrap();
            let workspace = Workspace { root, gateway };
            for folder in [workspace.home(), workspace.dir(), workspace.checkout()] {
                std::fs::create_dir_all(folder).unwrap();
            }
            std::fs::write(
                workspace.claude_json(),
                r#"{"hasCompletedOnboarding":true}"#,
            )
            .unwrap();
            Some(workspace)
        }

        fn base(&self) -> PathBuf {
            self.root.path().canonicalize().unwrap()
        }

        fn home(&self) -> PathBuf {
            self.base().join("home")
        }

        fn claude_json(&self) -> PathBuf {
            self.home().join(".claude.json")
        }

        fn dir(&self) -> PathBuf {
            self.base().join("session")
        }

        fn skills(&self) -> PathBuf {
            self.dir().join("skills")
        }

        fn checkout(&self) -> PathBuf {
            self.base().join("checkout")
        }

        fn hub(&self) -> PathBuf {
            let hub = self.base().join("hub");
            let folder = hub.join(SKILL);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("SKILL.md"),
                format!(
                    "---\nname: {SKILL}\ndescription: Foundry's Vims contract probe. Use it only \
                     when someone types /{SKILL}.\n---\n\nReply with ran-{SKILL} and the marker \
                     {MARKER}, and nothing else.\n"
                ),
            )
            .unwrap();
            hub
        }

        fn run(&self, exec: &Exec) -> Output {
            let mut command = Command::new(&exec.argv[0]);
            command
                .args(&exec.argv[1..])
                .current_dir(exec.cwd.as_deref().map_or(self.base(), PathBuf::from))
                .env("HOME", self.home())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("CLAUDE") {
                    command.env_remove(name);
                }
            }
            for (name, value) in &self.gateway {
                command.env(name, value);
            }
            let mut child = command.spawn().unwrap();
            child.stdin.take().unwrap().write_all(&exec.stdin).unwrap();
            child.wait_with_output().unwrap()
        }

        fn unpack(&self) {
            let listing = foundryd::skills::hub::list(&self.hub()).expect("the hub lists");
            let shown_as = self.skills().display().to_string();
            let tar =
                foundryd::lessons::vims_tar(&listing, "", &SharedSettings::default(), &shown_as)
                    .unwrap_or_else(|refusal| panic!("the tar was refused: {}", refusal.says("")));
            assert_eq!(tar.skills, [SKILL], "left out: {:?}", tar.left_out);
            let out = self.run(&foundryd::factory::vims::skills::vims_exec(
                &shown_as, "contract", tar.tar,
            ));
            assert!(out.status.success(), "the unpack failed: {out:?}");
            assert!(
                self.skills()
                    .join(".claude/skills")
                    .join(SKILL)
                    .join("SKILL.md")
                    .is_file(),
                "the unpack holds no {SKILL}"
            );
        }

        fn trusted(&self, folder: &Path) -> bool {
            let json: Value =
                serde_json::from_str(&std::fs::read_to_string(self.claude_json()).unwrap())
                    .unwrap();
            json["projects"][folder.display().to_string()]["hasTrustDialogAccepted"] == true
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let Ok(pid) = std::fs::read_to_string(self.dir().join("turn-1/pid")) else {
                return;
            };
            if let Ok(pid) = pid.trim().parse::<i32>() {
                let group = nix::unistd::Pid::from_raw(pid);
                let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
            }
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_headless_vims_turn_loads_factory_build_from_a_fresh_unpack_with_no_trust_prompt() {
        let Some(workspace) = Workspace::new() else {
            return;
        };
        workspace.unpack();
        let exec = turns::launch_exec(
            &workspace.dir().display().to_string(),
            1,
            &workspace.checkout().display().to_string(),
            &model(),
            EFFORT,
            None,
            &format!("/{SKILL}"),
        );
        let out = workspace.run(&exec);
        assert!(out.status.success(), "turn 1 did not launch: {out:?}");
        let turn = workspace.dir().join("turn-1");
        assert!(turn.join("hub").exists(), "turn 1 wrote no hub marker");
        assert!(
            !turn.join("plugin").exists(),
            "turn 1 wrote a plugin marker"
        );
        assert!(
            workspace.trusted(&workspace.skills()),
            "the skills folder is not marked trusted in {}",
            workspace.claude_json().display()
        );
        let until = Instant::now() + TURN;
        let result = loop {
            if let Ok(text) = std::fs::read_to_string(turn.join("result.json")) {
                break text;
            }
            assert!(
                Instant::now() < until,
                "turn 1 published no result within {TURN:?}: {}",
                std::fs::read_to_string(turn.join("err")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_secs(1));
        };
        let result: Value = serde_json::from_str(&result).unwrap();
        let reply = result["result"].as_str().unwrap_or_default();
        eprintln!("headless reply: {reply}");
        assert!(
            reply.contains(MARKER),
            "the turn did not run {SKILL}: {result}"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn the_relays_interactive_start_loads_factory_build_from_a_fresh_unpack_with_no_trust_prompt() {
        let Some(workspace) = Workspace::new() else {
            return;
        };
        workspace.unpack();
        claude::mark_trusted(&workspace.claude_json(), &workspace.skills()).unwrap();
        claude::mark_trusted(&workspace.claude_json(), &workspace.checkout()).unwrap();
        let settings = workspace.dir().join("hooks.json");
        std::fs::write(
            &settings,
            claude::factory_settings_around("true", None).to_string(),
        )
        .unwrap();
        let skills = workspace.skills().display().to_string();
        let mut argv: Vec<OsString> = vec!["env".into()];
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("CLAUDE") {
                argv.extend(["-u".into(), name]);
            }
        }
        argv.push(format!("HOME={}", workspace.home().display()).into());
        argv.extend(
            [
                "claude",
                "--settings",
                &settings.display().to_string(),
                "--model",
                &model(),
            ]
            .map(OsString::from),
        );
        argv.extend(claude::factory_args(EFFORT).into_iter().map(OsString::from));
        argv.extend(
            [
                "--add-dir".to_owned(),
                skills.clone(),
                "--append-system-prompt".to_owned(),
                foundryd::lessons::lessons_prompt(Path::new(&skills)),
            ]
            .map(OsString::from),
        );
        let session = Session::spawned(&argv, &workspace.checkout(), &workspace.gateway);
        session.quiet();
        assert!(
            !shows_trust_prompt(&session.screen()),
            "Claude Code showed the trust prompt:\n{}",
            session.tail()
        );
        session.prompt(&format!("/{SKILL}"));
        let until = Instant::now() + TURN;
        while !shows(&session.screen(), MARKER) {
            assert!(
                Instant::now() < until,
                "the session did not run {SKILL} within {TURN:?}:\n{}",
                session.tail()
            );
            std::thread::sleep(Duration::from_secs(1));
        }
        eprintln!("relay screen:\n{}", session.tail());
        assert!(
            !shows_trust_prompt(&session.screen()),
            "Claude Code showed the trust prompt:\n{}",
            session.tail()
        );
    }
}

mod council_review_seats {
    use foundry_proto::settings::CouncilLens;
    use foundryd::factory::council::{
        self, BodyParts, COUNCIL_BODY_PATH, COUNCIL_PATCH_PATH, Ids, SEAT_LINE,
    };
    use foundryd::sessions::factory::CouncilStart;

    use super::*;

    const SEATS_TURN: Duration = Duration::from_secs(600);
    const SOURCE: &str = "pub fn half(n: u32) -> u32 {\n    n / 2\n}\n";
    const PATCH: &str = "diff --git a/src/half.rs b/src/half.rs\nindex 1111111..2222222 100644\n--- a/src/half.rs\n+++ b/src/half.rs\n@@ -1,3 +1,3 @@\n pub fn half(n: u32) -> u32 {\n-    n / 2\n+    n >> 1\n }\n";

    fn on() -> bool {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() == Ok("1") {
            return true;
        }
        eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        false
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn three_real_seats_review_one_small_pull_request_and_each_ends_with_a_verdict_block() {
        if !on() {
            return;
        }
        let h = Harness::start(&[], &[("src/half.rs", SOURCE)]).await;
        std::fs::create_dir_all(h.worktree.join(".factory")).unwrap();
        std::fs::write(h.worktree.join(COUNCIL_PATCH_PATH), PATCH).unwrap();
        std::fs::write(
            h.worktree.join(COUNCIL_BODY_PATH),
            council::council_body(&BodyParts {
                issue_body: "Halve with a shift, not a division, and change nothing else.",
                title: "perf: half shifts right",
                pull_request_body: "Closes #1",
                notes: None,
                findings: &[],
            }),
        )
        .unwrap();
        let from = h.posted.len();
        let workspace = WorkspaceId::random();
        let project = ProjectId::random();
        let mut seats = Vec::new();
        for lens in CouncilLens::ALL {
            let id = h
                .sessions
                .start_council_session(
                    workspace,
                    &h.worktree,
                    CouncilStart {
                        provider: foundry_proto::factory::Provider::Claude,
                        project,
                        lens: Some(lens),
                        label: lens.as_str().into(),
                        model: model(),
                        effort: EFFORT.into(),
                        account: None,
                        added: None,
                    },
                    Message::new(SEAT_LINE.into(), council::brief(lens, 3)),
                )
                .await
                .unwrap_or_else(|error| panic!("the {lens:?} seat did not start: {error}"));
            seats.push((lens, id));
        }
        let until = Instant::now() + SEATS_TURN;
        let replies = loop {
            let mut replies: BTreeMap<String, String> = BTreeMap::new();
            for hook in &h.posted.all()[from..] {
                if hook["hook_event_name"] == "Stop" {
                    let session = hook["session_id"].as_str().unwrap_or_default().to_owned();
                    let reply = hook["last_assistant_message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    replies.entry(session).or_insert(reply);
                }
            }
            if replies.len() == seats.len() {
                break replies;
            }
            assert!(
                Instant::now() < until,
                "{} of {} seats answered within {SEATS_TURN:?}; hooks since: {:?}",
                replies.len(),
                seats.len(),
                names(&h.posted.all()[from..])
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        report(&h.posted.all()[from..]);
        for (_, id) in &seats {
            assert_eq!(
                h.sessions.seat_reads_refused(*id),
                0,
                "seat {id} tried to read outside its workspace"
            );
        }
        for (_, id) in &seats {
            h.sessions.end_factory_session(*id).await.unwrap();
        }
        for reply in replies.values() {
            eprintln!("seat reply:\n{reply}\n");
            let verdict = council::parse(reply, &Ids::of(&[], &[])).unwrap_or_else(|no| {
                panic!("a seat gave no valid verdict block ({no:?}):\n{reply}")
            });
            eprintln!("verdict: {verdict:?}");
        }
        assert_eq!(
            std::fs::read_to_string(h.worktree.join("src/half.rs")).unwrap(),
            SOURCE,
            "a seat changed the worktree"
        );
    }
}

mod director_thread {
    use foundryd::sessions::factory::ArbiterStart;

    use super::*;

    fn transcript_path(hook: &Value) -> String {
        let path = hook["transcript_path"].as_str().unwrap_or_default();
        assert!(!path.is_empty(), "a hook with no transcript_path: {hook}");
        path.to_owned()
    }

    async fn type_line(h: &Harness, terminal: TerminalId, line: &str) {
        h.terminals
            .input(terminal, Bytes::copy_from_slice(line.as_bytes()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        h.terminals
            .input(terminal, Bytes::from_static(b"\r"))
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    async fn a_director_sessions_hooks_carry_transcript_path_and_the_newest_is_kept_after_clear() {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return;
        }
        let h = Harness::start(&[], &[]).await;
        let id = h
            .sessions
            .start_director_session(
                WorkspaceId::random(),
                &h.worktree,
                ArbiterStart {
                    project: ProjectId::random(),
                    effort: EFFORT.into(),
                },
                Message::new(FIRST_LINE.into(), "Reply with the one word ready.".into()),
            )
            .await
            .unwrap_or_else(|error| panic!("the Director session did not start: {error}"));
        let terminal = terminal_of(&h.store, h.me, id);

        let submitted = h.posted.arrived(0, "UserPromptSubmit", STARTUP).await;
        let stopped = h.posted.arrived(submitted, "Stop", TURN).await;
        let before = h.posted.all()[..=stopped].to_vec();
        for hook in &before {
            eprintln!("{} {}", hook["hook_event_name"], transcript_path(hook));
        }
        let first = transcript_path(&before[stopped]);
        assert_eq!(h.sessions.transcript(id).as_deref(), Some(first.as_str()));
        assert!(Path::new(&first).exists(), "{first} is not on disk");

        let from = h.posted.len();
        type_line(&h, terminal, "/clear").await;
        let ended = h.posted.arrived(from, "SessionEnd", TURN).await;
        assert_eq!(h.posted.all()[ended]["reason"], "clear");
        let cleared = h.posted.arrived(ended, "SessionStart", TURN).await;
        assert_eq!(h.posted.all()[cleared]["source"], "clear");
        type_line(&h, terminal, "Reply with the one word again.").await;
        let submitted = h.posted.arrived(cleared, "UserPromptSubmit", TURN).await;
        let stopped = h.posted.arrived(submitted, "Stop", TURN).await;
        let after = h.posted.all()[from..=stopped].to_vec();
        for hook in &after {
            eprintln!("{} {}", hook["hook_event_name"], transcript_path(hook));
        }
        let newest = transcript_path(&after[stopped - from]);
        assert_eq!(transcript_path(&after[cleared - from]), newest);
        assert_ne!(newest, first, "/clear kept the transcript");
        assert_eq!(h.sessions.transcript(id).as_deref(), Some(newest.as_str()));
        assert!(Path::new(&newest).exists(), "{newest} is not on disk");

        h.sessions.end_factory_session(id).await.unwrap();
    }
}

mod provider_keys {
    use super::optional_gateway::contract;
    use super::*;

    const API_KEY: &str = "FOUNDRY_CONTRACT_API_KEY";
    const SPENT_KEY: &str = "FOUNDRY_CONTRACT_SPENT_KEY";
    const QUESTION: &str = "Do you want to use this API key";
    const YES: [&[u8]; 2] = [b"\x1b[A", b"\r"];
    const NOT_INHERITED: [&str; 4] = [
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        API_KEY,
        SPENT_KEY,
    ];
    const SHORTEST_PART: usize = 8;
    const REMOVED: &str = "<removed>";

    fn given(name: &str, value: Option<OsString>) -> Result<String, String> {
        value
            .and_then(|value| value.into_string().ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{name} is not set: this test needs a key in it"))
    }

    fn key(name: &str) -> String {
        given(name, std::env::var_os(name)).unwrap_or_else(|missing| panic!("{missing}"))
    }

    fn without_key(text: &str, key: &str) -> String {
        let (text, key): (Vec<char>, Vec<char>) = (text.chars().collect(), key.chars().collect());
        let shortest = SHORTEST_PART.min(key.len());
        let mut out = String::new();
        let mut at = 0;
        while at < text.len() {
            let part = (0..key.len())
                .map(|from| {
                    key[from..]
                        .iter()
                        .zip(&text[at..])
                        .take_while(|(a, b)| a == b)
                        .count()
                })
                .max()
                .unwrap_or(0);
            if part > 0 && part >= shortest {
                out.push_str(REMOVED);
                at += part;
            } else {
                out.push(text[at]);
                at += 1;
            }
        }
        out
    }

    #[derive(Debug, PartialEq)]
    enum Opened {
        Asked,
        Started,
    }

    struct KeyFolder {
        runtime: tokio::runtime::Runtime,
        data: tempfile::TempDir,
        config: PathBuf,
        key: String,
    }

    struct KeySession<'a> {
        folder: &'a KeyFolder,
        posted: Posted,
        session: Session,
        _worktree: tempfile::TempDir,
    }

    impl KeyFolder {
        fn new(key: String) -> Self {
            let data = tempfile::tempdir().unwrap();
            let config = data.path().join("account");
            std::fs::create_dir(&config).unwrap();
            std::fs::write(
                config.join(".claude.json"),
                r#"{"hasCompletedOnboarding":true}"#,
            )
            .unwrap();
            Self {
                runtime: tokio::runtime::Runtime::new().unwrap(),
                data,
                config,
                key,
            }
        }

        fn open(&self, name: &str) -> KeySession<'_> {
            let token = format!("{}", uuid::Uuid::new_v4().simple());
            let posted = Posted::default();
            let port = self.runtime.block_on(posted.serve(token.clone()));
            let worktree = tempfile::tempdir().unwrap();
            let folder = worktree.path().canonicalize().unwrap();
            let curl = self.data.path().join(format!("{name}.curl"));
            let settings = self.data.path().join(format!("{name}.json"));
            let url = format!("http://127.0.0.1:{port}/hooks/contract");
            claude::write_curl_config(&curl, &url, &token).unwrap();
            claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();
            claude::mark_trusted(&self.config.join(".claude.json"), &folder).unwrap();
            let environment = [
                (
                    "CLAUDE_CONFIG_DIR",
                    self.config.to_string_lossy().into_owned(),
                ),
                ("ANTHROPIC_API_KEY", self.key.clone()),
                ("CLAUDE_CODE_MAX_RETRIES", "0".to_owned()),
            ]
            .map(|(name, value)| (name.to_owned(), value));
            KeySession {
                folder: self,
                posted,
                session: Session::start_without(&folder, &settings, &environment, &NOT_INHERITED),
                _worktree: worktree,
            }
        }
    }

    impl KeySession<'_> {
        fn printable(&self, text: &str) -> String {
            without_key(text, &self.folder.key)
        }

        fn fail(&self, what: &str) -> ! {
            panic!(
                "{what}; hooks: {:?}\nscreen:\n{}",
                names(&self.posted.all()),
                self.printable(&self.session.tail())
            )
        }

        fn opened(&self) -> Opened {
            let until = Instant::now() + STARTUP;
            loop {
                if shows(&self.session.screen(), QUESTION) {
                    return Opened::Asked;
                }
                if self.posted.find(0, "SessionStart").is_some() {
                    return Opened::Started;
                }
                if Instant::now() >= until {
                    self.fail("neither the question about the key nor SessionStart came");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        fn approve(&self) {
            for keys in YES {
                self.session.answer(keys);
            }
            let until = Instant::now() + STARTUP;
            while self.posted.find(0, "SessionStart").is_none() {
                if Instant::now() >= until {
                    self.fail("no SessionStart after the key was approved");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            self.session.quiet();
        }

        fn turn(&self) -> Value {
            let from = self.posted.len();
            self.session.prompt("Say the word ready. Do nothing else.");
            let until = Instant::now() + TURN;
            loop {
                let ended = ["Stop", "StopFailure"]
                    .into_iter()
                    .find_map(|name| self.posted.find(from, name));
                if let Some(at) = ended {
                    let payload = self.posted.all()[at].clone();
                    eprintln!("{}", self.printable(&payload.to_string()));
                    return payload;
                }
                if Instant::now() >= until {
                    self.fail("the turn ended with neither Stop nor StopFailure");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1, FOUNDRY_CONTRACT_API_KEY and --ignored"]
    fn a_key_approved_once_in_a_config_folder_is_not_asked_about_again_there() {
        if !contract() {
            return;
        }
        let folder = KeyFolder::new(key(API_KEY));
        let first = folder.open("first");
        assert_eq!(
            first.opened(),
            Opened::Asked,
            "a new config folder did not ask about the key, so this run proves nothing"
        );
        first.approve();
        drop(first);

        let second = folder.open("second");
        if second.opened() == Opened::Asked {
            second.fail("the approved key was asked about again");
        }
        let ended = second.turn();
        if shows(&second.session.screen(), QUESTION) {
            second.fail("the approved key was asked about again after the session started");
        }
        if ended["hook_event_name"] != "Stop" {
            second.fail("the approved key did not pay for a turn");
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1, FOUNDRY_CONTRACT_SPENT_KEY and --ignored"]
    fn a_key_at_its_spending_limit_returns_billing_error_or_rate_limit() {
        if !contract() {
            return;
        }
        let folder = KeyFolder::new(key(SPENT_KEY));
        let session = folder.open("spent");
        if session.opened() == Opened::Asked {
            session.approve();
        }
        let ended = session.turn();
        if ended["hook_event_name"] != "StopFailure" {
            session.fail("the turn completed, so the key is not at its spending limit");
        }
        let error = ended["error"].as_str().unwrap_or("(none)");
        eprintln!("a key at its spending limit returns: {error}");
        if !["billing_error", "rate_limit"].contains(&error) {
            session.fail(&format!(
                "the error is {error}, not billing_error or rate_limit"
            ));
        }
    }

    #[test]
    fn a_missing_key_is_named_and_never_shown() {
        let missing = Err(format!(
            "{SPENT_KEY} is not set: this test needs a key in it"
        ));
        assert_eq!(given(SPENT_KEY, None), missing);
        assert_eq!(given(SPENT_KEY, Some("  ".into())), missing);
        assert_eq!(given(SPENT_KEY, Some("k-1\n".into())), Ok("k-1".into()));
    }

    #[test]
    fn a_key_and_the_part_of_it_the_question_shows_are_not_printed() {
        let key = "sk-ant-api03-0123456789abcdefghijklmnop";
        assert_eq!(
            without_key(&format!("a {key} b"), key),
            format!("a {REMOVED} b")
        );
        assert_eq!(
            without_key("ANTHROPIC_API_KEY: sk-ant-...6789abcdefghijklmnop?", key),
            format!("ANTHROPIC_API_KEY: sk-ant-...{REMOVED}?")
        );
        assert_eq!(
            without_key("API error 400: abc 0123", key),
            "API error 400: abc 0123"
        );
        assert_eq!(without_key("short k-1", "k-1"), format!("short {REMOVED}"));
        assert_eq!(without_key("no key", ""), "no key");
    }
}

mod director_conversation {
    use super::*;

    const THRESHOLD: u64 = 100_000;
    const FILES: usize = 8;
    const LINES: usize = 1100;
    const READING: Duration = Duration::from_secs(300);
    const COMPACTING: Duration = Duration::from_secs(240);

    fn contract() -> bool {
        let on = std::env::var("FOUNDRY_CONTRACT").as_deref() == Ok("1");
        if !on {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
        }
        on
    }

    struct Conversation {
        session: Session,
        posted: Posted,
        _runtime: tokio::runtime::Runtime,
        _data: tempfile::TempDir,
        _folder: tempfile::TempDir,
        _config: tempfile::TempDir,
    }

    impl Conversation {
        fn start(files: &[(String, String)], env: &[(&str, &str)], added: &[&str]) -> Self {
            let config = tempfile::tempdir().unwrap();
            let mut vars = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"]
                .map(|name| {
                    let value = std::env::var(name).unwrap_or_default();
                    assert!(
                        !value.is_empty(),
                        "{name} must be set for the contract test"
                    );
                    (name.to_owned(), value)
                })
                .to_vec();
            vars.push((
                "CLAUDE_CONFIG_DIR".to_owned(),
                config.path().display().to_string(),
            ));
            vars.extend(
                env.iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
            );
            let claude_json = config.path().join(".claude.json");
            std::fs::write(&claude_json, r#"{"hasCompletedOnboarding":true}"#).unwrap();

            let runtime = tokio::runtime::Runtime::new().unwrap();
            let token = uuid::Uuid::new_v4().simple().to_string();
            let posted = Posted::default();
            let port = runtime.block_on(posted.serve(token.clone()));
            let data = tempfile::tempdir().unwrap();
            let curl = data.path().join("sessions").join("contract.curl");
            let settings = data.path().join("sessions").join("contract.json");
            let url = format!("http://127.0.0.1:{port}/hooks/contract");
            claude::write_curl_config(&curl, &url, &token).unwrap();
            claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();

            let folder = tempfile::tempdir().unwrap();
            let place = folder.path().canonicalize().unwrap();
            for (name, text) in files {
                std::fs::write(place.join(name), text).unwrap();
            }
            claude::mark_trusted(&claude_json, &place).unwrap();
            let mut args = vec!["--strict-mcp-config", "--tools", "Read,Grep,Glob"];
            args.extend(added);
            let session = Session::launch(&place, &settings, &vars, &[], &args);
            let this = Self {
                session,
                posted,
                _runtime: runtime,
                _data: data,
                _folder: folder,
                _config: config,
            };
            assert!(
                this.within(0, "SessionStart", STARTUP).is_some(),
                "no SessionStart within {STARTUP:?}:\n{}",
                this.session.tail()
            );
            this
        }

        fn within(&self, from: usize, name: &str, within: Duration) -> Option<usize> {
            let run = Run {
                posted: &self.posted,
                session: &self.session,
            };
            run.within(from, name, within)
        }

        fn turn(&self, text: &str, within: Duration) -> Vec<Value> {
            let from = self.posted.len();
            self.session.prompt(text);
            let Some(stopped) = self.within(from, "Stop", within) else {
                panic!("no Stop within {within:?}:\n{}", self.session.tail());
            };
            let stop = self.posted.all()[stopped].clone();
            let (path, last) = (transcript(&stop), stop["last_assistant_message"].clone());
            let last = last.as_str().expect("Stop has last_assistant_message");
            let until = Instant::now() + Duration::from_secs(20);
            while last_assistant_text(&path).as_deref() != Some(last) {
                assert!(
                    Instant::now() < until,
                    "the transcript does not hold the turn"
                );
                std::thread::sleep(Duration::from_millis(200));
            }
            entries(&path)
        }

        fn compacted_by_hand(&self, path: &Path) -> bool {
            self.session.prompt("/compact");
            let until = Instant::now() + COMPACTING;
            while Instant::now() < until {
                if boundaries(&entries(path)) > 0 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            false
        }

        fn transcript(&self) -> PathBuf {
            let hooks = self.posted.all();
            transcript(hooks.last().expect("a hook arrived"))
        }
    }

    fn transcript(hook: &Value) -> PathBuf {
        PathBuf::from(
            hook["transcript_path"]
                .as_str()
                .expect("a hook has transcript_path"),
        )
    }

    fn entries(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn boundaries(entries: &[Value]) -> usize {
        entries
            .iter()
            .filter(|entry| entry["type"] == "system" && entry["subtype"] == "compact_boundary")
            .count()
    }

    fn sizes(entries: &[Value]) -> Vec<u64> {
        entries
            .iter()
            .filter(|entry| entry["type"] == "assistant" && entry["isSidechain"] != true)
            .map(|entry| {
                [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                    "output_tokens",
                ]
                .iter()
                .map(|name| {
                    entry["message"]["usage"][*name]
                        .as_u64()
                        .unwrap_or_else(|| panic!("usage has no {name}: {}", entry["message"]))
                })
                .sum()
            })
            .collect()
    }

    fn long_files() -> Vec<(String, String)> {
        (0..FILES)
            .map(|file| {
                let text = (0..LINES)
                    .map(|line| format!("Shelf {file}, row {line}: a box of plain paper.\n"))
                    .collect();
                (format!("part-{file}.txt"), text)
            })
            .collect()
    }

    fn read_past_the_threshold(env: &[(&str, &str)]) -> (Conversation, Vec<Value>) {
        let files = long_files();
        let limit = THRESHOLD.to_string();
        let conversation = Conversation::start(&files, env, &["--autocompact", &limit]);
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        conversation.turn(
            &format!(
                "Read these files whole, each with one Read call and all the calls in one \
                 message: {}. Then reply with the word done and nothing else.",
                names.join(", ")
            ),
            READING,
        );
        let entries = conversation.turn("Reply with the word again and nothing else.", READING);
        (conversation, entries)
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_transcripts_usage_has_the_four_counts_a_directors_size_is_read_from() {
        if !contract() {
            return;
        }
        let conversation = Conversation::start(&[], &[(claude::NO_AUTO_COMPACT_VAR, "1")], &[]);
        let first = sizes(&conversation.turn("Reply with the word one and nothing else.", TURN));
        let second = sizes(&conversation.turn("Reply with the word two and nothing else.", TURN));
        eprintln!("sizes after each turn: {first:?}, {second:?}");
        let (first, second) = (first.last().unwrap(), second.last().unwrap());
        assert!(
            *first > 1000,
            "the size leaves out the system prompt: {first}"
        );
        assert!(
            second > first,
            "a longer conversation is not larger: {first}, then {second}"
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn disable_auto_compact_stops_claude_codes_own_summary_and_not_a_typed_one() {
        if !contract() {
            return;
        }
        let (left_alone, held) = std::thread::scope(|scope| {
            let left_alone = scope.spawn(|| read_past_the_threshold(&[]).1);
            let held =
                scope.spawn(|| read_past_the_threshold(&[(claude::NO_AUTO_COMPACT_VAR, "1")]));
            (left_alone.join().unwrap(), held.join().unwrap())
        });
        let (conversation, held) = held;
        eprintln!(
            "without the variable: sizes {:?}, {} boundaries",
            sizes(&left_alone),
            boundaries(&left_alone)
        );
        eprintln!(
            "with the variable: sizes {:?}, {} boundaries",
            sizes(&held),
            boundaries(&held)
        );
        assert!(
            boundaries(&left_alone) > 0,
            "Claude Code did not summarise without the variable, so the check below shows nothing"
        );
        assert!(
            sizes(&held).last().unwrap() > &THRESHOLD,
            "the session never passed the threshold"
        );
        assert_eq!(boundaries(&held), 0, "the variable did not stop a summary");
        assert!(
            conversation.compacted_by_hand(&conversation.transcript()),
            "/compact wrote no compact_boundary:\n{}",
            conversation.session.tail()
        );
    }
}

mod first_run_setup {
    use super::*;

    #[test]
    #[ignore = "starts Claude Code, with no model call: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_config_folder_claude_code_never_ran_in_opens_once_only_mark_trusted_has_written_it() {
        if !optional_gateway::contract() {
            return;
        }
        let version = Command::new("claude")
            .arg("--version")
            .output()
            .expect("`claude` is on PATH");
        eprintln!(
            "claude --version: {}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
        let home = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve(token.clone()));
        let curl = data.path().join("contract.curl");
        let settings = data.path().join("contract.json");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        claude::write_curl_config(&curl, &url, &token).unwrap();
        claude::write_settings(&settings, &claude::settings_json(&curl)).unwrap();

        claude::mark_trusted(&config.path().join(".claude.json"), &folder).unwrap();

        let vars = [
            ("HOME", home.path().display().to_string()),
            ("CLAUDE_CONFIG_DIR", config.path().display().to_string()),
            ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9".to_owned()),
            ("ANTHROPIC_AUTH_TOKEN", "no-such-token".to_owned()),
        ]
        .map(|(name, value)| (name.to_owned(), value));
        let session = Session::start_without(&folder, &settings, &vars, &["ANTHROPIC_API_KEY"]);
        let run = Run {
            posted: &posted,
            session: &session,
        };
        assert!(
            run.within(0, "SessionStart", STARTUP).is_some(),
            "no SessionStart within {STARTUP:?}:\n{}",
            session.tail()
        );
    }
}

mod readable_steps {
    use foundryd::secrets::FileSecrets;
    use foundryd::sessions::brief::{Brief, Known, StepOutcome};

    use super::*;

    struct Session {
        posted: Posted,
        session: super::Session,
        folder: PathBuf,
        _runtime: tokio::runtime::Runtime,
        _kept: [tempfile::TempDir; 3],
    }

    fn started() -> Option<Session> {
        if std::env::var("FOUNDRY_CONTRACT").as_deref() != Ok("1") {
            eprintln!("claude_contract: skipped, FOUNDRY_CONTRACT is not 1");
            return None;
        }
        let version = Command::new("claude")
            .arg("--version")
            .output()
            .expect("`claude` is on PATH");
        eprintln!(
            "claude --version: {}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
        let config = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let worked = tempfile::tempdir().unwrap();
        let folder = worked.path().canonicalize().unwrap();
        let mut vars = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"]
            .map(|name| {
                let value = std::env::var(name).unwrap_or_default();
                assert!(
                    !value.is_empty(),
                    "{name} must be set for the contract test"
                );
                (name.to_owned(), value)
            })
            .to_vec();
        vars.push((
            "CLAUDE_CONFIG_DIR".to_owned(),
            config.path().display().to_string(),
        ));

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let posted = Posted::default();
        let port = runtime.block_on(posted.serve(token.clone()));
        let curl = data.path().join("contract.curl");
        let settings = data.path().join("contract.json");
        let url = format!("http://127.0.0.1:{port}/hooks/contract");
        claude::write_curl_config(&curl, &url, &token).unwrap();
        let mut registered = claude::settings_json(&curl);
        registered["permissions"] = serde_json::json!({"allow": ["Bash"]});
        claude::write_settings(&settings, &registered).unwrap();
        claude::mark_trusted(&config.path().join(".claude.json"), &folder).unwrap();
        let session = super::Session::start(&folder, &settings, &vars);
        let started = Session {
            posted,
            session,
            folder,
            _runtime: runtime,
            _kept: [config, data, worked],
        };
        started.run().wait_for(0, "SessionStart", STARTUP);
        Some(started)
    }

    impl Session {
        fn run(&self) -> Run<'_> {
            Run {
                posted: &self.posted,
                session: &self.session,
            }
        }

        fn brief(&self, from: usize) -> Brief {
            let empty = FileSecrets::new(self.folder.join("no-secrets.json"));
            let mut brief = Brief::default();
            for (at, payload) in self.posted.all()[from..].iter().enumerate() {
                let known = Known::read(Vec::new(), Some(&empty));
                brief.note(
                    foundry_proto::factory::Provider::Claude,
                    payload,
                    &known,
                    at as u64,
                );
            }
            brief
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn of_two_commands_asked_for_together_only_the_one_that_fails_is_marked() {
        let Some(s) = started() else { return };
        std::fs::write(s.folder.join("good.sh"), "sleep 2\necho good\n").unwrap();
        std::fs::write(
            s.folder.join("bad.sh"),
            "head -c 10000 /dev/zero | tr '\\0' x >&2\necho 'the end' >&2\nexit 3\n",
        )
        .unwrap();
        let mark = s.posted.len();
        s.session.prompt(
            "In one message, make two Bash tool calls in parallel: `sh good.sh` and `sh bad.sh`. \
             Do not retry either and do nothing else.",
        );
        s.run().wait_for(mark, "Stop", TURN);
        s.run().report("two commands asked for together", mark);

        let hooks = s.posted.all()[mark..].to_vec();
        let of = |name: &str| -> Vec<Value> {
            hooks
                .iter()
                .filter(|p| p["hook_event_name"] == name)
                .cloned()
                .collect()
        };
        assert_eq!(of("PreToolUse").len(), 2, "{hooks:?}");
        assert_eq!(of("PostToolUse").len(), 1, "{hooks:?}");
        let failures = of("PostToolUseFailure");
        assert_eq!(failures.len(), 1, "{hooks:?}");
        let began = of("PreToolUse")
            .into_iter()
            .find(|p| p["tool_input"]["command"] == "sh bad.sh")
            .expect("bad.sh ran");
        assert_eq!(failures[0]["tool_use_id"], began["tool_use_id"]);
        assert!(began["tool_use_id"].is_string(), "{began}");

        let brief = s.brief(mark);
        for step in brief.trail.iter().filter(|step| step.tool.is_some()) {
            if step.text.contains("bad.sh") {
                assert_eq!(step.outcome, Some(StepOutcome::Failed), "{}", step.text);
                assert_eq!(step.code, Some(3));
                let error = step.error.as_deref().unwrap();
                assert_eq!(error.chars().count(), 1_000);
                assert!(error.ends_with("the end"), "{error}");
            } else {
                assert_eq!(step.outcome, None, "{}", step.text);
            }
        }
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn esc_during_a_command_shows_which_hooks_arrive() {
        let Some(s) = started() else { return };
        let mark = s.posted.len();
        s.session.prompt(
            "Run the shell command `ping -c 60 127.0.0.1 > ping.txt` with your Bash tool, in the \
             foreground. Do nothing else.",
        );
        let until = Instant::now() + TURN;
        while !s.folder.join("ping.txt").exists() {
            assert!(
                Instant::now() < until,
                "the command did not start:\n{}",
                s.session.tail()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(2));
        let seen = s.session.screen().len();
        s.session.send(b"\x1b");
        s.run().watch();
        s.run().report("a command interrupted with Esc", mark);
        assert!(
            shows(&s.session.screen()[seen..], "Interrupted"),
            "Esc did not interrupt the command:\n{}",
            s.session.tail()
        );
        let failure = s.posted.all()[mark..]
            .iter()
            .find(|p| p["hook_event_name"] == "PostToolUseFailure")
            .cloned();
        let brief = s.brief(mark);
        let step = brief.trail.iter().find(|step| step.tool.is_some()).unwrap();
        match failure {
            Some(failure) => {
                eprintln!(
                    "PostToolUseFailure arrived: is_interrupt {}",
                    failure["is_interrupt"]
                );
                assert_eq!(failure["is_interrupt"], true, "{failure}");
                assert_eq!(step.outcome, Some(StepOutcome::Stopped));
            }
            None => {
                eprintln!("no PostToolUseFailure arrived");
                assert_eq!(step.outcome, None);
            }
        }
    }
}
