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
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::AnyRecord;
use foundry_proto::state::SessionState;
use foundryd::factory::messages::Message;
use foundryd::secrets::{Edit, GITHUB_PREFIX, Secrets, SecretsError};
use foundryd::sessions::factory::{BODY_PATH, FactoryStart};
use foundryd::sessions::state::{Event, Hook, next_state};
use foundryd::sessions::{Config, Sessions, claude};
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

const ONLY_ON_A_FAILED_TURN: &[&str] = &["StopFailure"];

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

    // Each hook `sessions` registers, but `ONLY_ON_A_FAILED_TURN`, arrived and is read as one.
    let hooks = posted.all();
    for name in registered["hooks"].as_object().unwrap().keys() {
        if ONLY_ON_A_FAILED_TURN.contains(&name.as_str()) {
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
            project: ProjectId::random(),
            login: LOGIN.into(),
            model: model(),
            effort: EFFORT.into(),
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
            claude: claude_command,
            claude_json,
            hook_port: port,
            gateway_url: Some(base_url),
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
        let pty = Pty::open(120, 40).unwrap();
        let child = pty.spawn(&argv, folder, gateway).unwrap();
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
async fn a_long_skill_prompt_loads_the_skill_and_its_body_is_read_unasked() {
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

    let h = Harness::start(
        &["--permission-mode", "default"],
        &[(".claude/skills/x/SKILL.md", &skill)],
    )
    .await;
    let (sessions, terminals, posted) = (&h.sessions, &h.terminals, &h.posted);
    eprintln!("permission mode: default");

    let id = sessions
        .start_with(WorkspaceId::random(), &h.worktree, &model(), Some(&prompt))
        .await
        .unwrap_or_else(|error| panic!("the start failed: {error}"));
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
    const PERMISSION_DEFAULT: &[&str] = &["--permission-mode", "default"];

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
        Plain(String),
        Factory(String),
        Watching(String),
    }

    struct Ran {
        reply: String,
        listing: Option<String>,
        screen: String,
        turn: Vec<Value>,
        folder: PathBuf,
        transcript: PathBuf,
    }

    async fn begin(h: &Harness, start: &Start) -> SessionId {
        let workspace = WorkspaceId::random();
        let result = match start {
            Start::Plain(prompt) => {
                h.sessions
                    .start_with(workspace, &h.worktree, &model(), Some(prompt))
                    .await
            }
            Start::Factory(body) => {
                h.sessions
                    .start_factory(
                        workspace,
                        &h.worktree,
                        FactoryStart {
                            project: ProjectId::random(),
                            login: LOGIN.into(),
                            model: model(),
                            effort: EFFORT.into(),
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
        let folder = std::fs::canonicalize(foundryd::skills::folder(h.data.path(), id)).unwrap();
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
        let loads = if matches!(kind(String::new()), Start::Plain(_)) {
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
    fn a_plain_session_on_another_account_lists_loads_and_picks_each_hub_skill() {
        in_hub(
            "a_plain_session_on_another_account_lists_loads_and_picks_each_hub_skill",
            |_| async {
                let setup = Setup {
                    own_config: true,
                    add_stage: true,
                };
                let h = Harness::start_as(PERMISSION_DEFAULT, &[], setup).await;
                the_hub_is_listed_loads_and_picks("plain, another account", h, Start::Plain).await;
            },
        );
    }

    #[test]
    #[ignore = "spends model calls: run with FOUNDRY_CONTRACT=1 and --ignored"]
    fn a_plain_session_on_the_default_account_lists_loads_and_picks_each_hub_skill() {
        in_hub(
            "a_plain_session_on_the_default_account_lists_loads_and_picks_each_hub_skill",
            |_| async {
                let setup = Setup {
                    own_config: false,
                    add_stage: false,
                };
                let h = Harness::start_as(PERMISSION_DEFAULT, &[], setup).await;
                the_hub_is_listed_loads_and_picks("plain, default account", h, Start::Plain).await;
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
    fn a_hub_skills_references_file_is_read_in_default_mode_with_no_prompt() {
        in_hub(
            "a_hub_skills_references_file_is_read_in_default_mode_with_no_prompt",
            |root| async move {
                let h = Harness::start_as(
                    PERMISSION_DEFAULT,
                    &[],
                    Setup {
                        own_config: false,
                        add_stage: false,
                    },
                )
                .await;
                let resolved = root.join("sources/x").join(FIELD);
                let ran = run(&h, "default mode read", &Start::Plain("/x".into())).await;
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
    fn the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_default_and_bypass_mode()
     {
        in_hub(
            "the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_default_and_bypass_mode",
            |root| async move {
                let default_mode = Harness::start_as(
                    PERMISSION_DEFAULT,
                    &[],
                    Setup {
                        own_config: true,
                        add_stage: true,
                    },
                )
                .await;
                gate_mode(default_mode, "default mode", Start::Plain, &root).await;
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
                    PERMISSION_DEFAULT,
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
                let ran = run(&h, "lesson", &Start::Plain(prompt)).await;
                let lessons = ran.folder.join("lessons/x.md");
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
