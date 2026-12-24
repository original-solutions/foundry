use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::claude_auth::LoggedOut;

pub(crate) const HOME_VAR: &str = "CODEX_HOME";

pub(crate) const CONFIG_FILE: &str = "config.toml";

pub(crate) const CONFIG: &str =
    "cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n";

const LOGIN_FILE: &str = "auth.json";

const STATUS_WITHIN: Duration = Duration::from_secs(10);

pub(crate) fn login_argv(codex: &[String], device_auth: bool) -> Vec<String> {
    let mut argv = codex.to_vec();
    argv.push("login".to_owned());
    if device_auth {
        argv.push("--device-auth".to_owned());
    }
    argv
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoginFile {
    inode: u64,
    changed: (i64, i64),
}

pub(crate) fn login_file(home: &Path) -> Option<LoginFile> {
    let file = std::fs::metadata(home.join(LOGIN_FILE)).ok()?;
    Some(LoginFile {
        inode: file.ino(),
        changed: (file.mtime(), file.mtime_nsec()),
    })
}

pub(crate) async fn signed_in(codex: &[String], home: &Path) -> Result<(), LoggedOut> {
    signed_in_within(codex, home, STATUS_WITHIN).await
}

async fn signed_in_within(
    codex: &[String],
    home: &Path,
    within: Duration,
) -> Result<(), LoggedOut> {
    let unchecked = |case: &str| {
        tracing::warn!("a Codex login could not be checked: {case}");
        LoggedOut::Unchecked
    };
    let Some((program, args)) = codex.split_first() else {
        return Err(unchecked("spawn failed"));
    };
    let spawned = tokio::process::Command::new(program)
        .args(args)
        .args(["login", "status"])
        .env(HOME_VAR, home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let Ok(mut child) = spawned else {
        return Err(unchecked("spawn failed"));
    };
    let group = child.id().and_then(|pid| i32::try_from(pid).ok());
    let Ok(waited) = tokio::time::timeout(within, child.wait()).await else {
        if let Some(group) = group {
            let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
        return Err(unchecked("timed out"));
    };
    match waited.map(|status| status.code()) {
        Ok(Some(0)) => Ok(()),
        Ok(Some(1)) => Err(LoggedOut::NotLoggedIn),
        Ok(Some(code)) => Err(unchecked(&format!("exit code {code}"))),
        Ok(None) => Err(unchecked("stopped by a signal")),
        Err(_) => Err(unchecked("wait failed")),
    }
}

#[cfg(test)]
mod login_status {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Instant;

    use nix::sys::signal::kill;

    use super::*;

    const TEXT: &str = "sk-a-text-nobody-keeps";

    fn fake(dir: &Path, then: &str) -> Vec<String> {
        let script = dir.join("codex");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ \"$*\" = 'login status' ] || exit 7\n[ -p /dev/fd/1 ] && exit 8\n[ -p /dev/fd/2 ] && exit 8\nprintf '%s' \"$CODEX_HOME\" > \"$(dirname \"$0\")/seen\"\n{then}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        vec![script.to_string_lossy().into_owned()]
    }

    async fn answered(then: &str) -> Result<(), LoggedOut> {
        let bin = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let answer = signed_in(&fake(bin.path(), then), home.path()).await;
        assert_eq!(
            std::fs::read_to_string(bin.path().join("seen")).unwrap(),
            home.path().to_string_lossy(),
            "{then}"
        );
        answer
    }

    #[tokio::test]
    async fn the_exit_code_alone_says_whether_codex_is_signed_in() {
        for (then, wanted) in [
            ("exit 0".to_owned(), Ok(())),
            ("echo 'Not logged in'; exit 0".to_owned(), Ok(())),
            ("exit 1".to_owned(), Err(LoggedOut::NotLoggedIn)),
            (
                "echo 'Logged in using ChatGPT'; exit 1".to_owned(),
                Err(LoggedOut::NotLoggedIn),
            ),
            (
                format!("echo '{TEXT}' >&2; exit 1"),
                Err(LoggedOut::NotLoggedIn),
            ),
            ("exit 2".to_owned(), Err(LoggedOut::Unchecked)),
            (
                "echo 'Not logged in'; exit 101".to_owned(),
                Err(LoggedOut::Unchecked),
            ),
            ("kill -9 $$".to_owned(), Err(LoggedOut::Unchecked)),
        ] {
            assert_eq!(answered(&then).await, wanted, "{then}");
        }
    }

    #[tokio::test]
    async fn a_codex_that_is_not_there_is_unchecked() {
        let home = tempfile::tempdir().unwrap();
        let absent = home.path().join("absent").display().to_string();

        assert_eq!(
            signed_in(&[absent], home.path()).await,
            Err(LoggedOut::Unchecked)
        );
        assert_eq!(signed_in(&[], home.path()).await, Err(LoggedOut::Unchecked));
    }

    #[tokio::test]
    async fn a_check_past_its_limit_is_unchecked_and_stopped_with_what_it_started() {
        const CHILD_SLEEP: Duration = Duration::from_millis(7519);
        for limit in [400, 800, 1600, 3200].map(Duration::from_millis) {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            let codex = fake(
                bin.path(),
                "sleep 7.519 & echo $! > \"$(dirname \"$0\")/child\"; exec sleep 7.518",
            );
            let started = Instant::now();

            let answer = signed_in_within(&codex, home.path(), limit).await;

            let child = std::fs::read_to_string(bin.path().join("child"))
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .map(Pid::from_raw);
            let Some(child) = child else {
                continue;
            };
            while kill(child, None).is_ok() && started.elapsed() < CHILD_SLEEP {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let stopped = started.elapsed() < CHILD_SLEEP;
            assert_eq!(answer, Err(LoggedOut::Unchecked));
            assert!(stopped, "the check's own child outlived {limit:?}");
            return;
        }
        panic!("the stand-in codex never started its child");
    }

    #[test]
    fn a_login_written_again_is_told_from_the_one_before_without_opening_it() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("auth.json");
        let written = |name: &str| {
            let path = home.path().join(name);
            std::fs::write(&path, TEXT).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            path
        };
        assert_eq!(login_file(home.path()), None);

        written("auth.json");
        let before = login_file(home.path());
        assert!(before.is_some());
        assert_eq!(login_file(home.path()), before);

        std::fs::rename(written("fresh"), &file).unwrap();
        let replaced = login_file(home.path());
        assert_ne!(replaced, before);

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&file, TEXT).unwrap();
        assert_ne!(login_file(home.path()), replaced);
    }

    #[test]
    fn the_limit_is_ten_seconds() {
        assert_eq!(STATUS_WITHIN, Duration::from_secs(10));
    }

    #[test]
    fn the_login_asks_for_a_device_code_only_when_told_to() {
        let codex = ["env".to_owned(), "codex".to_owned()];

        assert_eq!(login_argv(&codex, false), ["env", "codex", "login"]);
        assert_eq!(
            login_argv(&codex, true),
            ["env", "codex", "login", "--device-auth"]
        );
    }
}
