use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use foundry_proto::factory::Provider;
use foundry_proto::ids::SessionId;
use foundry_proto::record::{Session, SessionAccount};
use toml::{Table, Value};

use crate::codex_auth::HOME_VAR;

use super::state::Hook;
use super::{SessionError, claude};

pub(super) const KEY_VAR: &str = "FOUNDRY_PROVIDER_KEY";
const OPENAI_URL: &str = "https://api.openai.com/v1";
const KEY_PROVIDER: &str = "foundry";
const EFFORT: &str = "model_reasoning_effort";
const SHORT_HOOK_SECONDS: i64 = 3;
const PERMISSIONS: &str = "default_permissions";
const SEAT_PERMISSIONS: &str = "foundry-seat";
const SEAT_CHECK: &str = "seat-check";
const SEAT_CHECK_EFFORT: &str = "high";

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

pub(super) struct Launch {
    pub(super) id: SessionId,
    pub(super) model: String,
    pub(super) conversation: Option<String>,
    pub(super) first: Option<String>,
    pub(super) account: Account,
    pub(super) start_in: Option<PathBuf>,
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
        claude::without(&REMOVED, argv)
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
    Person { lessons: Option<&'a str> },
    Seat { messages: &'a str, program: &'a str },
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
        };
        set(
            "projects",
            table([(trusted, table([("trust_level", "trusted".into())]))]),
        );
        set("hooks", self.hooks());
        if let Some(key) = self.key {
            set("model_provider", KEY_PROVIDER.into());
            let base_url = key.base_url.as_deref().unwrap_or(OPENAI_URL);
            let mut provider = Table::new();
            provider.insert("name".into(), "Foundry".into());
            provider.insert("base_url".into(), base_url.into());
            provider.insert("env_key".into(), KEY_VAR.into());
            if let Bounds::Seat { .. } = self.bounds {
                provider.insert("request_max_retries".into(), 0.into());
                provider.insert("stream_max_retries".into(), 0.into());
            }
            set("model_providers", table([(KEY_PROVIDER, provider.into())]));
            let filters = table([(KEY_VAR, "exclude".into())]);
            set("shell_environment_policy", table([("filters", filters)]));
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
        if let Bounds::Seat { .. } = self.bounds {
            for (event, entry) in seat_refusals() {
                let entries = event.name().and_then(|event| hooks.get_mut(event));
                if let Some(Value::Array(entries)) = entries {
                    entries.push(entry);
                }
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

pub(crate) struct SeatCheck {
    pub(crate) command: Command,
    profile: PathBuf,
}

impl Drop for SeatCheck {
    fn drop(&mut self) {
        remove(&self.profile);
    }
}

pub(crate) fn seat_check(codex: &[String], home: &Path) -> Result<SeatCheck, String> {
    let (program, args) = codex.split_first().ok_or("no codex command is set")?;
    let search = std::env::var_os("PATH");
    let folder = program_folder(codex, search.as_deref())
        .ok_or_else(|| format!("{program} is not a program on this machine"))?;
    let place = home.join(SEAT_CHECK);
    let made = |name: &str| {
        let path = place.join(name);
        std::fs::create_dir_all(&path)
            .and_then(|()| path.canonicalize())
            .map_err(|error| format!("cannot make {}: {error}", path.display()))
    };
    let (worktree, messages) = (made("workspace")?, made("messages")?);
    let curl_config = messages.with_file_name("seat.curl");
    let text = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("the path {} is not text", path.display()))
    };
    let key = Key {
        value: String::new(),
        base_url: None,
    };
    let name = format!("foundry-{SEAT_CHECK}");
    let profile = home.join(format!("{name}.config.toml"));
    remove(&profile);
    Profile {
        worktree: &text(&worktree)?,
        curl_config: &curl_config,
        effort: Some(SEAT_CHECK_EFFORT),
        bounds: Bounds::Seat {
            messages: &text(&messages)?,
            program: &text(&folder)?,
        },
        key: Some(&key),
    }
    .write(&profile)
    .map_err(|error| error.to_string())?;
    let mut command = Command::new(program);
    command
        .args(args)
        .args(["sandbox", "-P", SEAT_PERMISSIONS, "-p", &name, "-C"])
        .arg(&messages)
        .args(["--", "true"])
        .env(HOME_VAR, home)
        .current_dir(&messages);
    Ok(SeatCheck { command, profile })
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

        fn parsed(profile: &Profile<'_>) -> toml::Table {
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

        fn filled(table: toml::Table) -> toml::Table {
            table
                .into_iter()
                .map(|(name, value)| (name, filled_value(value)))
                .collect()
        }

        fn filled_value(value: Value) -> Value {
            match value {
                Value::Table(table) => Value::Table(filled(table)),
                Value::Array(entries) => {
                    Value::Array(entries.into_iter().map(filled_value).collect())
                }
                Value::String(text) => Value::String(
                    text.replace("@POST_HOOK@", &claude::post_command(Path::new(CURL)))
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
            let deaf = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
