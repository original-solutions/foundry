use std::collections::HashSet;
use std::path::{Path, PathBuf};

use foundry_proto::ids::SessionId;
use serde_json::{Map, Value, json};

use super::antigravity_shell::AccountShell;
use super::state::Hook;
use super::{SessionError, claude, codex};
use crate::git_auth::GH_TOKEN_VAR;
use crate::workspaces::REVIEW_TOKEN_VAR;

const SSH: &str = "SSH_CONNECTION";
const KEPT: [&str; 2] = ["GEMINI_API_KEY", SSH];
const SETTINGS: &str = "settings.json";
const HOOKS: &str = ".agents/hooks.json";
const LESSONS: &str = "lessons.json";
const PROMPT: &str = "prompt.md";
const PRE_INVOCATION: &str = "PreInvocation";

pub(super) fn kept_from_a_seat() -> Vec<&'static str> {
    codex::REMOVED
        .into_iter()
        .chain(KEPT)
        .chain([GH_TOKEN_VAR, REVIEW_TOKEN_VAR])
        .collect()
}

pub struct Launch {
    pub folder: PathBuf,
    pub model: Option<String>,
    pub conversation: Option<String>,
    pub first: Option<String>,
    pub ssh: bool,
    pub account: Option<AccountShell>,
}

impl Launch {
    pub fn argv(&self, command: &[String]) -> Vec<String> {
        let folder = self.folder.to_string_lossy().into_owned();
        let settings = self.folder.join(SETTINGS).to_string_lossy().into_owned();
        let mut argv = Vec::new();
        match &self.account {
            Some(account) => argv.extend(account.argv()),
            None if self.ssh => argv.push(format!("{SSH}=1")),
            None => {}
        }
        argv.extend_from_slice(command);
        argv.extend(["--dangerously-skip-permissions", "--no-server"].map(String::from));
        let mut pair = |flag: &str, value: Option<String>| {
            argv.extend(value.into_iter().flat_map(|value| [flag.into(), value]));
        };
        pair("--model", self.model.clone());
        pair("--settings", Some(settings));
        pair("--add-dir", Some(folder));
        pair("--conversation", self.conversation.clone());
        pair("-i", self.first.clone());
        let removed: Vec<&str> = codex::REMOVED.into_iter().chain(KEPT).collect();
        claude::without(&removed, argv)
    }
}

pub struct Parts<'a> {
    pub worktree: &'a Path,
    pub foundryd: &'a Path,
    pub curl_config: &'a Path,
    pub prompt: Option<&'a str>,
    pub lessons: Option<&'a str>,
}

#[derive(Debug)]
pub struct Written {
    pub folder: PathBuf,
    pub first: Option<String>,
}

impl Parts<'_> {
    pub fn write(&self, home: &Path, id: SessionId) -> Result<Written, SessionError> {
        self.write_by(home, id, claude::write_new_private)
    }

    fn write_by(
        &self,
        home: &Path,
        id: SessionId,
        put: impl Fn(&Path, &[u8]) -> Result<(), SessionError>,
    ) -> Result<Written, SessionError> {
        let folder = folder(home, id);
        let made = crate::private_folder::make(&root(home))
            .and_then(|()| crate::private_folder::make_new(&folder));
        made.map_err(io(&folder, "create the folder"))?;
        let written = self.fill(&folder, put);
        if written.is_err() {
            remove(&folder);
        }
        written
    }

    fn fill(
        &self,
        folder: &Path,
        put: impl Fn(&Path, &[u8]) -> Result<(), SessionError>,
    ) -> Result<Written, SessionError> {
        let folder = std::fs::canonicalize(folder).map_err(io(folder, "resolve the folder"))?;
        let worktree = std::fs::canonicalize(self.worktree)
            .map_err(io(self.worktree, "resolve the worktree"))?;
        let settings = json!({
            "trustedWorkspaces": [text(&worktree)?, text(&folder)?],
            "statusLine": {
                "type": "command",
                "command": self.reporter(&folder, "status")?,
                "enabled": true,
                "stack_with_default": true,
            },
        });
        put(&folder.join(SETTINGS), settings.to_string().as_bytes())?;
        let hooks = hooks(&self.reporter(&folder, "hook")?);
        put(&folder.join(HOOKS), hooks.to_string().as_bytes())?;
        if let Some(lessons) = self.lessons {
            let steps = json!({"injectSteps": [{"systemMessage": {"systemMessage": lessons}}]});
            put(&folder.join(LESSONS), steps.to_string().as_bytes())?;
        }
        let first = match self.prompt {
            Some(prompt) => {
                let path = folder.join(PROMPT);
                let (line, body) = codex::first_message(prompt, &path)?;
                if let Some(body) = body {
                    put(&path, body.as_bytes())?;
                }
                Some(line)
            }
            None => None,
        };
        Ok(Written { folder, first })
    }

    fn reporter(&self, folder: &Path, event: &str) -> Result<String, SessionError> {
        Ok(format!(
            "exec {} agy-event --session-dir {} --curl {} {event}",
            claude::shell_quote(text(self.foundryd)?),
            claude::shell_quote(text(folder)?),
            claude::shell_quote(text(self.curl_config)?),
        ))
    }
}

pub struct Seat {
    pub folder: PathBuf,
    pub messages: PathBuf,
    pub worktree: PathBuf,
    pub model: String,
    pub first: Option<String>,
    pub ssh: bool,
}

impl Seat {
    pub fn argv(&self, command: &[String]) -> Vec<String> {
        let named = |path: &Path| path.to_string_lossy().into_owned();
        let mut argv = Vec::new();
        if self.ssh {
            argv.push(format!("{SSH}=1"));
        }
        argv.extend_from_slice(command);
        argv.extend(["--mode", "plan", "--sandbox", "--no-server"].map(String::from));
        argv.extend(["--model".into(), self.model.clone()]);
        argv.extend(["--settings".into(), named(&self.folder.join(SETTINGS))]);
        argv.extend(["--add-dir".into(), named(&self.folder)]);
        argv.extend(["--add-dir".into(), named(&self.worktree)]);
        argv.extend(
            self.first
                .iter()
                .flat_map(|first| ["-i".into(), first.clone()]),
        );
        claude::without(&kept_from_a_seat(), argv)
    }
}

const SEAT_DENIED: [&str; 17] = [
    "write_file(*)",
    "edit_file(*)",
    "command(*)",
    "run_command(*)",
    "unsandboxed(*)",
    "read_url(*)",
    "execute_url(*)",
    "download_url(*)",
    "search_web(*)",
    "mcp(*)",
    "invoke_subagent(*)",
    "define_subagent(*)",
    "manage_subagents(*)",
    "send_message(*)",
    "manage_task(*)",
    "schedule(*)",
    "generate_image(*)",
];

const SEAT_HOOK_SECONDS: u64 = 90;

pub struct SeatParts<'a> {
    pub folder: &'a Path,
    pub messages: &'a Path,
    pub worktree: &'a Path,
    pub foundryd: &'a Path,
    pub curl_config: &'a Path,
    pub refusals: &'a Path,
}

impl SeatParts<'_> {
    pub fn write(&self) -> Result<(), SessionError> {
        runs_nothing_of_its_own(self.worktree)?;
        let [folder, messages, worktree] = [self.folder, self.messages, self.worktree].map(text);
        let (folder, messages, worktree) = (folder?, messages?, worktree?);
        let stamped = self.stamped_post()?;
        let settings = json!({
            "trustedWorkspaces": [worktree, folder, messages],
            "allowNonWorkspaceAccess": false,
            "artifactReviewPolicy": "always-proceed",
            "enableTerminalSandbox": true,
            "permissions": {
                "allow": [format!("read_file({worktree})"), format!("read_file({messages})")],
                "deny": SEAT_DENIED,
            },
            "statusLine": {
                "type": "command",
                "command": stamped,
                "enabled": true,
                "stack_with_default": true,
            },
        });
        claude::write_new_private(&self.folder.join(SETTINGS), settings.to_string().as_bytes())?;
        let named = json!({"foundry": self.hooks(&stamped)});
        claude::write_new_private(&self.folder.join(HOOKS), named.to_string().as_bytes())
    }

    fn stamped_post(&self) -> Result<String, SessionError> {
        Ok(format!(
            "p=$(cat); s=$(printf '%s' \"$p\" | {} agy-started $$ 2>/dev/null); \
             printf '%s' \"${{s:-$p}}\" | {{ {}; }}",
            claude::shell_quote(text(self.foundryd)?),
            claude::post_command(self.curl_config),
        ))
    }

    fn hooks(&self, stamped: &str) -> Value {
        let told =
            |post: &str| json!([{"type": "command", "command": format!("{post}; printf '{{}}'")}]);
        let post = claude::post_command(self.curl_config);
        let answers = claude::Answers {
            allow: tool_allow(),
            says_allow: true,
            deny: &tool_deny,
        };
        let check = claude::check_command_by(
            self.curl_config,
            &answers,
            claude::SEAT_UNCHECKED,
            Some(self.refusals),
        );
        json!({
            claude::event_name(Hook::SessionStart): told(&post),
            PRE_INVOCATION: told(stamped),
            claude::event_name(Hook::Stop): told(&post),
            claude::event_name(Hook::PreToolUse): [{
                "matcher": "*",
                "hooks": [{"type": "command", "command": check, "timeout": SEAT_HOOK_SECONDS}],
            }],
        })
    }
}

pub fn tool_allow() -> Value {
    json!({"decision": "allow"})
}

pub fn tool_deny(reason: &str) -> Value {
    json!({"decision": "deny", "reason": reason})
}

pub const SAVED_OUTPUT: &str = ".gemini/antigravity-cli/brain";
const WORKSPACE_FOLDERS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];
const RUN_BY_AGY: [&str; 4] = ["hooks.json", "mcp_config.json", "plugins", "plugins.json"];

const INSTRUCTION_FILES: [&str; 2] = ["agents.md", "gemini.md"];
const GEMINI_FOLDER: &str = ".gemini";

pub fn instructs(path: &str) -> bool {
    let path = path.to_lowercase();
    path.rsplit('/')
        .next()
        .is_some_and(|name| INSTRUCTION_FILES.contains(&name))
        || path
            .split('/')
            .any(|part| part == GEMINI_FOLDER || WORKSPACE_FOLDERS.contains(&part))
}

fn runs_nothing_of_its_own(worktree: &Path) -> Result<(), SessionError> {
    let committed = WORKSPACE_FOLDERS
        .iter()
        .flat_map(|folder| RUN_BY_AGY.map(|name| Path::new(folder).join(name)))
        .chain([PathBuf::from(".gemini/config.json")]);
    for name in committed {
        match std::fs::symlink_metadata(worktree.join(&name)) {
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(io(&worktree.join(name), "look for it")(error)),
            Ok(_) => {
                return Err(SessionError::Refused(format!(
                    "this branch holds {}, which Antigravity would load and Foundry cannot turn \
                     off, so an Antigravity council seat cannot read it.",
                    name.display()
                )));
            }
        }
    }
    Ok(())
}

fn hooks(command: &str) -> Value {
    let run = json!([{"type": "command", "command": command}]);
    let matched = json!([{"matcher": "*", "hooks": run.clone()}]);
    let turns = [Hook::SessionStart, Hook::Stop]
        .into_iter()
        .filter_map(Hook::name)
        .chain([PRE_INVOCATION])
        .map(|event| (event.to_owned(), run.clone()));
    let tools = [Hook::PreToolUse, Hook::PostToolUse]
        .into_iter()
        .filter_map(Hook::name)
        .map(|event| (event.to_owned(), matched.clone()));
    json!({"foundry": turns.chain(tools).collect::<Map<String, Value>>()})
}

fn text(path: &Path) -> Result<&str, SessionError> {
    path.to_str().ok_or_else(|| {
        SessionError::Refused(format!(
            "the path {} is not text, so Antigravity's settings cannot name it.",
            path.display()
        ))
    })
}

fn io(path: &Path, step: &str) -> impl FnOnce(std::io::Error) -> SessionError {
    let what = format!("{}: {step}", path.display());
    move |source| SessionError::Io { what, source }
}

fn root(home: &Path) -> PathBuf {
    home.join("agy")
}

pub fn folder(home: &Path, id: SessionId) -> PathBuf {
    root(home).join(id.to_string())
}

const SEAT_MARK: &str = "council-seat";

pub fn mark_seat(home: &Path, id: SessionId) -> Result<(), SessionError> {
    let folder = folder(home, id);
    crate::private_folder::make(&root(home))
        .and_then(|()| crate::private_folder::make_new(&folder))
        .map_err(io(&folder, "create the folder"))?;
    claude::write_new_private(&folder.join(SEAT_MARK), b"")
}

pub fn is_a_seats(home: &Path, id: SessionId) -> bool {
    folder(home, id)
        .join(SEAT_MARK)
        .try_exists()
        .unwrap_or(true)
}

pub fn remove_folder(home: &Path, id: SessionId) {
    remove(&folder(home, id));
}

pub fn sweep(home: &Path, keep: &HashSet<SessionId>) {
    let root = root(home);
    if !std::fs::symlink_metadata(&root).is_ok_and(|found| found.is_dir()) {
        return;
    }
    for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let id = entry.file_name().to_str().and_then(session_of);
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && id.is_some_and(|id| !keep.contains(&id) && path == folder(home, id))
        {
            remove(&path);
        }
    }
}

fn session_of(name: &str) -> Option<SessionId> {
    uuid::Uuid::parse_str(name).ok().map(SessionId)
}

fn remove(folder: &Path) {
    if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(folder)) {
        tracing::warn!(folder = %folder.display(), %error, "the session's Antigravity folder was not removed");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::process::Command;

    use super::*;

    const ODD: &str = "Tom's \"odd\" $HOME";
    const LONG: &str = "Build it.\nThen say so.";
    const TOLD: &str = "Say \"done\"\nwhen you're done.";

    struct Fx {
        dir: tempfile::TempDir,
        id: SessionId,
    }

    impl Fx {
        fn new() -> Self {
            let fx = Self {
                dir: tempfile::tempdir().unwrap(),
                id: SessionId::random(),
            };
            std::fs::create_dir_all(fx.worktree()).unwrap();
            std::fs::create_dir_all(fx.home()).unwrap();
            fx
        }

        fn base(&self) -> PathBuf {
            std::fs::canonicalize(self.dir.path()).unwrap().join(ODD)
        }

        fn home(&self) -> PathBuf {
            self.base().join("foundry")
        }

        fn worktree(&self) -> PathBuf {
            self.base().join("tree")
        }

        fn foundryd(&self) -> PathBuf {
            self.base().join("foundryd")
        }

        fn curl(&self) -> PathBuf {
            self.home().join("one.curl")
        }

        fn folder(&self) -> PathBuf {
            self.home().join("agy").join(self.id.to_string())
        }

        fn command(&self, event: &str) -> String {
            let quoted = |path: PathBuf| claude::shell_quote(path.to_str().unwrap());
            format!(
                "exec {} agy-event --session-dir {} --curl {} {event}",
                quoted(self.foundryd()),
                quoted(self.folder()),
                quoted(self.curl()),
            )
        }

        fn written(&self, prompt: Option<&str>, lessons: Option<&str>) -> Written {
            self.with(prompt, lessons, |parts| parts.write(&self.home(), self.id))
                .unwrap()
        }

        fn with<T>(
            &self,
            prompt: Option<&str>,
            lessons: Option<&str>,
            run: impl FnOnce(Parts<'_>) -> T,
        ) -> T {
            run(Parts {
                worktree: &self.worktree(),
                foundryd: &self.foundryd(),
                curl_config: &self.curl(),
                prompt,
                lessons,
            })
        }

        fn json(&self, name: &str) -> Value {
            serde_json::from_slice(&std::fs::read(self.folder().join(name)).unwrap()).unwrap()
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn launch(ssh: bool) -> Launch {
        Launch {
            folder: "/data/agy/one".into(),
            model: Some("gemini-4-neon-low".into()),
            conversation: None,
            first: Some("fix it".into()),
            ssh,
            account: None,
        }
    }

    mod arguments {
        use super::*;

        const REMOVALS: [&str; 19] = [
            "/usr/bin/env",
            "-u",
            "OPENAI_API_KEY",
            "-u",
            "CODEX_API_KEY",
            "-u",
            "CODEX_ACCESS_TOKEN",
            "-u",
            "ANTHROPIC_API_KEY",
            "-u",
            "ANTHROPIC_AUTH_TOKEN",
            "-u",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "-u",
            "OPENAI_BASE_URL",
            "-u",
            "GEMINI_API_KEY",
            "-u",
            "SSH_CONNECTION",
        ];

        fn holds(launch: &Launch, wanted: &[&str]) {
            let argv = launch.argv(&["/opt/agy".into(), "--stand-in".into()]);

            assert_eq!(argv, [&REMOVALS, wanted].concat());
        }

        #[test]
        fn a_start_is_the_model_the_settings_the_folder_and_the_prompt() {
            holds(
                &launch(false),
                &[
                    "/opt/agy",
                    "--stand-in",
                    "--dangerously-skip-permissions",
                    "--no-server",
                    "--model",
                    "gemini-4-neon-low",
                    "--settings",
                    "/data/agy/one/settings.json",
                    "--add-dir",
                    "/data/agy/one",
                    "-i",
                    "fix it",
                ],
            );
        }

        #[test]
        fn a_resume_names_its_conversation() {
            let resumed = Launch {
                conversation: Some("conv-a".into()),
                ..launch(true)
            };

            holds(
                &resumed,
                &[
                    "SSH_CONNECTION=1",
                    "/opt/agy",
                    "--stand-in",
                    "--dangerously-skip-permissions",
                    "--no-server",
                    "--model",
                    "gemini-4-neon-low",
                    "--settings",
                    "/data/agy/one/settings.json",
                    "--add-dir",
                    "/data/agy/one",
                    "--conversation",
                    "conv-a",
                    "-i",
                    "fix it",
                ],
            );
        }

        #[test]
        fn no_model_and_no_prompt_leave_their_pairs_out() {
            let bare = Launch {
                model: None,
                first: None,
                ..launch(false)
            };

            holds(
                &bare,
                &[
                    "/opt/agy",
                    "--stand-in",
                    "--dangerously-skip-permissions",
                    "--no-server",
                    "--settings",
                    "/data/agy/one/settings.json",
                    "--add-dir",
                    "/data/agy/one",
                ],
            );
        }
    }

    mod council_seat {
        use std::io::{Read as _, Write as _};
        use std::process::Stdio;

        use super::*;

        impl Fx {
            fn seat_folder(&self) -> PathBuf {
                self.home().join("sessions").join(self.id.to_string())
            }

            fn refusals(&self) -> PathBuf {
                self.seat_folder().join("council-refused")
            }

            fn seat(&self) -> Result<(), SessionError> {
                SeatParts {
                    folder: &self.seat_folder(),
                    messages: &self.seat_folder().join("messages"),
                    worktree: &self.worktree(),
                    foundryd: &self.foundryd(),
                    curl_config: &self.curl(),
                    refusals: &self.refusals(),
                }
                .write()
            }

            fn seat_json(&self, name: &str) -> Value {
                let path = self.seat_folder().join(name);
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
            }
        }

        fn seat(first: Option<&str>, ssh: bool) -> Seat {
            Seat {
                folder: "/data/sessions/one".into(),
                messages: "/data/sessions/one/messages".into(),
                worktree: "/data/worktrees/pr".into(),
                model: "gemini-4-argon-high".into(),
                first: first.map(str::to_owned),
                ssh,
            }
        }

        const RUN: [&str; 14] = [
            "/opt/agy",
            "--stand-in",
            "--mode",
            "plan",
            "--sandbox",
            "--no-server",
            "--model",
            "gemini-4-argon-high",
            "--settings",
            "/data/sessions/one/settings.json",
            "--add-dir",
            "/data/sessions/one",
            "--add-dir",
            "/data/worktrees/pr",
        ];

        fn argv(seat: &Seat) -> Vec<String> {
            seat.argv(&["/opt/agy".into(), "--stand-in".into()])
        }

        #[test]
        fn a_seat_runs_in_plan_mode_in_the_sandbox_with_its_two_folders() {
            let argv = argv(&seat(Some("review it"), false));

            let run = argv.iter().position(|arg| arg == "/opt/agy").unwrap();
            assert_eq!(argv[run..], [&RUN[..], &["-i", "review it"]].concat());
            assert!(!argv.contains(&"--dangerously-skip-permissions".to_owned()));
        }

        #[test]
        fn a_seat_with_no_prompt_has_no_prompt_argument() {
            let argv = argv(&seat(None, true));

            let run = argv.iter().position(|arg| arg == "/opt/agy").unwrap();
            assert_eq!(argv[run - 1], "SSH_CONNECTION=1");
            assert_eq!(argv[run..], RUN);
        }

        #[test]
        fn a_seats_process_has_no_github_token_and_no_model_key() {
            let held = [
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GEMINI_API_KEY",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "SSH_CONNECTION",
            ];
            let left = |ssh: bool| -> Vec<String> {
                let argv = seat(None, ssh).argv(&["/usr/bin/env".into()]);
                let end = argv.iter().position(|arg| arg == "--mode").unwrap();
                let mut run = Command::new(&argv[0]);
                run.args(&argv[1..end]).env_clear().env("KEPT", "yes");
                held.iter().for_each(|name| {
                    run.env(name, "held");
                });
                let output = run.output().unwrap();
                assert!(output.status.success(), "{output:?}");
                let text = String::from_utf8(output.stdout).unwrap();
                text.lines().map(str::to_owned).collect()
            };

            assert_eq!(left(false), ["KEPT=yes"]);
            assert_eq!(left(true), ["KEPT=yes", "SSH_CONNECTION=1"]);
        }

        #[test]
        fn the_settings_deny_every_tool_that_writes_runs_or_reaches_out() {
            let fx = Fx::new();
            fx.seat().unwrap();
            let settings = fx.seat_json(SETTINGS);

            let denied = settings["permissions"]["deny"].as_array().unwrap();
            for tool in [
                "write_file",
                "edit_file",
                "command",
                "run_command",
                "unsandboxed",
                "read_url",
                "execute_url",
                "download_url",
                "search_web",
                "mcp",
                "invoke_subagent",
                "define_subagent",
                "manage_subagents",
                "send_message",
                "manage_task",
                "schedule",
                "generate_image",
            ] {
                assert!(denied.contains(&json!(format!("{tool}(*)"))), "{tool}");
            }
            let [worktree, folder] =
                [fx.worktree(), fx.seat_folder()].map(|path| path.to_str().unwrap().to_owned());
            assert_eq!(
                settings["permissions"]["allow"],
                json!([
                    format!("read_file({worktree})"),
                    format!("read_file({folder}/messages)"),
                ])
            );
            assert_eq!(
                settings["trustedWorkspaces"],
                json!([worktree, folder, format!("{folder}/messages")])
            );
            assert_eq!(settings["allowNonWorkspaceAccess"], json!(false));
            assert_eq!(settings["enableTerminalSandbox"], json!(true));
        }

        #[test]
        fn the_hooks_and_the_status_line_post_to_the_daemon() {
            let fx = Fx::new();
            fx.seat().unwrap();
            let settings = fx.seat_json(SETTINGS);
            let hooks = &fx.seat_json(HOOKS)["foundry"];

            let post = claude::post_command(&fx.curl());
            assert_eq!(settings["statusLine"]["enabled"], json!(true));
            for event in ["SessionStart", "Stop"] {
                let command = hooks[event][0]["command"].as_str().unwrap();
                assert!(command.starts_with(&post), "{event}: {command}");
            }
            let check = &hooks["PreToolUse"];
            assert_eq!(check.as_array().unwrap().len(), 1);
            assert_eq!(check[0]["matcher"], json!("*"));
            assert_eq!(check[0]["hooks"][0]["timeout"], json!(SEAT_HOOK_SECONDS));
        }

        #[test]
        fn a_model_call_and_a_status_are_posted_with_the_start_time_of_their_shell() {
            let fx = Fx::new();
            fx.seat().unwrap();
            let status = fx.seat_json(SETTINGS)["statusLine"]["command"].clone();
            let call = fx.seat_json(HOOKS)["foundry"][PRE_INVOCATION][0]["command"].clone();
            let stamps = r#"#!/bin/sh
[ "$1" = agy-started ] || exit 1
printf '{"pid":%s,"was":%s}' "$2" "$(cat)"
"#;
            let posts = "#!/bin/sh\ncat > \"$POSTED\"\n";
            let bin = fx.base().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let posted = fx.base().join("posted");
            let run = |command: &Value| {
                let mut shell = Command::new("/bin/sh")
                    .args(["-c", command.as_str().unwrap()])
                    .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                    .env("POSTED", &posted)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut input = shell.stdin.take().unwrap();
                std::io::Write::write_all(&mut input, br#"{"a":"b c"}"#).unwrap();
                drop(input);
                let pid = shell.id();
                let output = shell.wait_with_output().unwrap();
                assert!(output.status.success(), "{output:?}");
                let sent = std::fs::read(&posted).unwrap();
                let sent: Value = serde_json::from_slice(&sent).unwrap();
                (pid, sent, String::from_utf8(output.stdout).unwrap())
            };
            let program = |path: PathBuf, text: &str| {
                std::fs::write(&path, text).unwrap();
                let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
                std::fs::set_permissions(&path, mode).unwrap();
            };
            program(bin.join("curl"), posts);

            for (command, printed) in [(&status, ""), (&call, "{}")] {
                std::fs::remove_file(fx.foundryd()).ok();
                let (_, sent, _) = run(command);
                assert_eq!(sent, json!({"a": "b c"}), "with no stamp it still posts");

                program(fx.foundryd(), stamps);
                let (pid, sent, output) = run(command);
                assert_eq!(sent, json!({"pid": pid, "was": {"a": "b c"}}));
                assert_eq!(output, printed);
            }
        }

        #[test]
        fn a_seats_settings_hold_no_hooks_because_agy_refuses_to_start_on_them() {
            let fx = Fx::new();
            fx.seat().unwrap();
            let settings = fx.seat_json(SETTINGS);
            let keys: Vec<&str> = settings
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert!(!keys.contains(&"hooks"), "{keys:?}");
        }

        #[test]
        fn only_this_user_can_open_a_seats_files() {
            let fx = Fx::new();
            fx.seat().unwrap();
            for name in [SETTINGS, HOOKS] {
                assert_eq!(mode(&fx.seat_folder().join(name)), 0o600, "{name}");
            }
        }

        #[test]
        fn a_branch_that_holds_what_antigravity_would_run_is_refused_and_nothing_is_written() {
            for name in WORKSPACE_FOLDERS
                .iter()
                .flat_map(|folder| RUN_BY_AGY.map(|name| format!("{folder}/{name}")))
                .chain([".gemini/config.json".to_owned()])
            {
                let fx = Fx::new();
                let held = fx.worktree().join(&name);
                std::fs::create_dir_all(held.parent().unwrap()).unwrap();
                symlink("nowhere", &held).unwrap();

                let refused = fx.seat().expect_err(&name).to_string();

                assert!(refused.contains(&name), "{refused}");
                assert!(!fx.seat_folder().exists(), "{name}");
            }
        }

        #[test]
        fn what_antigravity_follows_as_an_instruction_is_known_by_its_path() {
            for path in [
                "AGENTS.md",
                "Agents.MD",
                "web/GEMINI.md",
                ".agents/rules/a.md",
                "a/.AGENT/skills/x/SKILL.md",
                "_agents/workflows/w.md",
                "a/b/_agent",
                ".gemini/x",
            ] {
                assert!(instructs(path), "{path}");
            }
            for path in [
                "src/agents.rs",
                "docs/agents/a.md",
                "my-AGENTS.md",
                "gemini",
                "",
            ] {
                assert!(!instructs(path), "{path}");
            }
        }

        #[test]
        fn a_checkout_that_holds_rules_and_skills_for_antigravity_can_have_a_seat() {
            let fx = Fx::new();
            let rules = fx.worktree().join(".agents/rules");
            std::fs::create_dir_all(&rules).unwrap();
            std::fs::write(rules.join("style.md"), "Be brief.").unwrap();
            std::fs::write(fx.worktree().join(".gemini"), "a file, not a folder").unwrap();

            fx.seat().unwrap();
        }

        fn checked(fx: &Fx, status: &str, body: &str) -> (Value, String) {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = server.local_addr().unwrap();
            let _ = std::fs::remove_file(fx.curl());
            claude::write_curl_config(&fx.curl(), &format!("http://{at}/hooks/one"), "token")
                .unwrap();
            let payload = r#"{"hookEventName":"PreToolUse","toolCall":{"name":"read_file"}}"#;
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let answers = std::thread::spawn(move || {
                let (mut stream, _) = server.accept().unwrap();
                let mut seen = Vec::new();
                let mut chunk = [0u8; 4096];
                while !seen.ends_with(payload.as_bytes()) {
                    let read = stream.read(&mut chunk).unwrap();
                    assert!(read > 0, "the request ended early");
                    seen.extend_from_slice(&chunk[..read]);
                }
                stream.write_all(answer.as_bytes()).unwrap();
            });
            let check = fx.seat_json(HOOKS)["foundry"]["PreToolUse"][0]["hooks"][0]["command"]
                .as_str()
                .unwrap()
                .to_owned();
            let mut child = Command::new("sh")
                .args(["-c", &check])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(payload.as_bytes()).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            answers.join().unwrap();
            assert!(
                output.status.success(),
                "agy reads a failed hook as an allow"
            );
            (
                serde_json::from_slice(&output.stdout).unwrap(),
                std::fs::read_to_string(fx.refusals()).unwrap_or_default(),
            )
        }

        #[test]
        fn the_check_prints_the_daemons_own_answer() {
            let fx = Fx::new();
            fx.seat().unwrap();
            for answer in [
                json!({"decision": "allow"}),
                json!({"decision": "deny", "reason": "/etc/passwd is \"outside\""}),
            ] {
                let (printed, noted) = checked(&fx, "200 OK", &answer.to_string());
                assert_eq!(printed, answer);
                assert_eq!(noted, "");
            }
            assert_eq!(tool_allow(), json!({"decision": "allow"}));
            assert_eq!(tool_deny("no"), json!({"decision": "deny", "reason": "no"}));
        }

        #[test]
        fn the_check_prints_antigravitys_deny_when_the_daemon_gives_no_decision() {
            let claudes = claude::tool_allow(Hook::PreToolUse).to_string();
            for (status, body) in [
                ("500 Internal Server Error", ""),
                ("500 Internal Server Error", r#"{"decision":"allow"}"#),
                ("204 No Content", ""),
                ("200 OK", ""),
                ("200 OK", "allow"),
                ("200 OK", claudes.as_str()),
            ] {
                let fx = Fx::new();
                fx.seat().unwrap();
                let (printed, noted) = checked(&fx, status, body);
                assert_eq!(
                    printed,
                    tool_deny(claude::SEAT_UNCHECKED),
                    "{status} {body}"
                );
                assert_eq!(noted, crate::sessions::factory::SEAT_REFUSAL);
            }
        }
    }

    mod what_ships_is_what_the_contract_ran {
        use std::collections::BTreeMap;

        use super::*;

        const SETTINGS_RUN: &str = include_str!("../../tests/fixtures/antigravity/settings.json");
        const HOOKS_RUN: &str = include_str!("../../tests/fixtures/antigravity/hooks.json");
        const ARGUMENTS_RUN: &str = include_str!("../../tests/fixtures/antigravity/arguments.json");

        fn keys(value: &Value, at: &str, named: &[(&str, &str)]) -> BTreeMap<String, Value> {
            let below = |key: &str, value: &Value| keys(value, &format!("{at}/{key}"), named);
            match value {
                Value::Object(held) if !held.is_empty() => {
                    held.iter().flat_map(|(key, v)| below(key, v)).collect()
                }
                Value::Array(held) if !held.is_empty() => held
                    .iter()
                    .enumerate()
                    .flat_map(|(index, v)| below(&index.to_string(), v))
                    .collect(),
                Value::String(text) => {
                    let filled = named
                        .iter()
                        .fold(text.clone(), |text, (name, with)| text.replace(name, with));
                    BTreeMap::from([(at.to_owned(), filled.into())])
                }
                other => BTreeMap::from([(at.to_owned(), other.clone())]),
            }
        }

        fn same_key_by_key(ships: &Value, ran: &str, named: &[(&str, &str)]) {
            let ran: Value = serde_json::from_str(ran).unwrap();
            let (ships, ran) = (keys(ships, "", &[]), keys(&ran, "", named));
            let names = |of: &BTreeMap<String, Value>| of.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(&ships), names(&ran));
            for (key, value) in &ran {
                assert_eq!(&ships[key], value, "{key}");
            }
        }

        #[test]
        fn the_settings_file() {
            let fx = Fx::new();
            fx.written(Some(LONG), Some(TOLD));
            same_key_by_key(
                &fx.json(SETTINGS),
                SETTINGS_RUN,
                &[
                    ("@WORKTREE@", fx.worktree().to_str().unwrap()),
                    ("@SESSION@", fx.folder().to_str().unwrap()),
                    ("@STATUS@", &fx.command("status")),
                ],
            );
        }

        #[test]
        fn the_hooks_file() {
            let fx = Fx::new();
            fx.written(Some(LONG), Some(TOLD));
            same_key_by_key(
                &fx.json(HOOKS),
                HOOKS_RUN,
                &[("@HOOK@", &fx.command("hook"))],
            );
        }

        #[test]
        fn the_arguments_of_a_start_and_of_a_resume() {
            let ran: Value = serde_json::from_str(ARGUMENTS_RUN).unwrap();
            for (run, conversation) in [("start", None), ("resume", Some("conv-a".to_owned()))] {
                let argv = Launch {
                    conversation,
                    ..launch(false)
                }
                .argv(&["agy".into()]);
                let program = argv.iter().position(|argument| argument == "agy").unwrap();
                same_key_by_key(
                    &json!(argv[program + 1..]),
                    &ran[run].to_string(),
                    &[
                        ("@MODEL@", "gemini-4-neon-low"),
                        ("@SETTINGS@", "/data/agy/one/settings.json"),
                        ("@SESSION@", "/data/agy/one"),
                        ("@CONVERSATION@", "conv-a"),
                        ("@PROMPT@", "fix it"),
                    ],
                );
            }
        }
    }

    mod environment {
        use super::*;

        const HELD: [&str; 9] = [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_BASE_URL",
            "GEMINI_API_KEY",
            "SSH_CONNECTION",
        ];

        fn got(ssh: bool) -> Vec<String> {
            let argv = launch(ssh).argv(&["sh".into(), "-c".into(), "env".into()]);
            let out = Command::new(&argv[0])
                .args(&argv[1..])
                .envs(HELD.map(|name| (name, "the-daemons")))
                .env("KEPT", "the-daemons")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout)
                .unwrap()
                .lines()
                .filter(|line| {
                    let name = line.split('=').next().unwrap();
                    name == "KEPT" || HELD.contains(&name)
                })
                .map(str::to_owned)
                .collect()
        }

        #[test]
        fn the_child_gets_none_of_the_daemons_keys_and_no_ssh_connection() {
            assert_eq!(got(false), ["KEPT=the-daemons"]);
        }

        #[test]
        fn the_child_gets_an_ssh_connection_of_1_when_the_caller_says_so() {
            let mut got = got(true);
            got.sort();

            assert_eq!(got, ["KEPT=the-daemons", "SSH_CONNECTION=1"]);
        }
    }

    mod session_folder {
        use super::*;

        #[test]
        fn the_settings_hold_the_trust_and_the_status_line_and_nothing_else() {
            let fx = Fx::new();

            let written = fx.written(None, None);

            assert_eq!(written.folder, fx.folder());
            assert_eq!(written.first, None);
            assert_eq!(
                fx.json("settings.json"),
                json!({
                    "trustedWorkspaces": [fx.worktree(), fx.folder()],
                    "statusLine": {
                        "type": "command",
                        "command": fx.command("status"),
                        "enabled": true,
                        "stack_with_default": true,
                    },
                })
            );
        }

        #[test]
        fn the_hooks_run_the_reporter_with_a_matcher_for_the_tool_events_only() {
            let fx = Fx::new();

            fx.written(None, None);

            let run = json!([{"type": "command", "command": fx.command("hook")}]);
            let matched = json!([{"matcher": "*", "hooks": run.clone()}]);
            assert_eq!(
                fx.json(".agents/hooks.json"),
                json!({"foundry": {
                    "SessionStart": run,
                    "PreInvocation": run,
                    "Stop": run,
                    "PreToolUse": matched,
                    "PostToolUse": matched,
                }})
            );
        }

        #[test]
        fn the_lessons_are_one_step_that_agy_takes_as_a_system_message() {
            let fx = Fx::new();

            fx.written(None, Some(TOLD));

            assert_eq!(
                fx.json("lessons.json"),
                json!({"injectSteps": [{"systemMessage": {"systemMessage": TOLD}}]})
            );
        }

        #[test]
        fn a_start_with_no_lessons_and_a_short_prompt_writes_neither_file() {
            let fx = Fx::new();

            let written = fx.written(Some("fix it"), None);

            assert_eq!(written.first.as_deref(), Some("fix it"));
            assert_eq!(names(&fx.folder()), [".agents", "settings.json"]);
            assert_eq!(names(&fx.folder().join(".agents")), ["hooks.json"]);
        }

        #[test]
        fn a_prompt_that_is_not_one_short_line_goes_in_a_file_the_arguments_name() {
            for prompt in [LONG, &"x".repeat(501)] {
                let fx = Fx::new();

                let written = fx.written(Some(prompt), None);

                let path = fx.folder().join("prompt.md");
                assert_eq!(
                    written.first.unwrap(),
                    format!("Read the file {} and follow it.", path.display())
                );
                assert_eq!(std::fs::read_to_string(&path).unwrap(), prompt);
            }
        }

        #[test]
        fn only_this_user_can_open_the_folder_and_its_files() {
            let fx = Fx::new();

            fx.written(Some(LONG), Some(TOLD));

            for dir in [
                fx.home().join("agy"),
                fx.folder(),
                fx.folder().join(".agents"),
            ] {
                assert_eq!(mode(&dir), 0o700, "{}", dir.display());
            }
            for file in [
                "settings.json",
                ".agents/hooks.json",
                "lessons.json",
                "prompt.md",
            ] {
                assert_eq!(mode(&fx.folder().join(file)), 0o600, "{file}");
            }
        }

        #[test]
        fn a_shell_runs_both_commands_through_the_link_the_service_uses() {
            let fx = Fx::new();
            let release = fx.base().join("release one");
            std::fs::write(&release, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
            std::fs::set_permissions(&release, std::fs::Permissions::from_mode(0o700)).unwrap();
            symlink(&release, fx.foundryd()).unwrap();

            fx.written(None, None);

            let settings = fx.json("settings.json");
            let hooks = fx.json(".agents/hooks.json");
            for (command, event) in [
                (&settings["statusLine"]["command"], "status"),
                (&hooks["foundry"]["Stop"][0]["command"], "hook"),
                (
                    &hooks["foundry"]["PreToolUse"][0]["hooks"][0]["command"],
                    "hook",
                ),
            ] {
                let command = command.as_str().unwrap();
                assert!(command.contains("/foundryd'"), "{command}");
                let out = Command::new("sh").args(["-c", command]).output().unwrap();
                let (folder, curl) = (fx.folder(), fx.curl());
                assert_eq!(
                    String::from_utf8(out.stdout).unwrap(),
                    format!(
                        "agy-event\n--session-dir\n{}\n--curl\n{}\n{event}\n",
                        folder.display(),
                        curl.display()
                    )
                );
            }
        }

        #[test]
        fn a_worktree_and_a_home_behind_a_link_are_named_by_their_real_paths() {
            let fx = Fx::new();
            let (home, worktree) = (fx.base().join("to home"), fx.base().join("to tree"));
            symlink(fx.home(), &home).unwrap();
            symlink(fx.worktree(), &worktree).unwrap();

            let written = fx
                .with(None, None, |parts| {
                    Parts {
                        worktree: &worktree,
                        ..parts
                    }
                    .write(&home, fx.id)
                })
                .unwrap();

            assert_eq!(written.folder, fx.folder());
            assert_eq!(
                fx.json("settings.json")["trustedWorkspaces"],
                json!([fx.worktree(), fx.folder()])
            );
        }

        #[test]
        fn a_folder_that_exists_is_refused_and_kept_as_it_was() {
            let fx = Fx::new();
            fx.written(None, None);
            let before = std::fs::read(fx.folder().join("settings.json")).unwrap();

            let again = fx.with(Some(LONG), Some(TOLD), |parts| {
                parts.write(&fx.home(), fx.id)
            });

            assert!(matches!(again, Err(SessionError::Io { .. })), "{again:?}");
            assert_eq!(names(&fx.folder()), [".agents", "settings.json"]);
            assert_eq!(
                std::fs::read(fx.folder().join("settings.json")).unwrap(),
                before
            );
        }
    }

    mod a_seats_mark {
        use super::*;

        #[test]
        fn it_tells_a_seat_from_a_persons_session() {
            let fx = Fx::new();
            let (seat, persons) = (SessionId::random(), fx.id);
            fx.written(None, None);

            mark_seat(&fx.home(), seat).unwrap();

            assert!(is_a_seats(&fx.home(), seat));
            assert!(!is_a_seats(&fx.home(), persons));
            assert!(!is_a_seats(&fx.home(), SessionId::random()));
            assert_eq!(mode(&folder(&fx.home(), seat)), 0o700);
        }

        #[test]
        fn it_lasts_as_long_as_the_sessions_record() {
            let fx = Fx::new();
            let (kept, gone, removed) = (fx.id, SessionId::random(), SessionId::random());
            for seat in [kept, gone, removed] {
                mark_seat(&fx.home(), seat).unwrap();
            }

            sweep(&fx.home(), &HashSet::from([kept, removed]));
            remove_folder(&fx.home(), removed);

            assert!(is_a_seats(&fx.home(), kept));
            assert!(!is_a_seats(&fx.home(), gone));
            assert!(!is_a_seats(&fx.home(), removed));
        }

        #[test]
        fn one_that_cannot_be_read_counts_as_a_seats() {
            let fx = Fx::new();
            std::fs::write(fx.home().join("agy"), "").unwrap();

            assert!(mark_seat(&fx.home(), fx.id).is_err());
            assert!(is_a_seats(&fx.home(), fx.id));
        }
    }

    mod failures {
        use super::*;

        #[test]
        fn a_write_that_fails_at_any_file_leaves_no_folder() {
            for at in 0..4 {
                let fx = Fx::new();
                let puts = Cell::new(0);

                let refused = fx.with(Some(LONG), Some(TOLD), |parts| {
                    parts.write_by(&fx.home(), fx.id, |path, bytes| {
                        if puts.replace(puts.get() + 1) == at {
                            return Err(SessionError::Io {
                                what: "full".into(),
                                source: std::io::ErrorKind::StorageFull.into(),
                            });
                        }
                        claude::write_new_private(path, bytes)
                    })
                });

                assert!(matches!(refused, Err(SessionError::Io { .. })), "{at}");
                assert_eq!(puts.get(), at + 1);
                assert_eq!(names(&fx.home().join("agy")), [""; 0], "{at}");
            }
        }

        #[test]
        fn a_worktree_that_is_gone_leaves_no_folder() {
            let fx = Fx::new();
            std::fs::remove_dir(fx.worktree()).unwrap();

            let refused = fx.with(None, None, |parts| parts.write(&fx.home(), fx.id));

            assert!(matches!(refused, Err(SessionError::Io { .. })));
            assert_eq!(names(&fx.home().join("agy")), [""; 0]);
        }

        #[test]
        fn a_path_that_is_not_text_is_refused_and_leaves_no_folder() {
            let fx = Fx::new();
            let foundryd = Path::new(std::ffi::OsStr::from_bytes(b"/opt/\xff/foundryd"));

            let refused = fx.with(None, None, |parts| {
                Parts { foundryd, ..parts }.write(&fx.home(), fx.id)
            });

            assert!(matches!(refused, Err(SessionError::Refused(_))));
            assert_eq!(names(&fx.home().join("agy")), [""; 0]);
        }

        #[test]
        fn a_folder_whose_path_breaks_the_prompts_line_is_refused_and_gone() {
            let fx = Fx::new();
            let home = fx.base().join("two\nlines");
            std::fs::create_dir(&home).unwrap();

            let refused = fx.with(Some(LONG), None, |parts| parts.write(&home, fx.id));

            assert!(matches!(refused, Err(SessionError::PromptLine)));
            assert_eq!(names(&home.join("agy")), [""; 0]);
        }
    }

    mod removal {
        use super::*;

        fn made(home: &Path, name: &str) -> PathBuf {
            let folder = home.join("agy").join(name);
            std::fs::create_dir_all(folder.join(".agents")).unwrap();
            std::fs::write(folder.join(".agents/hooks.json"), "{}").unwrap();
            folder
        }

        #[test]
        fn remove_folder_deletes_one_sessions_folder_and_no_other() {
            let fx = Fx::new();
            let other = made(&fx.home(), &SessionId::random().to_string());
            fx.written(Some(LONG), Some(TOLD));

            remove_folder(&fx.home(), fx.id);
            remove_folder(&fx.home(), fx.id);

            assert!(!fx.folder().exists());
            assert!(other.join(".agents/hooks.json").exists());
        }

        #[test]
        fn a_link_the_agent_left_in_the_folder_is_removed_and_not_followed() {
            let fx = Fx::new();
            fx.written(None, None);
            symlink(fx.worktree(), fx.folder().join("tree")).unwrap();
            std::fs::write(fx.worktree().join("work"), "mine").unwrap();

            remove_folder(&fx.home(), fx.id);

            assert!(!fx.folder().exists());
            assert!(fx.worktree().join("work").exists());
        }

        #[test]
        fn the_sweep_deletes_only_the_folders_no_record_names() {
            let fx = Fx::new();
            let (gone, kept) = (SessionId::random(), SessionId::random());
            let orphan = made(&fx.home(), &gone.to_string());
            let named = made(&fx.home(), &kept.to_string());

            sweep(&fx.home(), &HashSet::from([kept]));

            assert!(!orphan.exists());
            assert!(named.join(".agents/hooks.json").exists());
        }

        #[test]
        fn the_sweep_leaves_what_is_not_a_sessions_folder() {
            let fx = Fx::new();
            let id = SessionId::random();
            let mut left = vec![
                made(&fx.home(), "notes"),
                made(&fx.home(), &id.0.simple().to_string()),
                made(&fx.home(), &format!("{id}.old")),
            ];
            let file = fx.home().join("agy").join(id.to_string());
            std::fs::write(&file, "a file").unwrap();
            left.push(file);

            sweep(&fx.home(), &HashSet::new());

            for path in left {
                assert!(path.exists(), "{}", path.display());
            }
        }

        #[test]
        fn the_sweep_follows_no_link() {
            let fx = Fx::new();
            let outside = Fx::new();
            let theirs = made(&outside.home(), &SessionId::random().to_string());
            let root = fx.home().join("agy");
            std::fs::create_dir(&root).unwrap();
            let link = root.join(SessionId::random().to_string());
            symlink(&theirs, &link).unwrap();

            sweep(&fx.home(), &HashSet::new());

            assert!(link.exists());
            assert!(theirs.join(".agents/hooks.json").exists());

            std::fs::remove_dir_all(&root).unwrap();
            symlink(outside.home().join("agy"), &root).unwrap();

            sweep(&fx.home(), &HashSet::new());

            assert!(theirs.join(".agents/hooks.json").exists());
        }

        #[test]
        fn a_sweep_with_no_agy_folder_makes_none() {
            let fx = Fx::new();

            sweep(&fx.home(), &HashSet::new());

            assert_eq!(names(&fx.home()), [""; 0]);
        }
    }

    mod the_persons_own_files {
        use super::*;

        const PROBE: &str = "a_session_is_written_swept_and_removed_under_the_home_it_is_given";

        #[test]
        fn a_session_is_written_swept_and_removed_under_the_home_it_is_given() {
            let fx = Fx::new();
            let home = std::env::var_os("AGY_PROBE_HOME").map_or(fx.home(), PathBuf::from);

            let written = fx
                .with(Some(LONG), Some(TOLD), |parts| parts.write(&home, fx.id))
                .unwrap();
            sweep(&home, &HashSet::from([fx.id]));
            assert!(written.folder.exists());
            remove_folder(&home, fx.id);

            assert_eq!(names(&home), ["agy"]);
        }

        #[test]
        fn the_persons_own_hooks_and_settings_are_the_same_after_a_session() {
            let fx = Fx::new();
            let person = fx.base().join("person");
            let foundry = person.join(".local/share/foundry");
            std::fs::create_dir_all(&foundry).unwrap();
            let dirs = [".gemini", ".gemini/antigravity-cli", ".agents"];
            let files: Vec<(PathBuf, String)> = dirs
                .iter()
                .flat_map(|dir| ["hooks.json", "settings.json"].map(|name| (dir, name)))
                .map(|(dir, name)| {
                    (
                        person.join(dir).join(name),
                        format!("{dir} {name} \u{e9}\n"),
                    )
                })
                .collect();
            for (path, mine) in &files {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, mine).unwrap();
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            let probe = format!("{}::{PROBE}", module_path!().split_once("::").unwrap().1);

            let out = Command::new(std::env::current_exe().unwrap())
                .args([&probe, "--exact", "--test-threads=1"])
                .env("HOME", &person)
                .env("AGY_PROBE_HOME", &foundry)
                .output()
                .unwrap();

            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && stdout.contains("1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(names(&person), [".agents", ".gemini", ".local"]);
            for (path, mine) in &files {
                assert_eq!(mode(path), 0o000, "{}", path.display());
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
                assert_eq!(&std::fs::read_to_string(path).unwrap(), mine);
            }
        }
    }
}
