use std::path::{Path, PathBuf};

use foundry_proto::ids::SessionId;
use foundry_proto::record::{Session, SessionAccount};

use super::{SessionError, claude};

#[derive(Clone)]
pub struct Key {
    pub value: String,
    pub base_url: Option<String>,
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
}

impl Launch {
    pub(super) fn argv(&self, command: &[String]) -> Vec<String> {
        command.to_vec()
    }

    pub(super) fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

pub(super) struct Profile<'a> {
    pub(super) worktree: &'a str,
    pub(super) curl_config: &'a Path,
    pub(super) effort: Option<&'a str>,
    pub(super) lessons: Option<&'a str>,
    pub(super) key: Option<&'a Key>,
}

impl Profile<'_> {
    fn text(&self) -> Result<String, SessionError> {
        Ok(String::new())
    }

    pub(super) fn write(&self, _path: &Path) -> Result<(), SessionError> {
        Ok(())
    }
}

pub(super) fn first_message(
    prompt: &str,
    _path: &Path,
) -> Result<(String, Option<String>), SessionError> {
    Ok((prompt.to_owned(), None))
}

fn one_try(_curl_config: &Path) -> String {
    "true".into()
}

pub(super) fn profile_path(home: &Path, _id: SessionId) -> PathBuf {
    home.join("foundry.config.toml")
}

pub(super) fn effort_of(_path: &Path) -> Option<String> {
    None
}

pub(super) fn remove_profile(_session: &Session) {}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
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
        }
    }

    fn after_env(argv: &[String]) -> &[String] {
        let at = argv.iter().position(|arg| arg == "codex").unwrap();
        &argv[at..]
    }

    fn command() -> Vec<String> {
        vec!["codex".into()]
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

    mod profile {
        use super::*;

        fn settings<'a>(key: Option<&'a Key>, lessons: Option<&'a str>) -> Profile<'a> {
            Profile {
                worktree: WORKTREE,
                curl_config: Path::new(CURL),
                effort: Some("high"),
                lessons,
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
        fn its_name_is_the_sessions_own() {
            let id = SessionId::random();

            assert_eq!(
                profile_path(Path::new("/accounts/one"), id),
                Path::new("/accounts/one").join(format!("foundry-{id}.config.toml"))
            );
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
                lessons: None,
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
