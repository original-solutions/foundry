use std::os::unix::fs::MetadataExt as _;
use std::sync::atomic::{AtomicBool, Ordering};

use super::settling::{
    BOTH, By, Paused, StoppedAfter, archive_stopped, aside, chmod, put_aside, resume, until,
    with_mounts,
};
use super::tidy_workspaces::{CACHE_TAG, Tidying, cache};
use super::widened_archive::Widening;
use super::*;
use crate::store::cleanups::{Cleaned, Cleanup, CleanupState};
use crate::usage::unix_now;
use crate::workspaces::tidy::{BUILD_QUIET_FOR, MERGED_QUIET_FOR, UNSHIPPED_QUIET_FOR};

const DAY: i64 = 86_400;

fn rows(setup: &Setup) -> Vec<Cleanup> {
    let store = setup.store.lock().unwrap();
    let mut rows = store.open_cleanups().unwrap();
    rows.extend(store.done_cleanups(None).unwrap());
    rows.sort_by_key(|row| row.id);
    rows
}

async fn ended(setup: &Setup, count: usize) -> Vec<Cleanup> {
    until(|| {
        let rows = rows(setup);
        rows.len() == count && rows.iter().all(|row| row.state == CleanupState::Done)
    })
    .await;
    rows(setup)
}

async fn only(setup: &Setup) -> Cleanup {
    ended(setup, 1).await.remove(0)
}

async fn none(setup: &Setup) {
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rows(setup), []);
}

fn is_for(row: &Cleanup, setup: &Setup, id: WorkspaceId, kind: &str, reason: &str) {
    let body = setup.record(id).unwrap().body;
    assert_eq!(
        (
            row.kind.as_str(),
            row.reason.as_str(),
            row.project,
            row.workspace,
            row.name.as_deref()
        ),
        (
            kind,
            reason,
            Some(body.project),
            Some(id),
            Some(body.name.as_str())
        )
    );
}

fn written(path: &Path, bytes: usize) -> u64 {
    std::fs::write(path, vec![7; bytes]).unwrap();
    std::fs::File::open(path).unwrap().sync_all().unwrap();
    std::fs::metadata(path).unwrap().blocks() * 512
}

fn by_hand() -> Cleaned {
    Cleaned {
        project: Some(ProjectId::random()),
        workspace: Some(WorkspaceId::random()),
        name: Some("stopped".into()),
        kind: "worktree",
        reason: "archived by hand",
    }
}

fn started(setup: &Setup, folder: WorkspaceId) -> i64 {
    let mut store = setup.store.lock().unwrap();
    store.start_cleanup(folder, unix_now(), &by_hand()).unwrap()
}

#[tokio::test]
async fn an_archive_by_a_person_is_logged_with_its_size() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    with_mounts(&mut setup, paused.mounts());
    let remote = setup.project(&[(".gitignore", "out/\n")]);
    let id = setup.create(&remote, "main", "mine").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::create_dir(worktree.join("out")).unwrap();
    let size = written(&worktree.join("out/big.bin"), 300_000);
    let before = unix_now();

    setup.workspaces.archive(id, false).await.unwrap();
    paused.reached(1).await;

    let waiting = rows(&setup).remove(0);
    is_for(&waiting, &setup, id, "worktree", "archived by hand");
    assert_eq!(waiting.state, CleanupState::Waiting);
    assert_eq!((waiting.ended, waiting.bytes), (None, None));
    let folder = waiting.folder.unwrap();
    assert!(aside(&setup, folder).exists());
    assert!((before..=unix_now()).contains(&waiting.at));

    paused.go();
    let done = only(&setup).await;
    is_for(&done, &setup, id, "worktree", "archived by hand");
    assert!(done.bytes.unwrap() >= size, "{done:?}");
    assert!(done.ended.unwrap() >= done.at);
    assert_eq!((done.tries, done.error), (0, None));
    assert!(!aside(&setup, folder).exists());
}

#[tokio::test]
async fn an_archive_of_a_factory_workspace_is_logged_as_the_factorys_whoever_asked() {
    for (restarted, force) in [(false, false), (true, true)] {
        let mut setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup
            .make(
                &remote,
                "built",
                new_branch("main", "fac/1-1"),
                Provision::None,
                tag(remote.project, "1"),
            )
            .await
            .unwrap();
        if restarted {
            setup.workspaces = setup.workspaces_as(setup.me, setup.store.clone());
        }

        setup.workspaces.archive(id, force).await.unwrap();

        let row = only(&setup).await;
        is_for(&row, &setup, id, "worktree", "factory workspace archived");
    }
}

#[tokio::test]
async fn a_merged_workspace_the_tidy_archives_is_logged_as_merged() {
    let t = Tidying::new();
    let (id, _, head) = t.pushed("merged").await;
    let mut tidy = t.tidy("MERGED", &head);

    tidy.pass().await;
    t.clock.advance(MERGED_QUIET_FOR);
    tidy.pass().await;

    let row = only(&t.setup).await;
    is_for(&row, &t.setup, id, "worktree", "merged, quiet for 1 hour");
}

#[tokio::test]
async fn an_unshipped_workspace_the_tidy_archives_is_logged_as_nothing_to_ship() {
    let t = Widening::new();
    let (id, _) = t.unshipped("empty").await;
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    let row = only(&t.setup).await;
    let reason = "nothing to ship, quiet for 24 hours";
    is_for(&row, &t.setup, id, "worktree", reason);
}

#[tokio::test]
async fn a_build_cache_the_tidy_clears_is_logged_as_build_files() {
    let t = Tidying::new();
    let (id, worktree, head) = t.pushed("built").await;
    cache(&worktree, "target", Some(CACHE_TAG));
    let mut tidy = t.tidy("OPEN", &head);

    tidy.pass().await;
    t.clock.advance(BUILD_QUIET_FOR);
    tidy.pass().await;

    let row = only(&t.setup).await;
    is_for(&row, &t.setup, id, "build_files", "quiet for 12 hours");
    assert!(row.bytes.is_some());
    assert!(worktree.exists());
}

#[tokio::test]
async fn an_archived_workspaces_folder_an_earlier_run_left_is_logged_as_that() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "left").await;
        archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

        by.settles_after_a_stop(&setup).await;

        let row = only(&setup).await;
        is_for(&row, &setup, id, "worktree", "left by an earlier run");
    }
}

#[tokio::test]
async fn an_old_folder_a_resume_deletes_is_logged_as_left_by_an_earlier_run() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "left").await;
    archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

    assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

    let row = only(&setup).await;
    is_for(&row, &setup, id, "worktree", "left by an earlier run");
}

#[tokio::test]
async fn a_folder_with_no_record_is_logged_as_unknown() {
    for by in BOTH {
        let setup = Setup::new();
        let folder = WorkspaceId::random();
        put_aside(&setup, folder);

        by.settles(&setup.workspaces).await;

        let row = only(&setup).await;
        assert_eq!(
            (row.kind.as_str(), row.reason.as_str()),
            ("unknown", "left by an earlier run")
        );
        assert_eq!((row.project, row.workspace, row.name), (None, None, None));
        assert_eq!(row.folder, Some(folder));
    }
}

#[tokio::test]
async fn a_removal_in_place_is_logged_as_done_with_no_size() {
    for detached in [false, true] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "in-place").await;
        if detached {
            detach(&setup, remote.project, "in-place");
        }
        std::fs::write(removing(&setup), "not a folder").unwrap();
        let before = unix_now();

        setup.workspaces.archive(id, detached).await.unwrap();

        let row = rows(&setup).remove(0);
        is_for(&row, &setup, id, "worktree", "archived by hand");
        assert_eq!(row.state, CleanupState::Done);
        assert_eq!((row.folder, row.bytes, row.tries), (None, None, 0));
        assert!(before <= row.at && row.at <= row.ended.unwrap());
        assert_eq!(rows(&setup).len(), 1);
    }
}

#[tokio::test]
async fn a_folder_git_no_longer_lists_is_logged_once_with_its_size() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let size = written(
        &detach(&setup, remote.project, "adrift").join("big.bin"),
        30_000,
    );

    setup.workspaces.archive(id, true).await.unwrap();

    let row = only(&setup).await;
    is_for(&row, &setup, id, "worktree", "archived by hand");
    assert!(row.folder.is_some());
    assert!(row.bytes.unwrap() >= size, "{row:?}");
}

#[tokio::test]
async fn an_archive_that_also_deletes_an_old_copy_logs_both() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "both").await;
    put_aside(&setup, id);

    setup.workspaces.archive(id, false).await.unwrap();

    let rows = ended(&setup, 2).await;
    for row in &rows {
        is_for(row, &setup, id, "worktree", "archived by hand");
    }
    assert_eq!((rows[0].folder, rows[0].bytes), (None, None));
    assert!(rows[1].folder.is_some() && rows[1].bytes.is_some());
}

#[tokio::test]
async fn an_archive_that_is_refused_or_that_git_stops_logs_nothing() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let dirty = setup.create(&remote, "main", "dirty").await;
    let locked = setup.create(&remote, "main", "locked").await;
    let folder = setup.folder_of(remote.project, dirty);
    std::fs::write(folder.join("notes.txt"), "mine").unwrap();
    let folder = setup.folder_of(remote.project, locked);
    git(
        &setup.clone_of(remote.project),
        &["worktree", "lock", "--", folder.to_str().unwrap()],
    );

    assert!(setup.workspaces.archive(dirty, false).await.is_err());
    assert!(setup.workspaces.archive(locked, true).await.is_err());

    assert!(folder.join("README.md").exists());
    none(&setup).await;
}

#[tokio::test]
async fn a_removal_in_place_that_fails_logs_nothing() {
    for detached in [false, true] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "in-place").await;
        let folder = setup.folder_of(remote.project, id);
        if detached {
            detach(&setup, remote.project, "in-place");
        }
        std::fs::write(removing(&setup), "not a folder").unwrap();
        chmod(folder.parent().unwrap(), 0o555);

        let refused = setup.workspaces.archive(id, detached).await;
        chmod(folder.parent().unwrap(), 0o755);

        assert!(refused.is_err(), "detached: {detached}");
        assert!(!setup.record(id).unwrap().deleted);
        none(&setup).await;
    }
}

#[tokio::test]
async fn an_archive_that_cannot_store_its_record_logs_nothing() {
    for in_place in [false, true] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "unstored").await;
        if in_place {
            std::fs::write(removing(&setup), "not a folder").unwrap();
        }
        rusqlite::Connection::open(setup.data.path().join("foundry.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
                     WHEN NEW.kind = 'workspace'
                     BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
            )
            .unwrap();

        assert!(setup.workspaces.archive(id, false).await.is_err());

        none(&setup).await;
    }
}

#[tokio::test]
async fn an_archive_that_finds_no_folder_logs_nothing() {
    for listed in [true, false] {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "gone").await;
        std::fs::remove_dir_all(setup.folder_of(remote.project, id)).unwrap();
        if !listed {
            git(&setup.clone_of(remote.project), &["worktree", "prune"]);
        }

        setup.workspaces.archive(id, true).await.unwrap();

        assert!(setup.record(id).unwrap().deleted);
        none(&setup).await;
    }
}

#[tokio::test]
async fn a_live_workspaces_folder_that_is_put_back_or_left_logs_nothing() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let back = setup.create(&remote, "main", "back").await;
        let left = setup.create(&remote, "main", "left").await;
        archive_stopped(&setup, back, StoppedAfter::TheMove).await;
        let kept = put_aside(&setup, left);

        by.settles(&setup.workspaces).await;

        assert!(setup.folder_of(remote.project, back).exists(), "{by:?}");
        assert!(kept.exists(), "{by:?}");
        none(&setup).await;
    }
}

#[tokio::test]
async fn only_files_with_a_single_link_add_to_the_size() {
    let setup = Setup::new();
    let folder = put_aside(&setup, WorkspaceId::random());
    let outside = setup.remotes.path().join("shared.bin");
    written(&outside, 500_000);
    std::fs::create_dir_all(folder.join("deep/er")).unwrap();
    std::fs::hard_link(&outside, folder.join("deep/shared.bin")).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("link")).unwrap();
    let sizes = [
        written(&folder.join("old.txt"), 3),
        written(&folder.join("deep/one.bin"), 40_000),
        written(&folder.join("deep/er/two.bin"), 90_000),
        std::fs::symlink_metadata(folder.join("link"))
            .unwrap()
            .blocks()
            * 512,
    ];

    By::Tidy.settles(&setup.workspaces).await;

    let row = only(&setup).await;
    assert_eq!(row.bytes, Some(sizes.iter().sum()));
    assert_eq!(std::fs::metadata(&outside).unwrap().len(), 500_000);
}

#[tokio::test]
async fn the_size_is_stored_before_anything_is_deleted() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    with_mounts(&mut setup, paused.mounts());
    let folder = put_aside(&setup, WorkspaceId::random());
    let size = written(&folder.join("old.txt"), 30_000);
    By::Tidy.settles(&setup.workspaces).await;
    paused.reached(1).await;

    let store = setup.store.clone();
    let kept = tokio::task::spawn_blocking(move || {
        let _busy = store.lock().unwrap();
        paused.go();
        std::thread::sleep(Duration::from_millis(300));
        folder.join("old.txt").exists()
    })
    .await
    .unwrap();

    assert!(kept, "the folder went before its size was stored");
    assert_eq!(only(&setup).await.bytes, Some(size));
}

#[test]
fn a_file_that_goes_while_the_folder_is_measured_fails_nothing() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("shrinking");
    let mounts: writable::MountsIn = Arc::new(|_| Ok(None));
    for _ in 0..20 {
        std::fs::create_dir_all(&folder).unwrap();
        let files: Vec<_> = (0..500).map(|n| folder.join(n.to_string())).collect();
        for file in &files {
            std::fs::write(file, "x").unwrap();
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for file in &files {
                    std::fs::remove_file(file).unwrap();
                }
            });
            writable::make_deletable(&folder, &mounts).unwrap();
        });
    }
}

#[tokio::test]
async fn a_file_moved_aside_is_measured_too() {
    let setup = Setup::new();
    std::fs::create_dir_all(removing(&setup)).unwrap();
    let size = written(&aside(&setup, WorkspaceId::random()), 20_000);

    By::Tidy.settles(&setup.workspaces).await;

    assert_eq!(only(&setup).await.bytes, Some(size));
}

#[tokio::test]
async fn a_row_a_stopped_run_left_waiting_ends_done_with_its_size() {
    for by in BOTH {
        let setup = Setup::new();
        let folder = WorkspaceId::random();
        let size = written(&put_aside(&setup, folder).join("old.txt"), 10_000);
        let id = started(&setup, folder);

        by.settles_after_a_stop(&setup).await;

        let row = only(&setup).await;
        assert_eq!((row.id, row.bytes, row.tries), (id, Some(size), 0));
        assert_eq!(row.reason, "archived by hand");
        assert_eq!(row.name.as_deref(), Some("stopped"));
    }
}

#[tokio::test]
async fn a_row_whose_folder_is_gone_ends_done_with_no_size_at_the_next_tidy() {
    let setup = Setup::new();
    let waiting = started(&setup, WorkspaceId::random());
    let failed = started(&setup, WorkspaceId::random());
    {
        let mut store = setup.store.lock().unwrap();
        store.measure_cleanup(waiting, 4_096).unwrap();
        store.fail_cleanup(failed, "Permission denied").unwrap();
    }
    let before = unix_now();

    By::Tidy.settles_after_a_stop(&setup).await;

    let rows = rows(&setup);
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!((row.state, row.bytes), (CleanupState::Done, None));
        assert!(row.ended.unwrap() >= before);
    }
}

#[tokio::test]
async fn a_row_whose_folder_is_being_deleted_is_not_ended_by_a_tidy() {
    let setup = Setup::new();
    let folder = WorkspaceId::random();
    started(&setup, folder);
    let deleting = &setup.workspaces.inner.deleting;
    deleting.lock().unwrap().insert(folder);

    By::Tidy.settles(&setup.workspaces).await;
    assert_eq!(rows(&setup)[0].state, CleanupState::Waiting);

    deleting.lock().unwrap().remove(&folder);
    By::Tidy.settles(&setup.workspaces).await;
    assert_eq!(rows(&setup)[0].state, CleanupState::Done);
}

fn a_waiting_and_a_failed_row(setup: &Setup) -> Vec<Cleanup> {
    let (waiting, failed) = (WorkspaceId::random(), WorkspaceId::random());
    for folder in [waiting, failed] {
        put_aside(setup, folder);
        let row = started(setup, folder);
        let mut store = setup.store.lock().unwrap();
        store.measure_cleanup(row, 4_096).unwrap();
        if folder == failed {
            store.fail_cleanup(row, "Permission denied").unwrap();
        }
    }
    let rows = rows(setup);
    assert_eq!(
        rows.iter().map(|row| row.state).collect::<Vec<_>>(),
        [CleanupState::Waiting, CleanupState::Failed]
    );
    rows
}

#[tokio::test]
async fn a_row_whose_folder_is_still_there_is_left_as_it_is() {
    let setup = Setup::new();
    let before = a_waiting_and_a_failed_row(&setup);

    setup.workspaces.settle_cleanups().await;

    assert_eq!(rows(&setup), before);
}

#[tokio::test]
async fn a_row_whose_folder_cannot_be_looked_at_is_left_as_it_is() {
    let setup = Setup::new();
    let before = a_waiting_and_a_failed_row(&setup);
    let folder = aside(&setup, before[0].folder.unwrap());
    let removing = folder.parent().unwrap();

    chmod(removing, 0o000);
    let looked = std::fs::symlink_metadata(&folder).map_err(|error| error.kind());
    setup.workspaces.settle_cleanups().await;
    chmod(removing, 0o755);

    assert_eq!(looked.err(), Some(std::io::ErrorKind::PermissionDenied));
    assert_eq!(rows(&setup), before);
}

#[tokio::test]
async fn an_error_this_build_does_not_know_is_logged_by_its_kind_alone() {
    let mut setup = Setup::new();
    with_mounts(
        &mut setup,
        Arc::new(|_| {
            let why = "/some/path: denied";
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                why,
            ))
        }),
    );
    put_aside(&setup, WorkspaceId::random());

    By::Tidy.settles(&setup.workspaces).await;
    until(|| {
        rows(&setup)
            .iter()
            .any(|row| row.state == CleanupState::Failed)
    })
    .await;

    assert_eq!(rows(&setup)[0].error.as_deref(), Some("Permission denied"));
}

#[tokio::test]
async fn a_failed_row_stays_failed_while_it_is_tried_again() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    let (mounted, wait) = (AtomicBool::new(true), paused.mounts());
    with_mounts(
        &mut setup,
        Arc::new(move |folder| {
            if mounted.swap(false, Ordering::SeqCst) {
                return Ok(Some(folder.join("data")));
            }
            wait(folder)
        }),
    );
    put_aside(&setup, WorkspaceId::random());

    By::Tidy.settles(&setup.workspaces).await;
    until(|| rows(&setup)[0].state == CleanupState::Failed).await;
    let failed = rows(&setup).remove(0);
    assert_eq!((failed.tries, failed.bytes, failed.ended), (1, None, None));
    assert_eq!(failed.error.as_deref(), Some("Is a mount point"));

    until(|| super::settling::nothing_is_being_deleted(&setup)).await;
    By::Tidy.settles(&setup.workspaces).await;
    paused.reached(1).await;
    assert_eq!(rows(&setup), std::slice::from_ref(&failed));

    By::Tidy.settles(&setup.workspaces).await;
    assert_eq!(
        rows(&setup),
        std::slice::from_ref(&failed),
        "a skipped folder counted"
    );

    paused.go();
    let done = only(&setup).await;
    assert_eq!((done.id, done.tries), (failed.id, 1));
    assert!(done.bytes.is_some());
}

#[tokio::test]
async fn the_first_size_is_kept_through_later_tries() {
    let setup = Setup::new();
    let size = written(
        &put_aside(&setup, WorkspaceId::random()).join("old.txt"),
        70_000,
    );
    chmod(&removing(&setup), 0o555);

    for tries in 1..=2 {
        By::Tidy.settles(&setup.workspaces).await;
        until(|| {
            rows(&setup)[0].tries == tries && super::settling::nothing_is_being_deleted(&setup)
        })
        .await;
        let row = rows(&setup).remove(0);
        assert_eq!(row.state, CleanupState::Failed);
        assert_eq!(row.bytes, Some(size));
        assert_eq!(row.error.as_deref(), Some("Permission denied"));
    }

    chmod(&removing(&setup), 0o755);
    By::Tidy.settles(&setup.workspaces).await;
    let row = only(&setup).await;
    assert_eq!((row.bytes, row.tries), (Some(size), 2));
}

#[tokio::test]
async fn a_store_that_cannot_be_written_still_lets_the_folder_go() {
    for by in BOTH {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "unlogged").await;
        archive_stopped(&setup, id, StoppedAfter::TheRecord).await;
        setup.store.lock().unwrap().refuse_writes(true);
        let logs = Logged::default();
        let _guard = logs.capture();

        by.settles(&setup.workspaces).await;
        emptied(&removing(&setup)).await;

        setup.store.lock().unwrap().refuse_writes(false);
        assert_eq!(rows(&setup), []);
        let text = logs.text();
        let warned = text
            .lines()
            .any(|line| line.contains("WARN") && line.contains("a cleanup could not be logged"));
        assert!(warned, "{by:?}: {text}");
    }
}

#[tokio::test]
async fn a_store_that_stops_being_written_part_way_leaves_the_end_to_the_next_tidy() {
    let mut setup = Setup::new();
    let paused = Arc::new(Paused::default());
    with_mounts(&mut setup, paused.mounts());
    put_aside(&setup, WorkspaceId::random());
    By::Tidy.settles(&setup.workspaces).await;
    paused.reached(1).await;
    setup.store.lock().unwrap().refuse_writes(true);

    paused.go();
    emptied(&removing(&setup)).await;
    until(|| super::settling::nothing_is_being_deleted(&setup)).await;
    setup.store.lock().unwrap().refuse_writes(false);
    assert_eq!(rows(&setup)[0].state, CleanupState::Waiting);

    By::Tidy.settles(&setup.workspaces).await;
    let row = only(&setup).await;
    assert_eq!((row.bytes, row.tries), (None, 0));
}

#[tokio::test]
async fn a_log_that_cannot_be_read_or_pruned_is_not_warned_of_as_a_missing_row() {
    let setup = Setup::new();
    started(&setup, WorkspaceId::random());
    rusqlite::Connection::open(setup.data.path().join("foundry.db"))
        .unwrap()
        .execute("UPDATE cleanups SET folder = 'unreadable'", [])
        .unwrap();
    setup.store.lock().unwrap().refuse_writes(true);
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.settle_cleanups().await;

    let text = logs.text();
    assert!(text.contains("the cleanup log could not be read"), "{text}");
    assert!(text.contains("old cleanups could not be deleted"), "{text}");
    assert!(!text.contains("could not be logged"), "{text}");
}

#[tokio::test]
async fn a_done_row_goes_90_days_after_it_ended() {
    let setup = Setup::new();
    let now = unix_now();
    {
        let mut store = setup.store.lock().unwrap();
        for days in [91, 90, 89] {
            let ended = now - days * DAY;
            store
                .record_cleanup_in_place(ended - DAY, ended, &by_hand())
                .unwrap();
        }
    }

    By::Tidy.settles(&setup.workspaces).await;

    let kept: Vec<_> = rows(&setup).into_iter().map(|row| row.ended).collect();
    assert_eq!(kept, [Some(now - 89 * DAY)]);
}
