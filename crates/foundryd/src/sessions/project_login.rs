use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use super::factory::{Identities, at_home, git_out};
use super::{Inner, SessionError, blocking};
use crate::git_auth::{GitAuth, NoToken};

const COUNT_VAR: &str = "GIT_CONFIG_COUNT";

impl Inner {
    pub(super) async fn login_env(
        self: &Arc<Self>,
        login: String,
        worktree: &Path,
    ) -> Result<Vec<(String, String)>, SessionError> {
        let Some(secrets) = self.secrets.get().cloned() else {
            return Ok(Vec::new());
        };
        let (inner, worktree) = (self.clone(), worktree.to_path_buf());
        blocking(move || {
            let auth = match GitAuth::for_login(&*secrets, &login, &inner.data) {
                Err(NoToken::Unset { .. }) => return Ok(Vec::new()),
                auth => auth?,
            };
            let home = inner.git_home();
            Ok(env(
                &auth,
                &inner.identities,
                inner.inherited(COUNT_VAR).as_deref(),
                || at_home(Command::new("git"), home.as_deref()),
                &worktree,
            ))
        })
        .await?
    }
}

pub(super) fn env(
    auth: &GitAuth,
    identities: &Identities,
    inherited_count: Option<&str>,
    git: impl Fn() -> Command,
    worktree: &Path,
) -> Vec<(String, String)> {
    let held = auth.session_env();
    let mut config = vec![
        (
            "credential.https://github.com.helper".to_owned(),
            String::new(),
        ),
        (
            "credential.https://github.com.username".to_owned(),
            "x-access-token".to_owned(),
        ),
    ];
    let missing = |name: &str| {
        let args = [
            "-C".as_ref(),
            worktree.as_os_str(),
            "config".as_ref(),
            OsStr::new(name),
        ];
        git_out(git(), &args).is_none_or(|said| said.trim_ascii().is_empty())
    };
    let (no_name, no_email) = (missing("user.name"), missing("user.email"));
    if no_name || no_email {
        let identity = identities.of(auth.login(), &held[0].1);
        if no_name {
            config.push(("user.name".into(), identity.name));
        }
        if no_email {
            config.push(("user.email".into(), identity.email));
        }
    }
    let first: usize = inherited_count
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0);
    let mut env = Vec::from(held);
    env.push((COUNT_VAR.into(), (first + config.len()).to_string()));
    for (at, (key, value)) in (first..).zip(config) {
        env.push((format!("GIT_CONFIG_KEY_{at}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{at}"), value));
    }
    env
}
