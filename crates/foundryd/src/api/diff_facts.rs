use std::path::Path;
use std::time::Duration;

use crate::secrets::redact;

const GIT_LIMIT: Duration = Duration::from_secs(120);
pub(super) const FACTS_LIMIT: usize = 512 * 1024;
pub(super) const NO_GRAFTS: &str = "/dev/null/foundry-council-grafts";

pub(super) fn git(dir: &Path) -> std::process::Command {
    let mut command = crate::git_auth::isolated("git", dir);
    command.env("GIT_GRAFT_FILE", NO_GRAFTS);
    command
}

pub(super) fn fetch_command(
    copy: &Path,
    worktree: &Path,
    base: &str,
    head: &str,
) -> std::process::Command {
    let mut command = git(copy);
    crate::git_auth::only_local_remotes(&mut command);
    command
        .args(["fetch", "--no-tags", "--quiet"])
        .arg(worktree)
        .args([base, head]);
    command
}

pub(super) async fn run(command: std::process::Command, what: &str) -> Result<Vec<u8>, String> {
    let mut command = tokio::process::Command::from(command);
    match crate::process::output_within(&mut command, GIT_LIMIT).await {
        None => Err(format!("{what} did not finish in time")),
        Some(Err(_)) => Err(format!("{what} could not run")),
        Some(Ok(out)) if out.status.success() => Ok(out.stdout),
        Some(Ok(out)) => {
            tracing::warn!(stderr = %crate::workspaces::stderr_tail(&redact(&String::from_utf8_lossy(&out.stderr))), "{what} failed");
            Err(format!("{what} failed"))
        }
    }
}

pub(super) async fn fill(
    copy: &Path,
    worktree: &Path,
    base: &str,
    head: &str,
) -> Result<(), String> {
    let mut init = git(copy);
    init.args(["init", "--quiet", "--template="]);
    run(init, "the copy's git init").await?;
    run(
        fetch_command(copy, worktree, base, head),
        "the copy's git fetch",
    )
    .await?;
    let mut shallow = git(copy);
    shallow.args(["rev-parse", "--is-shallow-repository"]);
    let shallow = run(shallow, "the copy's shallow check").await?;
    if String::from_utf8_lossy(&shallow).trim() != "false" {
        return Err("the copy is shallow".to_owned());
    }
    let mut merge_base = git(copy);
    merge_base.args(["merge-base", base, head]);
    run(merge_base, "the merge base")
        .await
        .map_err(|_| "the base and the head have no merge base".to_owned())?;
    Ok(())
}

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
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(out.len() * 2);
    for byte in &out {
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    Ok(hex)
}

pub(super) async fn of(
    copy: &Path,
    worktree: &Path,
    base: &str,
    head: &str,
    limit: usize,
) -> Result<String, String> {
    if base.is_empty() {
        return Err("the round has no base commit".to_owned());
    }
    tokio::fs::create_dir(copy)
        .await
        .map_err(|_| "the private copy could not be made".to_owned())?;
    fill(copy, worktree, base, head).await?;
    facts(copy, base, head, limit).await
}
