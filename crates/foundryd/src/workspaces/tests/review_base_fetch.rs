use super::*;

fn held(setup: &Setup, project: ProjectId, sha: &str) -> bool {
    Command::new("git")
        .arg("--git-dir")
        .arg(setup.clone_of(project))
        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
        .status()
        .unwrap()
        .success()
}

fn fetches(setup: &Setup) -> usize {
    setup
        .git_calls()
        .iter()
        .filter(|(_, _, args, ..)| {
            args.split_whitespace()
                .any(|word| word == "fetch" || word == "ls-remote")
        })
        .count()
}

#[tokio::test]
async fn a_commit_the_clone_holds_is_not_fetched() {
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "x").await;
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let (generation, calls) = (setup.workspaces.fetches_of(remote.project), fetches(&setup));

    setup
        .workspaces
        .fetch_unless_held(remote.project, &sha)
        .await
        .unwrap();

    assert_eq!(setup.workspaces.fetches_of(remote.project), generation);
    assert_eq!(fetches(&setup), calls, "{:#?}", setup.git_calls());
}

#[tokio::test]
async fn a_commit_the_clone_lacks_is_fetched_once_and_recorded() {
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "x").await;
    remote.push("main", &[("NEW.md", "new\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    assert!(!held(&setup, remote.project, &sha));
    let (generation, calls) = (setup.workspaces.fetches_of(remote.project), fetches(&setup));

    setup
        .workspaces
        .fetch_unless_held(remote.project, &sha)
        .await
        .unwrap();

    assert!(held(&setup, remote.project, &sha));
    assert_eq!(setup.workspaces.fetches_of(remote.project), generation + 1);
    assert_eq!(fetches(&setup), calls + 1, "{:#?}", setup.git_calls());
}

#[tokio::test]
async fn a_missing_commit_is_fetched_with_the_factory_login_and_only_the_fetch_repo_sees_the_token()
{
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    setup.create(&remote, "main", "x").await;
    remote.push("main", &[("NEW.md", "new\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let before = setup.git_calls().len();

    setup
        .workspaces
        .fetch_unless_held(remote.project, &sha)
        .await
        .unwrap();

    assert!(held(&setup, remote.project, &sha));
    let data = std::fs::canonicalize(setup.data.path()).unwrap();
    let calls = setup.git_calls().split_off(before);
    let with: Vec<_> = calls.iter().filter(|(token, ..)| *token).collect();
    assert!(!with.is_empty(), "{calls:#?}");
    assert!(
        with.iter().all(
            |(_, dir, args, ..)| dir.starts_with(data.join("fetches")) && !args.contains(TOKEN)
        ),
        "{calls:#?}"
    );
}

#[tokio::test]
async fn a_commit_the_remote_lacks_too_is_an_unknown_commit_after_one_fetch() {
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "x").await;
    let sha = "1234567890abcdef1234567890abcdef12345678";
    let calls = fetches(&setup);

    let err = setup
        .workspaces
        .fetch_unless_held(remote.project, sha)
        .await
        .unwrap_err();

    assert!(
        matches!(&err, WorkspaceError::UnknownCommitId(missing) if missing == sha),
        "{err}"
    );
    assert_eq!(fetches(&setup), calls + 1, "{:#?}", setup.git_calls());
}

#[tokio::test]
async fn what_is_not_a_full_commit_id_is_refused_with_no_git() {
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "x").await;
    let before = setup.git_calls().len();

    let err = setup
        .workspaces
        .fetch_unless_held(remote.project, "--upload-pack=x")
        .await
        .unwrap_err();

    assert!(matches!(err, WorkspaceError::NotACommitId(_)), "{err}");
    assert_eq!(setup.git_calls().len(), before);
}

fn waiting_git(marks: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let script = marks.join("waiting-git.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$*\" in *\"fetch --quiet --no-prune origin\"*)\n\
                 : > '{started}'\nwhile [ ! -e '{release}' ]; do sleep 0.05; done\n;;\nesac\n\
                 exec '{real}' \"$@\"\n",
            started = marks.join("started").display(),
            release = marks.join("release").display(),
            real = real.trim(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[tokio::test]
async fn a_fetch_whose_caller_is_stopped_runs_to_its_end() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "x").await;
    remote.push("main", &[("NEW.md", "new\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let marks = setup.remotes.path().to_path_buf();
    let workspaces = Arc::new(
        setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_git(&waiting_git(&marks)),
    );
    let project = remote.project;
    let caller = tokio::spawn({
        let workspaces = workspaces.clone();
        let sha = sha.clone();
        async move { workspaces.fetch_unless_held(project, &sha).await }
    });
    let deadline = Instant::now() + WAIT;
    while !marks.join("started").exists() {
        assert!(Instant::now() < deadline, "the fetch never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    let lock = workspaces.inner.lock(project);
    assert!(
        lock.try_lock().is_err(),
        "the project lock was freed while git still ran"
    );
    std::fs::write(marks.join("release"), "").unwrap();

    let deadline = Instant::now() + WAIT;
    while !held(&setup, project, &sha) {
        assert!(
            Instant::now() < deadline,
            "the fetch was stopped with its caller"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
