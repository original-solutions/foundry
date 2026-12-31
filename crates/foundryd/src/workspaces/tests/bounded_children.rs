use std::os::unix::fs::PermissionsExt as _;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use super::*;

fn pid_in(file: &Path) -> i32 {
    let begun = Instant::now();
    while begun.elapsed() < WAIT {
        if let Some(pid) = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no pid in {}", file.display());
}

fn goes_away(pid: i32) -> bool {
    let begun = Instant::now();
    while kill(Pid::from_raw(pid), None).is_ok() && begun.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    kill(Pid::from_raw(pid), None).is_err()
}

#[tokio::test]
async fn a_git_call_stopped_at_its_limit_takes_the_grandchild_it_started() {
    let setup = Setup::new();
    let dir = setup.remotes.path().join("hanging");
    std::fs::create_dir_all(&dir).unwrap();
    let gpid = dir.join("gpid");
    let script = dir.join("git");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 61.4183 &\necho $! > '{}'\nwait\n",
            gpid.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspaces = Workspaces::with_git_within(
        setup.me,
        setup.store.clone(),
        setup.data.path(),
        setup.terminals.clone(),
        Duration::from_secs(2),
    )
    .with_git(&script);

    let err = workspaces
        .inner
        .git(&dir, "status", ["--porcelain"])
        .await
        .unwrap_err();

    assert!(
        matches!(&err, WorkspaceError::Git { command: "status", stderr } if stderr.contains("did not finish")),
        "{err}"
    );
    let grandchild = pid_in(&gpid);
    let gone = goes_away(grandchild);
    if !gone {
        let _ = kill(Pid::from_raw(grandchild), Signal::SIGKILL);
    }
    assert!(gone, "the grandchild outlived the git call's limit");
}

#[tokio::test]
async fn a_gh_call_stopped_at_its_limit_leaves_the_pr_unknown_and_takes_its_grandchild() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "hanging-gh").await;
    let worktree = setup.worktree(remote.project, "hanging-gh");
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let dir = setup.remotes.path().join("hanging-gh");
    std::fs::create_dir_all(&dir).unwrap();
    let gpid = dir.join("gpid");
    let script = dir.join("gh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 61.4184 &\necho $! > '{}'\nwait\n",
            gpid.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspaces = Workspaces::with_git_within(
        setup.me,
        setup.store.clone(),
        setup.data.path(),
        setup.terminals.clone(),
        GIT_WITHIN,
    )
    .with_gh(&script)
    .with_gh_within(Duration::from_secs(2));

    let read = workspaces.shipping(id).await.unwrap();

    assert!(read.pushed);
    assert_eq!(read.pr, None);
    assert!(read.unreachable);
    let grandchild = pid_in(&gpid);
    let gone = goes_away(grandchild);
    if !gone {
        let _ = kill(Pid::from_raw(grandchild), Signal::SIGKILL);
    }
    assert!(gone, "the grandchild outlived the gh call's limit");
}
