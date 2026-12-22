use std::cell::RefCell;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use foundry_proto::ids::{MachineId, WorkspaceId};
use tempfile::TempDir;

use super::*;
use crate::terminals::Terminals;
use crate::test_log::Logged;
use crate::workspaces::{LiveWorktree, Unclaimed};

const ON: &dyn Fn(&Path) -> bool = &|_| true;

fn root() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    (dir, path)
}

fn write(path: &Path, kib: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::File::create(path).unwrap();
    file.write_all(&vec![7; kib * 1024]).unwrap();
    file.sync_all().unwrap();
}

fn disk(paths: &[&Path]) -> u64 {
    paths
        .iter()
        .map(|path| fs::symlink_metadata(path).unwrap().blocks() * 512)
        .sum()
}

fn places(data: &Path) -> Places {
    Places {
        data: data.to_path_buf(),
        user_home: None,
        platform: Platform::Linux,
        listed_over: LISTED_OVER,
    }
}

fn measured(places: &Places, on_disk: &OnDisk) -> Measurement {
    measure(places, on_disk, ON).unwrap()
}

fn live(folder: &Path, build_files: &[&Path]) -> LiveWorktree {
    LiveWorktree {
        id: WorkspaceId::random(),
        folder: folder.to_path_buf(),
        build_files: build_files.iter().map(|path| path.to_path_buf()).collect(),
    }
}

fn four(m: &Measurement) -> [u64; 4] {
    [m.worktrees, m.build_files, m.clones, m.foundry]
}

#[test]
fn each_part_holds_its_own_folders_and_the_parts_add_up_to_the_volume() {
    let (_dir, data) = root();
    let worktree = data.join("worktrees/p/one");
    let target = worktree.join("target");
    write(&worktree.join("src/a"), 8);
    write(&target.join("debug/b"), 40);
    write(&data.join("clones/p.git/c"), 16);
    write(&data.join("fetches/p.git/d"), 24);
    write(&data.join("removing/x/e"), 12);
    write(&data.join("foundry.db"), 4);
    let on_disk = OnDisk {
        workspaces: vec![live(&worktree, &[&target])],
        unclaimed: Vec::new(),
    };

    let m = measured(&places(&data), &on_disk);
    let at = |name: &str| data.join(name);
    assert_eq!(
        four(&m),
        [
            disk(&[
                &at("worktrees"),
                &at("worktrees/p"),
                &worktree,
                &worktree.join("src"),
                &worktree.join("src/a"),
            ]),
            disk(&[&target, &target.join("debug"), &target.join("debug/b")]),
            disk(&[
                &at("clones"),
                &at("clones/p.git"),
                &at("clones/p.git/c"),
                &at("fetches"),
                &at("fetches/p.git"),
                &at("fetches/p.git/d"),
            ]),
            disk(&[
                &data,
                &at("removing"),
                &at("removing/x"),
                &at("removing/x/e"),
                &at("foundry.db"),
            ]),
        ]
    );
    assert_eq!(m.unread, 0);
    let other = m.other.expect("a small folder is less than its volume");
    assert_eq!(four(&m).iter().sum::<u64>() + other + m.free, m.size);
    assert_eq!(m.size, machine::volume(&data).unwrap().size);
}

#[test]
fn other_is_not_known_when_the_parts_and_free_add_up_to_more_than_the_volume() {
    let volume = machine::Volume {
        size: 100,
        free: 40,
    };
    let parts = |foundry| Parts {
        worktrees: 10,
        build_files: 20,
        clones: 5,
        foundry,
    };
    assert_eq!(other(volume, parts(5)), Some(20));
    assert_eq!(other(volume, parts(25)), Some(0));
    assert_eq!(other(volume, parts(26)), None);
    assert_eq!(other(volume, parts(u64::MAX)), None);
}

#[test]
fn a_hard_linked_file_counts_once_in_the_first_part_that_holds_it() {
    let (_dir, data) = root();
    let worktree = data.join("worktrees/p/one");
    let target = worktree.join("target");
    let first = worktree.join("a");
    write(&first, 64);
    for link in [
        worktree.join("again"),
        target.join("a"),
        data.join("clones/a"),
        data.join("logs/a"),
    ] {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::hard_link(&first, link).unwrap();
    }
    write(&target.join("b"), 32);
    fs::hard_link(target.join("b"), data.join("clones/b")).unwrap();
    let on_disk = OnDisk {
        workspaces: vec![live(&worktree, &[&target])],
        unclaimed: Vec::new(),
    };

    let m = measured(&places(&data), &on_disk);
    let folders = disk(&[
        &data.join("worktrees"),
        &data.join("worktrees/p"),
        &worktree,
    ]);
    assert_eq!(
        four(&m),
        [
            folders + disk(&[&first]),
            disk(&[&target, &target.join("b")]),
            disk(&[&data.join("clones")]),
            disk(&[&data, &data.join("logs")]),
        ]
    );
}

#[test]
fn a_symlink_is_not_followed() {
    let (_dir, data) = root();
    let (_other, elsewhere) = root();
    write(&elsewhere.join("big"), 256);
    let worktree = data.join("worktrees/p/one");
    fs::create_dir_all(&worktree).unwrap();
    symlink(&elsewhere, worktree.join("folder")).unwrap();
    symlink(elsewhere.join("big"), worktree.join("file")).unwrap();
    symlink(&elsewhere, data.join("clones")).unwrap();
    let on_disk = OnDisk {
        workspaces: vec![live(&worktree, &[&worktree.join("folder")])],
        unclaimed: Vec::new(),
    };

    let m = measured(&places(&data), &on_disk);
    let links = [worktree.join("folder"), worktree.join("file")];
    assert_eq!(
        four(&m),
        [
            disk(&[
                &data.join("worktrees"),
                &data.join("worktrees/p"),
                &worktree,
                &links[0],
                &links[1],
            ]),
            0,
            disk(&[&data.join("clones")]),
            disk(&[&data]),
        ]
    );
}

#[test]
fn a_folder_that_is_not_a_listed_build_folder_counts_as_the_worktree() {
    let (_dir, data) = root();
    let worktree = data.join("worktrees/p/one");
    write(&worktree.join("target/a"), 40);
    let on_disk = OnDisk {
        workspaces: vec![live(&worktree, &[])],
        unclaimed: Vec::new(),
    };
    let m = measured(&places(&data), &on_disk);
    assert_eq!(m.build_files, 0);
    assert_eq!(m.workspaces[0].build_files, 0);
    assert_eq!(
        m.workspaces[0].worktree,
        disk(&[
            &worktree,
            &worktree.join("target"),
            &worktree.join("target/a")
        ])
    );
}

#[test]
fn a_build_folder_inside_another_counts_once() {
    let (_dir, data) = root();
    let worktree = data.join("worktrees/p/one");
    let outer = worktree.join("target");
    let inner = outer.join("node_modules");
    write(&inner.join("a"), 40);
    let on_disk = OnDisk {
        workspaces: vec![live(&worktree, &[&inner, &outer])],
        unclaimed: Vec::new(),
    };
    let m = measured(&places(&data), &on_disk);
    assert_eq!(m.build_files, disk(&[&outer, &inner, &inner.join("a")]));
}

#[test]
fn each_live_workspace_and_each_unclaimed_entry_has_its_own_size() {
    let (_dir, data) = root();
    let project = data.join("worktrees/p");
    let (one, two) = (project.join("one"), project.join("two"));
    let (left, file) = (project.join("left"), data.join("worktrees/notes"));
    write(&one.join("a"), 8);
    write(&one.join("target/b"), 16);
    write(&two.join("dist/c"), 24);
    write(&left.join("d"), 32);
    write(&file, 48);
    write(&project.join("one.factory"), 4);
    let on_disk = OnDisk {
        workspaces: vec![
            live(&one, &[&one.join("target")]),
            live(&two, &[&two.join("dist")]),
        ],
        unclaimed: vec![
            Unclaimed {
                name: "notes".into(),
                path: file.clone(),
            },
            Unclaimed {
                name: "p/left".into(),
                path: left.clone(),
            },
        ],
    };

    let m = measured(&places(&data), &on_disk);
    assert_eq!(
        m.workspaces,
        [
            WorkspaceSize {
                id: on_disk.workspaces[0].id,
                worktree: disk(&[&one, &one.join("a")]),
                build_files: disk(&[&one.join("target"), &one.join("target/b")]),
            },
            WorkspaceSize {
                id: on_disk.workspaces[1].id,
                worktree: disk(&[&two]),
                build_files: disk(&[&two.join("dist"), &two.join("dist/c")]),
            },
        ]
    );
    let named = |name: &str, bytes| NamedSize {
        name: name.into(),
        bytes,
    };
    assert_eq!(
        m.unclaimed,
        [
            named("notes", disk(&[&file])),
            named("p/left", disk(&[&left, &left.join("d")])),
        ]
    );
    let of_worktrees: u64 = m.workspaces.iter().map(|w| w.worktree).sum::<u64>()
        + m.unclaimed.iter().map(|entry| entry.bytes).sum::<u64>();
    assert_eq!(
        m.worktrees,
        of_worktrees
            + disk(&[
                &data.join("worktrees"),
                &project,
                &project.join("one.factory")
            ])
    );
}

#[test]
fn a_data_folder_reached_through_a_symlink_is_measured_the_same() {
    let (_dir, data) = root();
    let (_other, elsewhere) = root();
    let through = elsewhere.join("foundry");
    symlink(&data, &through).unwrap();
    write(&data.join("worktrees/p/one/target/a"), 40);
    write(&data.join("worktrees/p/left/b"), 8);
    let on_disk = |data: &Path| {
        let worktree = data.join("worktrees/p/one");
        OnDisk {
            workspaces: vec![live(&worktree, &[&worktree.join("target")])],
            unclaimed: vec![Unclaimed {
                name: "p/left".into(),
                path: data.join("worktrees/p/left"),
            }],
        }
    };

    let straight = measured(&places(&data), &on_disk(&data));
    let linked = measured(&places(&through), &on_disk(&through));
    assert!(straight.build_files > 0);
    assert_eq!(four(&linked), four(&straight));
    assert_eq!(linked.unclaimed, straight.unclaimed);
    assert_eq!(
        linked.workspaces[0].build_files,
        straight.workspaces[0].build_files
    );
}

#[test]
fn a_folder_that_vanishes_during_the_walk_is_skipped_and_is_not_unread() {
    let (_dir, data) = root();
    let going = data.join("worktrees/p/going");
    write(&going.join("a"), 64);
    let on_disk = OnDisk {
        workspaces: vec![live(&going, &[]), live(&data.join("worktrees/p/gone"), &[])],
        unclaimed: Vec::new(),
    };
    let vanished = RefCell::new(false);
    let m = measure(&places(&data), &on_disk, &|folder| {
        if folder == going {
            fs::remove_dir_all(folder).unwrap();
            *vanished.borrow_mut() = true;
        }
        true
    })
    .unwrap();
    assert!(vanished.into_inner());
    assert_eq!(m.workspaces.iter().map(|w| w.worktree).max(), Some(0));
    assert_eq!(m.unread, 0);
    assert_eq!(
        m.worktrees,
        disk(&[&data.join("worktrees"), &data.join("worktrees/p")])
    );
}

#[test]
fn each_folder_that_cannot_be_read_is_counted_once() {
    let (_dir, data) = root();
    let shut = data.join("clones/shut");
    let unsearchable = data.join("logs/unsearchable");
    write(&shut.join("a"), 8);
    write(&unsearchable.join("a"), 8);
    write(&unsearchable.join("b"), 8);
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(&shut, 0o000);
    mode(&unsearchable, 0o400);
    let m = measured(&places(&data), &OnDisk::default());
    mode(&shut, 0o700);
    mode(&unsearchable, 0o700);
    assert_eq!(m.unread, 2);
    assert_eq!(m.clones, disk(&[&data.join("clones"), &shut]));
}

#[test]
fn what_is_on_another_filesystem_is_not_counted() {
    let (_dir, data) = root();
    write(&data.join("a"), 8);
    let device = fs::metadata(&data).unwrap().dev();
    assert!(Walk::new(device, ON).whole(&data).unwrap() > 0);
    let mut elsewhere = Walk::new(device + 1, ON);
    assert_eq!(elsewhere.whole(&data).unwrap(), 0);
    assert_eq!(elsewhere.unread, 0);
}

#[test]
fn a_walk_told_to_stop_measures_nothing() {
    let (_dir, data) = root();
    let stopped = measure(&places(&data), &OnDisk::default(), &|_| false);
    assert!(matches!(stopped, Err(StorageError::Stopped)));
}

mod outside_foundry {
    use super::*;

    fn home() -> (TempDir, Places) {
        let (dir, home) = root();
        let data = home.join(".local/share/foundry");
        write(&data.join("worktrees/p/one/a"), 512);
        write(&home.join(".local/bin/tool"), 100);
        write(&home.join(".cache/a"), 100);
        write(&home.join("swarm/a"), 200);
        write(&home.join("small/a"), 4);
        write(&home.join("a-file"), 300);
        symlink(home.join("swarm"), home.join("link")).unwrap();
        let places = Places {
            user_home: Some(home),
            listed_over: 64 * 1024,
            ..places(&data)
        };
        (dir, places)
    }

    #[test]
    fn the_large_folders_at_the_top_of_the_home_are_listed_without_the_data_folder() {
        let (_dir, places) = home();
        let home = places.user_home.clone().unwrap();
        let sized = |name: &str, paths: &[&str]| NamedSize {
            name: name.into(),
            bytes: paths.iter().map(|path| disk(&[&home.join(path)])).sum(),
        };
        assert_eq!(
            measured(&places, &OnDisk::default()).outside,
            [
                sized(".cache", &[".cache", ".cache/a"]),
                sized(
                    ".local",
                    &[".local", ".local/bin", ".local/bin/tool", ".local/share"]
                ),
                sized("swarm", &["swarm", "swarm/a"]),
            ]
        );
    }

    #[test]
    fn a_folder_is_listed_only_over_one_gigabyte() {
        let (_dir, mut places) = home();
        let home = places.user_home.clone().unwrap();
        assert_eq!(
            Places::new(places.data.clone(), None).listed_over,
            1_000_000_000
        );
        places.listed_over = disk(&[&home.join("swarm"), &home.join("swarm/a")]);
        assert_eq!(measured(&places, &OnDisk::default()).outside, []);
        places.listed_over -= 1;
        assert_eq!(measured(&places, &OnDisk::default()).outside.len(), 1);
    }

    #[test]
    fn a_home_on_macos_is_never_walked() {
        let (_dir, mut places) = home();
        let home = places.user_home.clone().unwrap();
        places.platform = Platform::MacOs;
        let m = measure(&places, &OnDisk::default(), &|folder| {
            assert!(folder.starts_with(&places.data), "{}", folder.display());
            true
        })
        .unwrap();
        assert_eq!(m.outside, []);
        fs::set_permissions(home.join("swarm"), fs::Permissions::from_mode(0o000)).unwrap();
        let unread = measured(&places, &OnDisk::default()).unread;
        fs::set_permissions(home.join("swarm"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(unread, 0);
    }

    #[test]
    fn the_platform_is_the_one_the_daemon_runs_on() {
        let expected = match std::env::consts::OS {
            "macos" => Platform::MacOs,
            _ => Platform::Linux,
        };
        assert_eq!(Platform::here(), expected);
    }

    #[test]
    fn a_home_that_is_the_data_folder_or_not_there_or_not_known_lists_nothing() {
        let (_dir, mut places) = home();
        let data = places.data.clone();
        for user_home in [Some(data.clone()), Some(data.join("missing")), None] {
            places.user_home = user_home;
            let m = measured(&places, &OnDisk::default());
            assert_eq!((m.outside, m.unread), (Vec::new(), 0));
        }
    }

    #[test]
    fn a_data_folder_at_the_top_of_the_home_is_not_listed() {
        let (_dir, mut places) = home();
        let home = places.user_home.clone().unwrap();
        places.data = home.join("swarm");
        let names: Vec<String> = measured(&places, &OnDisk::default())
            .outside
            .into_iter()
            .map(|folder| folder.name)
            .collect();
        assert_eq!(names, [".cache", ".local"]);
    }
}

mod hourly {
    use tokio::time::Instant;

    use super::*;

    struct Node {
        dir: TempDir,
        store: Arc<Mutex<Store>>,
        workspaces: Arc<Workspaces>,
    }

    fn node(dir: TempDir) -> Node {
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            dir.path(),
            dir.path().join("no-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(me, store.clone(), dir.path(), terminals));
        Node {
            dir,
            store,
            workspaces,
        }
    }

    fn kept(store: &Arc<Mutex<Store>>) -> Option<Measurement> {
        store.lock().unwrap().measurement().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_round_starts_after_five_minutes_and_each_next_an_hour_after_the_last_ended()
    {
        let start = Instant::now();
        let starts = RefCell::new(Vec::new());
        let rounds = rounds(|| async {
            starts.borrow_mut().push(start.elapsed().as_secs() / 60);
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        });
        let _ = tokio::time::timeout(Duration::from_secs(150 * 60), rounds).await;
        assert_eq!(starts.into_inner(), [5, 75, 145]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_newest_measurement_is_kept_for_the_next_start() {
        let node = node(tempfile::tempdir().unwrap());
        let places = places(node.dir.path());
        let running = tokio::spawn(run(node.store.clone(), node.workspaces, places));
        tokio::time::sleep(FIRST_AFTER - Duration::from_secs(1)).await;
        assert_eq!(kept(&node.store), None);
        tokio::time::sleep(Duration::from_secs(60)).await;
        let first = kept(&node.store).expect("a first measurement");
        assert!(first.at > 0 && first.foundry > 0);

        write(&node.dir.path().join("logs/a"), 512);
        tokio::time::sleep(AGAIN_AFTER).await;
        let second = kept(&node.store).expect("a second measurement");
        assert!(second.foundry >= first.foundry + 512 * 1024);

        running.abort();
        let _ = running.await;
        drop(node.store);
        let reopened = Store::open(node.dir.path().join("foundry.db")).unwrap();
        assert_eq!(reopened.measurement().unwrap(), Some(second));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_measurement_keeps_the_last_one_and_warns() {
        let logged = Logged::default();
        let _guard = logged.capture();
        let node = node(tempfile::tempdir().unwrap());
        let good = places(node.dir.path());
        round(&node.store, &node.workspaces, &good).await;
        let last = kept(&node.store).expect("a measurement");
        assert_eq!(logged.warnings(), Vec::<String>::new());

        let bad = places(&node.dir.path().join("missing"));
        round(&node.store, &node.workspaces, &bad).await;
        assert_eq!(kept(&node.store), Some(last));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("the last measurement is kept"));
    }

    #[tokio::test]
    async fn a_measurement_dropped_while_it_walks_visits_no_further_folder_and_keeps_nothing() {
        let node = node(tempfile::tempdir().unwrap());
        for name in ["one", "two", "three"] {
            write(&node.dir.path().join("worktrees").join(name).join("a"), 1);
        }
        let places = places(node.dir.path());
        let (met, mut visited) = tokio::sync::mpsc::unbounded_channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let held = move |places: &Places, on_disk: &OnDisk, goes_on: &dyn Fn(&Path) -> bool| {
            measure(places, on_disk, &|folder| {
                met.send(folder.to_path_buf()).unwrap();
                let _ = released.recv();
                goes_on(folder)
            })
        };
        let store = node.store.clone();
        let running =
            tokio::spawn(async move { keep_newest(&store, &node.workspaces, &places, held).await });
        visited.recv().await.expect("a first folder");

        running.abort();
        assert!(running.await.unwrap_err().is_cancelled());
        drop(release);
        assert_eq!(visited.recv().await, None);
        assert_eq!(kept(&node.store), None);
    }

    #[tokio::test]
    async fn a_plan_that_cannot_be_made_keeps_the_last_measurement_and_warns() {
        let logged = Logged::default();
        let _guard = logged.capture();
        let node = node(tempfile::tempdir().unwrap());
        let places = places(node.dir.path());
        round(&node.store, &node.workspaces, &places).await;
        let last = kept(&node.store).expect("a measurement");

        let worktrees = node.dir.path().join("worktrees");
        symlink(&worktrees, &worktrees).unwrap();
        round(&node.store, &node.workspaces, &places).await;
        assert_eq!(kept(&node.store), Some(last));
        assert_eq!(logged.warnings().len(), 1);
    }

    #[tokio::test]
    async fn a_shut_project_folder_is_counted_in_unread_and_the_measurement_is_kept() {
        let node = node(tempfile::tempdir().unwrap());
        let shut = node
            .dir
            .path()
            .join("worktrees")
            .join(uuid::Uuid::nil().to_string());
        write(&shut.join("a"), 8);
        let mode = |mode| fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o000);
        round(&node.store, &node.workspaces, &places(node.dir.path())).await;
        mode(0o700);
        assert_eq!(kept(&node.store).expect("a measurement").unread, 1);
    }
}
