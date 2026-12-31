use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::clock::FakeClock;
use crate::workspaces::tidy::{ArchiveRefusals, Running, Tidy};
use crate::workspaces::writable::{self, MountsIn};

struct NoSessions;

impl Running for NoSessions {
    fn factory_sessions(&self) -> Vec<SessionId> {
        Vec::new()
    }

    fn at_rest(&self, _session: SessionId) -> bool {
        true
    }

    fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum By {
    Start,
    Tidy,
}

pub(super) const BOTH: [By; 2] = [By::Start, By::Tidy];

impl By {
    pub(super) async fn settles(self, workspaces: &Workspaces) {
        let workspaces = Workspaces {
            inner: Arc::clone(&workspaces.inner),
        };
        match self {
            By::Start => workspaces.sweep().await.unwrap(),
            By::Tidy => {
                Tidy::new(
                    Arc::new(workspaces),
                    Arc::new(NoSessions),
                    Arc::new(FakeClock::new()),
                    ArchiveRefusals::default(),
                )
                .pass()
                .await;
            }
        }
    }

    pub(super) async fn settles_after_a_stop(self, setup: &Setup) {
        self.settles(&setup.workspaces_as(setup.me, setup.store.clone()))
            .await;
    }
}

#[derive(Default)]
pub(super) struct Paused {
    seen: Mutex<Vec<PathBuf>>,
    open: AtomicBool,
}

impl Paused {
    pub(super) fn mounts(self: &Arc<Self>) -> MountsIn {
        let paused = Arc::clone(self);
        Arc::new(move |folder| {
            paused.seen.lock().unwrap().push(folder.to_path_buf());
            let start = Instant::now();
            while !paused.open.load(Ordering::SeqCst) && start.elapsed() < WAIT {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None)
        })
    }

    fn seen(&self) -> Vec<PathBuf> {
        self.seen.lock().unwrap().clone()
    }

    pub(super) fn go(&self) {
        self.open.store(true, Ordering::SeqCst);
    }

    pub(super) async fn reached(&self, deletions: usize) {
        until(|| self.seen().len() >= deletions).await;
    }
}

pub(super) async fn until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "it never came");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(super) fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

pub(super) fn with_mounts(setup: &mut Setup, mounts: MountsIn) {
    setup.workspaces = setup
        .workspaces_as(setup.me, setup.store.clone())
        .with_mounts(mounts);
}

fn read_only_tree(top: &Path) {
    let deep = top.join("cache").join("mod@v1").join("pkg");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::create_dir_all(top.join("cache").join("shut")).unwrap();
    for folder in [top, &top.join("cache"), &top.join("cache/mod@v1"), &deep] {
        std::fs::write(folder.join("file.go"), "package pkg\n").unwrap();
        chmod(&folder.join("file.go"), 0o444);
    }
    chmod(&top.join("cache").join("shut"), 0o000);
    for folder in [
        &deep,
        &top.join("cache/mod@v1"),
        &top.join("cache"),
        &top.to_path_buf(),
    ] {
        chmod(folder, 0o555);
    }
}

pub(super) fn aside(setup: &Setup, id: WorkspaceId) -> PathBuf {
    removing(setup).join(id.to_string())
}

pub(super) fn put_aside(setup: &Setup, id: WorkspaceId) -> PathBuf {
    let folder = aside(setup, id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("old.txt"), "old").unwrap();
    folder
}

pub(super) fn nothing_is_being_deleted(setup: &Setup) -> bool {
    setup.workspaces.inner.deleting.lock().unwrap().is_empty()
}

pub(super) async fn resume(setup: &Setup, id: WorkspaceId) -> Result<Restored, WorkspaceError> {
    let folder = setup.workspaces.inner.id_folder(setup.body(id).project, id);
    setup
        .workspaces
        .restore(id, Some(folder.to_string_lossy().into_owned()))
        .await
}

#[tokio::test]
async fn a_tree_of_read_only_folders_is_deleted() {
    for by in BOTH {
        let setup = Setup::new();
        read_only_tree(&aside(&setup, WorkspaceId::random()));

        by.settles(&setup.workspaces).await;

        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn an_archive_deletes_a_worktree_with_read_only_folders_in_it() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", "build/\n")]);
    let id = setup.create(&remote, "main", "go").await;
    let worktree = setup.folder_of(remote.project, id);
    read_only_tree(&worktree.join("build"));

    setup.workspaces.archive(id, false).await.unwrap();

    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
    until(|| nothing_is_being_deleted(&setup)).await;
}

#[tokio::test]
async fn a_link_out_of_the_tree_leaves_what_it_names_alone() {
    for by in BOTH {
        let setup = Setup::new();
        let outside = setup.remotes.path().join("outside");
        std::fs::create_dir_all(outside.join("inner")).unwrap();
        std::fs::write(outside.join("kept.txt"), "kept").unwrap();
        chmod(&outside.join("kept.txt"), 0o444);
        let tree = aside(&setup, WorkspaceId::random());
        std::fs::create_dir_all(&tree).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, aside(&setup, WorkspaceId::random())).unwrap();
        std::fs::hard_link(outside.join("kept.txt"), tree.join("same.txt")).unwrap();
        chmod(&outside.join("inner"), 0o555);
        chmod(&outside, 0o555);
        chmod(&tree, 0o555);

        by.settles(&setup.workspaces).await;
        emptied(&removing(&setup)).await;

        assert_eq!(mode(&outside), 0o555);
        assert_eq!(mode(&outside.join("inner")), 0o555);
        assert_eq!(mode(&outside.join("kept.txt")), 0o444);
        assert_eq!(
            std::fs::read_to_string(outside.join("kept.txt")).unwrap(),
            "kept"
        );
        chmod(&outside, 0o755);
        chmod(&outside.join("inner"), 0o755);
    }
}

#[tokio::test]
async fn a_folder_being_deleted_is_skipped() {
    for by in BOTH {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "gone").await;
        setup.workspaces.archive(id, false).await.unwrap();
        paused.reached(1).await;
        let unrecorded = put_aside(&setup, WorkspaceId::random());
        by.settles(&setup.workspaces).await;
        paused.reached(2).await;

        By::Start.settles(&setup.workspaces).await;
        By::Tidy.settles(&setup.workspaces).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        let seen = paused.seen();
        assert_eq!(seen.len(), 2, "{by:?} deleted a folder twice: {seen:?}");
        assert_eq!(seen[1], unrecorded);
        assert!(seen.iter().all(|folder| folder.exists()), "{seen:?}");
        paused.go();
        emptied(&removing(&setup)).await;
        until(|| nothing_is_being_deleted(&setup)).await;
    }
}

#[tokio::test]
async fn a_folder_that_names_no_workspace_or_whose_workspace_cannot_be_read_is_left() {
    for by in BOTH {
        let setup = Setup::new();
        let unreadable = WorkspaceId::random();
        rusqlite::Connection::open(setup.data.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO records (kind, id, owner, version, record)
                     VALUES ('workspace', ?1, ?2, 1, '{\"kind\":\"from-a-newer-build\"}')",
                rusqlite::params![unreadable.to_string(), MachineId::random().to_string()],
            )
            .unwrap();
        let unreadable = put_aside(&setup, unreadable);
        let stranger = removing(&setup).join("not-a-workspace");
        std::fs::create_dir_all(&stranger).unwrap();
        let shouted = removing(&setup).join(WorkspaceId::random().to_string().to_uppercase());
        std::fs::create_dir_all(&shouted).unwrap();
        let logs = Logged::default();
        let _guard = logs.capture();

        by.settles(&setup.workspaces).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert!(unreadable.join("old.txt").exists(), "{by:?}");
        assert!(stranger.exists(), "{by:?}");
        assert!(shouted.exists(), "{by:?}");
        let text = logs.text();
        assert!(text.contains("names no workspace"), "{text}");
        assert!(text.contains("could not be read"), "{text}");
    }
}

#[tokio::test]
async fn an_archived_workspaces_folder_is_deleted_under_a_new_name() {
    for by in BOTH {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "gone").await;
        setup.workspaces.archive(id, false).await.unwrap();
        emptied(&removing(&setup)).await;
        with_mounts(&mut setup, paused.mounts());
        let old = put_aside(&setup, id);

        by.settles(&setup.workspaces).await;
        paused.reached(1).await;

        assert!(!old.exists(), "{by:?} left the workspace's name taken");
        let renamed = paused.seen().remove(0);
        assert_eq!(renamed.parent(), Some(removing(&setup).as_path()));
        assert_ne!(renamed, old);
        let name = renamed.file_name().unwrap().to_str().unwrap();
        assert!(uuid::Uuid::parse_str(name).is_ok(), "{name}");
        assert!(renamed.join("old.txt").exists());
        paused.go();
        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn an_archived_workspaces_folder_that_cannot_be_renamed_waits_for_the_next_tidy() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "gone").await;
        setup.workspaces.archive(id, false).await.unwrap();
        emptied(&removing(&setup)).await;
        let old = put_aside(&setup, id);
        chmod(&removing(&setup), 0o555);

        by.settles(&setup.workspaces).await;

        assert!(nothing_is_being_deleted(&setup), "{by:?} kept a name");
        assert!(old.join("old.txt").exists());
        chmod(&removing(&setup), 0o755);
        By::Tidy.settles(&setup.workspaces).await;
        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn a_folder_with_no_record_is_deleted_under_its_own_name() {
    for by in BOTH {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let folder = put_aside(&setup, WorkspaceId::random());

        by.settles(&setup.workspaces).await;
        paused.reached(1).await;

        assert_eq!(paused.seen(), [folder]);
        paused.go();
        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn a_live_workspaces_folder_is_put_back_or_left_until_it_can_be() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "kept").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        std::fs::create_dir_all(removing(&setup)).unwrap();
        std::fs::rename(&worktree, aside(&setup, id)).unwrap();
        let parent = worktree.parent().unwrap().to_path_buf();

        for shut in [0o555, 0o000] {
            chmod(&parent, shut);
            by.settles(&setup.workspaces).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            chmod(&parent, 0o755);
            assert!(!worktree.exists());
            assert!(aside(&setup, id).join("notes.txt").exists(), "{by:?}");
        }
        by.settles(&setup.workspaces).await;

        assert_eq!(
            std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
            "mine"
        );
        assert!(!aside(&setup, id).exists());
        assert!(!setup.record(id).unwrap().deleted);
    }
}

#[tokio::test]
async fn a_live_workspaces_old_copy_is_left_while_its_own_folder_is_there() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "both").await;
        let copy = put_aside(&setup, id);

        by.settles(&setup.workspaces).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert!(copy.join("old.txt").exists(), "{by:?}");
        assert!(
            setup
                .folder_of(remote.project, id)
                .join("README.md")
                .exists()
        );
    }
}

#[tokio::test]
async fn a_live_workspaces_old_copy_does_not_take_the_place_of_its_own_empty_folder() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "emptied").await;
        let own = setup.folder_of(remote.project, id);
        std::fs::remove_dir_all(&own).unwrap();
        std::fs::create_dir(&own).unwrap();
        let copy = put_aside(&setup, id);

        by.settles(&setup.workspaces).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert!(copy.join("old.txt").exists(), "{by:?}");
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 0, "{by:?}");
    }
}

fn git_held_at_removal(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let (script, armed, held, go) = holding_git(dir);
    let text = std::fs::read_to_string(&script).unwrap();
    let held_at_status = "[ \"$1\" = status ]";
    assert!(text.contains(held_at_status), "{text}");
    let text = text.replace(held_at_status, "[ \"$1 $2\" = 'worktree remove' ]");
    std::fs::write(&script, text).unwrap();
    std::fs::write(armed, "").unwrap();
    (script, held, go)
}

#[tokio::test]
async fn a_tidy_while_an_archive_waits_on_git_deletes_nothing() {
    for by in BOTH {
        let mut setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n"), (".gitignore", "build/\n")]);
        let id = setup.create(&remote, "main", "locked").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::create_dir(worktree.join("build")).unwrap();
        std::fs::write(worktree.join("build").join("out.bin"), "o").unwrap();
        let path = worktree.to_string_lossy().into_owned();
        git(
            &setup.clone_of(remote.project),
            &["worktree", "lock", "--", &path],
        );
        let (git, held, go) = git_held_at_removal(setup.remotes.path());
        setup.workspaces = setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_git(&git);

        let archive = setup.workspaces.archive(id, false);
        let settling = async {
            until_there(&held).await;
            let there = aside(&setup, id).join("build").join("out.bin");
            assert!(there.exists());
            let settled = by.settles(&setup.workspaces);
            let release = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert!(there.exists(), "{by:?} touched a folder git may refuse");
                std::fs::write(&go, "").unwrap();
            };
            tokio::join!(settled, release);
        };
        let (archived, ()) = tokio::join!(archive, settling);

        assert!(archived.is_err());
        assert!(worktree.join("README.md").exists());
        assert!(worktree.join("build").join("out.bin").exists());
        assert_eq!(names_in(&removing(&setup)), Vec::<String>::new());
        assert!(!setup.record(id).unwrap().deleted);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StoppedAfter {
    TheMove,
    GitForgot,
    TheRecord,
}

pub(super) async fn archive_stopped(setup: &Setup, id: WorkspaceId, after: StoppedAfter) {
    let inner = &setup.workspaces.inner;
    let body = setup.body(id);
    let worktree = setup.folder_of(body.project, id);
    inner.move_aside(id, &worktree).await.unwrap();
    if after == StoppedAfter::TheMove {
        return;
    }
    inner
        .remove_worktree(&setup.clone_of(body.project), &worktree, true)
        .await
        .unwrap();
    if after == StoppedAfter::GitForgot {
        return;
    }
    inner.write(body, true).await.unwrap();
}

fn moved_aside(setup: &Setup, id: WorkspaceId, worktree: &Path) -> PathBuf {
    let folder = aside(setup, id);
    std::fs::create_dir_all(removing(setup)).unwrap();
    std::fs::rename(worktree, &folder).unwrap();
    folder
}

#[tokio::test]
async fn an_archive_puts_the_only_copy_back_before_it_looks_for_blockers() {
    for after in [StoppedAfter::TheMove, StoppedAfter::GitForgot] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "only-copy").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        archive_stopped(&setup, id, after).await;

        let refused = setup.workspaces.archive(id, false).await;

        let Err(WorkspaceError::Dirty(dirty)) = refused else {
            panic!("after {after:?}: {refused:?}");
        };
        if after == StoppedAfter::TheMove {
            assert_eq!(dirty.uncommitted, ["notes.txt"]);
        } else {
            assert!(dirty.detached);
        }
        assert!(!setup.record(id).unwrap().deleted);
        assert_eq!(
            std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
            "mine"
        );
        assert!(!aside(&setup, id).exists());

        setup.workspaces.archive(id, true).await.unwrap();
        assert!(setup.record(id).unwrap().deleted);
        assert!(!worktree.exists());
        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn an_archive_that_cannot_put_the_only_copy_back_changes_nothing() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "only-copy").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let folder = moved_aside(&setup, id, &worktree);
    let home = worktree.parent().unwrap();
    chmod(home, 0o555);

    let refused = setup.workspaces.archive(id, false).await;
    chmod(home, 0o755);

    let error = refused.unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Stranded { workspace, .. } if workspace == id),
        "{error:?}"
    );
    assert!(error.to_string().contains("was not archived"), "{error}");
    assert!(!setup.record(id).unwrap().deleted);
    assert!(folder.join("notes.txt").exists());

    let refused = setup.workspaces.archive(id, false).await;
    assert!(
        matches!(refused, Err(WorkspaceError::Dirty(_))),
        "{refused:?}"
    );
    assert!(worktree.join("notes.txt").exists());
}

#[tokio::test]
async fn an_old_copy_left_in_removing_does_not_stop_an_archive() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "both").await;
    let worktree = setup.folder_of(remote.project, id);
    put_aside(&setup, id);

    setup.workspaces.archive(id, false).await.unwrap();

    assert!(setup.record(id).unwrap().deleted);
    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn a_forced_archive_goes_on_when_the_only_copy_cannot_be_put_back() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "only-copy").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    moved_aside(&setup, id, &worktree);
    let home = worktree.parent().unwrap();
    chmod(home, 0o555);

    let archived = setup.workspaces.archive(id, true).await;
    chmod(home, 0o755);

    archived.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn a_workspace_whose_folder_is_named_for_its_branch_gets_it_back_there() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let (id, worktree) = setup.p1_workspace(&remote, "by-branch").await;
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        let folder = moved_aside(&setup, id, &worktree);

        by.settles(&setup.workspaces).await;

        assert!(!folder.exists(), "{by:?}");
        assert_eq!(
            git(&worktree, &["status", "--porcelain"]).trim(),
            "?? notes.txt",
            "{by:?}"
        );
        assert!(
            !setup
                .workspaces
                .inner
                .id_folder(remote.project, id)
                .exists()
        );
    }
}

fn git_that_cannot_list_worktrees(dir: &Path) -> PathBuf {
    let (script, ..) = holding_git(dir);
    let text = std::fs::read_to_string(&script).unwrap();
    let text = text.replacen(
        "#!/bin/sh\n",
        "#!/bin/sh\n[ \"$1 $2\" = 'worktree list' ] && exit 1\n",
        1,
    );
    std::fs::write(&script, text).unwrap();
    script
}

#[tokio::test]
async fn a_live_workspaces_folder_waits_while_git_cannot_list_the_worktrees() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let (id, worktree) = setup.p1_workspace(&remote, "by-branch").await;
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        let folder = moved_aside(&setup, id, &worktree);
        let broken = setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_git(&git_that_cannot_list_worktrees(setup.remotes.path()));
        let logs = Logged::default();
        let guard = logs.capture();

        by.settles(&broken).await;

        drop(guard);
        assert!(folder.join("notes.txt").exists(), "{by:?} moved it");
        assert!(!worktree.exists(), "{by:?}");
        let text = logs.text();
        assert!(
            text.contains("the worktrees of a live workspace's project could not be read"),
            "{text}"
        );

        by.settles(&setup.workspaces).await;

        assert!(!folder.exists(), "{by:?}");
        assert!(worktree.join("notes.txt").exists(), "{by:?}");
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn a_mount_point_is_refused_where_no_mount_table_is_read() {
    let error =
        writable::make_deletable(Path::new("/dev"), &writable::system_mounts()).unwrap_err();
    assert!(error.to_string().contains("is a mount point"), "{error}");
}

#[tokio::test]
async fn an_archive_stopped_part_way_ends_as_its_record_says() {
    for by in BOTH {
        for after in [
            StoppedAfter::TheMove,
            StoppedAfter::GitForgot,
            StoppedAfter::TheRecord,
        ] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "stopped").await;
            let worktree = setup.folder_of(remote.project, id);
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            archive_stopped(&setup, id, after).await;
            assert!(!worktree.exists());

            by.settles_after_a_stop(&setup).await;
            emptied(&removing(&setup)).await;

            let archived = after == StoppedAfter::TheRecord;
            assert_eq!(setup.record(id).unwrap().deleted, archived);
            assert_eq!(
                worktree.join("notes.txt").exists(),
                !archived,
                "{by:?} after {after:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_archive_that_cannot_store_its_record_deletes_nothing() {
    for detached in [false, true] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "unstored").await;
        let worktree = setup.folder_of(remote.project, id);
        if detached {
            detach(&setup, remote.project, "unstored");
        }
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        let db = rusqlite::Connection::open(setup.data.path().join("foundry.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
                 WHEN NEW.kind = 'workspace'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();

        let refused = setup.workspaces.archive(id, true).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        assert!(refused.is_err());
        assert!(!setup.record(id).unwrap().deleted);
        assert!(
            aside(&setup, id).join("notes.txt").exists(),
            "deleted before the record said archived, detached: {detached}"
        );
        By::Tidy.settles(&setup.workspaces).await;
        assert!(worktree.join("notes.txt").exists());
    }
}

#[tokio::test]
async fn an_archive_of_a_detached_folder_deletes_it() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let worktree = setup.folder_of(remote.project, id);
    detach(&setup, remote.project, "adrift");
    assert!(worktree.exists());

    setup.workspaces.archive(id, true).await.unwrap();

    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn resume_and_a_second_archive_never_meet_the_first_deletion() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    with_mounts(&mut setup, paused.mounts());
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "again").await;
    let worktree = setup.folder_of(remote.project, id);
    let whole = || {
        assert!(worktree.join("README.md").exists());
        assert_eq!(git(&worktree, &["status", "--porcelain"]).trim(), "");
    };

    setup.workspaces.archive(id, false).await.unwrap();
    paused.reached(1).await;
    assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
    whole();
    setup.workspaces.archive(id, false).await.unwrap();
    paused.reached(2).await;
    assert!(!worktree.exists());
    assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
    whole();
    By::Tidy.settles(&setup.workspaces).await;

    paused.go();
    emptied(&removing(&setup)).await;
    until(|| nothing_is_being_deleted(&setup)).await;

    whole();
    assert_eq!(paused.seen().len(), 2);
    assert!(!setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn resume_after_a_stop_settles_the_old_folder_first() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    with_mounts(&mut setup, paused.mounts());
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "back").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::write(worktree.join("notes.txt"), "old").unwrap();
    archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

    assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

    assert!(!aside(&setup, id).exists());
    assert!(worktree.join("README.md").exists());
    assert!(!worktree.join("notes.txt").exists());
    paused.go();
    emptied(&removing(&setup)).await;
    assert!(worktree.join("README.md").exists());
}

#[tokio::test]
async fn resume_that_cannot_settle_the_old_folder_changes_nothing_and_can_be_tried_again() {
    for shut in [0o555, 0o000] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "shut").await;
        let worktree = setup.folder_of(remote.project, id);
        archive_stopped(&setup, id, StoppedAfter::TheRecord).await;
        let record = setup.record(id).unwrap();
        let clone = setup.clone_of(remote.project);
        let listed = git(&clone, &["worktree", "list", "--porcelain"]);
        chmod(&removing(&setup), shut);

        let refused = resume(&setup, id).await;
        chmod(&removing(&setup), 0o755);

        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains(&id.to_string()), "{refused}");
        assert!(refused.contains("nothing was changed"), "{refused}");
        assert!(!worktree.exists());
        assert!(aside(&setup, id).join("README.md").exists());
        assert_eq!(setup.record(id).unwrap(), record);
        assert_eq!(git(&clone, &["worktree", "list", "--porcelain"]), listed);
        assert!(nothing_is_being_deleted(&setup));

        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
        assert!(worktree.join("README.md").exists());
        emptied(&removing(&setup)).await;
    }
}

#[tokio::test]
async fn resume_of_a_worktree_a_stopped_resume_made_settles_the_old_folder_too() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "half").await;
    let worktree = setup.folder_of(remote.project, id);
    setup.workspaces.archive(id, false).await.unwrap();
    emptied(&removing(&setup)).await;
    let branch = setup.body(id).branch;
    git(
        &setup.clone_of(remote.project),
        &[
            "worktree",
            "add",
            "-q",
            &worktree.to_string_lossy(),
            &branch,
        ],
    );
    put_aside(&setup, id);

    assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

    assert!(!aside(&setup, id).exists());
    emptied(&removing(&setup)).await;
    assert!(worktree.join("README.md").exists());
}

#[tokio::test]
async fn a_mount_fails_the_try_before_anything_is_deleted_and_each_tidy_tries_again() {
    let mut setup = Setup::new();
    let mounted = Arc::new(AtomicBool::new(true));
    let tries = Arc::new(Mutex::new(0));
    let (answer, count) = (Arc::clone(&mounted), Arc::clone(&tries));
    with_mounts(
        &mut setup,
        Arc::new(move |folder| {
            *count.lock().unwrap() += 1;
            Ok(answer
                .load(Ordering::SeqCst)
                .then(|| folder.join("cache").join("data")))
        }),
    );
    let folder = aside(&setup, WorkspaceId::random());
    read_only_tree(&folder);
    let logs = Logged::default();
    let _guard = logs.capture();

    for pass in 1..=2 {
        By::Tidy.settles(&setup.workspaces).await;
        until(|| *tries.lock().unwrap() == pass && nothing_is_being_deleted(&setup)).await;
        assert_eq!(mode(&folder), 0o555);
        assert_eq!(mode(&folder.join("cache/mod@v1/pkg")), 0o555);
        assert!(folder.join("cache/mod@v1/pkg/file.go").exists());
    }
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("could not be deleted"))
        .unwrap_or_else(|| panic!("no line says the deletion failed: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("the next tidy tries again"), "{line}");
    assert!(line.contains("cache/data"), "{line}");

    mounted.store(false, Ordering::SeqCst);
    By::Tidy.settles(&setup.workspaces).await;
    emptied(&removing(&setup)).await;
}

#[test]
fn the_mount_table_names_what_is_mounted_at_or_under_a_folder() {
    let table = b"22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
            40 22 8:1 /home /data/removing/one/a\\040b\\134c rw - ext4 /dev/sda1 rw\n\
            41 22 0:5 / /data/removing/two rw shared:2 master:1 - tmpfs tmpfs rw\n\
            42 22 0:5 / /data/removing/three-more rw - tmpfs tmpfs rw\n";
    let mounted = |top: &str| writable::mounted_in(table, Path::new(top));
    assert_eq!(
        mounted("/data/removing/one"),
        Some(PathBuf::from("/data/removing/one/a b\\c"))
    );
    assert_eq!(
        mounted("/data/removing/two"),
        Some(PathBuf::from("/data/removing/two"))
    );
    assert_eq!(mounted("/data/removing/three"), None);
    assert_eq!(mounted("/data/removing/two/under"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn this_machines_mounts_are_read() {
    let mounts = writable::system_mounts();
    assert_eq!(mounts(Path::new("/proc")).unwrap(), Some("/proc".into()));
    let plain = TempDir::new().unwrap();
    assert_eq!(mounts(plain.path()).unwrap(), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_mode_cannot_change_fails_the_pass_and_is_named() {
    let fixed = Path::new("/proc/self/fd");
    assert_eq!(mode(fixed), 0o500);
    let mounts: MountsIn = Arc::new(|_| Ok(None));
    let error = writable::make_deletable(fixed, &mounts).unwrap_err();
    assert!(error.to_string().contains("/proc/self/fd"), "{error}");
}

#[tokio::test]
async fn a_cache_being_deleted_is_not_deleted_again_by_a_tidy() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    let remote = setup.project(&[(".gitignore", "target/\n")]);
    with_mounts(&mut setup, paused.mounts());
    let id = setup.create(&remote, "main", "built").await;
    let target = setup.folder_of(remote.project, id).join("target");
    read_only_tree(&target.join("debug"));
    std::fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    let last_change = setup.workspaces.inner.last_change(id).await.unwrap();
    setup
        .workspaces
        .clear_caches(id, last_change)
        .await
        .unwrap();
    paused.reached(1).await;
    assert!(!target.exists());

    By::Tidy.settles(&setup.workspaces).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(paused.seen().len(), 1);
    paused.go();
    emptied(&removing(&setup)).await;
    until(|| nothing_is_being_deleted(&setup)).await;
}
