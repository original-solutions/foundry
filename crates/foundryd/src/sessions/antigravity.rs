use std::collections::HashSet;
use std::path::{Path, PathBuf};

use foundry_proto::ids::SessionId;
use serde_json::{Map, Value, json};

use super::state::Hook;
use super::{SessionError, claude, codex};

const SSH: &str = "SSH_CONNECTION";
const SETTINGS: &str = "settings.json";
const HOOKS: &str = ".agents/hooks.json";
const LESSONS: &str = "lessons.json";
const PROMPT: &str = "prompt.md";
const PRE_INVOCATION: &str = "PreInvocation";

pub struct Launch {
    pub folder: PathBuf,
    pub model: Option<String>,
    pub conversation: Option<String>,
    pub first: Option<String>,
    pub ssh: bool,
}

impl Launch {
    pub fn argv(&self, command: &[String]) -> Vec<String> {
        let folder = self.folder.to_string_lossy().into_owned();
        let settings = self.folder.join(SETTINGS).to_string_lossy().into_owned();
        let mut argv = Vec::new();
        if self.ssh {
            argv.push(format!("{SSH}=1"));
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
        let removed: Vec<&str> = codex::REMOVED
            .into_iter()
            .chain(["GEMINI_API_KEY", SSH])
            .collect();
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
