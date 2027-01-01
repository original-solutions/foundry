use std::os::unix::fs::OpenOptionsExt as _;

use super::*;

async fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    for _ in 0..3000 {
        if let Some(found) = look() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} never came");
}

fn head_of(repo: &Path) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn a_request_dropped_while_its_workspace_is_made_starts_no_review_and_leaves_no_workspace() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let src = daemon.remotes.path().join(project.to_string()).join("src");
    let base = head_of(&src);
    std::fs::write(src.join("README"), "only here\n").unwrap();
    git(&src, &["commit", "-q", "-am", "second"]);
    let head = head_of(&src);
    let gate = src.join(".git/objects/info/alternates");
    let made = Command::new("mkfifo").arg(&gate).status().unwrap();
    assert!(made.success());
    let (mut socket, _) = daemon.events().await;

    let asked = daemon.call(
        "POST",
        "/api/review-tries",
        Some(serde_json::json!({
            "project": project, "base": base, "head": head, "since": null, "checkout": src,
            "text": "", "issue": "", "comments": [], "earlier": [], "personas": ["security"],
        })),
    );
    let reading = until("the fetch from the checkout", || {
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(&gate)
            .ok()
    });
    let held = tokio::select! {
        reply = asked => panic!("answered early: {} {}", reply.status, reply.body),
        held = reading => held,
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    std::fs::remove_file(&gate).unwrap();
    drop(held);

    let seen = until_seen(&mut socket, |records| {
        records
            .iter()
            .any(|one| matches!(one, AnyRecord::Workspace(_)))
    })
    .await;
    let workspace = seen
        .iter()
        .find_map(|one| match one {
            AnyRecord::Workspace(one) => Some(one.body.id),
            _ => None,
        })
        .unwrap();
    until("the workspace's archive", || {
        daemon
            .records()
            .iter()
            .any(|one| matches!(one, AnyRecord::Workspace(one) if one.deleted))
            .then_some(())
    })
    .await;
    let reply = daemon
        .call("GET", &format!("/api/review-tries/{workspace}"), None)
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}
