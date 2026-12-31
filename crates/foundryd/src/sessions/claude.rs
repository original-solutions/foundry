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

    let mut closed: Vec<_> = crate::workspaces::CLOSED_FOLDERS
        .iter()
        .map(|name| (worktree.join(name), Some(Missing::Folder)))
        .collect();
    closed.push((worktree.join(".git"), None));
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
mod tests;

#[cfg(test)]
#[path = "claude/tests/long_prompts.rs"]
mod long_prompts;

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
#[path = "claude/tests/claude_logged_out.rs"]
mod claude_logged_out;

#[cfg(test)]
mod unsettle {
    use super::*;

    #[test]
    fn resume_args_name_the_conversation_right_after_the_resume_flag() {
        assert_eq!(resume_args("conv-a"), ["--resume", "conv-a"]);
    }
}

#[cfg(test)]
#[path = "claude/tests/account_checks.rs"]
mod account_checks;

#[cfg(test)]
#[path = "claude/tests/account_at_start.rs"]
mod account_at_start;

#[cfg(test)]
#[path = "claude/tests/grok_accounts.rs"]
mod grok_accounts;

#[cfg(test)]
#[path = "claude/tests/refused_turns.rs"]
mod refused_turns;

#[cfg(test)]
#[path = "claude/tests/after_a_turn.rs"]
mod after_a_turn;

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
