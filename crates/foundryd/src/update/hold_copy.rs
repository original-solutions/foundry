use std::io;
use std::path::Path;

fn put(_home: &Path, _exe: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::home::{BIN, HOLD, hold_copy};

    fn home_with(text: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("foundryd");
        fs::write(&exe, text).unwrap();
        (home, exe)
    }

    fn names(home: &Path) -> Vec<String> {
        let held = fs::read_dir(home.join(BIN)).unwrap();
        let mut names: Vec<_> = held
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn it_is_a_runnable_copy_and_nothing_else_is_left_beside_it() {
        let (home, exe) = home_with("one");

        put(home.path(), &exe).unwrap();

        let held = fs::symlink_metadata(hold_copy(home.path())).unwrap();
        assert!(held.is_file());
        assert_eq!(held.nlink(), 1);
        assert_eq!(held.permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read(hold_copy(home.path())).unwrap(), b"one");
        assert_eq!(names(home.path()), [HOLD]);
    }

    #[test]
    fn another_version_replaces_it_by_a_rename_and_the_same_one_leaves_it_alone() {
        let (home, exe) = home_with("one");
        let file = || fs::metadata(hold_copy(home.path())).unwrap().ino();
        put(home.path(), &exe).unwrap();
        let first = file();

        put(home.path(), &exe).unwrap();
        assert_eq!(file(), first);

        let held = File::open(hold_copy(home.path())).unwrap();
        fs::write(&exe, "two").unwrap();
        put(home.path(), &exe).unwrap();
        assert_ne!(file(), first);
        assert_eq!(held.metadata().unwrap().nlink(), 0);
        assert_eq!(fs::read(hold_copy(home.path())).unwrap(), b"two");
    }

    #[test]
    fn a_running_copy_is_replaced_and_runs_on() {
        let (home, exe) = home_with("two");
        fs::create_dir(home.path().join(BIN)).unwrap();
        fs::copy("/bin/sh", hold_copy(home.path())).unwrap();
        let mut old = Command::new(hold_copy(home.path()))
            .args(["-c", "echo up; read line; echo \"still $line\""])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(old.stdout.take().unwrap()).lines();
        assert_eq!(said.next().unwrap().unwrap(), "up");

        put(home.path(), &exe).unwrap();

        assert_eq!(fs::read(hold_copy(home.path())).unwrap(), b"two");
        old.stdin.take().unwrap().write_all(b"here\n").unwrap();
        assert_eq!(said.next().unwrap().unwrap(), "still here");
        assert!(old.wait().unwrap().success());
    }

    #[test]
    fn a_link_or_a_file_that_cannot_run_is_replaced_by_a_copy() {
        let (home, exe) = home_with("one");
        fs::create_dir(home.path().join(BIN)).unwrap();
        symlink(&exe, hold_copy(home.path())).unwrap();

        put(home.path(), &exe).unwrap();
        assert!(
            fs::symlink_metadata(hold_copy(home.path()))
                .unwrap()
                .is_file()
        );

        fs::set_permissions(hold_copy(home.path()), fs::Permissions::from_mode(0o644)).unwrap();
        put(home.path(), &exe).unwrap();
        let held = fs::metadata(hold_copy(home.path())).unwrap();
        assert_eq!(held.permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn what_an_ended_process_left_unfinished_is_removed() {
        let (home, exe) = home_with("one");
        fs::create_dir(home.path().join(BIN)).unwrap();
        let mut ended = Command::new("true").spawn().unwrap();
        ended.wait().unwrap();
        let left = |pid: u32| home.path().join(BIN).join(format!("{HOLD}.{pid}.new"));
        fs::write(left(ended.id()), "half").unwrap();
        let living = std::os::unix::process::parent_id();
        fs::write(left(living), "half").unwrap();

        put(home.path(), &exe).unwrap();

        assert_eq!(
            names(home.path()),
            [HOLD.to_owned(), format!("{HOLD}.{living}.new")]
        );
    }

    #[test]
    fn a_copy_that_cannot_be_made_leaves_the_earlier_one() {
        let (home, exe) = home_with("one");
        put(home.path(), &exe).unwrap();

        put(home.path(), &home.path().join("none")).unwrap_err();

        assert_eq!(fs::read(hold_copy(home.path())).unwrap(), b"one");
        assert_eq!(names(home.path()), [HOLD]);
    }
}
