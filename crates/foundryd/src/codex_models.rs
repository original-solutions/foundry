use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::Command;

use foundry_proto::factory::AgentHeldModel;
use foundry_proto::settings::is_effort;
use serde::Deserialize;

use crate::clock::Clock;
use crate::process::{PROBE_LIMIT, Ran, ran, run_bounded};
use crate::sessions::claude::ClaudeVersion;

pub(crate) const CODEX_READ_HOME: &str = "codex-models";

const MODELS_OUTPUT: usize = 8 * 1024 * 1024;
const LINE_SHOWN: usize = 100;
const REASON_SHOWN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexRead {
    pub(crate) version: String,
    pub(crate) models: Result<Vec<AgentHeldModel>, String>,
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

pub(crate) fn read(codex: &[String], home: &Path, clock: &dyn Clock) -> Result<CodexRead, String> {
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
    })
}

fn private(folder: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))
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
    let (stdout, truncated) = match run_bounded(command, PROBE_LIMIT, MODELS_OUTPUT, clock, None) {
        Ran::Exit {
            code: Some(0),
            stdout,
            truncated,
            ..
        } => (stdout, truncated),
        Ran::Exit { code, stderr, .. } => {
            let code = code.map_or_else(
                || "was killed by a signal".to_owned(),
                |code| format!("exited with code {code}"),
            );
            let stderr = String::from_utf8_lossy(&stderr);
            return Err(match stderr.lines().rfind(|line| !line.trim().is_empty()) {
                Some(line) => format!("{WHAT} {code}: {}", line.trim()),
                None => format!("{WHAT} {code}"),
            });
        }
        Ran::TimedOut => {
            return Err(format!(
                "{WHAT} did not finish in {} s",
                PROBE_LIMIT.as_secs()
            ));
        }
        Ran::NotStarted(error) => return Err(format!("{WHAT} did not start: {error}")),
    };
    let printed: Printed = serde_json::from_slice(&stdout).map_err(|error| {
        if truncated {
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

    pub(crate) fn stand_in(dir: &Path, version: &str, models: &str) -> PathBuf {
        let path = dir.join("codex-under-test");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$*\" \"$CODEX_HOME\" >> '{}'\ncase \"$*\" in\n*--version) {version} ;;\n*'debug models') {models} ;;\n*) exit 64 ;;\nesac\n",
                dir.join("codex-calls").display()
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

    fn read_in(dir: &Path, version: &str, models: &str) -> Result<CodexRead, String> {
        let codex = stand_in(dir, version, models);
        read(
            &[codex.display().to_string()],
            &dir.join("home"),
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
            move || read(&command, &home, &*clock)
        });
        while calls(dir.path()).len() < 2 && !reading.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        while !reading.is_finished() {
            clock.advance(crate::process::PROBE_LIMIT);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            reading.join().unwrap(),
            Ok(CodexRead {
                version: "0.179.0".into(),
                models: Err("codex debug models did not finish in 30 s".into()),
            })
        );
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
            std::fs::remove_dir(&home).unwrap();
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
            &FakeClock::new(),
        )
        .unwrap();
        let calls = calls(dir.path());
        assert!(calls[0].starts_with("extra --version|"), "{calls:?}");
        assert!(calls[1].starts_with("extra debug models|"), "{calls:?}");

        let error = read(&[], &home, &FakeClock::new()).unwrap_err();
        assert_eq!(error, "no codex command is set");
    }
}
