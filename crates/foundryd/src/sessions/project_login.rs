use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use super::factory::Identities;
use super::{Inner, SessionError};
use crate::git_auth::GitAuth;

pub(super) const COUNT_VAR: &str = "GIT_CONFIG_COUNT";

impl Inner {
    pub(super) async fn login_env(
        self: &Arc<Self>,
        _login: String,
        _worktree: &Path,
    ) -> Result<Vec<(String, String)>, SessionError> {
        Ok(Vec::new())
    }
}

pub(super) fn env(
    _auth: &GitAuth,
    _identities: &Identities,
    _inherited_count: Option<&str>,
    _git: impl Fn() -> Command,
    _worktree: &Path,
) -> Vec<(String, String)> {
    Vec::new()
}
