use super::*;

struct Archived {
    id: WorkspaceId,
    folder: PathBuf,
    clone: PathBuf,
    branch: String,
    tip: String,
    record: Record<Workspace>,
}

async fn archived(setup: &Setup, remote: &Remote, name: &str) -> Archived {
    let id = setup.create(remote, "main", name).await;
    let folder = setup.folder_of(remote.project, id);
    git(
        &folder,
        &["commit", "-q", "--allow-empty", "-m", "only on the branch"],
    );
    setup.workspaces.archive(id, true).await.unwrap();
    assert!(!folder.exists());
    let clone = setup.clone_of(remote.project);
    let branch = setup.body(id).branch;
    let tip = git(&clone, &["rev-parse", &format!("refs/heads/{branch}")]);
    let record = setup.record(id).unwrap();
    assert!(record.deleted);
    Archived {
        id,
        folder,
        clone,
        branch,
        tip,
        record,
    }
}

async fn restore(
    setup: &Setup,
    id: WorkspaceId,
    folder: &Path,
) -> Result<Restored, WorkspaceError> {
    setup
        .workspaces
        .restore(id, Some(folder.to_string_lossy().into_owned()))
        .await
}

async fn refused(setup: &Setup, gone: &Archived, folder: Option<&Path>) -> Refusal {
    let folder = folder.map(|f| f.to_string_lossy().into_owned());
    let answer = setup.workspaces.restore(gone.id, folder).await.unwrap();
    let Restored::Refused(refusal) = answer else {
        panic!("restored: {answer:?}");
    };
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    assert_eq!(
        git(
            &gone.clone,
            &["rev-parse", &format!("refs/heads/{}", gone.branch)]
        ),
        gone.tip
    );
    refusal
}

#[tokio::test]
async fn an_archived_workspace_comes_back_at_its_folder_under_its_id_on_its_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "back").await;

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    let record = setup.record(gone.id).unwrap();
    assert!(!record.deleted);
    assert!(record.version > gone.record.version, "{record:?}");
    assert_eq!(record.body.setup, None);
    assert_eq!(record.body.name, gone.record.body.name);
    assert_eq!(record.body.branch, gone.record.body.branch);
    assert_eq!(record.body.base, gone.record.body.base);
    assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), gone.tip);
    assert_eq!(
        git(&gone.folder, &["branch", "--show-current"]).trim(),
        gone.branch
    );
}

#[tokio::test]
async fn a_p1_workspace_comes_back_at_its_old_branch_named_folder() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (id, legacy) = setup.p1_workspace(&remote, "oldstyle").await;
    setup.workspaces.archive(id, true).await.unwrap();
    let before = setup.record(id).unwrap();
    assert!(before.deleted && !legacy.exists());

    let answer = restore(&setup, id, &legacy).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert!(legacy.join("README.md").exists());
    assert!(!setup.folder_of(remote.project, id).exists());
    assert!(!setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn a_workspace_without_a_branch_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let id = setup
        .make(&remote, "adrift", commit_of(&sha), Provision::None, None)
        .await
        .unwrap();
    let folder = setup.folder_of(remote.project, id);
    setup.workspaces.archive(id, true).await.unwrap();
    let record = setup.record(id).unwrap();

    let answer = restore(&setup, id, &folder).await.unwrap();
    assert!(
        matches!(answer, Restored::Refused(Refusal::NoBranch)),
        "{answer:?}"
    );
    assert_eq!(setup.record(id).unwrap(), record);
    assert!(!folder.exists());
}

#[tokio::test]
async fn a_branch_that_is_gone_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "lost").await;
    git(
        &gone.clone,
        &["update-ref", "-d", &format!("refs/heads/{}", gone.branch)],
    );

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(
        answer,
        Restored::Refused(Refusal::BranchGone(gone.branch.clone()))
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    assert!(!gone.folder.exists());
}

#[tokio::test]
async fn a_missing_project_clone_is_refused_as_a_gone_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "no-clone").await;
    std::fs::remove_dir_all(&gone.clone).unwrap();

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(
        answer,
        Restored::Refused(Refusal::BranchGone(gone.branch.clone()))
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    assert!(!gone.folder.exists());
}

#[tokio::test]
async fn a_worktree_add_that_fails_is_a_worktree_error_and_a_second_restore_adopts_what_it_left() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "add-fails").await;
    hook_in(&gone.clone, "exit 1");

    let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

    assert!(
        matches!(
            error,
            WorkspaceError::Git {
                command: "worktree",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    assert_eq!(
        git(
            &gone.clone,
            &["rev-parse", &format!("refs/heads/{}", gone.branch)]
        ),
        gone.tip
    );

    std::fs::remove_file(gone.clone.join("hooks/post-checkout")).unwrap();
    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert!(gone.folder.exists());
    assert!(!setup.record(gone.id).unwrap().deleted);
}

#[tokio::test]
async fn a_branch_checked_out_in_another_worktree_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "taken-branch").await;
    let elsewhere = setup.data.path().join("elsewhere");
    git(
        &gone.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            elsewhere.to_str().unwrap(),
            &gone.branch,
        ],
    );

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::BranchCheckedOut(gone.branch.clone())
    );
    assert!(!gone.folder.exists());
}

#[tokio::test]
async fn a_branch_a_live_workspace_holds_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "shared-branch").await;
    let holder = Workspace {
        id: WorkspaceId::random(),
        project: remote.project,
        name: "holder".into(),
        branch: gone.branch.to_uppercase(),
        base: "main".into(),
        setup: None,
    };
    setup.workspaces.inner.write_new(holder).await.unwrap();

    assert!(matches!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::BranchCheckedOut(_)
    ));
    assert!(!gone.folder.exists());
}

#[tokio::test]
async fn a_folder_a_live_workspaces_worktree_holds_on_the_branch_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "legacy-held").await;
    let legacy = setup.legacy(remote.project, &gone.branch);
    git(
        &gone.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            legacy.to_str().unwrap(),
            &gone.branch,
        ],
    );
    let holder = Workspace {
        id: WorkspaceId::random(),
        project: remote.project,
        name: "holder".into(),
        branch: gone.branch.clone(),
        base: "main".into(),
        setup: None,
    };
    let holder_id = holder.id;
    setup.workspaces.inner.write_new(holder).await.unwrap();
    let held = setup.record(holder_id).unwrap();
    std::fs::write(legacy.join("mine.txt"), "m").unwrap();

    assert_eq!(
        refused(&setup, &gone, Some(&legacy)).await,
        Refusal::BranchCheckedOut(gone.branch.clone())
    );
    assert_eq!(setup.record(holder_id).unwrap(), held);
    assert!(legacy.join("mine.txt").exists());
    assert!(
        git(&gone.clone, &["worktree", "list", "--porcelain"]).contains(legacy.to_str().unwrap())
    );
}

#[tokio::test]
async fn a_folder_that_is_taken_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "occupied").await;
    std::fs::create_dir_all(&gone.folder).unwrap();
    std::fs::write(gone.folder.join("mine.txt"), "m").unwrap();

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::FolderTaken
    );
    assert_eq!(names_in(&gone.folder), vec!["mine.txt".to_owned()]);
}

#[tokio::test]
async fn a_project_removed_from_settings_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "orphan").await;
    {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.retain(|p| p.id != remote.project);
        assert!(store.apply_settings(settings).unwrap());
    }

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::ProjectRemoved
    );
    assert!(!gone.folder.exists());
}

fn hook_in(clone: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let hook = clone.join("hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn remove_project(setup: &Setup, project: ProjectId) -> foundry_proto::settings::Project {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    let at = settings
        .projects
        .iter()
        .position(|p| p.id == project)
        .unwrap();
    let removed = settings.projects.remove(at);
    assert!(store.apply_settings(settings).unwrap());
    removed
}

fn restore_project(setup: &Setup, project: foundry_proto::settings::Project) {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.projects.push(project);
    assert!(store.apply_settings(settings).unwrap());
}

#[tokio::test]
async fn a_project_removed_from_settings_is_refused_before_any_worktree_is_added() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "orphan-early").await;
    let marks = tempfile::tempdir().unwrap();
    let ran = marks.path().join("ran");
    hook_in(&gone.clone, &format!("touch '{}'", ran.display()));
    let project = remove_project(&setup, remote.project);

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::ProjectRemoved
    );
    assert!(!ran.exists(), "a worktree was added");
    assert!(!gone.folder.exists());

    restore_project(&setup, project);
    assert_eq!(
        restore(&setup, gone.id, &gone.folder).await.unwrap(),
        Restored::Ready
    );
    assert!(ran.exists(), "the hook never fires in this clone");
}

#[tokio::test]
async fn a_branch_a_worktree_holds_under_another_letter_case_is_refused() {
    if cfg!(target_os = "macos") {
        return;
    }
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "kept-case").await;
    let other = gone.branch.to_uppercase();
    assert_ne!(other, gone.branch);
    let elsewhere = setup.data.path().join("elsewhere-case");
    git(&gone.clone, &["branch", &other, gone.tip.trim()]);
    git(
        &gone.clone,
        &["worktree", "add", "-q", elsewhere.to_str().unwrap(), &other],
    );

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::BranchCheckedOut(gone.branch.clone())
    );
    assert!(!gone.folder.exists());
    assert!(elsewhere.exists());
}

#[tokio::test]
async fn a_restore_writes_a_record_without_the_archived_setup_terminal() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "had-setup").await;
    {
        let mut store = setup.store.lock().unwrap();
        let me = setup.me;
        let body = Workspace {
            setup: Some(TerminalId::random()),
            ..gone.record.body.clone()
        };
        store
            .write_own(|version| {
                AnyRecord::Workspace(Record {
                    owner: me,
                    version,
                    deleted: true,
                    body,
                })
            })
            .unwrap();
    }
    let before = setup.record(gone.id).unwrap();
    assert!(before.deleted && before.body.setup.is_some());

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    let record = setup.record(gone.id).unwrap();
    assert!(!record.deleted);
    assert_eq!(record.body.setup, None);
}

#[tokio::test]
async fn a_project_removed_while_the_worktree_is_added_leaves_nothing_behind() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "orphan-late").await;
    let marks = tempfile::tempdir().unwrap();
    let (reached, go) = (marks.path().join("reached"), marks.path().join("go"));
    hook_in(
        &gone.clone,
        &format!(
            "touch '{}'\ni=0; while [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done",
            reached.display(),
            go.display()
        ),
    );

    let removing = async {
        let deadline = Instant::now() + WAIT;
        while !reached.exists() {
            assert!(
                Instant::now() < deadline,
                "the restore never reached the hook"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        remove_project(&setup, remote.project);
        std::fs::write(&go, "").unwrap();
    };
    let (answer, ()) = tokio::join!(restore(&setup, gone.id, &gone.folder), removing);

    assert_eq!(answer.unwrap(), Restored::Refused(Refusal::ProjectRemoved));
    assert!(!gone.folder.exists());
    let listed = git(&gone.clone, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(gone.folder.to_str().unwrap()), "{listed}");
    assert_eq!(
        git(
            &gone.clone,
            &["rev-parse", &format!("refs/heads/{}", gone.branch)]
        ),
        gone.tip
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
}

#[tokio::test]
async fn a_folder_that_is_not_the_workspaces_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "astray").await;
    let elsewhere = setup.data.path().join("elsewhere");

    assert_eq!(
        refused(&setup, &gone, Some(&elsewhere)).await,
        Refusal::FolderElsewhere
    );
    assert_eq!(refused(&setup, &gone, None).await, Refusal::FolderElsewhere);
    assert!(!elsewhere.exists() && !gone.folder.exists());
}

#[tokio::test]
async fn a_live_workspace_is_not_restored_again() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "alive").await;
    let folder = setup.folder_of(remote.project, id);
    let before = setup.record(id).unwrap();

    let answer = restore(&setup, id, &folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert_eq!(setup.record(id).unwrap(), before);
    assert!(folder.exists());
}

#[tokio::test]
async fn a_second_restore_of_one_workspace_changes_nothing() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "twice").await;
    restore(&setup, gone.id, &gone.folder).await.unwrap();
    let once = setup.record(gone.id).unwrap();

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert_eq!(setup.record(gone.id).unwrap(), once);
}

#[tokio::test]
async fn a_workspace_this_machine_never_had_is_unknown() {
    let setup = Setup::new();
    let id = WorkspaceId::random();
    let error = restore(&setup, id, Path::new("/nowhere"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Unknown(u) if u == id),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_failed_record_write_takes_the_worktree_back_and_keeps_the_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "unwritten").await;
    setup.store.lock().unwrap().refuse_writes(true);

    let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(error, WorkspaceError::Store(_)), "{error:?}");
    assert!(!gone.folder.exists());
    assert_eq!(
        git(
            &gone.clone,
            &["rev-parse", &format!("refs/heads/{}", gone.branch)]
        ),
        gone.tip
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains(&gone.id.to_string()), "{worktrees}");
}

#[tokio::test]
async fn a_restore_that_stopped_before_its_record_write_is_finished_over_its_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "halfway").await;
    git(
        &gone.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            gone.folder.to_str().unwrap(),
            &gone.branch,
        ],
    );
    std::fs::write(gone.folder.join("kept.txt"), "k").unwrap();

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    let record = setup.record(gone.id).unwrap();
    assert!(!record.deleted && record.version > gone.record.version);
    assert!(gone.folder.join("kept.txt").exists());
    assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), gone.tip);
}

#[tokio::test]
async fn a_failed_record_write_leaves_a_half_done_worktree_and_its_files_in_place() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "halfway-unwritten").await;
    git(
        &gone.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            gone.folder.to_str().unwrap(),
            &gone.branch,
        ],
    );
    std::fs::write(gone.folder.join("kept.txt"), "k").unwrap();
    setup.store.lock().unwrap().refuse_writes(true);

    let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(error, WorkspaceError::Store(_)), "{error:?}");
    assert!(gone.folder.join("kept.txt").exists());
    let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
    assert!(worktrees.contains(&gone.id.to_string()), "{worktrees}");
    assert!(
        worktrees.contains(&format!("branch refs/heads/{}", gone.branch)),
        "{worktrees}"
    );
    assert_eq!(
        git(
            &gone.clone,
            &["rev-parse", &format!("refs/heads/{}", gone.branch)]
        ),
        gone.tip
    );
    assert_eq!(setup.record(gone.id).unwrap(), gone.record);
}

#[tokio::test]
async fn a_folder_that_is_a_worktree_on_another_branch_or_detached_is_refused() {
    for detached in [false, true] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "reused").await;
        let folder = gone.folder.to_str().unwrap();
        if detached {
            git(
                &gone.clone,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    "--",
                    folder,
                    gone.tip.trim(),
                ],
            );
        } else {
            git(
                &gone.clone,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "other",
                    "--",
                    folder,
                    gone.tip.trim(),
                ],
            );
        }
        std::fs::write(gone.folder.join("mine.txt"), "m").unwrap();
        let head = git(&gone.folder, &["rev-parse", "HEAD"]);
        let on = git(&gone.folder, &["branch", "--show-current"]);

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::FolderTaken,
            "detached: {detached}"
        );
        assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&gone.folder, &["branch", "--show-current"]), on);
        assert!(gone.folder.join("mine.txt").exists());
    }
}

#[tokio::test]
async fn a_worktree_git_lists_on_another_branch_whose_folder_was_removed_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "vanished").await;
    git(
        &gone.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            "--",
            gone.folder.to_str().unwrap(),
            gone.tip.trim(),
        ],
    );
    std::fs::remove_dir_all(&gone.folder).unwrap();

    assert_eq!(
        refused(&setup, &gone, Some(&gone.folder)).await,
        Refusal::FolderTaken
    );
    assert!(!gone.folder.exists());
}

#[tokio::test]
async fn a_workspace_another_machine_owns_is_unknown_to_a_restore_and_left_alone() {
    let setup = Setup::new();
    let peer = MachineId::random();
    let id = WorkspaceId::random();
    let project = ProjectId::random();
    let record = AnyRecord::Workspace(Record {
        owner: peer,
        version: 4,
        deleted: true,
        body: Workspace {
            id,
            project,
            name: "theirs".into(),
            branch: "theirs".into(),
            base: "main".into(),
            setup: None,
        },
    });
    setup.store.lock().unwrap().apply(&record, peer).unwrap();
    let before = setup.store.lock().unwrap().workspace(id).unwrap().unwrap();
    let folder = setup.folder_of(project, id);

    let error = restore(&setup, id, &folder).await.unwrap_err();

    assert!(
        matches!(error, WorkspaceError::Unknown(u) if u == id),
        "{error:?}"
    );
    assert!(!folder.exists());
    let after = setup.store.lock().unwrap().workspace(id).unwrap().unwrap();
    assert_eq!(after, before);
    assert_eq!((after.owner, after.version, after.deleted), (peer, 4, true));
}

#[tokio::test]
async fn two_restores_at_once_restore_the_workspace_once() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "racing").await;

    let (first, second) = tokio::join!(
        restore(&setup, gone.id, &gone.folder),
        restore(&setup, gone.id, &gone.folder)
    );

    assert_eq!(first.unwrap(), Restored::Ready);
    assert_eq!(second.unwrap(), Restored::Ready);
    let once = setup.record(gone.id).unwrap();
    assert!(!once.deleted);
    assert_eq!(once.version, gone.record.version + 1);
    let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        worktrees.matches(&gone.id.to_string()).count(),
        1,
        "{worktrees}"
    );
    assert_eq!(
        restore(&setup, gone.id, &gone.folder).await.unwrap(),
        Restored::Ready
    );
    assert_eq!(setup.record(gone.id).unwrap(), once);
}

#[tokio::test]
async fn a_live_workspace_another_machine_owns_on_the_same_branch_does_not_refuse() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "peer-twin").await;
    let peer = MachineId::random();
    let record = AnyRecord::Workspace(Record {
        owner: peer,
        version: 3,
        deleted: false,
        body: Workspace {
            id: WorkspaceId::random(),
            project: remote.project,
            name: "theirs".into(),
            branch: gone.branch.clone(),
            base: "main".into(),
            setup: None,
        },
    });
    setup.store.lock().unwrap().apply(&record, peer).unwrap();

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert!(gone.folder.join("README.md").exists());
}

#[tokio::test]
async fn a_live_workspace_on_the_same_branch_name_in_another_project_does_not_refuse() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let other = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "twin").await;
    let holder = Workspace {
        id: WorkspaceId::random(),
        project: other.project,
        name: "holder".into(),
        branch: gone.branch.clone(),
        base: "main".into(),
        setup: None,
    };
    setup.workspaces.inner.write_new(holder).await.unwrap();

    let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

    assert_eq!(answer, Restored::Ready);
    assert!(gone.folder.join("README.md").exists());
}

#[tokio::test]
async fn a_restores_worktree_add_checks_out_with_one_worker_per_core() {
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    let gone = archived(&setup, &remote, "workers").await;

    restore(&setup, gone.id, &gone.folder).await.unwrap();

    let adds: Vec<String> = setup
        .git_calls()
        .into_iter()
        .map(|(_, _, args, ..)| args)
        .filter(|args| args.contains("worktree add ") && args.contains(&gone.branch))
        .collect();
    let restoring = adds.last().expect("a worktree add by the restore");
    assert!(
        restoring.starts_with("-c checkout.workers=0 worktree add "),
        "{adds:#?}"
    );
    assert!(gone.folder.join("README.md").exists());
}

mod at_the_reviewed_head {
    use super::*;

    async fn at(setup: &Setup, gone: &Archived, head: &str) -> Restored {
        setup
            .workspaces
            .restore_at(
                gone.id,
                Some(gone.folder.to_string_lossy().into_owned()),
                head.to_owned(),
            )
            .await
            .unwrap()
    }

    fn head_of(folder: &Path) -> String {
        git(folder, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn checked_out(folder: &Path) -> String {
        git(folder, &["branch", "--show-current"]).trim().to_owned()
    }

    fn moved(gone: &Archived, to: &str) {
        let branch = format!("refs/heads/{}", gone.branch);
        git(&gone.clone, &["update-ref", &branch, to]);
    }

    fn tip(gone: &Archived) -> String {
        let branch = format!("refs/heads/{}", gone.branch);
        git(&gone.clone, &["rev-parse", &branch]).trim().to_owned()
    }

    #[tokio::test]
    async fn a_branch_still_at_the_head_is_checked_out() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "still").await;

        assert_eq!(at(&setup, &gone, gone.tip.trim()).await, Restored::Ready);

        assert_eq!(head_of(&gone.folder), gone.tip.trim());
        assert_eq!(checked_out(&gone.folder), gone.branch);
    }

    #[tokio::test]
    async fn a_branch_that_moved_is_left_where_it_is_and_the_head_is_checked_out() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "moved").await;
        let now = setup.remote_at(&remote, "refs/heads/main");
        moved(&gone, &now);

        assert_eq!(at(&setup, &gone, gone.tip.trim()).await, Restored::Ready);

        assert_eq!(head_of(&gone.folder), gone.tip.trim());
        assert_eq!(checked_out(&gone.folder), "");
        assert_eq!(tip(&gone), now);

        setup.workspaces.archive(gone.id, true).await.unwrap();
        assert!(!gone.folder.exists());
        assert_eq!(tip(&gone), now);
    }

    #[tokio::test]
    async fn a_branch_that_is_gone_stays_gone_and_the_head_is_checked_out() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "dropped").await;
        let branch = format!("refs/heads/{}", gone.branch);
        git(&gone.clone, &["update-ref", "-d", &branch]);

        assert_eq!(at(&setup, &gone, gone.tip.trim()).await, Restored::Ready);

        assert_eq!(head_of(&gone.folder), gone.tip.trim());
        assert_eq!(checked_out(&gone.folder), "");
        assert!(!setup.record(gone.id).unwrap().deleted);

        setup.workspaces.archive(gone.id, true).await.unwrap();
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_workspace_made_without_a_branch_comes_back_beside_another_like_it() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let head = setup.remote_at(&remote, "refs/heads/main");
        let made = async |name: &str| {
            let workspaces = &setup.workspaces;
            let id = workspaces
                .create_held(remote.project, name, &head, Vec::new(), &remote.bare)
                .await
                .unwrap();
            workspaces
                .start_in(id, |folder| async move { Ok::<_, WorkspaceError>(folder) })
                .await
                .unwrap();
            id
        };
        let gone = made("try-one").await;
        made("try-two").await;
        let folder = setup.folder_of(remote.project, gone);
        setup.workspaces.archive(gone, true).await.unwrap();
        assert!(!folder.exists());

        let at = Some(folder.to_string_lossy().into_owned());
        let answer = setup.workspaces.restore_at(gone, at, head.clone()).await;

        assert_eq!(answer.unwrap(), Restored::Ready);
        assert_eq!(head_of(&folder), head);
        assert_eq!(checked_out(&folder), "");
        assert!(!setup.record(gone).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_head_no_remote_has_is_refused_and_nothing_is_made() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "unknown").await;
        let head = "b".repeat(40);

        assert_eq!(
            at(&setup, &gone, &head).await,
            Restored::Refused(Refusal::HeadGone(head))
        );

        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        assert!(!gone.folder.exists());
    }
}

mod a_gates_workspace {
    use super::*;

    #[tokio::test]
    async fn is_made_again_in_its_folder_at_the_gated_head_under_the_new_name() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "gate-7-1-g1").await;
        let clone = setup.clone_of(remote.project);
        let head = git(&clone, &["rev-parse", "origin/main"]).trim().to_owned();
        let folder = Some(gone.folder.to_string_lossy().into_owned());

        let answer = setup
            .workspaces
            .restore_at_as(gone.id, folder, head.clone(), "gate #7 · 1-1".into())
            .await;

        assert_eq!(answer.unwrap(), Restored::Ready);
        let record = setup.record(gone.id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.name, "gate #7 · 1-1");
        assert_eq!(record.body.branch, gone.record.body.branch);
        let at = git(&gone.folder, &["rev-parse", "HEAD"]);
        assert_eq!(at.trim(), head);
    }

    #[tokio::test]
    async fn that_is_still_there_keeps_its_name() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "gate-7-1-g1").await;
        let folder = setup.folder_of(remote.project, id);
        let head = git(&folder, &["rev-parse", "HEAD"]).trim().to_owned();
        let before = setup.record(id).unwrap();

        let at = Some(folder.to_string_lossy().into_owned());
        let answer = setup
            .workspaces
            .restore_at_as(id, at, head, "gate #7 · 1-1".into())
            .await;

        assert_eq!(answer.unwrap(), Restored::Ready);
        assert_eq!(setup.record(id).unwrap().body, before.body);
    }
}
