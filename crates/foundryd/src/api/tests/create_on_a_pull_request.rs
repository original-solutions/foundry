use super::*;
use std::os::unix::fs::PermissionsExt as _;

const VIEW: &str = "pr view 7 --repo o/r --json headRefName,isCrossRepository,state";

struct Gh {
    dir: TempDir,
}

impl Gh {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{calls}'\ncat '{out}' 2>/dev/null\ncat '{err}' >&2 2>/dev/null\nexit $(cat '{code}' 2>/dev/null || echo 0)\n",
            calls = at("calls"),
            out = at("out"),
            err = at("err"),
            code = at("code"),
        );
        let stub = dir.path().join("gh");
        std::fs::write(&stub, script).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("gh")
    }

    fn answers(&self, out: &str) {
        std::fs::write(self.dir.path().join("out"), out).unwrap();
    }

    fn fails(&self, code: i32, err: &str) {
        std::fs::write(self.dir.path().join("err"), err).unwrap();
        std::fs::write(self.dir.path().join("code"), code.to_string()).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn open(head: &str) -> String {
    serde_json::json!({"headRefName": head, "isCrossRepository": false, "state": "OPEN"})
        .to_string()
}

async fn daemon(gh: &Path) -> Daemon {
    Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(gh)).await
}

fn workspaces(daemon: &Daemon) -> usize {
    daemon
        .records()
        .iter()
        .filter(|r| matches!(r, AnyRecord::Workspace(_)))
        .count()
}

fn rev(dir: &Path, reference: &str) -> String {
    let out = Command::new("git")
        .args(["rev-parse", reference])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn on_github(daemon: &Daemon) -> (ProjectId, String) {
    let project = daemon.project();
    let seed = serde_json::json!({"project": project, "base": "main", "name": "seed"});
    let reply = daemon.call("POST", "/api/workspaces", Some(seed)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let root = daemon.remotes.path().join(project.to_string());
    let clone = daemon
        .workspaces
        .data_dir()
        .join("clones")
        .join(format!("{project}.git"));
    let rewrite = format!("url.{}.insteadOf", root.join("remote.git").display());
    git(&clone, &["config", &rewrite, "https://github.com/o/r"]);
    let mut store = daemon.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    for each in &mut settings.projects {
        if each.id == project {
            each.repo = "https://github.com/o/r".into();
        }
    }
    assert!(store.apply_settings(settings).unwrap());
    let src = root.join("src");
    git(&src, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(src.join("feature.txt"), "work\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "feature work"]);
    git(&src, &["push", "-q", "origin", "feature"]);
    (project, rev(&src, "HEAD"))
}

fn body(project: ProjectId, name: &str) -> serde_json::Value {
    serde_json::json!({"project": project, "name": name, "pr": 7})
}

#[tokio::test]
async fn a_create_naming_an_open_pull_request_opens_on_its_head_branch_at_origins_tip() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, tip) = on_github(&daemon).await;
    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "review")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(
        gh.calls().iter().any(|call| call == VIEW),
        "{:?}",
        gh.calls()
    );
    let id: WorkspaceId = reply.id();
    let worktree = daemon.workspaces.worktree(id).await.unwrap();
    assert_eq!(rev(&worktree, "HEAD"), tip);
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "feature");
}

#[tokio::test]
async fn a_create_without_a_pull_request_reads_nothing_from_github_and_branches_from_base() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let plain = serde_json::json!({"project": project, "base": "main", "name": "plain"});
    let reply = daemon.call("POST", "/api/workspaces", Some(plain)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(
        gh.calls().iter().all(|call| !call.starts_with("pr view")),
        "{:?}",
        gh.calls()
    );
}

#[tokio::test]
async fn a_carried_create_naming_this_machine_and_a_pull_request_opens_on_its_branch() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let mut sent = body(project, "far");
    sent["machine"] = serde_json::json!(daemon.me);
    let reply = carried(&daemon, "/api/workspaces", Some(sent)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(
        gh.calls().iter().any(|call| call == VIEW),
        "{:?}",
        gh.calls()
    );
}

#[tokio::test]
async fn a_create_naming_this_machine_and_a_pull_request_opens_on_its_branch() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let mut sent = body(project, "named");
    sent["machine"] = serde_json::json!(daemon.me);
    let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_pull_request_branch_held_by_another_workspace_is_409() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let first = daemon
        .call("POST", "/api/workspaces", Some(body(project, "one")))
        .await;
    assert_eq!(first.status, 201, "{}", first.body);
    let made = workspaces(&daemon);
    let second = daemon
        .call("POST", "/api/workspaces", Some(body(project, "two")))
        .await;
    assert_eq!(second.status, 409, "{}", second.body);
    assert_eq!(workspaces(&daemon), made);
}

#[tokio::test]
async fn a_pull_request_with_choose_or_vims_is_422_on_the_machine_field() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let project = daemon.project();
    for machine in ["choose", "vims"] {
        let mut sent = body(project, "picked");
        sent["machine"] = serde_json::json!(machine);
        let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;
        assert_eq!(reply.status, 422, "{machine}: {}", reply.body);
        let json = reply.json();
        assert_eq!(json["field"], "machine", "{machine}: {}", reply.body);
        assert!(
            reply
                .body
                .contains("a create that names a pull request picks this machine or a named one"),
            "{machine}: {}",
            reply.body
        );
    }
    assert_eq!(workspaces(&daemon), 0);
    assert!(gh.calls().is_empty(), "{:?}", gh.calls());
}

#[tokio::test]
async fn a_pull_request_on_a_repo_not_on_github_is_422_and_makes_nothing() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let project = daemon.project();
    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "local")))
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert_eq!(workspaces(&daemon), 0);
    assert!(gh.calls().is_empty(), "{:?}", gh.calls());
}

async fn refused(gh: &Gh) -> (Reply, usize, usize) {
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let before = workspaces(&daemon);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "refused")))
        .await;
    let after = workspaces(&daemon);
    (reply, before, after)
}

#[tokio::test]
async fn a_pull_request_github_does_not_have_is_422_naming_it() {
    let gh = Gh::new();
    gh.fails(
            1,
            "GraphQL: Could not resolve to a PullRequest with the number of 7. (repository.pullRequest)\n",
        );
    let (reply, before, after) = refused(&gh).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert_eq!(before, after);
}

#[tokio::test]
async fn a_pull_request_from_a_fork_is_422_naming_it() {
    let gh = Gh::new();
    gh.answers(
        &serde_json::json!({"headRefName": "feature", "isCrossRepository": true, "state": "OPEN"})
            .to_string(),
    );
    let (reply, before, after) = refused(&gh).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert!(reply.body.contains("fork"), "{}", reply.body);
    assert_eq!(before, after);
}

#[tokio::test]
async fn a_merged_or_closed_pull_request_is_422_saying_which() {
    for (state, word) in [("MERGED", "merged"), ("CLOSED", "closed")] {
        let gh = Gh::new();
        gh.answers(
                &serde_json::json!({"headRefName": "feature", "isCrossRepository": false, "state": state})
                    .to_string(),
            );
        let (reply, before, after) = refused(&gh).await;
        assert_eq!(reply.status, 422, "{state}: {}", reply.body);
        assert!(reply.body.contains("#7"), "{state}: {}", reply.body);
        assert!(reply.body.contains(word), "{state}: {}", reply.body);
        assert_eq!(before, after);
    }
}

#[tokio::test]
async fn a_signed_out_gh_is_502_and_makes_nothing() {
    let gh = Gh::new();
    gh.fails(
        4,
        "To get started with GitHub CLI, please run:  gh auth login\n",
    );
    let (reply, before, after) = refused(&gh).await;
    assert_eq!(reply.status, 502, "{}", reply.body);
    assert!(
        reply.body.contains("could not be read from GitHub"),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert_eq!(before, after);
}

#[tokio::test]
async fn a_missing_gh_is_502_and_makes_nothing() {
    let gh = Gh::new();
    let absent = gh.dir.path().join("absent");
    let daemon = daemon(&absent).await;
    let (project, _) = on_github(&daemon).await;
    let before = workspaces(&daemon);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "unread")))
        .await;
    assert_eq!(reply.status, 502, "{}", reply.body);
    assert!(
        reply.body.contains("could not be read from GitHub"),
        "{}",
        reply.body
    );
    assert_eq!(workspaces(&daemon), before);
}

#[tokio::test]
async fn output_gh_cannot_be_read_as_a_pull_request_is_502() {
    let gh = Gh::new();
    gh.answers("not json");
    let (reply, before, after) = refused(&gh).await;
    assert_eq!(reply.status, 502, "{}", reply.body);
    assert_eq!(before, after);
}

fn clone_of(daemon: &Daemon, project: ProjectId) -> PathBuf {
    daemon
        .workspaces
        .data_dir()
        .join("clones")
        .join(format!("{project}.git"))
}

fn commit_on(clone: &Path, parent: &str, message: &str) -> String {
    let tree = rev(clone, &format!("{parent}^{{tree}}"));
    let made = Command::new("git")
        .args(["commit-tree", &tree, "-p", parent, "-m", message])
        .current_dir(clone)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    String::from_utf8_lossy(&made.stdout).trim().to_owned()
}

#[tokio::test]
async fn a_pull_request_branch_holding_commits_no_remote_has_is_409_naming_them() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, tip) = on_github(&daemon).await;
    let clone = clone_of(&daemon, project);
    git(&clone, &["fetch", "-q", "origin"]);
    let only = commit_on(&clone, &tip, "only on this machine");
    git(&clone, &["branch", "feature", &only]);
    let before = workspaces(&daemon);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "kept")))
        .await;

    assert_eq!(reply.status, 409, "{}", reply.body);
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert!(reply.body.contains("feature"), "{}", reply.body);
    assert!(reply.body.contains(&only[..7]), "{}", reply.body);
    assert_eq!(workspaces(&daemon), before);
    assert_eq!(rev(&clone, "refs/heads/feature"), only);
}

#[tokio::test]
async fn a_pull_request_branch_already_here_with_every_commit_on_a_remote_opens() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, tip) = on_github(&daemon).await;
    let clone = clone_of(&daemon, project);
    git(&clone, &["fetch", "-q", "origin"]);
    git(&clone, &["branch", "feature", &tip]);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "again")))
        .await;

    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_commit_a_force_push_left_only_here_is_409_though_origin_was_last_read_holding_it() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, tip) = on_github(&daemon).await;
    let clone = clone_of(&daemon, project);
    git(&clone, &["fetch", "-q", "origin"]);
    let pushed = commit_on(&clone, &tip, "pushed, then force-pushed away");
    git(
        &clone,
        &["update-ref", "refs/remotes/origin/feature", &pushed],
    );
    git(&clone, &["branch", "feature", &pushed]);
    let before = workspaces(&daemon);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "rebased")))
        .await;

    assert_eq!(reply.status, 409, "{}", reply.body);
    assert!(reply.body.contains(&pushed[..7]), "{}", reply.body);
    assert_eq!(workspaces(&daemon), before);
    assert_eq!(rev(&clone, "refs/heads/feature"), pushed);
}

#[tokio::test]
async fn a_pull_request_branch_held_by_a_workspace_with_new_commits_is_the_checked_out_409() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let first = daemon
        .call("POST", "/api/workspaces", Some(body(project, "one")))
        .await;
    assert_eq!(first.status, 201, "{}", first.body);
    let worktree = daemon.workspaces.worktree(first.id()).await.unwrap();
    std::fs::write(worktree.join("more.txt"), "more\n").unwrap();
    git(&worktree, &["add", "more.txt"]);
    git(
        &worktree,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "not pushed yet",
        ],
    );
    let made = workspaces(&daemon);

    let second = daemon
        .call("POST", "/api/workspaces", Some(body(project, "two")))
        .await;

    assert_eq!(second.status, 409, "{}", second.body);
    assert!(
        second
            .body
            .contains("branch feature is checked out in another workspace"),
        "{}",
        second.body
    );
    assert!(
        !second.body.contains("holds commits no remote has"),
        "{}",
        second.body
    );
    assert_eq!(workspaces(&daemon), made);
}

#[tokio::test]
async fn a_branch_with_more_commits_only_here_than_ten_names_the_newest_ten_and_counts_the_rest() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, tip) = on_github(&daemon).await;
    let clone = clone_of(&daemon, project);
    git(&clone, &["fetch", "-q", "origin"]);
    let mut made = Vec::new();
    let mut parent = tip;
    for n in 0..12 {
        parent = commit_on(&clone, &parent, &format!("local work {n}"));
        made.push(parent.clone());
    }
    git(&clone, &["branch", "feature", &parent]);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "many")))
        .await;

    assert_eq!(reply.status, 409, "{}", reply.body);
    for listed in &made[2..] {
        assert!(reply.body.contains(&listed[..7]), "{}", reply.body);
    }
    for unlisted in &made[..2] {
        assert!(!reply.body.contains(&unlisted[..7]), "{}", reply.body);
    }
    assert!(reply.body.contains("and 2 more"), "{}", reply.body);
}

#[tokio::test]
async fn a_create_naming_a_pull_request_fetches_origin_once() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let before = daemon.workspaces.fetches_of(project);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(body(project, "once")))
        .await;

    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(daemon.workspaces.fetches_of(project), before + 1);
}

#[tokio::test]
async fn a_create_naming_a_pull_request_needs_no_base() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let sent = serde_json::json!({"project": project, "name": "baseless", "pr": 7});

    let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_create_naming_neither_a_base_nor_a_pull_request_is_422_on_the_base_field() {
    let gh = Gh::new();
    let daemon = daemon(&gh.path()).await;
    let project = daemon.project();
    let sent = serde_json::json!({"project": project, "name": "nowhere"});

    let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.json()["field"], "base", "{}", reply.body);
    assert_eq!(workspaces(&daemon), 0);
}
#[tokio::test]
async fn a_create_naming_both_a_pull_request_and_a_base_is_422_on_the_base_field() {
    let gh = Gh::new();
    gh.answers(&open("feature"));
    let daemon = daemon(&gh.path()).await;
    let (project, _) = on_github(&daemon).await;
    let mut sent = body(project, "both");
    sent["base"] = serde_json::json!("release");
    let before = workspaces(&daemon);

    let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.json()["field"], "base", "{}", reply.body);
    assert!(reply.body.contains("#7"), "{}", reply.body);
    assert_eq!(workspaces(&daemon), before);
    assert!(gh.calls().is_empty(), "{:?}", gh.calls());
}
