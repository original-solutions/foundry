use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foundry_proto::factory::{AuthStatus, AuthStatusError, SignIn, read_auth_status};
use serde_json::Value;

pub const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

const LOGIN_WITHIN: Duration = Duration::from_secs(10);

pub(crate) const NOT_LOGGED_IN: &str = "sessions cannot start: Claude Code is not logged in on this machine \
                                        (run `claude auth login` as the user foundryd runs as)";

pub(crate) const LOGIN_UNCHECKED: &str =
    "sessions cannot start: Claude Code's login could not be checked; see the daemon log";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoggedOut {
    NotLoggedIn,
    Unchecked,
}

impl LoggedOut {
    pub fn said(self) -> &'static str {
        match self {
            Self::NotLoggedIn => NOT_LOGGED_IN,
            Self::Unchecked => LOGIN_UNCHECKED,
        }
    }

    pub fn what(self) -> &'static str {
        match self {
            Self::NotLoggedIn => {
                "Claude Code's default login on this machine, the one `claude auth login` makes for \
                 the user foundryd runs as, is not logged in"
            }
            Self::Unchecked => {
                "Claude Code's default login on this machine, the one `claude auth login` makes for \
                 the user foundryd runs as, could not be checked; see the daemon log"
            }
        }
    }

    pub fn todo(self) -> &'static str {
        match self {
            Self::NotLoggedIn => {
                "Run `claude auth login` on this machine as the user foundryd runs as. The login \
                 is checked again within 5 minutes, and at each start"
            }
            Self::Unchecked => {
                "See the daemon log for why. The login is checked again within 5 minutes, and at \
                 each start"
            }
        }
    }
}

pub(crate) async fn logged_in(
    claude: &[String],
    dir: Option<&Path>,
) -> Result<Result<SignIn, AuthStatusError>, LoggedOut> {
    logged_in_within(claude, dir, LOGIN_WITHIN).await
}

async fn logged_in_within(
    claude: &[String],
    dir: Option<&Path>,
    within: Duration,
) -> Result<Result<SignIn, AuthStatusError>, LoggedOut> {
    let unchecked = |case: &str| {
        tracing::warn!("Claude Code's login could not be checked: {case}");
        LoggedOut::Unchecked
    };
    let Some((program, args)) = claude.split_first() else {
        return Err(unchecked("spawn failed"));
    };
    let mut command = tokio::process::Command::new(program);
    command.args(args).args(["auth", "status", "--json"]);
    if let Some(dir) = dir {
        command.env(CONFIG_DIR_VAR, dir);
    }
    command.stdin(std::process::Stdio::null());
    let output = match crate::process::output_within(&mut command, within).await {
        Some(Ok(output)) => output,
        Some(Err(_)) => return Err(unchecked("spawn failed")),
        None => return Err(unchecked("timed out")),
    };
    let Ok(Value::Object(answer)) = serde_json::from_slice(&output.stdout) else {
        return Err(unchecked("not JSON"));
    };
    match (answer.get("loggedIn"), output.status.success()) {
        (Some(Value::Bool(false)), _) => Err(LoggedOut::NotLoggedIn),
        (Some(Value::Bool(true)), true) => Ok(
            match read_auth_status(&String::from_utf8_lossy(&output.stdout)) {
                Ok(AuthStatus::SignedIn(sign_in)) => Ok(sign_in),
                Ok(AuthStatus::SignedOut) => Err(AuthStatusError::NoLoggedIn),
                Err(error) => Err(error),
            },
        ),
        (Some(Value::Bool(true)), false) => Err(unchecked("exit code with loggedIn true")),
        _ => Err(unchecked("no loggedIn")),
    }
}

pub fn default_location(config_dir: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(config_dir).or_else(|| set(home).map(|home| home.join(".claude")))
}

#[cfg(test)]
mod login_check_limit {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use super::{LoggedOut, logged_in_within};

    const LIMITS: [Duration; 5] = [
        Duration::from_millis(200),
        Duration::from_millis(400),
        Duration::from_millis(800),
        Duration::from_millis(1600),
        Duration::from_millis(3200),
    ];

    const GRANDCHILD_SLEEP: Duration = Duration::from_millis(7318);

    fn pid_in(file: &Path) -> Option<Pid> {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .map(Pid::from_raw)
    }

    fn gone_before(pid: Pid, deadline: Instant) -> bool {
        while kill(pid, None).is_ok() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        kill(pid, None).is_err() && Instant::now() < deadline
    }

    #[tokio::test]
    async fn a_login_check_past_its_limit_is_stopped_with_every_process_it_started() {
        stopped_with_every_process_it_started("").await;
    }

    #[tokio::test]
    async fn a_login_check_slow_to_start_its_processes_is_stopped_with_every_one() {
        stopped_with_every_process_it_started("sleep 1; ").await;
    }

    async fn stopped_with_every_process_it_started(pause: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        for limit in LIMITS {
            let dir = tempfile::tempdir().unwrap();
            let gpid = dir.path().join("gpid");
            let claude = dir.path().join("claude");
            std::fs::write(
                &claude,
                format!(
                    "#!/bin/sh\nsleep {} & {pause}echo $! > \"{}\"; exec sleep 7.317\n",
                    GRANDCHILD_SLEEP.as_secs_f64(),
                    gpid.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
            let started = Instant::now();

            let answer = logged_in_within(&[claude.display().to_string()], None, limit).await;

            let Some(grandchild) = pid_in(&gpid) else {
                continue;
            };
            let gone = gone_before(grandchild, started + GRANDCHILD_SLEEP);
            let _ = kill(grandchild, Signal::SIGKILL);
            assert!(matches!(answer, Err(LoggedOut::Unchecked)), "{answer:?}");
            assert!(
                gone,
                "the process the login check started outlived the limit of {limit:?}"
            );
            return;
        }
        panic!("no run of the fake claude wrote its pid within a limit of {LIMITS:?}");
    }
}

#[cfg(test)]
mod account_sign_in {
    use std::os::unix::fs::PermissionsExt as _;

    use foundry_proto::factory::{AuthStatusError, IdentityKey, Plan};

    use super::*;

    const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000001";

    fn fake(dir: &Path) -> Vec<String> {
        let script = dir.join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$*\" = 'auth status --json' ] || exit 7\nprintf '%s' \"$CLAUDE_CONFIG_DIR\" > \"$(dirname \"$0\")/seen\"\ncat \"$CLAUDE_CONFIG_DIR/status.json\" 2>/dev/null || printf '%s' '{\"loggedIn\": false}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        vec![script.to_string_lossy().into_owned()]
    }

    fn signed_in(email: &str) -> String {
        format!(
            r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","orgName":"Org","subscriptionType":"max","planTier":"default_claude_max_5x"}}"#
        )
    }

    #[tokio::test]
    async fn the_check_runs_under_the_directory_it_is_given_and_reads_the_sign_in() {
        let bin = tempfile::tempdir().unwrap();
        let claude = fake(bin.path());
        let config = tempfile::tempdir().unwrap();
        std::fs::write(
            config.path().join("status.json"),
            signed_in("tom@example.com"),
        )
        .unwrap();

        let read = logged_in(&claude, Some(config.path())).await;

        let sign_in = read.unwrap().unwrap();
        assert_eq!(sign_in.email, "tom@example.com");
        assert_eq!(sign_in.identity, IdentityKey::new(ORG, "tom@example.com"));
        assert_eq!(
            sign_in.plan,
            Plan {
                subscription: Some("max".into()),
                tier: Some("default_claude_max_5x".into()),
            }
        );
        assert_eq!(
            std::fs::read_to_string(bin.path().join("seen")).unwrap(),
            config.path().to_string_lossy()
        );
    }

    #[tokio::test]
    async fn a_directory_with_no_login_is_not_logged_in() {
        let bin = tempfile::tempdir().unwrap();
        let claude = fake(bin.path());
        let config = tempfile::tempdir().unwrap();

        let read = logged_in(&claude, Some(config.path())).await;

        assert_eq!(read.unwrap_err(), LoggedOut::NotLoggedIn);
    }

    #[tokio::test]
    async fn a_login_with_no_email_is_logged_in_but_names_the_missing_field() {
        let bin = tempfile::tempdir().unwrap();
        let claude = fake(bin.path());
        let config = tempfile::tempdir().unwrap();
        std::fs::write(
            config.path().join("status.json"),
            r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
        )
        .unwrap();

        let read = logged_in(&claude, Some(config.path())).await;

        assert_eq!(read, Ok(Err(AuthStatusError::Missing("email"))));
    }
}

#[cfg(test)]
mod default_location {
    use super::*;

    #[test]
    fn the_default_location_is_claude_config_dir_when_set_and_else_dot_claude_in_home() {
        let os = |v: &str| Some(OsString::from(v));
        assert_eq!(
            default_location(os("/cfg"), os("/home/me")),
            Some(PathBuf::from("/cfg"))
        );
        assert_eq!(
            default_location(os(""), os("/home/me")),
            Some(PathBuf::from("/home/me/.claude"))
        );
        assert_eq!(
            default_location(None, os("/home/me")),
            Some(PathBuf::from("/home/me/.claude"))
        );
        assert_eq!(default_location(None, None), None);
    }
}
