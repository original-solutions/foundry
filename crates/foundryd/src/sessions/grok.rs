use std::collections::BTreeSet;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use foundry_proto::ids::SessionId;
use serde_json::{Map, Value, json};

use super::state::Hook;
use super::{SessionError, claude, codex};

pub const HOOK_CONFIG: &str = "FOUNDRY_HOOK_CONFIG";

const HOME: &str = "GROK_HOME";
const SET: [(&str, &str); 6] = [
    ("GROK_SHARED_DAEMON", "0"),
    ("GROK_DISABLE_AUTOUPDATER", "1"),
    ("GROK_RESUME_CUT_OFF_TURN", "0"),
    ("GROK_ASK_USER_QUESTION_TIMEOUT_ENABLED", "0"),
    ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
    ("GROK_CURSOR_HOOKS_ENABLED", "0"),
];
const PREFIXES: [&str; 3] = ["GROK_", "XAI_", "CURSOR_"];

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
const EVENTS_OF_GROK: [&str; 2] = ["PostToolUseFailure", "StopCancelled"];
const ENTRY_SECONDS: u32 = 3;
const START_CHECKS: &str = "grok-version-starts";
const SCRIPT: &str = r#"#!/bin/sh
p=$(cat)
[ -n "$FOUNDRY_HOOK_CONFIG" ] || exit 0
printf '%s' "$p" | curl -q -sS -m 2 -K "$FOUNDRY_HOOK_CONFIG" -X POST --data-binary @- >/dev/null 2>&1
exit 0
"#;

#[derive(Default)]
pub struct Launch {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub lessons: Option<String>,
    pub conversation: Option<String>,
    pub first: Option<String>,
}

impl Launch {
    pub fn argv(&self, command: &[String]) -> Vec<String> {
        let mut argv = command.to_vec();
        argv.extend(["--trust", "--permission-mode", "bypassPermissions"].map(String::from));
        for (flag, value) in [
            ("-m", &self.model),
            ("--effort", &self.effort),
            ("--rules", &self.lessons),
            ("--resume", &self.conversation),
        ] {
            argv.extend(value.iter().flat_map(|value| [flag.into(), value.clone()]));
        }
        argv.extend(self.first.clone());
        argv
    }
}

pub fn first_message(prompt: &str, path: &Path) -> Result<String, SessionError> {
    let is_an_argument = !prompt.contains(['\n', '\r'])
        && prompt.chars().count() <= claude::LINE_AT_MOST
        && prompt.contains(' ')
        && !prompt.starts_with('-');
    if is_an_argument {
        return Ok(prompt.to_owned());
    }
    let name = path.to_string_lossy();
    if name.contains(['\n', '\r']) {
        return Err(SessionError::PromptLine);
    }
    claude::write_new_private(path, prompt.as_bytes())?;
    Ok(format!("Read the file {name} and follow it."))
}

pub fn env(home: &Path) -> Vec<(String, String)> {
    let mut set = vec![(HOME.to_owned(), home.to_string_lossy().into_owned())];
    set.extend(SET.map(|(name, value)| (name.to_owned(), value.to_owned())));
    set
}

pub fn wrapped(argv: Vec<String>, set: &[(String, String)]) -> Vec<String> {
    let inherited: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .filter(|name| {
            name == HOOK_CONFIG || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        })
        .collect();
    let removed: BTreeSet<&str> = codex::REMOVED
        .into_iter()
        .chain(inherited.iter().map(String::as_str))
        .filter(|name| set.iter().all(|(set, _)| set != name))
        .collect();
    claude::without(&Vec::from_iter(removed), argv)
}

pub(crate) async fn version_in(
    command: Vec<String>,
    home: &Path,
) -> io::Result<Result<String, String>> {
    let folder = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::removal::gone(std::fs::remove_dir_all(&folder))?;
        crate::accounts::private_folder(&folder)
    })
    .await??;
    let set = env(home);
    Ok(crate::grok_auth::grok_version(&wrapped(command, &set), &set).await)
}

pub(crate) async fn version_for_start(
    command: Vec<String>,
    data: &Path,
    id: SessionId,
) -> io::Result<Option<String>> {
    let home = data.join(START_CHECKS).join(id.to_string());
    let read = version_in(command, &home).await;
    tokio::task::spawn_blocking(move || remove_check(&home)).await?;
    let version = read?;
    if let Err(error) = &version {
        tracing::warn!(%error, "the version of grok was not read for a start");
    }
    Ok(version.ok())
}

pub(crate) fn sweep(data: &Path) {
    remove_check(&data.join(START_CHECKS));
}

fn remove_check(folder: &Path) {
    if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(folder)) {
        tracing::warn!(folder = %folder.display(), %error, "the folder of a start's grok --version was not deleted; trying again at the next daemon start");
    }
}

pub fn write_hooks(home: &Path) -> Result<(), SessionError> {
    let folder = home.join("hooks");
    keep(&folder, "foundry.sh", SCRIPT.as_bytes(), 0o755)?;
    let hooks = format!("{:#}\n", hooks());
    keep(&folder, "foundry.json", hooks.as_bytes(), 0o600)
}

fn hooks() -> Value {
    let entry = json!([{"hooks": [
        {"type": "command", "command": "./foundry.sh", "timeout": ENTRY_SECONDS},
    ]}]);
    let events: Map<String, Value> = EVENTS
        .into_iter()
        .filter_map(Hook::name)
        .chain(EVENTS_OF_GROK)
        .map(|event| (event.to_owned(), entry.clone()))
        .collect();
    json!({"hooks": events})
}

fn keep(folder: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<(), SessionError> {
    let path = folder.join(name);
    let is_kept = std::fs::read(&path).is_ok_and(|kept| kept == bytes)
        && std::fs::metadata(&path).is_ok_and(|kept| kept.permissions().mode() & 0o777 == mode);
    if is_kept {
        return Ok(());
    }
    let new = folder.join(format!(".foundry-{}.tmp", uuid::Uuid::new_v4()));
    let written = claude::write_new_private(&new, bytes).and_then(|()| {
        std::fs::set_permissions(&new, Permissions::from_mode(mode))
            .and_then(|()| std::fs::rename(&new, &path))
            .map_err(|source| SessionError::Io {
                what: format!("{}: put the file in place", path.display()),
                source,
            })
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::MetadataExt as _;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::*;

    const RAN_JSON: &str = include_str!("../../tests/fixtures/grok/hooks/foundry.json");
    const RAN_SH: &str = include_str!("../../tests/fixtures/grok/hooks/foundry.sh");

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let kept = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(kept.path())
            .unwrap()
            .join("Tom's \"odd\" $HOME");
        std::fs::create_dir(&folder).unwrap();
        (kept, folder)
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    mod arguments {
        use super::*;

        fn holds(launch: &Launch, wanted: &[&str]) {
            let argv = launch.argv(&["/opt/grok".to_owned()]);
            assert_eq!(argv, wanted);
            let modes = argv
                .windows(2)
                .filter(|pair| *pair == ["--permission-mode", "bypassPermissions"]);
            assert_eq!(modes.count(), 1);
        }

        fn full() -> Launch {
            Launch {
                model: Some("grok-5".into()),
                effort: Some("high".into()),
                lessons: Some("Say less.\nDo more.".into()),
                conversation: None,
                first: Some("fix it".into()),
            }
        }

        #[test]
        fn a_start_names_its_model_effort_lessons_and_prompt() {
            holds(
                &full(),
                &[
                    "/opt/grok",
                    "--trust",
                    "--permission-mode",
                    "bypassPermissions",
                    "-m",
                    "grok-5",
                    "--effort",
                    "high",
                    "--rules",
                    "Say less.\nDo more.",
                    "fix it",
                ],
            );
        }

        #[test]
        fn a_resume_names_its_conversation_before_the_prompt() {
            let launch = Launch {
                conversation: Some("0199-c".into()),
                ..full()
            };
            holds(
                &launch,
                &[
                    "/opt/grok",
                    "--trust",
                    "--permission-mode",
                    "bypassPermissions",
                    "-m",
                    "grok-5",
                    "--effort",
                    "high",
                    "--rules",
                    "Say less.\nDo more.",
                    "--resume",
                    "0199-c",
                    "fix it",
                ],
            );
        }

        #[test]
        fn what_a_start_does_not_have_is_left_out() {
            let bare = [
                "/opt/grok",
                "--trust",
                "--permission-mode",
                "bypassPermissions",
            ];
            holds(&Launch::default(), &bare);
            let resume = Launch {
                conversation: Some("0199-c".into()),
                ..Launch::default()
            };
            holds(&resume, &[&bare[..], &["--resume", "0199-c"]].concat());
        }
    }

    mod the_first_message {
        use super::*;
        use crate::sessions::claude::LINE_AT_MOST;

        fn goes_as_it_is(prompt: &str) {
            let (_kept, folder) = folder();
            let path = folder.join("prompt.md");
            assert_eq!(first_message(prompt, &path).unwrap(), prompt);
            assert!(!path.exists());
        }

        fn goes_in_a_file(prompt: &str) {
            let (_kept, folder) = folder();
            let path = folder.join("prompt.md");
            let line = first_message(prompt, &path).unwrap();
            assert_eq!(
                line,
                format!("Read the file {} and follow it.", path.display())
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), prompt);
            assert_eq!(mode(&path), 0o600);
        }

        fn of(count: usize) -> String {
            format!("é {}", "é".repeat(count - 2))
        }

        #[test]
        fn a_short_line_with_a_space_is_an_argument() {
            goes_as_it_is("fix it - now");
            goes_as_it_is(&of(LINE_AT_MOST));
        }

        #[test]
        fn a_line_that_is_too_long_goes_in_a_file() {
            goes_in_a_file(&of(LINE_AT_MOST + 1));
        }

        #[test]
        fn more_than_one_line_goes_in_a_file() {
            goes_in_a_file("fix it\nand say so");
            goes_in_a_file("fix it\rand say so");
        }

        #[test]
        fn one_word_goes_in_a_file() {
            goes_in_a_file("models");
        }

        #[test]
        fn a_line_that_starts_with_a_dash_goes_in_a_file() {
            goes_in_a_file("--version of it");
        }

        #[test]
        fn a_file_whose_line_would_break_is_refused_and_not_written() {
            let (_kept, folder) = folder();
            for name in ["a\nb.md", "a\rb.md"] {
                let refused = first_message("models", &folder.join(name));
                assert!(matches!(refused, Err(SessionError::PromptLine)));
            }
            assert_eq!(names(&folder), [""; 0]);
        }
    }

    mod environment {
        use std::collections::BTreeMap;

        use super::*;

        const REPORT: &str = "THE_STAND_INS_REPORT";
        const DAEMON: [(&str, &str); 19] = [
            ("XAI_API_KEY", "the daemon's"),
            ("GROK_AUTH_PATH", "/elsewhere/auth.json"),
            ("GROK_OIDC_ISSUER", "https://elsewhere.example"),
            ("GROK_HOME", "/elsewhere"),
            ("GROK_SHARED_DAEMON", "1"),
            ("GROK_A_NAME_NOBODY_HAS_HEARD_OF", "1"),
            ("CURSOR_API_KEY", "the daemon's"),
            (HOOK_CONFIG, "/elsewhere/hook.curl"),
            ("OPENAI_API_KEY", "the daemon's"),
            ("CODEX_API_KEY", "the daemon's"),
            ("CODEX_ACCESS_TOKEN", "the daemon's"),
            ("ANTHROPIC_API_KEY", "the daemon's"),
            ("ANTHROPIC_AUTH_TOKEN", "the daemon's"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "the daemon's"),
            ("OPENAI_BASE_URL", "https://elsewhere.example"),
            ("GROKKING", "kept"),
            ("MY_XAI_KEY", "kept"),
            ("FOUNDRY_HOOK_CONFIGS", "kept"),
            ("AN_ORDINARY_NAME", "kept"),
        ];

        type Env = BTreeMap<String, String>;

        fn of(all: &[(&str, &str)]) -> Env {
            all.iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect()
        }

        fn set(folder: &Path) -> Env {
            of(&[
                ("GROK_HOME", folder.to_str().unwrap()),
                ("GROK_SHARED_DAEMON", "0"),
                ("GROK_DISABLE_AUTOUPDATER", "1"),
                ("GROK_RESUME_CUT_OFF_TURN", "0"),
                ("GROK_ASK_USER_QUESTION_TIMEOUT_ENABLED", "0"),
                ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
                ("GROK_CURSOR_HOOKS_ENABLED", "0"),
            ])
        }

        fn for_a_session(folder: &Path) -> Vec<(String, String)> {
            let mut set = env(folder);
            set.push((HOOK_CONFIG.into(), "/sessions/one.curl".into()));
            set
        }

        fn received(folder: &Path, set: &[(String, String)]) -> Env {
            let grok = folder.join("grok").to_str().unwrap().to_owned();
            let argv = wrapped(vec![grok, "an argument".into()], set);
            let done = Command::new(&argv[0])
                .args(&argv[1..])
                .envs(set.iter().cloned())
                .output()
                .unwrap();
            assert!(done.status.success());
            let said = String::from_utf8(done.stdout).unwrap();
            let (first, rest) = said.split_once('\n').unwrap();
            assert_eq!(first, "an argument");
            rest.lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(name, _)| !["PATH", "PWD", "SHLVL", "_", "OLDPWD"].contains(name))
                .filter(|(name, _)| !name.starts_with("__CF") && *name != REPORT)
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect()
        }

        #[test]
        fn a_start_sets_what_the_spec_names_and_no_more() {
            let folder = Path::new("/data/accounts/one");
            let given = env(folder);
            assert_eq!(given.len(), 7);
            assert_eq!(given.into_iter().collect::<Env>(), set(folder));
        }

        #[test]
        fn a_stand_in_gets_what_its_start_sets_and_nothing_of_the_daemons() {
            if let Some(report) = std::env::var_os(REPORT) {
                let report = PathBuf::from(report);
                let folder = report.parent().unwrap();
                let both = [for_a_session(folder), env(folder)].map(|set| received(folder, &set));
                std::fs::write(&report, serde_json::to_vec(&both).unwrap()).unwrap();
                return;
            }
            let (_kept, folder) = folder();
            let grok = folder.join("grok");
            std::fs::write(
                &grok,
                "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexec /usr/bin/env\n",
            )
            .unwrap();
            std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
            let this = concat!(
                "sessions::grok::tests::environment::",
                "a_stand_in_gets_what_its_start_sets_and_nothing_of_the_daemons"
            );
            let report = folder.join("report.json");
            let daemon = Command::new(std::env::current_exe().unwrap())
                .args([this, "--exact", "--test-threads=1"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env(REPORT, &report)
                .envs(DAEMON)
                .output()
                .unwrap();
            assert!(
                daemon.status.success(),
                "{}",
                String::from_utf8_lossy(&daemon.stdout)
            );
            let [session, sign_in]: [Env; 2] =
                serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();

            let mut wanted = set(&folder);
            wanted.extend(of(&[
                ("GROKKING", "kept"),
                ("MY_XAI_KEY", "kept"),
                ("FOUNDRY_HOOK_CONFIGS", "kept"),
                ("AN_ORDINARY_NAME", "kept"),
            ]));
            assert_eq!(sign_in, wanted);
            wanted.insert(HOOK_CONFIG.into(), "/sessions/one.curl".into());
            assert_eq!(session, wanted);
        }

        #[test]
        fn a_name_that_a_start_sets_is_never_removed() {
            let set = [("OPENAI_BASE_URL".to_owned(), "http://ours".to_owned())];
            let argv = wrapped(vec!["grok".into()], &set);
            assert_eq!(argv[0], "/usr/bin/env");
            assert_eq!(argv.last().unwrap(), "grok");
            assert!(argv.contains(&"OPENAI_API_KEY".to_owned()));
            assert!(!argv.contains(&"OPENAI_BASE_URL".to_owned()));
        }
    }

    mod the_hooks_files {
        use super::*;

        fn seen(path: &Path) -> (u64, i64, i64) {
            let found = std::fs::metadata(path).unwrap();
            (found.ino(), found.mtime(), found.mtime_nsec())
        }

        fn is_whole(hooks: &Path) {
            let json = std::fs::read(hooks.join("foundry.json")).unwrap();
            let written: Value = serde_json::from_slice(&json).unwrap();
            assert_eq!(written, serde_json::from_str::<Value>(RAN_JSON).unwrap());
            let script = std::fs::read_to_string(hooks.join("foundry.sh")).unwrap();
            assert_eq!(script, RAN_SH);
            assert_eq!(mode(&hooks.join("foundry.json")), 0o600);
            assert_eq!(mode(&hooks.join("foundry.sh")), 0o755);
            assert_eq!(names(hooks), ["foundry.json", "foundry.sh"]);
        }

        #[test]
        fn they_hold_what_the_contract_ran_and_nothing_else_is_written() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            assert_eq!(names(&home), ["hooks"]);
            assert_eq!(mode(&home.join("hooks")), 0o700);
            is_whole(&home.join("hooks"));
        }

        #[test]
        fn every_entry_has_three_seconds() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let json = std::fs::read(home.join("hooks/foundry.json")).unwrap();
            let written: Value = serde_json::from_slice(&json).unwrap();
            let events = written["hooks"].as_object().unwrap();
            assert_eq!(events.len(), 10);
            for groups in events.values() {
                assert_eq!(groups[0]["hooks"][0]["timeout"], 3);
            }
        }

        #[test]
        fn the_persons_config_and_sign_in_stay_as_they_were() {
            let (_kept, home) = folder();
            let own = ["auth.json", "config.toml"].map(|name| home.join(name));
            for path in &own {
                std::fs::write(path, "the person's").unwrap();
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            let before = own.each_ref().map(|path| seen(path));
            write_hooks(&home).unwrap();
            assert_eq!(own.each_ref().map(|path| seen(path)), before);
            assert_eq!(names(&home), ["auth.json", "config.toml", "hooks"]);
            assert_eq!(own.each_ref().map(|path| mode(path)), [0, 0]);
        }

        #[test]
        fn a_file_is_written_again_only_when_it_differs() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let [json, script] = ["foundry.json", "foundry.sh"].map(|n| home.join("hooks").join(n));
            let first = (seen(&json), seen(&script));
            write_hooks(&home).unwrap();
            assert_eq!((seen(&json), seen(&script)), first);

            std::fs::write(&json, "{}").unwrap();
            write_hooks(&home).unwrap();
            assert_ne!(seen(&json).0, first.0.0);
            assert_eq!(seen(&script), first.1);
            is_whole(&home.join("hooks"));

            let second = seen(&json);
            std::fs::write(&script, "#!/bin/sh\n").unwrap();
            write_hooks(&home).unwrap();
            assert_eq!(seen(&json), second);
            assert_ne!(seen(&script).0, first.1.0);
            is_whole(&home.join("hooks"));
        }

        #[test]
        fn a_script_that_cannot_run_is_written_again() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let script = home.join("hooks/foundry.sh");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o600)).unwrap();
            write_hooks(&home).unwrap();
            is_whole(&home.join("hooks"));
        }

        #[test]
        fn a_write_that_fails_is_an_error_and_leaves_nothing_beside_it() {
            let (_kept, home) = folder();
            std::fs::create_dir_all(home.join("hooks/foundry.sh")).unwrap();
            let failed = write_hooks(&home).unwrap_err().to_string();
            assert!(failed.contains("hooks/foundry.sh"), "{failed}");
            assert_eq!(names(&home.join("hooks")), ["foundry.sh"]);
        }

        #[test]
        fn two_starts_at_once_leave_whole_files_and_no_reader_sees_a_part() {
            let (_kept, home) = folder();
            let hooks = home.join("hooks");
            std::fs::create_dir(&hooks).unwrap();
            let files = ["foundry.json", "foundry.sh"].map(|name| hooks.join(name));
            for _ in 0..40 {
                for path in &files {
                    std::fs::write(path, "an earlier build's").unwrap();
                }
                let gate = std::sync::Barrier::new(3);
                std::thread::scope(|scope| {
                    let starts = [(), ()].map(|()| {
                        scope.spawn(|| {
                            gate.wait();
                            write_hooks(&home)
                        })
                    });
                    gate.wait();
                    while !starts.iter().all(|start| start.is_finished()) {
                        let json = std::fs::read_to_string(&files[0]).unwrap();
                        let script = std::fs::read_to_string(&files[1]).unwrap();
                        assert!(
                            json == "an earlier build's"
                                || serde_json::from_str::<Value>(&json).is_ok(),
                            "{json}"
                        );
                        assert!(
                            script == "an earlier build's" || script == RAN_SH,
                            "{script}"
                        );
                    }
                    for start in starts {
                        start.join().unwrap().unwrap();
                    }
                });
                is_whole(&hooks);
            }
        }
    }

    mod the_script {
        use super::*;
        use crate::sessions::claude::write_curl_config;

        #[derive(Clone, Default)]
        struct Posted(Arc<Mutex<Vec<(String, String)>>>);

        impl Posted {
            fn all(&self) -> Vec<(String, String)> {
                self.0.lock().unwrap().clone()
            }

            fn take(&self, mut from: TcpStream) {
                let mut got = Vec::new();
                let mut some = [0; 4096];
                let (head, body) = loop {
                    let count = from.read(&mut some).unwrap();
                    assert!(count > 0, "the request ended early");
                    got.extend_from_slice(&some[..count]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    if header(head, "content-length").parse() == Ok(body.len()) {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                assert!(head.starts_with("POST /hook "), "{head}");
                let token = header(&head, "authorization").to_owned();
                self.0.lock().unwrap().push((token, body));
                from.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nsaid")
                    .unwrap();
            }
        }

        fn header<'a>(head: &'a str, wanted: &str) -> &'a str {
            head.lines()
                .filter_map(|line| line.split_once(": "))
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map_or("", |(_, value)| value)
        }

        fn a_daemon() -> (Posted, String) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/hook", listener.local_addr().unwrap());
            let posted = Posted::default();
            let into = posted.clone();
            std::thread::spawn(move || {
                for from in listener.incoming() {
                    into.take(from.unwrap());
                }
            });
            (posted, url)
        }

        fn run(home: &Path, config: Option<&Path>, payload: &str) -> Output {
            let mut command = Command::new(home.join("hooks/foundry.sh"));
            command.env_remove(HOOK_CONFIG);
            if let Some(config) = config {
                command.env(HOOK_CONFIG, config);
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(payload.as_bytes()).unwrap();
            drop(stdin);
            child.wait_with_output().unwrap()
        }

        fn is_silent(done: &Output) {
            assert_eq!(done.status.code(), Some(0));
            assert_eq!(String::from_utf8_lossy(&done.stdout), "");
            assert_eq!(String::from_utf8_lossy(&done.stderr), "");
        }

        #[test]
        fn it_posts_once_with_the_settings_its_session_names() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let (posted, url) = a_daemon();
            let config = home.join("one.curl");
            write_curl_config(&config, &url, "token-one").unwrap();
            let payload = r#"{"message":"it's \"one\"\\n%s $HOME `id`"}"#;
            is_silent(&run(&home, Some(&config), payload));
            assert_eq!(
                posted.all(),
                [("Bearer token-one".to_owned(), payload.to_owned())]
            );
        }

        #[test]
        fn two_sessions_on_one_folder_each_post_with_their_own_settings() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let (posted, url) = a_daemon();
            let sessions = ["one", "two"].map(|name| {
                let config = home.join(format!("{name}.curl"));
                write_curl_config(&config, &url, &format!("token-{name}")).unwrap();
                (config, format!("{{\"from\":\"{name}\"}}"))
            });
            std::thread::scope(|scope| {
                for (config, payload) in &sessions {
                    scope.spawn(|| is_silent(&run(&home, Some(config), payload)));
                }
            });
            let mut all = posted.all();
            all.sort();
            let wanted = [
                ("Bearer token-one", "{\"from\":\"one\"}"),
                ("Bearer token-two", "{\"from\":\"two\"}"),
            ];
            assert_eq!(
                all,
                wanted.map(|(token, body)| (token.to_owned(), body.to_owned()))
            );
        }

        #[test]
        fn it_does_nothing_without_a_name_or_a_file() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            is_silent(&run(&home, None, "{}"));
            is_silent(&run(&home, Some(Path::new("")), "{}"));
            is_silent(&run(&home, Some(&home.join("gone.curl")), "{}"));
        }

        #[test]
        fn it_is_silent_when_nothing_listens() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let closed = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/hook", closed.local_addr().unwrap());
            drop(closed);
            let config = home.join("one.curl");
            write_curl_config(&config, &url, "token-one").unwrap();
            is_silent(&run(&home, Some(&config), "{}"));
        }

        #[test]
        fn it_gives_up_within_the_entrys_timeout_when_the_daemon_does_not_answer() {
            let (_kept, home) = folder();
            write_hooks(&home).unwrap();
            let silent = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/hook", silent.local_addr().unwrap());
            let config = home.join("one.curl");
            write_curl_config(&config, &url, "token-one").unwrap();
            let in_time = (0..3).any(|_| {
                let started = Instant::now();
                is_silent(&run(&home, Some(&config), "{}"));
                let took = started.elapsed();
                assert!(took >= Duration::from_millis(1500), "{took:?}");
                took < Duration::from_secs(3)
            });
            assert!(in_time, "the script outlives the 3 s Grok gives it");
        }
    }
}

#[cfg(test)]
mod version_check {
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;

    const PRINTED: &str = "echo 'grok 1.0.116 (d45bc0d81417)'";

    struct StandIn {
        dir: tempfile::TempDir,
    }

    impl StandIn {
        fn new(ends: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let script = format!(
                "here=$(dirname \"$0\")\n\
                 echo \"$*|$GROK_HOME|$GROK_DISABLE_AUTOUPDATER|$(ls -A \"$GROK_HOME\" | wc -l | tr -d ' ')|\
                 $(ls -ld \"$GROK_HOME\" | cut -c1-10)\" >> \"$here/asked\"\n\
                 : > \"$GROK_HOME/left-by-grok\"\n\
                 {ends}\n"
            );
            std::fs::write(dir.path().join("grok"), script).unwrap();
            Self { dir }
        }

        fn command(&self) -> Vec<String> {
            let script = self.dir.path().join("grok");
            vec!["/bin/sh".to_owned(), script.display().to_string()]
        }

        fn data(&self) -> PathBuf {
            self.dir.path().join("data")
        }

        fn asked(&self) -> Vec<String> {
            let asked = std::fs::read_to_string(self.dir.path().join("asked")).unwrap();
            asked.lines().map(str::to_owned).collect()
        }
    }

    fn ran_in(home: &Path) -> String {
        format!("--version|{}|1|0|drwx------", home.display())
    }

    fn id(n: u128) -> SessionId {
        SessionId(Uuid::from_u128(n))
    }

    #[tokio::test]
    async fn it_runs_in_a_private_folder_emptied_of_what_an_earlier_check_left() {
        let grok = StandIn::new(PRINTED);
        let home = grok.data().join("check");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.join("old"), "").unwrap();

        for _ in 0..2 {
            let read = version_in(grok.command(), &home).await.unwrap();
            assert_eq!(read, Ok("1.0.116".to_owned()));
        }

        assert_eq!(grok.asked(), [ran_in(&home), ran_in(&home)]);
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_made_is_an_error_and_grok_does_not_run() {
        let grok = StandIn::new(PRINTED);
        std::fs::write(grok.data(), "a file").unwrap();

        assert!(
            version_in(grok.command(), &grok.data().join("check"))
                .await
                .is_err()
        );
        assert!(
            version_for_start(grok.command(), &grok.data(), id(1))
                .await
                .is_err()
        );

        assert!(!grok.dir.path().join("asked").exists());
    }

    #[tokio::test]
    async fn each_start_has_its_own_folder_under_one_parent_and_leaves_none() {
        for (ends, read) in [(PRINTED, Some("1.0.116")), ("exit 3", None)] {
            let grok = StandIn::new(ends);
            let parent = grok.data().join("grok-version-starts");

            for n in [1, 2] {
                let version = version_for_start(grok.command(), &grok.data(), id(n)).await;
                assert_eq!(version.unwrap().as_deref(), read);
            }

            let ran = [1, 2].map(|n| ran_in(&parent.join(id(n).to_string())));
            assert_eq!(grok.asked(), ran);
            assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 0, "{ends}");
        }
    }

    #[test]
    fn the_sweep_removes_what_starts_left_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        sweep(data);
        let left = data.join("grok-version-starts").join(id(1).to_string());
        let kept = data.join("grok-version");
        for folder in [&left, &kept] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("left-by-grok"), "").unwrap();
        }

        sweep(data);

        assert!(!data.join("grok-version-starts").exists());
        assert!(kept.join("left-by-grok").exists());
    }
}
