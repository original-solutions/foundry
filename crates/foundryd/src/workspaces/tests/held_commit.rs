use super::*;

fn commit_in(dir: &Path, text: &str) -> String {
    std::fs::write(dir.join("NEW.md"), text).unwrap();
    git(dir, &["add", "NEW.md"]);
    git(dir, &["commit", "-q", "-m", "new"]);
    let out = Command::new("git")
        .current_dir(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn checkout_of(setup: &Setup, remote: &Remote) -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["clone", "-q", remote.bare.to_str().unwrap(), "repo"],
    );
    let repo = dir.path().join("repo");
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    let base = setup.remote_at(remote, "refs/heads/main");
    (dir, repo, base)
}

#[tokio::test]
async fn a_commit_only_a_local_checkout_has_is_checked_out_with_no_token_and_no_call_to_origin() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let (_dir, repo, base) = checkout_of(&setup, &remote);
    let head = commit_in(&repo, "only here\n");
    std::fs::rename(&remote.bare, remote.root.join("gone.git")).unwrap();

    let id = setup
        .workspaces
        .create_held(remote.project, "try", &head, vec![base], &repo)
        .await
        .unwrap();

    let at = setup
        .workspaces
        .start_in(id, |worktree| async move {
            Ok::<_, WorkspaceError>(std::fs::read_to_string(worktree.join("NEW.md")).unwrap())
        })
        .await
        .unwrap();
    assert_eq!(at, "only here\n");
    let calls = setup.git_calls();
    assert!(calls.iter().all(|(token, ..)| !token), "{calls:#?}");
}

#[tokio::test]
async fn a_commit_neither_the_clone_nor_the_checkout_has_is_an_unknown_commit() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (_dir, repo, base) = checkout_of(&setup, &remote);
    let missing = "1234567890abcdef1234567890abcdef12345678";

    for (head, other) in [(missing, base.as_str()), (base.as_str(), missing)] {
        let error = setup
            .workspaces
            .create_held(remote.project, "try", head, vec![other.to_owned()], &repo)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, WorkspaceError::UnknownCommitId(sha) if sha == missing),
            "{error}"
        );
    }
}

#[tokio::test]
async fn a_word_that_is_no_commit_id_reaches_no_git_command() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (_dir, repo, base) = checkout_of(&setup, &remote);

    let error = setup
        .workspaces
        .create_held(
            remote.project,
            "try",
            &base,
            vec!["--upload-pack=touch x".to_owned()],
            &repo,
        )
        .await
        .unwrap_err();

    assert!(matches!(error, WorkspaceError::NotACommitId(_)), "{error}");
}

#[tokio::test]
async fn a_checkout_that_cannot_be_read_is_named_with_the_reason() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (_dir, _, base) = checkout_of(&setup, &remote);
    let missing = "1234567890abcdef1234567890abcdef12345678";
    let empty = tempfile::tempdir().unwrap();

    for from in [empty.path().to_owned(), empty.path().join("gone")] {
        let error = setup
            .workspaces
            .create_held(remote.project, "try", missing, vec![base.clone()], &from)
            .await
            .unwrap_err();

        assert!(
            !matches!(error, WorkspaceError::UnknownCommitId(_)),
            "{error}"
        );
        let said = error.to_string();
        for part in [
            from.to_str().unwrap(),
            missing,
            "the fetch from the checkout",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
}

#[tokio::test]
async fn a_checkout_that_lost_part_of_a_commit_is_named_and_the_commit_is_not_called_unknown() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (_dir, repo, base) = checkout_of(&setup, &remote);
    let head = commit_in(&repo, "only here\n");
    let blob = Command::new("git")
        .current_dir(&repo)
        .args(["rev-parse", "HEAD:NEW.md"])
        .output()
        .unwrap();
    let blob = String::from_utf8(blob.stdout).unwrap();
    let (folder, file) = blob.trim().split_at(2);
    std::fs::remove_file(repo.join(".git/objects").join(folder).join(file)).unwrap();
    git(&repo, &["cat-file", "-e", &format!("{head}^{{commit}}")]);

    let error = setup
        .workspaces
        .create_held(remote.project, "try", &head, vec![base], &repo)
        .await
        .unwrap_err();

    assert!(
        matches!(
            &error,
            WorkspaceError::CheckoutUnread { sha, checkout, .. }
                if *sha == head && *checkout == repo
        ),
        "{error}"
    );
}
