use std::path::Path;

#[cfg(test)]
pub(super) use crate::git_copy::{NO_GRAFTS, fetch_command};
pub(super) use crate::git_copy::{fill, git, run};

pub(super) const FACTS_LIMIT: usize = 512 * 1024;

pub(super) async fn facts(
    copy: &Path,
    base: &str,
    head: &str,
    limit: usize,
) -> Result<String, String> {
    let mut command = git(copy);
    command.arg("diff").args(crate::git_auth::PLAIN_DIFF).args([
        "--raw",
        "--numstat",
        "-M",
        "-z",
        &format!("{base}...{head}"),
    ]);
    let out = run(command, "the diff facts' git diff").await?;
    if out.len() > limit {
        return Err(format!("the diff facts are over {} KiB", limit / 1024));
    }
    Ok(foundry_proto::hex::encode(&out))
}
