use super::*;
use crate::workspaces::{LiveWorktree, Unclaimed};

const CACHE_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";
const IGNORES: &str = "target/\nnode_modules/\nplain/\n.cached/\n.venv/\n.DS_Store\n";

fn started() -> (Setup, Remote) {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n"), (".gitignore", IGNORES)]);
    (setup, remote)
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn names(found: &[Unclaimed]) -> Vec<&str> {
    found.iter().map(|entry| entry.name.as_str()).collect()
}

#[tokio::test]
async fn build_files_are_the_ignored_folders_that_are_caches_or_made_again_at_any_depth() {
    let (setup, remote) = started();
    let id = setup.create(&remote, "main", "one").await;
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    write(worktree.join("target/debug/a"), "a");
    write(worktree.join("web/app/node_modules/b"), "b");
    write(worktree.join("deep/.cached/CACHEDIR.TAG"), CACHE_TAG);
    write(worktree.join("plain/kept"), "kept");
    write(worktree.join(".venv/pyvenv.cfg"), "home = /usr/bin");
    write(worktree.join(".venv/CACHEDIR.TAG"), CACHE_TAG);
    write(worktree.join("web/.DS_Store"), "finder");

    let found = setup.workspaces.on_disk().await.unwrap();
    assert_eq!(
        found.workspaces,
        [LiveWorktree {
            id,
            build_files: vec![
                worktree.join("deep/.cached/"),
                worktree.join("target/"),
                worktree.join("web/app/node_modules/"),
            ],
            folder: worktree,
        }]
    );
    assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
}

#[tokio::test]
async fn a_worktree_git_cannot_answer_for_has_no_build_files() {
    let (setup, remote) = started();
    let id = setup.create(&remote, "main", "one").await;
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    write(worktree.join("target/debug/a"), "a");
    std::fs::write(worktree.join(".git"), "gitdir: /nowhere\n").unwrap();

    let found = setup.workspaces.on_disk().await.unwrap();
    assert_eq!(
        found.workspaces,
        [LiveWorktree {
            id,
            folder: worktree,
            build_files: Vec::new(),
        }]
    );
}

#[tokio::test]
async fn a_folder_named_for_a_live_branch_and_a_marker_are_claimed_and_the_rest_are_not() {
    let (setup, remote) = started();
    let (id, worktree) = setup.p1_workspace(&remote, "fix-login").await;
    let gone = setup.create(&remote, "main", "gone").await;
    let left = setup.workspaces.worktree(gone).await.unwrap();
    {
        let mut record = setup.record(gone).unwrap();
        record.deleted = true;
        record.version += 100;
        let mut store = setup.store.lock().unwrap();
        store
            .apply(&AnyRecord::Workspace(record), setup.me)
            .unwrap();
    }
    let project = remote.project;
    let worktrees = setup.data.path().join("worktrees");
    let folder = worktrees.join(project.to_string());
    write(folder.join(format!("{gone}.factory")), "{}");
    write(folder.join("notes.txt"), "a file");
    write(worktrees.join("scratch/a"), "a");
    let upper_case = "ABCDEF00-0000-4000-8000-000000000000";
    write(worktrees.join(upper_case).join("a"), "a");

    let found = setup.workspaces.on_disk().await.unwrap();
    let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
    assert_eq!(live, [(id, &worktree)]);
    let mut unclaimed = names(&found.unclaimed);
    unclaimed.sort();
    let mut expected = vec![
        format!("{project}/{gone}"),
        format!("{project}/notes.txt"),
        upper_case.to_owned(),
        "scratch".to_owned(),
    ];
    expected.sort();
    assert_eq!(unclaimed, expected);
    assert!(found.unclaimed.iter().any(|entry| entry.path == left));
}

#[tokio::test]
async fn a_worktree_that_has_a_live_workspaces_branch_is_claimed_under_any_folder_name() {
    let (setup, remote) = started();
    let (_, worktree) = setup.p1_workspace(&remote, "fix-login").await;
    let moved = worktree.with_file_name("elsewhere");
    let clone = setup.clone_of(remote.project);
    git(
        &clone,
        &[
            "worktree",
            "move",
            worktree.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    let found = setup.workspaces.on_disk().await.unwrap();
    assert_eq!(names(&found.unclaimed), Vec::<&str>::new());

    git(&moved, &["checkout", "-q", "--detach"]);
    let found = setup.workspaces.on_disk().await.unwrap();
    assert_eq!(
        names(&found.unclaimed),
        [format!("{}/elsewhere", remote.project)]
    );
}

#[tokio::test]
async fn another_machines_live_workspace_claims_its_folder() {
    let (setup, remote) = started();
    let mine = setup.create(&remote, "main", "mine").await;
    let mut record = setup.record(mine).unwrap();
    record.owner = MachineId::random();
    record.body.id = WorkspaceId::random();
    record.body.branch = "theirs".into();
    let theirs = record.body.id;
    write(setup.folder_of(remote.project, theirs).join("a"), "a");
    let from = record.owner;
    setup
        .store
        .lock()
        .unwrap()
        .apply(&AnyRecord::Workspace(record), from)
        .unwrap();

    let found = setup.workspaces.on_disk().await.unwrap();
    let live: Vec<_> = found.workspaces.iter().map(|w| w.id).collect();
    assert_eq!(live, [mine, theirs]);
    assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
}

#[tokio::test]
async fn a_folder_being_made_under_its_projects_lock_is_not_seen_before_its_record() {
    let (setup, remote) = started();
    let folder = setup.folder_of(remote.project, WorkspaceId::random());
    let lock = setup.workspaces.inner.lock(remote.project);
    let held = lock.lock().await;
    write(folder.join("a"), "a");

    let mut listing = Box::pin(setup.workspaces.on_disk());
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut listing)
            .await
            .is_err()
    );
    std::fs::remove_dir_all(&folder).unwrap();
    drop(held);
    assert_eq!(names(&listing.await.unwrap().unclaimed), Vec::<&str>::new());
}

#[tokio::test]
async fn two_live_records_that_lead_to_one_folder_give_one_entry_and_this_machines_wins() {
    let (setup, remote) = started();
    let (mine, worktree) = setup.p1_workspace(&remote, "fix-login").await;
    let mut record = setup.record(mine).unwrap();
    record.version += 100;
    let mut theirs = record.clone();
    theirs.owner = MachineId::random();
    theirs.body.id = WorkspaceId::random();
    theirs.version = 1;
    let first = theirs.body.id;
    for record in [record, theirs] {
        let from = record.owner;
        let mut store = setup.store.lock().unwrap();
        store.apply(&AnyRecord::Workspace(record), from).unwrap();
    }
    let held = setup.store.lock().unwrap().live_workspaces().unwrap();
    let held: Vec<_> = held.iter().map(|record| record.body.id).collect();
    assert_eq!(held, [first, mine]);

    let found = setup.workspaces.on_disk().await.unwrap();
    let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
    assert_eq!(live, [(mine, &worktree)]);
}

#[tokio::test]
async fn a_clone_git_cannot_list_fails_the_plan_and_a_missing_one_does_not() {
    let (setup, remote) = started();
    let id = setup.create(&remote, "main", "one").await;
    let clone = setup.clone_of(remote.project);
    std::fs::remove_file(clone.join("HEAD")).unwrap();
    let failed = setup.workspaces.on_disk().await;
    assert!(
        matches!(failed, Err(WorkspaceError::Git { .. })),
        "{failed:?}"
    );

    std::fs::remove_dir_all(&clone).unwrap();
    let found = setup.workspaces.on_disk().await.unwrap();
    let live: Vec<_> = found.workspaces.iter().map(|w| w.id).collect();
    assert_eq!(live, [id]);
    assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
}

#[tokio::test]
async fn a_folder_the_plan_cannot_list_fails_it() {
    let setup = Setup::new();
    let worktrees = setup.data.path().join("worktrees");
    let looped = |path: &Path| std::os::unix::fs::symlink(path, path).unwrap();

    let project = worktrees.join(ProjectId::random().to_string());
    std::fs::create_dir_all(&worktrees).unwrap();
    looped(&project);
    let failed = setup.workspaces.on_disk().await;
    assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");

    std::fs::remove_file(&project).unwrap();
    std::fs::remove_dir(&worktrees).unwrap();
    looped(&worktrees);
    let failed = setup.workspaces.on_disk().await;
    assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");
}

#[tokio::test]
async fn a_folder_that_cannot_be_looked_at_is_an_error_and_a_missing_one_is_not() {
    use crate::workspaces::storage::is_folder;
    let dir = tempfile::tempdir().unwrap();
    let looped = dir.path().join("looped");
    std::os::unix::fs::symlink(&looped, &looped).unwrap();
    assert!(is_folder(dir.path()).await.unwrap());
    assert!(!is_folder(&looped).await.unwrap());
    assert!(!is_folder(&dir.path().join("missing")).await.unwrap());
    assert!(is_folder(&looped.join("inside")).await.is_err());
}

#[tokio::test]
async fn a_shut_folder_and_a_file_in_a_projects_place_do_not_fail_the_plan() {
    use std::os::unix::fs::PermissionsExt as _;
    let (setup, remote) = started();
    setup.create(&remote, "main", "one").await;
    let worktrees = setup.data.path().join("worktrees");
    write(worktrees.join(ProjectId::random().to_string()), "a file");
    let shut = worktrees.join(remote.project.to_string());
    let mode = |mode| {
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o000);
    let found = setup.workspaces.on_disk().await;
    mode(0o700);
    assert_eq!(found.unwrap(), crate::workspaces::OnDisk::default());
}

#[tokio::test]
async fn a_shut_clone_and_a_file_in_its_place_do_not_fail_the_plan() {
    use std::os::unix::fs::PermissionsExt as _;
    let (setup, remote) = started();
    let id = setup.create(&remote, "main", "one").await;
    let folder = setup.folder_of(remote.project, id);
    write(folder.with_file_name("left").join("a"), "a");
    let clone = setup.clone_of(remote.project);
    let clones = clone.parent().unwrap();
    let assert_planned = |place: &Path, found: Result<_, WorkspaceError>| {
        let found: crate::workspaces::OnDisk =
            found.unwrap_or_else(|error| panic!("{}: {error}", place.display()));
        let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
        assert_eq!(live, [(id, &folder)]);
        assert_eq!(
            names(&found.unclaimed),
            [format!("{}/left", remote.project)]
        );
    };
    for place in [&clone, clones] {
        let mode = |mode| {
            std::fs::set_permissions(place, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let found = setup.workspaces.on_disk().await;
        mode(0o700);
        assert_planned(place, found);

        std::fs::remove_dir_all(place).unwrap();
        std::fs::write(place, "a file").unwrap();
        assert_planned(place, setup.workspaces.on_disk().await);
    }
}

#[tokio::test]
async fn a_clone_that_cannot_be_looked_at_for_another_reason_fails_the_plan() {
    let (setup, remote) = started();
    setup.create(&remote, "main", "one").await;
    let clone = setup.clone_of(remote.project);
    std::fs::remove_dir_all(&clone).unwrap();
    std::os::unix::fs::symlink(&clone, &clone).unwrap();
    let failed = setup.workspaces.on_disk().await;
    assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");
}

#[tokio::test]
async fn a_machine_with_no_worktrees_has_nothing_on_disk() {
    let setup = Setup::new();
    assert_eq!(
        setup.workspaces.on_disk().await.unwrap(),
        crate::workspaces::OnDisk::default()
    );
}
