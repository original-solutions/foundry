use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use foundry_proto::factory::Provider;
use foundry_proto::ids::SessionId;
use foundry_proto::record::{Session, SessionAccount};
use toml::{Table, Value};

use crate::codex_auth::HOME_VAR;

use super::factory::{BuildAt, BuildSources};
pub(super) use super::opened::Files;
use super::opened::around_the_denied;
use super::state::Hook;
use super::{SessionError, claude};
use crate::sandbox::LISTING_REASON;

pub(super) const KEY_VAR: &str = "FOUNDRY_PROVIDER_KEY";
const OPENAI_URL: &str = "https://api.openai.com/v1";
const PROVIDER: &str = "foundry";
const PLAN_PROVIDER_NAME: &str = "OpenAI";
const EFFORT: &str = "model_reasoning_effort";
const SHORT_HOOK_SECONDS: i64 = 3;
const PERMISSIONS: &str = "default_permissions";
const SEAT_PERMISSIONS: &str = "foundry-seat";
const SEAT_CHECK: &str = "seat-check";
const CHECK_EFFORT: &str = "high";
const BUILD_PERMISSIONS: &str = "foundry-build";
const BUILD_CHECK: &str = "build-check";

pub(super) const REMOVED: [&str; 7] = [
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    claude::KEY_VAR,
    claude::TOKEN_VAR,
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_BASE_URL",
];

const SHARED_EVENTS: [Hook; 6] = [
    Hook::SessionStart,
    Hook::UserPromptSubmit,
    Hook::PreToolUse,
    Hook::PostToolUse,
    Hook::PermissionRequest,
    Hook::Stop,
];

const MODEL_EVENTS: [&str; 2] = ["PreModelRequest", "PostModelRequest"];

#[derive(Clone)]
pub struct Key {
    pub value: String,
    pub base_url: Option<String>,
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Key")
            .field("value", &"<redacted>")
            .field("base_url", &"<redacted>")
            .finish()
    }
}

#[derive(Clone)]
pub struct Account {
    pub account: SessionAccount,
    pub key: Option<Key>,
}

pub(super) fn kept_from_a_build() -> Vec<&'static str> {
    REMOVED.into_iter().chain(claude::AGENTS).collect()
}

pub(super) struct Launch {
    pub(super) id: SessionId,
    pub(super) model: String,
    pub(super) conversation: Option<String>,
    pub(super) first: Option<String>,
    pub(super) account: Account,
    pub(super) start_in: Option<PathBuf>,
    pub(super) build: bool,
}

impl Launch {
    pub(super) fn argv(&self, command: &[String]) -> Vec<String> {
        let mut argv = command.to_vec();
        if self.conversation.is_some() {
            argv.push("resume".into());
        }
        argv.extend([
            "-p".into(),
            profile_name(self.id),
            "-m".into(),
            self.model.clone(),
            "--no-daemon".into(),
            "--dangerously-bypass-hook-trust".into(),
        ]);
        argv.extend(self.conversation.clone());
        if let Some(first) = &self.first {
            argv.extend(["--".into(), first.clone()]);
        }
        let removed = if self.build {
            kept_from_a_build()
        } else {
            REMOVED.to_vec()
        };
        claude::without(&removed, argv)
    }

    pub(super) fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![(HOME_VAR.into(), self.account.account.directory.clone())];
        if let Some(key) = &self.account.key {
            env.push((KEY_VAR.into(), key.value.clone()));
        }
        env
    }

    pub(super) fn folder<'a>(&'a self, worktree: &'a Path) -> &'a Path {
        self.start_in.as_deref().unwrap_or(worktree)
    }

    pub(super) fn profile(&self) -> PathBuf {
        profile_path(Path::new(&self.account.account.directory), self.id)
    }
}

pub(super) struct Profile<'a> {
    pub(super) worktree: &'a str,
    pub(super) curl_config: &'a Path,
    pub(super) effort: Option<&'a str>,
    pub(super) bounds: Bounds<'a>,
    pub(super) key: Option<&'a Key>,
}

pub(super) enum Bounds<'a> {
    Person {
        lessons: Option<&'a str>,
    },
    Seat {
        messages: &'a str,
        program: &'a str,
    },
    Build {
        messages: &'a str,
        lessons: Option<&'a str>,
        files: &'a Files,
        hosts: &'a [String],
    },
}

impl Profile<'_> {
    fn text(&self) -> Result<String, SessionError> {
        let mut profile = Table::new();
        let mut set = |name: &str, value: Value| {
            profile.insert(name.into(), value);
        };
        set("check_for_update_on_startup", false.into());
        if let Some(effort) = self.effort {
            set(EFFORT, effort.into());
        }
        let trusted = match self.bounds {
            Bounds::Person { lessons } => {
                set("approval_policy", "never".into());
                set("sandbox_mode", "danger-full-access".into());
                if let Some(lessons) = lessons {
                    set("developer_instructions", lessons.into());
                }
                self.worktree
            }
            Bounds::Seat { messages, program } => {
                set("approval_policy", "never".into());
                set("web_search", "disabled".into());
                set(
                    "developer_instructions",
                    worktree_words(self.worktree).into(),
                );
                set("project_doc_max_bytes", 0.into());
                set("tui", table([("resume_cwd", "current".into())]));
                set(
                    "features",
                    table([("unbounded_connection_retries", false.into())]),
                );
                set(PERMISSIONS, SEAT_PERMISSIONS.into());
                let files = [
                    (":root", "deny"),
                    (":minimal", "read"),
                    (self.worktree, "read"),
                    (messages, "read"),
                    (program, "read"),
                ];
                let seat = table([
                    (
                        "filesystem",
                        table(files.map(|(place, access)| (place, Value::from(access)))),
                    ),
                    ("network", table([("enabled", false.into())])),
                ]);
                set("permissions", table([(SEAT_PERMISSIONS, seat)]));
                messages
            }
            Bounds::Build {
                messages,
                lessons,
                files,
                hosts,
            } => {
                set("approval_policy", "never".into());
                set("web_search", "disabled".into());
                let words = std::iter::once(worktree_words(self.worktree))
                    .chain(lessons.map(str::to_owned))
                    .collect::<Vec<_>>();
                set("developer_instructions", words.join("\n\n").into());
                let features = [
                    ("network_proxy", true.into()),
                    ("unbounded_connection_retries", false.into()),
                ];
                set("features", table(features));
                set("tui", table([("resume_cwd", "current".into())]));
                set(PERMISSIONS, BUILD_PERMISSIONS.into());
                let build = table([
                    (
                        "filesystem",
                        named(files.iter().map(|(at, may)| (at, *may))),
                    ),
                    ("network", build_network(hosts)),
                ]);
                set("permissions", table([(BUILD_PERMISSIONS, build)]));
                messages
            }
        };
        set(
            "projects",
            table([(trusted, table([("trust_level", "trusted".into())]))]),
        );
        set("hooks", self.hooks());
        let one_attempt = matches!(self.bounds, Bounds::Seat { .. } | Bounds::Build { .. });
        let mut provider = Table::new();
        if let Some(key) = self.key {
            let base_url = key.base_url.as_deref().unwrap_or(OPENAI_URL);
            provider.insert("name".into(), "Foundry".into());
            provider.insert("base_url".into(), base_url.into());
            provider.insert("env_key".into(), KEY_VAR.into());
            let filters = table([(KEY_VAR, "exclude".into())]);
            set("shell_environment_policy", table([("filters", filters)]));
        } else if one_attempt {
            provider.insert("name".into(), PLAN_PROVIDER_NAME.into());
            provider.insert("requires_openai_auth".into(), true.into());
        }
        if one_attempt {
            provider.insert("request_max_retries".into(), 0.into());
            provider.insert("stream_max_retries".into(), 0.into());
        }
        if !provider.is_empty() {
            set("model_provider", PROVIDER.into());
            set("model_providers", table([(PROVIDER, provider.into())]));
        }
        toml::to_string(&profile).map_err(|source| SessionError::Io {
            what: "write a Codex profile as TOML".into(),
            source: std::io::Error::other(source),
        })
    }

    fn hooks(&self) -> Value {
        let post = claude::post_command(self.curl_config);
        let short = |command: String| {
            hook([
                ("command", command.into()),
                ("timeout", SHORT_HOOK_SECONDS.into()),
            ])
        };
        let mut hooks: Table = SHARED_EVENTS
            .into_iter()
            .filter_map(Hook::name)
            .chain(MODEL_EVENTS)
            .map(|event| {
                let entry = hook([("command", post.clone().into())]);
                (event.to_owned(), entry)
            })
            .collect();
        hooks.insert("Interrupt".into(), short(one_try(self.curl_config)));
        hooks.extend(
            Hook::SessionEnd
                .name()
                .map(|event| (event.to_owned(), short(post))),
        );
        match self.bounds {
            Bounds::Person { .. } => {}
            Bounds::Seat { .. } => {
                for (event, entry) in seat_refusals() {
                    let entries = event.name().and_then(|event| hooks.get_mut(event));
                    if let Some(Value::Array(entries)) = entries {
                        entries.push(entry);
                    }
                }
            }
            Bounds::Build { .. } => {
                let check = claude::codex_check_command(self.curl_config);
                hooks.extend(
                    Hook::PreToolUse
                        .name()
                        .map(|event| (event.to_owned(), hook([("command", check.into())]))),
                );
            }
        }
        hooks.into()
    }

    pub(super) fn write(&self, path: &Path) -> Result<(), SessionError> {
        let written = claude::write_new_private(path, self.text()?.as_bytes());
        if written.is_err() {
            remove(path);
        }
        written
    }
}

fn table<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Table(
        entries
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn named<'a>(entries: impl Iterator<Item = (&'a String, &'a str)>) -> Value {
    Value::Table(
        entries
            .map(|(name, value)| (name.clone(), value.into()))
            .collect(),
    )
}

fn build_network(hosts: &[String]) -> Value {
    let every = "*".to_owned();
    let domains = std::iter::once((&every, "allow")).chain(hosts.iter().map(|host| (host, "deny")));
    table([
        ("enabled", true.into()),
        ("allow_local_binding", true.into()),
        ("domains", named(domains)),
    ])
}

fn hook<const N: usize>(settings: [(&str, Value); N]) -> Value {
    Value::Array(vec![hook_entry(settings)])
}

fn hook_entry<const N: usize>(settings: [(&str, Value); N]) -> Value {
    let mut command = Table::new();
    command.insert("type".into(), "command".into());
    command.extend(
        settings
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value)),
    );
    table([("hooks", Value::Array(vec![command.into()]))])
}

fn seat_refusals() -> [(Hook, Value); 2] {
    let denied = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": Hook::PermissionRequest.name(),
            "decision": {"behavior": "deny", "message": "A seat has no approvals."},
        }
    });
    let refused = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": Hook::PreToolUse.name(),
            "permissionDecision": "deny",
            "permissionDecisionReason": "A seat changes no files.",
        }
    });
    let mut patch = hook_entry([("command", printing(&refused).into())]);
    if let Value::Table(patch) = &mut patch {
        patch.insert("matcher".into(), "^apply_patch$".into());
    }
    [
        (Hook::PreToolUse, patch),
        (
            Hook::PermissionRequest,
            hook_entry([("command", printing(&denied).into())]),
        ),
    ]
}

fn printing(answer: &serde_json::Value) -> String {
    let answer = claude::shell_quote(&answer.to_string());
    format!("cat >/dev/null; printf '%s' {answer}")
}

fn worktree_words(worktree: &str) -> String {
    format!(
        "The code is in {worktree}, not in the folder you start in. Give that folder as the \
         workdir of every command, and name files by their full path."
    )
}

pub(super) fn program_folder(command: &[String], search: Option<&OsStr>) -> Option<PathBuf> {
    let program = crate::process::program_file(command, search)?;
    program
        .ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "@openai"))
        .or_else(|| program.parent())
        .map(Path::to_path_buf)
}

pub(super) struct BuildPlaces<'a> {
    pub(super) reach: &'a claude::Reach,
    pub(super) data: &'a Path,
    pub(super) given: &'a Path,
    pub(super) program: &'a Path,
    pub(super) walk: Option<&'a super::Walk>,
}

pub(super) fn build_files(places: &BuildPlaces<'_>) -> Result<Files, SessionError> {
    let files = named_files(places)?;
    if !cfg!(target_os = "linux") {
        return closed_with_no_open_neighbour(files, places.walk);
    }
    listed_in_time(places.walk, move || Ok(around_the_denied(files)))?
        .map_err(SessionError::Refused)
}

fn listed_in_time<T: Send + 'static>(
    walk: Option<&super::Walk>,
    look: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, SessionError> {
    match walk {
        Some(walk) => walk.run(look),
        None => look(),
    }
    .map_err(|why| SessionError::Sandbox(format!("{LISTING_REASON}: {why}")))
}

fn closed_with_no_open_neighbour(
    files: Files,
    walk: Option<&super::Walk>,
) -> Result<Files, SessionError> {
    let look = move || {
        let alone = no_neighbour_is_open(&files)?;
        Ok(alone.and_then(|()| closed_beside_the_granted(files)))
    };
    listed_in_time(walk, look)?.map_err(SessionError::Refused)
}

struct Ways {
    kept: BTreeMap<PathBuf, BTreeSet<String>>,
    split: Vec<PathBuf>,
}

fn ways_to_the_granted(files: &Files) -> Ways {
    let of = |denied: bool| {
        let named = files
            .iter()
            .filter(move |(_, at)| (**at == "deny") == denied);
        named.map(|(path, _)| PathBuf::from(path))
    };
    let granted: Vec<PathBuf> = of(false).collect();
    let within = |path: &Path, folder: &Path| path != folder && path.starts_with(folder);
    let mut kept: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    let mut split = Vec::new();
    for shut in of(true) {
        let inside: Vec<&PathBuf> = granted.iter().filter(|path| within(path, &shut)).collect();
        let outermost = inside
            .iter()
            .filter(|path| !inside.iter().any(|outer| within(path, outer)));
        for grant in outermost {
            for path in grant.ancestors().take_while(|path| *path != shut) {
                if let (Some(folder), Some(name)) = (path.parent(), path.file_name()) {
                    let names = kept.entry(folder.to_path_buf()).or_default();
                    names.insert(name.to_string_lossy().into_owned());
                }
            }
        }
        if !inside.is_empty() {
            split.push(shut);
        }
    }
    Ways { kept, split }
}

pub fn closed_beside_the_granted(
    mut files: BTreeMap<String, &'static str>,
) -> Result<BTreeMap<String, &'static str>, String> {
    let Ways { kept, split } = ways_to_the_granted(&files);
    for shut in split {
        if shut.to_string_lossy().contains(PATTERN_LETTERS) {
            return Err(cannot_close_beside(&shut.to_string_lossy()));
        }
        files.remove(shut.to_string_lossy().as_ref());
    }
    for (folder, names) in kept {
        for name in beside(&names)? {
            files.insert(folder.join(name).to_string_lossy().into_owned(), "deny");
        }
    }
    Ok(files)
}

const UUID_LETTERS: usize = 36;
const LETTERS_SPELLED: usize = 8;

fn spelled_start(name: &str) -> Option<&str> {
    let id = name.get(..UUID_LETTERS)?;
    uuid::Uuid::try_parse(id).ok()?;
    id.get(..LETTERS_SPELLED)
}

fn no_neighbour_is_open(files: &Files) -> Result<Result<(), String>, String> {
    for (folder, names) in ways_to_the_granted(files).kept {
        let starts: BTreeSet<&str> = names
            .iter()
            .filter_map(|name| spelled_start(name))
            .collect();
        if starts.is_empty() {
            continue;
        }
        let unlisted = |error: std::io::Error| {
            format!(
                "{} cannot be listed, so what a Codex build could read there is not known: {error}",
                folder.display()
            )
        };
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unlisted(error)),
        };
        for entry in entries {
            let entry = entry.map_err(unlisted)?.file_name();
            let entry = entry.to_string_lossy();
            let shares_a_start = starts.iter().any(|start| entry.starts_with(start));
            let is_kept_or_closed = names.iter().any(|name| entry.starts_with(name.as_str()));
            if shares_a_start && !is_kept_or_closed {
                return Ok(Err(format!(
                    "{} holds an entry whose name starts with the same {LETTERS_SPELLED} letters \
                     as a folder of this Codex build, and the build's profile would leave it open.",
                    folder.display()
                )));
            }
        }
    }
    Ok(Ok(()))
}

const PATTERN_LETTERS: [char; 7] = ['*', '?', '[', ']', '{', '}', '\\'];

fn cannot_close_beside(name: &str) -> String {
    format!(
        "{name:?} holds a letter that a pattern of a Codex build's profile cannot hold, so the \
         profile cannot close what is beside it."
    )
}

fn beside(names: &BTreeSet<String>) -> Result<Vec<String>, String> {
    let mut starts: BTreeSet<&str> = BTreeSet::new();
    let mut spelled: BTreeSet<&str> = BTreeSet::new();
    for name in names {
        let held = |letter: char| letter == ' ' || letter.is_ascii_graphic();
        if name.contains(PATTERN_LETTERS) || !name.chars().all(held) {
            return Err(cannot_close_beside(name));
        }
        let unspelled = spelled_start(name).map_or(0..0, |start| {
            spelled.insert(start);
            let added_to = names
                .iter()
                .filter(|other| *other != name && name.starts_with(other.as_str()))
                .filter(|other| spelled_start(other).is_some())
                .map(String::len)
                .min();
            start.len()..added_to.unwrap_or(name.len())
        });
        let ends = (0..name.len()).filter(|at| !unspelled.contains(at));
        starts.extend(ends.map(|at| &name[..at]));
        starts.insert(name);
    }
    let of_uuids_alone = |start: &str| {
        let mut started = names.iter().filter(|name| name.starts_with(start));
        start.len() <= LETTERS_SPELLED && started.all(|name| spelled_start(name).is_some())
    };
    let mut plain: Vec<String> = Vec::new();
    let mut patterns: Vec<String> = Vec::new();
    for start in starts.union(&spelled) {
        if names.contains(*start) || ["", ".", ".."].contains(start) {
            continue;
        }
        let closed = if of_uuids_alone(start) {
            &mut plain
        } else {
            &mut patterns
        };
        closed.push((*start).to_owned());
    }
    for start in starts {
        let granted = names.contains(start);
        let mut letters: BTreeSet<char> = names
            .iter()
            .filter_map(|name| name.strip_prefix(start)?.chars().next())
            .collect();
        if letters.is_empty() {
            patterns.push(format!("{start}?*"));
            continue;
        }
        if granted {
            letters.insert('/');
        }
        let dash = if letters.remove(&'-') { "-" } else { "" };
        let letters: String = letters.into_iter().collect();
        patterns.push(format!("{start}[!{letters}{dash}]*"));
    }
    let within = patterns.iter().map(|pattern| format!("{pattern}/**"));
    plain.extend(within);
    plain.extend(patterns);
    Ok(plain)
}

fn named_files(places: &BuildPlaces<'_>) -> Result<Files, SessionError> {
    let BuildPlaces {
        reach,
        data,
        given,
        program,
        ..
    } = *places;
    let sign_ins = reach
        .denied
        .iter()
        .filter(|denied| program.starts_with(denied) && denied.ends_with(".codex"))
        .map(|codex| codex.join("auth.json"));
    let denied: BTreeSet<PathBuf> = reach
        .denied
        .iter()
        .cloned()
        .chain(sign_ins)
        .chain([
            data.join("secrets.json"),
            data.join("accounts"),
            given.to_path_buf(),
        ])
        .collect();
    let wrapper = claude::resolved(&data.join(crate::home::BIN));
    let reads = reach
        .read
        .iter()
        .filter(|path| cfg!(target_os = "linux") || **path != wrapper)
        .map(PathBuf::as_path)
        .chain([program]);
    let writes = reach.write.iter().map(PathBuf::as_path);
    let closed = reach
        .closed
        .iter()
        .map(PathBuf::as_path)
        .filter(|closed| reach.write.iter().any(|root| closed.starts_with(root)));
    for grant in reads.clone().chain(writes.clone()) {
        if let Some(shut) = denied.iter().find(|shut| shut.starts_with(grant)) {
            return Err(SessionError::Refused(format!(
                "{} is a path no build may read, and the build's profile would open {}, which \
                 holds it.",
                shut.display(),
                grant.display()
            )));
        }
    }
    let mut files = Files::from([(":root".to_owned(), "read")]);
    let entries = denied
        .iter()
        .map(|path| (path.as_path(), "deny"))
        .chain(reads.map(|path| (path, "read")))
        .chain(writes.map(|path| (path, "write")))
        .chain(closed.map(|path| (path, "read")));
    for (path, access) in entries {
        let name = path.to_str().ok_or_else(|| {
            SessionError::Refused(format!(
                "the path {} is not text, so a Codex build's profile cannot name it.",
                path.display()
            ))
        })?;
        files.insert(name.to_owned(), access);
    }
    Ok(files)
}

pub(crate) struct Check {
    pub(crate) command: Command,
    profile: PathBuf,
    _folder: Option<CheckFolder>,
}

struct CheckFolder(PathBuf);

impl Drop for CheckFolder {
    fn drop(&mut self) {
        if let Err(error) = super::factory::remove_folder(&self.0) {
            tracing::warn!(folder = %self.0.display(), %error, "cannot remove the Codex check's folder");
        }
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        remove(&self.profile);
    }
}

impl Check {
    fn new(
        codex: &[String],
        home: &Path,
        name: &str,
        permissions: &str,
        messages: &Path,
        profile: &Profile<'_>,
    ) -> Result<Self, String> {
        let (program, args) = codex.split_first().ok_or("no codex command is set")?;
        let name = format!("foundry-{name}");
        let path = home.join(format!("{name}.config.toml"));
        remove(&path);
        profile.write(&path).map_err(|error| error.to_string())?;
        let mut command = Command::new(program);
        command
            .args(args)
            .args(["sandbox", "-P", permissions, "-p", &name, "-C"])
            .arg(messages)
            .args(["--", "true"])
            .env(HOME_VAR, home)
            .current_dir(messages);
        Ok(Self {
            command,
            profile: path,
            _folder: None,
        })
    }
}

fn check_program(codex: &[String]) -> Result<PathBuf, String> {
    let program = codex.first().ok_or("no codex command is set")?;
    program_folder(codex, std::env::var_os("PATH").as_deref())
        .ok_or_else(|| format!("{program} is not a program on this machine"))
}

fn made(path: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(path)
        .and_then(|()| path.canonicalize())
        .map_err(|error| format!("cannot make {}: {error}", path.display()))
}

fn as_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("the path {} is not text", path.display()))
}

const NO_KEY: Key = Key {
    value: String::new(),
    base_url: None,
};

pub(crate) fn seat_check(codex: &[String], home: &Path) -> Result<Check, String> {
    let folder = check_program(codex)?;
    let place = home.join(SEAT_CHECK);
    let (worktree, messages) = (
        made(&place.join("workspace"))?,
        made(&place.join("messages"))?,
    );
    let profile = Profile {
        worktree: as_text(&worktree)?,
        curl_config: &messages.with_file_name("seat.curl"),
        effort: Some(CHECK_EFFORT),
        bounds: Bounds::Seat {
            messages: as_text(&messages)?,
            program: as_text(&folder)?,
        },
        key: Some(&NO_KEY),
    };
    Check::new(
        codex,
        home,
        SEAT_CHECK,
        SEAT_PERMISSIONS,
        &messages,
        &profile,
    )
}

const CHECK_PROJECT: &str = "7d1f60b8-25ce-4e93-b4a7-90c3f8126ad5";
const CHECK_WORKTREE: &str = "e84b2c97-f06d-4a15-8b3e-5d72a1c960f4";
const CHECK_SESSIONS: &str = "m";
const CHECK_SESSION_END: &str = "3a9e-4c70-96d8-1fb5e2740c8a";

struct CheckPlaces {
    clone: PathBuf,
    own: PathBuf,
    worktree: PathBuf,
    folder: PathBuf,
}

impl CheckPlaces {
    fn under(place: &Path) -> Self {
        let clone = place.join(format!("c/{CHECK_PROJECT}.git"));
        let session = format!("{:08x}-{CHECK_SESSION_END}", std::process::id());
        Self {
            own: clone.join("worktrees").join(CHECK_WORKTREE),
            clone,
            worktree: place.join("w").join(CHECK_PROJECT).join(CHECK_WORKTREE),
            folder: place.join(CHECK_SESSIONS).join(session),
        }
    }
}

pub(crate) fn build_check(
    codex: &[String],
    home: &Path,
    sources: &BuildSources,
) -> Result<Check, String> {
    check_program(codex)?;
    let data = home
        .parent()
        .ok_or("the Codex home has no folder above it")?;
    let data = made(data)?;
    let place = made(&home.join(BUILD_CHECK))?;
    let places = CheckPlaces::under(&place);
    let clone = places.clone;
    let own = made(&places.own)?;
    let worktree = made(&places.worktree)?;
    let checks = made(&place.join(CHECK_SESSIONS))?;
    for left in std::fs::read_dir(&checks).into_iter().flatten().flatten() {
        drop(CheckFolder(left.path()));
    }
    let folder = made(&places.folder)?;
    let kept = CheckFolder(folder.clone());
    let messages = made(&folder.join("messages"))?;
    for (file, text) in [
        (
            worktree.join(".git"),
            format!("gitdir: {}\n", own.display()),
        ),
        (own.join("commondir"), "../..\n".to_owned()),
        (
            own.join("gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        ),
    ] {
        std::fs::write(&file, text)
            .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    }
    let listed = sources
        .list(BuildAt {
            worktree: &worktree,
            folder: &folder,
            data: &data,
            clone: &clone,
            given: &folder.with_extension("given"),
            skills_folder: &folder.join("skills"),
            command: codex,
            listed: None,
            suite_elsewhere: false,
            walk: None,
        })
        .map_err(|error| error.to_string())?;
    let profile = Profile {
        worktree: as_text(&worktree)?,
        curl_config: &folder.with_extension("curl"),
        effort: Some(CHECK_EFFORT),
        bounds: listed.bounds(as_text(&messages)?),
        key: Some(&NO_KEY),
    };
    let mut check = Check::new(
        codex,
        home,
        BUILD_CHECK,
        BUILD_PERMISSIONS,
        &messages,
        &profile,
    )?;
    check._folder = Some(kept);
    Ok(check)
}

pub(super) fn first_message(
    prompt: &str,
    path: &Path,
) -> Result<(String, Option<String>), SessionError> {
    if !prompt.contains(['\n', '\r']) && prompt.chars().count() <= claude::LINE_AT_MOST {
        return Ok((prompt.to_owned(), None));
    }
    let path = path.to_string_lossy();
    if path.contains(['\n', '\r']) {
        return Err(SessionError::PromptLine);
    }
    let line = format!("Read the file {path} and follow it.");
    Ok((line, Some(prompt.to_owned())))
}

pub(super) fn build_prompt(
    line: &str,
    builder: &str,
    stage: Option<&Path>,
    worktree: &str,
) -> Result<String, SessionError> {
    let skill = crate::skills::hub::required(builder);
    let Some(args) = line
        .strip_prefix('/')
        .and_then(|rest| rest.strip_prefix(skill))
        .and_then(|rest| rest.strip_prefix(' '))
    else {
        return Ok(line.to_owned());
    };
    let stage = stage.ok_or_else(|| {
        SessionError::Refused(
            "this machine's skills hub was not found, so a Codex build has no skill to follow."
                .into(),
        )
    })?;
    let staged = stage.join(".claude/skills").join(skill);
    let skill = std::fs::canonicalize(&staged)
        .map_err(|source| SessionError::Io {
            what: format!("{}: resolve the skill's folder", staged.display()),
            source,
        })?
        .join("SKILL.md");
    Ok(format!(
        "Read {} and follow it with these arguments: {}. If {worktree} has an AGENTS.md, read it first and follow it.",
        skill.display(),
        args.trim()
    ))
}

pub(super) fn first_line(prompt: &str, path: &Path) -> Result<String, SessionError> {
    let (line, body) = first_message(prompt, path)?;
    if let Some(body) = body {
        claude::write_new_private(path, body.as_bytes())?;
    }
    Ok(line)
}

fn one_try(curl_config: &Path) -> String {
    format!(
        "p=$(cat); printf '%s' \"$p\" | curl -q -sS -m 2 -K {} -X POST --data-binary @- \
         >/dev/null 2>&1; true",
        claude::shell_quote(&curl_config.to_string_lossy())
    )
}

fn profile_name(id: SessionId) -> String {
    format!("foundry-{id}")
}

pub(super) fn profile_path(home: &Path, id: SessionId) -> PathBuf {
    home.join(format!("{}.config.toml", profile_name(id)))
}

fn setting(path: &Path, name: &str) -> Option<String> {
    let profile: Table = std::fs::read_to_string(path).ok()?.parse().ok()?;
    Some(profile.get(name)?.as_str()?.to_owned())
}

pub(super) fn effort_of(path: &Path) -> Option<String> {
    setting(path, EFFORT)
}

pub(super) fn is_a_seats(path: &Path) -> bool {
    setting(path, PERMISSIONS).is_some_and(|name| name == SEAT_PERMISSIONS)
}

pub(super) fn is_a_builds(path: &Path) -> bool {
    setting(path, PERMISSIONS).is_some_and(|name| name == BUILD_PERMISSIONS)
}

pub(super) fn remove_profile(session: &Session) {
    let (Provider::Codex, Some(account)) = (session.provider, &session.account) else {
        return;
    };
    remove(&profile_path(Path::new(&account.directory), session.id));
}

pub(super) fn sweep(accounts: &Path, keep: &HashSet<SessionId>) {
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let homes = entries(accounts)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path());
    for home in homes {
        for entry in entries(&home) {
            let id = entry.file_name().to_str().and_then(session_of);
            let path = entry.path();
            if id.is_some_and(|id| !keep.contains(&id) && path == profile_path(&home, id)) {
                remove(&path);
            }
        }
    }
}

fn session_of(profile: &str) -> Option<SessionId> {
    let id = profile
        .strip_prefix("foundry-")?
        .strip_suffix(".config.toml")?;
    uuid::Uuid::parse_str(id).ok().map(SessionId)
}

fn remove(profile: &Path) {
    if let Err(error) = crate::removal::gone(std::fs::remove_file(profile)) {
        tracing::warn!(profile = %profile.display(), %error, "the session's Codex profile was not removed");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use foundry_proto::factory::IdentityKey;

    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/codex/manual.config.toml");
    const SECRET: &str = "sk-marker-codex-7d1f";
    const WORKTREE: &str = "/work/trees/one";
    const CURL: &str = "/data/sessions/a session.curl";

    fn account(directory: &Path, key: Option<Key>) -> Account {
        Account {
            account: SessionAccount {
                identity: IdentityKey::new("org", "a@example.com"),
                directory: directory.to_string_lossy().into_owned(),
                past_gateway: false,
            },
            key,
        }
    }

    fn key(base_url: Option<&str>) -> Key {
        Key {
            value: SECRET.into(),
            base_url: base_url.map(str::to_owned),
        }
    }

    fn launch(key: Option<Key>, conversation: Option<&str>, first: Option<&str>) -> Launch {
        Launch {
            id: SessionId::random(),
            model: "gpt-5.5-codex".into(),
            conversation: conversation.map(str::to_owned),
            first: first.map(str::to_owned),
            account: account(Path::new("/accounts/one"), key),
            start_in: None,
            build: false,
        }
    }

    fn after_env(argv: &[String]) -> &[String] {
        let at = argv.iter().position(|arg| arg == "codex").unwrap();
        &argv[at..]
    }

    fn command() -> Vec<String> {
        vec!["codex".into()]
    }

    #[test]
    fn a_launch_starts_in_the_worktree_unless_it_names_its_own_folder() {
        let worktree = Path::new("/trees/one");
        let person = launch(None, None, None);
        assert_eq!(person.folder(worktree), worktree);

        for conversation in [None, Some("7d1a")] {
            let seat = Launch {
                start_in: Some("/data/sessions/one/messages".into()),
                ..launch(None, conversation, None)
            };
            assert_eq!(
                seat.folder(worktree),
                Path::new("/data/sessions/one/messages")
            );
        }
    }

    #[test]
    fn a_key_is_never_printed() {
        let shown = format!("{:?}", key(Some("https://me:pass@own.example/v1")));

        assert!(shown.contains("Key"), "{shown}");
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(!shown.contains("pass"), "{shown}");
    }

    mod arguments {
        use super::*;

        #[test]
        fn a_start_is_the_flags_then_the_prompt_after_two_dashes() {
            for prompt in ["fix it", "-c model=x", "--help", "review"] {
                let launch = launch(None, None, Some(prompt));
                let profile = format!("foundry-{}", launch.id);

                assert_eq!(
                    after_env(&launch.argv(&command())),
                    [
                        "codex",
                        "-p",
                        &profile,
                        "-m",
                        "gpt-5.5-codex",
                        "--no-daemon",
                        "--dangerously-bypass-hook-trust",
                        "--",
                        prompt,
                    ]
                );
            }
        }

        #[test]
        fn a_start_without_a_prompt_has_no_dashes() {
            let argv = launch(None, None, None).argv(&command());

            assert_eq!(argv.last().unwrap(), "--dangerously-bypass-hook-trust");
            assert!(!argv.iter().any(|arg| arg == "--" || arg == "-c"));
        }

        #[test]
        fn a_resume_names_the_conversation_after_the_flags() {
            for prompt in [None, Some("go on")] {
                let launch = launch(None, Some("conv-a"), prompt);
                let profile = format!("foundry-{}", launch.id);
                let mut wanted = vec![
                    "codex",
                    "resume",
                    "-p",
                    &profile,
                    "-m",
                    "gpt-5.5-codex",
                    "--no-daemon",
                    "--dangerously-bypass-hook-trust",
                    "conv-a",
                ];
                wanted.extend(prompt.into_iter().flat_map(|prompt| ["--", prompt]));

                assert_eq!(after_env(&launch.argv(&command())), wanted);
            }
        }
    }

    mod environment {
        use super::*;

        const DROPPED: [&str; 7] = [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_BASE_URL",
        ];

        #[test]
        fn the_argv_opens_with_the_removed_names_and_holds_no_value() {
            for key in [
                None,
                Some(key(None)),
                Some(key(Some("https://own.example/v1"))),
            ] {
                let launch = launch(key, None, Some("fix it"));
                let argv = launch.argv(&command());
                let mut wanted = vec!["/usr/bin/env"];
                wanted.extend(DROPPED.iter().flat_map(|name| ["-u", name]));

                assert_eq!(argv[..15], wanted);
                assert_eq!(argv[15], "codex");
                for (name, value) in launch.env() {
                    assert!(!argv.contains(&name), "{name} is given and removed");
                    assert!(!argv.iter().any(|arg| arg.contains(&value)), "{name}");
                }
                assert!(!argv.iter().any(|arg| arg.contains("own.example")));
            }
        }

        #[test]
        fn the_session_is_given_its_home_and_its_key_and_nothing_else() {
            let home = ("CODEX_HOME".to_owned(), "/accounts/one".to_owned());

            assert_eq!(launch(None, None, None).env(), vec![home.clone()]);
            assert_eq!(
                launch(Some(key(None)), None, None).env(),
                vec![home, ("FOUNDRY_PROVIDER_KEY".to_owned(), SECRET.to_owned())]
            );
        }

        #[test]
        fn a_process_started_under_a_daemon_with_every_variable_set_sees_none_of_them() {
            for key in [None, Some(key(None))] {
                let launch = launch(key.clone(), None, None);
                let argv = launch.argv(&[
                    "/usr/bin/env".into(),
                    "sh".into(),
                    "-c".into(),
                    "env".into(),
                ]);
                let out = Command::new(&argv[0])
                    .args(&argv[1..])
                    .envs(DROPPED.map(|name| (name, "from-the-daemon")))
                    .envs(launch.env())
                    .output()
                    .unwrap();
                let seen = String::from_utf8(out.stdout).unwrap();

                assert!(seen.contains("CODEX_HOME=/accounts/one\n"), "{seen}");
                assert!(!seen.contains("from-the-daemon"), "{seen}");
                assert_eq!(seen.contains(SECRET), key.is_some());
            }
        }
    }

    mod first_message {
        use super::*;

        const FILE: &str = "/data/sessions/one.prompt.md";

        fn first(prompt: &str) -> (String, Option<String>) {
            super::super::first_message(prompt, Path::new(FILE)).unwrap()
        }

        #[test]
        fn one_line_within_the_limit_is_the_argument() {
            for prompt in ["review", "-c x", "/council x", &"é".repeat(500)] {
                assert_eq!(first(prompt), (prompt.to_owned(), None));
            }
        }

        #[test]
        fn a_long_one_or_one_of_several_lines_goes_through_the_file() {
            for prompt in [&*"é".repeat(501), "one\ntwo", "one\rtwo"] {
                assert_eq!(
                    first(prompt),
                    (
                        format!("Read the file {FILE} and follow it."),
                        Some(prompt.to_owned())
                    )
                );
            }
        }

        #[test]
        fn a_file_whose_path_is_more_than_one_line_is_refused() {
            let refused = super::super::first_message("one\ntwo", Path::new("/a\nb/one.md"));

            assert!(matches!(refused, Err(SessionError::PromptLine)));
        }
    }

    pub(crate) fn seat_profile(
        worktree: &Path,
        messages: &Path,
        program: &Path,
        curl_config: &Path,
    ) -> String {
        Profile {
            worktree: worktree.to_str().unwrap(),
            curl_config,
            effort: Some("high"),
            bounds: Bounds::Seat {
                messages: messages.to_str().unwrap(),
                program: program.to_str().unwrap(),
            },
            key: Some(&Key {
                value: SECRET.into(),
                base_url: None,
            }),
        }
        .text()
        .unwrap()
    }

    pub(crate) fn beside_a_folder_above(root: &Path, path: &Path) -> bool {
        let within = path.parent().filter(|at| at.parent().is_some());
        within.is_some_and(|at| at != root && root.starts_with(at)) && !root.starts_with(path)
    }

    pub(crate) fn build_profile(
        codex: &[String],
        home: &Path,
        sources: BuildSources,
    ) -> Result<String, SessionError> {
        use super::super::factory::{BuildFiles, Mark, MarkKind, SeatFiles};
        use super::super::turns::Hider;
        use foundry_proto::ids::{ProjectId, WorkspaceId};

        let CheckPlaces {
            clone,
            worktree,
            folder,
            ..
        } = CheckPlaces::under(&home.join(BUILD_CHECK));
        std::fs::create_dir_all(&folder).unwrap();
        let _made = CheckFolder(folder.clone());
        let placed = BuildFiles {
            builder: String::new(),
            own: SeatFiles {
                folder: folder.clone(),
                mark: Mark::of(ProjectId::random(), MarkKind::Build),
                workspace: WorkspaceId::random(),
                body: None,
                hider: Hider {
                    memory: Vec::new(),
                    secrets: None,
                },
            },
            data: home.parent().unwrap().to_path_buf(),
            given: folder.with_extension("given"),
            comment: None,
            listed: None,
            sources,
            suite_elsewhere: true,
            skills_folder: folder.join("skills"),
            command: codex.to_vec(),
        }
        .write_in(&worktree, &clone)?;
        let text = Profile {
            worktree: worktree.to_str().unwrap(),
            curl_config: &folder.with_extension("curl"),
            effort: Some("high"),
            bounds: placed.listed.bounds(placed.own.messages.to_str().unwrap()),
            key: Some(&Key {
                value: SECRET.into(),
                base_url: None,
            }),
        }
        .text()
        .unwrap();
        Ok(text)
    }

    mod a_builds_first_message {
        use super::*;

        const STAGE: &str = "/data/hub-stage";
        const TREE: &str = "/data/worktrees/p/w";

        #[test]
        fn the_factorys_line_becomes_the_sentence_a_codex_build_follows() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let kept = root.join("hub/factory-build");
            std::fs::create_dir_all(&kept).unwrap();
            std::fs::create_dir_all(root.join("stage/.claude")).unwrap();
            std::os::unix::fs::symlink(root.join("hub"), root.join("stage/.claude/skills"))
                .unwrap();
            assert_eq!(
                build_prompt(
                    "/factory-build acme/widgets#7 /data/sessions/x/messages/one.md",
                    "",
                    Some(&root.join("stage")),
                    TREE,
                )
                .unwrap(),
                format!(
                    "Read {}/SKILL.md and follow it with these arguments: acme/widgets#7 /data/sessions/x/messages/one.md. If /data/worktrees/p/w has an AGENTS.md, read it first and follow it.",
                    kept.display()
                )
            );
        }

        #[test]
        fn a_projects_builder_is_read_from_its_own_folder() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            for skill in ["factory-build", "acme-build"] {
                std::fs::create_dir_all(root.join(".claude/skills").join(skill)).unwrap();
            }
            assert_eq!(
                build_prompt(
                    "/acme-build acme/widgets#7 /b.md",
                    "acme-build",
                    Some(&root),
                    TREE
                )
                .unwrap(),
                format!(
                    "Read {}/.claude/skills/acme-build/SKILL.md and follow it with these arguments: acme/widgets#7 /b.md. If {TREE} has an AGENTS.md, read it first and follow it.",
                    root.display()
                )
            );
        }

        #[test]
        fn any_other_line_is_passed_on_as_it_is() {
            for line in [
                "The factory gate failed: read /data/sessions/x/messages/two.md",
                "/factory-builds acme/widgets#7",
                " /factory-build acme/widgets#7",
            ] {
                for stage in [None, Some(Path::new(STAGE))] {
                    assert_eq!(build_prompt(line, "", stage, TREE).unwrap(), line);
                }
            }
        }

        #[test]
        fn a_build_with_no_skills_hub_is_refused() {
            let refused = build_prompt("/factory-build acme/widgets#7 /b.md", "", None, TREE);
            assert_eq!(
                refused.unwrap_err().to_string(),
                "this machine's skills hub was not found, so a Codex build has no skill to follow."
            );
        }
    }

    mod build {
        use super::super::super::opened;
        use super::seat::{filled, parsed};
        use super::*;

        const BUILD: &str = include_str!("../../tests/fixtures/codex/build.config.toml");
        const FLEET: &str = "worker-one.tail.example";

        struct Machinery {
            _dir: tempfile::TempDir,
            home: PathBuf,
            data: PathBuf,
            worktree: PathBuf,
            clone: PathBuf,
            folder: PathBuf,
            stage: PathBuf,
            program: PathBuf,
            tree: String,
        }

        fn machinery() -> Machinery {
            let dir = tempfile::tempdir().unwrap();
            let id = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
            machinery_in(dir, "p", ("w", "tree"), &id)
        }

        fn named_by_uuids() -> Machinery {
            let [project, worktree, session] = [(); 3].map(|()| uuid::Uuid::new_v4().to_string());
            let dir = tempfile::tempdir().unwrap();
            machinery_in(dir, &project, (&worktree, &worktree), &session)
        }

        fn machinery_in(
            dir: tempfile::TempDir,
            project: &str,
            (worktree, tree): (&str, &str),
            session: &str,
        ) -> Machinery {
            let root = dir.path().canonicalize().unwrap();
            let home = root.join("home");
            let data = root.join("data");
            let clone = data.join(format!("clones/{project}.git"));
            let own = clone.join("worktrees").join(tree);
            let worktree = data.join("worktrees").join(project).join(worktree);
            let folder = data.join("sessions").join(session);
            let stage = data.join("hub-stage");
            let program = root.join("usr/@openai");
            for made in [
                &home,
                &own,
                &worktree,
                &clone.join("objects"),
                &clone.join("refs"),
                &folder.join("messages"),
                &stage,
                &program,
            ] {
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
                home,
                data,
                worktree,
                clone,
                folder,
                stage,
                program,
                tree: tree.to_owned(),
            }
        }

        impl Drop for Machinery {
            fn drop(&mut self) {
                if let Some(short) = claude::short_tmp(&self.folder) {
                    claude::remove_short_tmp(&short, &self.folder.join(claude::TMP)).ok();
                }
            }
        }

        impl Machinery {
            fn without_other_tests(&self, mut profile: Table) -> Table {
                let root = self.home.parent().unwrap();
                profile["permissions"][BUILD_PERMISSIONS]["filesystem"]
                    .as_table_mut()
                    .unwrap()
                    .retain(|path, _| !beside_a_folder_above(root, Path::new(path)));
                profile
            }

            fn given(&self) -> PathBuf {
                let mut name = self.folder.file_name().unwrap().to_owned();
                name.push(".given");
                self.folder.with_file_name(name)
            }

            fn reach(&self) -> claude::Reach {
                let seen = crate::skills::hub::Seen {
                    stage: self.stage.clone(),
                    folders: Vec::new(),
                    sources: Vec::new(),
                    skills: Vec::new(),
                };
                let credentials = claude::credential_paths(&self.home, &[]);
                let bounds = claude::Bounds {
                    worktree: &self.worktree,
                    folder: &self.folder,
                    data: &self.data,
                    clone: &self.clone,
                    credentials: &credentials,
                    seen: Some(&seen),
                    machines: &[],
                    names: &[],
                };
                let sandbox = claude::sandbox(&bounds).unwrap();
                claude::Reach {
                    read: claude::reach(&bounds, Some(&sandbox))
                        .read
                        .into_iter()
                        .chain([self.stage.clone()])
                        .collect(),
                    ..claude::reach(&bounds, Some(&sandbox))
                }
            }

            fn places<'a>(&'a self, reach: &'a claude::Reach, given: &'a Path) -> BuildPlaces<'a> {
                BuildPlaces {
                    reach,
                    data: &self.data,
                    given,
                    program: &self.program,
                    walk: None,
                }
            }

            fn named(&self) -> Files {
                let (reach, given) = (self.reach(), self.given());
                named_files(&self.places(&reach, &given)).unwrap()
            }

            fn files(&self) -> Files {
                let (reach, given) = (self.reach(), self.given());
                build_files(&self.places(&reach, &given)).unwrap()
            }
        }

        fn text(path: &Path) -> &str {
            path.to_str().unwrap()
        }

        fn build<'a>(
            worktree: &'a str,
            messages: &'a str,
            files: &'a Files,
            hosts: &'a [String],
            key: Option<&'a Key>,
        ) -> Profile<'a> {
            Profile {
                worktree,
                curl_config: Path::new(CURL),
                effort: Some("high"),
                bounds: Bounds::Build {
                    messages,
                    lessons: None,
                    files,
                    hosts,
                },
                key,
            }
        }

        fn before_the_rules(machinery: &Machinery, base_url: &str, mac: bool) -> toml::Table {
            let elsewhere = match mac {
                true => "\"@FOUNDRY_HOME@/bin\"",
                false => "\"@HOME@/Library/",
            };
            let mut shown = BUILD
                .lines()
                .filter(|line| !line.starts_with(elsewhere))
                .collect::<Vec<_>>()
                .join("\n");
            let given = machinery.given();
            for (name, value) in [
                ("EFFORT", "high"),
                ("WORKTREE", text(&machinery.worktree)),
                ("WORKTREE_NAME", &machinery.tree),
                ("SESSION", text(&machinery.folder)),
                ("CODEX_PROGRAM", text(&machinery.program)),
                ("HOME", text(&machinery.home)),
                ("FOUNDRY_HOME", text(&machinery.data)),
                ("GIVEN_FILE", text(&given)),
                ("HUB_STAGE", text(&machinery.stage)),
                ("CLONE", text(&machinery.clone)),
                ("FLEET_ADDRESS", FLEET),
                ("BASE_URL", base_url),
            ] {
                shown = shown.replace(&format!("@{name}@"), value);
            }
            let mut table = filled(shown.parse().unwrap());
            table["hooks"]["Interrupt"][0]["hooks"][0]["command"] = one_try(Path::new(CURL)).into();
            table
        }

        fn named_in(table: &toml::Table) -> Files {
            table["permissions"][BUILD_PERMISSIONS]["filesystem"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(path, access)| {
                    let access = match access.as_str().unwrap() {
                        "deny" => "deny",
                        "write" => "write",
                        _ => "read",
                    };
                    (path.clone(), access)
                })
                .collect()
        }

        fn fixture(machinery: &Machinery, base_url: &str) -> toml::Table {
            let mut table = before_the_rules(machinery, base_url, cfg!(target_os = "macos"));
            let named = named_in(&table);
            let ruled = match cfg!(target_os = "linux") {
                true => around_the_denied(named),
                false => closed_beside_the_granted(named),
            };
            table["permissions"][BUILD_PERMISSIONS]["filesystem"] = ruled
                .unwrap()
                .into_iter()
                .map(|(path, access)| (path, Value::from(access)))
                .collect::<Table>()
                .into();
            table
        }

        #[test]
        fn the_profile_that_ships_is_the_one_the_contract_runs() {
            let machinery = machinery();
            let messages = machinery.folder.join("messages");
            let hosts = [FLEET.to_owned()];
            for (url, wanted) in [
                (None, "https://api.openai.com/v1"),
                (Some("https://own.example/v1"), "https://own.example/v1"),
            ] {
                let files = machinery.files();
                let key = key(url);
                let shipped = build(
                    text(&machinery.worktree),
                    text(&messages),
                    &files,
                    &hosts,
                    Some(&key),
                );

                assert_eq!(
                    machinery.without_other_tests(parsed(&shipped)),
                    machinery.without_other_tests(fixture(&machinery, wanted))
                );
            }
        }

        #[test]
        fn it_is_bounded_by_its_profile_and_asks_no_one() {
            let files = Files::from([("/work".to_owned(), "write")]);
            let hosts = [FLEET.to_owned(), "100.64.0.7".to_owned()];
            let key = key(None);
            let mut shipped = build(WORKTREE, "/data/s/messages", &files, &hosts, Some(&key));
            shipped.bounds = Bounds::Build {
                messages: "/data/s/messages",
                lessons: Some("Lessons go in one file."),
                files: &files,
                hosts: &hosts,
            };
            let profile = parsed(&shipped);

            assert_eq!(profile["approval_policy"].as_str(), Some("never"));
            assert_eq!(profile["web_search"].as_str(), Some("disabled"));
            assert_eq!(
                profile["default_permissions"].as_str(),
                Some("foundry-build")
            );
            assert_eq!(profile["tui"]["resume_cwd"].as_str(), Some("current"));
            for absent in ["mcp_servers", "sandbox_mode", "project_doc_max_bytes"] {
                assert!(!profile.contains_key(absent), "{absent}");
            }
            let trusted = profile["projects"].as_table().unwrap();
            assert_eq!(trusted.keys().collect::<Vec<_>>(), ["/data/s/messages"]);
            assert_eq!(
                profile["developer_instructions"].as_str().unwrap(),
                format!(
                    "The code is in {WORKTREE}, not in the folder you start in. Give that folder \
                     as the workdir of every command, and name files by their full path.\n\n\
                     Lessons go in one file."
                )
            );
            let features = &profile["features"];
            assert_eq!(features["network_proxy"].as_bool(), Some(true));
            let endless = features["unbounded_connection_retries"].as_bool();
            assert_eq!(endless, Some(false));
            let network = &profile["permissions"]["foundry-build"]["network"];
            assert_eq!(network["enabled"].as_bool(), Some(true));
            assert_eq!(network["allow_local_binding"].as_bool(), Some(true));
            assert_eq!(network["domains"]["*"].as_str(), Some("allow"));
            for host in &hosts {
                assert_eq!(network["domains"][host.as_str()].as_str(), Some("deny"));
            }
            let provider = &profile["model_providers"]["foundry"];
            assert_eq!(provider["request_max_retries"].as_integer(), Some(0));
            assert_eq!(provider["stream_max_retries"].as_integer(), Some(0));
            assert!(!shipped.text().unwrap().contains(SECRET));
        }

        #[test]
        fn a_start_and_a_resume_name_the_profile_and_lose_the_agents_sockets() {
            for conversation in [None, Some("conv-a")] {
                for key in [key(None), key(Some("https://own.example/v1"))] {
                    let argv = Launch {
                        build: true,
                        ..launch(Some(key), conversation, Some("go on"))
                    }
                    .argv(&command());

                    for refused in ["--sandbox", "--dangerously-bypass-approvals-and-sandbox"] {
                        assert!(!argv.iter().any(|arg| arg == refused), "{argv:?}");
                    }
                    let at = argv.iter().position(|arg| arg == "codex").unwrap();
                    for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO", "OPENAI_API_KEY"] {
                        assert!(
                            argv[..at].windows(2).any(|pair| pair == ["-u", name]),
                            "{argv:?}"
                        );
                    }
                    assert!(argv.contains(&"-p".to_owned()));
                }
            }
            let person = launch(None, None, None).argv(&command());
            assert!(!person.iter().any(|arg| arg == "SSH_AUTH_SOCK"));
        }

        #[test]
        fn its_profile_is_told_from_a_seats_and_a_persons() {
            let home = tempfile::tempdir().unwrap();
            let path = |name: &str| home.path().join(name);
            let files = Files::new();
            build(WORKTREE, "/m", &files, &[], None)
                .write(&path("build"))
                .unwrap();
            Profile {
                bounds: Bounds::Person { lessons: None },
                ..build(WORKTREE, "/m", &files, &[], None)
            }
            .write(&path("person"))
            .unwrap();

            assert!(is_a_builds(&path("build")));
            assert!(!is_a_seats(&path("build")));
            assert!(!is_a_builds(&path("person")));
            assert!(!is_a_builds(&path("gone")));
        }

        fn class_holds(class: &[char], letter: char) -> bool {
            match class {
                [] => false,
                [first, '-', last, rest @ ..] => {
                    (*first..=*last).contains(&letter) || class_holds(rest, letter)
                }
                [one, rest @ ..] => *one == letter || class_holds(rest, letter),
            }
        }

        fn pattern_covers(pattern: &[char], path: &[char]) -> bool {
            let inside_a_name = |path: &[char]| {
                let ends = path.iter().position(|letter| *letter == '/');
                0..=ends.unwrap_or(path.len())
            };
            match pattern {
                [] => path.is_empty(),
                ['*', '*', '/', rest @ ..] => {
                    pattern_covers(rest, path)
                        || (0..path.len())
                            .any(|at| path[at] == '/' && pattern_covers(rest, &path[at + 1..]))
                }
                ['*', '*', rest @ ..] => {
                    (0..=path.len()).any(|at| pattern_covers(rest, &path[at..]))
                }
                ['*', rest @ ..] => inside_a_name(path).any(|at| pattern_covers(rest, &path[at..])),
                ['?', rest @ ..] => {
                    path.first().is_some_and(|letter| *letter != '/')
                        && pattern_covers(rest, &path[1..])
                }
                ['[', '!', rest @ ..] => {
                    let ends = rest.iter().position(|letter| *letter == ']').unwrap();
                    path.first()
                        .is_some_and(|letter| !class_holds(&rest[..ends], *letter))
                        && pattern_covers(&rest[ends + 1..], &path[1..])
                }
                [letter, rest @ ..] => {
                    path.first() == Some(letter) && pattern_covers(rest, &path[1..])
                }
            }
        }

        fn closed(files: &Files, path: &Path) -> bool {
            let letters: Vec<char> = text(path).chars().collect();
            let by_pattern = files
                .iter()
                .filter(|(named, access)| **access == "deny" && named.contains(['*', '?', '[']))
                .any(|(named, _)| pattern_covers(&named.chars().collect::<Vec<_>>(), &letters));
            if by_pattern {
                return true;
            }
            let under = |named: &str| path.starts_with(named);
            let nearest = files
                .iter()
                .filter(|(named, _)| under(named))
                .max_by_key(|(named, _)| named.len());
            match nearest {
                Some((_, access)) => *access == "deny",
                None => !files.contains_key(":root"),
            }
        }

        #[test]
        fn it_closes_every_credential_and_every_folder_of_foundrys_but_its_own() {
            let machinery = machinery();
            let (home, data) = (&machinery.home, &machinery.data);
            for shut in [".ssh", ".codex", ".claude/projects"] {
                std::fs::create_dir_all(home.join(shut)).unwrap();
            }
            std::fs::create_dir_all(home.join("open")).unwrap();
            for account in ["one", "two"] {
                std::fs::create_dir_all(data.join("accounts").join(account)).unwrap();
            }
            let given = machinery.given();
            for secret in ["secrets.json", "sessions/other.given"] {
                std::fs::write(data.join(secret), "{}").unwrap();
            }
            std::fs::write(&given, "{}").unwrap();

            let mut shut = claude::credential_paths(home, &[]);
            assert!(shut.contains(&home.join(".codex")));
            shut.push(given.clone());
            shut.extend(
                [
                    "secrets.json",
                    "sessions/other.given",
                    "sessions/other/tmp",
                    "accounts",
                    "accounts/one",
                    "accounts/two/auth.json",
                    "worktrees/p/other",
                    "store",
                ]
                .map(|name| data.join(name)),
            );
            for files in [machinery.named(), machinery.files()] {
                for path in &shut {
                    assert!(closed(&files, path), "{} is open", path.display());
                }
                assert!(!closed(&files, &home.join("open")));
                assert!(!files.keys().any(|path| path.starts_with("/proc")));
            }
            for path in [data.join("accounts"), data.join("secrets.json"), given] {
                assert_eq!(machinery.named()[text(&path)], "deny");
            }
        }

        #[test]
        fn it_writes_the_builds_roots_and_reads_what_is_closed_inside_them() {
            let machinery = machinery();
            let files = machinery.files();
            let at = |path: PathBuf| files.get(text(&path)).copied();
            let Machinery {
                worktree,
                clone,
                folder,
                data,
                stage,
                ..
            } = &machinery;
            let own = clone.join("worktrees/tree");

            let mut writes: Vec<&str> = files
                .iter()
                .filter(|(_, access)| **access == "write")
                .map(|(path, _)| path.as_str())
                .collect();
            let mut wanted = [
                worktree.clone(),
                folder.join("gh"),
                folder.join("tmp"),
                data.join("cache"),
                clone.join("objects"),
                clone.join("refs"),
                clone.join("logs"),
                own.clone(),
            ]
            .map(|path| text(&path).to_owned());
            writes.sort_unstable();
            wanted.sort_unstable();
            assert_eq!(writes, wanted);
            for name in [".git", ".codex", ".agents", ".claude"] {
                assert_eq!(at(worktree.join(name)), Some("read"), "{name}");
                assert!(worktree.join(name).exists(), "{name}");
            }
            for read in [
                clone.join("objects/info"),
                clone.join("refs/replace"),
                own.join("commondir"),
                own.join("gitdir"),
                own.join("config.worktree"),
                clone.clone(),
                folder.clone(),
                stage.clone(),
                data.join("git-askpass"),
                machinery.program.clone(),
            ] {
                assert_eq!(at(read.clone()), Some("read"), "{}", read.display());
            }
            let linux = cfg!(target_os = "linux");
            assert_eq!(at(data.join("bin")), linux.then_some("read"));
            assert_eq!(at(clone.join("config")), None);
            assert_eq!(at(worktree.join("AGENTS.md")), None);
        }

        #[test]
        fn a_program_under_the_users_codex_folder_is_read_and_the_sign_in_beside_it_is_not() {
            let mut machinery = machinery();
            let codex = machinery.home.join(".codex");
            machinery.program = codex.join("packages/standalone");
            std::fs::create_dir_all(&machinery.program).unwrap();
            for name in ["auth.json", "config.toml"] {
                std::fs::write(codex.join(name), "{}").unwrap();
            }

            for files in [machinery.named(), machinery.files()] {
                assert_eq!(files[text(&machinery.program)], "read");
                assert_eq!(files[text(&codex.join("auth.json"))], "deny");
                assert!(!closed(&files, &machinery.program.join("codex")));
                assert_ne!(files.get(text(&codex)), Some(&"read"));
            }
            let patterned = closed_beside_the_granted(machinery.named()).unwrap();
            for files in [machinery.files(), patterned] {
                for name in ["config.toml", "sessions/x", "made-later"] {
                    assert!(closed(&files, &codex.join(name)), "{name}");
                }
            }
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_start_whose_folders_are_not_listed_in_time_is_held_and_not_failed() {
            let machinery = machinery();
            let (reach, given) = (machinery.reach(), machinery.given());
            let walk = crate::sessions::Walk::within(std::time::Duration::from_millis(50));
            let _other = walk.hold();

            let refused = build_files(&BuildPlaces {
                walk: Some(&walk),
                ..machinery.places(&reach, &given)
            })
            .unwrap_err();

            assert!(
                matches!(&refused, SessionError::Sandbox(why) if why.starts_with(LISTING_REASON) && why.contains("were not listed in")),
                "{refused}"
            );
        }

        #[test]
        fn a_folder_it_would_open_onto_a_closed_path_is_refused() {
            let mut machinery = machinery();
            machinery.program = machinery.home.clone();
            let (reach, given) = (machinery.reach(), machinery.given());

            let refused = build_files(&machinery.places(&reach, &given)).unwrap_err();

            assert!(
                matches!(&refused, SessionError::Refused(why) if why.contains("is a path no build may read")),
                "{refused}"
            );
        }

        mod beside_the_granted {
            use super::*;

            const FOUNDRY: &str = "/f";

            fn ruled(granted: &[&str], denied: &[&str]) -> Files {
                let entries = denied.iter().map(|path| ((*path).to_owned(), "deny"));
                let grants = granted.iter().map(|path| ((*path).to_owned(), "write"));
                let named = [(":root".to_owned(), "read")].into_iter();
                closed_beside_the_granted(named.chain(entries).chain(grants).collect()).unwrap()
            }

            fn beside(granted: &[&str]) -> Files {
                let granted: Vec<_> = granted
                    .iter()
                    .map(|name| format!("{FOUNDRY}/{name}"))
                    .collect();
                ruled(
                    &granted.iter().map(String::as_str).collect::<Vec<_>>(),
                    &[FOUNDRY],
                )
            }

            fn shut(files: &Files, name: &str) -> bool {
                let entry = closed(files, &Path::new(FOUNDRY).join(name));
                let within = closed(files, &Path::new(FOUNDRY).join(name).join("a/.b"));
                assert_eq!(entry, within, "{name} and what is in it");
                entry
            }

            fn splits(granted: &[&str], others: &[&str]) {
                let files = beside(granted);
                assert!(!files.contains_key(FOUNDRY));
                assert!(!closed(&files, Path::new(FOUNDRY)), "the folder itself");
                for name in granted {
                    assert!(!shut(&files, name), "{name} is closed in {granted:?}");
                    assert_eq!(files[&format!("{FOUNDRY}/{name}")], "write");
                }
                for name in others {
                    assert!(shut(&files, name), "{name} is open in {granted:?}");
                }
            }

            #[test]
            fn one_name_is_kept_by_the_patterns_that_were_run_on_a_mac() {
                let files = beside(&["w1"]);

                let denied: Vec<&str> = files
                    .iter()
                    .filter(|(_, access)| **access == "deny")
                    .map(|(path, _)| path.as_str())
                    .collect();
                assert_eq!(
                    denied,
                    [
                        "/f/[!w]*",
                        "/f/[!w]*/**",
                        "/f/w",
                        "/f/w/**",
                        "/f/w1?*",
                        "/f/w1?*/**",
                        "/f/w[!1]*",
                        "/f/w[!1]*/**",
                    ]
                );
                assert_eq!(files[":root"], "read");
                assert_eq!(files["/f/w1"], "write");
            }

            #[test]
            fn every_other_name_is_closed_and_no_granted_one_is() {
                splits(
                    &["w1"],
                    &[
                        "w", "w12", "w2", "W1", "1", "w1.given", "x", ".w1", "é", "w é",
                    ],
                );
                splits(
                    &["5e36a729-1197-4cbf-8ace-8bb5c52ce44f"],
                    &[
                        "5e36a729-1197-4cbf-8ace-8bb5c52ce44f.given",
                        "5E36A729-1197-4CBF-8ACE-8BB5C52CE44F",
                        "5e36a729",
                        "0d13a729-1197-4cbf-8ace-8bb5c52ce44f",
                    ],
                );
                let files = beside(&["5e36a729-1197-4cbf-8ace-8bb5c52ce44f"]);
                for open in [
                    "5e36a729-1197-4cbf-8ace-8bb5c52ce44",
                    "5e36a729-1197-4cbf-8ace-8bb5c52ce440",
                    "5e36a72901197-4cbf-8ace-8bb5c52ce44f",
                ] {
                    assert!(!shut(&files, open), "{open} is closed");
                }
            }

            const UUID: &str = "5e36a729-1197-4cbf-8ace-8bb5c52ce44f";
            const OTHER_UUID: &str = "c7e25f08-93b1-4e6a-8d04-2fa96b7c10e5";

            fn denials(files: &Files) -> usize {
                files.values().filter(|access| **access == "deny").count()
            }

            #[test]
            fn only_the_first_8_letters_of_a_uuid_are_spelled_out() {
                for ending in ["", ".git"] {
                    let name = format!("{UUID}{ending}");
                    let files = beside(&[&name]);

                    let class =
                        |at: usize| format!("{FOUNDRY}/{}[!{}]*", &UUID[..at], &UUID[at..=at]);
                    let wanted: BTreeSet<String> = (0..8)
                        .map(class)
                        .chain([format!("{FOUNDRY}/{name}?*")])
                        .flat_map(|pattern| [format!("{pattern}/**"), pattern])
                        .chain((1..=8).map(|at| format!("{FOUNDRY}/{}", &UUID[..at])))
                        .collect();
                    let denied = files.iter().filter(|(_, access)| **access == "deny");
                    assert_eq!(
                        denied
                            .map(|(path, _)| path.clone())
                            .collect::<BTreeSet<_>>(),
                        wanted
                    );
                }
            }

            #[test]
            fn a_name_that_only_looks_like_a_uuid_is_spelled_out_whole() {
                for name in [
                    "5e36a729-1197-4cbf-8ace-8bb5c52ce44",
                    "5e36a729-1197-4cbf-8ace-8bb5c52ce44g",
                    "5e36a729011970-4cbf-8ace-8bb5c52ce44",
                    "5e36a72911974cbf8ace8bb5c52ce44f",
                    "x5e36a729-1197-4cbf-8ace-8bb5c52ce44f",
                ] {
                    assert_eq!(denials(&beside(&[name])), 4 * name.len(), "{name}");
                }
            }

            #[test]
            fn what_differs_in_the_first_8_letters_of_a_uuid_or_adds_to_it_is_closed() {
                for ending in ["", ".git"] {
                    let name = format!("{UUID}{ending}");
                    let mut others = vec![name.to_uppercase()];
                    for at in 0..8 {
                        for letter in ["0", "f", "-", "Z", "."] {
                            if UUID[at..=at] != *letter {
                                others.push(format!("{}{letter}{}", &name[..at], &name[at + 1..]));
                            }
                        }
                    }
                    others.extend((1..=8).map(|at| UUID[..at].to_owned()));
                    others.extend([".given", ".curl", "2"].map(|end| format!("{name}{end}")));

                    splits(
                        &[&name],
                        &others.iter().map(String::as_str).collect::<Vec<_>>(),
                    );
                }
            }

            #[test]
            fn a_name_with_the_first_8_letters_of_a_uuid_and_a_difference_after_them_is_open() {
                let files = beside(&[UUID]);

                for at in 8..UUID.len() {
                    let other = format!("{}x{}", &UUID[..at], &UUID[at + 1..]);
                    assert!(!shut(&files, &other), "{other} is closed");
                }
            }

            #[test]
            fn names_that_share_the_first_8_letters_of_a_uuid_are_each_kept() {
                let near = "5e36a729-0000-4cbf-8ace-8bb5c52ce44f";
                let nearer = "5e36a729-1197-4cbf-8ace-8bb5c52ce440";
                let closed_ones = ["5e36a72", "5e36a729", "5e36a728-1197", "secrets.json"];
                splits(&[UUID, near, nearer, OTHER_UUID], &closed_ones);
                for ending in [".given", "2"] {
                    let others = [UUID, near, nearer].map(|name| format!("{name}{ending}"));
                    splits(
                        &[UUID, near, nearer],
                        &others.each_ref().map(String::as_str),
                    );
                }

                let git = format!("{UUID}.git");
                let added =
                    [".", ".g", ".gi", ".given", ".git2", "2"].map(|end| format!("{UUID}{end}"));
                splits(&[UUID, &git], &added.each_ref().map(String::as_str));

                splits(
                    &[UUID, "5e36a729-notes"],
                    &["5e36a729", "5e36a7290", "5e36a729-notes2"],
                );
                splits(&[UUID, "5e36a729"], &["5e36a72", "5e36a7290", "5e36a728"]);
            }

            fn denials_on_a_mac(machinery: &Machinery) -> usize {
                let table = before_the_rules(machinery, "https://own.example/v1", true);
                denials(&closed_beside_the_granted(named_in(&table)).unwrap())
            }

            #[test]
            fn a_build_named_by_uuids_has_at_most_340_denials() {
                let denied = denials_on_a_mac(&named_by_uuids());

                assert!(denied <= 340, "{denied} denials");
            }

            #[test]
            fn the_machines_check_has_as_many_denials_as_a_build_and_at_most_340() {
                let mut machinery = machinery();
                let home = machinery.data.join(crate::codex_models::CODEX_READ_HOME);
                let places = CheckPlaces::under(&home.join(BUILD_CHECK));
                machinery.tree = CHECK_WORKTREE.to_owned();
                machinery.worktree = places.worktree;
                machinery.clone = places.clone;
                machinery.folder = places.folder;

                let denied = denials_on_a_mac(&machinery);

                let of_a_build = denials_on_a_mac(&named_by_uuids());
                assert!(
                    (of_a_build..=340).contains(&denied),
                    "{denied} denials, and a build has {of_a_build}"
                );
            }

            fn on_the_way(folder: &Path, granted: &[&str]) -> Files {
                let grants = granted
                    .iter()
                    .map(|name| (text(&folder.join(name)).to_owned(), "write"));
                let shut = text(folder.parent().unwrap()).to_owned();
                [(shut, "deny")].into_iter().chain(grants).collect()
            }

            #[test]
            fn a_start_is_refused_when_a_folder_on_the_way_holds_an_open_neighbour() {
                let dir = tempfile::tempdir().unwrap();
                let folder = dir.path().join("shut/sessions");
                let git = format!("{OTHER_UUID}.git");
                let files = on_the_way(&folder, &[&format!("{UUID}/messages"), &git, "cache"]);
                for granted in [UUID, &git] {
                    std::fs::create_dir_all(folder.join(granted)).unwrap();
                }
                for closed in [
                    format!("{UUID}.given"),
                    format!("{UUID}.curl"),
                    format!("{git}.lock"),
                    "cache-2".to_owned(),
                    "5e36a728-1197-4cbf-8ace-8bb5c52ce44f".to_owned(),
                    "5E36A729-1111-4cbf-8ace-8bb5c52ce44f".to_owned(),
                ] {
                    std::fs::write(folder.join(closed), "").unwrap();
                }
                assert_eq!(no_neighbour_is_open(&files), Ok(Ok(())));

                for neighbour in [
                    "5e36a729-0000-4cbf-8ace-8bb5c52ce44f",
                    "5e36a729-1197-4cbf-8ace-8bb5c52ce44",
                    "5e36a729",
                    "c7e25f08-0000-4e6a-8d04-2fa96b7c10e5.git",
                    OTHER_UUID,
                ] {
                    let entry = folder.join(neighbour);
                    std::fs::create_dir(&entry).unwrap();

                    let why = no_neighbour_is_open(&files).unwrap().unwrap_err();

                    assert!(why.contains(text(&folder)), "{why}");
                    let start = &neighbour[..8];
                    assert!(!why.contains(start), "{why}");
                    std::fs::remove_dir(&entry).unwrap();
                }
                assert_eq!(no_neighbour_is_open(&files), Ok(Ok(())));
            }

            #[test]
            fn a_folder_that_does_not_exist_yet_stops_no_start() {
                let dir = tempfile::tempdir().unwrap();
                let files = on_the_way(&dir.path().join("shut/sessions"), &[UUID]);

                assert_eq!(no_neighbour_is_open(&files), Ok(Ok(())));
            }

            #[test]
            fn a_folder_that_cannot_be_listed_stops_the_start_and_is_named() {
                let dir = tempfile::tempdir().unwrap();
                let folder = dir.path().join("shut/sessions");
                std::fs::create_dir_all(dir.path().join("shut")).unwrap();
                std::fs::write(&folder, "").unwrap();

                let why = no_neighbour_is_open(&on_the_way(&folder, &[UUID])).unwrap_err();

                assert!(why.contains(text(&folder)), "{why}");
            }

            fn held(refused: &SessionError, why: &str) -> bool {
                matches!(refused, SessionError::Sandbox(said) if said.starts_with(LISTING_REASON) && said.contains(why))
            }

            #[test]
            fn a_mac_holds_a_start_whose_folders_it_cannot_list_and_refuses_one_beside_a_neighbour()
            {
                let dir = tempfile::tempdir().unwrap();
                let folder = dir.path().join("shut/sessions");
                std::fs::create_dir_all(dir.path().join("shut")).unwrap();
                std::fs::write(&folder, "").unwrap();
                let walk = crate::sessions::Walk::within(std::time::Duration::from_secs(20));
                let starts = |walk: Option<&crate::sessions::Walk>| {
                    closed_with_no_open_neighbour(on_the_way(&folder, &[UUID]), walk)
                };

                for walk in [None, Some(&walk)] {
                    let refused = starts(walk).unwrap_err();
                    assert!(held(&refused, text(&folder)), "{refused}");
                }

                std::fs::remove_file(&folder).unwrap();
                std::fs::create_dir(&folder).unwrap();
                for walk in [None, Some(&walk)] {
                    assert!(starts(walk).is_ok());
                }

                std::fs::create_dir(folder.join(&UUID[..8])).unwrap();
                for walk in [None, Some(&walk)] {
                    let refused = starts(walk).unwrap_err();
                    assert!(matches!(refused, SessionError::Refused(_)), "{refused}");
                }
            }

            #[test]
            fn a_mac_holds_a_start_whose_folders_are_not_listed_in_time() {
                let dir = tempfile::tempdir().unwrap();
                let files = on_the_way(&dir.path().join("shut/sessions"), &[UUID]);
                let walk = crate::sessions::Walk::within(std::time::Duration::from_millis(50));
                let _other = walk.hold();

                let refused = closed_with_no_open_neighbour(files, Some(&walk)).unwrap_err();

                assert!(held(&refused, "were not listed in"), "{refused}");
            }

            #[test]
            fn a_build_on_a_mac_does_not_start_beside_an_open_neighbour() {
                let machinery = named_by_uuids();
                let name = text(Path::new(machinery.worktree.file_name().unwrap())).to_owned();
                let neighbour = format!("{}-0000-4000-8000-000000000000", &name[..8]);
                let project = machinery.worktree.parent().unwrap();
                let (reach, given) = (machinery.reach(), machinery.given());
                let starts = || build_files(&machinery.places(&reach, &given));
                assert!(starts().is_ok());

                std::fs::create_dir(project.join(neighbour)).unwrap();

                let refused = starts().err().map(|why| why.to_string());
                assert_eq!(refused.is_some(), !cfg!(target_os = "linux"), "{refused:?}");
                assert!(refused.iter().all(|why| why.contains(text(project))));
            }

            #[test]
            fn a_program_under_dot_codex_opens_nothing_beside_it() {
                let codex = "/h/.codex";
                let files = ruled(
                    &["/h/.codex/packages/standalone"],
                    &[codex, "/h/.codex/auth.json"],
                );

                assert!(!files.contains_key(codex));
                for name in [
                    "auth.json",
                    "config.toml",
                    "sessions/x",
                    "pack",
                    "packages/other",
                    "packages/standalone-2",
                    "made-later",
                ] {
                    assert!(closed(&files, &Path::new(codex).join(name)), "{name}");
                }
                let program = Path::new(codex).join("packages/standalone/codex");
                assert!(!closed(&files, &program));
            }

            #[test]
            fn names_that_share_a_start_are_each_kept() {
                splits(
                    &["cache", "clones", "codex-home", "git-askpass", "gh"],
                    &[
                        "c",
                        "ca",
                        "caches",
                        "cl",
                        "clone",
                        "co",
                        "codex",
                        "codex-homes",
                        "g",
                        "gi",
                        "git",
                        "ghost",
                        "accounts",
                        "secrets.json",
                        "store",
                    ],
                );
                splits(
                    &["a-b", "a.b", "a^b", "a!b", "a,b"],
                    &["a", "a+b", "ab", "a-", "a-bc"],
                );
            }

            #[test]
            fn a_dash_among_the_letters_that_follow_is_a_dash_and_not_a_range() {
                splits(
                    &["a+b", "a-b", "a0b"],
                    &["a,b", "a.b", "a", "a1b", "a*b", "a-", "a-0"],
                );
                splits(&["w-1", "wa", "w0"], &["w5", "w9", "wA", "w_", "w.1", "w"]);
            }

            #[test]
            fn a_granted_name_that_starts_another_is_kept_with_all_that_is_in_it() {
                splits(
                    &["w", "w1", "w12"],
                    &["w2", "w11", "w123", "v", "w1.given", "w-"],
                );
                let files = beside(&["w", "w1"]);
                for inside in ["w/2", "w/1/2", "w/w2", "w1/2"] {
                    let path = Path::new(FOUNDRY).join(inside);
                    assert!(!closed(&files, &path), "{inside} is closed");
                }
            }

            #[test]
            fn a_name_that_starts_with_a_dot_closes_the_other_ones_and_not_the_folder() {
                splits(&[".a"], &["a", ".b", ".ab", "..a", "...", ".a.a"]);
                splits(&["..a"], &["a", ".a", "..b", "..ab", "..."]);
                splits(&["...", ".a"], &["....", "..a", ".b", "a"]);
                for granted in [".a", "..a", "..."] {
                    for named in beside(&[granted]).keys().filter(|path| *path != ":root") {
                        assert!(
                            !named.split('/').any(|name| [".", ".."].contains(&name)),
                            "{named}"
                        );
                    }
                }
            }

            #[test]
            fn each_folder_on_the_way_to_a_grant_closes_what_is_beside_it() {
                let files = beside(&["worktrees/p/w1", "clones/c.git/objects", "cache"]);

                for open in [
                    "worktrees",
                    "worktrees/p",
                    "worktrees/p/w1/src/main.rs",
                    "clones/c.git",
                    "clones/c.git/objects/ab/cd",
                    "cache/x",
                ] {
                    let path = Path::new(FOUNDRY).join(open);
                    assert!(!closed(&files, &path), "{open} is closed");
                }
                for other in [
                    "secrets.json",
                    "accounts/key",
                    "worktrees/q",
                    "worktrees/p/w12",
                    "worktrees/p/w",
                    "worktrees/pp/w1",
                    "clones/other.git",
                    "clones/c.git/config",
                    "clones/c.git.bak",
                    "caches",
                ] {
                    assert!(shut(&files, other), "{other} is open");
                }
            }

            #[test]
            fn a_grant_inside_a_grant_closes_nothing_of_the_outer_one() {
                let files = beside(&["clone", "clone/hooks", "clone/refs/replace"]);

                for open in ["clone/config", "clone/refs/heads/x", "clone/hooks/y"] {
                    let path = Path::new(FOUNDRY).join(open);
                    assert!(!closed(&files, &path), "{open} is closed");
                }
            }

            #[test]
            fn a_denied_folder_inside_another_is_closed_beside_its_own_grant() {
                let files = ruled(
                    &["/f/accounts/key/check", "/f/w1"],
                    &["/f", "/f/accounts", "/f/secrets.json", "/elsewhere"],
                );

                assert!(!files.contains_key("/f/accounts"));
                assert!(!closed(&files, Path::new("/f/accounts/key/check/x")));
                for other in ["accounts/one", "accounts/key/auth.json", "secrets.json"] {
                    assert!(shut(&files, other), "{other} is open");
                }
                assert_eq!(files["/f/secrets.json"], "deny");
                assert_eq!(files["/elsewhere"], "deny");
            }

            #[test]
            fn a_profile_with_no_grant_inside_a_denied_folder_is_left_as_it_is() {
                let named = Files::from([
                    (":root".to_owned(), "read"),
                    ("/h/.ssh".to_owned(), "deny"),
                    ("/h/a[b".to_owned(), "deny"),
                    ("/h/.sshd".to_owned(), "read"),
                    ("/work*".to_owned(), "write"),
                ]);

                assert_eq!(closed_beside_the_granted(named.clone()).unwrap(), named);
            }

            #[test]
            fn a_name_that_a_pattern_cannot_hold_stops_the_start_and_says_which() {
                for letter in ['*', '?', '[', ']', '{', '}', '\\', 'é', '\n'] {
                    let odd = format!("w{letter}1");
                    for (shut, granted) in [
                        (FOUNDRY.to_owned(), format!("{FOUNDRY}/{odd}")),
                        (FOUNDRY.to_owned(), format!("{FOUNDRY}/{odd}/tree")),
                        (FOUNDRY.to_owned(), format!("{FOUNDRY}/worktrees/{odd}")),
                    ] {
                        let named = Files::from([(shut, "deny"), (granted.clone(), "write")]);
                        let why = closed_beside_the_granted(named).unwrap_err();

                        assert!(why.contains(&format!("{odd:?}")), "{granted}: {why}");
                        assert!(why.contains("cannot close what is beside it"), "{why}");
                    }
                }
                for letter in ['*', '?', '[', ']', '{', '}', '\\'] {
                    let shut = format!("/f{letter}");
                    let granted = format!("{shut}/w1");
                    let named = Files::from([(shut.clone(), "deny"), (granted, "write")]);

                    let why = closed_beside_the_granted(named).unwrap_err();

                    assert!(why.contains(&format!("{shut:?}")), "{why}");
                }
                let named = Files::from([("/é f".to_owned(), "deny"), ("/é f/w 1".into(), "read")]);
                let files = closed_beside_the_granted(named).unwrap();
                assert!(closed(&files, Path::new("/é f/w 2")));
                assert!(!closed(&files, Path::new("/é f/w 1/x")));
            }

            #[test]
            fn a_builds_own_folders_stay_open_and_the_rest_of_foundrys_closed() {
                let machinery = machinery();
                let named = machinery.named();
                let files = closed_beside_the_granted(named.clone()).unwrap();

                for (path, access) in &named {
                    if *access != "deny" {
                        assert_eq!(files[path], *access);
                        assert!(!closed(&files, &Path::new(path).join("x")), "{path}");
                    }
                }
                let data = &machinery.data;
                assert!(!files.contains_key(text(data)));
                for way in [
                    data.clone(),
                    data.join("worktrees"),
                    data.join("worktrees/p"),
                ] {
                    assert!(!closed(&files, &way), "{} is closed", way.display());
                }
                let mut session = machinery.folder.file_name().unwrap().to_owned();
                session.push("2");
                for shut in [
                    "secrets.json".into(),
                    "accounts/one/auth.json".into(),
                    "made-later".into(),
                    "SECRETS.JSON".into(),
                    "worktrees/p/w12/file".into(),
                    "worktrees/q".into(),
                    "clones/other.git".into(),
                    "sessions/other/messages".into(),
                    Path::new("sessions").join(session),
                ] {
                    let path: PathBuf = data.join::<PathBuf>(shut);
                    assert!(closed(&files, &path), "{} is open", path.display());
                }
                assert!(closed(&files, &machinery.given()));
            }

            #[test]
            fn the_check_writes_the_files_a_build_gets() {
                let machinery = machinery();
                let home = machinery.data.join("codex-home");
                std::fs::create_dir_all(&home).unwrap();
                let program = machinery.program.join("codex");
                std::fs::write(&program, "").unwrap();
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
                let codex = vec![text(&program).to_owned()];
                let sources = || BuildSources {
                    user_home: Some(machinery.home.clone()),
                    ..BuildSources::default()
                };
                let files = |profile: String| {
                    let profile = machinery.without_other_tests(profile.parse().unwrap());
                    profile["permissions"][BUILD_PERMISSIONS]["filesystem"].clone()
                };

                let check = build_check(&codex, &home, &sources()).unwrap();
                let shown = home.join("foundry-build-check.config.toml");
                let runs = files(std::fs::read_to_string(shown).unwrap());
                drop(check);

                let gets = files(build_profile(&codex, &home, sources()).unwrap());
                assert_eq!(runs, gets);
                let named = text(&machinery.data);
                assert!(runs.get(named).is_none());
                let patterns = runs.as_table().unwrap().keys();
                let patterns = patterns.filter(|path| path.contains("[!")).count();
                assert_eq!(patterns > 0, !cfg!(target_os = "linux"));
            }
        }

        struct Disk {
            _dir: tempfile::TempDir,
            root: PathBuf,
        }

        impl Disk {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path().canonicalize().unwrap();
                let disk = Self { _dir: dir, root };
                for file in [
                    "shut/file",
                    "home/secret",
                    "home/open/file",
                    "home/a[b",
                    "elsewhere/kept",
                    "dotfiles/secret",
                    "dotfiles/other",
                    "vault/other",
                ] {
                    disk.file(file);
                }
                for (link, target) in [
                    ("home/link", "secret"),
                    ("home/linked", "../elsewhere"),
                    ("home/leads", "../dotfiles/secret"),
                    ("home/later", "../dotfiles/hop"),
                    ("dotfiles/hop", "../vault/absent"),
                ] {
                    std::os::unix::fs::symlink(target, disk.root.join(link)).unwrap();
                }
                disk
            }

            fn file(&self, name: &str) {
                let path = self.root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }

            fn named(&self, name: &str) -> String {
                text(&self.root.join(name)).to_owned()
            }

            fn listed(&self) -> Files {
                let mut files = Files::from([(":root".to_owned(), "read")]);
                for denied in [
                    "home/linked/absent",
                    "shut",
                    "shut/file",
                    "home/secret",
                    "home/leads",
                    "home/later",
                ] {
                    files.insert(self.named(denied), "deny");
                }
                files.insert(self.named("shut/work"), "write");
                around_the_denied(files).unwrap()
            }
        }

        #[test]
        fn a_linux_build_reads_each_entry_beside_a_denied_path_and_no_folder_that_holds_one() {
            let disk = Disk::new();
            let files = disk.listed();
            let at = |name: &str| files.get(&disk.named(name)).copied();

            assert_eq!(files.get(":root"), None);
            assert_eq!(files[":minimal"], "read");
            for open in [
                "home/open",
                "elsewhere/kept",
                "dotfiles/other",
                "vault/other",
            ] {
                assert_eq!(at(open), Some("read"), "{open}");
            }
            for denied in ["shut/file", "home/secret", "home/leads", "home/later"] {
                assert_eq!(at(denied), Some("deny"), "{denied}");
            }
            assert_eq!(at("shut/work"), Some("write"));
            for unnamed in [
                "",
                "shut",
                "home",
                "home/link",
                "home/linked",
                "home/a[b",
                "elsewhere",
                "dotfiles",
                "dotfiles/secret",
                "dotfiles/hop",
                "vault",
            ] {
                let path = disk.root.join(unnamed);
                let path = text(&path).trim_end_matches('/');
                assert_eq!(files.get(path), None, "{unnamed}");
            }
            for system in ["/proc", "/dev"] {
                assert!(!files.keys().any(|path| path.starts_with(system)));
            }
        }

        #[test]
        fn each_start_lists_the_folders_anew() {
            let disk = Disk::new();
            assert!(disk.listed().contains_key(&disk.named("home/open")));

            disk.file("home/new/file");
            std::os::unix::fs::symlink("secret", disk.root.join("home/new-link")).unwrap();
            std::fs::remove_dir_all(disk.root.join("home/open")).unwrap();
            let files = disk.listed();

            assert_eq!(files.get(&disk.named("home/new")), Some(&"read"));
            assert_eq!(files.get(&disk.named("home/new-link")), None);
            assert_eq!(files.get(&disk.named("home/open")), None);
        }

        #[test]
        fn a_denied_link_that_leads_round_in_a_ring_is_refused() {
            let disk = Disk::new();
            for (link, target) in [("ring", "gnir"), ("gnir", "ring")] {
                std::os::unix::fs::symlink(target, disk.root.join(link)).unwrap();
            }
            assert_eq!(
                opened::with_links_followed(&disk.root.join("ring")).unwrap(),
                BTreeSet::from([disk.root.join("ring"), disk.root.join("gnir")])
            );
            for at in 0..=crate::link_walk::MOST_LINKS {
                let (link, target) = (format!("chain{at}"), format!("chain{}", at + 1));
                std::os::unix::fs::symlink(target, disk.root.join(link)).unwrap();
            }

            let refused = opened::with_links_followed(&disk.root.join("chain0")).unwrap_err();

            assert!(refused.contains("more than 40 links"), "{refused}");
        }

        #[test]
        fn the_check_runs_the_profile_a_build_gets_and_leaves_nothing_of_it() {
            let machinery = machinery();
            let home = machinery.data.join("codex-home");
            std::fs::create_dir_all(&home).unwrap();
            let program = machinery.program.join("codex");
            std::fs::write(&program, "").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let codex = vec![text(&program).to_owned()];
            let profile = home.join("foundry-build-check.config.toml");
            let sources = BuildSources {
                user_home: Some(machinery.home.clone()),
                ..BuildSources::default()
            };

            let check = build_check(&codex, &home, &sources).unwrap();

            let place = home.join("build-check");
            let at = check.command.get_current_dir().unwrap().to_path_buf();
            let folder = at.parent().unwrap().to_path_buf();
            assert_eq!(folder.parent(), Some(place.join("m").as_path()));
            let messages = folder.join("messages");
            let args: Vec<_> = check.command.get_args().collect();
            assert_eq!(
                args,
                [
                    "sandbox",
                    "-P",
                    "foundry-build",
                    "-p",
                    "foundry-build-check",
                    "-C",
                    text(&messages),
                    "--",
                    "true",
                ]
            );
            assert_eq!(check.command.get_current_dir(), Some(messages.as_path()));
            let shown: toml::Table = std::fs::read_to_string(&profile).unwrap().parse().unwrap();
            let files = shown["permissions"]["foundry-build"]["filesystem"]
                .as_table()
                .unwrap();
            let only = |folder: &Path| {
                let mut entries = std::fs::read_dir(folder).unwrap();
                let entry = entries.next().unwrap().unwrap().path();
                assert!(entries.next().is_none(), "{}", folder.display());
                entry
            };
            let is_a_uuid = |path: &Path| {
                let name = path.file_name().unwrap().to_str().unwrap();
                name.len() == 36 && uuid::Uuid::try_parse(name).is_ok()
            };
            let clone = only(&place.join("c"));
            let project = only(&place.join("w"));
            let worktree = only(&project);
            assert_eq!(clone.extension(), Some("git".as_ref()));
            assert_eq!(clone.file_stem(), project.file_name());
            for named in [
                &project,
                &worktree,
                &folder,
                &only(&clone.join("worktrees")),
            ] {
                assert!(is_a_uuid(named), "{}", named.display());
            }
            assert_eq!(files[text(&worktree)].as_str(), Some("write"));
            assert_eq!(
                files[text(&machinery.data.join("secrets.json"))].as_str(),
                Some("deny")
            );
            assert_eq!(files.contains_key(":root"), !cfg!(target_os = "linux"));
            assert!(is_a_builds(&profile));
            let short = claude::short_tmp(&folder);
            assert!(short.iter().all(|short| short.is_symlink()));
            drop(check);
            assert!(!profile.exists());
            assert!(!folder.exists());
            assert!(short.iter().all(|short| !short.is_symlink()));
            assert!(build_check(&codex, &home, &sources).is_ok());
            assert_eq!(only(&place.join("c")), clone);
            assert_eq!(only(&place.join("w")), project);
            assert_eq!(only(&project), worktree);
        }

        #[test]
        fn a_check_removes_what_an_interrupted_one_left() {
            let machinery = machinery();
            let home = machinery.data.join("codex-home");
            let left = home.join("build-check/m").join(format!(
                "left-{}-{}",
                machinery.folder.file_name().unwrap().to_str().unwrap(),
                "x".repeat(80)
            ));
            std::fs::create_dir_all(left.join(claude::TMP)).unwrap();
            let short = claude::short_tmp(&left);
            assert_eq!(short.is_some(), cfg!(target_os = "linux"));
            if let Some(short) = &short {
                claude::make_short_tmp(short, &left.join(claude::TMP)).unwrap();
            }
            let program = machinery.program.join("codex");
            std::fs::write(&program, "").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sources = BuildSources {
                user_home: Some(machinery.home.clone()),
                ..BuildSources::default()
            };

            let check = build_check(&[text(&program).to_owned()], &home, &sources).unwrap();

            assert!(!left.exists());
            assert!(short.iter().all(|short| !short.is_symlink()));
            assert!(check.command.get_current_dir().unwrap().is_dir());
        }

        #[test]
        fn a_check_with_no_codex_says_so() {
            let home = tempfile::tempdir().unwrap();

            let refused = build_check(
                &["no-such-codex".to_owned()],
                home.path(),
                &BuildSources::default(),
            );

            assert_eq!(
                refused.err().as_deref(),
                Some("no-such-codex is not a program on this machine")
            );
        }
    }

    mod seat {
        use super::*;

        #[test]
        fn its_profile_is_told_from_a_persons() {
            let home = tempfile::tempdir().unwrap();
            let path = |name: &str| home.path().join(name);
            seat(None).write(&path("seat")).unwrap();
            Profile {
                bounds: Bounds::Person { lessons: None },
                ..seat(None)
            }
            .write(&path("person"))
            .unwrap();

            assert!(is_a_seats(&path("seat")));
            assert!(!is_a_seats(&path("person")));
            assert!(!is_a_seats(&path("gone")));
        }

        const SEAT: &str = include_str!("../../tests/fixtures/codex/seat.config.toml");
        const SESSION: &str = "/data/sessions/one";
        const MESSAGES: &str = "/data/sessions/one/messages";
        const PROGRAM: &str = "/usr/lib/node_modules/@openai";
        const DENY_REQUEST: &str = r#"cat >/dev/null; printf '%s' '{"hookSpecificOutput":{"decision":{"behavior":"deny","message":"A seat has no approvals."},"hookEventName":"PermissionRequest"}}'"#;
        const REFUSE_PATCH: &str = r#"cat >/dev/null; printf '%s' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"A seat changes no files."}}'"#;

        fn seat(key: Option<&Key>) -> Profile<'_> {
            Profile {
                worktree: WORKTREE,
                curl_config: Path::new(CURL),
                effort: Some("high"),
                bounds: Bounds::Seat {
                    messages: MESSAGES,
                    program: PROGRAM,
                },
                key,
            }
        }

        pub(super) fn parsed(profile: &Profile<'_>) -> toml::Table {
            profile.text().unwrap().parse().unwrap()
        }

        #[test]
        fn it_grants_no_credential_no_secret_of_foundrys_and_no_account_folder() {
            let (home, data) = (Path::new("/home/me"), "/data");
            let account = home.join(".codex-accounts/key");
            let mut shut = claude::credential_paths(home, std::slice::from_ref(&account));
            shut.extend([home.join(".codex"), account, home.to_path_buf()]);
            shut.extend(claude::foundry_secrets().into_iter().map(|pattern| {
                let (folder, _) = pattern.split_once('*').unwrap_or((&pattern, ""));
                PathBuf::from(format!("{data}{folder}"))
            }));

            let profile = parsed(&seat(None));
            let files = profile["permissions"][SEAT_PERMISSIONS]["filesystem"]
                .as_table()
                .unwrap();

            assert_eq!(files[":root"].as_str(), Some("deny"));
            let granted: Vec<&str> = files
                .iter()
                .filter(|(path, access)| path.starts_with('/') && access.as_str() != Some("deny"))
                .map(|(path, _)| path.as_str())
                .collect();
            assert_eq!(granted.len(), 3, "{granted:?}");
            for path in &shut {
                for granted in &granted {
                    assert!(
                        !path.starts_with(granted),
                        "{granted} opens {}",
                        path.display()
                    );
                }
            }
        }

        pub(super) fn filled(table: toml::Table) -> toml::Table {
            table
                .into_iter()
                .map(|(name, value)| (name, filled_value(value)))
                .collect()
        }

        pub(super) fn filled_value(value: Value) -> Value {
            match value {
                Value::Table(table) => Value::Table(filled(table)),
                Value::Array(entries) => {
                    Value::Array(entries.into_iter().map(filled_value).collect())
                }
                Value::String(text) => Value::String(
                    text.replace("@POST_HOOK@", &claude::post_command(Path::new(CURL)))
                        .replace(
                            "@CHECK_HOOK@",
                            &claude::codex_check_command(Path::new(CURL)),
                        )
                        .replace("@DENY_REQUEST@", DENY_REQUEST)
                        .replace("@REFUSE_PATCH@", REFUSE_PATCH),
                ),
                other => other,
            }
        }

        fn fixture(base_url: &str) -> toml::Table {
            let mut table = filled(
                SEAT.replace("@EFFORT@", "high")
                    .replace("@WORKTREE@", WORKTREE)
                    .replace("@SESSION@", SESSION)
                    .replace("@CODEX_PROGRAM@", PROGRAM)
                    .replace("@BASE_URL@", base_url)
                    .parse()
                    .unwrap(),
            );
            table["hooks"]["Interrupt"][0]["hooks"][0]["command"] = one_try(Path::new(CURL)).into();
            table
        }

        #[test]
        fn the_profile_that_ships_is_the_one_the_contract_runs() {
            for (url, wanted) in [
                (None, "https://api.openai.com/v1"),
                (Some("https://own.example/v1"), "https://own.example/v1"),
            ] {
                assert_eq!(parsed(&seat(Some(&key(url)))), fixture(wanted));
            }
        }

        #[test]
        fn it_reads_four_places_and_nothing_else_and_trusts_only_its_messages() {
            let key = key(None);
            let profile = parsed(&seat(Some(&key)));

            let files = profile["permissions"]["foundry-seat"]["filesystem"]
                .as_table()
                .unwrap();
            let read: Vec<&str> = files
                .iter()
                .filter(|(_, access)| access.as_str() == Some("read"))
                .map(|(place, _)| place.as_str())
                .collect();
            assert_eq!(read, [MESSAGES, PROGRAM, WORKTREE, ":minimal"]);
            assert_eq!(files.len(), 5);
            assert_eq!(files[":root"].as_str(), Some("deny"));
            let trusted = profile["projects"].as_table().unwrap();
            assert_eq!(trusted.keys().collect::<Vec<_>>(), [MESSAGES]);
            assert!(!profile.contains_key("mcp_servers"));
            assert!(!profile.contains_key("sandbox_mode"));
        }

        #[test]
        fn it_never_holds_the_key() {
            let key = key(None);
            let text = seat(Some(&key)).text().unwrap();

            assert!(!text.contains(SECRET));
        }

        #[test]
        fn the_program_folder_holds_every_part_of_the_npm_package() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (bin, alone) = (root.join("bin"), root.join("alone"));
            let script = root.join("lib/node_modules/@openai/codex/bin/codex.js");
            for folder in [&bin, &alone, &script.parent().unwrap().to_path_buf()] {
                std::fs::create_dir_all(folder).unwrap();
            }
            for program in [&script, &alone.join("codex")] {
                std::fs::write(program, "").unwrap();
                std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            std::os::unix::fs::symlink(&script, bin.join("codex")).unwrap();
            let on = |folder: &Path| program_folder(&command(), Some(folder.as_os_str()));

            assert_eq!(on(&bin), Some(root.join("lib/node_modules/@openai")));
            assert_eq!(on(&alone), Some(alone.clone()));
            assert_eq!(on(&root), None);
            assert_eq!(program_folder(&[], Some(bin.as_os_str())), None);
        }
    }

    mod profile {
        use super::*;

        fn settings<'a>(key: Option<&'a Key>, lessons: Option<&'a str>) -> Profile<'a> {
            Profile {
                worktree: WORKTREE,
                curl_config: Path::new(CURL),
                effort: Some("high"),
                bounds: Bounds::Person { lessons },
                key,
            }
        }

        fn wanted(base_url: &str) -> toml::Table {
            let mut table: toml::Table = FIXTURE
                .replace("@EFFORT@", "high")
                .replace("@WORKTREE@", WORKTREE)
                .replace("@BASE_URL@", base_url)
                .parse()
                .unwrap();
            let hooks = table["hooks"].as_table_mut().unwrap();
            for (event, entries) in hooks {
                let command = &mut entries[0]["hooks"][0]["command"];
                assert_eq!(command.as_str(), Some("@POST_HOOK@"));
                *command = if event == "Interrupt" {
                    one_try(Path::new(CURL)).into()
                } else {
                    claude::post_command(Path::new(CURL)).into()
                };
            }
            table
        }

        fn parsed(profile: &Profile<'_>) -> toml::Table {
            profile.text().unwrap().parse().unwrap()
        }

        #[test]
        fn a_key_and_an_endpoint_are_the_fixture_with_their_url() {
            for (url, wanted_url) in [
                (None, "https://api.openai.com/v1"),
                (Some("https://own.example/v1"), "https://own.example/v1"),
            ] {
                let key = key(url);

                assert_eq!(parsed(&settings(Some(&key), None)), wanted(wanted_url));
            }
        }

        #[test]
        fn a_subscription_names_no_provider_and_no_filter() {
            let mut wanted = wanted("");
            for name in [
                "model_provider",
                "model_providers",
                "shell_environment_policy",
            ] {
                wanted.remove(name).unwrap();
            }

            assert_eq!(parsed(&settings(None, None)), wanted);
        }

        mod a_plan_that_pays_for_factory_work {
            use super::*;

            fn on_a_plan(bounds: Bounds<'_>) -> toml::Table {
                parsed(&Profile {
                    bounds,
                    ..settings(None, None)
                })
            }

            #[test]
            fn a_seat_and_a_build_make_one_attempt_on_the_sign_in() {
                let files = Files::new();
                let seat = Bounds::Seat {
                    messages: "/data/s/messages",
                    program: "/usr/lib/codex",
                };
                let build = Bounds::Build {
                    messages: "/data/s/messages",
                    lessons: None,
                    files: &files,
                    hosts: &[],
                };
                for bounds in [seat, build] {
                    let profile = on_a_plan(bounds);

                    assert_eq!(profile["model_provider"].as_str(), Some("foundry"));
                    let provider = toml::toml! {
                        [foundry]
                        name = "OpenAI"
                        requires_openai_auth = true
                        request_max_retries = 0
                        stream_max_retries = 0
                    };
                    assert_eq!(profile["model_providers"], toml::Value::Table(provider));
                    assert!(!profile.contains_key("shell_environment_policy"));
                }
            }

            #[test]
            fn a_persons_session_keeps_codexs_own_provider() {
                let profile = on_a_plan(Bounds::Person { lessons: None });

                assert!(!profile.contains_key("model_provider"));
                assert!(!profile.contains_key("model_providers"));
            }
        }

        #[test]
        fn the_lessons_are_the_whole_of_the_instructions() {
            let lessons = "Before a skill:\nread \"its\" \\ lessons.";
            let mut wanted = wanted("https://api.openai.com/v1");
            wanted.insert("developer_instructions".into(), lessons.into());
            let key = key(None);

            assert_eq!(parsed(&settings(Some(&key), Some(lessons))), wanted);
        }

        #[test]
        fn a_session_with_no_effort_leaves_it_to_codex() {
            let profile = Profile {
                effort: None,
                ..settings(None, None)
            };

            assert!(!parsed(&profile).contains_key("model_reasoning_effort"));
        }

        #[test]
        fn the_text_never_holds_the_key() {
            let key = key(Some("https://own.example/v1"));

            let text = settings(Some(&key), Some("lessons")).text().unwrap();

            assert!(text.contains("FOUNDRY_PROVIDER_KEY"));
            assert!(!text.contains(SECRET));
            assert!(!text.contains("ignore_default_excludes"));
        }

        #[test]
        fn a_worktree_with_quotes_and_dots_is_one_project() {
            let odd = "/work/a.b/\"c\" 'd'";
            let profile = Profile {
                worktree: odd,
                ..settings(None, None)
            };

            let table = parsed(&profile);

            let projects = table["projects"].as_table().unwrap();
            assert_eq!(projects.keys().collect::<Vec<_>>(), [odd]);
        }

        #[test]
        fn a_profile_that_cannot_be_written_whole_is_not_left_behind() {
            let home = tempfile::tempdir().unwrap();
            let path = profile_path(home.path(), SessionId::random());
            std::fs::write(&path, "model_reasoning_effort = ").unwrap();

            let refused = settings(None, None).write(&path);

            assert!(refused.unwrap_err().to_string().contains("config.toml"));
            assert!(!path.exists());
        }

        #[test]
        fn it_is_written_private_and_its_effort_is_read_back() {
            let home = tempfile::tempdir().unwrap();
            let path = profile_path(home.path(), SessionId::random());

            settings(None, None).write(&path).unwrap();

            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            assert_eq!(effort_of(&path).as_deref(), Some("high"));
            assert_eq!(effort_of(&home.path().join("gone")), None);
        }

        #[test]
        fn a_sweep_removes_the_profiles_of_no_kept_session_and_nothing_else() {
            let accounts = tempfile::tempdir().unwrap();
            let home = accounts.path().join("one");
            std::fs::create_dir(&home).unwrap();
            std::fs::write(accounts.path().join("a file"), "").unwrap();
            let kept = SessionId::random();
            let gone = profile_path(&home, SessionId::random());
            let left = [
                profile_path(&home, kept),
                home.join("config.toml"),
                home.join("foundry-mine.config.toml"),
                home.join(format!("{}.config.toml", SessionId::random())),
            ];
            for path in left.iter().chain([&gone]) {
                std::fs::write(path, "").unwrap();
            }

            sweep(accounts.path(), &HashSet::from([kept]));

            assert!(!gone.exists());
            for path in left {
                assert!(path.exists(), "{} is gone", path.display());
            }
            sweep(&accounts.path().join("none"), &HashSet::new());
        }

        #[test]
        fn its_name_is_the_sessions_own() {
            let id = SessionId::random();

            assert_eq!(
                profile_path(Path::new("/accounts/one"), id),
                Path::new("/accounts/one").join(format!("foundry-{id}.config.toml"))
            );
        }
    }

    mod unasked {
        use super::*;

        fn on_each_account(check: impl Fn(Option<Key>)) {
            check(None);
            check(Some(key(None)));
            check(Some(key(Some("https://own.example/v1"))));
        }

        fn table(bounds: Bounds<'_>, key: Option<&Key>) -> toml::Table {
            let profile = Profile {
                worktree: WORKTREE,
                curl_config: Path::new(CURL),
                effort: None,
                bounds,
                key,
            };
            profile.text().unwrap().parse().unwrap()
        }

        #[test]
        fn a_persons_profile_never_asks_and_has_no_sandbox() {
            on_each_account(|key| {
                let table = table(Bounds::Person { lessons: None }, key.as_ref());

                assert_eq!(table["approval_policy"].as_str(), Some("never"));
                assert_eq!(table["sandbox_mode"].as_str(), Some("danger-full-access"));
                assert!(!table.contains_key(PERMISSIONS));
            });
        }

        #[test]
        fn a_seats_profile_keeps_its_permissions_and_names_no_sandbox_mode() {
            on_each_account(|key| {
                let seat = Bounds::Seat {
                    messages: "/data/sessions/one/messages",
                    program: "/usr/lib/codex",
                };
                let table = table(seat, key.as_ref());

                assert_eq!(table["default_permissions"].as_str(), Some("foundry-seat"));
                assert_eq!(table["approval_policy"].as_str(), Some("never"));
                assert!(!table.contains_key("sandbox_mode"));
            });
        }

        #[test]
        fn a_seats_profile_turns_off_endless_connection_retries_and_a_persons_does_not() {
            on_each_account(|key| {
                let seat = Bounds::Seat {
                    messages: "/data/sessions/one/messages",
                    program: "/usr/lib/codex",
                };
                let seat = table(seat, key.as_ref());
                let person = table(Bounds::Person { lessons: None }, key.as_ref());

                let off = toml::toml! { unbounded_connection_retries = false };
                assert_eq!(seat["features"], toml::Value::Table(off));
                assert!(!person.contains_key("features"));
            });
        }

        #[test]
        fn the_arguments_name_no_sandbox_and_no_bypass_of_it() {
            on_each_account(|key| {
                for conversation in [None, Some("conv-a")] {
                    let argv = launch(key.clone(), conversation, None).argv(&command());

                    for flag in ["--sandbox", "--dangerously-bypass-approvals-and-sandbox"] {
                        assert!(!argv.iter().any(|arg| arg.starts_with(flag)), "{argv:?}");
                    }
                }
            });
        }
    }

    mod hook_commands {
        use super::*;

        fn run(command: &str) -> (Vec<u8>, bool, Duration) {
            let began = Instant::now();
            let mut child = Command::new("sh")
                .args(["-c", command])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(br#"{"hook_event_name":"Stop"}"#)
                .unwrap();
            let out = child.wait_with_output().unwrap();
            let said = [out.stdout, out.stderr].concat();
            (said, out.status.success(), began.elapsed())
        }

        fn commands(curl: &Path) -> Vec<(String, String)> {
            let profile = Profile {
                worktree: WORKTREE,
                curl_config: curl,
                effort: None,
                bounds: Bounds::Person { lessons: None },
                key: None,
            };
            let table: toml::Table = profile.text().unwrap().parse().unwrap();
            table["hooks"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(event, entries)| {
                    let command = entries[0]["hooks"][0]["command"].as_str().unwrap();
                    (event.clone(), command.to_owned())
                })
                .collect()
        }

        #[test]
        fn each_posts_its_event_and_prints_nothing_of_the_answer() {
            let dir = tempfile::tempdir().unwrap();
            let curl = dir.path().join("a 'quoted' session.curl");
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("url = \"http://{}/\"\n", listener.local_addr().unwrap());
            std::fs::write(&curl, url).unwrap();
            let commands = commands(&curl);
            assert_eq!(commands.len(), 10);
            let posts = commands.len();
            let server = std::thread::spawn(move || {
                (0..posts)
                    .map(|_| {
                        let (mut stream, _) = listener.accept().unwrap();
                        let mut held = Vec::new();
                        while !held.ends_with(b"\"Stop\"}") {
                            let mut some = [0; 1024];
                            let read = stream.read(&mut some).unwrap();
                            assert!(read > 0, "the body was cut");
                            held.extend_from_slice(&some[..read]);
                        }
                        let body = r#"{"decision":"block"}"#;
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                    })
                    .count()
            });

            for (event, command) in &commands {
                let (said, passed, _) = run(command);
                assert!(said.is_empty(), "{event}: {said:?}");
                assert!(passed, "{event}");
            }

            assert_eq!(server.join().unwrap(), posts);
        }

        #[test]
        fn an_interrupt_tries_once_within_the_seconds_codex_allows() {
            let dir = tempfile::tempdir().unwrap();
            let curl = dir.path().join("session.curl");
            let deaf = crate::test_ports::listen();
            let port = deaf.local_addr().unwrap().port();
            std::fs::write(&curl, format!("url = \"http://127.0.0.1:{port}/\"\n")).unwrap();
            let command = one_try(&curl);

            let (said, passed, took) = run(&command);

            assert!(said.is_empty() && passed);
            assert!(took < Duration::from_secs(3), "{took:?}");
            drop(deaf);
            let (said, passed, took) = run(&command);
            assert!(said.is_empty() && passed);
            assert!(took < Duration::from_secs(1), "tried again: {took:?}");
        }
    }
}
