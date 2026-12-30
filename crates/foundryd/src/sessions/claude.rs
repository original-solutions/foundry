//! What Claude Code reads: the settings file that registers the hooks, the state file where
//! a folder is marked trusted so the trust prompt does not stop a session, and the keys that
//! type a session's first prompt.

use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AtLimit, AuthStatusError, FactoryBody, IdentityKey,
    Plan, Provider, SignIn,
};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::record::SessionAccount;
use foundry_proto::settings::{Machine, SharedSettings};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::accounts::{
    GITHUB_SIGN_INS, Keys, PROVIDERS, is_at, is_default_login, kept_of, key_name, live_any,
    live_here, live_of, removed_claude, removed_of, url_name,
};
use crate::claude_auth::{CONFIG_DIR_VAR, LoggedOut, logged_in};
use crate::codex_auth;
use crate::file_stamp::FileStamp;
use crate::git_auth::ASKPASS;
use crate::grok_auth;
use crate::lock::lock;
use crate::secrets::Secrets;
use crate::store::{Store, StoreError};
use crate::sync::on_store;
use crate::terminals::HELD;

use super::factory::{
    ASKED_BY, COUNCIL, DONE, FactoryArgs, FactoryLaunch, GATE, MARK, SEAT_REFUSALS,
    SEAT_REFUSALS_OF_CHECK, TRANSCRIPT, WORKSPACE,
};
use super::state::Hook;
use super::{Credential, GIVEN, KEYCURL, SessionError, codex};

/// The events registered. Claude Code calls each with the event as JSON on stdin.
const EVENTS: [Hook; 8] = [
    Hook::SessionStart,
    Hook::UserPromptSubmit,
    Hook::PreToolUse,
    Hook::PostToolUse,
    Hook::Notification,
    Hook::Stop,
    Hook::StopFailure,
    Hook::SessionEnd,
];

/// The events that take a tool matcher.
const TOOL_EVENTS: [Hook; 2] = [Hook::PreToolUse, Hook::PostToolUse];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClaudeVersion(pub u32, pub u32, pub u32);

pub const OLDEST_PASSING: ClaudeVersion = ClaudeVersion(2, 1, 322);

impl ClaudeVersion {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let mut part = || {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u32>().ok()
        };
        let version = Self(part()?, part()?, part()?);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for ClaudeVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What Claude Code writes once its screen takes keys: it turns bracketed paste on. The input
/// box turns it on just after `SessionStart`, but a screen before the session starts, such as
/// the trust prompt, turns it on too, so the sign counts only with `SessionStart`.
pub const TAKES_INPUT: &[u8] = b"\x1b[?2004h";

/// How long after `SessionStart` a first prompt waits when the only sign that Claude Code takes
/// input came before it, from an earlier screen. In a probe of 2.1.322 the input box turned
/// bracketed paste on 0.19 s after the hook ran, and the contract test checks the sign is on the
/// screen within half of this after it sees `SessionStart`.
pub const EARLIER_SIGN_GRACE: Duration = Duration::from_secs(1);

/// Whether `output`, read after `tail`, turns bracketed paste on ([`TAKES_INPUT`]). `tail` keeps
/// the end of what was read, so a sign cut between two reads is still found.
pub fn turns_paste_on(tail: &mut Vec<u8>, output: &[u8]) -> bool {
    tail.extend_from_slice(output);
    if tail.windows(TAKES_INPUT.len()).any(|w| w == TAKES_INPUT) {
        tail.clear();
        return true;
    }
    tail.drain(..tail.len().saturating_sub(TAKES_INPUT.len() - 1));
    false
}

/// The keys that give Claude Code `prompt` as one prompt, as a person who pastes it and
/// presses Enter: a bracketed paste, so its newlines stay in the prompt, then Enter. An escape
/// in `prompt` is dropped, so it cannot end the paste early and type the rest as keys.
pub fn typed_prompt(prompt: &str) -> Vec<u8> {
    let mut keys = b"\x1b[200~".to_vec();
    keys.extend(prompt.bytes().filter(|&b| b != 0x1b));
    keys.extend_from_slice(b"\x1b[201~\r");
    keys
}

/// `text` in single quotes for `sh`, each `'` in it written as `'\''`.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn quote_path(path: &str) -> String {
    if path
        .chars()
        .any(|c| c.is_whitespace() || c == '\'' || c == '"')
    {
        shell_quote(path)
    } else {
        path.to_owned()
    }
}

pub const READ_FIRST: &str =
    " -- before anything else, use the Read tool to read the full prompt in ";

pub(super) const LINE_AT_MOST: usize = 500;

const HEAD_AT_MOST: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstTyped {
    AsIs,
    ThroughFile { line: String, body: String },
}

pub fn first_typed(prompt: &str, body_path: &Path) -> Result<FirstTyped, SessionError> {
    let Some(token) = slash_token(prompt) else {
        return Ok(FirstTyped::AsIs);
    };
    if !prompt.contains(['\n', '\r']) && prompt.chars().count() <= LINE_AT_MOST {
        return Ok(FirstTyped::AsIs);
    }
    let path = body_path.to_string_lossy();
    if path.contains(['\n', '\r']) {
        return Err(SessionError::PromptLine);
    }
    let tail = format!("{READ_FIRST}{}", quote_path(&path));
    let fits = |head: &str| head.chars().count() + tail.chars().count() <= LINE_AT_MOST;
    let first = prompt.split(['\n', '\r']).next().unwrap_or_default();
    let head = if first.chars().count() <= HEAD_AT_MOST && fits(first) {
        first
    } else if fits(token) {
        token
    } else {
        return Err(SessionError::PromptLine);
    };
    Ok(FirstTyped::ThroughFile {
        line: format!("{head}{tail}"),
        body: prompt.to_owned(),
    })
}

fn slash_token(prompt: &str) -> Option<&str> {
    let word = |text: &str| {
        text.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(text.len())
    };
    let rest = prompt.strip_prefix('/')?;
    let mut end = word(rest);
    if end > 0 && rest[end..].starts_with(':') {
        let name = word(&rest[end + 1..]);
        end = if name > 0 { end + 1 + name } else { 0 };
    }
    let after = rest[end..].chars().next();
    (end > 0 && matches!(after, None | Some(' ' | '\t' | '\r' | '\n'))).then(|| &prompt[..=end])
}

pub fn allow_read(settings: &mut Value, path: &Path) {
    add_permission(settings, "allow", permission_rule("Read", path, ""));
}

pub fn allow_read_folder(settings: &mut Value, path: &Path) {
    add_permission(settings, "allow", permission_rule("Read", path, "/**"));
}

pub fn deny_edit(settings: &mut Value, path: &Path) {
    add_permission(settings, "deny", permission_rule("Edit", path, "/**"));
}

pub fn deny_read(
    settings: &mut Value,
    path: &Path,
    worktree: &Path,
    seen: Option<&crate::skills::hub::Seen>,
) {
    let whole = || vec![String::new(), "/**".to_owned()];
    let is_codexs = path.ends_with(CODEX_HOME);
    let is_projects = path.ends_with(PROJECTS);
    for path in [path.to_path_buf(), resolved(path)] {
        let ends = if is_projects {
            let mut ends = vec!["/**/*.jsonl".to_owned()];
            ends.extend(other_projects(&path, worktree));
            ends
        } else if is_codexs {
            let opened = seen
                .into_iter()
                .flat_map(|seen| seen.folders.iter().chain(&seen.sources));
            let opened: Vec<&Path> = opened.map(PathBuf::as_path).collect();
            let mut shut = beside(&path, &opened);
            if !shut.contains(&path) {
                shut.insert(path.join("auth.json"));
            }
            for shut in shut {
                for end in whole() {
                    add_permission(settings, "deny", permission_rule("Read", &shut, &end));
                }
            }
            continue;
        } else {
            whole()
        };
        for end in &ends {
            add_permission(settings, "deny", permission_rule("Read", &path, end));
        }
    }
}

fn beside(folder: &Path, opened: &[&Path]) -> BTreeSet<PathBuf> {
    let whole = || BTreeSet::from([folder.to_path_buf()]);
    if !opened
        .iter()
        .any(|open| *open != folder && open.starts_with(folder))
    {
        return whole();
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return whole();
    };
    let mut shut = BTreeSet::new();
    for entry in entries {
        let Ok(entry) = entry else { return whole() };
        if !opened.contains(&entry.path().as_path()) {
            shut.extend(beside(&entry.path(), opened));
        }
    }
    shut
}

fn other_projects(projects: &Path, worktree: &Path) -> BTreeSet<String> {
    let all = || BTreeSet::from(["/**".to_owned()]);
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(_) => return all(),
    };
    let own = project_name(worktree);
    let mut ends = BTreeSet::new();
    for entry in entries {
        let Ok(entry) = entry else { return all() };
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_project(&name, &own) {
            continue;
        }
        let shared = shared_start(&name, &own);
        let mut end = "/".to_owned();
        let differing: String = name.chars().take(shared + 1).collect();
        push_escaped(&mut end, &differing);
        end.push_str(if differing.len() > shared {
            "*/**"
        } else {
            "/**"
        });
        ends.insert(end);
    }
    ends
}

fn shared_start(name: &str, own: &str) -> usize {
    name.chars()
        .zip(own.chars().take(PROJECT_NAME_MAX))
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count()
}

fn is_project(name: &str, own: &str) -> bool {
    let kept = own.len().min(PROJECT_NAME_MAX);
    shared_start(name, own) == kept && (own.len() > kept || name.len() == kept)
}

pub(super) fn is_own_saved_output(within_projects: &Path, worktree: &Path) -> bool {
    let mut parts = within_projects.components();
    let named = parts.next().is_some_and(|name| {
        is_project(&name.as_os_str().to_string_lossy(), &project_name(worktree))
    });
    let transcript = within_projects
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case("jsonl"));
    named && parts.next().is_some() && !transcript
}

pub(super) fn is_seat_saved_output(
    within_projects: &Path,
    worktree: &Path,
    conversation: &str,
) -> bool {
    let is_one_name = Path::new(conversation).file_name() == Some(OsStr::new(conversation));
    let parts: Vec<&OsStr> = within_projects.iter().collect();
    let [_, session, results, _, ..] = parts.as_slice() else {
        return false;
    };
    is_one_name
        && *session == conversation
        && *results == "tool-results"
        && is_own_saved_output(within_projects, worktree)
}

fn project_name(worktree: &Path) -> String {
    resolved(worktree)
        .to_string_lossy()
        .encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
            _ => '-',
        })
        .collect()
}

pub fn deny_foundry(settings: &mut Value, data: &Path) {
    for data in [data.to_path_buf(), resolved(data)] {
        for end in foundry_secrets() {
            for tool in ["Read", "Edit"] {
                add_permission(settings, "deny", permission_rule(tool, &data, &end));
            }
        }
        for end in foundry_machinery() {
            add_permission(settings, "deny", permission_rule("Edit", &data, &end));
        }
    }
}

pub(super) fn foundry_secrets() -> Vec<String> {
    vec![
        "/secrets.json*".to_owned(),
        "/store.sqlite*".to_owned(),
        "/sessions/*.curl*".to_owned(),
        format!("/sessions/*{KEYCURL}*"),
        format!("/sessions/*{GIVEN}"),
        "/terminals/*.sock".to_owned(),
        "/terminals/*.lock".to_owned(),
        "/terminals/*.env".to_owned(),
        format!("/terminals/{HELD}/**"),
        format!("/{GITHUB_SIGN_INS}/**"),
        "/accounts/*/.credentials.json*".to_owned(),
    ]
}

fn foundry_machinery() -> Vec<String> {
    let marks = [
        MARK,
        WORKSPACE,
        GATE,
        COUNCIL,
        SEAT_REFUSALS,
        SEAT_REFUSALS_OF_CHECK,
        REACH,
        ASKED_BY,
        TRANSCRIPT,
        DONE,
    ];
    [
        "/sessions/*.json",
        "/sessions/*/notes/**",
        "/clones/*/config*",
        "/clones/*/commondir",
        "/clones/*/hooks/**",
        "/clones/*/info/**",
        "/clones/*/objects/info/**",
        "/clones/*/refs/replace/**",
        "/clones/*/worktrees/*/commondir",
        "/clones/*/worktrees/*/gitdir",
        "/clones/*/worktrees/*/config.worktree",
        "/worktrees/*/*/.git",
        "/factory/leases/**",
        "/fetches/**",
        "/relay/**",
        "/reviews/**",
        "/councils/**",
        "/director/**",
        "/removing/**",
        "/reads/**",
        "/update.json*",
        "/versions/**",
    ]
    .map(str::to_owned)
    .into_iter()
    .chain(marks.map(|mark| format!("/sessions/*/{mark}")))
    .chain([format!("/{ASKPASS}")])
    .collect()
}

fn permission_rule(tool: &str, path: &Path, end: &str) -> String {
    let mut rule = format!("{tool}(/");
    push_escaped(&mut rule, &path.to_string_lossy());
    rule.push_str(end);
    rule.push(')');
    rule
}

pub fn allow_lessons(settings: &mut Value, folder: &Path) {
    let lessons = folder.join(crate::lessons::LESSONS);
    add_permission(
        settings,
        "additionalDirectories",
        lessons.to_string_lossy().into_owned(),
    );
    add_permission(
        settings,
        "allow",
        permission_rule("Edit", &lessons, "/*.md"),
    );
}

fn push_escaped(rule: &mut String, path: &str) {
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            rule.push('\\');
        }
        rule.push(c);
    }
}

fn add_permission(settings: &mut Value, key: &str, entry: String) {
    let Some(settings) = settings.as_object_mut() else {
        return;
    };
    let permissions = settings.entry("permissions").or_insert_with(|| json!({}));
    let Some(list) = permissions
        .as_object_mut()
        .map(|permissions| permissions.entry(key).or_insert_with(|| json!([])))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if !list.iter().any(|held| held == entry.as_str()) {
        list.push(Value::String(entry));
    }
}

/// The settings that register a command hook for each event. The command posts the event on
/// its stdin with the URL and headers in the curl config file `curl_config`, so the token is
/// in a private file and never in a command line, which other users on the machine can read.
///
/// `-q` comes first so curl reads no `~/.curlrc`, and the config turns every proxy off, so
/// neither the user's curl settings nor a proxy variable in the session's environment can send
/// the token anywhere but this daemon.
///
/// A post refused because nothing listens, as while the daemon restarts, is sent again each
/// second, up to [`HOOK_RETRIES`] times, so a short restart loses no hook; while the daemon
/// stays down each hook holds the agent up for that long. Only a refusal is sent again (curl's
/// exit 7): a daemon that answered, even with an error, has seen the hook, so it goes once.
///
/// The command's stdout goes to /dev/null, because Claude Code adds the stdout of some hooks
/// to the model's context. It ends in `true`, because a hook that exits 2 blocks the tool
/// call, and a post that fails must never stop the agent.
///
/// `enableAllProjectMcpServers` approves every server the project's `.mcp.json` declares.
/// Without it Claude Code asks about each one before the session starts, and asks again in
/// every new worktree, since it keeps the answer per folder. Approving starts each stdio
/// server's command and connects to each server that answers, and the agent can use their
/// tools, unasked in a factory session, which skips permissions. A server that cannot connect
/// shows as failed and the session goes on. Approving them all is deliberate (#439): the
/// repos are the user's own, and `sessions` already marks each worktree trusted, which lets
/// their hooks run unasked.
pub fn settings_json(curl_config: &Path) -> Value {
    settings_around(&post_command(curl_config))
}

pub fn person_settings_json(curl_config: &Path) -> Value {
    let mut settings = settings_json(curl_config);
    settings["skipDangerousModePermissionPrompt"] = json!(true);
    settings
}

pub fn scheduled_settings_json(curl_config: &Path) -> Value {
    let mut settings = person_settings_json(curl_config);
    settings["hooks"][event_name(Hook::PermissionRequest)] = refusing_hook(
        &post_command(curl_config),
        ALL_BUT_QUESTIONS,
        SCHEDULED_PERMISSION_REFUSED,
    );
    settings
}

pub fn event_name(hook: Hook) -> &'static str {
    hook.name().unwrap_or_default()
}

pub fn settings_around(command: &str) -> Value {
    let hooks: Map<String, Value> = EVENTS
        .iter()
        .map(|event| {
            let mut entry = json!({"hooks": [{"type": "command", "command": command}]});
            if TOOL_EVENTS.contains(event) {
                entry["matcher"] = json!("*");
            }
            (event_name(*event).to_owned(), json!([entry]))
        })
        .collect();
    json!({
        "hooks": hooks,
        "enableAllProjectMcpServers": true,
        "attribution": {"commit": "", "pr": "", "sessionUrl": false},
    })
}

/// The command that posts a hook's event to the daemon: see [`settings_json`].
pub(super) fn post_command(curl_config: &Path) -> String {
    format!(
        "p=$(cat); n=0; while printf '%s' \"$p\" | curl -q -sS -m 5 -K {} -X POST --data-binary @- \
         >/dev/null 2>&1; [ $? -eq 7 ] && [ $n -lt {HOOK_RETRIES} ]; do n=$((n+1)); sleep 1; done; true",
        shell_quote(&curl_config.to_string_lossy())
    )
}

/// What a factory session's `PermissionRequest` hook tells the agent when it refuses a call.
///
/// A factory session runs with `--dangerously-skip-permissions`, yet Claude Code 2.1.332 still
/// asks a person about some calls, and no allow rule or permission mode can answer for them:
/// its safety checks on a removal it cannot resolve before it runs, such as `rm -rf` of a
/// command substitution's output or of a relative glob after a `cd` (#624). Nobody watches a
/// factory session, so each such dialog would stop the run until the factory gave up on it.
pub const PERMISSION_REFUSED: &str = "Foundry runs this session with nobody to answer a \
     permission prompt, so this call was refused and did not run. Do the step another way that \
     needs no approval: a removal names its literal paths, with no glob after a cd, no variable \
     and no command substitution. If there is no other way, end with FACTORY-STOP: stuck and \
     say what the call was.";

pub const SCHEDULED_PERMISSION_REFUSED: &str = "Foundry runs this scheduled task with nobody to \
     answer a permission prompt, so this call was refused and did not run. Do the step another \
     way that needs no approval: a removal names its literal paths, with no glob after a cd, no \
     variable and no command substitution. If there is no other way, go on with the rest of the \
     task and say in your last message what could not be done.";

const ALL_BUT_QUESTIONS: &str = "^(?!AskUserQuestion$)";

/// What a factory session's settings file holds: [`settings_json`], the key that lets a machine
/// that never accepted the mode start without Claude Code stopping at the confirmation, and a
/// `PermissionRequest` hook for every tool.
///
/// The hook posts the request to the daemon, as every hook does, so the daemon knows the tool
/// and its input, and then prints a decision that refuses it with [`PERMISSION_REFUSED`].
/// Claude Code then shows no dialog and tells the agent why, and the agent goes on. It prints
/// the refusal whatever the post did, so a session never waits on a person while the daemon is
/// down. Refusing is safe where allowing is not: the calls bypass mode still asks about are the
/// removals Claude Code cannot check, and a refused call has not run. Seen with Claude Code
/// 2.1.332, also for a call made by a background subagent.
pub fn factory_settings_json(curl_config: &Path, sandbox: Option<&Sandbox>) -> Value {
    let mut settings = factory_settings_around(&post_command(curl_config), sandbox);
    for event in [Hook::PreToolUse, Hook::PreSkillShellCommand] {
        settings["hooks"][event_name(event)] =
            blocking_hook(&check_command(curl_config, event, UNANSWERED, None));
    }
    settings
}

fn blocking_hook(command: &str) -> Value {
    json!([{
        "matcher": "*",
        "hooks": [{"type": "command", "command": command, "onFailure": "block"}],
    }])
}

fn refusing_hook(command: &str, matcher: &str, message: &str) -> Value {
    let refusal = json!({"hookSpecificOutput": {
        "hookEventName": event_name(Hook::PermissionRequest),
        "decision": {"behavior": "deny", "message": message},
    }});
    let command = format!(
        "{command}; printf '%s' {}",
        shell_quote(&refusal.to_string())
    );
    json!([{"matcher": matcher, "hooks": [{"type": "command", "command": command}]}])
}

pub const FACTORY_AUTOCOMPACT: &str = "150000";

pub fn factory_settings_around(command: &str, sandbox: Option<&Sandbox>) -> Value {
    let mut settings = settings_around(command);
    settings["enableAllProjectMcpServers"] = json!(false);
    settings["skipDangerousModePermissionPrompt"] = json!(true);
    settings["hooks"][event_name(Hook::PermissionRequest)] =
        refusing_hook(command, "*", PERMISSION_REFUSED);
    if let Some(sandbox) = sandbox {
        settings["sandbox"] = sandbox.block();
    }
    settings
}

/// What a factory session adds to Claude Code's command line, after the model.
pub fn factory_args(effort: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--dangerously-skip-permissions".into(),
        "--effort".into(),
        effort.into(),
    ];
    args.extend(factory_context_args());
    args
}

pub fn factory_context_args() -> Vec<String> {
    ["--strict-mcp-config", "--autocompact", FACTORY_AUTOCOMPACT]
        .map(str::to_owned)
        .into()
}

pub(super) const AGENTS: [&str; 2] = ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"];

pub(super) const KEY_VAR: &str = "ANTHROPIC_API_KEY";

pub(super) const TOKEN_VAR: &str = "ANTHROPIC_AUTH_TOKEN";

pub(super) const KEY_RIVALS: [&str; 2] = [TOKEN_VAR, "ANTHROPIC_BASE_URL"];

pub(super) fn without(names: &[&str], argv: Vec<String>) -> Vec<String> {
    if names.is_empty() {
        return argv;
    }
    std::iter::once("/usr/bin/env")
        .chain(names.iter().flat_map(|name| ["-u", name]))
        .map(str::to_owned)
        .chain(argv)
        .collect()
}

pub fn local_factory_args(effort: &str) -> Vec<String> {
    let mut args = factory_args(effort);
    args.extend(["--setting-sources".into(), "project,local".into()]);
    args
}

pub(super) fn sees_hub(args: Option<FactoryArgs>) -> bool {
    matches!(args, None | Some(FactoryArgs::Local))
}

pub(super) fn hub_flag(args: Option<FactoryArgs>, other_account: bool) -> bool {
    match args {
        Some(FactoryArgs::Local) => true,
        None => other_account,
        Some(
            FactoryArgs::Watching
            | FactoryArgs::Arbiter
            | FactoryArgs::Council
            | FactoryArgs::Thread,
        ) => false,
    }
}

pub(super) fn hub_seen(
    data_dir: &Path,
    hub: Option<crate::skills::hub::Listed>,
) -> Result<Option<crate::skills::hub::Seen>, SessionError> {
    let Some(hub) = hub else {
        return Ok(None);
    };
    crate::skills::hub::see(data_dir, hub)
        .map(Some)
        .map_err(|source| SessionError::Io {
            what: format!("{}: stage the skills hub", data_dir.display()),
            source,
        })
}

pub(super) fn hub_permissions(
    settings: &mut Value,
    seen: &crate::skills::hub::Seen,
    worktree: &Path,
) {
    for path in seen.folders.iter().chain(&seen.sources) {
        allow_read_folder(settings, path);
    }
    for path in hub_closed(seen, worktree) {
        deny_edit(settings, path);
    }
}

fn hub_closed<'a>(
    seen: &'a crate::skills::hub::Seen,
    worktree: &Path,
) -> impl Iterator<Item = &'a PathBuf> + use<'a> {
    let tree = std::fs::canonicalize(worktree)
        .unwrap_or_else(|_| worktree.to_path_buf())
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf);
    seen.folders
        .iter()
        .chain(&seen.sources)
        .filter(move |path| {
            !(seen.sources.contains(path)
                && tree.as_deref().is_some_and(|tree| path.starts_with(tree)))
        })
}

#[derive(Debug)]
pub struct Sandbox {
    allow_write: Vec<PathBuf>,
    deny_write: Vec<PathBuf>,
    deny_read: Vec<PathBuf>,
    allow_read: Vec<PathBuf>,
    denied_domains: Vec<String>,
}

impl Sandbox {
    fn block(&self) -> Value {
        let texts = |paths: &[PathBuf]| -> Vec<String> {
            paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        };
        json!({
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false,
            "excludedCommands": [],
            "filesystem": {
                "allowWrite": texts(&self.allow_write),
                "denyWrite": texts(&self.deny_write),
                "denyRead": texts(&self.deny_read),
                "allowRead": texts(&self.allow_read),
            },
            "network": {
                "deniedDomains": self.denied_domains,
                "allowLocalBinding": true,
            },
        })
    }
}

pub(super) struct Bounds<'a> {
    pub worktree: &'a Path,
    pub folder: &'a Path,
    pub data: &'a Path,
    pub clone: &'a Path,
    pub credentials: &'a [PathBuf],
    pub seen: Option<&'a crate::skills::hub::Seen>,
    pub machines: &'a [Machine],
    pub names: &'a [String],
}

pub(super) fn sandbox(bounds: &Bounds<'_>) -> Result<Sandbox, SessionError> {
    let Bounds {
        worktree,
        folder,
        data,
        clone,
        ..
    } = *bounds;
    let own = own_git_folder(worktree, clone)?;
    let cache = data.join(CACHE);
    let mut writes = vec![resolved(worktree)];
    for made in [folder.join(GH), folder.join(TMP)] {
        writes.push(private_dir(&made)?);
    }
    if let Some(short) = short_tmp(folder) {
        make_short_tmp(&short, &folder.join(TMP))?;
    }
    let mut shared = vec![cache.clone()];
    if own.is_some() {
        shared.extend(["objects", "refs", "logs"].map(|part| clone.join(part)));
    }
    for root in &shared {
        writes.push(shared_root(root)?);
    }

    let mut closed = vec![
        (worktree.join(".claude"), Some(Missing::Folder)),
        (worktree.join(".codex"), Some(Missing::Folder)),
        (worktree.join(".agents"), Some(Missing::Folder)),
        (worktree.join(".git"), None),
    ];
    for part in [crate::lessons::LESSONS, crate::lessons::DELIVERED] {
        closed.push((folder.join("skills").join(part), Some(Missing::Folder)));
    }
    if let Some(own) = own {
        closed.extend([
            (clone.join("objects/info"), Some(Missing::Folder)),
            (clone.join("refs/replace"), Some(Missing::Folder)),
            (own.join("commondir"), None),
            (own.join("gitdir"), None),
            (own.join("config.worktree"), Some(Missing::File)),
        ]);
        writes.push(own);
    }
    for (path, missing) in &closed {
        if let Some(missing) = missing {
            make_missing(path, missing)?;
        }
    }
    let mut deny_write: Vec<PathBuf> = Vec::new();
    let hub = bounds
        .seen
        .into_iter()
        .flat_map(|seen| hub_closed(seen, worktree));
    for path in closed.iter().map(|(path, _)| path).chain(hub) {
        for path in [in_resolved_parent(path), resolved(path)] {
            if !deny_write.contains(&path) {
                deny_write.push(path);
            }
        }
    }

    Ok(Sandbox {
        allow_write: writes,
        deny_write,
        deny_read: bounds
            .credentials
            .iter()
            .map(PathBuf::as_path)
            .chain([data])
            .map(resolved)
            .collect(),
        allow_read: read_roots(bounds),
        denied_domains: fleet_hosts(bounds),
    })
}

fn read_roots(bounds: &Bounds<'_>) -> Vec<PathBuf> {
    let hub = bounds
        .seen
        .into_iter()
        .flat_map(|seen| seen.folders.iter().chain(&seen.sources));
    let cache = bounds.data.join(CACHE);
    let askpass = bounds.data.join(crate::git_auth::ASKPASS);
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in [
        bounds.worktree,
        bounds.folder,
        bounds.clone,
        &cache,
        &askpass,
    ]
    .into_iter()
    .chain(hub.map(PathBuf::as_path))
    .map(resolved)
    {
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

fn fleet_hosts(bounds: &Bounds<'_>) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for host in bounds
        .machines
        .iter()
        .flat_map(|machine| [&machine.address, &machine.name])
        .chain(bounds.names)
    {
        if !host.is_empty() && host != "localhost" && !hosts.contains(host) {
            hosts.push(host.clone());
        }
    }
    hosts
}

pub(super) const REACH: &str = "reach.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Reach {
    pub worktree: PathBuf,
    pub sandboxed: bool,
    pub write: Vec<PathBuf>,
    pub closed: Vec<PathBuf>,
    pub lessons: Option<PathBuf>,
    pub read: Vec<PathBuf>,
    pub denied: Vec<PathBuf>,
    pub hosts: Vec<String>,
    #[serde(default)]
    pub suite_elsewhere: bool,
}

pub(super) fn reach(bounds: &Bounds<'_>, sandbox: Option<&Sandbox>) -> Reach {
    let mut denied: Vec<PathBuf> = Vec::new();
    for path in bounds
        .credentials
        .iter()
        .map(PathBuf::as_path)
        .chain([bounds.data])
    {
        for path in [path.to_path_buf(), resolved(path)] {
            if !denied.contains(&path) {
                denied.push(path);
            }
        }
    }
    Reach {
        worktree: resolved(bounds.worktree),
        sandboxed: sandbox.is_some(),
        write: sandbox.map_or_else(Vec::new, |sandbox| sandbox.allow_write.clone()),
        closed: sandbox.map_or_else(Vec::new, |sandbox| sandbox.deny_write.clone()),
        lessons: sandbox
            .map(|_| resolved(&bounds.folder.join("skills").join(crate::lessons::LESSONS))),
        read: read_roots(bounds),
        denied,
        hosts: fleet_hosts(bounds),
        suite_elsewhere: false,
    }
}

pub(super) fn write_reach(folder: &Path, reach: &Reach) -> Result<(), SessionError> {
    let path = folder.join(REACH);
    let bytes = serde_json::to_vec(reach).map_err(|error| SessionError::Io {
        what: format!("{}: write the session's roots", path.display()),
        source: error.into(),
    })?;
    write_new_private(&path, &bytes)
}

pub(super) fn read_reach(folder: &Path) -> io::Result<Option<Reach>> {
    match std::fs::read(folder.join(REACH)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

enum Missing {
    Folder,
    File,
}

fn make_missing(path: &Path, missing: &Missing) -> Result<(), SessionError> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(());
    }
    let made = match missing {
        Missing::Folder => crate::private_folder::make(path),
        Missing::File => std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(drop),
    };
    match made {
        Err(source) if source.kind() != io::ErrorKind::AlreadyExists => Err(SessionError::Io {
            what: format!("{}: make the path the sandbox closes", path.display()),
            source,
        }),
        _ => Ok(()),
    }
}

fn shared_root(path: &Path) -> Result<PathBuf, SessionError> {
    make_missing(path, &Missing::Folder)?;
    let real = std::fs::symlink_metadata(path).is_ok_and(|held| held.is_dir());
    if !real {
        return Err(SessionError::Refused(format!(
            "{} is not a folder. Every factory session may write there, so a link in its place \
             would let this one write elsewhere. Remove it and start again.",
            path.display()
        )));
    }
    Ok(resolved(path))
}

fn own_git_folder(worktree: &Path, clone: &Path) -> Result<Option<PathBuf>, SessionError> {
    let file = worktree.join(".git");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::IsADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(source) => {
            return Err(SessionError::Io {
                what: format!("{}: read the worktree's git file", file.display()),
                source,
            });
        }
    };
    let worktrees = resolved(&clone.join("worktrees"));
    text.strip_prefix("gitdir:")
        .and_then(|path| std::fs::canonicalize(worktree.join(path.trim())).ok())
        .filter(|own| own.parent() == Some(worktrees.as_path()))
        .map(Some)
        .ok_or_else(|| {
            SessionError::Refused(format!(
                "{} does not lead to a worktree of the project's clone, {}, so what the session \
                 may write cannot be told.",
                file.display(),
                clone.display()
            ))
        })
}

fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| in_resolved_parent(path))
}

fn in_resolved_parent(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolved(parent).join(name),
        _ => path.to_path_buf(),
    }
}

pub(super) const CACHE: &str = "cache";
pub(super) const GH: &str = "gh";
pub(super) const TMP: &str = "tmp";
const PROJECTS: &str = "projects";
const PROJECT_NAME_MAX: usize = 200;
const SOCKET_PATH_MAX: usize = 107;
const SANDBOX_SOCKET: &str = "/claude-socks-0123456789abcdef.sock";

pub(super) fn short_tmp(folder: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        short_tmp_in(folder, Path::new("/tmp"))
    } else {
        None
    }
}

fn short_tmp_in(folder: &Path, root: &Path) -> Option<PathBuf> {
    let socket = folder.join(TMP).as_os_str().len() + SANDBOX_SOCKET.len();
    let id = folder.file_name().filter(|_| socket > SOCKET_PATH_MAX)?;
    Some(root.join(format!("foundry-{}", id.to_string_lossy())))
}

pub(super) fn make_short_tmp(short: &Path, tmp: &Path) -> Result<(), SessionError> {
    match std::os::unix::fs::symlink(relative_tmp(short, tmp), short) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && leads_to(short, tmp) => {
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(SessionError::Refused(format!(
                "{} is there already and is not this session's link to its temporary folder.",
                short.display()
            )))
        }
        made => made.map_err(|source| SessionError::Io {
            what: format!("{}: link the temporary folder", short.display()),
            source,
        }),
    }
}

pub(super) fn remove_short_tmp(short: &Path, tmp: &Path) -> io::Result<()> {
    if leads_to(short, tmp) {
        std::fs::remove_file(short)
    } else {
        Ok(())
    }
}

fn leads_to(short: &Path, tmp: &Path) -> bool {
    std::fs::symlink_metadata(short).is_ok_and(|held| held.uid() == nix::unistd::geteuid().as_raw())
        && std::fs::read_link(short).is_ok_and(|held| held == relative_tmp(short, tmp))
}

fn relative_tmp(short: &Path, tmp: &Path) -> PathBuf {
    let from = in_resolved_parent(short);
    let up = from.components().count().saturating_sub(2);
    let mut path: PathBuf = std::iter::repeat_n("..", up).collect();
    path.extend(resolved(tmp).components().skip(1));
    path
}

const HOME_CREDENTIALS: [&str; 24] = [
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
    ".zsh_sessions",
    ".sh_history",
    ".local/share/fish/fish_history",
    ".claude/.credentials.json",
    ".claude/projects",
    ".claude.json",
    ".codex",
];

const CODEX_HOME: &str = ".codex";

pub(super) const NOT_SEARCHED: [&str; 18] = [
    ".netrc",
    ".docker/config.json",
    ".git-credentials",
    ".npmrc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".pypirc",
    ".gem/credentials",
    ".bash_history",
    ".zsh_history",
    ".zsh_sessions",
    ".sh_history",
    ".local/share/fish/fish_history",
    ".claude/.credentials.json",
    ".claude/projects",
    ".claude.json",
    ".codex",
    ".config/gcloud/virtenv",
];

const MAC_CREDENTIALS: [&str; 10] = [
    "Library/Keychains",
    "Library/Cookies",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Firefox",
    "Library/Application Support/Arc",
    "Library/Application Support/Vivaldi",
    "Library/Application Support/com.operasoftware.Opera",
];

const ACCOUNT_CREDENTIALS: [&str; 3] = [".credentials.json", ".claude.json", "projects"];

pub(super) fn known_home(home: Option<PathBuf>) -> Result<PathBuf, SessionError> {
    home.ok_or_else(|| {
        SessionError::Refused(
            "this user has no home folder, so the credentials a factory session must not read cannot be told.".into(),
        )
    })
}

pub(super) fn searched_credentials() -> impl Iterator<Item = &'static str> {
    HOME_CREDENTIALS
        .into_iter()
        .filter(|path| !NOT_SEARCHED.contains(path))
}

pub(super) fn credential_paths(home: &Path, accounts: &[PathBuf]) -> Vec<PathBuf> {
    let mac = if cfg!(target_os = "macos") {
        MAC_CREDENTIALS.as_slice()
    } else {
        &[]
    };
    let mut paths: Vec<PathBuf> = HOME_CREDENTIALS
        .iter()
        .chain(mac)
        .map(|path| home.join(path))
        .collect();
    for path in accounts
        .iter()
        .flat_map(|account| ACCOUNT_CREDENTIALS.map(|path| account.join(path)))
    {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

pub fn watching_factory_args(effort: &str) -> Vec<String> {
    let mut args = factory_args(effort);
    args.extend([
        "--setting-sources".into(),
        String::new(),
        "--tools".into(),
        "Read".into(),
    ]);
    args
}

pub const ARBITER_MODEL: &str = "fable";

pub const RELEASE_MANAGER_MODEL: &str = "opus";

pub fn arbiter_factory_args(effort: &str) -> Vec<String> {
    let mut args = factory_args(effort);
    args.extend([
        "--setting-sources".into(),
        String::new(),
        "--tools".into(),
        "Read,Grep,Glob".into(),
    ]);
    args
}

pub fn council_factory_args(effort: &str) -> Vec<String> {
    arbiter_factory_args(effort)
}

pub const NO_AUTO_COMPACT_VAR: &str = "DISABLE_AUTO_COMPACT";

pub fn thread_factory_args(effort: &str) -> Vec<String> {
    [
        "--dangerously-skip-permissions",
        "--effort",
        effort,
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--tools",
        "Read,Grep,Glob",
    ]
    .map(str::to_owned)
    .into()
}

pub const UNANSWERED: &str = "Foundry's daemon did not answer, so this call was refused \
     unchecked and did not run. This is not a refusal of the path, the host or the tool. Wait a \
     few seconds, then make the same call again; do not stop for it.";

pub const SEAT_UNCHECKED: &str = "Foundry could not check this read, so it was refused. This \
     session reads only inside the folders Foundry gave it.";

pub(super) fn tool_allow(hook: Hook) -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": event_name(hook),
        "permissionDecision": "allow",
    }})
}

pub(super) fn tool_deny(hook: Hook, reason: &str) -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": event_name(hook),
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
    }})
}

pub(super) const SEAT_CHECK_SECONDS: u64 = 5;

fn check_command(
    curl_config: &Path,
    event: Hook,
    unanswered: &str,
    refusals: Option<&Path>,
) -> String {
    let answers = Answers {
        allow: tool_allow(event),
        says_allow: true,
        deny: &|reason| tool_deny(event, reason),
    };
    check_command_by(curl_config, &answers, unanswered, refusals)
}

pub(super) fn codex_check_command(curl_config: &Path) -> String {
    let answers = Answers {
        allow: tool_allow(Hook::PreToolUse),
        says_allow: false,
        deny: &|reason| tool_deny(Hook::PreToolUse, reason),
    };
    check_command_by(curl_config, &answers, UNANSWERED, None)
}

pub(super) fn check_script(
    config: &str,
    event: Hook,
    unanswered: &str,
    refusals: Option<&str>,
) -> String {
    let answers = Answers {
        allow: tool_allow(event),
        says_allow: true,
        deny: &|reason| tool_deny(event, reason),
    };
    script_by(config, &answers, unanswered, refusals)
}

pub(super) struct Answers<'a> {
    pub allow: Value,
    pub says_allow: bool,
    pub deny: &'a dyn Fn(&str) -> Value,
}

pub(super) fn check_command_by(
    curl_config: &Path,
    answers: &Answers<'_>,
    unanswered: &str,
    refusals: Option<&Path>,
) -> String {
    let refusals = refusals.map(|refusals| shell_quote(&refusals.to_string_lossy()));
    script_by(
        &shell_quote(&curl_config.to_string_lossy()),
        answers,
        unanswered,
        refusals.as_deref(),
    )
}

fn script_by(
    config: &str,
    answers: &Answers<'_>,
    unanswered: &str,
    refusals: Option<&str>,
) -> String {
    let allow = answers.allow.to_string();
    let allowed = match answers.says_allow {
        true => format!("printf '%s' {}", shell_quote(&allow)),
        false => ":".to_owned(),
    };
    let empty_deny = (answers.deny)("").to_string();
    let (deny_prefix, deny_end) =
        empty_deny.split_at(empty_deny.rfind('"').unwrap_or(empty_deny.len()));
    let noted = refusals.map_or_else(String::new, |refusals| {
        format!(
            "{{ printf '%s' {} >> {refusals}; }} 2>/dev/null; ",
            shell_quote(super::factory::SEAT_REFUSAL),
        )
    });
    format!(
        "p=$(cat); n=0; while a=$(printf '%s' \"$p\" | curl -q -sS -m {SEAT_CHECK_SECONDS} -K {config} -X POST \
         --data-binary @- -w '%{{http_code}}' 2>/dev/null); s=$?; [ $s -eq 7 ] && [ $n -lt \
         {HOOK_RETRIES} ]; do n=$((n+1)); sleep 1; done; [ $s -eq 0 ] || a=; case \"$a\" in \
         {allow_answer}) {allowed};; {deny_prefix}*{deny_end}) printf '%s' \"${{a%200}}\";; \
         *) {noted}printf '%s' {unanswered};; esac",
        allow_answer = shell_quote(&format!("{allow}200")),
        deny_prefix = shell_quote(deny_prefix),
        deny_end = shell_quote(&format!("{deny_end}200")),
        unanswered = shell_quote(&(answers.deny)(unanswered).to_string()),
    )
}

pub fn council_settings_json(curl_config: &Path, refusals: &Path) -> Value {
    let mut settings = factory_settings_json(curl_config, None);
    settings["hooks"][event_name(Hook::PreToolUse)] = blocking_hook(&check_command(
        curl_config,
        Hook::PreToolUse,
        SEAT_UNCHECKED,
        Some(refusals),
    ));
    settings
}

pub fn thread_settings_json(curl_config: &Path, refusals: &Path) -> Value {
    let mut settings = council_settings_json(curl_config, refusals);
    settings["autoCompactEnabled"] = json!(false);
    settings
}

/// Creates a new file at `path`, readable by this user only, holding `bytes`. An existing file
/// is an error.
fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    create_private_file(path, bytes)?.sync_all()
}

fn create_private_file(path: &Path, bytes: &[u8]) -> io::Result<std::fs::File> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(file)
}

/// Writes `bytes` to a new private file at `path`, in a folder made private too.
pub(super) fn write_new_private(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    write_new(path, bytes, create_private)
}

fn write_new_unsynced(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    write_new(path, bytes, |path, bytes| {
        create_private_file(path, bytes).map(drop)
    })
}

fn write_new(
    path: &Path,
    bytes: &[u8],
    create: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> Result<(), SessionError> {
    let io = |step: &str| {
        let what = format!("{}: {step}", path.display());
        move |source| SessionError::Io { what, source }
    };
    if let Some(dir) = path.parent() {
        crate::private_folder::make(dir).map_err(io("create the folder"))?;
    }
    create(path, bytes).map_err(io("write the file"))
}

pub(super) fn private_dir(dir: &Path) -> Result<PathBuf, SessionError> {
    let io = |step: &str| {
        let what = format!("{}: {step}", dir.display());
        move |source| SessionError::Io { what, source }
    };
    crate::private_folder::make(dir).map_err(io("create the folder"))?;
    std::fs::canonicalize(dir).map_err(io("resolve the folder"))
}

const TOKEN_INHERITED: &str = "auth_token_inherited";

/// The JSON of a session's given file: the two inherited credentials, the gateway key, `GH_TOKEN`.
pub(super) fn given_json(
    gateway_key: Option<&str>,
    gh_token: Option<&str>,
    inherited: &[(&str, String)],
) -> Value {
    let mut given = serde_json::json!({});
    for (name, value) in inherited {
        given[*name] = Value::from(value.as_str());
        if *name == "ANTHROPIC_AUTH_TOKEN" {
            given[TOKEN_INHERITED] = Value::Bool(true);
        }
    }
    if let Some(key) = gateway_key {
        given["ANTHROPIC_AUTH_TOKEN"] = Value::from(key);
    }
    if let Some(token) = gh_token {
        given[crate::git_auth::GH_TOKEN_VAR] = Value::from(token);
    }
    given
}

pub(super) fn inherited_credentials(
    gateway: bool,
    var: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, String)> {
    let names: &[&'static str] = if gateway {
        &["ANTHROPIC_API_KEY"]
    } else {
        &["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]
    };
    names
        .iter()
        .filter_map(|&name| {
            var(name)
                .filter(|value| !value.trim().is_empty())
                .map(|value| (name, value))
        })
        .collect()
}

/// Why [`read_given`] gave no values.
#[derive(Debug)]
pub(super) enum GivenError {
    /// There is no file: a session that a release before this one started.
    Missing,
    /// The file cannot be read or is not what [`given_json`] writes. Never holds its text.
    Unreadable(String),
}

/// The values in the given file at `path`.
pub(super) fn read_given(path: &Path) -> Result<Vec<String>, GivenError> {
    let text = std::fs::read_to_string(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => GivenError::Missing,
        kind => GivenError::Unreadable(format!("cannot be read: {kind}")),
    })?;
    let Ok(Value::Object(given)) = serde_json::from_str(&text) else {
        return Err(GivenError::Unreadable("is not the JSON written".to_owned()));
    };
    Ok(given
        .values()
        .filter_map(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect())
}

pub const LOGIN_EVERY: Duration = Duration::from_secs(5 * 60);

type Answer = Result<Result<SignIn, AuthStatusError>, LoggedOut>;

fn startable(me: MachineId, provider: Provider) -> impl Fn(&AccountRecord) -> bool {
    let kept = kept_of(me, provider);
    move |record| {
        kept(record)
            && match record.kind {
                AccountKind::Subscription | AccountKind::ApiKey | AccountKind::Endpoint => true,
                AccountKind::Unknown => false,
            }
    }
}

fn fails_by_turn(record: &AccountRecord) -> bool {
    !record.kind.is_subscription() || !record.provider.is_claude()
}

fn status_after(record: &AccountRecord, answer: &Answer) -> Option<AccountStatus> {
    let by_turn = match record.status {
        AccountStatus::AtLimit => true,
        AccountStatus::Failed => fails_by_turn(record),
        _ => false,
    };
    if by_turn {
        return None;
    }
    let status = if login_works(record, answer)? {
        AccountStatus::Ready
    } else {
        AccountStatus::SignedOut
    };
    (status != record.status).then_some(status)
}

fn login_works(record: &AccountRecord, answer: &Answer) -> Option<bool> {
    match answer {
        Ok(Ok(sign_in)) => Some(sign_in.identity == record.identity),
        Err(LoggedOut::NotLoggedIn) => Some(false),
        Ok(Err(_)) | Err(LoggedOut::Unchecked) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    RateLimited,
    Refused,
    Completed,
}

fn after_turn(
    record: &AccountRecord,
    on: &SessionAccount,
    end: TurnEnd,
    by: &AtLimit,
) -> Option<AccountRecord> {
    if record.identity != on.identity {
        return None;
    }
    let failed = record.status == AccountStatus::Failed && fails_by_turn(record);
    let (status, at_limit) = match end {
        TurnEnd::RateLimited if failed || !record.provider.is_claude() => return None,
        TurnEnd::RateLimited => (AccountStatus::AtLimit, Some(by.clone())),
        TurnEnd::Refused if fails_by_turn(record) => (AccountStatus::Failed, None),
        TurnEnd::Completed if failed || record.status == AccountStatus::AtLimit => {
            (AccountStatus::Ready, None)
        }
        TurnEnd::Refused | TurnEnd::Completed => return None,
    };
    let after = AccountRecord {
        status,
        at_limit,
        ..record.clone()
    };
    (after != *record).then_some(after)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    SignedOut,
    GrokSignedOut,
    DefaultSignedOut,
    AtLimit,
    Failed,
    TurnFailed,
    NoAccount(Provider),
    NoFactoryKey,
    Gone,
    Changed,
    DefaultChanged,
    Disabled,
    Removed,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::SignedOut | Self::GrokSignedOut | Self::DefaultSignedOut => "account_signed_out",
            Self::AtLimit => "account_at_limit",
            Self::Failed => "account_failed",
            Self::TurnFailed => "account_turn_failed",
            Self::NoAccount(_) | Self::NoFactoryKey => "no_account",
            Self::Gone => "account_gone",
            Self::Changed | Self::DefaultChanged => "account_changed",
            Self::Disabled => "account_disabled",
            Self::Removed => "account_removed",
        }
    }

    pub fn sentence(self, email: &str, machine: &str) -> String {
        match self {
            Self::SignedOut => format!(
                "{email} is signed out on {machine}. Sign in again from Settings › AI accounts, or pick another account."
            ),
            Self::GrokSignedOut => format!("{email} is signed out on {machine}."),
            Self::DefaultSignedOut | Self::DefaultChanged => format!(
                "{email} is not signed in as Claude Code's default login on {machine}, which this session runs on. Run `claude auth login` there as the user foundryd runs as, or start a new session."
            ),
            Self::AtLimit => format!(
                "{email} hit its usage limit on {machine}. Try again, or pick another account."
            ),
            Self::Failed => {
                format!("{email} could not be checked on {machine}; see the daemon log.")
            }
            Self::TurnFailed => format!(
                "{email} has completed no turn on {machine} since it was added or since the vendor refused it. Try again, or check the account with its vendor."
            ),
            Self::NoAccount(Provider::Codex) => format!("No Codex account is on {machine}."),
            Self::NoAccount(Provider::Grok) => format!("No Grok account on {machine}."),
            Self::NoAccount(_) => format!("No Claude account is signed in on {machine}."),
            Self::NoFactoryKey => {
                format!("Codex factory work needs an OpenAI API key or an endpoint on {machine}.")
            }
            Self::Gone => format!(
                "{email} is no longer signed in on {machine}: its sign-in directory is gone. Start a new session to use another account."
            ),
            Self::Changed => format!(
                "{email} is no longer the account signed in at this session's directory on {machine}. Sign in again from Settings › AI accounts, or start a new session."
            ),
            Self::Disabled => format!(
                "{email} is disabled in Settings › AI accounts. Enable it to resume this session on {machine}, or start a new session."
            ),
            Self::Removed => format!(
                "{email} is no longer an account on {machine}. Start a new session to use another account."
            ),
        }
    }

    pub fn refused(self, email: &str, machine: &str) -> SessionError {
        SessionError::Account {
            reason: self.reason(),
            said: self.sentence(email, machine),
        }
    }
}

pub(crate) fn machine_name(settings: &SharedSettings, me: MachineId) -> String {
    listed_name(settings, me).unwrap_or_else(|| "this machine".to_owned())
}

pub(crate) fn listed_name(settings: &SharedSettings, machine: MachineId) -> Option<String> {
    settings
        .machine(machine)
        .filter(|listed| !listed.name.is_empty())
        .map(|listed| listed.name.clone())
}

fn place(settings: &SharedSettings, provider: Provider, identity: &IdentityKey) -> Option<usize> {
    let held = settings.accounts.providers.get(&provider)?;
    held.order.iter().position(|key| key == identity)
}

fn last_resort(record: &AccountRecord, settings: &SharedSettings) -> bool {
    !record.kind.is_subscription() && place(settings, Provider::Claude, &record.identity).is_none()
}

fn chosen<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    pick: Option<&IdentityKey>,
) -> Option<&'a AccountRecord> {
    first_usable(records, settings, me, provider, |record| {
        pick.is_none_or(|pick| *pick == record.identity)
    })
}

pub(crate) fn factory_candidate<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    machine: MachineId,
    provider: Provider,
) -> Option<&'a AccountRecord> {
    first_usable(records, settings, machine, provider, |record| {
        provider != Provider::Codex || !record.kind.is_subscription()
    })
}

fn first_usable<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    takes: impl Fn(&AccountRecord) -> bool,
) -> Option<&'a AccountRecord> {
    let mut usable: Vec<&AccountRecord> = records
        .iter()
        .filter(|record| startable(me, provider)(record))
        .filter(|record| barred(settings, provider, &record.identity).is_none())
        .filter(|record| takes(record))
        .collect();
    usable.sort_by_key(|record| {
        let at = place(settings, provider, &record.identity);
        let by_key = !record.kind.is_subscription();
        (at.is_none(), at, by_key, record.identity.clone())
    });
    usable.first().copied()
}

fn seen(answer: &Answer, identity: &IdentityKey, another: Refusal) -> Result<(), Refusal> {
    match answer {
        Ok(Ok(sign_in)) if sign_in.identity == *identity => Ok(()),
        Ok(Ok(_)) => Err(another),
        Err(LoggedOut::NotLoggedIn) => Err(Refusal::SignedOut),
        Ok(Err(_)) | Err(LoggedOut::Unchecked) => Err(Refusal::Failed),
    }
}

fn codex_answer(identity: &IdentityKey, login: Result<(), LoggedOut>) -> Answer {
    login.map(|()| {
        Ok(SignIn {
            identity: identity.clone(),
            email: identity.email().to_owned(),
            plan: Plan::default(),
        })
    })
}

fn barred(
    settings: &SharedSettings,
    provider: Provider,
    identity: &IdentityKey,
) -> Option<Refusal> {
    let held = settings.accounts.providers.get(&provider)?;
    if held.removed.contains(identity) {
        Some(Refusal::Removed)
    } else if held.disabled.contains(identity) {
        Some(Refusal::Disabled)
    } else {
        None
    }
}

fn judged(record: &AccountRecord, try_again: bool) -> Result<(), Refusal> {
    match record.status {
        AccountStatus::Ready => Ok(()),
        AccountStatus::AtLimit if try_again => Ok(()),
        AccountStatus::AtLimit => Err(Refusal::AtLimit),
        AccountStatus::SignedOut => Err(Refusal::SignedOut),
        AccountStatus::Failed if !fails_by_turn(record) => Err(Refusal::Failed),
        AccountStatus::Failed if try_again => Ok(()),
        AccountStatus::Failed => Err(Refusal::TurnFailed),
        AccountStatus::Unknown => Err(Refusal::Failed),
    }
}

pub(crate) fn rule<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    pick: Option<&IdentityKey>,
    try_again: bool,
) -> Result<&'a AccountRecord, (Refusal, String)> {
    let record = chosen(records, settings, me, provider, pick)
        .ok_or((Refusal::NoAccount(provider), String::new()))?;
    judged(record, try_again).map_err(|refusal| (refusal, record.email.clone()))?;
    Ok(record)
}

pub(crate) fn grok_seat_account<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
) -> Result<&'a AccountRecord, (Refusal, String)> {
    let usable = startable(me, Provider::Grok);
    let record = records
        .iter()
        .filter(|record| usable(record))
        .filter(|record| barred(settings, Provider::Grok, &record.identity).is_none())
        .min_by_key(|record| {
            (
                record.status != AccountStatus::Ready,
                record.identity.clone(),
            )
        })
        .ok_or((Refusal::NoAccount(Provider::Grok), String::new()))?;
    grok_judged(record, false).map_err(|refusal| (refusal, record.email.clone()))?;
    Ok(record)
}

fn grok_judged(record: &AccountRecord, try_again: bool) -> Result<(), Refusal> {
    judged(record, try_again).map_err(|refusal| match refusal {
        Refusal::SignedOut => Refusal::GrokSignedOut,
        other => other,
    })
}

struct Held {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    default_dir: Option<PathBuf>,
    lapsed: Mutex<BTreeSet<AccountId>>,
}

impl Held {
    fn at_default(&self) -> impl Fn(&AccountRecord) -> bool + use<> {
        let dir = self.default_dir.clone();
        move |record| is_default_login(record, dir.as_deref())
    }

    fn is_default_dir(&self) -> impl Fn(&str) -> bool + use<> {
        let dir = self.default_dir.clone();
        move |directory| is_at(directory, dir.as_deref())
    }

    async fn read(&self) -> Result<(Vec<AccountRecord>, SharedSettings), SessionError> {
        Ok(on_store(&self.store, |store| {
            Ok::<_, StoreError>((store.accounts()?, store.settings()?))
        })
        .await?)
    }

    async fn still_chosen(
        &self,
        candidate: &AccountRecord,
        try_again: bool,
    ) -> Result<Result<(), Refusal>, SessionError> {
        let (records, settings) = self.read().await?;
        let ruled = rule(
            &records,
            &settings,
            self.me,
            candidate.provider,
            Some(&candidate.identity),
            try_again,
        );
        Ok(match ruled {
            Ok(record) if record.id == candidate.id => Ok(()),
            Ok(_) | Err((Refusal::NoAccount(_), _)) => Err(Refusal::SignedOut),
            Err((refusal, _)) => Err(refusal),
        })
    }

    async fn directories(&self) -> Vec<(AccountId, PathBuf)> {
        let (me, at_default) = (self.me, self.at_default());
        let read = on_store(&self.store, move |store| store.accounts()).await;
        match read {
            Ok(records) => records
                .into_iter()
                .filter(live_here(me))
                .filter(|record| !at_default(record))
                .map(|record| (record.id, PathBuf::from(record.directory)))
                .collect(),
            Err(error) => {
                tracing::debug!(%error, "the accounts were not read to check their logins");
                Vec::new()
            }
        }
    }

    async fn settle(&self, id: AccountId, answer: Answer) {
        let me = self.me;
        let written = on_store(&self.store, move |store| -> Result<_, StoreError> {
            let held = store
                .accounts()?
                .into_iter()
                .find(|record| record.id == id && live_any(me)(record));
            let Some(record) = held else {
                return Ok(None);
            };
            let works = login_works(&record, &answer);
            if let Some(status) = status_after(&record, &answer) {
                store.write_own_factory(
                    me,
                    FactoryBody::Account(AccountRecord { status, ..record }),
                )?;
            }
            Ok(works)
        })
        .await;
        match written {
            Ok(Some(true)) => {
                lock(&self.lapsed).remove(&id);
            }
            Ok(Some(false)) => {
                lock(&self.lapsed).insert(id);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "an account's login status could not be written");
            }
        }
    }

    async fn codex_accounts(&self) -> Vec<AccountRecord> {
        let me = self.me;
        match on_store(&self.store, move |store| store.accounts()).await {
            Ok(records) => records
                .into_iter()
                .filter(live_of(me, Provider::Codex))
                .collect(),
            Err(error) => {
                tracing::debug!(%error, "the accounts were not read to check their Codex logins");
                Vec::new()
            }
        }
    }

    async fn check_grok(&self) {
        if let Err(error) = self.look_at_grok(None).await {
            tracing::warn!(%error, "the Grok accounts of this machine were not checked");
        }
    }

    async fn look_at_grok(&self, only: Option<&IdentityKey>) -> Result<(), SessionError> {
        let (me, only) = (self.me, only.cloned());
        Ok(
            on_store(&self.store, move |store| -> Result<(), StoreError> {
                let live = store
                    .accounts()?
                    .into_iter()
                    .filter(live_of(me, Provider::Grok))
                    .filter(|record| only.as_ref().is_none_or(|only| record.identity == *only));
                let changed: Vec<AccountRecord> = live
                    .filter_map(|record| {
                        let found = grok_auth::sign_in_file(Path::new(&record.directory));
                        let status = grok_auth::after_check(record.status, &found);
                        (status != record.status).then_some(AccountRecord { status, ..record })
                    })
                    .collect();
                for record in changed {
                    store.write_own_factory(me, FactoryBody::Account(record))?;
                }
                Ok(())
            })
            .await?,
        )
    }

    async fn default_answer(&self, answer: Answer) {
        let (me, dir, at_default) = (self.me, self.default_dir.clone(), self.at_default());
        let written = on_store(&self.store, move |store| -> Result<(), StoreError> {
            let removed = removed_claude(&store.settings()?);
            let (defaults, others): (Vec<AccountRecord>, Vec<AccountRecord>) = store
                .accounts()?
                .into_iter()
                .filter(live_here(me))
                .partition(|record| at_default(record));
            let signed_out = |store: &mut Store, defaults: Vec<AccountRecord>| {
                for record in defaults {
                    if let Some(status) = status_after(&record, &answer) {
                        store.write_own_factory(
                            me,
                            FactoryBody::Account(AccountRecord { status, ..record }),
                        )?;
                    }
                }
                Ok::<(), StoreError>(())
            };
            let (Ok(Ok(sign_in)), Some(dir)) = (&answer, dir) else {
                return signed_out(store, defaults);
            };
            if defaults
                .iter()
                .any(|record| record.identity == sign_in.identity)
                || removed.contains(&sign_in.identity)
                || others
                    .iter()
                    .any(|record| record.identity == sign_in.identity)
            {
                return signed_out(store, defaults);
            }
            let mut defaults = defaults.into_iter();
            let record = match defaults.next() {
                Some(kept) => AccountRecord {
                    identity: sign_in.identity.clone(),
                    email: sign_in.email.clone(),
                    plan: sign_in.plan.clone(),
                    status: AccountStatus::Ready,
                    at_limit: None,
                    ..kept
                },
                None => AccountRecord {
                    kind: foundry_proto::factory::AccountKind::Subscription,
                    id: AccountId::random(),
                    owner: me,
                    provider: Provider::Claude,
                    identity: sign_in.identity.clone(),
                    email: sign_in.email.clone(),
                    plan: sign_in.plan.clone(),
                    directory: dir.display().to_string(),
                    default_login: true,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                },
            };
            store.write_own_factory(me, FactoryBody::Account(record))?;
            signed_out(store, defaults.collect())
        })
        .await;
        if let Err(error) = written {
            tracing::warn!(%error, "the default login's account could not be written");
        }
    }

    async fn turn_ended(
        &self,
        provider: Provider,
        on: SessionAccount,
        end: TurnEnd,
        by: AtLimit,
    ) -> Result<(), StoreError> {
        let me = self.me;
        on_store(&self.store, move |store| {
            let owed: Vec<AccountRecord> = store
                .accounts()?
                .into_iter()
                .filter(startable(me, provider))
                .filter_map(|record| after_turn(&record, &on, end, &by))
                .collect();
            for record in owed {
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(())
        })
        .await
    }

    async fn removals(&self) {
        let me = self.me;
        let marked = on_store(&self.store, move |store| -> Result<_, StoreError> {
            let settings = store.settings()?;
            let accounts = store.accounts()?;
            let owed: Vec<AccountRecord> = PROVIDERS
                .into_iter()
                .flat_map(|provider| {
                    let removed = removed_of(&settings, provider);
                    accounts
                        .iter()
                        .filter(|record| kept_of(me, provider)(record))
                        .filter(|record| removed.contains(&record.identity))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut live: BTreeSet<AccountId> = accounts
                .iter()
                .filter(|record| live_any(me)(record))
                .map(|record| record.id)
                .collect();
            for record in owed {
                live.remove(&record.id);
                let record = AccountRecord {
                    removed: true,
                    ..record
                };
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(live)
        })
        .await;
        match marked {
            Ok(live) => lock(&self.lapsed).retain(|id| live.contains(id)),
            Err(error) => {
                tracing::warn!(%error, "the removed accounts could not be marked; trying again at the next change");
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub account: SessionAccount,
    pub config_dir: Option<PathBuf>,
}

async fn directory_there(dir: &Path) -> Result<bool, SessionError> {
    match tokio::fs::metadata(dir).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(SessionError::Io {
            what: format!("{}: read the account's sign-in directory", dir.display()),
            source,
        }),
    }
}

pub struct Login {
    claude: Vec<String>,
    codex: OnceLock<Vec<String>>,
    install: Option<String>,
    secrets: OnceLock<Arc<dyn Secrets>>,
    every: Duration,
    began: AtomicU64,
    last: Mutex<(u64, Option<LoggedOut>)>,
    held: OnceLock<Held>,
    keys: OnceLock<Arc<Keys>>,
}

impl Login {
    pub fn new(claude: Vec<String>, gateway_url: Option<String>) -> Self {
        Self {
            claude,
            codex: OnceLock::new(),
            install: crate::gateway::gateway_url(gateway_url),
            secrets: OnceLock::new(),
            every: LOGIN_EVERY,
            began: AtomicU64::new(0),
            last: Mutex::new((0, None)),
            held: OnceLock::new(),
            keys: OnceLock::new(),
        }
    }

    pub fn set_keys(&self, keys: Arc<Keys>) {
        let _ = self.keys.set(keys);
    }

    pub fn set_secrets(&self, secrets: Arc<dyn Secrets>) {
        let _ = self.secrets.set(secrets);
    }

    pub fn set_codex(&self, codex: Vec<String>) {
        let _ = self.codex.set(codex);
    }

    #[cfg(test)]
    pub(crate) fn codex(&self) -> Option<&[String]> {
        self.codex.get().map(Vec::as_slice)
    }

    async fn check_codex(&self, held: &Held, record: &AccountRecord) -> Answer {
        let codex = self.codex.get().map(Vec::as_slice).unwrap_or_default();
        let login = codex_auth::signed_in(codex, Path::new(&record.directory)).await;
        let answer = codex_answer(&record.identity, login);
        held.settle(record.id, answer.clone()).await;
        answer
    }

    async fn own_login(&self) -> bool {
        if self.install.is_some() {
            return false;
        }
        let Some(secrets) = self.secrets.get().cloned() else {
            return true;
        };
        matches!(
            tokio::task::spawn_blocking(move || crate::gateway::url_now(None, Some(&*secrets)))
                .await,
            Ok(Ok(None))
        )
    }

    pub fn hold(&self, me: MachineId, store: Arc<Mutex<Store>>, default_dir: Option<PathBuf>) {
        let _ = self.held.set(Held {
            me,
            store,
            default_dir,
            lapsed: Mutex::default(),
        });
    }

    pub(super) async fn config_dirs(&self) -> Result<Vec<PathBuf>, SessionError> {
        let Some(held) = self.held.get() else {
            return Ok(Vec::new());
        };
        let (records, _) = held.read().await?;
        Ok(records
            .into_iter()
            .filter(kept_of(held.me, Provider::Claude))
            .map(|record| PathBuf::from(record.directory))
            .chain(held.default_dir.clone())
            .collect())
    }

    pub(crate) fn default_dir(&self) -> Option<PathBuf> {
        self.held.get().and_then(|held| held.default_dir.clone())
    }

    pub(crate) fn starts_without_default(
        &self,
        records: &[AccountRecord],
        settings: &SharedSettings,
        me: MachineId,
        out: LoggedOut,
    ) -> bool {
        let held = self.held.get();
        chosen(records, settings, me, Provider::Claude, None).is_some_and(|record| {
            let lapsed = held.is_some_and(|held| lock(&held.lapsed).contains(&record.id));
            !self.is_default(record)
                && !lapsed
                && matches!(record.status, AccountStatus::Ready | AccountStatus::AtLimit)
                && (out == LoggedOut::NotLoggedIn || !last_resort(record, settings))
        })
    }

    pub(crate) fn has_only_default(
        &self,
        records: &[AccountRecord],
        settings: &SharedSettings,
        me: MachineId,
    ) -> bool {
        let claude = Provider::Claude;
        !records
            .iter()
            .filter(|record| startable(me, claude)(record))
            .any(|record| match barred(settings, claude, &record.identity) {
                Some(Refusal::Removed) => false,
                Some(_) => true,
                None => !self.is_default(record),
            })
    }

    fn is_default(&self, record: &AccountRecord) -> bool {
        self.held
            .get()
            .map_or(record.default_login, |held| held.at_default()(record))
    }

    pub fn logged_out(&self) -> Option<LoggedOut> {
        lock(&self.last).1
    }

    async fn ask(&self) -> Answer {
        let began = self.began.fetch_add(1, Ordering::SeqCst) + 1;
        let answer = logged_in(&self.claude, None).await;
        let mut last = lock(&self.last);
        if began > last.0 {
            *last = (began, answer.as_ref().err().copied());
        }
        answer
    }

    pub async fn check(&self) -> Result<(), SessionError> {
        self.ask()
            .await
            .map(|_| ())
            .map_err(|out| SessionError::Refused(out.said().to_owned()))
    }

    pub async fn choose(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<Option<Bound>, SessionError> {
        let Some(held) = self.held.get() else {
            return self.check().await.map(|()| None);
        };
        let me = held.me;
        let (records, settings) = held.read().await?;
        let mut candidate = chosen(&records, &settings, me, Provider::Claude, pick).cloned();
        let mut no_identity = false;
        if pick.is_none()
            && candidate
                .as_ref()
                .is_none_or(|record| last_resort(record, &settings))
        {
            let answer = self.ask().await;
            no_identity = matches!(answer, Ok(Err(_)));
            let signed_out = matches!(answer, Err(LoggedOut::NotLoggedIn));
            let login = match &answer {
                Ok(Ok(sign_in)) => Some(sign_in.identity.clone()),
                _ => None,
            };
            held.default_answer(answer).await;
            let (records, settings) = held.read().await?;
            let no_login = signed_out
                || login.is_some_and(|login| barred(&settings, Provider::Claude, &login).is_some());
            candidate = chosen(&records, &settings, me, Provider::Claude, None)
                .filter(|record| no_login || !last_resort(record, &settings))
                .cloned();
        }
        let machine = machine_name(&settings, me);
        let Some(candidate) = candidate else {
            if no_identity {
                return Ok(None);
            }
            return Err(Refusal::NoAccount(Provider::Claude).refused("", &machine));
        };
        let refused = |refusal: Refusal| refusal.refused(&candidate.email, &machine);
        let at_default = held.at_default()(&candidate);
        let bound = Bound {
            config_dir: (!at_default).then(|| PathBuf::from(&candidate.directory)),
            account: SessionAccount {
                identity: candidate.identity.clone(),
                directory: candidate.directory.clone(),
            },
        };
        if !candidate.kind.is_subscription() {
            judged(&candidate, try_again).map_err(refused)?;
            return Ok(Some(bound));
        }
        let answer = if at_default {
            self.ask().await
        } else {
            logged_in(&self.claude, Some(Path::new(&candidate.directory))).await
        };
        let seen = seen(&answer, &candidate.identity, Refusal::SignedOut);
        if at_default {
            held.default_answer(answer).await;
        } else {
            held.settle(candidate.id, answer).await;
        }
        seen.map_err(refused)?;
        held.still_chosen(&candidate, try_again)
            .await?
            .map_err(refused)?;
        Ok(Some(bound))
    }

    pub(super) async fn choose_codex(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<codex::Account, SessionError> {
        let none = Refusal::NoAccount(Provider::Codex);
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = chosen(&records, &settings, held.me, Provider::Codex, pick)
            .ok_or_else(|| none.refused("", &machine))?;
        let refused = |refusal: Refusal| refusal.refused(&candidate.email, &machine);
        if candidate.kind.is_subscription() {
            let answer = self.check_codex(held, candidate).await;
            seen(&answer, &candidate.identity, Refusal::SignedOut).map_err(refused)?;
            held.still_chosen(candidate, try_again)
                .await?
                .map_err(refused)?;
        } else {
            judged(candidate, try_again).map_err(refused)?;
        }
        let account = SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
        };
        self.with_codex_key(account).await
    }

    pub(super) async fn choose_codex_for_factory_work(
        &self,
        try_again: bool,
    ) -> Result<codex::Account, SessionError> {
        let none = Refusal::NoFactoryKey;
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = factory_candidate(&records, &settings, held.me, Provider::Codex)
            .ok_or_else(|| none.refused("", &machine))?;
        judged(candidate, try_again)
            .map_err(|refusal| refusal.refused(&candidate.email, &machine))?;
        self.with_codex_key(SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
        })
        .await
    }

    pub async fn resume(&self, account: &SessionAccount) -> Result<Option<PathBuf>, SessionError> {
        let Some(held) = self.held.get() else {
            return self.check().await.map(|()| None);
        };
        self.resume_on(held, Provider::Claude, account).await
    }

    pub(super) async fn resume_codex(
        &self,
        account: &SessionAccount,
    ) -> Result<codex::Account, SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        self.resume_on(held, Provider::Codex, account).await?;
        self.with_codex_key(account.clone()).await
    }

    pub(super) async fn choose_grok(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<SessionAccount, SessionError> {
        let none = Refusal::NoAccount(Provider::Grok);
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        if let Some(pick) = pick {
            held.look_at_grok(Some(pick)).await?;
        }
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = pick
            .and_then(|pick| chosen(&records, &settings, held.me, Provider::Grok, Some(pick)))
            .ok_or_else(|| none.refused("", &machine))?;
        grok_judged(candidate, try_again)
            .map_err(|refusal| refusal.refused(&candidate.email, &machine))?;
        Ok(SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
        })
    }

    pub(super) async fn choose_grok_for_a_seat(&self) -> Result<SessionAccount, SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::NoAccount(Provider::Grok).refused("", "this machine"));
        };
        held.look_at_grok(None).await?;
        let (records, settings) = held.read().await?;
        let account =
            grok_seat_account(&records, &settings, held.me).map_err(|(refusal, email)| {
                refusal.refused(&email, &machine_name(&settings, held.me))
            })?;
        Ok(SessionAccount {
            identity: account.identity.clone(),
            directory: account.directory.clone(),
        })
    }

    pub(super) async fn resume_grok(&self, account: &SessionAccount) -> Result<(), SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        held.look_at_grok(Some(&account.identity)).await?;
        let (records, settings) = held.read().await?;
        let on_record = records.iter().find(|record| {
            record.owner == held.me
                && record.provider == Provider::Grok
                && record.identity == account.identity
                && record.directory == account.directory
        });
        let refusal = barred(&settings, Provider::Grok, &account.identity).or_else(|| {
            match on_record.filter(|record| startable(held.me, Provider::Grok)(record)) {
                None => Some(Refusal::Removed),
                Some(record) if record.status == AccountStatus::SignedOut => {
                    Some(Refusal::GrokSignedOut)
                }
                Some(_) => None,
            }
        });
        let Some(refusal) = refusal else {
            return Ok(());
        };
        let email = on_record.map_or(account.identity.email(), |record| record.email.as_str());
        Err(refusal.refused(email, &machine_name(&settings, held.me)))
    }

    async fn resume_on(
        &self,
        held: &Held,
        provider: Provider,
        account: &SessionAccount,
    ) -> Result<Option<PathBuf>, SessionError> {
        let me = held.me;
        let (records, settings) = held.read().await?;
        let there = records
            .iter()
            .filter(|record| startable(me, provider)(record))
            .find(|record| record.directory == account.directory);
        let email = there
            .filter(|record| record.identity == account.identity)
            .map_or(account.identity.email(), |record| record.email.as_str());
        let refused = |refusal: Refusal| refusal.refused(email, &machine_name(&settings, me));
        if let Some(refusal) = barred(&settings, provider, &account.identity) {
            return Err(refused(refusal));
        }
        let dir = PathBuf::from(&account.directory);
        let at_default = provider == Provider::Claude && held.is_default_dir()(&account.directory);
        if !at_default && !directory_there(&dir).await? {
            return Err(refused(Refusal::Gone));
        }
        if !at_default && there.is_none() {
            return Err(refused(Refusal::Removed));
        }
        if let Some(record) = there.filter(|record| !record.kind.is_subscription()) {
            return if record.identity == account.identity {
                Ok((!at_default).then_some(dir))
            } else {
                Err(refused(Refusal::Changed))
            };
        }
        if let Some(record) = there.filter(|_| provider == Provider::Codex) {
            let answer = self.check_codex(held, record).await;
            seen(&answer, &account.identity, Refusal::Changed).map_err(refused)?;
            return Ok(Some(dir));
        }
        let answer = if at_default {
            self.ask().await
        } else {
            logged_in(&self.claude, Some(&dir)).await
        };
        let seen = seen(&answer, &account.identity, Refusal::Changed);
        let there = there.map(|record| record.id);
        if at_default {
            held.default_answer(answer).await;
        } else if let Some(id) = there {
            held.settle(id, answer).await;
        }
        seen.map_err(|refusal| match refusal {
            Refusal::SignedOut if at_default => Refusal::DefaultSignedOut,
            Refusal::Changed if at_default => Refusal::DefaultChanged,
            other => other,
        })
        .map_err(refused)?;
        Ok((!at_default).then_some(dir))
    }

    pub(super) async fn key_of(
        &self,
        account: &SessionAccount,
    ) -> Result<Option<String>, SessionError> {
        let stored = self.stored_key(Provider::Claude, account).await?;
        Ok(stored.map(|(_, key)| key))
    }

    async fn with_codex_key(
        &self,
        account: SessionAccount,
    ) -> Result<codex::Account, SessionError> {
        let key = match self.stored_key(Provider::Codex, &account).await? {
            None => None,
            Some((record, value)) => {
                let base_url = match record.kind {
                    AccountKind::Endpoint => {
                        Some(self.stored(&account, Some(&record), url_name).await?)
                    }
                    _ => None,
                };
                Some(codex::Key { value, base_url })
            }
        };
        Ok(codex::Account { account, key })
    }

    async fn stored_key(
        &self,
        provider: Provider,
        account: &SessionAccount,
    ) -> Result<Option<(AccountRecord, String)>, SessionError> {
        if !account.identity.is_key() {
            return Ok(None);
        }
        let record = match self.held.get() {
            Some(held) => {
                let (records, _) = held.read().await?;
                records
                    .into_iter()
                    .filter(kept_of(held.me, provider))
                    .find(|record| record.identity == account.identity)
            }
            None => None,
        };
        let value = self.stored(account, record.as_ref(), key_name).await?;
        Ok(record.map(|record| (record, value)))
    }

    async fn stored(
        &self,
        account: &SessionAccount,
        record: Option<&AccountRecord>,
        name: fn(AccountId) -> String,
    ) -> Result<String, SessionError> {
        let (Some(held), Some(secrets)) = (self.held.get(), self.secrets.get()) else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        let stored = match record {
            Some(record) => {
                let (secrets, name) = (secrets.clone(), name(record.id));
                super::blocking(move || secrets.get(&name))
                    .await?
                    .map_err(|error| {
                        SessionError::Refused(format!(
                            "the account's key could not be read: {error}"
                        ))
                    })?
            }
            None => None,
        };
        if let Some(stored) = stored {
            return Ok(stored);
        }
        let label = record.map_or(account.identity.email(), |record| record.email.as_str());
        let (_, settings) = held.read().await?;
        Err(Refusal::Removed.refused(label, &machine_name(&settings, held.me)))
    }

    pub(crate) async fn round(&self) {
        if self.own_login().await {
            let answer = self.ask().await;
            if let Some(held) = self.held.get() {
                held.default_answer(answer).await;
            }
        } else {
            lock(&self.last).1 = None;
        }
        let Some(held) = self.held.get() else {
            return;
        };
        for (id, dir) in held.directories().await {
            let answer = logged_in(&self.claude, Some(&dir)).await;
            held.settle(id, answer).await;
        }
        if self.codex.get().is_some() {
            for record in held.codex_accounts().await {
                let _ = self.check_codex(held, &record).await;
            }
        }
        held.check_grok().await;
    }

    pub(crate) async fn turn_ended(
        &self,
        provider: Provider,
        on: &SessionAccount,
        end: TurnEnd,
        by: &AtLimit,
    ) -> Result<(), SessionError> {
        let Some(held) = self.held.get() else {
            return Ok(());
        };
        Ok(held
            .turn_ended(provider, on.clone(), end, by.clone())
            .await?)
    }

    pub(crate) async fn removals(&self) {
        let Some(held) = self.held.get() else {
            return;
        };
        match self.keys.get() {
            Some(keys) => keys.clone().after(held.removals()).await,
            None => held.removals().await,
        }
    }

    pub async fn run(self: Arc<Self>) {
        if self.install.is_some() && self.held.get().is_none() {
            return std::future::pending().await;
        }
        let mut changes = self.held.get().map(|held| lock(&held.store).changes());
        self.removals().await;
        let mut every = tokio::time::interval(self.every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let changed = async {
                match changes.as_mut() {
                    Some(changes) => changes.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = every.tick() => self.round().await,
                open = changed => {
                    if open {
                        self.removals().await;
                    } else {
                        changes = None;
                    }
                }
            }
        }
    }
}

/// Writes `value` to a new file at `path`, readable by this user only, in a folder made
/// readable by this user only. An existing file is an error.
pub fn write_settings(path: &Path, value: &Value) -> Result<(), SessionError> {
    write_new_unsynced(path, value.to_string().as_bytes())
}

/// Writes the curl config a session's hooks read: the headers, with the bearer `token`, the
/// `url` to post to, and no proxy for any host. Same file rules as [`write_settings`]. `url`
/// and `token` sit inside double quotes, so they must hold none: a hex token and
/// `http://127.0.0.1:<port>/hooks/<uuid>` never do.
pub fn write_curl_config(path: &Path, url: &str, token: &str) -> Result<(), SessionError> {
    write_new_unsynced(path, curl_config(url, token).as_bytes())
}

fn curl_config(url: &str, token: &str) -> String {
    debug_assert!(!url.contains(['"', '\\', '\n']) && !token.contains(['"', '\\', '\n']));
    format!(
        "header = \"Content-Type: application/json\"\n\
         header = \"Authorization: Bearer {token}\"\n\
         url = \"{url}\"\n\
         noproxy = \"*\"\n"
    )
}

/// How many times a hook is sent again, a second apart, while nothing listens.
pub const HOOK_RETRIES: u32 = 10;

/// Replaces the curl config at `path` with one [`write_curl_config`] writes for `url` and
/// `token`. The new file is written beside it and renamed over it, so a hook reading it at
/// that moment reads the old config or the new one, never a part.
pub fn rewrite_curl_config(path: &Path, url: &str, token: &str) -> Result<(), SessionError> {
    replace_private(path, "curl.new", &curl_config(url, token))
}

fn replace_private(path: &Path, temporary: &str, text: &str) -> Result<(), SessionError> {
    let new = path.with_extension(temporary);
    // One left by a write that stopped part way would refuse this one.
    let _ = std::fs::remove_file(&new);
    write_new_private(&new, text.as_bytes())?;
    std::fs::rename(&new, path).map_err(|source| SessionError::Io {
        what: format!("{}: replace the file", path.display()),
        source,
    })
}

pub fn key_helper(settings: &mut Value, keycurl: &Path, base_url: &str) {
    settings["apiKeyHelper"] = Value::from(format!(
        "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
        shell_quote(&keycurl.to_string_lossy())
    ));
    settings["env"] = Value::Object(
        issued_env(base_url)
            .into_iter()
            .map(|(name, value)| (name, Value::from(value)))
            .collect(),
    );
}

pub fn issued_env(base_url: &str) -> Vec<(String, String)> {
    let mut env = crate::gateway::issued_env(base_url, "").to_vec();
    env.push((
        super::HELPER_TTL_VAR.to_owned(),
        super::HELPER_TTL_MS.to_owned(),
    ));
    env
}

pub fn helper_base_url(settings: &Path) -> Option<String> {
    let text = std::fs::read_to_string(settings).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    json.get("apiKeyHelper")?.as_str()?;
    json.get("env")?
        .get("ANTHROPIC_BASE_URL")?
        .as_str()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
}

fn key_curl_config(url: &str, token: &str) -> String {
    debug_assert!(!url.contains(['"', '\\', '\n']) && !token.contains(['"', '\\', '\n']));
    format!(
        "header = \"Authorization: Bearer {token}\"\n\
         url = \"{url}\"\n\
         noproxy = \"*\"\n"
    )
}

pub fn write_key_curl(path: &Path, url: &str, token: &str) -> Result<(), SessionError> {
    write_new_unsynced(path, key_curl_config(url, token).as_bytes())
}

pub fn rewrite_key_curl(path: &Path, url: &str, token: &str) -> Result<(), SessionError> {
    replace_private(path, "keycurl.new", &key_curl_config(url, token))
}

pub(super) fn given_the_static_key(path: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(path).ok()?;
    let given: Value = serde_json::from_str(&text).ok()?;
    let given = given.as_object()?;
    let token = given.get("ANTHROPIC_AUTH_TOKEN").and_then(Value::as_str);
    Some(!given.contains_key(TOKEN_INHERITED) && token.is_some_and(|token| !token.is_empty()))
}

/// The bearer token in the curl config [`write_curl_config`] wrote at `path`, or `None` when
/// the file cannot be read or holds no `Authorization: Bearer` header line.
pub fn curl_token(path: &Path) -> Option<String> {
    let config = std::fs::read_to_string(path).ok()?;
    config.lines().find_map(|line| {
        line.strip_prefix("header = \"Authorization: Bearer ")?
            .strip_suffix('"')
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
    })
}

/// [`mark_trusted`] while holding `one_at_a_time`, so two marks made by this process never read the file
/// at the same time and one overwrite the other.
pub fn mark_trusted_locked(
    one_at_a_time: &std::sync::Mutex<()>,
    claude_json: &Path,
    worktree: &Path,
) -> Result<(), SessionError> {
    let _held = lock(one_at_a_time);
    mark_trusted(claude_json, worktree)
}

/// How often a merge is redone from the file's new bytes when Claude Code wrote the file while
/// it was being merged.
const MERGE_TRIES: usize = 3;

/// Marks `worktree` as trusted in Claude Code's state file: `projects.<worktree>.
/// hasTrustDialogAccepted` is `true`. Without it Claude Code asks, with "No, exit" the default.
///
/// The mark stays after the session ends: a worktree is used by session after session.
///
/// The key is the canonical path of `worktree`, which Claude Code looks up. A file that already
/// trusts the folder is not written at all, as Claude Code rewrites it all the time. Otherwise
/// every other key stays, and the file is replaced by a rename so Claude Code never reads half
/// of it; a symlinked file has its target replaced and stays a link. A file that is not JSON,
/// or whose `projects` or entry is not an object, is an error and is left alone. The error
/// names the file and never quotes it, as it can hold credentials.
///
/// Claude Code writes the file too, so just before the rename the file is read again, and a merge
/// made from bytes that have changed is made again from the new ones, up to [`MERGE_TRIES`] times.
pub fn mark_trusted(claude_json: &Path, worktree: &Path) -> Result<(), SessionError> {
    mark_trusted_with(claude_json, worktree, |_| {})
}

struct TrustedCache {
    target: PathBuf,
    stamp: FileStamp,
    keys: HashSet<String>,
}

fn trust_cache() -> &'static Mutex<Option<TrustedCache>> {
    static CACHE: OnceLock<Mutex<Option<TrustedCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn trusted_keys_of(state: &Value) -> HashSet<String> {
    state
        .get("projects")
        .and_then(Value::as_object)
        .map(|projects| {
            projects
                .iter()
                .filter(|(_, entry)| entry["hasTrustDialogAccepted"] == Value::Bool(true))
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// [`mark_trusted`], calling `before_rename` with the try's number (from 1) after the merged
/// file is written and before it is read again: a test's stand-in for Claude Code writing the
/// file at that moment.
fn mark_trusted_with(
    claude_json: &Path,
    worktree: &Path,
    mut before_rename: impl FnMut(usize),
) -> Result<(), SessionError> {
    let io = |what: String| move |source| SessionError::Io { what, source };
    let key = std::fs::canonicalize(worktree)
        .map_err(io(format!("{}: resolve the worktree", worktree.display())))?;
    let key = key.to_str().ok_or_else(|| SessionError::Io {
        what: format!("{}: the worktree path is not UTF-8", worktree.display()),
        source: io::ErrorKind::InvalidData.into(),
    })?;
    let unusable = |reason: String| SessionError::ClaudeState {
        path: claude_json.to_path_buf(),
        reason,
    };
    let trusted =
        |state: &Value| state["projects"][key]["hasTrustDialogAccepted"] == Value::Bool(true);

    // A symlink is followed to the file it names, so the link stays.
    let target = match std::fs::canonicalize(claude_json) {
        Ok(target) => target,
        Err(e) if e.kind() == io::ErrorKind::NotFound => claude_json.to_path_buf(),
        Err(e) => return Err(io(format!("{}: resolve", claude_json.display()))(e)),
    };
    if let Ok(meta) = std::fs::metadata(&target) {
        let stamp = FileStamp::of(&meta);
        if lock(trust_cache()).as_ref().is_some_and(|cached| {
            cached.target == target && cached.stamp == stamp && cached.keys.contains(key)
        }) {
            return Ok(());
        }
    }
    let read = || match std::fs::read(&target) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(format!("{}: read", target.display()))(e)),
    };
    let write_err = |step: &str| io(format!("{}: {step}", target.display()));

    for attempt in 1..=MERGE_TRIES {
        let meta_before = std::fs::metadata(&target).ok().map(|m| FileStamp::of(&m));
        let Some(bytes) = read()? else {
            let state = json!({"projects": {key: {"hasTrustDialogAccepted": true}}});
            return create_private(&target, state.to_string().as_bytes())
                .map_err(write_err("create"));
        };

        let mut state: Value = serde_json::from_slice(&bytes).map_err(|e| {
            unusable(format!(
                "not valid JSON (line {}, column {})",
                e.line(),
                e.column()
            ))
        })?;
        if trusted(&state) {
            if let Some(stamp) = meta_before
                && std::fs::metadata(&target)
                    .ok()
                    .is_some_and(|m| FileStamp::of(&m) == stamp)
            {
                *lock(trust_cache()) = Some(TrustedCache {
                    target,
                    stamp,
                    keys: trusted_keys_of(&state),
                });
            }
            return Ok(());
        }
        let root = state
            .as_object_mut()
            .ok_or_else(|| unusable("the top level is not an object".into()))?;
        let projects = root
            .entry("projects")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| unusable("`projects` is not an object".into()))?;
        let entry = projects
            .entry(key)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| unusable("the entry for the worktree is not an object".into()))?;
        entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));

        let mode = std::fs::metadata(&target)
            .map_err(write_err("read the mode"))?
            .permissions()
            .mode()
            & 0o7777;
        let dir = target.parent().unwrap_or(Path::new("."));
        let temp = dir.join(format!(".claude.json.foundry-{}.tmp", uuid::Uuid::new_v4()));
        let written = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&temp)?;
            file.write_all(serde_json::to_string_pretty(&state)?.as_bytes())?;
            file.sync_all()?;
            // `mode` above is cut by the umask; the file's own mode is what is kept.
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode))?;
            before_rename(attempt);
            // Claude Code rewrites the file too. When it did while this merge was made, the
            // rename would undo its write, so the merge is made again from the new bytes.
            // The last try goes ahead: the window left is the time between this read and the
            // rename.
            if attempt < MERGE_TRIES && read().ok().flatten().as_deref() != Some(bytes.as_slice()) {
                return Ok(false);
            }
            std::fs::rename(&temp, &target).map(|()| true)
        })();
        match written {
            Ok(true) => return Ok(()),
            Ok(false) => {
                let _ = std::fs::remove_file(&temp);
            }
            Err(source) => {
                let _ = std::fs::remove_file(&temp);
                return Err(SessionError::Io {
                    what: format!("{}: replace", target.display()),
                    source,
                });
            }
        }
    }
    unreachable!("the last try returns")
}

/// Where Claude Code keeps its state: `$CLAUDE_CONFIG_DIR/.claude.json` when that is set and
/// not empty, else `$HOME/.claude.json`. Takes the two variables' values.
pub fn claude_json(config_dir: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(config_dir)
        .or_else(|| set(home))
        .map(|dir| dir.join(".claude.json"))
}

pub(super) struct Launch {
    pub(super) settings: PathBuf,
    pub(super) skips_permissions: bool,
    pub(super) gateway: Option<Credential>,
    pub(super) account: Option<PathBuf>,
    pub(super) provider_key: Option<String>,
    pub(super) lessons: Option<String>,
    pub(super) stage: Option<PathBuf>,
    pub(super) conversation: Option<String>,
    pub(super) effort: Option<String>,
}

impl Launch {
    pub(super) fn command(
        &self,
        command: &[String],
        model: &str,
        factory: Option<&FactoryLaunch>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let mut argv = command.to_vec();
        argv.extend([
            "--settings".into(),
            self.settings.to_string_lossy().into_owned(),
        ]);
        if self.skips_permissions {
            argv.push("--dangerously-skip-permissions".into());
        }
        argv.extend(["--model".into(), model.to_string()]);
        if let Some(prompt) = &self.lessons {
            argv.extend(["--append-system-prompt".into(), prompt.clone()]);
        }
        if let Some(conversation) = &self.conversation {
            argv.extend(resume_args(conversation));
        }
        if let Some(effort) = &self.effort {
            argv.extend(["--effort".into(), effort.clone()]);
        }
        let mut env: Vec<(String, String)> = self
            .gateway
            .as_ref()
            .map(Credential::env)
            .unwrap_or_default();
        if let Some(dir) = &self.account {
            env.push((CONFIG_DIR_VAR.into(), dir.to_string_lossy().into_owned()));
        }
        if let Some(factory) = factory {
            argv.extend(match factory.args {
                FactoryArgs::Local => local_factory_args(&factory.effort),
                FactoryArgs::Watching => watching_factory_args(&factory.effort),
                FactoryArgs::Arbiter => arbiter_factory_args(&factory.effort),
                FactoryArgs::Council => council_factory_args(&factory.effort),
                FactoryArgs::Thread => thread_factory_args(&factory.effort),
            });
            env.extend(factory.env.iter().cloned());
        }
        if let Some(stage) = &self.stage {
            argv.extend(["--add-dir".into(), stage.to_string_lossy().into_owned()]);
        }
        let mut dropped: Vec<&str> = Vec::new();
        if factory.is_some_and(|f| f.args == FactoryArgs::Local) {
            dropped.extend(AGENTS);
        }
        if let Some(key) = &self.provider_key {
            env.push((KEY_VAR.into(), key.clone()));
            dropped.extend(KEY_RIVALS);
        }
        (without(&dropped, argv), env)
    }
}

pub fn resume_args(conversation: &str) -> Vec<String> {
    vec!["--resume".into(), conversation.into()]
}

#[cfg(test)]
mod seat_saved_output {
    use super::*;

    const WORKTREE: &str = "/w/seat";

    fn of(conversation: &str, within_projects: &str) -> bool {
        is_seat_saved_output(
            Path::new(within_projects),
            Path::new(WORKTREE),
            conversation,
        )
    }

    #[test]
    fn a_file_below_the_conversations_tool_results_is_its_own() {
        assert!(of("conv-a", "-w-seat/conv-a/tool-results/toolu_1.txt"));
        assert!(of("conv-a", "-w-seat/conv-a/tool-results/page/1.txt"));
    }

    #[test]
    fn a_conversation_that_is_not_one_folder_name_owns_nothing() {
        for (conversation, path) in [
            ("..", "-w-seat/../tool-results/toolu_1.txt"),
            ("", "-w-seat/tool-results/toolu_1.txt"),
            (".", "-w-seat/./tool-results/toolu_1.txt"),
            ("conv-a/", "-w-seat/conv-a/tool-results/toolu_1.txt"),
            ("a/b", "-w-seat/a/b/tool-results/toolu_1.txt"),
        ] {
            assert!(!of(conversation, path), "{conversation:?}");
        }
    }

    #[test]
    fn a_jsonl_file_in_any_letter_case_is_not_its_own() {
        for name in ["leak.jsonl", "leak.JSONL"] {
            assert!(!of(
                "conv-a",
                &format!("-w-seat/conv-a/tool-results/{name}")
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use serde_json::{Value, json};

    use super::*;

    const URL: &str = "http://127.0.0.1:4100/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8";
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn command(settings: &Value, event: &str) -> String {
        settings["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn bracketed_paste_turned_on_is_found_when_it_is_cut_between_reads() {
        let mut tail = Vec::new();
        assert!(!turns_paste_on(&mut tail, b"drawing \x1b[?20"));
        assert!(turns_paste_on(&mut tail, b"04h box"));

        let mut tail = Vec::new();
        assert!(turns_paste_on(&mut tail, b"\x1b[?2004h"));

        // A long run of output with no sign keeps only what could start one.
        let mut tail = Vec::new();
        assert!(!turns_paste_on(&mut tail, &[b'x'; 10_000]));
        assert!(tail.len() < TAKES_INPUT.len());
        assert!(!turns_paste_on(&mut tail, b"\x1b[?2004l"));
    }

    #[test]
    fn a_prompt_is_typed_as_one_bracketed_paste_then_enter_with_no_escape_in_it() {
        assert_eq!(
            typed_prompt("fix it\nthen \u{1b}[201~\rstop é"),
            "\u{1b}[200~fix it\nthen [201~\rstop é\u{1b}[201~\r".as_bytes()
        );
    }

    #[test]
    fn settings_register_the_eight_events_each_with_one_command() {
        let settings = settings_json(Path::new(CURL));
        let hooks = settings["hooks"].as_object().unwrap();
        let mut names: Vec<&str> = hooks.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "Notification",
                "PostToolUse",
                "PreToolUse",
                "SessionEnd",
                "SessionStart",
                "Stop",
                "StopFailure",
                "UserPromptSubmit"
            ]
        );
        for (event, entries) in hooks {
            let entries = entries.as_array().unwrap();
            assert_eq!(entries.len(), 1, "{event}");
            let commands = entries[0]["hooks"].as_array().unwrap();
            assert_eq!(commands.len(), 1, "{event}");
            assert_eq!(commands[0]["type"], "command");
            match event.as_str() {
                "PreToolUse" | "PostToolUse" => assert_eq!(entries[0]["matcher"], "*"),
                _ => assert!(entries[0].get("matcher").is_none(), "{event}"),
            }
        }
    }

    #[test]
    fn a_factory_session_registers_a_permission_request_hook_and_a_plain_one_does_not() {
        let plain = settings_json(Path::new(CURL));
        assert!(plain["hooks"].get("PermissionRequest").is_none(), "{plain}");
        let factory = factory_settings_json(Path::new(CURL), None);
        let entries = factory["hooks"]["PermissionRequest"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{factory}");
        assert_eq!(entries[0]["matcher"], "*");
        let commands = entries[0]["hooks"].as_array().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["type"], "command");
        // Every other event is registered as for a plain session.
        for event in EVENTS
            .map(event_name)
            .iter()
            .filter(|event| **event != "PreToolUse")
        {
            assert_eq!(factory["hooks"][event], plain["hooks"][event], "{event}");
        }
    }

    /// Claude Code refuses the call when the hook prints this, and shows no dialog. The hook
    /// posts first, so the daemon knows what was asked, and prints the refusal whatever the
    /// daemon answers: a factory session never waits on a person, even while the daemon is down.
    #[test]
    fn the_permission_hook_posts_the_request_then_refuses_it_whatever_the_daemon_answers() {
        for status in ["204 No Content", "500 Internal Server Error"] {
            let (posts, printed) = hook_run_answered_with(
                &|curl| factory_settings_json(curl, None),
                "PermissionRequest",
                status,
            );
            assert_eq!(posts, 1, "{status}");
            let printed: Value = serde_json::from_str(&printed)
                .unwrap_or_else(|e| panic!("{status}: not JSON ({e}): {printed:?}"));
            assert_eq!(printed, refusal(), "{status}");
        }
    }

    /// What the permission hook prints to refuse a call.
    fn refusal() -> Value {
        json!({"hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": {"behavior": "deny", "message": PERMISSION_REFUSED},
        }})
    }

    /// While nothing listens, as while the daemon restarts, the post is tried [`HOOK_RETRIES`]
    /// more times, a second apart, and the refusal is printed after it all the same. That is
    /// about 10 seconds, well inside the 600 seconds Claude Code's hooks reference gives a command
    /// hook by default. `sleep` is a stub here that only counts its calls, so the test does not
    /// wait them out.
    #[test]
    fn the_permission_hook_refuses_the_request_while_nothing_listens() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        // A port that was free a moment ago and has nothing listening on it now.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let curl = dir.path().join("s.curl");
        let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
        write_curl_config(&curl, &url, TOKEN).unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let slept = dir.path().join("slept");
        let stub = bin.join("sleep");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\necho \"$1\" >> {}\n",
                shell_quote(&slept.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

        let started = std::time::Instant::now();
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(command(
                &factory_settings_json(&curl, None),
                "PermissionRequest",
            ))
            .env("PATH", path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(br#"{"hook_event_name":"PermissionRequest"}"#)
            .unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();

        assert!(output.status.success(), "the hook command fails");
        let printed = String::from_utf8(output.stdout).unwrap();
        let printed: Value = serde_json::from_str(&printed)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {printed:?}"));
        assert_eq!(printed, refusal());
        let waits = std::fs::read_to_string(&slept).unwrap();
        assert_eq!(
            waits,
            "1\n".repeat(HOOK_RETRIES as usize),
            "the post was not tried again"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_refusal_tells_the_agent_nobody_answers_and_what_to_do_instead() {
        for words in [
            "nobody",
            "did not run",
            "literal paths",
            "FACTORY-STOP: stuck",
        ] {
            assert!(PERMISSION_REFUSED.contains(words), "{words}");
        }
    }

    #[test]
    fn a_plain_session_approves_project_mcp_servers_and_a_factory_session_disables_them() {
        let plain = settings_json(Path::new(CURL));
        assert_eq!(plain["enableAllProjectMcpServers"], true, "{plain}");
        assert_eq!(
            plain["attribution"],
            json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{plain}"
        );

        let factory = factory_settings_json(Path::new(CURL), None);
        assert_eq!(factory["enableAllProjectMcpServers"], false, "{factory}");
        assert_eq!(
            factory["attribution"],
            json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{factory}"
        );
    }

    #[test]
    fn factory_args_disable_mcps_and_cap_autocompact() {
        assert_eq!(
            factory_args("high"),
            vec![
                "--dangerously-skip-permissions",
                "--effort",
                "high",
                "--strict-mcp-config",
                "--autocompact",
                FACTORY_AUTOCOMPACT,
            ]
        );
    }

    #[test]
    fn local_factory_args_add_project_settings_only() {
        assert_eq!(
            local_factory_args("high"),
            [
                factory_args("high"),
                vec!["--setting-sources".into(), "project,local".into()]
            ]
            .concat()
        );
    }

    mod arbiter {
        use super::*;

        #[test]
        fn the_arbiter_runs_on_fable_with_read_grep_and_glob_only_and_no_setting_sources() {
            assert_eq!(ARBITER_MODEL, "fable");
            assert_eq!(
                arbiter_factory_args("high"),
                [
                    factory_args("high"),
                    vec![
                        "--setting-sources".into(),
                        String::new(),
                        "--tools".into(),
                        "Read,Grep,Glob".into(),
                    ],
                ]
                .concat()
            );
        }

        #[test]
        fn the_review_sessions_arguments_keep_the_read_tool_only() {
            assert_eq!(
                watching_factory_args("high"),
                [
                    factory_args("high"),
                    vec![
                        "--setting-sources".into(),
                        String::new(),
                        "--tools".into(),
                        "Read".into(),
                    ],
                ]
                .concat()
            );
        }
    }

    mod thread_start {
        use super::*;

        #[test]
        fn a_thread_session_runs_with_the_arbiters_flags_but_no_autocompact() {
            let mut arbiter = arbiter_factory_args("high");
            let at = arbiter.iter().position(|a| a == "--autocompact").unwrap();
            arbiter.drain(at..at + 2);
            assert_eq!(thread_factory_args("high"), arbiter);
        }

        #[test]
        fn a_thread_session_sees_no_hub() {
            use FactoryArgs::Thread;
            assert!(!sees_hub(Some(Thread)));
            assert!(!hub_flag(Some(Thread), false));
            assert!(!hub_flag(Some(Thread), true));
        }

        #[test]
        fn its_settings_are_a_seats_with_automatic_compaction_off() {
            let (curl, refusals) = (Path::new(CURL), Path::new("/s/refused"));
            let mut wanted = council_settings_json(curl, refusals);
            assert_eq!(wanted.get("autoCompactEnabled"), None);
            wanted["autoCompactEnabled"] = json!(false);
            assert_eq!(thread_settings_json(curl, refusals), wanted);
        }
    }

    mod tool_check {
        use std::io::Read as _;

        use super::*;

        const EVENTS: [Hook; 2] = [Hook::PreToolUse, Hook::PreSkillShellCommand];

        #[test]
        fn a_factory_session_asks_before_every_tool_and_skill_command_and_a_failed_hook_blocks() {
            let settings = factory_settings_json(Path::new(CURL), None);
            for event in EVENTS {
                let entries = settings["hooks"][event_name(event)].as_array().unwrap();
                assert_eq!(entries.len(), 1, "{settings}");
                assert_eq!(entries[0]["matcher"], "*");
                let hooks = entries[0]["hooks"].as_array().unwrap();
                assert_eq!(hooks.len(), 1, "{settings}");
                assert_eq!(hooks[0]["type"], "command");
                assert_eq!(hooks[0]["onFailure"], "block", "{event:?}");
            }
        }

        #[test]
        fn a_council_seats_check_blocks_when_it_fails_too() {
            let settings = council_settings_json(Path::new(CURL), Path::new("/d/s/refused"));
            for event in EVENTS {
                let hook = &settings["hooks"][event_name(event)][0]["hooks"][0];
                assert_eq!(hook["onFailure"], "block", "{event:?}");
            }
        }

        #[test]
        fn a_plain_session_and_a_relay_session_get_no_tool_check() {
            let relayed = factory_settings_around("relay it", None);
            for settings in [settings_json(Path::new(CURL)), relayed] {
                assert!(settings["hooks"]["PreSkillShellCommand"].is_null());
                assert!(settings["sandbox"].is_null());
                let hook = &settings["hooks"]["PreToolUse"][0]["hooks"][0];
                assert!(hook["onFailure"].is_null(), "{settings}");
                let command = hook["command"].as_str().unwrap();
                assert!(!command.contains("permissionDecision"), "{command}");
            }
        }

        fn unanswered(event: Hook) -> Value {
            tool_deny(event, UNANSWERED)
        }

        fn checked(event: Hook, curl: &Path, path: Option<&str>) -> Value {
            let check = command(&factory_settings_json(curl, None), event_name(event));
            let text = printed(&check, path);
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
        }

        fn printed(check: &str, path: Option<&str>) -> String {
            let mut run = std::process::Command::new("sh");
            run.arg("-c")
                .arg(check)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if let Some(path) = path {
                run.env("PATH", path);
            }
            let mut child = run.spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(br#"{"tool_name":"Read"}"#).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "the check fails");
            assert!(output.stderr.is_empty(), "the check complains");
            String::from_utf8(output.stdout).unwrap()
        }

        fn answered(event: Hook, status: &str, body: &str) -> Value {
            asked(status, body, |curl| checked(event, curl, None))
        }

        fn asked<T>(status: &str, body: &str, check: impl FnOnce(&Path) -> T) -> T {
            let dir = tempfile::tempdir().unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let curl = dir.path().join("s.curl");
            let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
            write_curl_config(&curl, &url, TOKEN).unwrap();
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut seen = Vec::new();
                let mut chunk = [0u8; 4096];
                while !String::from_utf8_lossy(&seen).contains(r#""Read"}"#) {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0, "the request ended early");
                    seen.extend_from_slice(&chunk[..n]);
                }
                stream.write_all(answer.as_bytes()).unwrap();
            });
            let printed = check(&curl);
            server.join().unwrap();
            printed
        }

        #[test]
        fn it_prints_the_daemons_allow_and_its_deny() {
            for event in EVENTS {
                let allow = tool_allow(event);
                assert_eq!(answered(event, "200 OK", &allow.to_string()), allow);
                let deny = tool_deny(event, "It's \"outside\" $HOME `x` \\ %s\n200, so no.");
                assert_eq!(answered(event, "200 OK", &deny.to_string()), deny);
            }
        }

        #[test]
        fn anything_but_a_well_formed_allow_or_deny_is_printed_as_unanswered() {
            for event in EVENTS {
                let other = EVENTS.into_iter().find(|other| *other != event).unwrap();
                let allow = tool_allow(event).to_string();
                let deny = tool_deny(event, "no").to_string();
                for (status, body) in [
                    ("200 OK", ""),
                    ("204 No Content", ""),
                    ("200 OK", "{}"),
                    ("200 OK", "allow"),
                    ("200 OK", &allow[..allow.len() - 1]),
                    ("200 OK", &format!("{allow}{allow}")),
                    ("200 OK", &format!(" {allow}")),
                    ("200 OK", &tool_allow(other).to_string()),
                    ("200 OK", &deny[..deny.len() - 1]),
                    ("500 Internal Server Error", &allow),
                    ("500 Internal Server Error", &deny),
                    ("403 Forbidden", ""),
                    ("302 Found", &allow),
                ] {
                    let printed = answered(event, status, body);
                    assert_eq!(printed, unanswered(event), "{status} {body}");
                }
            }
        }

        fn standing_in(dir: &Path, program: &str, script: &str) -> String {
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let stand_in = bin.join(program);
            std::fs::write(&stand_in, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
        }

        #[test]
        fn nothing_listening_is_tried_again_and_then_printed_as_unanswered() {
            for event in EVENTS {
                let dir = tempfile::tempdir().unwrap();
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                drop(listener);
                let curl = dir.path().join("s.curl");
                write_curl_config(&curl, &format!("http://127.0.0.1:{port}/"), TOKEN).unwrap();
                let slept = dir.path().join("slept");
                let path = standing_in(
                    dir.path(),
                    "sleep",
                    &format!("echo \"$1\" >> '{}'", slept.display()),
                );
                assert_eq!(checked(event, &curl, Some(&path)), unanswered(event));
                let waits = std::fs::read_to_string(&slept).unwrap();
                assert_eq!(waits, "1\n".repeat(HOOK_RETRIES as usize));
            }
        }

        #[test]
        fn a_post_that_times_out_is_printed_as_unanswered_without_another_try() {
            for status in ["000", "200"] {
                let dir = tempfile::tempdir().unwrap();
                let posts = dir.path().join("posts");
                let script = format!(
                    "echo \"$*\" >> '{}'; printf '%s{status}' '{}'; exit 28",
                    posts.display(),
                    tool_allow(Hook::PreToolUse)
                );
                let path = standing_in(dir.path(), "curl", &script);
                let printed = checked(Hook::PreToolUse, Path::new(CURL), Some(&path));
                assert_eq!(printed, unanswered(Hook::PreToolUse), "{status}");
                let posts = std::fs::read_to_string(&posts).unwrap();
                assert_eq!(posts.lines().count(), 1, "{posts}");
                assert!(
                    posts.contains(&format!("-m {SEAT_CHECK_SECONDS} ")),
                    "{posts}"
                );
            }
        }

        fn codex_answered(status: &str, body: &str) -> String {
            asked(status, body, |curl| {
                printed(&codex_check_command(curl), None)
            })
        }

        #[test]
        fn a_codex_builds_check_is_silent_on_an_allow_alone_and_prints_the_daemons_deny() {
            let event = Hook::PreToolUse;
            let allow = tool_allow(event).to_string();
            let deny =
                tool_deny(event, "It's \"outside\" $HOME `x` \\ %s\n200, so no.").to_string();
            assert_eq!(codex_answered("200 OK", &allow), "");
            assert_eq!(codex_answered("200 OK", &deny), deny);
            for (status, body) in [
                ("204 No Content", ""),
                ("200 OK", ""),
                ("200 OK", "allow"),
                ("200 OK", &allow[..allow.len() - 1]),
                ("200 OK", &deny[..deny.len() - 1]),
                ("500 Internal Server Error", &allow),
                ("403 Forbidden", ""),
            ] {
                let said = codex_answered(status, body);
                assert_eq!(said, unanswered(event).to_string(), "{status} {body}");
            }
        }

        #[test]
        fn a_codex_builds_check_refuses_when_its_post_fails() {
            let allow = tool_allow(Hook::PreToolUse);
            for (exit, tries) in [(28, 1), (7, HOOK_RETRIES as usize + 1)] {
                let dir = tempfile::tempdir().unwrap();
                let posts = dir.path().join("posts");
                let script = format!(
                    "echo post >> '{}'; printf '%s200' '{allow}'; exit {exit}",
                    posts.display()
                );
                standing_in(dir.path(), "sleep", "exit 0");
                let path = standing_in(dir.path(), "curl", &script);
                let said = printed(&codex_check_command(Path::new(CURL)), Some(&path));
                assert_eq!(said, unanswered(Hook::PreToolUse).to_string(), "{exit}");
                let posts = std::fs::read_to_string(&posts).unwrap();
                assert_eq!(posts.lines().count(), tries, "{exit}");
            }
        }

        #[test]
        fn the_unanswered_reason_says_so_and_to_try_again_not_to_stop() {
            for words in [
                "daemon did not answer",
                "not a refusal of the path",
                "make the same call again",
            ] {
                assert!(UNANSWERED.contains(words), "{words}");
            }
            assert!(!UNANSWERED.contains("FACTORY-STOP"), "{UNANSWERED}");
        }

        #[test]
        fn a_reach_is_kept_for_the_next_daemon_in_a_private_file_and_none_is_told_from_unreadable()
        {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("s");
            assert!(read_reach(&folder).unwrap().is_none());
            let reach = Reach {
                worktree: "/w".into(),
                sandboxed: true,
                write: vec!["/w".into()],
                closed: vec!["/w/.git".into()],
                lessons: Some("/s/skills/lessons".into()),
                read: vec!["/w".into(), "/s".into()],
                denied: vec!["/d".into()],
                hosts: vec!["beta".into()],
                suite_elsewhere: true,
            };
            write_reach(&folder, &reach).unwrap();
            assert_eq!(read_reach(&folder).unwrap(), Some(reach));
            let mode = std::fs::metadata(folder.join(REACH)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
            std::fs::write(folder.join(REACH), "{\"worktree\":").unwrap();
            assert!(read_reach(&folder).is_err());
        }

        #[test]
        fn a_reach_kept_by_an_older_build_is_read_and_its_suite_runs_in_the_session() {
            let dir = tempfile::tempdir().unwrap();
            let kept = json!({
                "worktree": "/w",
                "sandboxed": true,
                "write": ["/w"],
                "closed": [],
                "lessons": null,
                "read": ["/w"],
                "denied": [],
                "hosts": ["beta"],
            });
            std::fs::write(dir.path().join(REACH), kept.to_string()).unwrap();
            let reach = read_reach(dir.path()).unwrap().unwrap();
            assert_eq!(reach.worktree, Path::new("/w"));
            assert!(!reach.suite_elsewhere);
        }

        #[test]
        fn no_session_writes_a_reach_with_its_file_tools() {
            let mut settings = json!({});
            deny_foundry(&mut settings, Path::new("/d"));
            let denied = settings["permissions"]["deny"].as_array().unwrap();
            let rule = format!("Edit(//d/sessions/*/{REACH})");
            assert!(denied.contains(&json!(rule)), "{denied:?}");
        }
    }

    mod council_seat {
        use std::io::Read as _;

        use super::*;

        #[test]
        fn a_seat_runs_with_the_arbiters_flags_read_grep_and_glob_only_and_no_setting_sources() {
            assert_eq!(council_factory_args("max"), arbiter_factory_args("max"));
            assert_eq!(
                council_factory_args("low"),
                [
                    factory_args("low"),
                    vec![
                        "--setting-sources".into(),
                        String::new(),
                        "--tools".into(),
                        "Read,Grep,Glob".into(),
                    ],
                ]
                .concat()
            );
        }

        #[test]
        fn a_seat_sees_no_hub() {
            use FactoryArgs::Council;
            assert!(!sees_hub(Some(Council)));
            assert!(!hub_flag(Some(Council), false));
            assert!(!hub_flag(Some(Council), true));
        }

        #[test]
        fn the_seat_check_replaces_the_plain_pre_tool_use_post_and_nothing_else_changes() {
            let curl = Path::new(CURL);
            let seat = council_settings_json(curl, Path::new(REFUSALS));
            let factory = factory_settings_json(curl, None);
            let entries = seat["hooks"]["PreToolUse"].as_array().unwrap();
            assert_eq!(entries.len(), 1, "{seat}");
            assert_eq!(entries[0]["matcher"], "*", "{seat}");
            let hooks = entries[0]["hooks"].as_array().unwrap();
            assert_eq!(hooks.len(), 1, "{seat}");
            assert_eq!(hooks[0]["type"], "command");
            let check = command(&seat, "PreToolUse");
            assert_ne!(check, command(&factory, "PreToolUse"));
            assert!(check.contains(&shell_quote(CURL)), "{check}");
            assert!(check.contains(&shell_quote(REFUSALS)), "{check}");
            assert_eq!(check.matches("curl ").count(), 1, "{check}");

            let mut rest = seat.clone();
            rest["hooks"]["PreToolUse"] = factory["hooks"]["PreToolUse"].clone();
            assert_eq!(rest, factory);
            assert_eq!(factory_settings_json(curl, None), factory);
            assert_ne!(
                command(&settings_json(curl), "PreToolUse"),
                command(&seat, "PreToolUse")
            );
        }

        #[test]
        fn the_allow_and_the_deny_are_pre_tool_use_decisions() {
            assert_eq!(
                tool_allow(Hook::PreToolUse),
                json!({"hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                }})
            );
            assert_eq!(
                tool_deny(Hook::PreToolUse, "/etc/passwd is outside"),
                json!({"hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": "/etc/passwd is outside",
                }})
            );
        }

        fn unchecked() -> Value {
            tool_deny(Hook::PreToolUse, SEAT_UNCHECKED)
        }

        fn printed(text: &str) -> Value {
            serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
        }

        const REFUSALS: &str =
            "/data/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8/council-refused";

        fn lines_in(path: &Path) -> usize {
            std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
        }

        fn checked_against(status: &str, body: &str) -> (usize, Value) {
            let dir = tempfile::tempdir().unwrap();
            let refusals = dir.path().join("refused");
            let (posts, decision) = checked_noting(status, body, &refusals);
            let noted = lines_in(&refusals);
            let expected = usize::from(decision == unchecked());
            assert_eq!(noted, expected, "{status} {body}: {decision}");
            (posts, decision)
        }

        fn checked_noting(status: &str, body: &str, refusals: &Path) -> (usize, Value) {
            let dir = tempfile::tempdir().unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let curl = dir.path().join("s.curl");
            let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
            write_curl_config(&curl, &url, TOKEN).unwrap();
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let payload = r#"{"hook_event_name":"PreToolUse","tool_name":"Read"}"#;
            listener.set_nonblocking(true).unwrap();
            let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let finished = Arc::clone(&done);
            let server = std::thread::spawn(move || {
                let (mut posts, end) = (
                    0,
                    std::time::Instant::now() + std::time::Duration::from_secs(4),
                );
                while std::time::Instant::now() < end && !finished.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            let mut seen = Vec::new();
                            let mut chunk = [0u8; 4096];
                            while !String::from_utf8_lossy(&seen).contains(r#""Read"}"#) {
                                let n = stream.read(&mut chunk).unwrap();
                                assert!(n > 0, "the request ended early");
                                seen.extend_from_slice(&chunk[..n]);
                            }
                            stream.write_all(answer.as_bytes()).unwrap();
                            posts += 1;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(e) => panic!("accept: {e}"),
                    }
                }
                posts
            });
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(command(
                    &council_settings_json(&curl, refusals),
                    "PreToolUse",
                ))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(payload.as_bytes()).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            done.store(true, Ordering::SeqCst);
            assert!(output.status.success(), "the check fails");
            assert!(
                output.stderr.is_empty(),
                "{:?}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8(output.stdout).unwrap();
            (server.join().unwrap(), printed(&text))
        }

        #[test]
        fn each_unchecked_deny_adds_a_line_to_the_refusals_and_a_daemons_answer_adds_none() {
            let dir = tempfile::tempdir().unwrap();
            let refusals = dir.path().join("refused");
            checked_noting("500 Internal Server Error", "", &refusals);
            checked_noting("200 OK", "allow", &refusals);
            assert_eq!(lines_in(&refusals), 2);
            checked_noting(
                "200 OK",
                &tool_allow(Hook::PreToolUse).to_string(),
                &refusals,
            );
            checked_noting(
                "200 OK",
                &tool_deny(Hook::PreToolUse, "outside").to_string(),
                &refusals,
            );
            assert_eq!(lines_in(&refusals), 2);
        }

        #[test]
        fn the_check_gives_the_daemon_the_seconds_the_walk_is_held_under() {
            let command = check_command(
                Path::new("curl"),
                Hook::PreToolUse,
                SEAT_UNCHECKED,
                Some(Path::new("refused")),
            );
            assert!(
                command.contains(&format!(" -m {SEAT_CHECK_SECONDS} ")),
                "{command}"
            );
        }

        #[test]
        fn an_unchecked_deny_appends_the_line_the_daemon_writes_for_a_refusal() {
            let dir = tempfile::tempdir().unwrap();
            let refusals = dir.path().join("refused");
            checked_noting("500 Internal Server Error", "", &refusals);
            checked_noting("200 OK", "allow", &refusals);
            assert_eq!(
                std::fs::read_to_string(&refusals).unwrap(),
                crate::sessions::factory::SEAT_REFUSAL.repeat(2)
            );
        }

        #[test]
        fn a_refusals_file_that_cannot_be_written_still_leaves_the_deny_printed() {
            let dir = tempfile::tempdir().unwrap();
            let refusals = dir.path().join("missing").join("refused");
            let (_, decision) = checked_noting("500 Internal Server Error", "", &refusals);
            assert_eq!(decision, unchecked());
            assert!(!refusals.exists());
        }

        #[test]
        fn the_check_prints_the_daemons_allow_when_it_answers_the_allow() {
            let (posts, decision) =
                checked_against("200 OK", &tool_allow(Hook::PreToolUse).to_string());
            assert_eq!(posts, 1);
            assert_eq!(decision, tool_allow(Hook::PreToolUse));
        }

        #[test]
        fn the_check_prints_the_daemons_deny_with_its_reason() {
            let deny = tool_deny(
                Hook::PreToolUse,
                "/etc/passwd is outside the seat's workspace",
            );
            let (posts, decision) = checked_against("200 OK", &deny.to_string());
            assert_eq!(posts, 1);
            assert_eq!(decision, deny);
        }

        #[test]
        fn the_check_denies_on_a_server_error_whatever_its_body() {
            for body in [String::new(), tool_allow(Hook::PreToolUse).to_string()] {
                let (posts, decision) = checked_against("500 Internal Server Error", &body);
                assert_eq!(posts, 1, "{body}");
                assert_eq!(decision, unchecked(), "{body}");
            }
        }

        #[test]
        fn the_check_denies_when_the_daemon_answers_no_body_or_another_one() {
            for (status, body) in [
                ("204 No Content", String::new()),
                ("200 OK", String::new()),
                ("200 OK", "allow".to_owned()),
                ("200 OK", format!("{} ", tool_allow(Hook::PreToolUse))),
                ("200 OK", format!("x{}", tool_allow(Hook::PreToolUse))),
                (
                    "200 OK",
                    json!({"hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": "ask",
                    }})
                    .to_string(),
                ),
                ("403 Forbidden", tool_allow(Hook::PreToolUse).to_string()),
                ("201 Created", tool_allow(Hook::PreToolUse).to_string()),
            ] {
                let (posts, decision) = checked_against(status, &body);
                assert_eq!(posts, 1, "{status} {body}");
                assert_eq!(decision, unchecked(), "{status} {body}");
            }
        }

        #[test]
        fn the_check_denies_while_nothing_listens_after_the_retries() {
            let dir = tempfile::tempdir().unwrap();
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let curl = dir.path().join("s.curl");
            let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
            write_curl_config(&curl, &url, TOKEN).unwrap();
            let bin = dir.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let slept = dir.path().join("slept");
            let stub = bin.join("sleep");
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\necho \"$1\" >> {}\n",
                    shell_quote(&slept.to_string_lossy())
                ),
            )
            .unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

            let refusals = dir.path().join("refused");
            let started = std::time::Instant::now();
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(command(
                    &council_settings_json(&curl, &refusals),
                    "PreToolUse",
                ))
                .env("PATH", path)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin
                .write_all(br#"{"hook_event_name":"PreToolUse","tool_name":"Read"}"#)
                .unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();

            assert!(output.status.success(), "the check fails");
            assert_eq!(
                printed(&String::from_utf8(output.stdout).unwrap()),
                unchecked()
            );
            assert_eq!(
                std::fs::read_to_string(&slept).unwrap(),
                "1\n".repeat(HOOK_RETRIES as usize),
                "the post was not tried again"
            );
            assert_eq!(lines_in(&refusals), 1);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "{:?}",
                started.elapsed()
            );
        }

        #[test]
        fn the_unchecked_reason_is_true_of_a_seat_and_of_a_director_session() {
            assert!(SEAT_UNCHECKED.contains("refused"), "{SEAT_UNCHECKED}");
            assert!(
                SEAT_UNCHECKED.contains("only inside the folders Foundry gave it"),
                "{SEAT_UNCHECKED}"
            );
            for of_a_seat_alone in ["council", "seat", "message"] {
                assert!(
                    !SEAT_UNCHECKED.contains(of_a_seat_alone),
                    "{SEAT_UNCHECKED}"
                );
            }
        }
    }

    mod skills_hub {
        use std::os::unix::fs::symlink;

        use super::*;
        use crate::sessions::factory::FactoryArgs;

        fn folder_rule(verb: &str, path: &Path) -> String {
            format!("{verb}(/{}/**)", path.display())
        }

        fn list(settings: &Value, key: &str) -> Vec<String> {
            settings["permissions"][key]
                .as_array()
                .map(|rules| {
                    rules
                        .iter()
                        .map(|rule| rule.as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        }

        fn skill(dir: &Path, name: &str) {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(
                dir.join(name).join("SKILL.md"),
                "---\ndescription: d\n---\n",
            )
            .unwrap();
        }

        struct Hub {
            _dir: tempfile::TempDir,
            root: PathBuf,
            home: PathBuf,
            data: PathBuf,
            elsewhere: PathBuf,
        }

        fn find(home: &Path) -> Option<crate::skills::hub::Listed> {
            crate::skills::hub::find(Some(home.as_os_str().to_owned()))
        }

        fn hub() -> Hub {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let home = root.join("home");
            let data = root.join("data");
            let elsewhere = root.join("elsewhere");
            let real = root.join("real-hub");
            skill(&real, "plain");
            skill(&elsewhere, "linked");
            symlink(elsewhere.join("linked"), real.join("linked")).unwrap();
            std::fs::create_dir_all(home.join(".claude")).unwrap();
            symlink(&real, home.join(".claude/skills")).unwrap();
            Hub {
                _dir: dir,
                root,
                home,
                data,
                elsewhere,
            }
        }

        #[test]
        fn the_hub_flag_follows_ms1s_table_row_by_row() {
            use FactoryArgs::{Arbiter, Local, Watching};
            assert!(sees_hub(Some(Local)));
            assert!(sees_hub(None));
            assert!(!sees_hub(Some(Watching)));
            assert!(!sees_hub(Some(Arbiter)));

            assert!(hub_flag(Some(Local), false));
            assert!(hub_flag(Some(Local), true));
            assert!(!hub_flag(None, false));
            assert!(hub_flag(None, true));
            assert!(!hub_flag(Some(Watching), false));
            assert!(!hub_flag(Some(Watching), true));
            assert!(!hub_flag(Some(Arbiter), false));
            assert!(!hub_flag(Some(Arbiter), true));
        }

        #[test]
        fn the_folder_form_of_allow_read_and_deny_edit_write_double_slash_rules() {
            let mut settings = json!({});
            allow_read_folder(&mut settings, Path::new("/a/b[1]"));
            deny_edit(&mut settings, Path::new("/a/b[1]"));
            deny_edit(&mut settings, Path::new("/a/b[1]"));
            assert_eq!(list(&settings, "allow"), ["Read(//a/b\\[1\\]/**)"]);
            assert_eq!(list(&settings, "deny"), ["Edit(//a/b\\[1\\]/**)"]);
        }

        #[test]
        fn no_hub_means_nothing_is_staged() {
            let h = hub();
            let none = hub_seen(&h.data, find(&h.root.join("nowhere"))).unwrap();
            assert!(none.is_none());
            assert!(!h.data.join("hub-stage").exists());
            std::fs::create_dir_all(h.root.join("filehome/.claude")).unwrap();
            std::fs::write(h.root.join("filehome/.claude/skills"), "x").unwrap();
            let file = hub_seen(&h.data, find(&h.root.join("filehome"))).unwrap();
            assert!(file.is_none());
            assert!(!h.data.join("hub-stage").exists());
        }

        #[test]
        fn the_hub_paths_are_the_stage_the_hub_both_ways_and_each_source_but_never_a_parent() {
            let h = hub();
            let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
            let stage = std::fs::canonicalize(&h.data).unwrap().join("hub-stage");
            assert_eq!(seen.stage, stage);
            let hub = h.home.join(".claude/skills");
            let resolved = h.root.join("real-hub");
            for path in [&stage, &hub, &resolved] {
                assert!(seen.folders.contains(path), "{path:?} {:?}", seen.folders);
            }
            assert_eq!(
                std::fs::read_link(stage.join(".claude/skills")).unwrap(),
                hub
            );
            let sources = [h.elsewhere.join("linked"), resolved.join("plain")];
            for source in &sources {
                assert!(
                    seen.sources.contains(source),
                    "{source:?} {:?}",
                    seen.sources
                );
            }
            let mut settings = json!({});
            hub_permissions(&mut settings, &seen, &h.root.join("elsewhere-worktree"));
            let allow = list(&settings, "allow");
            let deny = list(&settings, "deny");
            for path in seen.folders.iter().chain(&seen.sources) {
                assert!(
                    allow.contains(&folder_rule("Read", path)),
                    "{path:?} {allow:?}"
                );
                assert!(
                    deny.contains(&folder_rule("Edit", path)),
                    "{path:?} {deny:?}"
                );
            }
            for parent in [&h.home, &h.home.join(".claude"), &h.root, &h.elsewhere] {
                assert!(
                    !allow.contains(&folder_rule("Read", parent)),
                    "{parent:?} {allow:?}"
                );
                assert!(
                    !deny.contains(&folder_rule("Edit", parent)),
                    "{parent:?} {deny:?}"
                );
            }
            assert!(settings["permissions"]["additionalDirectories"].is_null());
        }

        #[test]
        fn a_skill_kept_in_codexs_folder_is_read_and_all_beside_it_stays_denied() {
            let h = hub();
            let codex = h.home.join(".codex");
            let skill = codex.join("skills/kept");
            for made in [&skill, &codex.join("skills/other"), &codex.join("sessions")] {
                std::fs::create_dir_all(made).unwrap();
            }
            std::fs::write(codex.join("config.toml"), "x").unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: kept\ndescription: d\n---\n",
            )
            .unwrap();
            let worktree = h.root.join("elsewhere-worktree");
            let denies = |seen: &crate::skills::hub::Seen| {
                let mut settings = json!({});
                deny_read(&mut settings, &codex, &worktree, Some(seen));
                list(&settings, "deny")
            };
            let both = |path: &Path| [permission_rule("Read", path, ""), folder_rule("Read", path)];

            let without = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
            assert_eq!(denies(&without), both(&codex));

            symlink(&skill, h.root.join("real-hub/kept")).unwrap();
            let with = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
            assert!(with.sources.contains(&skill), "{:?}", with.sources);
            let shut = ["auth.json", "config.toml", "sessions", "skills/other"];
            let shut: Vec<String> = shut
                .iter()
                .flat_map(|name| both(&codex.join(name)))
                .collect();
            assert_eq!(denies(&with), shut);
        }

        #[test]
        fn a_skill_kept_in_a_linked_codex_folder_is_read_and_all_beside_it_stays_denied() {
            let h = hub();
            let real = h.root.join("codex-config");
            let skill = real.join("skills/kept");
            for made in [&skill, &real.join("sessions")] {
                std::fs::create_dir_all(made).unwrap();
            }
            std::fs::write(real.join("config.toml"), "x").unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: kept\ndescription: d\n---\n",
            )
            .unwrap();
            let codex = h.home.join(".codex");
            symlink(&real, &codex).unwrap();
            symlink(&skill, h.root.join("real-hub/kept")).unwrap();
            let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
            assert!(seen.sources.contains(&skill), "{:?}", seen.sources);

            let mut settings = json!({});
            deny_read(
                &mut settings,
                &codex,
                &h.root.join("elsewhere-worktree"),
                Some(&seen),
            );

            let of_real: Vec<String> = list(&settings, "deny")
                .into_iter()
                .filter(|rule| rule.contains("codex-config"))
                .collect();
            let shut: Vec<String> = ["auth.json", "config.toml", "sessions"]
                .iter()
                .map(|name| real.join(name))
                .flat_map(|path| {
                    [
                        permission_rule("Read", &path, ""),
                        folder_rule("Read", &path),
                    ]
                })
                .collect();
            assert_eq!(of_real, shut);
        }

        #[test]
        fn a_worktree_inside_the_git_work_tree_holding_a_source_gets_no_deny_for_it() {
            let h = hub();
            let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
            std::fs::write(h.elsewhere.join(".git"), "gitdir: x").unwrap();
            let worktree = h.elsewhere.join("trees/one");
            std::fs::create_dir_all(&worktree).unwrap();
            let mut settings = json!({});

            hub_permissions(&mut settings, &seen, &worktree);

            let (allow, deny) = (list(&settings, "allow"), list(&settings, "deny"));
            let drained = h.elsewhere.join("linked");
            let kept = h.root.join("real-hub/plain");
            assert!(allow.contains(&folder_rule("Read", &drained)), "{allow:?}");
            assert!(!deny.contains(&folder_rule("Edit", &drained)), "{deny:?}");
            assert!(allow.contains(&folder_rule("Read", &kept)), "{allow:?}");
            assert!(deny.contains(&folder_rule("Edit", &kept)), "{deny:?}");
            assert!(deny.contains(&folder_rule("Edit", &seen.stage)), "{deny:?}");
        }
    }

    mod sandbox {
        use std::os::unix::fs::symlink;

        use foundry_proto::settings::Machine;

        use super::*;

        struct Machinery {
            _dir: tempfile::TempDir,
            root: PathBuf,
            data: PathBuf,
            worktree: PathBuf,
            clone: PathBuf,
            own: PathBuf,
            folder: PathBuf,
        }

        fn machinery() -> Machinery {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let data = root.join("data");
            let clone = data.join("clones/p.git");
            let own = clone.join("worktrees/tree");
            let worktree = data.join("worktrees/p/w");
            for made in [&own, &worktree, &clone.join("objects"), &clone.join("refs")] {
                std::fs::create_dir_all(made).unwrap();
            }
            std::fs::write(
                worktree.join(".git"),
                format!("gitdir: {}\n", own.display()),
            )
            .unwrap();
            std::fs::write(own.join("commondir"), "../..\n").unwrap();
            std::fs::write(own.join("gitdir"), "x\n").unwrap();
            Machinery {
                _dir: dir,
                folder: data.join("sessions/s"),
                root,
                data,
                worktree,
                clone,
                own,
            }
        }

        impl Machinery {
            fn bounds(&self) -> Bounds<'_> {
                Bounds {
                    worktree: &self.worktree,
                    folder: &self.folder,
                    data: &self.data,
                    clone: &self.clone,
                    credentials: &[],
                    seen: None,
                    machines: &[],
                    names: &[],
                }
            }

            fn settings(&self) -> Value {
                block(&sandbox(&self.bounds()).unwrap())
            }

            fn refused(&self) -> String {
                match sandbox(&self.bounds()) {
                    Err(SessionError::Refused(why)) => why,
                    other => panic!("{other:?}"),
                }
            }
        }

        fn block(sandbox: &Sandbox) -> Value {
            factory_settings_json(Path::new("/d/s.curl"), Some(sandbox))["sandbox"].clone()
        }

        fn list(settings: &Value, group: &str, key: &str) -> Vec<String> {
            settings[group][key]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry.as_str().unwrap().to_owned())
                .collect()
        }

        fn sorted(mut paths: Vec<String>) -> Vec<String> {
            paths.sort();
            paths
        }

        fn texts(paths: &[PathBuf]) -> Vec<String> {
            sorted(paths.iter().map(|p| p.display().to_string()).collect())
        }

        fn may_write(settings: &Value, path: &Path) -> bool {
            let under = |key: &str| {
                list(settings, "filesystem", key)
                    .iter()
                    .any(|root| path.starts_with(root))
            };
            under("allowWrite") && !under("denyWrite")
        }

        fn may_read(settings: &Value, path: &Path) -> bool {
            let depth = |key: &str| {
                list(settings, "filesystem", key)
                    .iter()
                    .filter(|root| path.starts_with(root))
                    .map(String::len)
                    .max()
                    .unwrap_or(0)
            };
            depth("denyRead") <= depth("allowRead")
        }

        fn machine(name: &str, address: &str) -> Machine {
            Machine {
                id: MachineId::random(),
                name: name.into(),
                address: address.into(),
                key: foundry_proto::hex::Hex::default(),
            }
        }

        #[test]
        fn a_sandboxed_kind_must_run_bash_in_the_sandbox_and_keeps_the_permission_hook() {
            let m = machinery();
            let given = sandbox(&m.bounds()).unwrap();
            let curl = Path::new("/d/s.curl");
            let settings = factory_settings_json(curl, Some(&given));
            let block = &settings["sandbox"];
            assert_eq!(block["enabled"], true);
            assert_eq!(block["failIfUnavailable"], true);
            assert_eq!(block["allowUnsandboxedCommands"], false);
            assert_eq!(block["excludedCommands"], json!([]));

            let mut rest = settings.clone();
            rest.as_object_mut().unwrap().remove("sandbox");
            assert_eq!(rest, factory_settings_json(curl, None));
            assert!(settings["hooks"]["PermissionRequest"].is_array());
        }

        #[test]
        fn a_sandboxed_kinds_commands_may_still_read_proc() {
            let settings = machinery().settings();
            assert!(!list(&settings, "filesystem", "denyRead").is_empty());
            assert!(may_read(&settings, Path::new("/proc/self/environ")));
            assert!(may_read(&settings, Path::new("/proc/cpuinfo")));
        }

        #[test]
        fn every_other_kind_has_no_sandbox_block() {
            let curl = Path::new("/d/s.curl");
            for settings in [
                settings_json(curl),
                factory_settings_json(curl, None),
                council_settings_json(curl, Path::new("/d/refusals")),
                factory_settings_around("true", None),
            ] {
                assert!(settings.get("sandbox").is_none(), "{settings}");
            }
        }

        #[test]
        fn the_write_lists_are_exactly_sp2s() {
            let m = machinery();
            let settings = m.settings();
            assert_eq!(
                sorted(list(&settings, "filesystem", "allowWrite")),
                texts(&[
                    m.worktree.clone(),
                    m.clone.join("objects"),
                    m.clone.join("refs"),
                    m.clone.join("logs"),
                    m.own.clone(),
                    m.folder.join("gh"),
                    m.folder.join("tmp"),
                    m.data.join("cache"),
                ])
            );
            assert_eq!(
                sorted(list(&settings, "filesystem", "denyWrite")),
                texts(&[
                    m.worktree.join(".claude"),
                    m.worktree.join(".codex"),
                    m.worktree.join(".agents"),
                    m.worktree.join(".git"),
                    m.clone.join("objects/info"),
                    m.clone.join("refs/replace"),
                    m.own.join("commondir"),
                    m.own.join("gitdir"),
                    m.own.join("config.worktree"),
                    m.folder.join("skills/lessons"),
                    m.folder.join("skills/lessons-delivered"),
                ])
            );
        }

        #[test]
        fn a_session_cannot_write_the_clones_config_another_worktree_or_a_tools_home_cache() {
            let m = machinery();
            let settings = m.settings();
            let home = m.root.join("home");
            for closed in [
                m.clone.join("config"),
                m.clone.join("hooks/pre-push"),
                m.clone.join("info/attributes"),
                m.clone.join("packed-refs"),
                m.clone.join("shallow"),
                m.clone.join("commondir"),
                m.clone.join("worktrees/other/HEAD"),
                m.data.join("worktrees/p/other/a"),
                m.data.join("foundry.db"),
                home.join(".cargo/bin/cargo"),
                home.join(".npm/_cacache/x"),
                home.join("go/bin/x"),
                home.join(".cache/pip/x"),
                home.join("Library/Caches/x"),
                home.join(".zshrc"),
            ] {
                assert!(!may_write(&settings, &closed), "{}", closed.display());
            }
            for open in [
                m.worktree.join("src/main.rs"),
                m.clone.join("refs/heads/b"),
                m.clone.join("objects/ab/c"),
                m.own.join("HEAD"),
                m.data.join("cache/cargo/registry/x"),
            ] {
                assert!(may_write(&settings, &open), "{}", open.display());
            }
        }

        #[test]
        fn a_session_writes_its_gh_and_tmp_folders_and_none_of_its_other_entries() {
            let m = machinery();
            let settings = m.settings();
            for entry in [
                "factory",
                "workspace",
                "gate",
                "asked-by-comment",
                "messages/a.md",
                "skills/lessons/a.md",
                "skills/lessons-delivered/a.md",
            ] {
                assert!(!may_write(&settings, &m.folder.join(entry)), "{entry}");
            }
            for entry in ["gh/config.yml", "tmp/a"] {
                assert!(may_write(&settings, &m.folder.join(entry)), "{entry}");
            }
            for made in ["gh", "tmp"] {
                assert_eq!(mode(&m.folder.join(made)), 0o700, "{made}");
            }
            assert_eq!(mode(&m.data.join("cache")), 0o700);
        }

        #[test]
        fn bash_cannot_write_the_worktrees_claude_settings_or_skills() {
            let m = machinery();
            let settings = m.settings();
            for entry in [
                ".claude/settings.json",
                ".claude/settings.local.json",
                ".claude/skills/x/SKILL.md",
                ".git",
            ] {
                assert!(!may_write(&settings, &m.worktree.join(entry)), "{entry}");
            }
        }

        #[test]
        fn bash_cannot_write_the_worktrees_codex_or_agents_folder() {
            let m = machinery();
            let settings = m.settings();
            for entry in [
                ".codex/config.toml",
                ".codex/hooks.json",
                ".agents/skills/x/SKILL.md",
            ] {
                assert!(!may_write(&settings, &m.worktree.join(entry)), "{entry}");
            }
            assert!(may_write(&settings, &m.worktree.join("AGENTS.md")));
        }

        #[test]
        fn a_codex_folder_that_is_a_link_is_closed_where_it_stands_and_where_it_leads() {
            for name in [".codex", ".agents"] {
                let m = machinery();
                let real = m.worktree.join("shared");
                std::fs::create_dir(&real).unwrap();
                symlink("shared", m.worktree.join(name)).unwrap();
                let closed = list(&m.settings(), "filesystem", "denyWrite");
                for path in [real, m.worktree.join(name)] {
                    assert!(closed.contains(&path.display().to_string()), "{closed:?}");
                }
            }
        }

        #[test]
        fn a_claude_folder_that_is_a_link_is_closed_where_it_stands_and_where_it_leads() {
            let m = machinery();
            let real = m.worktree.join("shared");
            std::fs::create_dir(&real).unwrap();
            symlink("shared", m.worktree.join(".claude")).unwrap();
            let closed = list(&m.settings(), "filesystem", "denyWrite");
            for path in [real, m.worktree.join(".claude")] {
                assert!(closed.contains(&path.display().to_string()), "{closed:?}");
            }
        }

        #[test]
        fn each_missing_closed_path_is_made_before_the_start() {
            let m = machinery();
            m.settings();
            for folder in [
                m.worktree.join(".claude"),
                m.worktree.join(".codex"),
                m.worktree.join(".agents"),
                m.clone.join("objects/info"),
                m.clone.join("refs/replace"),
                m.folder.join("skills/lessons"),
                m.folder.join("skills/lessons-delivered"),
            ] {
                assert_eq!(
                    std::fs::read_dir(&folder).unwrap().count(),
                    0,
                    "{}",
                    folder.display()
                );
            }
            let config = m.own.join("config.worktree");
            assert_eq!(std::fs::read(config).unwrap(), b"");
        }

        #[test]
        fn a_closed_path_that_exists_is_left_as_it_is() {
            let m = machinery();
            let kept = [
                m.worktree.join(".claude/settings.json"),
                m.clone.join("objects/info/alternates"),
                m.clone.join("refs/replace/a"),
                m.own.join("config.worktree"),
            ];
            for path in &kept {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "mine").unwrap();
            }
            m.settings();
            for path in &kept {
                assert_eq!(std::fs::read(path).unwrap(), b"mine", "{}", path.display());
            }
            assert_eq!(std::fs::read(m.own.join("gitdir")).unwrap(), b"x\n");
            assert_eq!(std::fs::read(m.own.join("commondir")).unwrap(), b"../..\n");
        }

        #[test]
        fn a_shared_write_root_an_earlier_session_turned_into_a_link_refuses_the_start() {
            for root in ["clones/p.git/refs", "clones/p.git/logs", "cache"] {
                let m = machinery();
                let path = m.data.join(root);
                let _ = std::fs::remove_dir_all(&path);
                let outside = m.root.join("outside");
                std::fs::create_dir(&outside).unwrap();
                symlink(&outside, &path).unwrap();
                let why = m.refused();
                assert!(why.contains(&path.display().to_string()), "{why}");
                assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
            }
        }

        #[test]
        fn a_worktree_whose_git_file_leads_out_of_the_projects_clone_refuses_the_start() {
            let m = machinery();
            let other = m.data.join("clones/other.git/worktrees/tree");
            std::fs::create_dir_all(&other).unwrap();
            for target in [&other, &m.clone, &m.root.join("gone")] {
                std::fs::write(
                    m.worktree.join(".git"),
                    format!("gitdir: {}\n", target.display()),
                )
                .unwrap();
                let why = m.refused();
                assert!(why.contains("clone"), "{why}");
            }
            std::fs::write(m.worktree.join(".git"), "nonsense").unwrap();
            assert!(m.refused().contains("clone"));
        }

        #[test]
        fn a_worktree_with_no_git_file_gets_no_write_root_in_the_clone() {
            let m = machinery();
            std::fs::remove_file(m.worktree.join(".git")).unwrap();
            let settings = m.settings();
            assert!(!may_write(&settings, &m.clone.join("refs/heads/a")));
            assert!(may_write(&settings, &m.worktree.join("a")));
        }

        #[test]
        fn foundrys_home_is_closed_to_reads_but_for_what_the_session_works_with() {
            let m = machinery();
            let settings = m.settings();
            for closed in [
                "foundry.db",
                "secrets.json",
                "sessions/s.given",
                "sessions/other/tmp/a",
                "worktrees/p/other/a",
                "clones/other.git/config",
                "accounts/a/.credentials.json",
            ] {
                assert!(!may_read(&settings, &m.data.join(closed)), "{closed}");
            }
            for open in [
                "sessions/s/messages/a.md",
                "worktrees/p/w/a",
                "clones/p.git/config",
                "cache/cargo/a",
                "git-askpass",
            ] {
                assert!(may_read(&settings, &m.data.join(open)), "{open}");
            }
        }

        #[test]
        fn a_credential_path_is_closed_where_it_leads() {
            let m = machinery();
            let real = m.root.join("dotfiles/ssh");
            std::fs::create_dir_all(&real).unwrap();
            let home = m.root.join("home");
            std::fs::create_dir(&home).unwrap();
            symlink(&real, home.join(".ssh")).unwrap();
            let credentials = [home.join(".ssh"), home.join(".netrc")];
            let given = sandbox(&Bounds {
                credentials: &credentials,
                ..m.bounds()
            })
            .unwrap();
            let closed = list(&block(&given), "filesystem", "denyRead");
            for path in [real, home.join(".netrc")] {
                assert!(closed.contains(&path.display().to_string()), "{closed:?}");
            }
        }

        #[test]
        fn the_hub_is_read_and_not_written_but_for_the_repos_own_skill_sources() {
            let m = machinery();
            let own = m.worktree.join("skills/mine");
            let elsewhere = m.root.join("elsewhere/skill");
            let stage = m.data.join("hub-stage");
            for dir in [&own, &elsewhere, &stage] {
                std::fs::create_dir_all(dir).unwrap();
            }
            let seen = crate::skills::hub::Seen {
                stage: stage.clone(),
                folders: vec![stage.clone()],
                sources: vec![own.clone(), elsewhere.clone()],
                skills: Vec::new(),
            };
            let given = sandbox(&Bounds {
                seen: Some(&seen),
                ..m.bounds()
            })
            .unwrap();
            let settings = block(&given);
            let closed = list(&settings, "filesystem", "denyWrite");
            for path in [&stage, &elsewhere] {
                assert!(closed.contains(&path.display().to_string()), "{closed:?}");
                assert!(may_read(&settings, path), "{}", path.display());
            }
            assert!(may_write(&settings, &own.join("SKILL.md")));
        }

        #[test]
        fn the_network_list_holds_each_machines_address_and_name_and_never_localhost() {
            let m = machinery();
            let machines = [
                machine("mac", "100.64.0.1"),
                machine("w1", "100.64.0.2"),
                machine("localhost", ""),
            ];
            let given = sandbox(&Bounds {
                machines: &machines,
                ..m.bounds()
            })
            .unwrap();
            let settings = block(&given);
            assert_eq!(
                sorted(list(&settings, "network", "deniedDomains")),
                ["100.64.0.1", "100.64.0.2", "mac", "w1"]
            );
            assert_eq!(settings["network"]["allowLocalBinding"], true);

            let none = m.settings();
            assert_eq!(none["network"]["deniedDomains"], json!([]));
            assert_eq!(none["network"]["allowLocalBinding"], true);
        }

        #[test]
        fn the_network_list_adds_the_names_tailscale_gives_the_machines_once_each() {
            let m = machinery();
            let machines = [machine("renamed", "100.64.0.1")];
            let names = ["renamed", "box", "box.tail1.ts.net", "", "localhost"].map(str::to_owned);
            let given = sandbox(&Bounds {
                machines: &machines,
                names: &names,
                ..m.bounds()
            })
            .unwrap();
            assert_eq!(
                list(&block(&given), "network", "deniedDomains"),
                ["100.64.0.1", "renamed", "box", "box.tail1.ts.net"]
            );
        }

        const LINUX_FOLDER: &str =
            "/home/ubuntu/.local/share/foundry/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8";

        #[test]
        fn a_temporary_folder_too_long_for_the_sandboxs_sockets_gets_a_short_name() {
            let link = short_tmp_in(Path::new(LINUX_FOLDER), Path::new("/tmp")).unwrap();
            assert_eq!(
                link,
                Path::new("/tmp/foundry-67e55044-10b1-426f-9247-bb680e5fe0c8")
            );
            let socket = format!("{}/claude-socks-0123456789abcdef.sock", link.display());
            assert!(socket.len() <= 107, "{socket}");
        }

        #[test]
        fn a_temporary_folder_is_named_short_only_past_the_socket_limit() {
            let socket = "/tmp/claude-socks-0123456789abcdef.sock".len();
            let fits = format!("/{}", "a".repeat(107 - socket - 1));
            assert_eq!(short_tmp_in(Path::new(&fits), Path::new("/tmp")), None);
            let over = format!("{fits}a");
            assert!(short_tmp_in(Path::new(&over), Path::new("/tmp")).is_some());
        }

        #[test]
        fn a_short_name_leads_to_the_sessions_own_temporary_folder_until_removed() {
            let m = machinery();
            let tmp = private_dir(&m.folder.join(TMP)).unwrap();
            let short = m.root.join("short");
            for _ in 0..2 {
                make_short_tmp(&short, &tmp).unwrap();
                assert_eq!(std::fs::canonicalize(&short).unwrap(), tmp);
            }
            std::fs::write(short.join("kept"), "x").unwrap();
            assert!(tmp.join("kept").exists());
            remove_short_tmp(&short, &tmp).unwrap();
            assert!(std::fs::symlink_metadata(&short).is_err());
            assert!(tmp.join("kept").exists());
            remove_short_tmp(&short, &tmp).unwrap();
        }

        #[test]
        fn a_short_name_leads_to_the_same_folder_when_the_root_is_mounted_elsewhere() {
            let m = machinery();
            let tmp = private_dir(&m.folder.join(TMP)).unwrap();
            let short = m.root.join("short");
            make_short_tmp(&short, &tmp).unwrap();
            let under = |path: &Path| m.root.join("newroot").join(path.strip_prefix("/").unwrap());
            std::fs::create_dir_all(under(&tmp)).unwrap();
            symlink(std::fs::read_link(&short).unwrap(), under(&short)).unwrap();
            assert_eq!(std::fs::canonicalize(under(&short)).unwrap(), under(&tmp));
        }

        #[test]
        fn a_short_name_in_a_linked_folder_leads_to_the_sessions_own_temporary_folder() {
            let m = machinery();
            let tmp = private_dir(&m.folder.join(TMP)).unwrap();
            let deep = private_dir(&m.root.join("a/b/c")).unwrap();
            symlink(&deep, m.root.join("linked")).unwrap();
            let short = m.root.join("linked/short");
            make_short_tmp(&short, &tmp).unwrap();
            assert_eq!(std::fs::canonicalize(&short).unwrap(), tmp);
        }

        #[test]
        fn a_short_name_held_by_anything_but_the_sessions_link_is_refused_and_left() {
            let m = machinery();
            let tmp = private_dir(&m.folder.join(TMP)).unwrap();
            let (link, dir, file) = (m.root.join("l"), m.root.join("d"), m.root.join("f"));
            symlink(&m.worktree, &link).unwrap();
            private_dir(&dir).unwrap();
            std::fs::write(&file, "x").unwrap();
            for held in [&link, &dir, &file] {
                let refused = make_short_tmp(held, &tmp);
                assert!(
                    matches!(refused, Err(SessionError::Refused(_))),
                    "{held:?} {refused:?}"
                );
                remove_short_tmp(held, &tmp).unwrap();
                assert!(std::fs::symlink_metadata(held).is_ok(), "{held:?}");
            }
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_long_temporary_folder_gets_a_short_name_and_no_write_root_beyond_sp2s() {
            let m = machinery();
            let folder = m
                .data
                .join("a".repeat(40))
                .join(foundry_proto::ids::SessionId::random().to_string());
            let short = short_tmp(&folder).unwrap();
            let given = sandbox(&Bounds {
                folder: &folder,
                ..m.bounds()
            })
            .unwrap();
            assert_eq!(
                std::fs::canonicalize(&short).unwrap(),
                std::fs::canonicalize(folder.join(TMP)).unwrap()
            );
            assert_eq!(
                sorted(list(&block(&given), "filesystem", "allowWrite")),
                texts(&[
                    m.worktree.clone(),
                    m.clone.join("objects"),
                    m.clone.join("refs"),
                    m.clone.join("logs"),
                    m.own.clone(),
                    folder.join("gh"),
                    folder.join("tmp"),
                    m.data.join("cache"),
                ])
            );
            crate::sessions::factory::remove_folder(&folder).unwrap();
            assert!(std::fs::symlink_metadata(&short).is_err());
            assert!(!folder.exists());
        }

        mod credential_links {
            use super::*;

            #[test]
            fn the_folders_that_hold_only_credentials_are_searched() {
                let mut searched: Vec<&str> = searched_credentials().collect();
                searched.sort_unstable();
                assert_eq!(
                    searched,
                    [
                        ".aws",
                        ".azure",
                        ".config/gcloud",
                        ".config/gh",
                        ".gnupg",
                        ".kube",
                        ".ssh",
                    ]
                );
            }

            #[test]
            fn every_other_home_place_is_named_as_left_out() {
                for left_out in NOT_SEARCHED {
                    let inside_one = searched_credentials()
                        .any(|folder| Path::new(left_out).starts_with(folder));
                    assert!(
                        HOME_CREDENTIALS.contains(&left_out) || inside_one,
                        "{left_out} is not a credential place"
                    );
                }
                for path in HOME_CREDENTIALS {
                    assert_ne!(
                        searched_credentials().any(|folder| folder == path),
                        NOT_SEARCHED.contains(&path),
                        "{path}"
                    );
                }
            }
        }

        #[test]
        fn the_credential_paths_are_sp4s_home_and_claude_code_lists() {
            let home = Path::new("/home/t");
            let account = PathBuf::from("/data/accounts/a");
            let paths = credential_paths(home, std::slice::from_ref(&account));
            let mut wanted: Vec<PathBuf> = [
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
                ".zsh_sessions",
                ".sh_history",
                ".local/share/fish/fish_history",
                ".claude.json",
                ".claude/.credentials.json",
                ".claude/projects",
                ".codex",
            ]
            .map(|path| home.join(path))
            .to_vec();
            if cfg!(target_os = "macos") {
                wanted.extend(
                    [
                        "Library/Keychains",
                        "Library/Cookies",
                        "Library/Application Support/Google/Chrome",
                        "Library/Application Support/Chromium",
                        "Library/Application Support/BraveSoftware",
                        "Library/Application Support/Microsoft Edge",
                        "Library/Application Support/Firefox",
                        "Library/Application Support/Arc",
                        "Library/Application Support/Vivaldi",
                        "Library/Application Support/com.operasoftware.Opera",
                    ]
                    .map(|path| home.join(path)),
                );
            }
            wanted.extend(
                [".credentials.json", "projects", ".claude.json"].map(|path| account.join(path)),
            );
            assert_eq!(texts(&paths), texts(&wanted));
        }

        #[test]
        fn a_denied_read_is_a_rule_for_the_path_and_for_all_under_it() {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            std::fs::create_dir(root.join("real")).unwrap();
            symlink(root.join("real"), root.join(".ssh")).unwrap();
            let mut settings = json!({});
            deny_read(&mut settings, &root.join(".ssh"), Path::new("/w"), None);
            deny_read(
                &mut settings,
                Path::new("/none/a[1]"),
                Path::new("/w"),
                None,
            );
            let root = root.display();
            assert_eq!(
                settings["permissions"]["deny"],
                json!([
                    format!("Read(/{root}/.ssh)"),
                    format!("Read(/{root}/.ssh/**)"),
                    format!("Read(/{root}/real)"),
                    format!("Read(/{root}/real/**)"),
                    r"Read(//none/a\[1\])",
                    r"Read(//none/a\[1\]/**)",
                ])
            );
        }

        fn denied(projects: &Path, worktree: &Path) -> Vec<String> {
            let mut settings = json!({});
            deny_read(&mut settings, projects, worktree, None);
            let start = format!("Read(/{}", projects.display());
            texts_of(&settings["permissions"]["deny"])
                .into_iter()
                .map(|rule| {
                    let end = rule.strip_prefix(&start).unwrap();
                    end.strip_suffix(')').unwrap().to_owned()
                })
                .collect()
        }

        fn texts_of(list: &Value) -> Vec<String> {
            list.as_array()
                .unwrap()
                .iter()
                .map(|text| text.as_str().unwrap().to_owned())
                .collect()
        }

        fn projects(m: &Machinery, names: &[&str]) -> PathBuf {
            let projects = m.root.join("projects");
            for name in names {
                std::fs::create_dir_all(projects.join(name)).unwrap();
            }
            projects
        }

        #[test]
        fn a_projects_folder_that_is_a_link_keeps_the_sessions_own_folder_open_by_both_names() {
            let m = machinery();
            let real = m.root.join("transcripts");
            for name in ["-w-a", "q"] {
                std::fs::create_dir_all(real.join(name)).unwrap();
            }
            let link = m.root.join("projects");
            symlink(&real, &link).unwrap();
            let mut settings = json!({});
            deny_read(&mut settings, &link, Path::new("/w/a"), None);
            let wanted: Vec<String> = [&link, &real]
                .iter()
                .flat_map(|path| {
                    ["/**/*.jsonl", "/q*/**"].map(|end| permission_rule("Read", path, end))
                })
                .collect();
            assert_eq!(texts_of(&settings["permissions"]["deny"]), wanted);
        }

        #[test]
        fn claude_codes_projects_folder_denies_its_transcripts_and_every_other_projects_folder() {
            let m = machinery();
            let projects = projects(
                &m,
                &[
                    "-w-a-1",
                    "-w-a-2",
                    "-w-a-2x",
                    "-w-a",
                    "-w-a-1--claude",
                    "[x]",
                    "q",
                ],
            );
            assert_eq!(
                denied(&projects, Path::new("/w/a.1")),
                [
                    "/**/*.jsonl",
                    "/-w-a-1-*/**",
                    "/-w-a-2*/**",
                    "/-w-a/**",
                    r"/\[*/**",
                    "/q*/**",
                ]
            );
        }

        #[test]
        fn a_projects_folder_differing_from_the_sessions_own_only_in_case_is_not_denied() {
            let m = machinery();
            let projects = projects(&m, &["-W-A-1", "-W-B"]);
            assert_eq!(
                denied(&projects, Path::new("/w/a/1")),
                ["/**/*.jsonl", "/-W-B*/**"]
            );
        }

        #[test]
        fn a_worktree_path_over_claude_codes_limit_keeps_the_folder_its_cut_name_starts() {
            let m = machinery();
            let long = format!("/{}", "w".repeat(210));
            let own = format!("-{}-1a2b3c", "w".repeat(199));
            let projects = projects(&m, &[&own, "-w"]);
            assert_eq!(
                denied(&projects, Path::new(&long)),
                ["/**/*.jsonl", "/-w/**"]
            );
        }

        #[test]
        fn a_projects_folder_that_is_missing_adds_no_rule_and_one_that_cannot_be_listed_is_denied()
        {
            let m = machinery();
            let missing = m.root.join("none/projects");
            assert_eq!(denied(&missing, Path::new("/w")), ["/**/*.jsonl"]);
            std::fs::create_dir(m.root.join("none")).unwrap();
            std::fs::write(&missing, "a file").unwrap();
            assert_eq!(denied(&missing, Path::new("/w")), ["/**/*.jsonl", "/**"]);
        }

        #[test]
        fn foundrys_own_files_are_denied_to_the_file_tools_by_both_spellings() {
            let m = machinery();
            let link = m.root.join("link");
            symlink(&m.data, &link).unwrap();
            let mut settings = json!({});
            deny_foundry(&mut settings, &link);
            let reads = [
                "secrets.json*",
                "store.sqlite*",
                "sessions/*.curl*",
                "sessions/*.keycurl*",
                "sessions/*.given",
                "terminals/*.sock",
                "terminals/*.lock",
                "terminals/*.env",
                "terminals/held/**",
                "github-sign-ins/**",
                "accounts/*/.credentials.json*",
            ];
            let edits = [
                "sessions/*.json",
                "sessions/*/factory",
                "sessions/*/workspace",
                "sessions/*/gate",
                "sessions/*/council",
                "sessions/*/council-refused",
                "sessions/*/council-refused-by-check",
                "sessions/*/notes/**",
                "sessions/*/reach.json",
                "sessions/*/asked-by-comment",
                "sessions/*/transcript",
                "sessions/*/done",
                "clones/*/config*",
                "clones/*/commondir",
                "clones/*/hooks/**",
                "clones/*/info/**",
                "clones/*/objects/info/**",
                "clones/*/refs/replace/**",
                "clones/*/worktrees/*/commondir",
                "clones/*/worktrees/*/gitdir",
                "clones/*/worktrees/*/config.worktree",
                "worktrees/*/*/.git",
                "factory/leases/**",
                "fetches/**",
                "relay/**",
                "reviews/**",
                "councils/**",
                "director/**",
                "removing/**",
                "reads/**",
                "update.json*",
                "versions/**",
                "git-askpass",
            ];
            let mut wanted: Vec<String> = [&link, &m.data]
                .iter()
                .flat_map(|data| {
                    let data = data.display();
                    reads
                        .iter()
                        .map(|end| format!("Read(/{data}/{end})"))
                        .chain(
                            reads
                                .iter()
                                .chain(&edits)
                                .map(|end| format!("Edit(/{data}/{end})")),
                        )
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut held = texts_of(&settings["permissions"]["deny"]);
            wanted.sort();
            held.sort();
            assert_eq!(held, wanted);
        }
    }

    const CURL: &str = "/data/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8.curl";

    #[test]
    fn the_hook_command_posts_stdin_through_a_curl_config_quietly_and_never_blocks_the_agent() {
        let settings = settings_json(Path::new(CURL));
        let want = format!(
            "p=$(cat); n=0; while printf '%s' \"$p\" | curl -q -sS -m 5 -K '{CURL}' -X POST \
             --data-binary @- >/dev/null 2>&1; [ $? -eq 7 ] && [ $n -lt 10 ]; \
             do n=$((n+1)); sleep 1; done; true"
        );
        for event in ["SessionStart", "PostToolUse", "SessionEnd"] {
            assert_eq!(command(&settings, event), want);
        }
    }

    #[test]
    fn the_settings_hold_neither_the_token_nor_a_bearer_header() {
        let text = settings_json(Path::new(CURL)).to_string();
        assert!(!text.contains(TOKEN) && !text.contains("Bearer"), "{text}");
    }

    /// Runs a session's hook command through `sh`, with its curl config pointing at a listener
    /// on loopback. A `~/.curlrc` adds a header and names a proxy, and every proxy variable names
    /// it too; nothing listens there. Gives the request the listener got, if any.
    fn hook_request_with_a_curlrc_and_proxies_set() -> Option<String> {
        use std::io::{Read as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let curl = dir.path().join("sessions").join("s.curl");
        let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
        write_curl_config(&curl, &url, TOKEN).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        // Nothing listens on port 9, the discard port, on loopback.
        let proxy = "http://127.0.0.1:9";
        std::fs::write(
            home.join(".curlrc"),
            format!("proxy = \"{proxy}\"\nheader = \"X-From-Curlrc: 1\"\n"),
        )
        .unwrap();

        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(command(&settings_json(&curl), "Stop"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &home)
            .envs(["ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"].map(|k| (k, proxy)))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"hook_event_name":"Stop"}"#)
            .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let request = loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .unwrap();
                    let mut seen = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !String::from_utf8_lossy(&seen).contains(r#""Stop"}"#) {
                        let n = stream.read(&mut chunk).unwrap();
                        assert!(n > 0, "the request ended early");
                        seen.extend_from_slice(&chunk[..n]);
                    }
                    stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .unwrap();
                    break Some(String::from_utf8_lossy(&seen).into_owned());
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // curl gave up without calling: give a late connection a moment, then stop.
                    if child.try_wait().unwrap().is_some() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        if let Ok((_, _)) = listener.accept() {
                            panic!("a connection came after curl exited");
                        }
                        break None;
                    }
                    assert!(std::time::Instant::now() < deadline, "curl did not finish");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("accept: {e}"),
            }
        };
        assert!(child.wait().unwrap().success(), "the hook command fails");
        request
    }

    /// Runs a session's hook command through `sh` against a listener on loopback that answers
    /// every request with `status`, and gives how many requests reached it.
    fn hook_posts_answered_with(status: &str) -> usize {
        hook_run_answered_with(&settings_json, "Stop", status).0
    }

    /// Runs the command `settings` registers for `event` through `sh`, with
    /// `{"hook_event_name":"<event>"}` on its stdin, against a listener on loopback that
    /// answers every request with `status`. Gives how many requests reached it, and what the
    /// command printed.
    fn hook_run_answered_with(
        settings: &dyn Fn(&Path) -> Value,
        event: &str,
        status: &str,
    ) -> (usize, String) {
        use std::io::{Read as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let curl = dir.path().join("sessions").join("s.curl");
        let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
        write_curl_config(&curl, &url, TOKEN).unwrap();
        let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let payload = format!(r#"{{"hook_event_name":"{event}"}}"#);
        let end_of_payload = format!(r#""{event}"}}"#);
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let (mut posts, end) = (
                0,
                std::time::Instant::now() + std::time::Duration::from_secs(4),
            );
            while std::time::Instant::now() < end {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut seen = Vec::new();
                        let mut chunk = [0u8; 4096];
                        while !String::from_utf8_lossy(&seen).contains(&end_of_payload) {
                            let n = stream.read(&mut chunk).unwrap();
                            assert!(n > 0, "the request ended early");
                            seen.extend_from_slice(&chunk[..n]);
                        }
                        stream.write_all(answer.as_bytes()).unwrap();
                        posts += 1;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            }
            posts
        });
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(command(&settings(&curl), event))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "the hook command fails");
        (
            server.join().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    #[test]
    fn a_hook_the_daemon_answers_with_a_server_error_is_posted_once() {
        assert_eq!(hook_posts_answered_with("500 Internal Server Error"), 1);
        assert_eq!(hook_posts_answered_with("503 Service Unavailable"), 1);
    }

    #[test]
    fn the_hook_command_reads_no_curlrc_and_uses_no_proxy() {
        let request = hook_request_with_a_curlrc_and_proxies_set()
            .expect("the hook reached the daemon straight, not through a proxy");
        assert!(
            request.starts_with("POST /hooks/67e55044-10b1-426f-9247-bb680e5fe0c8 HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains(&format!("Authorization: Bearer {TOKEN}\r\n")),
            "{request}"
        );
        assert!(!request.contains("X-From-Curlrc"), "{request}");
    }

    #[test]
    fn a_path_is_quoted_so_sh_reads_it_back_whatever_it_holds() {
        for path in ["/a/b", "/a b/c", "/it's/x", "/'''/'", "/a\"b$c`d`/e"] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_quote(path)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), path);
        }
    }

    #[test]
    fn the_hook_command_quotes_a_config_path_with_a_space_and_a_quote() {
        let settings = settings_json(Path::new("/home/me/it's here/sessions/x.curl"));
        let command = command(&settings, "Stop");
        assert!(
            command.contains(r"-K '/home/me/it'\''s here/sessions/x.curl' "),
            "{command}"
        );
    }

    #[test]
    fn the_curl_config_holds_the_headers_and_the_url_and_is_written_new_with_mode_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions").join("s.curl");

        write_curl_config(&path, URL, TOKEN).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!(
                "header = \"Content-Type: application/json\"\n\
                 header = \"Authorization: Bearer {TOKEN}\"\n\
                 url = \"{URL}\"\n\
                 noproxy = \"*\"\n"
            )
        );
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert!(
            write_curl_config(&path, URL, TOKEN).is_err(),
            "a second write"
        );
    }

    #[test]
    fn a_rewritten_curl_config_holds_the_new_url_and_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions").join("s.curl");
        write_curl_config(&path, "http://127.0.0.1:1/hooks/old", TOKEN).unwrap();
        std::fs::write(path.with_extension("curl.new"), "left part way").unwrap();

        rewrite_curl_config(&path, URL, TOKEN).unwrap();

        let fresh = dir.path().join("fresh.curl");
        write_curl_config(&fresh, URL, TOKEN).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            std::fs::read_to_string(&fresh).unwrap()
        );
        assert_eq!(mode(&path), 0o600);
        assert!(!path.with_extension("curl.new").exists());
    }

    #[test]
    fn a_rewritten_key_curl_config_holds_the_new_url_and_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions").join("s.keycurl");
        write_key_curl(&path, "http://127.0.0.1:1/hooks/old/key", TOKEN).unwrap();
        std::fs::write(path.with_extension("keycurl.new"), "left part way").unwrap();

        rewrite_key_curl(&path, URL, TOKEN).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            key_curl_config(URL, TOKEN)
        );
        assert_eq!(mode(&path), 0o600);
        assert!(!path.with_extension("keycurl.new").exists());
    }

    #[test]
    fn the_token_is_read_back_from_the_curl_config_and_is_none_with_no_bearer_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions").join("s.curl");
        write_curl_config(&path, URL, TOKEN).unwrap();
        assert_eq!(curl_token(&path).as_deref(), Some(TOKEN));

        let bare = dir.path().join("bare.curl");
        std::fs::write(
            &bare,
            format!("header = \"Content-Type: application/json\"\nurl = \"{URL}\"\n"),
        )
        .unwrap();
        assert_eq!(curl_token(&bare), None);
        let empty = dir.path().join("empty.curl");
        std::fs::write(&empty, "header = \"Authorization: Bearer \"\n").unwrap();
        assert_eq!(curl_token(&empty), None, "an empty bearer value");
        assert_eq!(curl_token(&dir.path().join("missing.curl")), None);
    }

    #[test]
    fn trust_marks_made_at_once_through_one_lock_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();
        let lock = std::sync::Mutex::new(());
        let worktrees: Vec<_> = (0..8).map(|_| tempfile::tempdir().unwrap()).collect();

        std::thread::scope(|scope| {
            for worktree in &worktrees {
                let (lock, file) = (&lock, &file);
                scope.spawn(move || mark_trusted_locked(lock, file, worktree.path()).unwrap());
            }
        });

        let got = read(&file);
        assert_eq!(got["keep"], 1);
        for worktree in &worktrees {
            let key = std::fs::canonicalize(worktree.path()).unwrap();
            assert_eq!(
                got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
                true,
                "{key:?}"
            );
        }
    }

    #[test]
    fn settings_are_written_new_with_mode_0600_in_a_0700_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions").join("s.json");
        let value = settings_json(Path::new(CURL));

        write_settings(&path, &value).unwrap();

        assert_eq!(read(&path), value);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert!(write_settings(&path, &value).is_err(), "a second write");
    }

    #[test]
    fn a_missing_claude_json_is_created_with_mode_0600_and_just_the_trust() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");

        mark_trusted(&file, worktree.path()).unwrap();

        let key = std::fs::canonicalize(worktree.path()).unwrap();
        assert_eq!(
            read(&file),
            json!({"projects": {key.to_str().unwrap(): {"hasTrustDialogAccepted": true}}})
        );
        assert_eq!(mode(&file), 0o600);
    }

    #[test]
    fn other_keys_and_the_entrys_other_fields_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let key = key.to_str().unwrap();
        let file = dir.path().join(".claude.json");
        let before = json!({
            "oauthAccount": {"emailAddress": "a@b.c"},
            "projects": {
                key: {"allowedTools": ["Bash"], "hasTrustDialogAccepted": false},
                "/other": {"hasTrustDialogAccepted": false}
            }
        });
        std::fs::write(&file, before.to_string()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o646)).unwrap();

        mark_trusted(&file, worktree.path()).unwrap();

        let mut want = before.clone();
        want["projects"][key]["hasTrustDialogAccepted"] = json!(true);
        assert_eq!(read(&file), want);
        assert_eq!(mode(&file), 0o646, "the file's mode is kept");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temporary file is left behind");
    }

    #[test]
    fn a_new_project_entry_is_added_beside_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, json!({"projects": {"/other": {"x": 1}}}).to_string()).unwrap();

        mark_trusted(&file, worktree.path()).unwrap();

        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let got = read(&file);
        assert_eq!(got["projects"]["/other"], json!({"x": 1}));
        assert_eq!(
            got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
    }

    fn only_the_file_is_left(dir: &Path) {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [".claude.json"], "no temp file is left");
    }

    #[test]
    fn a_file_changed_while_merging_is_merged_again_and_keeps_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();

        mark_trusted_with(&file, worktree.path(), |attempt| {
            if attempt == 1 {
                std::fs::write(&file, json!({"keep": 1, "added": 2}).to_string()).unwrap();
            }
        })
        .unwrap();

        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let got = read(&file);
        assert_eq!(got["keep"], 1);
        assert_eq!(got["added"], 2, "the write made during the merge");
        assert_eq!(
            got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
        only_the_file_is_left(dir.path());
    }

    #[test]
    fn a_file_that_changes_on_every_try_still_gets_the_mark_after_the_last_try() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();
        let mut tries = 0;

        mark_trusted_with(&file, worktree.path(), |attempt| {
            tries = attempt;
            std::fs::write(&file, json!({"keep": 1, "n": attempt}).to_string()).unwrap();
        })
        .unwrap();

        assert_eq!(tries, MERGE_TRIES);
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        assert_eq!(
            read(&file)["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
        only_the_file_is_left(dir.path());
    }

    #[test]
    fn an_already_trusted_file_is_not_written_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let file = dir.path().join(".claude.json");
        // Odd spacing and key order a rewrite would change.
        let text = format!(
            "{{ \"z\": 1,\n \"projects\": {{ {:?}: {{\"hasTrustDialogAccepted\":true}} }} }}",
            key.to_str().unwrap()
        );
        std::fs::write(&file, &text).unwrap();
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();

        mark_trusted(&file, worktree.path()).unwrap();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
    }

    #[test]
    fn a_file_that_is_not_json_is_an_error_that_leaves_it_alone_and_does_not_quote_it() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        let text = r#"{"oauthToken": "SECRET-VALUE" nope"#;
        std::fs::write(&file, text).unwrap();

        let error = mark_trusted(&file, worktree.path()).unwrap_err();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("SECRET-VALUE"), "{shown}");
        assert!(shown.contains(".claude.json"), "{shown}");
    }

    #[test]
    fn projects_or_the_entry_that_is_not_an_object_is_an_error_that_leaves_the_file_alone() {
        let worktree = tempfile::tempdir().unwrap();
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        for text in [
            json!([1]).to_string(),
            json!({"projects": []}).to_string(),
            json!({"projects": {key.to_str().unwrap(): "yes"}}).to_string(),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(".claude.json");
            std::fs::write(&file, &text).unwrap();

            assert!(mark_trusted(&file, worktree.path()).is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn a_worktree_given_through_a_symlink_is_trusted_under_its_canonical_path() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        symlink(worktree.path(), &link).unwrap();
        let file = dir.path().join(".claude.json");

        mark_trusted(&file, &link).unwrap();

        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let got = read(&file);
        let projects = got["projects"].as_object().unwrap();
        assert_eq!(projects.keys().collect::<Vec<_>>(), [key.to_str().unwrap()]);
    }

    #[test]
    fn a_symlinked_claude_json_has_its_target_updated_and_stays_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.json");
        std::fs::write(&target, json!({"keep": true}).to_string()).unwrap();
        let link = dir.path().join(".claude.json");
        symlink(&target, &link).unwrap();

        mark_trusted(&link, worktree.path()).unwrap();

        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let got = read(&target);
        assert_eq!(got["keep"], true);
        assert_eq!(
            got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
    }

    #[test]
    fn claude_json_is_in_the_config_dir_when_set_else_in_home_else_nowhere() {
        let os = |s: &str| Some(OsString::from(s));
        assert_eq!(
            claude_json(os("/cfg"), os("/home/me")),
            Some(PathBuf::from("/cfg/.claude.json"))
        );
        assert_eq!(
            claude_json(os(""), os("/home/me")),
            Some(PathBuf::from("/home/me/.claude.json"))
        );
        assert_eq!(
            claude_json(None, os("/home/me")),
            Some(PathBuf::from("/home/me/.claude.json"))
        );
        assert_eq!(claude_json(None, None), None);
        assert_eq!(claude_json(os(""), os("")), None);
    }

    mod hook_names {
        use super::*;

        #[test]
        fn every_registered_event_has_its_own_name() {
            for hook in EVENTS.iter().chain(&TOOL_EVENTS) {
                assert!(hook.name().is_some_and(|name| !name.is_empty()), "{hook:?}");
            }
        }
    }

    mod claude_code_version {
        use super::*;

        #[test]
        fn three_numbers_parse() {
            assert_eq!(
                ClaudeVersion::parse("2.1.322"),
                Some(ClaudeVersion(2, 1, 322))
            );
            assert_eq!(ClaudeVersion::parse("0.0.0"), Some(ClaudeVersion(0, 0, 0)));
        }

        #[test]
        fn anything_else_is_none() {
            for text in [
                "",
                "2.1",
                "v2.1.3",
                "2.1.3.4",
                "2.1.x",
                "2..3",
                " 2.1.3",
                "2.1.3 ",
                "-1.2.3",
                "2.1.99999999999",
            ] {
                assert_eq!(ClaudeVersion::parse(text), None, "{text:?}");
            }
        }

        #[test]
        fn versions_compare_numerically_part_by_part() {
            assert!(ClaudeVersion(2, 1, 300) < OLDEST_PASSING);
            assert!(ClaudeVersion(2, 1, 1000) > OLDEST_PASSING);
            assert!(ClaudeVersion(2, 2, 0) > OLDEST_PASSING);
            assert!(ClaudeVersion(1, 9, 999) < OLDEST_PASSING);
            assert!(ClaudeVersion(10, 0, 0) > ClaudeVersion(9, 0, 0));
        }

        #[test]
        fn display_writes_the_three_parts() {
            assert_eq!(ClaudeVersion(2, 1, 322).to_string(), "2.1.322");
            assert_eq!(OLDEST_PASSING.to_string(), "2.1.322");
        }
    }
}

#[cfg(test)]
mod long_prompts {
    use serde_json::{Value, json};

    use super::*;

    const PATH: &str = "/var/lib/foundry/sessions/5f.prompt.md";

    fn typed(prompt: &str) -> FirstTyped {
        first_typed(prompt, Path::new(PATH)).unwrap()
    }

    fn line_of(prompt: &str) -> String {
        line_with(prompt, PATH)
    }

    fn line_with(prompt: &str, path: &str) -> String {
        match first_typed(prompt, Path::new(path)).unwrap() {
            FirstTyped::ThroughFile { line, body } => {
                assert_eq!(body, prompt);
                line
            }
            FirstTyped::AsIs => panic!("typed as it is: {prompt:?}"),
        }
    }

    fn head_of(prompt: &str) -> String {
        let line = line_of(prompt);
        let tail = format!("{READ_FIRST}{PATH}");
        line.strip_suffix(&tail)
            .unwrap_or_else(|| panic!("{line:?} does not end in the path"))
            .to_owned()
    }

    fn long(start: &str) -> String {
        let lines: Vec<String> = (0..40)
            .map(|n| format!("line {n:02} {}", "x".repeat(40)))
            .collect();
        format!("{start}\n{}", lines.join("\n"))
    }

    #[test]
    fn a_skill_prompt_that_fits_is_typed_as_it_is() {
        let fits = format!("/x {}", "a".repeat(497));
        assert_eq!(fits.chars().count(), 500);
        let wide = format!("/x {}", "é".repeat(497));
        assert_eq!(wide.chars().count(), 500);
        for prompt in ["/x", "/x short args", fits.as_str(), wide.as_str()] {
            assert_eq!(typed(prompt), FirstTyped::AsIs, "{prompt:?}");
        }
    }

    #[test]
    fn a_skill_prompt_too_long_or_on_more_than_one_line_goes_through_a_file() {
        let over = format!("/x {}", "a".repeat(498));
        assert_eq!(over.chars().count(), 501);
        for prompt in [over.as_str(), "/x one\ntwo", "/x one\r\ntwo"] {
            assert!(
                matches!(typed(prompt), FirstTyped::ThroughFile { .. }),
                "{prompt:?}"
            );
        }
        assert_eq!(head_of("/x one\r\ntwo"), "/x one");
    }

    #[test]
    fn a_tab_after_the_command_still_makes_a_skill_prompt() {
        let prompt = format!("/x\t{}", long("text"));
        assert_eq!(head_of(&prompt), format!("/x\t{}", "text"));
    }

    #[test]
    fn a_plugin_command_goes_through_a_file_and_keeps_its_plugin_in_the_head() {
        assert_eq!(head_of(&long("/foundry:x go")), "/foundry:x go");
        let first = format!("/foundry:x {}", "a".repeat(190));
        assert_eq!(first.chars().count(), 201);
        assert_eq!(head_of(&long(&first)), "/foundry:x");
    }

    #[test]
    fn a_path_a_lone_slash_or_no_slash_is_typed_as_it_is() {
        for start in [
            "/Users/tom/notes.md summarise",
            "/ some text",
            "fix the login",
            "/x: go",
            "/:x go",
            "/x/ go",
        ] {
            assert_eq!(typed(&long(start)), FirstTyped::AsIs, "{start:?}");
        }
    }

    #[test]
    fn a_first_line_of_200_characters_is_the_head_and_one_of_201_leaves_the_command() {
        let first = format!("/x {}", "a".repeat(197));
        assert_eq!(first.chars().count(), 200);
        assert_eq!(head_of(&long(&first)), first);
        let first = format!("/x {}", "é".repeat(197));
        assert_eq!(first.chars().count(), 200);
        assert_eq!(head_of(&long(&first)), first);
        let first = format!("/x {}", "日".repeat(147));
        assert_eq!(head_of(&long(&first)), first);
        let first = format!("/x {}", "é".repeat(198));
        assert_eq!(first.chars().count(), 201);
        assert_eq!(head_of(&long(&first)), "/x");
    }

    #[test]
    fn a_head_that_would_push_the_line_past_500_leaves_the_command() {
        let first = format!("/x {}", "a".repeat(197));
        let path = format!("/{}/p.prompt.md", "d".repeat(250));
        let line = line_with(&long(&first), &path);
        assert_eq!(line, format!("/x{READ_FIRST}{path}"));
        assert!(line.chars().count() <= 500);
    }

    #[test]
    fn a_path_is_measured_in_characters_not_bytes() {
        let first = format!("/x {}", "a".repeat(197));
        let fill = 500 - 200 - READ_FIRST.chars().count() - "//p.prompt.md".len();
        let path = format!("/{}/p.prompt.md", "é".repeat(fill));
        let line = line_with(&long(&first), &path);
        assert_eq!(line, format!("{first}{READ_FIRST}{path}"));
        assert_eq!(line.chars().count(), 500);
        assert!(line.len() > 500);
    }

    #[test]
    fn a_line_that_cannot_fit_or_a_path_with_a_line_break_is_the_command_line_error() {
        let token = format!("/{}", "n".repeat(440));
        let error = first_typed(&long(&token), Path::new(PATH)).unwrap_err();
        assert!(matches!(error, SessionError::PromptLine), "{error:?}");
        assert!(
            error.to_string().contains("command line is unusable"),
            "{error}"
        );
        for path in ["/data\n/x.prompt.md", "/data\r/x.prompt.md"] {
            let error = first_typed(&long("/x go"), Path::new(path)).unwrap_err();
            assert!(matches!(error, SessionError::PromptLine), "{path:?}");
        }
    }

    #[test]
    fn a_first_line_ended_by_a_lone_carriage_return_stops_there() {
        assert_eq!(head_of(&format!("/x go\r{}", long("more"))), "/x go");
    }

    #[test]
    fn a_body_placeholder_in_the_first_line_stays_as_written() {
        assert_eq!(head_of(&long("/x keep {body} here")), "/x keep {body} here");
    }

    #[test]
    fn a_path_with_a_space_is_quoted_and_the_line_is_one_line() {
        let line = line_with(&long("/x go"), "/a b/c.prompt.md");
        assert_eq!(line, format!("/x go{READ_FIRST}'/a b/c.prompt.md'"));
        assert!(!line.contains(['\n', '\r']), "{line:?}");
    }

    #[test]
    fn the_body_is_the_whole_prompt_byte_for_byte() {
        let prompt = format!("/x résumé ✓\n{}\n\tend 日本語 ", long("naïve"));
        match typed(&prompt) {
            FirstTyped::ThroughFile { body, .. } => assert_eq!(body.as_bytes(), prompt.as_bytes()),
            FirstTyped::AsIs => panic!("typed as it is"),
        }
    }

    #[test]
    fn quote_path_quotes_only_a_path_with_whitespace_or_a_quote() {
        assert_eq!(quote_path("/a/b.md"), "/a/b.md");
        assert_eq!(quote_path("/a b/m.md"), "'/a b/m.md'");
        assert_eq!(quote_path("/it's/m.md"), "'/it'\\''s/m.md'");
        assert_eq!(quote_path("/say\"hi\"/m.md"), "'/say\"hi\"/m.md'");
    }

    fn rules(settings: &Value) -> Vec<String> {
        settings["permissions"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| rule.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_read_rule_is_added_beside_an_entry_already_there() {
        let mut settings =
            json!({"hooks": {}, "permissions": {"allow": ["Bash(ls)"], "deny": ["Edit"]}});
        allow_read(&mut settings, Path::new("/d/s.prompt.md"));
        assert_eq!(rules(&settings), ["Bash(ls)", "Read(//d/s.prompt.md)"]);
        assert_eq!(settings["permissions"]["deny"], json!(["Edit"]));
        assert_eq!(settings["hooks"], json!({}));
    }

    #[test]
    fn the_read_rule_creates_its_keys_names_one_file_and_is_added_once() {
        let mut settings = settings_json(Path::new("/d/s.curl"));
        let path = Path::new("/d [x]/a*b?c\\d/s.prompt.md");
        allow_read(&mut settings, path);
        allow_read(&mut settings, path);
        assert_eq!(
            rules(&settings),
            [r"Read(//d \[x\]/a\*b\?c\\d/s.prompt.md)"]
        );
        assert!(settings["hooks"]["Stop"].is_array());
    }
}

#[cfg(test)]
mod field_lessons {
    use std::path::Path;

    use serde_json::json;

    use super::{Value, allow_lessons, allow_read, factory_settings_json, settings_json};

    #[test]
    fn the_edit_rule_and_the_directory_are_the_lessons_folder_added_once() {
        let makes: [fn(&Path) -> Value; 2] =
            [settings_json, |curl| factory_settings_json(curl, None)];
        for make in makes {
            let mut settings = make(Path::new("/d/s.curl"));
            let before = settings.clone();
            allow_lessons(&mut settings, Path::new("/d/sessions/x/skills"));
            allow_lessons(&mut settings, Path::new("/d/sessions/x/skills"));
            assert_eq!(
                settings["permissions"],
                json!({
                    "allow": ["Edit(//d/sessions/x/skills/lessons/*.md)"],
                    "additionalDirectories": ["/d/sessions/x/skills/lessons"],
                })
            );
            assert!(!settings["permissions"].to_string().contains("foundry"));
            settings.as_object_mut().unwrap().remove("permissions");
            assert_eq!(settings, before);
        }
    }

    #[test]
    fn glob_characters_in_the_folder_are_escaped_and_the_skill_star_is_not() {
        let mut settings = settings_json(Path::new("/d/s.curl"));
        allow_lessons(&mut settings, Path::new("/d [x]/a*b?c/skills"));
        assert_eq!(
            settings["permissions"]["allow"],
            json!([r"Edit(//d \[x\]/a\*b\?c/skills/lessons/*.md)"])
        );
    }

    #[test]
    fn the_edit_rule_and_the_directory_sit_beside_other_entries() {
        let mut settings = settings_json(Path::new("/d/s.curl"));
        allow_read(&mut settings, Path::new("/d/s.prompt.md"));
        allow_lessons(&mut settings, Path::new("/d/sessions/x/skills"));
        assert_eq!(
            settings["permissions"],
            json!({
                "allow": [
                    "Read(//d/s.prompt.md)",
                    "Edit(//d/sessions/x/skills/lessons/*.md)",
                ],
                "additionalDirectories": ["/d/sessions/x/skills/lessons"],
            })
        );
    }
}

#[cfg(test)]
mod claude_logged_out {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::claude_auth::{LOGIN_UNCHECKED, NOT_LOGGED_IN};

    struct Fake {
        dir: tempfile::TempDir,
        claude: Vec<String>,
    }

    impl Fake {
        fn new(answer: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("claude");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\n[ \"$*\" = 'auth status --json' ] || exit 7\na=$(cat '{answer}')\necho \"$a\" >> '{asked}'\ncase \"$a\" in *slow*) sleep 2 ;; esac\nprintf '%s' \"$a\"\n",
                    answer = dir.path().join("answer").display(),
                    asked = dir.path().join("asked").display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let fake = Self {
                claude: vec![script.to_string_lossy().into_owned()],
                dir,
            };
            fake.answer(answer);
            fake
        }

        fn answer(&self, answer: &str) {
            std::fs::write(self.dir.path().join("answer"), answer).unwrap();
        }

        fn asked(&self) -> usize {
            std::fs::read_to_string(self.dir.path().join("asked"))
                .map(|text| text.lines().count())
                .unwrap_or(0)
        }

        fn login(&self, url: Option<&str>) -> Arc<Login> {
            Arc::new(Login::new(self.claude.clone(), url.map(str::to_owned)))
        }
    }

    const LOGGED_OUT: &str = r#"{"loggedIn": false}"#;
    const LOGGED_IN: &str = r#"{"loggedIn": true}"#;

    async fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "waited for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn the_login_is_checked_every_five_minutes() {
        assert_eq!(
            Login::new(Vec::new(), None).every,
            Duration::from_secs(5 * 60)
        );
    }

    #[tokio::test]
    async fn with_no_url_the_first_check_runs_at_once_and_a_logged_out_answer_is_kept() {
        let fake = Fake::new(LOGGED_OUT);
        let login = fake.login(None);
        assert_eq!(login.logged_out(), None);

        let task = tokio::spawn(login.clone().run());
        until("the first check", || login.logged_out().is_some()).await;
        task.abort();

        assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
        assert_eq!(fake.asked(), 1);
        assert_eq!(LoggedOut::NotLoggedIn.said(), NOT_LOGGED_IN);
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_read_is_kept_as_not_checked() {
        for answer in ["not json", "{}", r#"{"loggedIn": "yes"}"#] {
            let fake = Fake::new(answer);
            let login = fake.login(None);

            let SessionError::Refused(said) = login.check().await.unwrap_err() else {
                panic!("not refused");
            };

            assert_eq!(said, LOGIN_UNCHECKED, "{answer}");
            assert_eq!(login.logged_out(), Some(LoggedOut::Unchecked), "{answer}");
            assert_eq!(LoggedOut::Unchecked.said(), LOGIN_UNCHECKED);
        }
    }

    #[tokio::test]
    async fn a_later_check_that_answers_logged_in_clears_it() {
        let fake = Fake::new(LOGGED_OUT);
        let mut login = Login::new(fake.claude.clone(), None);
        login.every = Duration::from_millis(50);
        let login = Arc::new(login);

        let task = tokio::spawn(login.clone().run());
        until("the logged-out answer", || login.logged_out().is_some()).await;
        fake.answer(LOGGED_IN);
        until("the logged-in answer", || login.logged_out().is_none()).await;
        let asked = fake.asked();
        until("another check", || fake.asked() > asked).await;
        task.abort();

        assert_eq!(login.logged_out(), None);
    }

    #[tokio::test]
    async fn with_a_url_auth_status_is_never_run_and_nothing_is_kept() {
        for url in ["http://gw.test:8317", "http://127.0.0.1:9/gateway"] {
            let fake = Fake::new(LOGGED_OUT);
            let mut login = Login::new(fake.claude.clone(), Some(url.to_owned()));
            login.every = Duration::from_millis(20);
            let login = Arc::new(login);

            let ran = tokio::time::timeout(Duration::from_millis(500), login.clone().run()).await;

            assert!(ran.is_err(), "the check task returned");
            assert_eq!(fake.asked(), 0);
            assert_eq!(login.logged_out(), None);
        }
    }

    #[tokio::test]
    async fn an_empty_url_is_no_url_and_is_checked() {
        let fake = Fake::new(LOGGED_OUT);
        let login = fake.login(Some(""));

        let task = tokio::spawn(login.clone().run());
        until("the first check", || login.logged_out().is_some()).await;
        task.abort();
    }

    #[tokio::test]
    async fn a_check_that_began_earlier_never_overwrites_a_later_ones_answer() {
        let fake = Fake::new(r#"{"loggedIn": false, "slow": 1}"#);
        let login = fake.login(None);

        let earlier = tokio::spawn({
            let login = login.clone();
            async move { login.check().await }
        });
        until("the earlier check to ask", || fake.asked() == 1).await;
        fake.answer(LOGGED_IN);
        login.check().await.unwrap();
        assert!(earlier.await.unwrap().is_err());

        assert_eq!(login.logged_out(), None);
    }

    #[test]
    fn mark_trusted_cache_invalidates_when_file_changes_externally() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        let claude_json = dir.path().join("claude.json");
        mark_trusted(&claude_json, &worktree).unwrap();
        mark_trusted(&claude_json, &worktree).unwrap();

        let key = std::fs::canonicalize(&worktree)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let cleared = json!({"projects": {key.clone(): {"hasTrustDialogAccepted": false}}});
        std::fs::write(&claude_json, cleared.to_string()).unwrap();

        mark_trusted(&claude_json, &worktree).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&claude_json).unwrap()).unwrap();
        assert_eq!(
            after["projects"][&key]["hasTrustDialogAccepted"],
            Value::Bool(true)
        );
    }

    #[test]
    fn mark_trusted_caches_only_a_file_it_read_as_trusted_not_one_it_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        let claude_json = dir.path().join("claude.json");
        let held = || {
            lock(trust_cache()).as_ref().is_some_and(|cached| {
                Some(&cached.target) == std::fs::canonicalize(&claude_json).ok().as_ref()
            })
        };

        mark_trusted(&claude_json, &worktree).unwrap();
        assert!(!held());

        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        mark_trusted(&claude_json, &other).unwrap();
        assert!(!held());

        mark_trusted(&claude_json, &other).unwrap();
        assert!(held());

        let third = dir.path().join("third");
        std::fs::create_dir_all(&third).unwrap();
        let third_key = std::fs::canonicalize(&third)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        mark_trusted(&claude_json, &third).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&claude_json).unwrap()).unwrap();
        assert_eq!(
            after["projects"][&third_key]["hasTrustDialogAccepted"],
            Value::Bool(true)
        );
    }
    mod stored_gateway_url {
        use super::*;
        use crate::secrets::{Edit, GATEWAY_URL, MemorySecrets, SecretsError};

        const STORED: &str = "http://stored.test/gateway";

        struct UrlFails(Option<Option<&'static str>>);

        impl Secrets for UrlFails {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                assert_eq!(name, GATEWAY_URL);
                Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                })
            }
            fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
                unreachable!()
            }
            fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
                unreachable!()
            }
            fn last_gateway_url(&self) -> Option<Option<String>> {
                self.0.map(|last| last.map(str::to_owned))
            }
        }

        #[tokio::test]
        async fn a_stored_url_stops_the_check_and_a_cleared_one_brings_it_back() {
            let fake = Fake::new(LOGGED_OUT);
            let login = fake.login(None);
            let secrets = Arc::new(MemorySecrets::default());
            login.set_secrets(secrets.clone());

            login.round().await;
            assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
            assert_eq!(fake.asked(), 1);

            secrets.set(GATEWAY_URL, STORED).unwrap();
            login.round().await;
            assert_eq!(fake.asked(), 1, "auth status was asked with a stored URL");
            assert_eq!(login.logged_out(), None);

            secrets.set(GATEWAY_URL, "").unwrap();
            login.round().await;
            assert_eq!(fake.asked(), 2, "auth status was not asked once cleared");
            assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
        }

        #[tokio::test]
        async fn a_store_that_cannot_be_read_and_last_held_no_url_leaves_the_check_on_its_own_login()
         {
            for last in [None, Some("")] {
                let fake = Fake::new(LOGGED_OUT);
                let login = fake.login(None);
                login.set_secrets(Arc::new(UrlFails(Some(last))));

                login.round().await;
                assert_eq!(fake.asked(), 1);
                assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
            }
        }

        #[tokio::test]
        async fn a_store_that_cannot_be_read_and_last_held_a_url_or_was_never_read_asks_nothing() {
            for last in [Some(Some(STORED)), None] {
                let fake = Fake::new(LOGGED_OUT);
                let login = fake.login(None);
                login.set_secrets(Arc::new(UrlFails(last)));

                login.round().await;
                assert_eq!(fake.asked(), 0, "auth status was asked");
                assert_eq!(login.logged_out(), None);
            }
        }
    }
}

#[cfg(test)]
mod unsettle {
    use super::*;

    #[test]
    fn resume_args_name_the_conversation_right_after_the_resume_flag() {
        assert_eq!(resume_args("conv-a"), ["--resume", "conv-a"]);
    }
}

#[cfg(test)]
mod account_checks {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::Duration;

    use foundry_proto::factory::{
        AccountRecord, AccountStatus, AtLimit, FactoryBody, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::{AccountId, MachineId, SessionId};
    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::store::Store;

    const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000002";

    fn identity(email: &str) -> IdentityKey {
        IdentityKey::new(ORG, email)
    }

    fn signed_in(email: &str) -> String {
        format!(
            r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","orgName":"Org","subscriptionType":"max","planTier":"default_claude_max_5x"}}"#
        )
    }

    struct Rig {
        root: tempfile::TempDir,
        me: MachineId,
        store: Arc<std::sync::Mutex<Store>>,
        login: Arc<Login>,
    }

    impl Rig {
        fn new(gateway: Option<&str>) -> Self {
            let root = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(root.path().join("foundry.db")).unwrap();
            let mut held: SharedSettings = store.settings().unwrap();
            held.seq += 1;
            store.apply_settings(held).unwrap();
            let store = Arc::new(std::sync::Mutex::new(store));
            let script = root.path().join("claude");
            std::fs::write(
                &script,
                "#!/bin/sh\n\
                 here=$(dirname \"$0\")\n\
                 [ \"$*\" = 'auth status --json' ] || exit 7\n\
                 case \"$CLAUDE_CONFIG_DIR\" in\n\
                   \"$here\"/*) at=\"$CLAUDE_CONFIG_DIR\" name=\"$at\" ;;\n\
                   *) at=\"$here/default\" name=default ;;\n\
                 esac\n\
                 echo \"start $name\" >> \"$here/asked\"\n\
                 sleep 0.1\n\
                 echo \"end $name\" >> \"$here/asked\"\n\
                 if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
                 printf '%s' '{\"loggedIn\": false}'\n\
                 exit 1\n",
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut login = Login::new(
                vec![script.to_string_lossy().into_owned()],
                gateway.map(str::to_owned),
            );
            login.every = Duration::from_millis(50);
            let default = root.path().join("default");
            std::fs::create_dir_all(&default).unwrap();
            login.hold(me, store.clone(), Some(default));
            Self {
                root,
                me,
                store,
                login: Arc::new(login),
            }
        }

        fn default_location(&self) -> PathBuf {
            self.root.path().join("default")
        }

        fn answer(&self, at: &Path, text: Option<&str>) {
            let file = at.join("status.json");
            match text {
                Some(text) => std::fs::write(file, text).unwrap(),
                None => {
                    let _ = std::fs::remove_file(file);
                }
            }
        }

        fn asked(&self) -> Vec<String> {
            std::fs::read_to_string(self.root.path().join("asked"))
                .map(|text| text.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        }

        fn account(&self, email: &str, status: AccountStatus) -> AccountRecord {
            let id = AccountId::random();
            let directory = self.root.path().join("accounts").join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            AccountRecord {
                kind: foundry_proto::factory::AccountKind::Subscription,
                id,
                owner: self.me,
                provider: Provider::Claude,
                identity: identity(email),
                email: email.into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            }
        }

        fn write(&self, record: &AccountRecord) {
            self.store
                .lock()
                .unwrap()
                .write_own_factory(self.me, FactoryBody::Account(record.clone()))
                .unwrap();
        }

        fn records(&self) -> Vec<AccountRecord> {
            self.store.lock().unwrap().accounts().unwrap()
        }

        fn record(&self, id: AccountId) -> AccountRecord {
            self.records()
                .into_iter()
                .find(|record| record.id == id)
                .unwrap()
        }

        fn version(&self) -> u64 {
            self.store
                .lock()
                .unwrap()
                .highest_factory_version(self.me)
                .unwrap()
                .unwrap_or(0)
        }

        fn removed_set(&self, emails: &[&str]) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Claude)
                .or_default()
                .removed = emails.iter().map(|email| identity(email)).collect();
            store.apply_settings(held).unwrap();
        }

        fn other_setting_changed(&self) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Claude)
                .or_default()
                .disabled
                .insert(identity("unrelated@example.com"));
            store.apply_settings(held).unwrap();
        }
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "waited for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn an_unreadable_check_keeps_the_previous_status_and_writes_nothing() {
        let rig = Rig::new(Some("http://gateway"));
        for (status, answer) in [
            (AccountStatus::Ready, "not json"),
            (AccountStatus::SignedOut, "{}"),
            (
                AccountStatus::Ready,
                r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
            ),
        ] {
            let record = rig.account("a@example.com", status);
            rig.answer(Path::new(&record.directory), Some(answer));
            rig.write(&record);
            let before = rig.version();

            rig.login.round().await;

            assert_eq!(rig.record(record.id).status, status, "{answer}");
            assert_eq!(rig.version(), before, "{answer}");
            let mut gone = record;
            gone.removed = true;
            rig.write(&gone);
        }
    }

    #[tokio::test]
    async fn not_logged_in_sets_signed_out_with_a_new_version() {
        let rig = Rig::new(Some("http://gateway"));
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&record);
        let before = rig.version();

        rig.login.round().await;

        assert_eq!(rig.record(record.id).status, AccountStatus::SignedOut);
        assert!(rig.version() > before);
        let again = rig.version();
        rig.login.round().await;
        assert_eq!(rig.version(), again);
    }

    #[tokio::test]
    async fn a_directory_signed_in_again_as_its_identity_is_ready_and_as_another_is_signed_out() {
        let rig = Rig::new(Some("http://gateway"));
        let back = rig.account("a@example.com", AccountStatus::SignedOut);
        rig.answer(
            Path::new(&back.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&back);
        let other = rig.account("b@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&other.directory),
            Some(&signed_in("c@example.com")),
        );
        rig.write(&other);

        rig.login.round().await;

        assert_eq!(rig.record(back.id).status, AccountStatus::Ready);
        assert_eq!(rig.record(other.id).status, AccountStatus::SignedOut);
    }

    fn logged_out_listed(rig: &Rig) -> bool {
        let settings = rig.store.lock().unwrap().settings().unwrap();
        let fleet = crate::raise::Fleet {
            me: rig.me,
            accounts: rig.records(),
            records: Vec::new(),
            settings,
            online: BTreeSet::from([rig.me]),
        };
        !crate::raise::Source::items(&*rig.login, &fleet).is_empty()
    }

    #[tokio::test]
    async fn an_account_removed_and_signed_in_again_hides_the_logged_out_item_before_a_check() {
        for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", status);
            rig.write(&record);
            rig.login.round().await;
            assert!(logged_out_listed(&rig), "{status:?}");

            rig.write(&AccountRecord {
                removed: true,
                ..record.clone()
            });
            rig.login.removals().await;
            rig.write(&record);

            assert!(!logged_out_listed(&rig), "{status:?}");
        }
    }

    #[tokio::test]
    async fn a_default_login_record_hides_the_item_only_away_from_the_default_location() {
        let rig = Rig::new(None);
        let away = AccountRecord {
            default_login: true,
            ..rig.account("a@example.com", AccountStatus::Ready)
        };
        let answer = signed_in("a@example.com");
        rig.answer(Path::new(&away.directory), Some(&answer));
        rig.write(&away);
        rig.login.round().await;
        assert!(!logged_out_listed(&rig));

        rig.write(&AccountRecord {
            directory: rig.default_location().display().to_string(),
            ..away
        });

        assert!(logged_out_listed(&rig));
    }

    #[tokio::test]
    async fn only_a_default_login_at_the_default_location_leaves_the_machine_with_no_account() {
        let rig = Rig::new(None);
        for (at_location, expected) in [(true, true), (false, false)] {
            for status in [
                AccountStatus::Ready,
                AccountStatus::SignedOut,
                AccountStatus::AtLimit,
            ] {
                let mut record = AccountRecord {
                    default_login: true,
                    ..rig.account("a@example.com", status)
                };
                if at_location {
                    record.directory = rig.default_location().display().to_string();
                }
                let settings = rig.store.lock().unwrap().settings().unwrap();
                let only = rig.login.has_only_default(&[record], &settings, rig.me);
                assert_eq!(only, expected, "{at_location} {status:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_resume_at_the_default_location_names_the_command_that_signs_it_in() {
        let rig = Rig::new(None);
        let on = SessionAccount {
            identity: identity("a@example.com"),
            directory: rig.default_location().display().to_string(),
        };
        let another = signed_in("b@example.com");
        for (answer, expected) in [
            (None, "account_signed_out"),
            (Some(another.as_str()), "account_changed"),
        ] {
            rig.answer(&rig.default_location(), answer);

            let error = rig.login.resume(&on).await.unwrap_err();

            let SessionError::Account { reason, said } = error else {
                panic!("{error:?}");
            };
            assert_eq!(reason, expected);
            assert_eq!(
                said,
                "a@example.com is not signed in as Claude Code's default login on this machine, which this session runs on. Run `claude auth login` there as the user foundryd runs as, or start a new session."
            );
        }
    }

    #[tokio::test]
    async fn an_account_at_its_limit_hides_the_logged_out_item_only_while_its_own_login_works() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::AtLimit);
        rig.write(&record);
        let (works, another) = (signed_in("a@example.com"), signed_in("b@example.com"));
        for (answer, expected) in [
            (Some(works.as_str()), false),
            (None, true),
            (Some("not json"), true),
            (Some(works.as_str()), false),
            (Some("not json"), false),
            (Some(another.as_str()), true),
        ] {
            rig.answer(Path::new(&record.directory), answer);

            rig.login.round().await;

            assert_eq!(logged_out_listed(&rig), expected, "{answer:?}");
            assert_eq!(rig.record(record.id).status, AccountStatus::AtLimit);
        }
    }

    #[tokio::test]
    async fn a_check_never_clears_at_limit() {
        let rig = Rig::new(Some("http://gateway"));
        let at_limit = Some(AtLimit {
            session: SessionId::random(),
            name: "work".into(),
        });
        for answer in [Some(signed_in("a@example.com")), None] {
            let mut record = rig.account("a@example.com", AccountStatus::AtLimit);
            record.at_limit.clone_from(&at_limit);
            rig.answer(Path::new(&record.directory), answer.as_deref());
            rig.write(&record);
            let before = rig.version();

            rig.login.round().await;

            let held = rig.record(record.id);
            assert_eq!(held.status, AccountStatus::AtLimit, "{answer:?}");
            assert_eq!(held.at_limit, at_limit, "{answer:?}");
            assert_eq!(rig.version(), before, "{answer:?}");
            let mut gone = record;
            gone.removed = true;
            rig.write(&gone);
        }
    }

    #[tokio::test]
    async fn each_live_directory_of_this_machine_is_checked_in_turn_under_its_own_folder() {
        let rig = Rig::new(Some("http://gateway"));
        let first = rig.account("a@example.com", AccountStatus::Ready);
        let second = rig.account("b@example.com", AccountStatus::Ready);
        let mut gone = rig.account("c@example.com", AccountStatus::Ready);
        gone.removed = true;
        for record in [&first, &second, &gone] {
            rig.write(record);
        }

        rig.login.round().await;

        let asked = rig.asked();
        assert_eq!(asked.len(), 4, "{asked:?}");
        for pair in asked.chunks(2) {
            let at = pair[0].strip_prefix("start ").unwrap();
            assert_eq!(pair[1], format!("end {at}"), "{asked:?}");
        }
        let checked: BTreeSet<&str> = asked
            .iter()
            .filter_map(|line| line.strip_prefix("start "))
            .collect();
        assert_eq!(
            checked,
            BTreeSet::from([first.directory.as_str(), second.directory.as_str()])
        );
    }

    #[tokio::test]
    async fn with_a_gateway_the_default_location_is_neither_checked_nor_published() {
        let rig = Rig::new(Some("http://gateway"));
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

        rig.login.round().await;

        assert!(rig.asked().is_empty());
        assert!(rig.records().is_empty());
        assert_eq!(rig.login.logged_out(), None);
    }

    #[tokio::test]
    async fn with_no_gateway_the_default_sign_in_is_published_once_as_the_default_login() {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

        let task = tokio::spawn(rig.login.clone().run());
        until("the default login", || !rig.records().is_empty()).await;
        until("a second round", || rig.asked().len() >= 4).await;
        task.abort();

        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        let record = &records[0];
        assert!(record.default_login);
        assert!(!record.removed);
        assert_eq!(record.owner, rig.me);
        assert_eq!(record.provider, Provider::Claude);
        assert_eq!(record.identity, identity("a@example.com"));
        assert_eq!(record.email, "a@example.com");
        assert_eq!(record.plan.subscription.as_deref(), Some("max"));
        assert_eq!(record.status, AccountStatus::Ready);
        assert_eq!(
            record.directory,
            rig.default_location().display().to_string()
        );
        assert!(
            rig.asked().iter().all(|line| line.ends_with(" default")),
            "the default login is checked once a round, in the daemon's own environment"
        );
    }

    #[tokio::test]
    async fn the_default_login_signing_out_marks_its_record_and_raises_the_item_while_a_directory_does_not()
     {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
        rig.login.round().await;
        let default = rig.records().pop().unwrap();
        let account = rig.account("b@example.com", AccountStatus::Ready);
        rig.write(&account);

        rig.login.round().await;

        assert_eq!(rig.login.logged_out(), None);
        assert_eq!(rig.record(account.id).status, AccountStatus::SignedOut);
        assert_eq!(rig.record(default.id).status, AccountStatus::Ready);

        rig.answer(&rig.default_location(), None);
        rig.login.round().await;

        assert_eq!(rig.login.logged_out(), Some(LoggedOut::NotLoggedIn));
        assert_eq!(rig.record(default.id).status, AccountStatus::SignedOut);
        assert_eq!(rig.records().len(), 2);

        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
        rig.login.round().await;

        assert_eq!(rig.login.logged_out(), None);
        assert_eq!(rig.record(default.id).status, AccountStatus::Ready);
        assert_eq!(rig.records().len(), 2);
    }

    #[tokio::test]
    async fn a_default_location_signed_in_as_another_identity_publishes_it_in_place_of_the_old() {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
        rig.login.round().await;
        let old = rig.records().pop().unwrap();
        rig.answer(&rig.default_location(), None);
        rig.login.round().await;
        let before = rig.version();

        rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
        rig.login.round().await;

        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        let new = &records[0];
        assert_eq!(new.id, old.id);
        assert_eq!(new.identity, identity("b@example.com"));
        assert_eq!(new.email, "b@example.com");
        assert!(new.default_login);
        assert_eq!(new.status, AccountStatus::Ready);
        assert!(rig.version() > before);
    }

    #[tokio::test]
    async fn a_default_sign_in_already_held_here_or_in_the_removed_set_is_not_published() {
        let rig = Rig::new(None);
        let held = rig.account("a@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&held.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&held);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

        rig.login.round().await;

        assert_eq!(rig.records().len(), 1);

        rig.removed_set(&["b@example.com"]);
        rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
        rig.login.round().await;

        assert!(
            rig.records()
                .iter()
                .all(|record| record.identity != identity("b@example.com"))
        );
    }

    #[tokio::test]
    async fn the_removed_set_marks_this_machines_records_and_keeps_every_directory() {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
        rig.login.round().await;
        let default = rig.records().pop().unwrap();
        let mut moved = rig.account("a@example.com", AccountStatus::SignedOut);
        moved.default_login = false;
        let kept = rig.account("b@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&kept.directory),
            Some(&signed_in("b@example.com")),
        );
        rig.write(&moved);
        rig.write(&kept);
        rig.login.removals().await;
        let before = rig.version();

        rig.removed_set(&["a@example.com"]);
        rig.login.removals().await;

        assert!(rig.record(default.id).removed);
        assert!(rig.record(moved.id).removed);
        assert!(!rig.record(kept.id).removed);
        assert!(rig.version() > before);
        assert!(rig.default_location().join("status.json").is_file());
        assert!(Path::new(&moved.directory).is_dir());
        assert_eq!(rig.record(default.id).directory, default.directory);

        let marked = rig.version();
        rig.login.round().await;
        rig.login.removals().await;
        assert_eq!(rig.version(), marked);
        assert_eq!(
            rig.records()
                .iter()
                .filter(|record| record.default_login)
                .count(),
            1
        );
    }

    mod key_accounts {
        use foundry_proto::factory::AccountKind;

        use super::*;

        fn codex(rig: &Rig, id: &str) -> AccountRecord {
            let record = AccountRecord {
                kind: AccountKind::ApiKey,
                provider: Provider::Codex,
                identity: IdentityKey::new("key", id),
                ..rig.account("Codex key", AccountStatus::Ready)
            };
            rig.write(&record);
            record
        }

        fn claude(rig: &Rig, id: &str) -> AccountRecord {
            let record = AccountRecord {
                kind: AccountKind::ApiKey,
                identity: IdentityKey::new("key", id),
                ..rig.account("Claude key", AccountStatus::Failed)
            };
            rig.write(&record);
            record
        }

        fn remove(rig: &Rig, provider: Provider, identity: &IdentityKey) {
            let mut store = rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(provider)
                .or_default()
                .removed
                .insert(identity.clone());
            store.apply_settings(held).unwrap();
        }

        #[tokio::test]
        async fn the_removed_set_of_each_provider_marks_only_that_providers_rows() {
            let rig = Rig::new(Some("http://gateway"));
            let (ours, theirs) = (claude(&rig, "one"), codex(&rig, "one"));

            remove(&rig, Provider::Codex, &theirs.identity);
            rig.login.removals().await;

            assert!(rig.record(theirs.id).removed);
            assert!(!rig.record(ours.id).removed);

            remove(&rig, Provider::Claude, &ours.identity);
            rig.login.removals().await;

            assert!(rig.record(ours.id).removed);
        }

        #[test]
        fn an_identity_is_barred_by_its_own_providers_settings() {
            let rig = Rig::new(None);
            let record = codex(&rig, "one");
            remove(&rig, Provider::Codex, &record.identity);
            let settings = rig.store.lock().unwrap().settings().unwrap();

            assert!(matches!(
                barred(&settings, Provider::Codex, &record.identity),
                Some(Refusal::Removed)
            ));
            assert!(barred(&settings, Provider::Claude, &record.identity).is_none());
        }

        #[tokio::test]
        async fn an_endpoint_is_barred_when_disabled_and_marked_when_removed_as_a_key_is() {
            let rig = Rig::new(Some("http://gateway"));
            let key = codex(&rig, "one");
            let endpoint = AccountRecord {
                kind: AccountKind::Endpoint,
                ..codex(&rig, "two")
            };
            rig.write(&endpoint);
            for record in [&key, &endpoint] {
                let mut store = rig.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.accounts
                    .providers
                    .entry(Provider::Codex)
                    .or_default()
                    .disabled
                    .insert(record.identity.clone());
                store.apply_settings(held).unwrap();
            }
            rig.login.removals().await;
            let settings = rig.store.lock().unwrap().settings().unwrap();
            for record in [&key, &endpoint] {
                assert!(matches!(
                    barred(&settings, Provider::Codex, &record.identity),
                    Some(Refusal::Disabled)
                ));
                assert!(!rig.record(record.id).removed);
            }

            remove(&rig, Provider::Codex, &endpoint.identity);
            rig.login.removals().await;

            let settings = rig.store.lock().unwrap().settings().unwrap();
            assert!(matches!(
                barred(&settings, Provider::Codex, &endpoint.identity),
                Some(Refusal::Removed)
            ));
            assert!(rig.record(endpoint.id).removed);
            assert!(!rig.record(key.id).removed);
        }

        #[test]
        fn a_key_sessions_command_sees_its_key_and_no_rival_the_daemon_holds() {
            let show = "echo \"[$ANTHROPIC_API_KEY][${ANTHROPIC_AUTH_TOKEN-unset}]\
                        [${ANTHROPIC_BASE_URL-unset}]\"";
            let ran = |names: &[&str]| {
                let argv = without(names, ["sh", "-c", show].map(str::to_owned).to_vec());
                let out = std::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .env("ANTHROPIC_AUTH_TOKEN", "daemon-token")
                    .env("ANTHROPIC_BASE_URL", "http://daemon")
                    .env(KEY_VAR, "account-key")
                    .output()
                    .unwrap();
                String::from_utf8(out.stdout).unwrap().trim().to_owned()
            };
            assert_eq!(ran(&KEY_RIVALS), "[account-key][unset][unset]");
            assert_eq!(ran(&[]), "[account-key][daemon-token][http://daemon]");
        }

        #[test]
        fn a_command_that_drops_nothing_is_unchanged() {
            let argv = vec!["claude".to_owned(), "--model".to_owned()];
            assert_eq!(without(&[], argv.clone()), argv);
        }
    }

    #[tokio::test]
    async fn the_removed_set_held_at_start_is_applied_by_a_machine_that_was_offline() {
        let rig = Rig::new(Some("http://gateway"));
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&record);
        rig.removed_set(&["a@example.com"]);

        let task = tokio::spawn(rig.login.clone().run());
        until("the record marked", || rig.record(record.id).removed).await;
        task.abort();
    }

    #[tokio::test]
    async fn a_running_check_marks_records_when_the_removed_set_changes() {
        let rig = Rig::new(Some("http://gateway"));
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&record);
        let login = Login::new(rig.login.claude.clone(), Some("http://gateway".into()));
        login.hold(rig.me, rig.store.clone(), Some(rig.default_location()));
        let login = Arc::new(login);

        let task = tokio::spawn(login.run());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!rig.record(record.id).removed);
        rig.removed_set(&["a@example.com"]);
        until("the record marked", || rig.record(record.id).removed).await;
        task.abort();
    }

    mod review_round_one {
        use foundry_proto::factory::FactoryRecord;

        use super::*;

        fn fresh(rig: &Rig) -> Login {
            let login = Login::new(rig.login.claude.clone(), Some("http://gateway".into()));
            login.hold(rig.me, rig.store.clone(), Some(rig.default_location()));
            login
        }

        fn live_defaults(rig: &Rig) -> Vec<AccountRecord> {
            rig.records()
                .into_iter()
                .filter(|record| record.default_login && !record.removed)
                .collect()
        }

        #[tokio::test]
        async fn a_default_login_record_whose_folder_is_not_the_default_location_is_checked_in_its_own_folder()
         {
            let rig = Rig::new(None);
            rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
            let mut moved = rig.account("a@example.com", AccountStatus::SignedOut);
            moved.default_login = true;
            rig.answer(
                Path::new(&moved.directory),
                Some(&signed_in("a@example.com")),
            );
            rig.write(&moved);

            rig.login.round().await;

            assert_eq!(rig.record(moved.id).status, AccountStatus::Ready);
            assert!(
                rig.asked().contains(&format!("start {}", moved.directory)),
                "{:?}",
                rig.asked()
            );
        }

        #[tokio::test]
        async fn a_live_record_the_removed_set_names_is_marked_by_a_running_check_as_by_one_just_started()
         {
            let rig = Rig::new(Some("http://gateway"));
            rig.removed_set(&["a@example.com"]);
            rig.login.removals().await;
            let running = rig.account("a@example.com", AccountStatus::Ready);
            rig.write(&running);

            rig.other_setting_changed();
            rig.login.removals().await;

            assert!(rig.record(running.id).removed);

            let restarted = rig.account("a@example.com", AccountStatus::Ready);
            rig.write(&restarted);
            fresh(&rig).removals().await;

            assert!(rig.record(restarted.id).removed);
        }

        #[tokio::test]
        async fn a_removal_that_lands_with_a_re_add_in_one_settings_change_still_marks_the_record()
        {
            let rig = Rig::new(Some("http://gateway"));
            rig.removed_set(&["a@example.com"]);
            rig.login.removals().await;
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.write(&record);
            rig.removed_set(&[]);
            rig.removed_set(&["a@example.com"]);

            rig.login.removals().await;

            assert!(rig.record(record.id).removed);
        }

        #[tokio::test]
        async fn another_machines_records_are_neither_checked_nor_marked() {
            let rig = Rig::new(Some("http://gateway"));
            let other = MachineId::random();
            let theirs = AccountRecord {
                owner: other,
                ..rig.account("a@example.com", AccountStatus::Ready)
            };
            rig.store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: other,
                        version: 1,
                        body: FactoryBody::Account(theirs.clone()),
                    },
                    other,
                )
                .unwrap();
            rig.removed_set(&["a@example.com"]);

            rig.login.round().await;
            rig.login.removals().await;
            fresh(&rig).removals().await;

            assert!(rig.asked().is_empty(), "{:?}", rig.asked());
            assert_eq!(rig.record(theirs.id), theirs);
            assert_eq!(
                rig.store
                    .lock()
                    .unwrap()
                    .highest_factory_version(other)
                    .unwrap(),
                Some(1)
            );
        }

        #[tokio::test]
        async fn the_default_location_signed_in_as_one_identity_after_another_keeps_one_default_login()
         {
            let rig = Rig::new(None);
            for email in ["a@example.com", "b@example.com", "c@example.com"] {
                rig.answer(&rig.default_location(), Some(&signed_in(email)));
                rig.login.round().await;
                rig.login.round().await;

                let defaults = live_defaults(&rig);
                assert_eq!(defaults.len(), 1, "{defaults:?}");
                assert_eq!(defaults[0].identity, identity(email));
                assert_eq!(defaults[0].email, email);
                assert_eq!(defaults[0].status, AccountStatus::Ready);
                assert_eq!(
                    defaults[0].directory,
                    rig.default_location().display().to_string()
                );
            }
            assert_eq!(rig.records().len(), 1, "{:?}", rig.records());
        }

        #[tokio::test]
        async fn the_default_location_signed_in_as_an_identity_held_elsewhere_signs_its_record_out_and_adds_none()
         {
            let rig = Rig::new(None);
            rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
            rig.login.round().await;
            let default = live_defaults(&rig).pop().unwrap();
            let held = rig.account("b@example.com", AccountStatus::Ready);
            rig.answer(
                Path::new(&held.directory),
                Some(&signed_in("b@example.com")),
            );
            rig.write(&held);

            rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
            rig.login.round().await;

            assert_eq!(rig.records().len(), 2, "{:?}", rig.records());
            let after = rig.record(default.id);
            assert_eq!(after.identity, identity("a@example.com"));
            assert_eq!(after.status, AccountStatus::SignedOut);
        }

        #[tokio::test]
        async fn a_record_going_at_limit_while_its_check_runs_stays_at_limit() {
            let rig = Rig::new(Some("http://gateway"));
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("b@example.com")),
            );
            rig.write(&record);
            let at_limit = AccountRecord {
                status: AccountStatus::AtLimit,
                at_limit: Some(AtLimit {
                    session: SessionId::random(),
                    name: "work".into(),
                }),
                ..record.clone()
            };

            let round = rig.login.round();
            let hit = async {
                until("the check to start", || !rig.asked().is_empty()).await;
                rig.write(&at_limit);
                rig.version()
            };
            let ((), written) = tokio::join!(round, hit);

            assert_eq!(rig.record(record.id), at_limit);
            assert_eq!(rig.version(), written);
        }
    }

    mod codex_factory_work {
        use foundry_proto::factory::AccountKind;

        use super::*;
        use crate::accounts::{key_name, url_name};
        use crate::secrets::MemorySecrets;

        struct Keys {
            rig: Rig,
            secrets: Arc<MemorySecrets>,
        }

        impl Keys {
            fn new() -> Self {
                let rig = Rig::new(None);
                let secrets = Arc::new(MemorySecrets::default());
                rig.login.set_secrets(secrets.clone());
                Self { rig, secrets }
            }

            fn account(
                &self,
                kind: AccountKind,
                label: &str,
                status: AccountStatus,
            ) -> AccountRecord {
                let record = AccountRecord {
                    provider: Provider::Codex,
                    kind,
                    identity: IdentityKey::new("key", label),
                    ..self.rig.account(label, status)
                };
                self.secrets
                    .set(&key_name(record.id), &format!("sk-{label}"))
                    .unwrap();
                self.secrets
                    .set(&url_name(record.id), "https://models.test/v1")
                    .unwrap();
                self.rig.write(&record);
                record
            }

            fn ordered(&self, first: &[&AccountRecord]) {
                let mut store = self.rig.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.accounts
                    .providers
                    .entry(Provider::Codex)
                    .or_default()
                    .order = first.iter().map(|record| record.identity.clone()).collect();
                store.apply_settings(held).unwrap();
            }

            async fn chosen(
                &self,
                try_again: bool,
            ) -> Result<(String, String, Option<String>), (&'static str, String)> {
                match self
                    .rig
                    .login
                    .choose_codex_for_factory_work(try_again)
                    .await
                {
                    Ok(bound) => {
                        let key = bound.key.expect("factory work is paid for by a key");
                        Ok((bound.account.directory, key.value, key.base_url))
                    }
                    Err(SessionError::Account { reason, said }) => Err((reason, said)),
                    Err(other) => panic!("not an account refusal: {other}"),
                }
            }
        }

        const NONE: &str =
            "Codex factory work needs an OpenAI API key or an endpoint on this machine.";

        #[tokio::test]
        async fn the_first_key_or_endpoint_pays_and_a_plan_before_it_never_does() {
            for (kind, base_url) in [
                (AccountKind::ApiKey, None),
                (
                    AccountKind::Endpoint,
                    Some("https://models.test/v1".to_owned()),
                ),
            ] {
                let keys = Keys::new();
                let plan = keys.account(AccountKind::Subscription, "plan", AccountStatus::Ready);
                let ours = keys.account(kind, "ours", AccountStatus::Ready);
                keys.ordered(&[&plan, &ours]);
                assert_eq!(
                    keys.chosen(false).await,
                    Ok((ours.directory, "sk-ours".to_owned(), base_url))
                );
            }
        }

        #[tokio::test]
        async fn a_machine_with_only_a_plan_is_refused_with_the_sentence() {
            let keys = Keys::new();
            assert_eq!(
                keys.chosen(false).await,
                Err(("no_account", NONE.to_owned()))
            );
            keys.account(AccountKind::Subscription, "plan", AccountStatus::Ready);
            assert_eq!(
                keys.chosen(false).await,
                Err(("no_account", NONE.to_owned()))
            );
        }

        #[tokio::test]
        async fn a_first_key_that_is_not_ready_is_refused_and_the_next_is_not_tried() {
            for (status, refused) in [
                (AccountStatus::Failed, "account_turn_failed"),
                (AccountStatus::AtLimit, "account_at_limit"),
            ] {
                let keys = Keys::new();
                let first = keys.account(AccountKind::ApiKey, "first", status);
                let next = keys.account(AccountKind::ApiKey, "next", AccountStatus::Ready);
                keys.ordered(&[&first, &next]);
                let (reason, said) = keys.chosen(false).await.unwrap_err();
                assert_eq!(reason, refused);
                assert!(said.starts_with("first "), "{said}");
                assert!(!said.contains("sk-"), "{said}");
                assert_eq!(keys.chosen(true).await.unwrap().1, "sk-first");
            }
        }
    }

    mod codex_checks {
        use foundry_proto::factory::AccountKind;

        use super::*;

        mod grok {
            use super::*;

            fn grok(codex: &Codex) -> AccountRecord {
                let record = AccountRecord {
                    provider: Provider::Grok,
                    identity: IdentityKey::new("grok", "work"),
                    ..codex.rig.account("work", AccountStatus::Ready)
                };
                codex.exits(&record, 1);
                std::fs::write(Path::new(&record.directory).join("auth.json"), "{ }").unwrap();
                codex.rig.write(&record);
                record
            }

            fn claude(codex: &Codex) -> AccountRecord {
                let record = codex.rig.account("a@example.com", AccountStatus::Ready);
                codex.rig.answer(
                    Path::new(&record.directory),
                    Some(&signed_in("a@example.com")),
                );
                codex.rig.write(&record);
                record
            }

            async fn picked(codex: &Codex, pick: Option<&IdentityKey>) -> [Option<String>; 2] {
                let login = &codex.rig.login;
                let claude = login.choose(pick, false).await;
                let bound = login.choose_codex(pick, false).await;
                [
                    claude.map(|bound| bound.map(|bound| bound.account.directory)),
                    bound.map(|bound| Some(bound.account.directory)),
                ]
                .map(|chosen| match chosen {
                    Ok(directory) => directory,
                    Err(error) => Some(reason(error).to_owned()),
                })
            }

            #[test]
            fn grok_is_not_one_of_the_providers_the_factory_chooses_from() {
                assert!(!crate::accounts::PROVIDERS.contains(&Provider::Grok));
            }

            #[tokio::test]
            async fn a_ready_grok_account_is_asked_nothing_and_never_written_by_a_round() {
                let codex = Codex::new();
                let grok = grok(&codex);
                let claude = claude(&codex);
                let work = codex.account("Work", AccountStatus::SignedOut, 0);

                codex.rig.login.round().await;

                assert_eq!(codex.rig.record(grok.id), grok);
                assert_eq!(codex.status(&claude), AccountStatus::Ready);
                assert_eq!(codex.status(&work), AccountStatus::Ready);
                assert_eq!(codex.asked(), [format!("login status {}", work.directory)]);
                let asked = codex.rig.asked();
                assert!(
                    asked.iter().any(|line| line.contains(&claude.directory)),
                    "{asked:?}"
                );
                assert!(
                    !asked.iter().any(|line| line.contains(&grok.directory)),
                    "{asked:?}"
                );
            }

            #[tokio::test]
            async fn a_ready_grok_account_changes_no_choice_for_claude_or_codex() {
                let codex = Codex::new();
                grok(&codex);
                let claude = claude(&codex);
                let work = codex.account("Work", AccountStatus::Ready, 0);

                assert_eq!(
                    picked(&codex, None).await,
                    [Some(claude.directory), Some(work.directory)]
                );
            }

            #[tokio::test]
            async fn a_machine_with_only_a_grok_account_has_none_for_claude_or_codex() {
                let codex = Codex::new();
                let grok = grok(&codex);
                let none = |provider| Some(Refusal::NoAccount(provider).reason().to_owned());

                for pick in [None, Some(&grok.identity)] {
                    assert_eq!(
                        picked(&codex, pick).await,
                        [none(Provider::Claude), none(Provider::Codex)],
                        "{pick:?}"
                    );
                }
                assert_eq!(codex.rig.records(), [grok]);
            }
        }

        struct Codex {
            rig: Rig,
        }

        impl Codex {
            fn new() -> Self {
                let rig = Rig::new(Some("http://gateway"));
                let script = rig.root.path().join("codex");
                std::fs::write(
                    &script,
                    "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     echo \"$* $CODEX_HOME\" >> \"$here/codex-asked\"\n\
                     until [ -s \"$CODEX_HOME/exit\" ]; do sleep 0.02; done\n\
                     exit \"$(cat \"$CODEX_HOME/exit\")\"\n",
                )
                .unwrap();
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
                rig.login
                    .set_codex(vec![script.to_string_lossy().into_owned()]);
                Self { rig }
            }

            fn account(&self, label: &str, status: AccountStatus, exit: i32) -> AccountRecord {
                let record = AccountRecord {
                    provider: Provider::Codex,
                    identity: IdentityKey::new("chatgpt", label),
                    ..self.rig.account(label, status)
                };
                self.exits(&record, exit);
                self.rig.write(&record);
                record
            }

            fn exits(&self, record: &AccountRecord, exit: i32) {
                std::fs::write(Path::new(&record.directory).join("exit"), exit.to_string())
                    .unwrap();
            }

            fn asked(&self) -> Vec<String> {
                std::fs::read_to_string(self.rig.root.path().join("codex-asked"))
                    .map(|text| text.lines().map(str::to_owned).collect())
                    .unwrap_or_default()
            }

            fn status(&self, record: &AccountRecord) -> AccountStatus {
                self.rig.record(record.id).status
            }

            fn set(&self, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
                let mut store = self.rig.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                change(held.accounts.providers.entry(Provider::Codex).or_default());
                store.apply_settings(held).unwrap();
            }

            async fn resumed(&self, record: &AccountRecord) -> Result<String, &'static str> {
                let account = SessionAccount {
                    identity: record.identity.clone(),
                    directory: record.directory.clone(),
                };
                let resumed = self.rig.login.resume_codex(&account).await;
                resumed.map(|bound| bound.account.directory).map_err(reason)
            }

            async fn chosen(&self, record: &AccountRecord) -> Result<String, &'static str> {
                let pick = Some(&record.identity);
                let chosen = self.rig.login.choose_codex(pick, false).await;
                chosen.map(|bound| bound.account.directory).map_err(reason)
            }
        }

        fn reason(error: SessionError) -> &'static str {
            match error {
                SessionError::Account { reason, .. } => reason,
                other => panic!("not an account refusal: {other}"),
            }
        }

        const CASES: [(AccountStatus, i32, AccountStatus); 8] = [
            (AccountStatus::SignedOut, 0, AccountStatus::Ready),
            (AccountStatus::Ready, 1, AccountStatus::SignedOut),
            (AccountStatus::Ready, 3, AccountStatus::Ready),
            (AccountStatus::SignedOut, 3, AccountStatus::SignedOut),
            (AccountStatus::Failed, 0, AccountStatus::Failed),
            (AccountStatus::Failed, 1, AccountStatus::Failed),
            (AccountStatus::AtLimit, 0, AccountStatus::AtLimit),
            (AccountStatus::AtLimit, 1, AccountStatus::AtLimit),
        ];

        #[tokio::test]
        async fn the_round_a_resume_and_a_start_each_write_what_the_exit_code_says() {
            for (before, exit, after) in CASES {
                for at in ["round", "resume", "start"] {
                    let codex = Codex::new();
                    let record = codex.account("Work", before, exit);

                    match at {
                        "round" => codex.rig.login.round().await,
                        "resume" => drop(codex.resumed(&record).await),
                        _ => drop(codex.chosen(&record).await),
                    }

                    assert_eq!(
                        codex.status(&record),
                        after,
                        "{at}: {before:?}, exit {exit}"
                    );
                    assert_eq!(
                        codex.asked(),
                        [format!("login status {}", record.directory)],
                        "{at}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn a_resume_answers_from_the_check() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            let there = record.directory.clone();
            assert_eq!(codex.resumed(&record).await, Ok(there));

            codex.exits(&record, 1);
            assert_eq!(
                codex.resumed(&record).await,
                Err(Refusal::SignedOut.reason())
            );

            codex.exits(&record, 3);
            assert_eq!(codex.resumed(&record).await, Err(Refusal::Failed.reason()));
        }

        #[tokio::test]
        async fn a_start_answers_from_the_check_and_binds_the_accounts_folder() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            let there = record.directory.clone();
            assert_eq!(codex.chosen(&record).await, Ok(there));

            codex.exits(&record, 1);
            assert_eq!(
                codex.chosen(&record).await,
                Err(Refusal::SignedOut.reason())
            );

            codex.exits(&record, 3);
            assert_eq!(codex.chosen(&record).await, Err(Refusal::Failed.reason()));
        }

        #[tokio::test]
        async fn an_account_disabled_while_it_is_checked_does_not_start() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            let exit = Path::new(&record.directory).join("exit");
            std::fs::remove_file(&exit).unwrap();

            let (chosen, ()) = tokio::join!(codex.chosen(&record), async {
                while codex.asked().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                codex.set(|held| {
                    held.disabled.insert(record.identity.clone());
                });
                codex.exits(&record, 0);
            });

            assert_eq!(chosen, Err(Refusal::SignedOut.reason()));
        }

        #[tokio::test]
        async fn a_start_binds_the_account_it_picks_and_not_the_first_in_the_order() {
            let codex = Codex::new();
            let first = codex.account("First", AccountStatus::Ready, 0);
            let picked = codex.account("Picked", AccountStatus::Ready, 0);
            codex.set(|held| {
                held.order = vec![first.identity.clone(), picked.identity.clone()];
            });

            assert_eq!(codex.chosen(&picked).await, Ok(picked.directory.clone()));
            assert_eq!(
                codex.asked(),
                [format!("login status {}", picked.directory)]
            );
        }

        #[tokio::test]
        async fn an_account_signed_in_again_elsewhere_while_it_is_checked_does_not_start() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            let exit = Path::new(&record.directory).join("exit");
            std::fs::remove_file(&exit).unwrap();

            let (chosen, ()) = tokio::join!(codex.chosen(&record), async {
                while codex.asked().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                codex.rig.write(&AccountRecord {
                    removed: true,
                    ..record.clone()
                });
                let again = codex.account("Work", AccountStatus::Ready, 0);
                assert_ne!(again.id, record.id);
                codex.exits(&record, 0);
            });

            assert_eq!(chosen, Err(Refusal::SignedOut.reason()));
        }

        #[tokio::test]
        async fn a_disabled_or_removed_account_is_refused_unchecked() {
            for (removed, refusal) in [(false, Refusal::Disabled), (true, Refusal::Removed)] {
                let codex = Codex::new();
                let record = codex.account("Work", AccountStatus::Ready, 0);
                codex.set(|held| {
                    let bars = if removed {
                        &mut held.removed
                    } else {
                        &mut held.disabled
                    };
                    bars.insert(record.identity.clone());
                });

                assert_eq!(codex.resumed(&record).await, Err(refusal.reason()));
                assert_eq!(
                    codex.chosen(&record).await,
                    Err(Refusal::NoAccount(Provider::Codex).reason())
                );
                assert!(codex.asked().is_empty());
            }
        }

        #[tokio::test]
        async fn a_folder_that_is_gone_is_refused_unchecked() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            std::fs::remove_dir_all(&record.directory).unwrap();

            assert_eq!(codex.resumed(&record).await, Err(Refusal::Gone.reason()));
            assert!(codex.asked().is_empty());
        }

        #[tokio::test]
        async fn an_account_that_is_not_a_subscription_is_never_checked() {
            for kind in [
                AccountKind::ApiKey,
                AccountKind::Endpoint,
                AccountKind::Unknown,
            ] {
                let codex = Codex::new();
                let record = AccountRecord {
                    kind,
                    ..codex.account("Work", AccountStatus::Ready, 1)
                };
                codex.rig.write(&record);

                codex.rig.login.round().await;
                let _ = codex.resumed(&record).await;
                let _ = codex.chosen(&record).await;

                assert_eq!(codex.status(&record), AccountStatus::Ready);
                assert!(codex.asked().is_empty());
            }
        }

        #[tokio::test]
        async fn an_account_removed_during_a_check_keeps_its_removal_and_its_status() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 1);
            let exit = Path::new(&record.directory).join("exit");
            std::fs::remove_file(&exit).unwrap();
            let removed = AccountRecord {
                removed: true,
                ..record.clone()
            };

            tokio::join!(codex.rig.login.round(), async {
                while codex.asked().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                codex.rig.write(&removed);
                codex.exits(&record, 1);
            });

            assert_eq!(codex.rig.record(record.id), removed);
        }

        #[tokio::test]
        async fn a_removed_label_marks_the_codex_record_alone_and_keeps_its_folder() {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            let other = codex.account("Home", AccountStatus::Ready, 0);
            let claude = AccountRecord {
                identity: record.identity.clone(),
                ..codex.rig.account("Work", AccountStatus::Ready)
            };
            codex.rig.write(&claude);
            codex.set(|held| {
                held.removed.insert(record.identity.clone());
            });

            codex.rig.login.removals().await;

            assert!(codex.rig.record(record.id).removed);
            assert!(!codex.rig.record(other.id).removed);
            assert!(!codex.rig.record(claude.id).removed);
            assert!(Path::new(&record.directory).join("exit").exists());
        }
    }

    mod accounts_by_key {
        use foundry_proto::factory::AccountKind;

        use super::*;

        const KINDS: [AccountKind; 2] = [AccountKind::ApiKey, AccountKind::Endpoint];
        const BY_TOKEN: &str = r#"{"loggedIn":true,"authMethod":"oauth_token"}"#;
        const DEFAULT_ASKED: [&str; 2] = ["start default", "end default"];
        const TURN_FAILED: &str = "Team key has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.";

        fn held_key(rig: &Rig, kind: AccountKind, status: AccountStatus) -> AccountRecord {
            let record = rig.account("Team key", status);
            let record = AccountRecord {
                kind,
                identity: IdentityKey::new("key", &record.id.to_string()),
                ..record
            };
            rig.write(&record);
            record
        }

        fn signed_in_here(rig: &Rig, email: &str) -> AccountRecord {
            let record = rig.account(email, AccountStatus::Ready);
            rig.answer(Path::new(&record.directory), Some(&signed_in(email)));
            rig.write(&record);
            record
        }

        fn settled(rig: &Rig, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
            let mut store = rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(held.accounts.providers.entry(Provider::Claude).or_default());
            store.apply_settings(held).unwrap();
        }

        fn on(record: &AccountRecord) -> SessionAccount {
            SessionAccount {
                identity: record.identity.clone(),
                directory: record.directory.clone(),
            }
        }

        fn bound_to(record: &AccountRecord) -> Option<Bound> {
            Some(Bound {
                account: on(record),
                config_dir: Some(PathBuf::from(&record.directory)),
            })
        }

        fn refusal(error: SessionError) -> (&'static str, String) {
            match error {
                SessionError::Account { reason, said } => (reason, said),
                other => panic!("not an account refusal: {other}"),
            }
        }

        async fn refused(rig: &Rig, pick: Option<&IdentityKey>) -> (&'static str, String) {
            refusal(rig.login.choose(pick, false).await.unwrap_err())
        }

        #[tokio::test]
        async fn a_machine_whose_only_account_is_the_key_starts_on_it_with_no_check_of_the_key() {
            for kind in KINDS {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, AccountStatus::Ready);
                let before = rig.version();

                let got = rig.login.choose(None, false).await.unwrap();

                assert_eq!(got, bound_to(&key), "{kind:?}");
                assert_eq!(rig.asked(), DEFAULT_ASKED, "{kind:?}");
                assert_eq!(rig.version(), before, "{kind:?}");
            }
        }

        #[tokio::test]
        async fn a_default_login_with_no_record_is_found_and_used_before_the_key() {
            for kind in KINDS {
                for status in [
                    AccountStatus::Ready,
                    AccountStatus::Failed,
                    AccountStatus::AtLimit,
                ] {
                    let rig = Rig::new(None);
                    let key = held_key(&rig, kind, status);
                    rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

                    let got = rig.login.choose(None, false).await.unwrap().unwrap();

                    assert_eq!(got.account.identity, identity("d@example.com"));
                    assert_eq!(got.config_dir, None);
                    assert_eq!(rig.record(key.id), key);
                    assert_eq!(rig.records().len(), 2);
                }
            }
        }

        #[tokio::test]
        async fn a_default_login_found_disabled_or_removed_leaves_the_key_to_start() {
            for removed in [false, true] {
                let rig = Rig::new(None);
                let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
                rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
                settled(&rig, |held| {
                    if removed {
                        held.removed.insert(identity("d@example.com"));
                    } else {
                        held.disabled.insert(identity("d@example.com"));
                    }
                });

                let got = rig.login.choose(None, false).await.unwrap();

                assert_eq!(got, bound_to(&key), "removed {removed}");
            }
        }

        #[tokio::test]
        async fn a_default_login_with_no_identity_starts_there_and_not_on_the_key() {
            let rig = Rig::new(None);
            held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.answer(&rig.default_location(), Some(BY_TOKEN));

            assert_eq!(rig.login.choose(None, false).await.unwrap(), None);
        }

        #[tokio::test]
        async fn a_default_login_check_that_did_not_run_is_refused_and_the_key_is_not_used() {
            let rig = Rig::new(None);
            held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.answer(&rig.default_location(), Some("not json"));

            let (reason, said) = refused(&rig, None).await;

            assert_eq!(reason, "no_account");
            assert_eq!(said, "No Claude account is signed in on this machine.");
            assert_eq!(rig.asked(), DEFAULT_ASKED);
        }

        #[tokio::test]
        async fn a_default_login_whose_record_cannot_be_written_is_refused_and_the_key_is_not_used()
        {
            let rig = Rig::new(None);
            held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
            rig.store
                .lock()
                .unwrap()
                .fail(crate::store::Op::ApplyFactory, 1);

            assert_eq!(refused(&rig, None).await.0, "no_account");
        }

        #[tokio::test]
        async fn a_sign_in_held_here_is_used_before_the_key_and_the_default_login_is_not_asked() {
            let rig = Rig::new(None);
            held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            let sign_in = signed_in_here(&rig, "z@example.com");

            let got = rig.login.choose(None, false).await.unwrap();

            assert_eq!(got, bound_to(&sign_in));
            assert!(!rig.asked().contains(&DEFAULT_ASKED[0].to_owned()));
        }

        #[tokio::test]
        async fn a_save_of_the_order_that_puts_the_key_first_starts_on_it_and_asks_for_no_login() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            signed_in_here(&rig, "a@example.com");
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
            settled(&rig, |held| {
                held.order = vec![key.identity.clone(), identity("a@example.com")];
            });

            let got = rig.login.choose(None, false).await.unwrap();

            assert_eq!(got, bound_to(&key));
            assert_eq!(rig.asked(), Vec::<String>::new());
        }

        #[derive(Clone, Copy, Debug)]
        enum Arrival {
            KeyFirst,
            LoginFirst,
            KeyAfterAStart,
        }

        const ARRIVALS: [Arrival; 3] = [
            Arrival::KeyFirst,
            Arrival::LoginFirst,
            Arrival::KeyAfterAStart,
        ];

        async fn starts_at_its_default_login(rig: &Rig, email: &str) {
            let got = rig.login.choose(None, false).await.unwrap().unwrap();
            assert_eq!(got.account.identity, identity(email));
            assert_eq!(got.config_dir, None);
        }

        fn peers_records(rig: &Rig, records: Vec<AccountRecord>) {
            let peer = MachineId::random();
            let mut store = rig.store.lock().unwrap();
            for (version, record) in (1..).zip(records) {
                store
                    .apply_factory(
                        &foundry_proto::factory::FactoryRecord {
                            owner: peer,
                            version,
                            body: FactoryBody::Account(AccountRecord {
                                id: AccountId::random(),
                                owner: peer,
                                ..record
                            }),
                        },
                        peer,
                    )
                    .unwrap();
            }
        }

        #[tokio::test]
        async fn a_key_beside_each_machines_own_login_starts_nothing_until_the_order_puts_it_first()
        {
            for (kind, arrival) in KINDS.into_iter().flat_map(|k| ARRIVALS.map(|a| (k, a))) {
                let rig = Rig::new(None);
                rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
                let shared = IdentityKey::new("key", "shared");
                let arrives = || {
                    let key = AccountRecord {
                        kind,
                        identity: shared.clone(),
                        ..rig.account("Team key", AccountStatus::Ready)
                    };
                    rig.write(&key);
                    peers_records(
                        &rig,
                        vec![
                            key.clone(),
                            rig.account("a@example.com", AccountStatus::Ready),
                        ],
                    );
                    key
                };
                let key = match arrival {
                    Arrival::KeyFirst => {
                        let key = arrives();
                        rig.login.round().await;
                        key
                    }
                    Arrival::LoginFirst => {
                        rig.login.round().await;
                        arrives()
                    }
                    Arrival::KeyAfterAStart => {
                        starts_at_its_default_login(&rig, "b@example.com").await;
                        arrives()
                    }
                };

                starts_at_its_default_login(&rig, "b@example.com").await;

                settled(&rig, |held| held.order = vec![shared.clone()]);
                assert_eq!(
                    rig.login.choose(None, false).await.unwrap(),
                    bound_to(&key),
                    "{kind:?} {arrival:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_start_just_after_the_gateway_is_cleared_uses_the_login_and_not_the_key() {
            use crate::secrets::{GATEWAY_URL, MemorySecrets};

            let rig = Rig::new(None);
            let secrets = Arc::new(MemorySecrets::default());
            rig.login.set_secrets(secrets.clone());
            secrets
                .set(GATEWAY_URL, "http://stored.test/gateway")
                .unwrap();
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
            rig.login.round().await;
            assert_eq!(rig.asked(), Vec::<String>::new());
            assert_eq!(rig.records(), vec![key]);

            secrets.set(GATEWAY_URL, "").unwrap();

            starts_at_its_default_login(&rig, "d@example.com").await;
        }

        #[tokio::test]
        async fn a_subscription_whose_check_did_not_run_is_account_failed_and_try_again_starts_none()
         {
            let rig = Rig::new(None);
            held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            let sign_in = signed_in_here(&rig, "a@example.com");
            rig.answer(Path::new(&sign_in.directory), Some("not json"));

            for try_again in [false, true] {
                let error = rig.login.choose(None, try_again).await.unwrap_err();
                assert_eq!(
                    refusal(error),
                    (
                        "account_failed",
                        "a@example.com could not be checked on this machine; see the daemon log."
                            .to_owned()
                    ),
                    "try_again {try_again}"
                );
            }
        }

        #[tokio::test]
        async fn a_sign_in_at_its_limit_refuses_the_start_and_the_key_beside_it_is_not_used() {
            for kind in KINDS {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, AccountStatus::Ready);
                let sign_in = signed_in_here(&rig, "a@example.com");
                let at_limit = AccountRecord {
                    status: AccountStatus::AtLimit,
                    ..sign_in
                };
                rig.write(&at_limit);

                let (reason, said) = refused(&rig, None).await;

                assert_eq!(reason, "account_at_limit", "{kind:?}");
                assert_eq!(
                    said,
                    "a@example.com hit its usage limit on this machine. Try again, or pick another account."
                );
                assert_eq!(rig.record(at_limit.id), at_limit);
                assert_eq!(rig.record(key.id), key);
            }
        }

        #[tokio::test]
        async fn a_sign_in_found_logged_out_refuses_the_start_and_the_key_beside_it_is_not_used() {
            for kind in KINDS {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, AccountStatus::Ready);
                let sign_in = signed_in_here(&rig, "a@example.com");
                rig.answer(Path::new(&sign_in.directory), None);

                assert_eq!(
                    refused(&rig, None).await.0,
                    "account_signed_out",
                    "{kind:?}"
                );
                assert_eq!(rig.record(sign_in.id).status, AccountStatus::SignedOut);
                assert_eq!(
                    refused(&rig, None).await.0,
                    "account_signed_out",
                    "{kind:?}"
                );
                assert_eq!(rig.record(key.id), key);
            }
        }

        #[tokio::test]
        async fn the_folder_of_every_kind_of_account_held_here_is_closed_to_a_factory_session() {
            let rig = Rig::new(None);
            let mut held: Vec<PathBuf> = [
                AccountKind::Subscription,
                AccountKind::ApiKey,
                AccountKind::Endpoint,
                AccountKind::Unknown,
            ]
            .map(|kind| PathBuf::from(held_key(&rig, kind, AccountStatus::Ready).directory))
            .into();
            held.push(rig.default_location());
            held.sort();
            let removed = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.write(&AccountRecord {
                removed: true,
                ..removed
            });

            let mut closed = rig.login.config_dirs().await.unwrap();

            closed.sort();
            assert_eq!(closed, held);
        }

        #[tokio::test]
        async fn a_picked_key_starts_past_the_sign_ins_and_asks_for_no_login() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::Endpoint, AccountStatus::Ready);
            signed_in_here(&rig, "a@example.com");

            let got = rig.login.choose(Some(&key.identity), false).await.unwrap();

            assert_eq!(got, bound_to(&key));
            assert_eq!(rig.asked(), Vec::<String>::new());
        }

        #[tokio::test]
        async fn a_key_of_a_kind_this_build_does_not_know_starts_nothing() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::Unknown, AccountStatus::Ready);

            assert_eq!(refused(&rig, None).await.0, "no_account");
            assert_eq!(refused(&rig, Some(&key.identity)).await.0, "no_account");
        }

        #[tokio::test]
        async fn a_failed_key_is_refused_with_try_again_and_one_try_leaves_it_failed() {
            for kind in KINDS {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, AccountStatus::Failed);
                let refusal = ("account_turn_failed", TURN_FAILED.to_owned());

                assert_eq!(refused(&rig, None).await, refusal, "{kind:?}");
                assert_eq!(refused(&rig, Some(&key.identity)).await, refusal);
                assert_eq!(
                    rig.login.choose(Some(&key.identity), true).await.unwrap(),
                    bound_to(&key)
                );
                assert_eq!(rig.record(key.id), key);
                assert_eq!(refused(&rig, None).await, refusal);
            }
        }

        #[tokio::test]
        async fn a_failed_key_first_in_the_order_holds_the_start_and_does_not_move_it() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Failed);
            signed_in_here(&rig, "a@example.com");
            settled(&rig, |held| held.order = vec![key.identity.clone()]);

            assert_eq!(refused(&rig, None).await.0, "account_turn_failed");
            assert_eq!(rig.asked(), Vec::<String>::new());
        }

        #[tokio::test]
        async fn a_key_the_vendor_refused_is_ready_again_after_try_again_completes_a_turn() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            let by = AtLimit {
                session: SessionId::random(),
                name: "build".into(),
            };
            let spent = on(&key);
            let turn = |end| rig.login.turn_ended(Provider::Claude, &spent, end, &by);

            turn(TurnEnd::Refused).await.unwrap();
            assert_eq!(rig.record(key.id).status, AccountStatus::Failed);
            assert_eq!(refused(&rig, None).await.0, "account_turn_failed");
            assert_eq!(rig.login.choose(None, true).await.unwrap(), bound_to(&key));

            turn(TurnEnd::Completed).await.unwrap();
            assert_eq!(rig.record(key.id), key);
            assert_eq!(rig.login.choose(None, false).await.unwrap(), bound_to(&key));
        }

        #[tokio::test]
        async fn a_rate_limited_key_is_at_limit_until_try_again_completes_a_turn() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            let by = AtLimit {
                session: SessionId::random(),
                name: "build".into(),
            };
            let spent = on(&key);
            let turn = |end| rig.login.turn_ended(Provider::Claude, &spent, end, &by);

            turn(TurnEnd::RateLimited).await.unwrap();
            assert_eq!(rig.record(key.id).at_limit, Some(by.clone()));
            let (reason, said) = refused(&rig, None).await;
            assert_eq!(reason, "account_at_limit");
            assert_eq!(
                said,
                "Team key hit its usage limit on this machine. Try again, or pick another account."
            );
            assert_eq!(rig.login.choose(None, true).await.unwrap(), bound_to(&key));
            assert_eq!(rig.record(key.id).status, AccountStatus::AtLimit);

            turn(TurnEnd::Completed).await.unwrap();
            assert_eq!(rig.record(key.id), key);
        }

        #[tokio::test]
        async fn a_turn_on_a_claude_key_leaves_a_codex_account_of_its_identity_alone() {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            let codex = AccountRecord {
                id: AccountId::random(),
                provider: Provider::Codex,
                ..key.clone()
            };
            rig.write(&codex);
            let by = AtLimit {
                session: SessionId::random(),
                name: "build".into(),
            };

            rig.login
                .turn_ended(Provider::Claude, &on(&key), TurnEnd::Refused, &by)
                .await
                .unwrap();

            assert_eq!(rig.record(key.id).status, AccountStatus::Failed);
            assert_eq!(rig.record(codex.id), codex);
        }

        #[tokio::test]
        async fn a_turn_on_a_codex_key_leaves_a_claude_account_of_its_identity_alone() {
            let rig = Rig::new(None);
            let claude = held_key(&rig, AccountKind::ApiKey, AccountStatus::AtLimit);
            let codex = AccountRecord {
                id: AccountId::random(),
                provider: Provider::Codex,
                status: AccountStatus::Failed,
                ..claude.clone()
            };
            rig.write(&codex);
            let by = AtLimit {
                session: SessionId::random(),
                name: "build".into(),
            };

            rig.login
                .turn_ended(Provider::Codex, &on(&codex), TurnEnd::Completed, &by)
                .await
                .unwrap();

            assert_eq!(rig.record(codex.id).status, AccountStatus::Ready);
            assert_eq!(rig.record(claude.id), claude);
        }

        #[tokio::test]
        async fn a_resume_on_a_key_goes_on_whatever_its_status_with_no_check() {
            for kind in KINDS {
                for status in [
                    AccountStatus::Ready,
                    AccountStatus::Failed,
                    AccountStatus::AtLimit,
                ] {
                    let rig = Rig::new(None);
                    let key = held_key(&rig, kind, status);

                    let got = rig.login.resume(&on(&key)).await.unwrap();

                    assert_eq!(got, Some(PathBuf::from(&key.directory)), "{status:?}");
                    assert_eq!(rig.asked(), Vec::<String>::new());
                    assert_eq!(rig.record(key.id), key);
                }
            }
        }

        #[tokio::test]
        async fn a_resume_on_a_key_that_is_disabled_removed_gone_or_another_is_refused_by_its_name()
        {
            let resumed = async |rig: &Rig, account: &SessionAccount| {
                refusal(rig.login.resume(account).await.unwrap_err())
            };
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);

            let another = SessionAccount {
                identity: IdentityKey::new("key", "another"),
                ..on(&key)
            };
            assert_eq!(resumed(&rig, &another).await.0, "account_changed");

            settled(&rig, |held| {
                held.disabled.insert(key.identity.clone());
            });
            let (reason, said) = resumed(&rig, &on(&key)).await;
            assert_eq!(reason, "account_disabled");
            assert!(said.starts_with("Team key is disabled in "), "{said}");
            settled(&rig, |held| held.disabled.clear());

            std::fs::remove_dir_all(&key.directory).unwrap();
            assert_eq!(resumed(&rig, &on(&key)).await.0, "account_gone");
            std::fs::create_dir_all(&key.directory).unwrap();

            rig.write(&AccountRecord {
                removed: true,
                ..key.clone()
            });
            assert_eq!(resumed(&rig, &on(&key)).await.0, "account_removed");
            assert_eq!(rig.asked(), Vec::<String>::new());
        }

        #[tokio::test]
        async fn the_round_checks_a_sign_in_and_never_a_key_and_leaves_each_key_as_it_was() {
            let rig = Rig::new(None);
            let keys: Vec<AccountRecord> = KINDS
                .into_iter()
                .flat_map(|kind| {
                    [
                        AccountStatus::Ready,
                        AccountStatus::Failed,
                        AccountStatus::AtLimit,
                    ]
                    .map(|status| held_key(&rig, kind, status))
                })
                .collect();
            let sign_in = rig.account("a@example.com", AccountStatus::Ready);
            rig.write(&sign_in);

            rig.login.round().await;

            assert_eq!(rig.record(sign_in.id).status, AccountStatus::SignedOut);
            for key in keys {
                assert_eq!(rig.record(key.id), key);
                assert!(!rig.asked().iter().any(|line| line.contains(&key.directory)));
            }
        }
    }

    mod choosing_at_start {
        use super::*;

        fn refusal(error: SessionError) -> (&'static str, String) {
            match error {
                SessionError::Account { reason, said } => (reason, said),
                other => panic!("not an account refusal: {other}"),
            }
        }

        fn ordered(rig: &Rig, emails: &[&str]) {
            let mut store = rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Claude)
                .or_default()
                .order = emails.iter().map(|email| identity(email)).collect();
            store.apply_settings(held).unwrap();
        }

        #[tokio::test]
        async fn a_ready_account_starts_in_its_directory_after_a_check_there_alone() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("a@example.com")),
            );
            rig.write(&record);

            let got = rig
                .login
                .choose(None, false)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, Some(PathBuf::from(&record.directory)));
            assert_eq!(
                rig.asked(),
                [
                    format!("start {}", record.directory),
                    format!("end {}", record.directory)
                ]
            );
        }

        #[tokio::test]
        async fn the_default_login_starts_with_no_directory_and_is_listed_first_time() {
            let rig = Rig::new(None);
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

            let got = rig
                .login
                .choose(None, false)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, None);
            let records = rig.records();
            assert_eq!(records.len(), 1);
            assert!(records[0].default_login);
            assert_eq!(records[0].status, AccountStatus::Ready);
        }

        #[tokio::test]
        async fn a_default_login_by_token_with_no_identity_starts_there_with_no_directory() {
            let rig = Rig::new(None);
            rig.answer(
                &rig.default_location(),
                Some(r#"{"loggedIn":true,"authMethod":"oauth_token"}"#),
            );

            let got = rig
                .login
                .choose(None, false)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, None);
            assert!(rig.records().is_empty(), "{:?}", rig.records());
        }

        #[tokio::test]
        async fn a_pick_on_a_machine_signed_in_by_token_alone_is_refused_as_no_account() {
            let rig = Rig::new(None);
            rig.answer(
                &rig.default_location(),
                Some(r#"{"loggedIn":true,"authMethod":"oauth_token"}"#),
            );

            let (reason, _) = refusal(
                rig.login
                    .choose(Some(&identity("a@example.com")), false)
                    .await
                    .unwrap_err(),
            );

            assert_eq!(reason, "no_account");
        }

        #[tokio::test]
        async fn no_account_and_no_default_login_is_refused_as_no_account() {
            let rig = Rig::new(None);

            let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

            assert_eq!(reason, "no_account");
            assert_eq!(said, "No Claude account is signed in on this machine.");
        }

        #[tokio::test]
        async fn a_ready_record_whose_check_says_logged_out_is_refused_and_marked_signed_out() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.write(&record);

            let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

            assert_eq!(reason, "account_signed_out");
            assert_eq!(
                said,
                "a@example.com is signed out on this machine. Sign in again from Settings › AI accounts, or pick another account."
            );
            assert_eq!(rig.record(record.id).status, AccountStatus::SignedOut);
        }

        #[tokio::test]
        async fn a_directory_now_holding_another_identity_is_refused_as_signed_out() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("b@example.com")),
            );
            rig.write(&record);

            let (reason, _) = refusal(rig.login.choose(None, false).await.unwrap_err());

            assert_eq!(reason, "account_signed_out");
        }

        #[tokio::test]
        async fn an_unreadable_check_is_refused_as_failed_and_keeps_the_status() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::Ready);
            rig.answer(Path::new(&record.directory), Some("not json"));
            rig.write(&record);
            let before = rig.version();

            let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

            assert_eq!(reason, "account_failed");
            assert_eq!(
                said,
                "a@example.com could not be checked on this machine; see the daemon log."
            );
            assert_eq!(rig.record(record.id).status, AccountStatus::Ready);
            assert_eq!(rig.version(), before);
        }

        #[tokio::test]
        async fn a_signed_out_record_whose_check_now_says_signed_in_starts_and_is_ready() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::SignedOut);
            rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("a@example.com")),
            );
            rig.write(&record);

            let got = rig
                .login
                .choose(None, false)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, Some(PathBuf::from(&record.directory)));
            assert_eq!(rig.record(record.id).status, AccountStatus::Ready);
        }

        #[tokio::test]
        async fn the_first_at_limit_and_the_second_ready_is_refused_and_never_checks_the_second() {
            let rig = Rig::new(None);
            let first = rig.account("a@example.com", AccountStatus::AtLimit);
            let second = rig.account("b@example.com", AccountStatus::Ready);
            for (record, email) in [(&first, "a@example.com"), (&second, "b@example.com")] {
                rig.answer(Path::new(&record.directory), Some(&signed_in(email)));
                rig.write(record);
            }
            ordered(&rig, &["a@example.com", "b@example.com"]);

            let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

            assert_eq!(reason, "account_at_limit");
            assert_eq!(
                said,
                "a@example.com hit its usage limit on this machine. Try again, or pick another account."
            );
            assert!(
                rig.asked()
                    .iter()
                    .all(|line| !line.contains(&second.directory)),
                "{:?}",
                rig.asked()
            );
        }

        #[tokio::test]
        async fn try_again_starts_one_session_at_limit_and_leaves_it_at_limit() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::AtLimit);
            rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("a@example.com")),
            );
            rig.write(&record);

            let got = rig
                .login
                .choose(None, true)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, Some(PathBuf::from(&record.directory)));
            assert_eq!(rig.record(record.id).status, AccountStatus::AtLimit);
            let again = rig.login.choose(None, false).await.unwrap_err();
            assert_eq!(refusal(again).0, "account_at_limit");
        }

        #[tokio::test]
        async fn try_again_on_a_directory_that_is_logged_out_is_still_refused() {
            let rig = Rig::new(None);
            let record = rig.account("a@example.com", AccountStatus::AtLimit);
            rig.write(&record);

            let (reason, _) = refusal(rig.login.choose(None, true).await.unwrap_err());

            assert_eq!(reason, "account_signed_out");
        }

        #[tokio::test]
        async fn a_pick_starts_on_the_picked_identity_past_an_earlier_one() {
            let rig = Rig::new(None);
            let first = rig.account("a@example.com", AccountStatus::SignedOut);
            let second = rig.account("b@example.com", AccountStatus::Ready);
            rig.answer(
                Path::new(&second.directory),
                Some(&signed_in("b@example.com")),
            );
            rig.write(&first);
            rig.write(&second);
            ordered(&rig, &["a@example.com", "b@example.com"]);

            let got = rig
                .login
                .choose(Some(&identity("b@example.com")), false)
                .await
                .unwrap()
                .and_then(|bound| bound.config_dir);

            assert_eq!(got, Some(PathBuf::from(&second.directory)));
        }

        #[tokio::test]
        async fn a_pick_held_nowhere_here_is_refused_as_no_account_without_listing_the_default() {
            let rig = Rig::new(None);
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

            let (reason, _) = refusal(
                rig.login
                    .choose(Some(&identity("b@example.com")), false)
                    .await
                    .unwrap_err(),
            );

            assert_eq!(reason, "no_account");
        }
    }
}

#[cfg(test)]
mod account_at_start {
    use foundry_proto::factory::{AccountRecord, AccountStatus, IdentityKey, Plan, Provider};
    use foundry_proto::ids::{AccountId, MachineId};
    use foundry_proto::settings::{Machine, SharedSettings};

    use super::*;

    const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000003";
    const STATUSES: [AccountStatus; 5] = [
        AccountStatus::Ready,
        AccountStatus::SignedOut,
        AccountStatus::AtLimit,
        AccountStatus::Failed,
        AccountStatus::Unknown,
    ];

    fn identity(email: &str) -> IdentityKey {
        IdentityKey::new(ORG, email)
    }

    fn record(owner: MachineId, email: &str, status: AccountStatus) -> AccountRecord {
        AccountRecord {
            kind: foundry_proto::factory::AccountKind::Subscription,
            id: AccountId::random(),
            owner,
            provider: Provider::Claude,
            identity: identity(email),
            email: email.into(),
            plan: Plan::default(),
            directory: format!("/accounts/{email}"),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        }
    }

    fn settings(me: MachineId, order: &[&str]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.machines.push(Machine {
            id: me,
            name: "studio".into(),
            address: String::new(),
            key: Default::default(),
        });
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .order = order.iter().map(|email| identity(email)).collect();
        settings
    }

    fn held(settings: &mut SharedSettings) -> &mut foundry_proto::settings::ProviderAccounts {
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
    }

    mod factory_candidate {
        use foundry_proto::factory::AccountKind;

        use super::*;

        fn key(owner: MachineId, label: &str) -> AccountRecord {
            AccountRecord {
                kind: AccountKind::ApiKey,
                provider: Provider::Codex,
                ..record(owner, label, AccountStatus::Ready)
            }
        }

        fn ordered(me: MachineId, order: &[&str]) -> SharedSettings {
            let mut settings = settings(me, &[]);
            settings.accounts.providers.insert(
                Provider::Codex,
                foundry_proto::settings::ProviderAccounts {
                    order: order.iter().map(|label| identity(label)).collect(),
                    ..Default::default()
                },
            );
            settings
        }

        fn codex<'a>(
            records: &'a [AccountRecord],
            settings: &SharedSettings,
            me: MachineId,
        ) -> Option<&'a str> {
            super::super::factory_candidate(records, settings, me, Provider::Codex)
                .map(|record| record.email.as_str())
        }

        #[test]
        fn codex_work_takes_the_first_key_or_endpoint_and_never_a_plan() {
            let me = MachineId::random();
            let plan = AccountRecord {
                kind: AccountKind::Subscription,
                ..key(me, "plan")
            };
            let unknown = AccountRecord {
                kind: AccountKind::Unknown,
                ..key(me, "unknown")
            };
            let endpoint = AccountRecord {
                kind: AccountKind::Endpoint,
                ..key(me, "endpoint")
            };
            let other = key(MachineId::random(), "other");
            let records = [other, key(me, "b"), key(me, "a"), endpoint, unknown, plan];
            for (order, first) in [
                (&["plan", "unknown", "other"][..], "a"),
                (&["plan", "endpoint", "a"], "endpoint"),
                (&["b", "endpoint"], "b"),
                (&[], "a"),
            ] {
                let settings = ordered(me, order);
                assert_eq!(codex(&records, &settings, me), Some(first), "{order:?}");
            }
            assert_eq!(codex(&records[4..], &ordered(me, &["plan"]), me), None);
        }

        #[test]
        fn a_disabled_or_removed_key_is_passed_over_and_a_failed_one_is_not() {
            let me = MachineId::random();
            let mut settings = ordered(me, &["disabled", "removed", "failed", "ready"]);
            let held = settings
                .accounts
                .providers
                .get_mut(&Provider::Codex)
                .unwrap();
            held.disabled.insert(identity("disabled"));
            held.removed.insert(identity("removed"));
            let failed = AccountRecord {
                status: AccountStatus::Failed,
                ..key(me, "failed")
            };
            let records = [
                key(me, "ready"),
                failed,
                key(me, "removed"),
                key(me, "disabled"),
            ];
            assert_eq!(codex(&records, &settings, me), Some("failed"));
        }

        #[test]
        fn claude_work_takes_the_account_a_start_would() {
            let me = MachineId::random();
            let records = [
                record(me, "a@example.com", AccountStatus::Failed),
                record(me, "b@example.com", AccountStatus::Ready),
            ];
            let settings = settings(me, &["b@example.com"]);
            let candidate =
                super::super::factory_candidate(&records, &settings, me, Provider::Claude);
            assert_eq!(
                candidate,
                chosen(&records, &settings, me, Provider::Claude, None)
            );
            assert_eq!(candidate, Some(&records[1]));
        }
    }

    const JUDGED: [(AccountStatus, bool, Result<(), Refusal>); 10] = [
        (AccountStatus::Ready, false, Ok(())),
        (AccountStatus::Ready, true, Ok(())),
        (AccountStatus::AtLimit, false, Err(Refusal::AtLimit)),
        (AccountStatus::AtLimit, true, Ok(())),
        (AccountStatus::SignedOut, false, Err(Refusal::SignedOut)),
        (AccountStatus::SignedOut, true, Err(Refusal::SignedOut)),
        (AccountStatus::Failed, false, Err(Refusal::Failed)),
        (AccountStatus::Failed, true, Err(Refusal::Failed)),
        (AccountStatus::Unknown, false, Err(Refusal::Failed)),
        (AccountStatus::Unknown, true, Err(Refusal::Failed)),
    ];

    const NO_CLAUDE: Refusal = Refusal::NoAccount(Provider::Claude);

    fn judged_as(status: AccountStatus, try_again: bool) -> Result<(), Refusal> {
        JUDGED
            .iter()
            .find(|(listed, again, _)| *listed == status && *again == try_again)
            .map(|(_, _, judged)| *judged)
            .unwrap_or_else(|| panic!("{status:?} try {try_again} is not in the table"))
    }

    #[derive(Clone, Copy, Debug)]
    enum First {
        Held,
        Disabled,
        Removed,
        RecordRemoved,
        Absent,
        OnAnotherMachine,
        AnotherProvider(Provider),
    }

    #[test]
    fn the_rule_over_every_pick_state_status_and_try_again() {
        let me = MachineId::random();
        let cases = [
            First::Held,
            First::Disabled,
            First::Removed,
            First::RecordRemoved,
            First::Absent,
            First::OnAnotherMachine,
            First::AnotherProvider(Provider::Codex),
            First::AnotherProvider(Provider::Unknown),
        ];
        for first in cases {
            for status in STATUSES {
                for picked in [false, true] {
                    for try_again in [false, true] {
                        let mut settings = settings(me, &["a@example.com", "b@example.com"]);
                        let mut a = record(me, "a@example.com", status);
                        let b = record(me, "b@example.com", AccountStatus::Ready);
                        match first {
                            First::Held | First::Absent => {}
                            First::Disabled => {
                                held(&mut settings)
                                    .disabled
                                    .insert(identity("a@example.com"));
                            }
                            First::Removed => {
                                held(&mut settings)
                                    .removed
                                    .insert(identity("a@example.com"));
                            }
                            First::RecordRemoved => a.removed = true,
                            First::OnAnotherMachine => a.owner = MachineId::random(),
                            First::AnotherProvider(provider) => a.provider = provider,
                        }
                        let records = match first {
                            First::Absent => vec![b.clone()],
                            _ => vec![a.clone(), b.clone()],
                        };
                        let pick = picked.then(|| identity("a@example.com"));

                        let got = rule(
                            &records,
                            &settings,
                            me,
                            Provider::Claude,
                            pick.as_ref(),
                            try_again,
                        )
                        .map(|record| record.id);

                        let case = format!("{first:?} {status:?} picked {picked} try {try_again}");
                        match (first, picked) {
                            (First::Held, _) => match judged_as(status, try_again) {
                                Ok(()) => assert_eq!(got, Ok(a.id), "{case}"),
                                Err(refusal) => {
                                    assert_eq!(got, Err((refusal, a.email.clone())), "{case}")
                                }
                            },
                            (_, false) => assert_eq!(got, Ok(b.id), "{case}"),
                            (_, true) => {
                                assert_eq!(got, Err((NO_CLAUDE, String::new())), "{case}")
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn each_provider_goes_by_its_own_order_bars_and_accounts() {
        let me = MachineId::random();
        let (a, b) = (identity("a@example.com"), identity("b@example.com"));
        let codex = |email: &str| AccountRecord {
            provider: Provider::Codex,
            ..record(me, email, AccountStatus::Ready)
        };
        let records = [
            record(me, "a@example.com", AccountStatus::Ready),
            record(me, "b@example.com", AccountStatus::Ready),
            codex("a@example.com"),
            codex("b@example.com"),
        ];
        let mut settings = settings(me, &["a@example.com", "b@example.com"]);
        let of_codex = settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default();
        of_codex.order = vec![b.clone(), a.clone()];
        let first = |settings: &SharedSettings, provider, pick| {
            rule(&records, settings, me, provider, pick, false).map(|record| record.id)
        };

        assert_eq!(first(&settings, Provider::Claude, None), Ok(records[0].id));
        assert_eq!(first(&settings, Provider::Codex, None), Ok(records[3].id));
        assert_eq!(
            first(&settings, Provider::Codex, Some(&a)),
            Ok(records[2].id)
        );

        let of_codex = settings.accounts.providers.get_mut(&Provider::Codex);
        of_codex.unwrap().disabled.insert(b.clone());
        assert_eq!(first(&settings, Provider::Codex, None), Ok(records[2].id));
        assert_eq!(
            first(&settings, Provider::Claude, Some(&b)),
            Ok(records[1].id)
        );
        assert_eq!(
            first(&settings, Provider::Codex, Some(&b)),
            Err((Refusal::NoAccount(Provider::Codex), String::new()))
        );
        assert_eq!(
            first(&settings, Provider::Unknown, None),
            Err((Refusal::NoAccount(Provider::Unknown), String::new()))
        );
    }

    #[test]
    fn the_first_identity_at_limit_and_the_second_ready_is_refused_not_moved() {
        let me = MachineId::random();
        let settings = settings(me, &["a@example.com", "b@example.com"]);
        let records = [
            record(me, "a@example.com", AccountStatus::AtLimit),
            record(me, "b@example.com", AccountStatus::Ready),
        ];

        assert_eq!(
            rule(&records, &settings, me, Provider::Claude, None, false).map(|record| record.id),
            Err((Refusal::AtLimit, "a@example.com".to_owned()))
        );
        assert_eq!(
            rule(&records, &settings, me, Provider::Claude, None, true).map(|record| record.id),
            Ok(records[0].id)
        );
    }

    #[test]
    fn a_signed_out_or_failed_first_identity_is_never_skipped() {
        let me = MachineId::random();
        let settings = settings(me, &["a@example.com", "b@example.com"]);
        for (status, refusal) in [
            (AccountStatus::SignedOut, Refusal::SignedOut),
            (AccountStatus::Failed, Refusal::Failed),
        ] {
            let records = [
                record(me, "a@example.com", status),
                record(me, "b@example.com", AccountStatus::Ready),
            ];
            for try_again in [false, true] {
                assert_eq!(
                    rule(&records, &settings, me, Provider::Claude, None, try_again)
                        .map(|record| record.id),
                    Err((refusal, "a@example.com".to_owned())),
                    "{status:?}"
                );
            }
        }
    }

    #[test]
    fn the_shared_order_decides_and_the_order_of_the_records_does_not() {
        let me = MachineId::random();
        let records = [
            record(me, "a@example.com", AccountStatus::Ready),
            record(me, "b@example.com", AccountStatus::Ready),
        ];

        let got = rule(
            &records,
            &settings(me, &["b@example.com", "a@example.com"]),
            me,
            Provider::Claude,
            None,
            false,
        );

        assert_eq!(got.map(|record| record.id), Ok(records[1].id));
    }

    #[test]
    fn identities_held_here_but_not_yet_in_the_order_come_after_it_by_their_key() {
        let me = MachineId::random();
        let records = [
            record(me, "c@example.com", AccountStatus::Ready),
            record(me, "b@example.com", AccountStatus::SignedOut),
            record(me, "a@example.com", AccountStatus::Ready),
        ];

        let ordered = rule(
            &records,
            &settings(me, &["c@example.com"]),
            me,
            Provider::Claude,
            None,
            false,
        );
        let unordered = rule(
            &records,
            &settings(me, &[]),
            me,
            Provider::Claude,
            None,
            false,
        );

        assert_eq!(ordered.map(|record| record.id), Ok(records[0].id));
        assert_eq!(unordered.map(|record| record.id), Ok(records[2].id));
    }

    #[test]
    fn a_machine_holding_no_usable_identity_has_no_account() {
        let me = MachineId::random();
        let mut removed = record(me, "a@example.com", AccountStatus::Ready);
        removed.removed = true;
        for records in [
            vec![],
            vec![removed],
            vec![record(
                MachineId::random(),
                "b@example.com",
                AccountStatus::Ready,
            )],
        ] {
            assert_eq!(
                rule(
                    &records,
                    &settings(me, &["a@example.com", "b@example.com"]),
                    me,
                    Provider::Claude,
                    None,
                    false
                )
                .map(|record| record.id),
                Err((NO_CLAUDE, String::new()))
            );
        }
    }

    #[test]
    fn each_refusal_has_its_reason_and_its_sentence() {
        let cases = [
            (
                Refusal::SignedOut,
                "account_signed_out",
                "a@example.com is signed out on studio. Sign in again from Settings › AI accounts, or pick another account.",
            ),
            (
                Refusal::AtLimit,
                "account_at_limit",
                "a@example.com hit its usage limit on studio. Try again, or pick another account.",
            ),
            (
                Refusal::Failed,
                "account_failed",
                "a@example.com could not be checked on studio; see the daemon log.",
            ),
            (
                Refusal::TurnFailed,
                "account_turn_failed",
                "a@example.com has completed no turn on studio since it was added or since the vendor refused it. Try again, or check the account with its vendor.",
            ),
            (
                Refusal::NoAccount(Provider::Claude),
                "no_account",
                "No Claude account is signed in on studio.",
            ),
            (
                Refusal::NoAccount(Provider::Codex),
                "no_account",
                "No Codex account is on studio.",
            ),
        ];
        for (refusal, reason, sentence) in cases {
            let SessionError::Account { reason: got, said } =
                refusal.refused("a@example.com", "studio")
            else {
                panic!("{refusal:?}");
            };
            assert_eq!((got, said.as_str()), (reason, sentence));
        }
    }

    #[test]
    fn the_machine_is_named_as_the_settings_name_it() {
        let me = MachineId::random();

        assert_eq!(machine_name(&settings(me, &[]), me), "studio");
        assert_eq!(machine_name(&SharedSettings::default(), me), "this machine");
    }

    #[test]
    fn a_machine_listed_with_a_name_is_named_and_one_unlisted_or_blank_is_not() {
        let me = MachineId::random();
        let mut blank = settings(me, &[]);
        blank.machines[0].name.clear();

        assert_eq!(
            listed_name(&settings(me, &[]), me).as_deref(),
            Some("studio")
        );
        assert_eq!(listed_name(&settings(me, &[]), MachineId::random()), None);
        assert_eq!(listed_name(&blank, me), None);
        assert_eq!(machine_name(&blank, me), "this machine");
    }
}

#[cfg(test)]
mod grok_accounts {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, AtLimit, FactoryBody, IdentityKey, Plan,
    };
    use foundry_proto::ids::{AccountId, MachineId, SessionId};

    use super::*;
    use crate::store::Store;

    const EVERY_STATUS: [AccountStatus; 5] = [
        AccountStatus::Ready,
        AccountStatus::SignedOut,
        AccountStatus::AtLimit,
        AccountStatus::Failed,
        AccountStatus::Unknown,
    ];
    const SIGNED_IN: &str = "a-token-only-grok-may-read";

    struct Rig {
        root: tempfile::TempDir,
        me: MachineId,
        store: Arc<std::sync::Mutex<Store>>,
        login: Login,
    }

    impl Rig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Store::open(root.path().join("foundry.db")).unwrap();
            let store = Arc::new(std::sync::Mutex::new(store));
            let login = Login::new(vec!["false".into()], Some("http://gateway".into()));
            login.hold(me, store.clone(), Some(root.path().join("default")));
            Self {
                root,
                me,
                store,
                login,
            }
        }

        fn account(&self, status: AccountStatus, auth: Option<&str>) -> AccountRecord {
            let id = AccountId::random();
            let directory = self.root.path().join("accounts").join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            if let Some(auth) = auth {
                std::fs::write(directory.join("auth.json"), auth).unwrap();
            }
            let record = AccountRecord {
                kind: AccountKind::Subscription,
                id,
                owner: self.me,
                provider: Provider::Grok,
                identity: IdentityKey::new("grok", &id.to_string()),
                email: "Work".into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            };
            self.write(&record);
            record
        }

        fn write(&self, record: &AccountRecord) {
            let body = FactoryBody::Account(record.clone());
            let mut store = self.store.lock().unwrap();
            store.write_own_factory(self.me, body).unwrap();
        }

        fn record(&self, id: AccountId) -> AccountRecord {
            let records = self.store.lock().unwrap().accounts().unwrap();
            records.into_iter().find(|record| record.id == id).unwrap()
        }

        fn version(&self) -> Option<u64> {
            let store = self.store.lock().unwrap();
            store.highest_factory_version(self.me).unwrap()
        }

        async fn turn_ends(&self, record: &AccountRecord, end: TurnEnd) {
            let on = SessionAccount {
                identity: record.identity.clone(),
                directory: record.directory.clone(),
            };
            let by = by();
            let ended = self.login.turn_ended(Provider::Grok, &on, end, &by);
            ended.await.unwrap();
        }
    }

    fn by() -> AtLimit {
        AtLimit {
            session: SessionId::random(),
            name: "fix-login-redirect".into(),
        }
    }

    #[tokio::test]
    async fn each_status_after_each_end_of_a_turn() {
        use AccountStatus::{AtLimit, Failed, Ready, SignedOut, Unknown};
        let table = [
            (Ready, TurnEnd::Refused, Failed),
            (SignedOut, TurnEnd::Refused, Failed),
            (AtLimit, TurnEnd::Refused, Failed),
            (Failed, TurnEnd::Refused, Failed),
            (Unknown, TurnEnd::Refused, Failed),
            (Ready, TurnEnd::Completed, Ready),
            (SignedOut, TurnEnd::Completed, SignedOut),
            (AtLimit, TurnEnd::Completed, Ready),
            (Failed, TurnEnd::Completed, Ready),
            (Unknown, TurnEnd::Completed, Unknown),
            (Ready, TurnEnd::RateLimited, Ready),
            (SignedOut, TurnEnd::RateLimited, SignedOut),
            (AtLimit, TurnEnd::RateLimited, AtLimit),
            (Failed, TurnEnd::RateLimited, Failed),
            (Unknown, TurnEnd::RateLimited, Unknown),
        ];
        let rig = Rig::new();
        for (before, end, wanted) in table {
            let record = rig.account(before, Some(SIGNED_IN));

            rig.turn_ends(&record, end).await;

            let after = AccountRecord {
                status: wanted,
                ..record
            };
            assert_eq!(rig.record(after.id), after, "{before:?} {end:?}");
        }
    }

    #[tokio::test]
    async fn a_check_that_finds_no_sign_in_makes_every_status_signed_out() {
        for auth in [None, Some(""), Some("{}")] {
            for status in EVERY_STATUS {
                let rig = Rig::new();
                let record = rig.account(status, auth);

                rig.login.round().await;

                let after = AccountRecord {
                    status: AccountStatus::SignedOut,
                    ..record
                };
                assert_eq!(rig.record(after.id), after, "{status:?} {auth:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_check_that_finds_a_sign_in_changes_no_status_and_writes_nothing() {
        for auth in [SIGNED_IN, "{ }"] {
            for status in EVERY_STATUS {
                let rig = Rig::new();
                let record = rig.account(status, Some(auth));
                let written = rig.version();

                rig.login.round().await;

                assert_eq!(rig.record(record.id), record, "{status:?} {auth}");
                assert_eq!(rig.version(), written, "{status:?} {auth}");
            }
        }
    }

    #[tokio::test]
    async fn a_check_that_cannot_look_changes_nothing() {
        let rig = Rig::new();
        let record = rig.account(AccountStatus::Ready, None);
        let directory = Path::new(&record.directory);
        std::fs::remove_dir(directory).unwrap();
        std::fs::write(directory, "not a folder").unwrap();
        let written = rig.version();

        rig.login.round().await;

        assert_eq!(rig.record(record.id), record);
        assert_eq!(rig.version(), written);
    }

    #[tokio::test]
    async fn a_signed_out_account_is_written_once() {
        let rig = Rig::new();
        rig.account(AccountStatus::Ready, None);
        rig.login.round().await;
        let written = rig.version();

        rig.login.round().await;

        assert_eq!(rig.version(), written);
    }

    #[tokio::test]
    async fn a_removed_account_and_another_providers_are_not_looked_at() {
        let rig = Rig::new();
        let removed = AccountRecord {
            removed: true,
            ..rig.account(AccountStatus::Ready, None)
        };
        rig.write(&removed);
        let antigravity = AccountRecord {
            provider: Provider::Antigravity,
            ..rig.account(AccountStatus::Ready, None)
        };
        rig.write(&antigravity);

        rig.login.round().await;

        assert_eq!(rig.record(removed.id), removed);
        assert_eq!(rig.record(antigravity.id), antigravity);
    }

    mod grok_seat {
        use super::*;

        fn picks(rig: &Rig) -> Result<AccountId, String> {
            let store = rig.store.lock().unwrap();
            let (records, settings) = (store.accounts().unwrap(), store.settings().unwrap());
            grok_seat_account(&records, &settings, rig.me)
                .map(|record| record.id)
                .map_err(|(refusal, email)| refusal.sentence(&email, "this machine"))
        }

        #[test]
        fn the_lowest_ready_identity_is_taken_and_every_other_status_is_passed_over() {
            let rig = Rig::new();
            let ready: Vec<_> = (0..4)
                .map(|_| rig.account(AccountStatus::Ready, Some(SIGNED_IN)))
                .collect();
            for status in EVERY_STATUS {
                for _ in 0..4 {
                    if status != AccountStatus::Ready {
                        rig.account(status, Some(SIGNED_IN));
                    }
                }
            }
            let lowest = ready.iter().min_by_key(|record| &record.identity).unwrap();
            assert_eq!(picks(&rig), Ok(lowest.id));
        }

        #[test]
        fn an_account_that_is_removed_or_another_providers_is_not_taken() {
            let rig = Rig::new();
            for change in [
                (|record: &mut AccountRecord| record.removed = true) as fn(&mut AccountRecord),
                |record| record.provider = Provider::Codex,
            ] {
                let mut record = rig.account(AccountStatus::Ready, Some(SIGNED_IN));
                change(&mut record);
                rig.write(&record);
            }
            assert_eq!(picks(&rig).unwrap_err(), "No Grok account on this machine.");
        }

        #[test]
        fn a_signed_out_account_is_not_taken_and_the_refusal_names_it() {
            let rig = Rig::new();
            rig.account(AccountStatus::SignedOut, Some(SIGNED_IN));
            assert_eq!(
                picks(&rig).unwrap_err(),
                "Work is signed out on this machine."
            );
        }
    }
}

#[cfg(test)]
mod refused_turns {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, AtLimit, IdentityKey, Plan,
    };
    use foundry_proto::ids::{AccountId, MachineId, SessionId};

    use super::*;

    const CLAUDE_SIGN_IN: (Provider, AccountKind) = (Provider::Claude, AccountKind::Subscription);
    const CLAUDE_KEYS: [(Provider, AccountKind); 2] = [
        (Provider::Claude, AccountKind::ApiKey),
        (Provider::Claude, AccountKind::Endpoint),
    ];
    const CODEX: [(Provider, AccountKind); 3] = [
        (Provider::Codex, AccountKind::Subscription),
        (Provider::Codex, AccountKind::ApiKey),
        (Provider::Codex, AccountKind::Endpoint),
    ];

    fn record((provider, kind): (Provider, AccountKind), status: AccountStatus) -> AccountRecord {
        AccountRecord {
            kind,
            id: AccountId::random(),
            owner: MachineId::random(),
            provider,
            identity: IdentityKey::new("key", "one"),
            email: "Team key".into(),
            plan: Plan::default(),
            directory: "/accounts/one".into(),
            default_login: false,
            status,
            at_limit: (status == AccountStatus::AtLimit).then(by),
            removed: false,
        }
    }

    fn by() -> AtLimit {
        AtLimit {
            session: SessionId::random(),
            name: "fix-login-redirect".into(),
        }
    }

    fn after(record: &AccountRecord, end: TurnEnd) -> Option<AccountStatus> {
        let on = SessionAccount {
            identity: record.identity.clone(),
            directory: record.directory.clone(),
        };
        let after = after_turn(record, &on, end, &by())?;
        assert_eq!(
            after.at_limit.is_some(),
            after.status == AccountStatus::AtLimit
        );
        Some(after.status)
    }

    #[test]
    fn a_refused_turn_fails_every_kind_but_a_claude_sign_in() {
        for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
            for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
                assert_eq!(
                    after(&record(of, status), TurnEnd::Refused),
                    Some(AccountStatus::Failed),
                    "{of:?} {status:?}"
                );
            }
            assert_eq!(
                after(&record(of, AccountStatus::Failed), TurnEnd::Refused),
                None
            );
        }
        for status in [
            AccountStatus::Ready,
            AccountStatus::AtLimit,
            AccountStatus::SignedOut,
            AccountStatus::Failed,
        ] {
            assert_eq!(
                after(&record(CLAUDE_SIGN_IN, status), TurnEnd::Refused),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_completed_turn_clears_failed_where_a_refused_turn_sets_it() {
        for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
            assert_eq!(
                after(&record(of, AccountStatus::Failed), TurnEnd::Completed),
                Some(AccountStatus::Ready),
                "{of:?}"
            );
            assert_eq!(
                after(&record(of, AccountStatus::Ready), TurnEnd::Completed),
                None
            );
        }
        assert_eq!(
            after(
                &record(CLAUDE_SIGN_IN, AccountStatus::Failed),
                TurnEnd::Completed
            ),
            None
        );
    }

    #[test]
    fn a_rate_limit_marks_a_claude_account_at_limit_leaves_a_failed_key_failed_and_codex_alone() {
        for of in CLAUDE_KEYS.into_iter().chain([CLAUDE_SIGN_IN]) {
            assert_eq!(
                after(&record(of, AccountStatus::Ready), TurnEnd::RateLimited),
                Some(AccountStatus::AtLimit),
                "{of:?}"
            );
        }
        for of in CLAUDE_KEYS {
            assert_eq!(
                after(&record(of, AccountStatus::Failed), TurnEnd::RateLimited),
                None,
                "{of:?}"
            );
        }
        for of in CODEX {
            for status in [AccountStatus::Ready, AccountStatus::Failed] {
                assert_eq!(
                    after(&record(of, status), TurnEnd::RateLimited),
                    None,
                    "{of:?} {status:?}"
                );
            }
        }
    }

    #[test]
    fn a_status_check_leaves_failed_alone_except_on_a_claude_sign_in() {
        let answer: Answer = Ok(Ok(SignIn {
            identity: IdentityKey::new("key", "one"),
            email: "Team key".into(),
            plan: Plan::default(),
        }));
        let out: Answer = Err(LoggedOut::NotLoggedIn);
        for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
            let failed = record(of, AccountStatus::Failed);
            assert_eq!(status_after(&failed, &answer), None, "{of:?}");
            assert_eq!(status_after(&failed, &out), None, "{of:?}");
        }
        let failed = record(CLAUDE_SIGN_IN, AccountStatus::Failed);
        assert_eq!(status_after(&failed, &answer), Some(AccountStatus::Ready));
        assert_eq!(status_after(&failed, &out), Some(AccountStatus::SignedOut));
    }

    #[test]
    fn failed_is_judged_by_kind_and_provider() {
        for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
            let failed = record(of, AccountStatus::Failed);
            assert_eq!(
                judged(&failed, false).map_err(Refusal::reason),
                Err("account_turn_failed"),
                "{of:?}"
            );
            assert_eq!(judged(&failed, true), Ok(()), "{of:?}");
        }
        for try_again in [false, true] {
            assert_eq!(
                judged(&record(CLAUDE_SIGN_IN, AccountStatus::Failed), try_again),
                Err(Refusal::Failed)
            );
        }
    }

    #[test]
    fn outside_the_order_a_sign_in_comes_first_then_keys_by_identity_and_the_order_wins() {
        let me = MachineId::random();
        let held = |org: &str, name: &str, kind| AccountRecord {
            owner: me,
            identity: IdentityKey::new(org, name),
            ..record((Provider::Claude, kind), AccountStatus::Ready)
        };
        let one = held("key", "1", AccountKind::Endpoint);
        let two = held("key", "2", AccountKind::ApiKey);
        let sign_in = held("zeta", "z@example.com", AccountKind::Subscription);
        let mut settings = SharedSettings::default();
        let first = |records: &[&AccountRecord], settings: &SharedSettings| {
            let records: Vec<AccountRecord> = records.iter().map(|r| (*r).clone()).collect();
            chosen(&records, settings, me, Provider::Claude, None).map(|record| record.id)
        };

        assert_eq!(first(&[&two, &one, &sign_in], &settings), Some(sign_in.id));
        assert_eq!(first(&[&sign_in, &one, &two], &settings), Some(sign_in.id));
        assert_eq!(first(&[&two, &one], &settings), Some(one.id));

        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .order = vec![two.identity.clone(), sign_in.identity.clone()];
        assert_eq!(first(&[&sign_in, &one, &two], &settings), Some(two.id));
    }
}

#[cfg(test)]
mod after_a_turn {
    use foundry_proto::factory::{AccountRecord, AccountStatus, AtLimit, IdentityKey, Plan};
    use foundry_proto::ids::{AccountId, MachineId, SessionId};
    use foundry_proto::record::SessionAccount;

    use super::*;

    const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000004";

    fn record(email: &str, status: AccountStatus) -> AccountRecord {
        AccountRecord {
            kind: foundry_proto::factory::AccountKind::Subscription,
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

    fn at_limit(email: &str) -> AccountRecord {
        AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by()),
            ..record(email, AccountStatus::Ready)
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
    fn a_rate_limited_turn_marks_the_account_at_limit_naming_the_session() {
        let ready = record("a@example.com", AccountStatus::Ready);
        let by = by();

        assert_eq!(
            after_turn(&ready, &on(&ready), TurnEnd::RateLimited, &by),
            Some(AccountRecord {
                status: AccountStatus::AtLimit,
                at_limit: Some(by),
                ..ready
            })
        );
    }

    #[test]
    fn a_rate_limit_on_an_account_already_at_limit_names_the_latest_session() {
        let held = at_limit("a@example.com");
        let second = by();

        let after = after_turn(&held, &on(&held), TurnEnd::RateLimited, &second);

        assert_eq!(after.and_then(|after| after.at_limit), Some(second));
    }

    #[test]
    fn a_completed_turn_clears_at_limit() {
        let held = at_limit("a@example.com");

        assert_eq!(
            after_turn(&held, &on(&held), TurnEnd::Completed, &by()),
            Some(AccountRecord {
                status: AccountStatus::Ready,
                at_limit: None,
                ..held.clone()
            })
        );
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
                after_turn(&held, &on(&held), TurnEnd::Completed, &by()),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_session_on_another_account_neither_marks_nor_clears_this_one() {
        let ready = record("a@example.com", AccountStatus::Ready);
        let held = at_limit("a@example.com");
        let other = on(&record("b@example.com", AccountStatus::Ready));

        assert_eq!(
            after_turn(&ready, &other, TurnEnd::RateLimited, &by()),
            None
        );
        assert_eq!(after_turn(&held, &other, TurnEnd::Completed, &by()), None);
    }
}

#[cfg(test)]
mod antigravity {
    use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus, AtLimit, IdentityKey};
    use foundry_proto::ids::{AccountId, MachineId, SessionId};
    use foundry_proto::record::SessionAccount;

    use super::*;

    fn record(provider: Provider, kind: AccountKind) -> AccountRecord {
        AccountRecord {
            kind,
            id: AccountId::random(),
            owner: MachineId::random(),
            provider,
            identity: IdentityKey::new("acme", "dev@acme.dev"),
            email: "dev@acme.dev".into(),
            plan: Default::default(),
            directory: "/accounts/dev".into(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }
    }

    #[test]
    fn a_turn_is_judged_by_claudes_rules_for_claude_alone() {
        const CLAUDE: Provider = Provider::Claude;
        const CODEX: Provider = Provider::Codex;
        const IT: Provider = Provider::Antigravity;
        const PLAN: AccountKind = AccountKind::Subscription;
        const KEY: AccountKind = AccountKind::ApiKey;
        const LIMIT: Option<AccountStatus> = Some(AccountStatus::AtLimit);
        const FAILED: Option<AccountStatus> = Some(AccountStatus::Failed);
        for (provider, kind, limited, refused) in [
            (CLAUDE, PLAN, LIMIT, None),
            (CLAUDE, KEY, LIMIT, FAILED),
            (CODEX, PLAN, None, FAILED),
            (CODEX, KEY, None, FAILED),
            (IT, PLAN, None, FAILED),
        ] {
            let record = record(provider, kind);
            let on = SessionAccount {
                identity: record.identity.clone(),
                directory: record.directory.clone(),
            };
            let by = AtLimit {
                session: SessionId::random(),
                name: "fix-login".into(),
            };
            for (end, status) in [
                (TurnEnd::RateLimited, limited),
                (TurnEnd::Refused, refused),
                (TurnEnd::Completed, None),
            ] {
                assert_eq!(
                    after_turn(&record, &on, end, &by).map(|after| after.status),
                    status,
                    "{provider:?} {kind:?} {end:?}"
                );
            }
        }
    }
}
