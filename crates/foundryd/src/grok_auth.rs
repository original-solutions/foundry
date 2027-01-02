use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use foundry_proto::factory::AccountStatus;
use tokio::process::Command;

use crate::cli_version::{at_least, is_version};
use crate::process::{PROBE_LIMIT, stdout_within};

pub const OLDEST_VERSION: &str = "1.0.116";

const SIGN_IN_FILE: &str = "auth.json";
const EMPTY_SIGN_IN: u64 = 2;
const NO_SIGN_IN: &str = "You are not authenticated.";
const MODELS_HEADING: &str = "Available models:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignInFile {
    inode: u64,
    changed: (i64, i64),
    bytes: u64,
}

impl SignInFile {
    pub fn holds_a_sign_in(&self) -> bool {
        self.bytes > EMPTY_SIGN_IN
    }
}

pub fn sign_in_file(folder: &Path) -> io::Result<Option<SignInFile>> {
    match std::fs::metadata(folder.join(SIGN_IN_FILE)) {
        Ok(file) => Ok(Some(SignInFile {
            inode: file.ino(),
            changed: (file.mtime(), file.mtime_nsec()),
            bytes: file.len(),
        })),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn signed_in(before: Option<SignInFile>, now: Option<SignInFile>, code: Option<i32>) -> bool {
    code == Some(0) && new_sign_in(before, now)
}

pub fn new_sign_in(before: Option<SignInFile>, now: Option<SignInFile>) -> bool {
    now != before && now.is_some_and(|file| file.holds_a_sign_in())
}

pub fn lost_sign_in(before: Option<SignInFile>, now: Option<SignInFile>) -> bool {
    let held = |file: Option<SignInFile>| file.is_some_and(|file| file.holds_a_sign_in());
    held(before) && !held(now)
}

pub fn after_check(status: AccountStatus, found: &io::Result<Option<SignInFile>>) -> AccountStatus {
    match found {
        Ok(Some(file)) if file.holds_a_sign_in() => status,
        Ok(_) => AccountStatus::SignedOut,
        Err(_) => status,
    }
}

pub async fn grok_version(grok: &[String], env: &[(String, String)]) -> Result<String, String> {
    grok_version_within(grok, env, PROBE_LIMIT).await
}

async fn grok_version_within(
    grok: &[String],
    env: &[(String, String)],
    within: Duration,
) -> Result<String, String> {
    let (program, args) = grok.split_first().ok_or("no grok command is set")?;
    let mut command = Command::new(program);
    command
        .args(args)
        .arg("--version")
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null());
    stdout_within("grok --version", &mut command, within)
        .await?
        .lines()
        .find_map(printed_version)
        .ok_or_else(|| "grok --version printed no version".to_owned())
}

pub async fn grok_models(grok: &[String], env: &[(String, String)]) -> Result<Vec<String>, String> {
    grok_models_within(grok, env, PROBE_LIMIT).await
}

async fn grok_models_within(
    grok: &[String],
    env: &[(String, String)],
    within: Duration,
) -> Result<Vec<String>, String> {
    let (program, args) = grok.split_first().ok_or("no grok command is set")?;
    let mut command = Command::new(program);
    command
        .args(args)
        .arg("models")
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null());
    models_in(&stdout_within("grok models", &mut command, within).await?)
}

fn models_in(printed: &str) -> Result<Vec<String>, String> {
    if printed.lines().any(|line| line.starts_with(NO_SIGN_IN)) {
        return Err("grok models said that it is not signed in".to_owned());
    }
    let models: Vec<String> = printed
        .lines()
        .skip_while(|line| line.trim_end() != MODELS_HEADING)
        .skip(1)
        .map_while(listed_model)
        .filter(|name| !name.contains(char::is_control))
        .map(str::to_owned)
        .collect();
    if models.is_empty() {
        return Err("grok models listed no models".to_owned());
    }
    Ok(models)
}

fn listed_model(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let marked = line
        .strip_prefix("* ")
        .or_else(|| line.strip_prefix("- "))?;
    marked.split_whitespace().next()
}

fn printed_version(line: &str) -> Option<String> {
    let build = line.strip_prefix("grok ")?.trim_end().strip_suffix(')')?;
    let (version, _) = build.split_once(" (")?;
    is_version(version).then(|| version.to_owned())
}

pub fn new_enough(version: &str) -> bool {
    at_least(version, OLDEST_VERSION)
}

pub fn too_old(version: &str, machine: &str) -> Option<String> {
    (!new_enough(version)).then(|| {
        format!(
            "Grok on {machine} is {version}. Foundry needs {OLDEST_VERSION} or later. Run `grok update` there."
        )
    })
}

#[cfg(test)]
mod sign_in_file {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::time::SystemTime;

    use super::*;

    const EVERY_STATUS: [AccountStatus; 5] = [
        AccountStatus::Ready,
        AccountStatus::SignedOut,
        AccountStatus::AtLimit,
        AccountStatus::Failed,
        AccountStatus::Unknown,
    ];

    fn write(folder: &Path, name: &str, bytes: usize) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, "x".repeat(bytes)).unwrap();
        path
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    fn with(bytes: usize) -> (tempfile::TempDir, Option<SignInFile>) {
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "auth.json", bytes);
        let found = sign_in_file(folder.path()).unwrap();
        assert!(found.is_some());
        (folder, found)
    }

    #[test]
    fn only_exit_code_0_with_a_new_file_of_more_than_2_bytes_is_a_sign_in() {
        let (folder, old) = with(40);
        let (_other, old_empty) = with(2);
        let fresh = write(folder.path(), "fresh", 40);
        fs::rename(fresh, folder.path().join("auth.json")).unwrap();
        let replaced = sign_in_file(folder.path()).unwrap();
        let (_third, two_bytes) = with(2);
        let (_fourth, three_bytes) = with(3);

        for (before, now, new_sign_in, case) in [
            (None, None, false, "no file before or now"),
            (None, two_bytes, false, "2 bytes where there was no file"),
            (None, three_bytes, true, "3 bytes where there was no file"),
            (None, replaced, true, "a file where there was none"),
            (old, None, false, "the file is gone"),
            (old, old, false, "the file that was there before"),
            (old, two_bytes, false, "replaced by one of 2 bytes"),
            (old, three_bytes, true, "replaced by one of 3 bytes"),
            (old, replaced, true, "replaced"),
            (old_empty, old_empty, false, "the 2 bytes from before"),
            (old_empty, two_bytes, false, "2 bytes replaced by 2 others"),
            (old_empty, replaced, true, "2 bytes replaced by a sign-in"),
        ] {
            assert_eq!(signed_in(before, now, Some(0)), new_sign_in, "{case}");
            for code in [Some(1), Some(130), Some(-1), None] {
                assert!(!signed_in(before, now, code), "{case}, ended with {code:?}");
            }
        }
    }

    #[test]
    fn a_file_written_again_in_place_is_a_new_one() {
        let (folder, before) = with(40);
        let file = fs::File::options()
            .write(true)
            .open(folder.path().join("auth.json"))
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000))
            .unwrap();
        let second = sign_in_file(folder.path()).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::new(1_000, 5_000_000))
            .unwrap();
        let same_second = sign_in_file(folder.path()).unwrap();

        assert!(signed_in(before, second, Some(0)));
        assert!(signed_in(second, same_second, Some(0)));
    }

    #[test]
    fn a_missing_file_or_one_of_at_most_2_bytes_is_signed_out() {
        let folder = tempfile::tempdir().unwrap();
        let absent = folder.path().join("never-made");
        for status in EVERY_STATUS {
            for folder in [folder.path(), &absent] {
                assert_eq!(
                    after_check(status, &sign_in_file(folder)),
                    AccountStatus::SignedOut,
                    "no file, {status:?}"
                );
            }
            for bytes in [0, 1, 2] {
                write(folder.path(), "auth.json", bytes);
                assert_eq!(
                    after_check(status, &sign_in_file(folder.path())),
                    AccountStatus::SignedOut,
                    "{bytes} bytes, {status:?}"
                );
            }
            fs::remove_file(folder.path().join("auth.json")).unwrap();
        }
    }

    #[test]
    fn finding_the_file_never_changes_a_status() {
        for bytes in [3, 4_000] {
            let (folder, _) = with(bytes);
            for status in EVERY_STATUS {
                assert_eq!(
                    after_check(status, &sign_in_file(folder.path())),
                    status,
                    "{bytes} bytes"
                );
            }
        }
    }

    #[test]
    fn a_check_that_fails_for_another_reason_changes_nothing() {
        let (folder, _) = with(40);
        mode(folder.path(), 0o000);
        let unreadable = sign_in_file(folder.path());
        mode(folder.path(), 0o700);
        let no_folder = sign_in_file(&folder.path().join("auth.json"));

        for (found, kind) in [
            (&unreadable, ErrorKind::PermissionDenied),
            (&no_folder, ErrorKind::NotADirectory),
        ] {
            assert_eq!(found.as_ref().unwrap_err().kind(), kind);
            for status in EVERY_STATUS {
                assert_eq!(after_check(status, found), status, "{kind}");
            }
        }
    }

    #[test]
    fn a_file_nobody_can_open_gets_the_same_answers() {
        for bytes in [2, 3] {
            let (folder, open) = with(bytes);
            let path = folder.path().join("auth.json");
            mode(&path, 0o000);
            assert_eq!(
                fs::File::open(&path).unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
            let closed = sign_in_file(folder.path()).unwrap();

            assert_eq!(closed, open, "{bytes} bytes");
            assert_eq!(signed_in(None, closed, Some(0)), bytes == 3);
            assert!(!signed_in(open, closed, Some(0)));
            assert_eq!(
                after_check(AccountStatus::Ready, &Ok(closed)),
                if bytes == 3 {
                    AccountStatus::Ready
                } else {
                    AccountStatus::SignedOut
                }
            );

            let fresh = write(folder.path(), "fresh", 40);
            mode(&fresh, 0o000);
            fs::rename(fresh, &path).unwrap();
            let replaced = sign_in_file(folder.path()).unwrap();
            assert!(signed_in(closed, replaced, Some(0)));
        }
    }
}

#[cfg(test)]
mod version {
    use std::time::Instant;

    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use super::*;

    const RECORDED: &str = "echo 'grok 1.0.116 (d45bc0d81417)'";

    struct StandIn {
        dir: tempfile::TempDir,
    }

    impl StandIn {
        fn new(script: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let script = format!("cd \"$(dirname \"$0\")\" || exit 70\n{script}\n");
            std::fs::write(dir.path().join("grok"), script).unwrap();
            Self { dir }
        }

        fn command(&self) -> Vec<String> {
            let script = self.dir.path().join("grok");
            vec!["/bin/sh".to_owned(), script.display().to_string()]
        }

        fn lines(&self, name: &str) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join(name))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    async fn read(script: &str) -> Result<String, String> {
        grok_version(&StandIn::new(script).command(), &[]).await
    }

    #[tokio::test]
    async fn the_version_is_read_from_the_recorded_form() {
        for (script, wanted) in [
            (RECORDED, "1.0.116"),
            ("echo 'grok 1.0.1000 (0a1b2c3d4e5f)'", "1.0.1000"),
            ("echo 'grok 1.1.0-beta.2 (0a1b2c3d4e5f)'", "1.1.0-beta.2"),
            (
                "echo 'grok 9.9.9 is out'; echo 'grok 1.0.116 (d45bc0d81417)'",
                "1.0.116",
            ),
        ] {
            assert_eq!(read(script).await, Ok(wanted.to_owned()), "{script}");
        }
    }

    #[tokio::test]
    async fn the_command_runs_with_the_arguments_and_the_environment_it_is_given() {
        let grok = StandIn::new(&format!(
            "printf '%s|%s|%s\\n' \"$*\" \"$GROK_HOME\" \"$GROK_SHARED_DAEMON\" >> calls\n{RECORDED}"
        ));
        let mut command = grok.command();
        command.push("--first two words".to_owned());
        let env = [
            ("GROK_HOME".to_owned(), "/an/empty folder".to_owned()),
            ("GROK_SHARED_DAEMON".to_owned(), "0".to_owned()),
        ];

        assert_eq!(grok_version(&command, &env).await, Ok("1.0.116".to_owned()));
        assert_eq!(
            grok.lines("calls"),
            ["--first two words --version|/an/empty folder|0"]
        );
    }

    #[tokio::test]
    async fn a_version_that_cannot_be_read_is_an_error_that_quotes_nothing() {
        for (script, wanted) in [
            (
                "echo 'grok 1.0.116 (d45bc0d81417)'; exit 3",
                "grok --version exited with code 3",
            ),
            ("kill -9 $$", "grok --version was stopped by a signal"),
            ("exit 0", "grok --version printed no version"),
            ("echo 1.0.116", "grok --version printed no version"),
            ("echo 'grok 1.0 (d45)'", "grok --version printed no version"),
            (
                "echo 'agy 1.0.116 (d45bc0d81417)'",
                "grok --version printed no version",
            ),
            (
                "echo 'grok 1.0.116 (d45bc0d81417)' >&2",
                "grok --version printed no version",
            ),
        ] {
            assert_eq!(read(script).await, Err(wanted.to_owned()), "{script}");
        }
    }

    #[tokio::test]
    async fn a_version_of_over_100_bytes_or_with_a_character_no_version_has_is_refused() {
        let longest = format!("1.0.116-{}", "a".repeat(92));
        assert_eq!(longest.len(), 100);
        let printed = |version: &str| format!("echo 'grok {version} (d45bc0d81417)'");

        assert_eq!(read(&printed(&longest)).await, Ok(longest.clone()));
        for version in [format!("{longest}a"), "1.0.116-\u{1b}[31mx".to_owned()] {
            assert_eq!(
                read(&printed(&version)).await,
                Err("grok --version printed no version".to_owned()),
                "{version:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_grok_that_cannot_start_is_an_error() {
        assert_eq!(
            grok_version(&[], &[]).await,
            Err("no grok command is set".to_owned())
        );
        assert_eq!(
            grok_version(&["/nonexistent/grok".to_owned()], &[]).await,
            Err("grok --version did not start".to_owned())
        );
    }

    #[test]
    fn one_point_oh_point_116_is_the_oldest_version() {
        assert_eq!(OLDEST_VERSION, "1.0.116");
        for new in [
            "1.0.116",
            "1.0.116+5",
            "1.0.116+a-b",
            "1.0.117",
            "1.0.1000",
            "1.1.0",
            "2.0.0-beta.1",
        ] {
            assert!(new_enough(new), "{new}");
        }
        for old in ["1.0.115", "1.0.99", "0.9.1000", "1.0.116-beta.2", "", "1.1"] {
            assert!(!new_enough(old), "{old}");
        }
    }

    fn all_gone(grok: &StandIn) -> bool {
        let pids: Vec<Pid> = grok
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
    async fn a_command_that_hangs_is_killed_with_every_process_it_started() {
        for limit in [400, 800, 1600, 3200].map(Duration::from_millis) {
            let grok = StandIn::new(&format!(
                "{RECORDED}; sleep 61.473 & echo $! >> pids; echo $$ >> pids; exec sleep 61.474"
            ));
            let started = Instant::now();
            let read = grok_version_within(&grok.command(), &[], limit).await;
            assert!(started.elapsed() < Duration::from_secs(30));
            let pids = grok.lines("pids").len();
            assert!(all_gone(&grok), "a process outlived the limit of {limit:?}");
            assert_eq!(
                read,
                Err("grok --version did not finish in time".to_owned())
            );
            if pids == 2 {
                return;
            }
        }
        panic!("no run of the stand-in started its processes");
    }
}

#[cfg(test)]
mod models {
    use super::*;

    const NOT_SIGNED_IN: &str = "You are not authenticated.\n\nDefault model: grok-4.6\n\nAvailable models:\n  * grok-4.6 (default)\n  - grok-4.5\n";

    fn recorded() -> Vec<String> {
        let contract = include_str!("../../../docs/grok-contract.md");
        let (_, section) = contract.split_once("### `grok models`\n").unwrap();
        let (section, _) = section.split_once("\n## ").unwrap();
        section
            .split("```text\n")
            .skip(1)
            .map(|block| block.split_once("```").unwrap().0.to_owned())
            .collect()
    }

    fn sh(script: &str) -> Vec<String> {
        ["/bin/sh", "-c", script, "grok"].map(str::to_owned).into()
    }

    #[test]
    fn the_recorded_output_gives_its_models_in_order() {
        let recorded = recorded();
        assert_eq!(recorded.len(), 2);
        for printed in recorded {
            assert_eq!(
                models_in(&printed).unwrap(),
                ["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"]
            );
        }
    }

    #[test]
    fn output_that_says_it_is_not_signed_in_gives_no_models() {
        assert_eq!(
            models_in(NOT_SIGNED_IN),
            Err("grok models said that it is not signed in".to_owned())
        );
    }

    #[test]
    fn only_marked_lines_under_the_heading_are_models() {
        let printed =
            "  - before\nAvailable models:\n  - grok-5\n  * grok-5-fast (default)\n\n  - a tip\n";
        assert_eq!(models_in(printed).unwrap(), ["grok-5", "grok-5-fast"]);
        for none in [
            "",
            "Available models:\n",
            "  - grok-5\n",
            "Available models:\ngrok-5\n",
            "Available models:\n  - \u{1b}[31mgrok-5\n",
        ] {
            assert_eq!(
                models_in(none),
                Err("grok models listed no models".to_owned()),
                "{none:?}"
            );
        }
    }

    #[tokio::test]
    async fn grok_is_asked_for_its_models_with_the_environment_it_is_given() {
        let asked = "printf 'Available models:\\n  - %s\\n  - %s\\n' \"$*\" \"$GROK_HOME\"";
        let env = [("GROK_HOME".to_owned(), "/accounts/ada".to_owned())];

        assert_eq!(
            grok_models(&sh(asked), &env).await.unwrap(),
            ["models", "/accounts/ada"]
        );
    }

    #[tokio::test]
    async fn a_failed_read_is_an_error_that_quotes_nothing() {
        for (script, wanted) in [
            (
                "echo ada@example.com; exit 3",
                "grok models exited with code 3",
            ),
            ("echo ada@example.com", "grok models listed no models"),
        ] {
            assert_eq!(grok_models(&sh(script), &[]).await, Err(wanted.to_owned()));
        }
        assert_eq!(
            grok_models_within(&sh("exec sleep 61.475"), &[], Duration::from_millis(200)).await,
            Err("grok models did not finish in time".to_owned())
        );
    }
}
