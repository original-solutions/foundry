use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::cli_version::{at_least, is_version};
use crate::file_stamp::FileStamp;
use crate::process::{PROBE_LIMIT, exit_code_within, stdout_within};

pub const OLDEST_VERSION: &str = "1.6.4";

const SSH_VAR: &str = "SSH_CONNECTION";
const STATUS: &[&str] = &["login", "--status"];
const STATUS_WITHIN: Duration = Duration::from_secs(10);
const ACCOUNT_SIGN_IN_FOLDER: &str = ".gemini/antigravity-cli";
const ACCOUNT_SIGN_IN_FILE: &str = "antigravity-oauth-token";
pub(crate) const VERSION_WITHIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgyEnv {
    pub signed_in: Option<bool>,
    pub ssh: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgyRead {
    pub version: String,
    pub models: Vec<String>,
}

pub async fn agy_env(agy: &[String]) -> AgyEnv {
    agy_env_within(agy, cfg!(target_os = "linux"), STATUS_WITHIN).await
}

async fn agy_env_within(agy: &[String], two_tries: bool, within: Duration) -> AgyEnv {
    let first = status_code(agy, false, within).await;
    if !two_tries {
        return AgyEnv {
            signed_in: signed_in(first),
            ssh: false,
        };
    }
    let second = match first {
        Some(0) => None,
        _ => status_code(agy, true, within).await,
    };
    after_two_tries(first, second)
}

fn after_two_tries(first: Option<i32>, second: Option<i32>) -> AgyEnv {
    if first == Some(0) {
        return AgyEnv {
            signed_in: Some(true),
            ssh: false,
        };
    }
    AgyEnv {
        signed_in: signed_in(second),
        ssh: true,
    }
}

fn signed_in(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

async fn status_code(agy: &[String], ssh: bool, within: Duration) -> Option<i32> {
    code_of(command(agy, STATUS, ssh), within).await
}

async fn code_of(command: Option<Command>, within: Duration) -> Option<i32> {
    let Some(mut command) = command else {
        return unchecked("no agy command is set");
    };
    match exit_code_within(&mut command, within).await {
        Ok(code @ (0 | 1)) => Some(code),
        Ok(code) => {
            unchecked::<i32>(&format!("exit code {code}"));
            Some(code)
        }
        Err(case) => unchecked(case),
    }
}

fn unchecked<T>(case: &str) -> Option<T> {
    tracing::warn!("Antigravity's sign-in could not be checked: {case}");
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountEnv {
    set: Vec<(&'static str, String)>,
    unset: &'static [&'static str],
}

impl AccountEnv {
    pub fn argv(&self) -> Vec<String> {
        let unset = self.unset.iter().flat_map(|name| ["-u", name]);
        let set = self
            .set
            .iter()
            .map(|(name, value)| format!("{name}={value}"));
        std::iter::once("env")
            .chain(unset)
            .map(str::to_owned)
            .chain(set)
            .collect()
    }

    fn apply(&self, command: &mut Command) {
        for name in self.unset {
            command.env_remove(name);
        }
        command.envs(self.set.iter().map(|(name, value)| (name, value)));
    }
}

pub fn account_env(home: &str) -> AccountEnv {
    account_env_on(home, cfg!(target_os = "linux"))
}

fn account_env_on(home: &str, linux: bool) -> AccountEnv {
    let home = ("HOME", home.to_owned());
    if linux {
        AccountEnv {
            set: vec![home, (SSH_VAR, "1".to_owned())],
            unset: &["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"],
        }
    } else {
        AccountEnv {
            set: vec![home],
            unset: &[SSH_VAR],
        }
    }
}

pub async fn account_signed_in(agy: &[String], home: &str) -> Option<bool> {
    account_signed_in_within(agy, home, &account_env(home), STATUS_WITHIN).await
}

async fn account_signed_in_within(
    agy: &[String],
    home: &str,
    env: &AccountEnv,
    within: Duration,
) -> Option<bool> {
    let command = command(agy, STATUS, false).map(|mut command| {
        env.apply(&mut command);
        command
    });
    if !signed_in(code_of(command, within).await)? {
        return Some(false);
    }
    let home = Path::new(home).to_owned();
    match tokio::task::spawn_blocking(move || account_sign_ins(&home)).await {
        Ok(Ok(kept)) => Some(!kept.0.is_empty()),
        Ok(Err(error)) => unchecked(&format!("its folder could not be read: {}", error.kind())),
        Err(_) => unchecked("its folder could not be read"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSignIns(BTreeMap<OsString, FileStamp>);

impl AccountSignIns {
    pub fn new_since(&self, before: &Self) -> bool {
        !self.0.is_empty() && self != before
    }

    pub fn lost_since(&self, before: &Self) -> bool {
        self.0.is_empty() && !before.0.is_empty()
    }
}

pub fn account_sign_ins(home: &Path) -> io::Result<AccountSignIns> {
    let entries = match std::fs::read_dir(home.join(ACCOUNT_SIGN_IN_FOLDER)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AccountSignIns::default());
        }
        entries => entries?,
    };
    let mut kept = BTreeMap::new();
    let mut unread = None;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(ACCOUNT_SIGN_IN_FILE) {
            continue;
        }
        match std::fs::metadata(entry.path()) {
            Ok(file) if file.is_file() && file.len() > 0 => {
                kept.insert(name, FileStamp::of(&file));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => unread = Some(error),
            _ => {}
        }
    }
    match unread {
        Some(error) if kept.is_empty() => Err(error),
        _ => Ok(AccountSignIns(kept)),
    }
}

pub async fn agy_version(agy: &[String]) -> Option<String> {
    version_within(agy, false, VERSION_WITHIN)
        .await
        .inspect_err(|why| tracing::warn!("Antigravity's version could not be checked: {why}"))
        .ok()
}

async fn version_within(agy: &[String], ssh: bool, within: Duration) -> Result<String, String> {
    printed(agy, "--version", ssh, within)
        .await?
        .split_whitespace()
        .find(|word| is_version(word))
        .map(str::to_owned)
        .ok_or_else(|| "agy --version printed no version".to_owned())
}

pub async fn agy_read(agy: &[String], env: &AgyEnv) -> Result<AgyRead, String> {
    agy_read_within(agy, env, PROBE_LIMIT).await
}

async fn agy_read_within(
    agy: &[String],
    env: &AgyEnv,
    within: Duration,
) -> Result<AgyRead, String> {
    let version = version_within(agy, env.ssh, within).await?;
    let models = match printed(agy, "models", env.ssh, within).await {
        Ok(printed) => printed.lines().filter_map(model_id).collect(),
        Err(why) => {
            tracing::warn!("Antigravity's models could not be read: {why}");
            Vec::new()
        }
    };
    Ok(AgyRead { version, models })
}

fn model_id(line: &str) -> Option<String> {
    let (id, _) = line.split_once('\t')?;
    let named = !id.is_empty() && !id.contains(|c: char| c == '@' || c.is_whitespace());
    named.then(|| id.to_owned())
}

async fn printed(
    agy: &[String],
    asked: &str,
    ssh: bool,
    within: Duration,
) -> Result<String, String> {
    let mut command = command(agy, &[asked], ssh).ok_or("no agy command is set")?;
    stdout_within(&format!("agy {asked}"), &mut command, within).await
}

fn command(agy: &[String], last: &[&str], ssh: bool) -> Option<Command> {
    let (program, args) = agy.split_first()?;
    let mut command = Command::new(program);
    command.args(args).args(last).stdin(Stdio::null());
    if ssh {
        command.env(SSH_VAR, "1");
    } else {
        command.env_remove(SSH_VAR);
    }
    Some(command)
}

pub fn in_folder(folder: String) -> Vec<String> {
    in_folder_as(folder, cfg!(target_os = "linux"))
}

fn in_folder_as(folder: String, over_ssh: bool) -> Vec<String> {
    let script = if over_ssh {
        "cd \"$0\" && exec \"$@\""
    } else {
        "unset SSH_CONNECTION; cd \"$0\" && exec \"$@\""
    };
    vec!["sh".to_owned(), "-c".to_owned(), script.to_owned(), folder]
}

pub fn new_enough(version: &str) -> bool {
    at_least(version, OLDEST_VERSION)
}

#[cfg(test)]
mod stand_in {
    use std::path::{Path, PathBuf};

    pub(super) struct StandIn {
        dir: tempfile::TempDir,
    }

    impl StandIn {
        pub(super) fn new(script: &str) -> Self {
            let stand_in = Self {
                dir: tempfile::tempdir().unwrap(),
            };
            let path = stand_in.path("agy");
            std::fs::write(
                &path,
                format!(
                    "cd \"$(dirname \"$0\")\" || exit 70\nprintf '%s|%s\\n' \"$*\" \"${{SSH_CONNECTION-unset}}\" >> calls\n{script}\n"
                ),
            )
            .unwrap();
            stand_in
        }

        pub(super) fn answering(version: &str, models: &str) -> Self {
            Self::new(&format!(
                "case \"$*\" in\n--version) {version} ;;\nmodels) {models} ;;\n*) exit 64 ;;\nesac"
            ))
        }

        pub(super) fn command(&self) -> Vec<String> {
            vec![
                "/bin/sh".to_owned(),
                self.path("agy").to_string_lossy().into_owned(),
            ]
        }

        pub(super) fn path(&self, name: &str) -> PathBuf {
            Path::new(self.dir.path()).join(name)
        }

        pub(super) fn lines(&self, name: &str) -> Vec<String> {
            std::fs::read_to_string(self.path(name))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }
}

#[cfg(test)]
mod sign_in_status {
    use super::stand_in::StandIn;
    use super::*;

    const WITHOUT: &str = "login --status|unset";
    const WITH: &str = "login --status|1";

    fn env(signed_in: Option<bool>, ssh: bool) -> AgyEnv {
        AgyEnv { signed_in, ssh }
    }

    fn exits(without: &str, with: &str) -> StandIn {
        StandIn::new(&format!(
            "if [ -z \"${{SSH_CONNECTION+set}}\" ]; then {without}; else {with}; fi"
        ))
    }

    #[test]
    fn two_tries_give_the_first_when_it_is_signed_in_and_otherwise_the_second() {
        let (signed_in, signed_out) = (env(Some(true), true), env(Some(false), true));
        let not_known = env(None, true);
        for first in [Some(1), Some(7), None] {
            for (second, wanted) in [
                (Some(0), signed_in),
                (Some(1), signed_out),
                (Some(7), not_known),
                (None, not_known),
            ] {
                assert_eq!(
                    after_two_tries(first, second),
                    wanted,
                    "{first:?} then {second:?}"
                );
            }
        }
        for second in [Some(0), Some(1), Some(7), None] {
            assert_eq!(
                after_two_tries(Some(0), second),
                env(Some(true), false),
                "0 then {second:?}"
            );
        }
    }

    #[test]
    fn signed_out_and_then_no_answer_is_not_known_with_the_ssh_variable() {
        assert_eq!(after_two_tries(Some(1), None), env(None, true));
    }

    #[tokio::test]
    async fn a_first_try_that_is_signed_in_is_the_only_one() {
        let agy = exits("exit 0", "exit 1");
        assert_eq!(
            agy_env_within(&agy.command(), true, STATUS_WITHIN).await,
            env(Some(true), false)
        );
        assert_eq!(agy.lines("calls"), [WITHOUT]);
    }

    #[tokio::test]
    async fn a_first_try_that_is_not_signed_in_is_followed_by_one_with_the_ssh_variable() {
        for (without, with, wanted) in [
            ("exit 1", "exit 0", Some(true)),
            ("exit 1", "exit 1", Some(false)),
            ("exit 1", "exit 7", None),
            ("exit 7", "exit 0", Some(true)),
            ("kill -9 $$", "exit 1", Some(false)),
            ("exit 1", "kill -9 $$", None),
        ] {
            let agy = exits(without, with);
            assert_eq!(
                agy_env_within(&agy.command(), true, STATUS_WITHIN).await,
                env(wanted, true),
                "{without} then {with}"
            );
            assert_eq!(agy.lines("calls"), [WITHOUT, WITH], "{without} then {with}");
        }
    }

    #[tokio::test]
    async fn one_try_is_the_answer_and_never_has_the_ssh_variable() {
        for (without, wanted) in [
            ("exit 0", Some(true)),
            ("exit 1", Some(false)),
            ("exit 7", None),
            ("kill -9 $$", None),
        ] {
            let agy = exits(without, "exit 0");
            assert_eq!(
                agy_env_within(&agy.command(), false, STATUS_WITHIN).await,
                env(wanted, false),
                "{without}"
            );
            assert_eq!(agy.lines("calls"), [WITHOUT], "{without}");
        }
    }

    #[tokio::test]
    async fn linux_tries_twice_and_macos_once() {
        let agy = exits("exit 1", "exit 0");
        let (wanted, calls) = if cfg!(target_os = "macos") {
            (env(Some(false), false), vec![WITHOUT])
        } else {
            (env(Some(true), true), vec![WITHOUT, WITH])
        };
        assert_eq!(agy_env(&agy.command()).await, wanted);
        assert_eq!(agy.lines("calls"), calls);
    }

    #[test]
    fn the_ssh_variable_is_taken_out_or_set_to_one() {
        for (ssh, wanted) in [(false, None), (true, Some("1"))] {
            let command = command(&["agy".to_owned()], &["models"], ssh).unwrap();
            let set: Vec<_> = command.as_std().get_envs().collect();
            assert_eq!(
                set,
                [("SSH_CONNECTION".as_ref(), wanted.map(std::ffi::OsStr::new))]
            );
        }
    }

    #[tokio::test]
    async fn an_agy_that_cannot_start_is_not_known() {
        for agy in [vec![], vec!["/nonexistent/agy".to_owned()]] {
            assert_eq!(
                agy_env_within(&agy, true, STATUS_WITHIN).await,
                env(None, true),
                "{agy:?}"
            );
            assert_eq!(
                agy_env_within(&agy, false, STATUS_WITHIN).await,
                env(None, false),
                "{agy:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_words_of_the_agy_command_come_before_its_arguments() {
        let agy = exits("exit 0", "exit 0");
        let mut command = agy.command();
        command.push("--first".to_owned());
        agy_env_within(&command, true, STATUS_WITHIN).await;
        assert_eq!(agy.lines("calls"), ["--first login --status|unset"]);
    }

    #[test]
    fn each_try_has_ten_seconds() {
        assert_eq!(STATUS_WITHIN, Duration::from_secs(10));
    }
}

#[cfg(test)]
mod sign_in_folder {
    use super::*;

    fn seen(argv: &[String], folder: &std::path::Path) -> String {
        let print = "printf '%s|%s|%s' \"$PWD\" \"${SSH_CONNECTION-unset}\" \"$*\"";
        let output = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .args(["sh", "-c", print, "agy", "--first", "two words"])
            .env(SSH_VAR, "inherited")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let printed = String::from_utf8(output.stdout).unwrap();
        printed
            .strip_prefix(&folder.display().to_string())
            .unwrap_or_else(|| panic!("not in {}: {printed}", folder.display()))
            .to_owned()
    }

    #[test]
    fn a_command_runs_in_the_folder_and_only_over_ssh_keeps_the_ssh_variable() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("it's a folder");
        std::fs::create_dir(&folder).unwrap();
        let name = folder.display().to_string();

        for (over_ssh, wanted) in [
            (true, "|inherited|--first two words"),
            (false, "|unset|--first two words"),
        ] {
            let argv = in_folder_as(name.clone(), over_ssh);
            assert_eq!(seen(&argv, &folder), wanted, "over ssh: {over_ssh}");
        }
        let here = if cfg!(target_os = "linux") {
            "|inherited|--first two words"
        } else {
            "|unset|--first two words"
        };
        assert_eq!(seen(&in_folder(name), &folder), here);
    }
}

#[cfg(test)]
mod version_and_models {
    use super::stand_in::StandIn;
    use super::*;

    const VERSION: &str = "echo 1.6.4";
    const MODELS: &str = r"printf 'gemini-4-neon-low\tGemini 4 Neon (Low)\ngemini-4-pro-high\tGemini 4 Pro (High)\n'";

    const PLAIN: AgyEnv = AgyEnv {
        signed_in: Some(true),
        ssh: false,
    };

    async fn read(version: &str, models: &str) -> Result<AgyRead, String> {
        agy_read(&StandIn::answering(version, models).command(), &PLAIN).await
    }

    fn found(version: &str, models: &[&str]) -> Result<AgyRead, String> {
        Ok(AgyRead {
            version: version.to_owned(),
            models: models.iter().map(|id| (*id).to_owned()).collect(),
        })
    }

    #[tokio::test]
    async fn the_version_and_the_first_column_of_the_models_are_read() {
        assert_eq!(
            read(VERSION, MODELS).await,
            found("1.6.4", &["gemini-4-neon-low", "gemini-4-pro-high"])
        );
    }

    #[tokio::test]
    async fn both_commands_run_as_the_sign_in_check_found() {
        for (ssh, value) in [(false, "unset"), (true, "1")] {
            let agy = StandIn::answering(VERSION, MODELS);
            let env = AgyEnv {
                signed_in: None,
                ssh,
            };
            agy_read(&agy.command(), &env).await.unwrap();
            assert_eq!(
                agy.lines("calls"),
                [format!("--version|{value}"), format!("models|{value}")]
            );
        }
    }

    #[tokio::test]
    async fn the_version_is_found_among_other_words() {
        for (version, wanted) in [
            ("echo 'agy 1.7.0'", "1.7.0"),
            ("echo 'agy version 1.7.0-beta.2 (linux)'", "1.7.0-beta.2"),
            ("echo 1.7.0; echo 'update to 1.8.0'", "1.7.0"),
        ] {
            assert_eq!(read(version, "exit 1").await, found(wanted, &[]));
        }
    }

    #[tokio::test]
    async fn models_that_fail_or_print_nothing_leave_the_version() {
        for models in [
            "exit 0".to_owned(),
            "exit 1".to_owned(),
            "kill -9 $$".to_owned(),
            format!("{MODELS}; exit 2"),
            format!("{MODELS} >&2"),
            "echo 'Sign in to see the models'".to_owned(),
        ] {
            assert_eq!(
                read(VERSION, &models).await,
                found("1.6.4", &[]),
                "{models}"
            );
        }
    }

    #[tokio::test]
    async fn a_line_that_starts_with_no_id_is_passed_over() {
        let models = r"printf 'Models:\n\tNo id\nSigned in as\tyou\na@example.com\tyou\ngemini-4-neon-low\tNeon\tNew\n'";
        assert_eq!(
            read(VERSION, models).await,
            found("1.6.4", &["gemini-4-neon-low"])
        );
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_read_is_an_error_and_the_models_are_not_asked_for() {
        for (version, wanted) in [
            ("echo 1.6.4; exit 3", "agy --version exited with code 3"),
            ("kill -9 $$", "agy --version was stopped by a signal"),
            ("exit 0", "agy --version printed no version"),
            ("echo 'agy 1.6'", "agy --version printed no version"),
            ("echo 1.6.4 >&2", "agy --version printed no version"),
        ] {
            let agy = StandIn::answering(version, MODELS);
            assert_eq!(
                agy_read(&agy.command(), &PLAIN).await,
                Err(wanted.to_owned()),
                "{version}"
            );
            assert_eq!(agy.lines("calls").len(), 1, "{version}");
        }
    }

    #[tokio::test]
    async fn an_agy_that_cannot_start_is_an_error() {
        assert_eq!(
            agy_read(&[], &PLAIN).await,
            Err("no agy command is set".to_owned())
        );
        assert_eq!(
            agy_read(&["/nonexistent/agy".to_owned()], &PLAIN).await,
            Err("agy --version did not start".to_owned())
        );
    }

    #[test]
    fn one_point_six_point_four_is_the_oldest_version() {
        assert_eq!(OLDEST_VERSION, "1.6.4");
        for new in ["1.6.4", "1.6.10", "2.0.0", "1.7.0-beta.2", "1.6.4+5"] {
            assert!(new_enough(new), "{new}");
        }
        for old in ["1.6.3", "1.5.10", "0.9.9", "1.6.4-beta.2", "", "1.7", "new"] {
            assert!(!new_enough(old), "{old}");
        }
    }
}

#[cfg(test)]
mod dropped_text {
    use super::stand_in::StandIn;
    use super::*;
    use crate::test_log::Logged;

    const EMAIL: &str = "someone@example.com";

    #[tokio::test]
    async fn an_email_address_on_both_outputs_is_in_no_answer_error_or_log_line() {
        let logged = Logged::everywhere();
        let says = format!(
            r"printf 'Signed in as {EMAIL}\n{EMAIL}\t{EMAIL}\n'; printf 'Signed in as {EMAIL}\n{EMAIL}\t{EMAIL}\n' >&2"
        );
        for end in ["exit 0", "exit 1", "exit 7", "kill -9 $$"] {
            let agy = StandIn::new(&format!("{says}; {end}"));
            for two_tries in [false, true] {
                let env = agy_env_within(&agy.command(), two_tries, STATUS_WITHIN).await;
                assert!(!format!("{env:?}").contains(EMAIL), "{end}");
                let error = agy_read(&agy.command(), &env).await.unwrap_err();
                assert!(!error.contains(EMAIL), "{end}: {error}");
            }
            let agy = StandIn::answering("echo 1.6.4", &format!("{says}; {end}"));
            let env = AgyEnv {
                signed_in: Some(true),
                ssh: false,
            };
            assert_eq!(
                agy_read(&agy.command(), &env).await,
                Ok(AgyRead {
                    version: "1.6.4".to_owned(),
                    models: vec![],
                }),
                "{end}"
            );
        }
        let text = logged.text();
        assert!(
            text.contains("Antigravity's sign-in could not be checked: exit code 7"),
            "{text}"
        );
        assert!(
            text.contains("Antigravity's models could not be read: agy models exited with code 7"),
            "{text}"
        );
        assert!(!text.contains(EMAIL), "{text}");
    }
}

#[cfg(test)]
mod limits {
    use std::time::Instant;

    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use super::stand_in::StandIn;
    use super::*;

    const LIMITS: [Duration; 4] = [
        Duration::from_millis(400),
        Duration::from_millis(800),
        Duration::from_millis(1600),
        Duration::from_millis(3200),
    ];

    const HANGS: &str = "sleep 61.353 & echo $! >> pids; echo $$ >> pids; exec sleep 61.354";

    fn all_gone(agy: &StandIn) -> bool {
        let pids: Vec<Pid> = agy
            .lines("pids")
            .iter()
            .map(|pid| Pid::from_raw(pid.parse().unwrap()))
            .collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        let left = || pids.iter().any(|pid| kill(*pid, None).is_ok());
        while left() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let gone = !left();
        for pid in &pids {
            let _ = kill(*pid, Signal::SIGKILL);
        }
        gone
    }

    #[tokio::test]
    async fn a_sign_in_check_that_hangs_is_killed_with_every_process_it_started() {
        for limit in LIMITS {
            let agy = StandIn::new(HANGS);
            let started = Instant::now();
            let env = agy_env_within(&agy.command(), true, limit).await;
            assert!(started.elapsed() < Duration::from_secs(30));
            let pids = agy.lines("pids").len();
            assert!(all_gone(&agy), "a process outlived the limit of {limit:?}");
            assert_eq!(
                env,
                AgyEnv {
                    signed_in: None,
                    ssh: true
                }
            );
            if pids == 4 {
                return;
            }
        }
        panic!("no run of the stand-in started its processes within {LIMITS:?}");
    }

    #[tokio::test]
    async fn a_version_or_models_that_hang_are_killed_with_every_process_they_started() {
        let env = AgyEnv {
            signed_in: Some(true),
            ssh: false,
        };
        let models_hang = Ok(AgyRead {
            version: "1.6.4".to_owned(),
            models: vec![],
        });
        let version_hangs = Err("agy --version did not finish in time".to_owned());
        for (version, models, wanted) in [
            ("echo 1.6.4", HANGS, models_hang),
            (HANGS, "exit 0", version_hangs),
        ] {
            let mut hung = false;
            for limit in LIMITS {
                let agy = StandIn::answering(version, models);
                let started = Instant::now();
                let read = agy_read_within(&agy.command(), &env, limit).await;
                assert!(started.elapsed() < Duration::from_secs(30));
                let pids = agy.lines("pids").len();
                assert!(all_gone(&agy), "a process outlived the limit of {limit:?}");
                if pids == 2 {
                    assert_eq!(read, wanted);
                    hung = true;
                    break;
                }
            }
            assert!(hung, "no run started its processes within {LIMITS:?}");
        }
    }
}

#[cfg(test)]
mod added_accounts {
    use std::os::unix::fs::PermissionsExt;
    use std::time::UNIX_EPOCH;

    use super::stand_in::StandIn;
    use super::*;
    use crate::test_log::Logged;

    const EMAIL: &str = "someone@example.com";
    const SEEN: &str = "printf '%s|%s|%s|%s\\n' \"${HOME-unset}\" \"${SSH_CONNECTION-unset}\" \"${DBUS_SESSION_BUS_ADDRESS-unset}\" \"${XDG_RUNTIME_DIR-unset}\" >> seen";

    struct Home(tempfile::TempDir);

    impl Home {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn holding(files: &[(&str, &str)]) -> Self {
            let home = Self::new();
            std::fs::create_dir_all(home.folder()).unwrap();
            for (name, text) in files {
                std::fs::write(home.folder().join(name), text).unwrap();
            }
            home
        }

        fn folder(&self) -> std::path::PathBuf {
            self.0.path().join(".gemini/antigravity-cli")
        }

        fn text(&self) -> &str {
            self.0.path().to_str().unwrap()
        }

        async fn read(&self, script: &str) -> Option<bool> {
            account_signed_in(&StandIn::new(script).command(), self.text()).await
        }
    }

    fn over(mut command: std::process::Command) -> String {
        command
            .env("HOME", "/the/person")
            .env("SSH_CONNECTION", "the daemon's own")
            .env("DBUS_SESSION_BUS_ADDRESS", "a bus")
            .env("XDG_RUNTIME_DIR", "a folder");
        let output = command.output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn each_system_sets_and_unsets_the_variables_that_keep_sign_ins_apart() {
        let linux = account_env_on("/accounts/one", true);
        assert_eq!(
            linux.argv(),
            [
                "env",
                "-u",
                "DBUS_SESSION_BUS_ADDRESS",
                "-u",
                "XDG_RUNTIME_DIR",
                "HOME=/accounts/one",
                "SSH_CONNECTION=1",
            ]
        );
        let macos = account_env_on("/accounts/one", false);
        assert_eq!(
            macos.argv(),
            ["env", "-u", "SSH_CONNECTION", "HOME=/accounts/one"]
        );
        let here = if cfg!(target_os = "linux") {
            linux
        } else {
            macos
        };
        assert_eq!(account_env("/accounts/one"), here);
    }

    #[test]
    fn a_terminal_gets_the_environment_and_keeps_the_rest_of_its_own() {
        for (linux, wanted) in [
            (true, "/accounts/a b|1|unset|unset\n"),
            (false, "/accounts/a b|unset|a bus|a folder\n"),
        ] {
            let argv = account_env_on("/accounts/a b", linux).argv();
            let mut command = std::process::Command::new(&argv[0]);
            command
                .args(&argv[1..])
                .args(["sh", "-c", SEEN.trim_end_matches(" >> seen")]);
            assert_eq!(over(command), wanted);
        }
    }

    #[tokio::test]
    async fn the_status_check_gets_the_environment_and_the_machines_own_login_does_not() {
        let home = Home::new();
        for (linux, ssh) in [(true, "1"), (false, "unset")] {
            let agy = StandIn::new(&format!("{SEEN}; exit 0"));
            let env = account_env_on(home.text(), linux);
            account_signed_in_within(&agy.command(), home.text(), &env, STATUS_WITHIN).await;
            assert_eq!(agy.lines("calls"), [format!("login --status|{ssh}")]);
            let seen = agy.lines("seen").remove(0);
            assert!(
                seen.starts_with(&format!("{}|{ssh}|", home.text())),
                "{seen}"
            );
            assert!(!linux || seen.ends_with("|unset|unset"), "{seen}");

            let agy = StandIn::new(&format!("{SEEN}; exit 1"));
            agy_env_within(&agy.command(), linux, STATUS_WITHIN).await;
            let own = |name: &str| std::env::var(name).unwrap_or_else(|_| "unset".to_owned());
            let as_before = |ssh: &str| {
                let rest = ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"].map(own);
                format!("{}|{ssh}|{}", own("HOME"), rest.join("|"))
            };
            let tries: &[&str] = if linux { &["unset", "1"] } else { &["unset"] };
            let wanted: Vec<String> = tries.iter().map(|ssh| as_before(ssh)).collect();
            assert_eq!(agy.lines("seen"), wanted);
        }
    }

    #[tokio::test]
    async fn ready_needs_exit_code_zero_and_a_sign_in_file_that_is_not_empty() {
        for name in [
            "antigravity-oauth-token",
            "antigravity-oauth-token-unified",
            "antigravity-oauth-token-of-a-later-agy",
        ] {
            let home = Home::holding(&[(name, "a sign-in")]);
            assert_eq!(home.read("exit 0").await, Some(true), "{name}");
            assert_eq!(home.read("exit 1").await, Some(false), "{name}");
        }
        for files in [
            &[][..],
            &[("antigravity-oauth-token-unified-session", "")],
            &[("settings.json", "{}"), ("my-antigravity-oauth-token", "x")],
        ] {
            let home = Home::holding(files);
            assert_eq!(home.read("exit 0").await, Some(false), "{files:?}");
        }
        assert_eq!(Home::new().read("exit 0").await, Some(false));
        let home = Home::new();
        std::fs::create_dir_all(home.folder().join("antigravity-oauth-token/full")).unwrap();
        assert_eq!(home.read("exit 0").await, Some(false));
    }

    #[tokio::test]
    async fn an_empty_session_file_does_not_hide_the_sign_in_beside_it() {
        let home = Home::holding(&[
            ("antigravity-oauth-token-unified-session", ""),
            ("antigravity-oauth-token-unified", "a sign-in"),
        ]);
        assert_eq!(home.read("exit 0").await, Some(true));
    }

    #[tokio::test]
    async fn the_sign_in_file_is_never_opened() {
        let home = Home::holding(&[("antigravity-oauth-token-unified", "a sign-in")]);
        let file = home.folder().join("antigravity-oauth-token-unified");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o000)).unwrap();
        assert!(
            std::fs::read(&file).is_err(),
            "the test must not run as root"
        );
        assert_eq!(home.read("exit 0").await, Some(true));
    }

    #[test]
    fn a_login_replaced_by_one_of_the_same_size_is_a_new_one() {
        let token = "antigravity-oauth-token-unified";
        let home = Home::holding(&[(token, "one login")]);
        let file = home.folder().join(token);
        let dated = |path: &Path, millis: u64| {
            let at = UNIX_EPOCH + Duration::from_millis(millis);
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(at).unwrap();
        };
        let look = || account_sign_ins(home.0.path()).unwrap();
        dated(&file, 1_000_000);
        let first = look();
        assert!(!look().new_since(&first), "an untouched file");

        let beside = home.folder().join("written-beside");
        std::fs::write(&beside, "two login").unwrap();
        dated(&beside, 1_000_000);
        std::fs::rename(&beside, &file).unwrap();
        let renamed = look();
        assert!(renamed.new_since(&first), "another file of the same time");

        for millis in [1_000_000, 1_000_005, 1_001_000] {
            dated(&file, 1_000_000);
            let before = look();
            assert!(!look().new_since(&before), "an untouched file");
            std::thread::sleep(Duration::from_millis(20));
            std::fs::write(&file, "six login").unwrap();
            dated(&file, millis);
            assert!(look().new_since(&before), "written in place at {millis}");
        }
    }

    #[test]
    fn a_token_file_whose_mode_is_set_again_counts_as_a_new_login() {
        let token = "antigravity-oauth-token-unified";
        let home = Home::holding(&[(token, "one login")]);
        let file = home.folder().join(token);
        let look = || account_sign_ins(home.0.path()).unwrap();
        let before = look();
        assert!(!look().new_since(&before), "an untouched file");

        std::thread::sleep(Duration::from_millis(20));
        let same = std::fs::metadata(&file).unwrap().permissions();
        std::fs::set_permissions(&file, same).unwrap();

        assert!(look().new_since(&before));
        assert!(!look().lost_since(&before));
    }

    #[tokio::test]
    async fn any_other_answer_or_none_is_not_known_and_says_nothing_of_the_person() {
        let logged = Logged::everywhere();
        let home = Home::holding(&[("antigravity-oauth-token-unified", "a sign-in")]);
        let says = format!("echo 'Signed in as {EMAIL}'; echo {EMAIL} >&2");
        for end in ["exit 2", "exit 130", "kill -9 $$"] {
            assert_eq!(home.read(&format!("{says}; {end}")).await, None, "{end}");
        }
        for missing in [vec![], vec![home.text().to_owned() + "/no-agy"]] {
            assert_eq!(account_signed_in(&missing, home.text()).await, None);
        }
        let hangs = StandIn::new("exec sleep 61.357");
        let env = account_env(home.text());
        let within = Duration::from_millis(200);
        let read = account_signed_in_within(&hangs.command(), home.text(), &env, within).await;
        assert_eq!(read, None);
        let file = Home::new();
        std::fs::create_dir_all(file.0.path().join(".gemini")).unwrap();
        std::fs::write(file.folder(), "not a folder").unwrap();
        assert_eq!(file.read("exit 0").await, None);
        let text = logged.text();
        assert!(
            text.contains(
                "Antigravity's sign-in could not be checked: its folder could not be read"
            ),
            "{text}"
        );
        assert!(!text.contains(EMAIL), "{text}");
    }
}
