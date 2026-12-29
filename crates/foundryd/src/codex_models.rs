use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use foundry_proto::factory::{AgentCan, AgentHeldModel};
use foundry_proto::settings::is_effort;
use serde::Deserialize;

use crate::clock::Clock;
use crate::process::{PROBE_LIMIT, probed, ran};
use crate::sessions::claude::ClaudeVersion;
use crate::sessions::codex::{Check, build_check, seat_check};
use crate::sessions::factory::BuildSources;

pub(crate) const CODEX_READ_HOME: &str = "codex-models";

const MODELS_OUTPUT: usize = 8 * 1024 * 1024;
const REASON_OUTPUT: usize = 64 * 1024;
const LINE_SHOWN: usize = 100;
const REASON_SHOWN: usize = 200;
const NO_HOME: &str =
    "this user has no home folder, so the files a build must not read cannot be told";
pub(crate) const NO_BUILD_ON_A_MAC: &str =
    "A Codex build does not run on macOS yet: its sandbox failed Foundry's tests there.";

pub(crate) type Walk = Arc<tokio::sync::Mutex<()>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexRead {
    pub(crate) version: String,
    pub(crate) models: Result<Vec<AgentHeldModel>, String>,
    pub(crate) seat: AgentCan,
    pub(crate) build: AgentCan,
}

#[derive(Deserialize)]
struct Printed {
    models: Vec<PrintedModel>,
}

#[derive(Deserialize)]
struct PrintedModel {
    slug: String,
    visibility: String,
    supported_reasoning_levels: Vec<PrintedLevel>,
}

#[derive(Deserialize)]
struct PrintedLevel {
    effort: String,
}

impl CodexRead {
    pub(crate) fn partly_failed(&self) -> bool {
        self.models.is_err() || !self.seat.can || (!self.build.can && !cfg!(target_os = "macos"))
    }
}

pub(crate) fn read(
    codex: &[String],
    home: &Path,
    sources: &Result<BuildSources, String>,
    walk: &Walk,
    clock: &dyn Clock,
) -> Result<CodexRead, String> {
    let (program, args) = codex
        .split_first()
        .ok_or_else(|| "no codex command is set".to_owned())?;
    private(home).map_err(|error| format!("cannot make {}: {error}", home.display()))?;
    let command = |last: &[&str]| {
        let mut command = Command::new(program);
        command.args(args).args(last).env("CODEX_HOME", home);
        command
    };
    let printed = ran("codex --version", &mut command(&["--version"]), clock)?;
    Ok(CodexRead {
        version: version_in(&printed)?,
        models: listed(&mut command(&["debug", "models"]), clock)
            .map_err(|why| cut(&why, REASON_SHOWN)),
        seat: can(seat_check(codex, home), clock),
        build: build(codex, home, sources, walk, clock),
    })
}

fn build(
    codex: &[String],
    home: &Path,
    sources: &Result<BuildSources, String>,
    walk: &Walk,
    clock: &dyn Clock,
) -> AgentCan {
    let no = |why: &str| AgentCan {
        can: false,
        why: Some(why.to_owned()),
    };
    match sources {
        _ if cfg!(target_os = "macos") => no(NO_BUILD_ON_A_MAC),
        Err(why) => no(&cut(why, REASON_SHOWN)),
        Ok(sources) if sources.user_home.is_none() => no(NO_HOME),
        Ok(sources) => {
            let (codex, home, sources) = (codex.to_vec(), home.to_owned(), sources.clone());
            let check = walked(walk, PROBE_LIMIT, move || {
                build_check(&codex, &home, &sources)
            });
            can(check, clock)
        }
    }
}

fn walked<T: Send + 'static>(
    walk: &Walk,
    limit: Duration,
    look: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let late = format!(
        "the folders beside what a build must not read were not listed in {} s",
        limit.as_secs()
    );
    let Ok(walking) = walk.clone().try_lock_owned() else {
        return Err(late);
    };
    let (send, looked) = channel();
    std::thread::Builder::new()
        .name("codex-build-walk".to_owned())
        .spawn(move || {
            let send = send;
            let _walking = walking;
            drop(send.send(look()));
        })
        .map_err(|error| format!("the look at the folders did not start: {error}"))?;
    looked.recv_timeout(limit).unwrap_or_else(|gone| {
        Err(match gone {
            RecvTimeoutError::Timeout => late,
            RecvTimeoutError::Disconnected => "the look at the folders stopped".to_owned(),
        })
    })
}

fn can(check: Result<Check, String>, clock: &dyn Clock) -> AgentCan {
    const WHAT: &str = "codex sandbox";
    let checked = check
        .map_err(|error| format!("{WHAT} did not start: {error}"))
        .and_then(|mut check| probed(WHAT, &mut check.command, REASON_OUTPUT, clock));
    AgentCan {
        can: checked.is_ok(),
        why: checked.err().map(|why| cut(&why, REASON_SHOWN)),
    }
}

fn private(folder: &Path) -> std::io::Result<()> {
    crate::private_folder::make(folder)?;
    crate::private_folder::close_to_others(folder)
}

fn version_in(printed: &str) -> Result<String, String> {
    let line = printed.lines().next().unwrap_or_default().trim();
    line.split_whitespace()
        .find(|word| is_version(word))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "codex --version printed {:?}, which names no version",
                cut(line, LINE_SHOWN)
            )
        })
}

fn is_version(word: &str) -> bool {
    let numbers = word.split(['-', '+']).next().unwrap_or_default();
    ClaudeVersion::parse(numbers).is_some()
        && word.len() <= LINE_SHOWN
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

fn listed(command: &mut Command, clock: &dyn Clock) -> Result<Vec<AgentHeldModel>, String> {
    const WHAT: &str = "codex debug models";
    let found = probed(WHAT, command, MODELS_OUTPUT, clock)?;
    let printed: Printed = serde_json::from_slice(&found.stdout).map_err(|error| {
        if found.truncated {
            format!("{WHAT} printed more than {} MiB", MODELS_OUTPUT >> 20)
        } else {
            format!("{WHAT} printed no list of models: {error}")
        }
    })?;
    Ok(printed
        .models
        .into_iter()
        .filter(|model| model.visibility == "list")
        .map(|model| AgentHeldModel {
            model: model.slug,
            efforts: model
                .supported_reasoning_levels
                .into_iter()
                .map(|level| level.effort)
                .filter(|effort| is_effort(effort))
                .collect(),
        })
        .collect())
}

fn cut(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    use super::*;
    use crate::clock::FakeClock;

    pub(crate) const PRINTED: &str = r#"{"models":[
  {"slug":"gpt-6.3-astra","visibility":"list","base_instructions":"You are Codex.","supported_reasoning_levels":[{"effort":"low","description":"…"},{"effort":"medium","description":"…"},{"effort":"high","description":"…"},{"effort":"xhigh","description":"…"},{"effort":"max","description":"…"},{"effort":"ultra","description":"…"},{"effort":"persistent","description":"…"}]},
  {"slug":"gpt-5.5","visibility":"list","base_instructions":"You are Codex.","supported_reasoning_levels":[{"effort":"low","description":"…"},{"effort":"medium","description":"…"},{"effort":"high","description":"…"},{"effort":"xhigh","description":"…"}]},
  {"slug":"codex-auto-review","visibility":"hide","base_instructions":"You are Codex.","supported_reasoning_levels":[{"effort":"low","description":"…"},{"effort":"medium","description":"…"},{"effort":"high","description":"…"},{"effort":"xhigh","description":"…"},{"effort":"max","description":"…"}]}
]}"#;

    pub(crate) fn listed() -> Vec<AgentHeldModel> {
        vec![
            model("gpt-6.3-astra", &["low", "medium", "high", "xhigh", "max"]),
            model("gpt-5.5", &["low", "medium", "high", "xhigh"]),
        ]
    }

    fn model(slug: &str, efforts: &[&str]) -> AgentHeldModel {
        AgentHeldModel {
            model: slug.to_owned(),
            efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
        }
    }

    pub(crate) fn stood_in(dir: &Path) -> PathBuf {
        dir.join("codex-program/codex-under-test")
    }

    pub(crate) fn stand_in(dir: &Path, version: &str, models: &str) -> PathBuf {
        let path = stood_in(dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n*'sandbox -P '*)\n  printf '%s|%s\\n' \"$*\" \"$CODEX_HOME\" >> '{0}/codex-sandboxed'\n  case \"$3\" in foundry-build) check=build-check ;; *) check=seat-check ;; esac\n  if [ -f \"{0}/$check\" ]; then . \"{0}/$check\"; fi\n  exit 0 ;;\nesac\nprintf '%s|%s\\n' \"$*\" \"$CODEX_HOME\" >> '{0}/codex-calls'\ncase \"$*\" in\n*--version) {version} ;;\n*'debug models') {models} ;;\n*) exit 64 ;;\nesac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub(crate) fn printing(dir: &Path, output: &str) -> String {
        let file = dir.join("printed.json");
        std::fs::write(&file, output).unwrap();
        format!("cat '{}'", file.display())
    }

    pub(crate) fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("codex-calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    const VERSION: &str = "echo 'codex-cli 0.179.0'";

    pub(crate) fn of_user(home: PathBuf) -> Result<BuildSources, String> {
        Ok(BuildSources {
            user_home: Some(home),
            ..BuildSources::default()
        })
    }

    fn no_home() -> Result<BuildSources, String> {
        Ok(BuildSources::default())
    }

    fn read_in(dir: &Path, version: &str, models: &str) -> Result<CodexRead, String> {
        let codex = stand_in(dir, version, models);
        read(
            &[codex.display().to_string()],
            &dir.join("home"),
            &of_user(dir.join("user")),
            &Walk::default(),
            &FakeClock::new(),
        )
    }

    fn models_of(output: &str) -> Result<Vec<AgentHeldModel>, String> {
        let dir = tempfile::tempdir().unwrap();
        let models = printing(dir.path(), output);
        let read = read_in(dir.path(), VERSION, &models).unwrap();
        assert_eq!(read.version, "0.179.0");
        read.models
    }

    fn version_of(version: &str) -> Result<String, String> {
        let dir = tempfile::tempdir().unwrap();
        read_in(dir.path(), version, "exit 1").map(|read| read.version)
    }

    #[test]
    fn the_listed_models_are_read_in_order_with_only_the_efforts_foundry_offers() {
        assert_eq!(models_of(PRINTED), Ok(listed()));
    }

    #[test]
    fn a_model_with_no_effort_foundry_offers_is_listed_with_none() {
        assert_eq!(
            models_of(
                r#"{"models":[{"slug":"gpt-7","visibility":"list","supported_reasoning_levels":[{"effort":"ultra"}]}]}"#
            ),
            Ok(vec![model("gpt-7", &[])])
        );
    }

    #[test]
    fn the_version_is_the_one_codex_prints() {
        assert_eq!(version_of(VERSION).as_deref(), Ok("0.179.0"));
        assert_eq!(
            version_of("echo 'codex-cli 0.180.0-alpha.2'").as_deref(),
            Ok("0.180.0-alpha.2")
        );
    }

    #[test]
    fn a_version_line_with_no_version_is_an_error_that_names_the_line() {
        for line in ["codex-cli", "codex-cli unknown", "codex-cli 0.179", ""] {
            let error = version_of(&format!("echo '{line}'")).unwrap_err();
            assert_eq!(
                error,
                format!("codex --version printed {line:?}, which names no version")
            );
        }
    }

    #[test]
    fn a_codex_whose_version_fails_is_not_asked_for_its_models() {
        let dir = tempfile::tempdir().unwrap();
        let error = read_in(dir.path(), "echo 'codex-cli 0.179.0'; exit 3", "exit 1").unwrap_err();
        assert_eq!(error, "codex --version exited with code 3");
        assert_eq!(calls(dir.path()).len(), 1);
    }

    #[test]
    fn a_models_command_that_fails_keeps_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let models = format!("{}; exit 2", printing(dir.path(), PRINTED));
        let read = read_in(dir.path(), VERSION, &models).unwrap();
        assert_eq!(read.version, "0.179.0");
        assert_eq!(
            read.models,
            Err("codex debug models exited with code 2".to_owned())
        );
    }

    #[test]
    fn output_that_is_not_the_expected_json_keeps_the_version() {
        for output in [
            "",
            "not json",
            "[]",
            r#"{"models":"none"}"#,
            r#"{"models":[{"name":"gpt-5.5"}]}"#,
            &PRINTED[..PRINTED.len() - 1],
        ] {
            let error = models_of(output).unwrap_err();
            assert!(
                error.starts_with("codex debug models printed no list of models: "),
                "{output:?}: {error}"
            );
        }
    }

    #[test]
    fn a_long_reason_is_cut() {
        let long = "x".repeat(100_000);
        let error = models_of(&format!(r#"{{"models":"{long}"}}"#)).unwrap_err();
        assert!(error.len() < 300, "{} bytes", error.len());
    }

    #[test]
    fn a_models_command_that_hangs_is_stopped_and_keeps_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let clock = std::sync::Arc::new(FakeClock::new());
        let codex = stand_in(dir.path(), VERSION, "exec sleep 43");
        let (command, home) = (vec![codex.display().to_string()], dir.path().join("home"));
        let reading = std::thread::spawn({
            let clock = clock.clone();
            move || read(&command, &home, &no_home(), &Walk::default(), &*clock)
        });
        while calls(dir.path()).len() < 2 && !reading.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        while !reading.is_finished() {
            clock.advance(crate::process::PROBE_LIMIT);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let read = reading.join().unwrap().unwrap();
        assert_eq!(read.version, "0.179.0");
        assert_eq!(
            read.models,
            Err("codex debug models did not finish in 30 s".into())
        );
    }

    mod seat_check {
        use super::*;

        const YES: AgentCan = AgentCan {
            can: true,
            why: None,
        };

        fn seat_when(sandbox: &str) -> AgentCan {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("seat-check"), sandbox).unwrap();
            read_in(dir.path(), VERSION, "exit 1").unwrap().seat
        }

        fn no(why: &str) -> AgentCan {
            AgentCan {
                can: false,
                why: Some(why.to_owned()),
            }
        }

        #[test]
        fn a_sandbox_that_runs_the_command_reports_the_seat() {
            assert_eq!(seat_when("exit 0"), YES);
        }

        #[test]
        fn a_sandbox_that_fails_reports_no_with_its_last_line() {
            assert_eq!(
                seat_when("echo first >&2; echo 'bwrap: no user namespace' >&2; exit 1"),
                no("codex sandbox exited with code 1: bwrap: no user namespace")
            );
            assert_eq!(
                seat_when("exit 101"),
                no("codex sandbox exited with code 101")
            );
        }

        #[test]
        fn a_long_reason_is_cut() {
            let seat = seat_when("printf '%0500d\\n' 7 >&2; exit 1");

            assert_eq!(seat.why.unwrap().chars().count(), REASON_SHOWN);
        }

        #[test]
        fn a_codex_that_is_gone_when_the_sandbox_is_asked_reports_no_with_the_reason() {
            let dir = tempfile::tempdir().unwrap();
            let program = stood_in(dir.path()).display().to_string();
            let models = format!("rm '{program}'; exit 1");

            let seat = read_in(dir.path(), VERSION, &models).unwrap().seat;

            assert!(!seat.can);
            let why = seat.why.unwrap();
            assert!(why.starts_with("codex sandbox did not start: "), "{why}");
        }

        #[test]
        fn a_sandbox_that_gives_no_answer_is_stopped_and_reports_no() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("seat-check"), "exec sleep 41").unwrap();
            let clock = std::sync::Arc::new(FakeClock::new());
            let codex = stand_in(dir.path(), VERSION, "exit 1");
            let (command, home) = (vec![codex.display().to_string()], dir.path().join("home"));
            let reading = std::thread::spawn({
                let clock = clock.clone();
                move || read(&command, &home, &no_home(), &Walk::default(), &*clock)
            });
            while !dir.path().join("codex-sandboxed").exists() && !reading.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            while !reading.is_finished() {
                clock.advance(crate::process::PROBE_LIMIT);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            assert_eq!(
                reading.join().unwrap().unwrap().seat,
                no("codex sandbox did not finish in 30 s")
            );
        }

        #[test]
        fn it_runs_a_harmless_command_from_the_messages_folder_of_a_seats_own_profile() {
            let dir = tempfile::tempdir().unwrap();
            let kept = dir.path().join("kept");
            std::fs::write(
                dir.path().join("seat-check"),
                format!(
                    "cp \"$CODEX_HOME/$5.config.toml\" '{0}'; test -d \"$7\" && pwd > '{0}.from'",
                    kept.display()
                ),
            )
            .unwrap();
            assert_eq!(read_in(dir.path(), VERSION, "exit 1").unwrap().seat, YES);

            let sandboxed = std::fs::read_to_string(dir.path().join("codex-sandboxed")).unwrap();
            let home = dir.path().canonicalize().unwrap().join("home");
            let messages = home.join("seat-check/messages");
            let asked = sandboxed.split('|').next().unwrap();
            let words: Vec<&str> = asked.split(' ').collect();
            assert_eq!(words[..4], ["sandbox", "-P", "foundry-seat", "-p"]);
            assert_eq!(words[5..], ["-C", messages.to_str().unwrap(), "--", "true"]);
            assert_eq!(
                std::fs::read_to_string(dir.path().join("kept.from")).unwrap(),
                format!("{}\n", messages.display())
            );
            assert_eq!(
                std::fs::read_to_string(&kept).unwrap(),
                crate::sessions::codex::tests::seat_profile(
                    &home.join("seat-check/workspace"),
                    &messages,
                    &dir.path().canonicalize().unwrap().join("codex-program"),
                    &home.join("seat-check/seat.curl"),
                )
            );
        }

        #[test]
        fn the_profile_it_wrote_is_gone_after_it() {
            let dir = tempfile::tempdir().unwrap();
            for _ in 0..2 {
                assert_eq!(read_in(dir.path(), VERSION, "exit 1").unwrap().seat, YES);
            }

            let left = std::fs::read_dir(dir.path().join("home"))
                .unwrap()
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "toml"))
                .count();

            assert_eq!(left, 0);
        }
    }

    mod build_check {
        use super::*;

        fn build_when(sandbox: &str) -> AgentCan {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("build-check"), sandbox).unwrap();
            let read = read_in(dir.path(), VERSION, "exit 1").unwrap();
            assert!(read.seat.can, "the seat's check is its own");
            read.build
        }

        fn no(why: &str) -> AgentCan {
            AgentCan {
                can: false,
                why: Some(why.to_owned()),
            }
        }

        #[cfg(not(target_os = "linux"))]
        #[test]
        fn a_mac_takes_no_build_whatever_its_sandbox_says_and_runs_no_check() {
            assert_eq!(build_when("exit 0"), no(NO_BUILD_ON_A_MAC));
            assert_eq!(build_when("exit 1"), no(NO_BUILD_ON_A_MAC));
            assert_eq!(sandboxed_profiles(), ["foundry-seat"]);
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_sandbox_that_runs_the_command_reports_the_build() {
            assert_eq!(
                build_when("exit 0"),
                AgentCan {
                    can: true,
                    why: None
                }
            );
            assert_eq!(sandboxed_profiles(), ["foundry-seat", "foundry-build"]);
        }

        fn sandboxed_profiles() -> Vec<String> {
            let dir = tempfile::tempdir().unwrap();
            read_in(dir.path(), VERSION, "exit 1").unwrap();
            std::fs::read_to_string(dir.path().join("codex-sandboxed"))
                .unwrap()
                .lines()
                .map(|line| line.split(' ').nth(2).unwrap().to_owned())
                .collect()
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn it_runs_byte_for_byte_the_profile_a_build_gets_on_the_same_folders() {
            use crate::sessions::codex::tests::{beside_a_folder_above, build_profile};

            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let kept = root.join("kept");
            std::fs::write(&kept, "").unwrap();
            std::fs::write(
                root.join("build-check"),
                format!("cp \"$CODEX_HOME/$5.config.toml\" '{}'", kept.display()),
            )
            .unwrap();
            let user = root.join("user");
            let account = root.join("claude-accounts/one");
            let skill = user.join(".claude/skills/factory-build");
            for folder in [&account, &skill, &user.join(".ssh")] {
                std::fs::create_dir_all(folder).unwrap();
            }
            std::fs::write(account.join(".credentials.json"), "{}").unwrap();
            std::fs::write(skill.join("SKILL.md"), "Build it.").unwrap();
            let mut sources = of_user(user).unwrap();
            sources.accounts = vec![account.clone()];
            sources.names = vec!["box.tail1.ts.net".into()];
            sources.shared.machines = vec![foundry_proto::settings::Machine {
                id: foundry_proto::ids::MachineId::random(),
                name: "worker-one".into(),
                address: "100.64.0.9".into(),
                key: foundry_proto::hex::Hex::default(),
            }];
            let codex = vec![stand_in(&root, VERSION, "exit 1").display().to_string()];
            let home = root.join("data/codex-models");

            let read = read(
                &codex,
                &home,
                &Ok(sources.clone()),
                &Walk::default(),
                &FakeClock::new(),
            )
            .unwrap();

            assert_eq!(read.build.why, None);
            let ran = std::fs::read_to_string(&kept).unwrap();
            let gets = build_profile(&codex, &home, sources).unwrap();
            let of_this_test = |text: &str| -> String {
                let ours = |line: &&str| {
                    let path = line
                        .strip_prefix('"')
                        .and_then(|line| line.split_once("\" = "));
                    !path.is_some_and(|(path, _)| beside_a_folder_above(&root, Path::new(path)))
                };
                text.split_inclusive('\n').filter(ours).collect()
            };
            assert_eq!(of_this_test(&ran), of_this_test(&gets));
            let profile: toml::Table = ran.parse().unwrap();
            let bounds = &profile["permissions"]["foundry-build"];
            for host in ["100.64.0.9", "worker-one", "box.tail1.ts.net"] {
                let said = bounds["network"]["domains"].get(host);
                assert_eq!(said.and_then(|said| said.as_str()), Some("deny"), "{host}");
            }
            let credentials = account.join(".credentials.json").display().to_string();
            assert_eq!(bounds["filesystem"][&credentials].as_str(), Some("deny"));
            let told = profile["developer_instructions"].as_str().unwrap();
            assert!(told.contains("/lessons/"), "{told}");
            assert!(
                told.contains("This session may only read the file."),
                "{told}"
            );
            assert!(!told.contains("Append it"), "{told}");
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn what_it_must_deny_and_cannot_read_reports_no_build_with_the_reason() {
            let dir = tempfile::tempdir().unwrap();
            let codex = stand_in(dir.path(), VERSION, "exit 1");

            let read = read(
                &[codex.display().to_string()],
                &dir.path().join("home"),
                &Err("the store is closed".to_owned()),
                &Walk::default(),
                &FakeClock::new(),
            )
            .unwrap();

            assert!(read.seat.can);
            assert_eq!(read.build, no("the store is closed"));
            let ran = std::fs::read_to_string(dir.path().join("codex-sandboxed")).unwrap();
            assert!(!ran.contains("foundry-build"), "{ran}");
        }

        const LATE: &str = "the folders beside what a build must not read were not listed in";

        #[cfg(target_os = "linux")]
        #[test]
        fn folders_still_being_listed_for_the_last_check_report_no_build_and_keep_the_rest() {
            let dir = tempfile::tempdir().unwrap();
            let codex = stand_in(dir.path(), VERSION, "exit 1");
            let walk = Walk::default();
            let last = walk.blocking_lock();

            let read = read(
                &[codex.display().to_string()],
                &dir.path().join("home"),
                &of_user(dir.path().join("user")),
                &walk,
                &FakeClock::new(),
            )
            .unwrap();
            drop(last);

            assert!(read.seat.can);
            let why = format!("codex sandbox did not start: {LATE} 30 s");
            assert_eq!(read.build, no(&why));
        }

        #[test]
        fn a_look_that_hangs_is_left_and_no_second_one_starts_until_it_ends() {
            let walk = Walk::default();
            let (free, held) = channel::<()>();
            let late = Err(format!("{LATE} 0 s"));
            let limit = Duration::from_millis(50);

            let hung = walked(&walk, limit, move || {
                let _ = held.recv();
                Ok(1)
            });
            assert_eq!(hung, late);
            let second = walked(&walk, crate::process::PROBE_LIMIT, || -> Result<i32, _> {
                panic!("a second look started")
            });
            assert_eq!(second, Err(format!("{LATE} 30 s")));

            drop(free);
            drop(walk.blocking_lock());
            assert_eq!(walked(&walk, crate::process::PROBE_LIMIT, || Ok(2)), Ok(2));
        }

        #[test]
        fn a_look_that_panics_says_it_stopped_and_the_next_one_runs() {
            let walk = Walk::default();
            let stopped = walked(&walk, crate::process::PROBE_LIMIT, || -> Result<i32, _> {
                panic!("the look")
            });
            assert_eq!(stopped, Err("the look at the folders stopped".to_owned()));
            assert_eq!(walked(&walk, crate::process::PROBE_LIMIT, || Ok(2)), Ok(2));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_sandbox_that_fails_reports_no_build_with_its_last_line() {
            assert_eq!(
                build_when("echo first >&2; echo 'bwrap: no user namespace' >&2; exit 1"),
                no("codex sandbox exited with code 1: bwrap: no user namespace")
            );
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_long_reason_is_cut() {
            let build = build_when("printf '%0500d\\n' 7 >&2; exit 1");

            assert_eq!(build.why.unwrap().chars().count(), REASON_SHOWN);
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_codex_that_is_gone_when_the_sandbox_is_asked_reports_no_build_with_the_reason() {
            let dir = tempfile::tempdir().unwrap();
            let program = stood_in(dir.path()).display().to_string();
            std::fs::write(dir.path().join("seat-check"), format!("rm '{program}'")).unwrap();

            let read = read_in(dir.path(), VERSION, "exit 1").unwrap();

            assert!(read.seat.can);
            assert!(!read.build.can);
            let why = read.build.why.unwrap();
            assert!(why.starts_with("codex sandbox did not start: "), "{why}");
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_sandbox_that_gives_no_answer_is_stopped_and_reports_no_build() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("build-check"),
                format!("touch '{}/asked'; exec sleep 42", dir.path().display()),
            )
            .unwrap();
            let clock = std::sync::Arc::new(FakeClock::new());
            let codex = stand_in(dir.path(), VERSION, "exit 1");
            let command = vec![codex.display().to_string()];
            let (home, user) = (dir.path().join("home"), dir.path().join("user"));
            let reading = std::thread::spawn({
                let clock = clock.clone();
                move || read(&command, &home, &of_user(user), &Walk::default(), &*clock)
            });
            while !dir.path().join("asked").exists() && !reading.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            while !reading.is_finished() {
                clock.advance(crate::process::PROBE_LIMIT);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            assert_eq!(
                reading.join().unwrap().unwrap().build,
                no("codex sandbox did not finish in 30 s")
            );
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn a_user_with_no_home_folder_reports_no_build() {
            let dir = tempfile::tempdir().unwrap();
            let codex = stand_in(dir.path(), VERSION, "exit 1");

            let read = read(
                &[codex.display().to_string()],
                &dir.path().join("home"),
                &no_home(),
                &Walk::default(),
                &FakeClock::new(),
            )
            .unwrap();

            assert!(read.seat.can);
            assert_eq!(
                read.build,
                no(
                    "this user has no home folder, so the files a build must not read cannot be told"
                )
            );
        }
    }

    fn padded_to(size: usize) -> String {
        let padding = "i".repeat(size - PRINTED.len());
        let output = PRINTED.replacen("You are Codex.", &format!("You are Codex.{padding}"), 1);
        assert_eq!(output.len(), size);
        output
    }

    #[test]
    fn an_output_of_a_megabyte_and_one_of_8_mib_are_read_whole() {
        for size in [64 * 1024 + 1, 1_000_000, 8 * 1024 * 1024] {
            assert_eq!(models_of(&padded_to(size)), Ok(listed()), "{size} bytes");
        }
    }

    #[test]
    fn an_output_over_8_mib_is_no_list() {
        assert_eq!(
            models_of(&padded_to(8 * 1024 * 1024 + 1)),
            Err("codex debug models printed more than 8 MiB".to_owned())
        );
    }

    #[test]
    fn both_commands_run_with_the_folder_given_as_codex_home_and_it_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..2 {
            read_in(dir.path(), VERSION, "exit 1").unwrap();
            let mode = std::fs::metadata(&home).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            std::fs::remove_dir_all(&home).unwrap();
        }
        let home = home.display();
        let once = [format!("--version|{home}"), format!("debug models|{home}")];
        assert_eq!(calls(dir.path()), [once.clone(), once].concat());
    }

    #[test]
    fn a_folder_that_cannot_be_made_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("home"), "a file").unwrap();
        let error = read_in(dir.path(), VERSION, "exit 1").unwrap_err();
        assert!(error.contains("cannot make"), "{error}");
        assert_eq!(calls(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn the_arguments_before_are_kept_and_no_command_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let codex = stand_in(dir.path(), VERSION, "exit 1")
            .display()
            .to_string();
        let home = dir.path().join("home");
        read(
            &["sh".into(), codex, "extra".into()],
            &home,
            &no_home(),
            &Walk::default(),
            &FakeClock::new(),
        )
        .unwrap();
        let calls = calls(dir.path());
        assert!(calls[0].starts_with("extra --version|"), "{calls:?}");
        assert!(calls[1].starts_with("extra debug models|"), "{calls:?}");

        let error = read(&[], &home, &no_home(), &Walk::default(), &FakeClock::new()).unwrap_err();
        assert_eq!(error, "no codex command is set");
    }
}
