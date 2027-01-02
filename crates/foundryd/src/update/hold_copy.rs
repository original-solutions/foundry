use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;

use crate::home::{BIN, HOLD, hold_copy};

const MODE: u32 = 0o755;
const NEW: &str = ".new";

pub(crate) fn put(home: &Path, exe: &Path) -> io::Result<()> {
    let folder = home.join(BIN);
    fs::create_dir_all(&folder)?;
    remove_unfinished(&folder);
    let copy = hold_copy(home);
    if is_copy_of(&copy, exe)? {
        return Ok(());
    }
    let new = folder.join(format!("{HOLD}.{}{NEW}", std::process::id()));
    let put = write_copy(exe, &new).and_then(|()| fs::rename(&new, &copy));
    if put.is_err() {
        let _ = fs::remove_file(&new);
    }
    put
}

fn write_copy(exe: &Path, new: &Path) -> io::Result<()> {
    crate::removal::gone(fs::remove_file(new))?;
    fs::copy(exe, new)?;
    fs::set_permissions(new, fs::Permissions::from_mode(MODE))?;
    File::open(new)?.sync_all()
}

fn is_copy_of(copy: &Path, exe: &Path) -> io::Result<bool> {
    let Ok(held) = fs::symlink_metadata(copy) else {
        return Ok(false);
    };
    let usable = held.is_file() && held.permissions().mode() & 0o777 == MODE;
    if !usable || held.len() != fs::metadata(exe)?.len() {
        return Ok(false);
    }
    same_bytes(File::open(copy)?, File::open(exe)?)
}

fn same_bytes(one: File, other: File) -> io::Result<bool> {
    let (mut one, mut other) = (BufReader::new(one), BufReader::new(other));
    let (mut a, mut b) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let read = one.read(&mut a)?;
        if read == 0 {
            return Ok(other.read(&mut b[..1])? == 0);
        }
        match other.read_exact(&mut b[..read]) {
            Ok(()) if a[..read] == b[..read] => {}
            Ok(()) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error),
        }
    }
}

fn remove_unfinished(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let ended = name
            .to_str()
            .and_then(|name| {
                name.strip_prefix(HOLD)?
                    .strip_prefix('.')?
                    .strip_suffix(NEW)
            })
            .and_then(|pid| pid.parse::<i32>().ok())
            .is_some_and(|pid| kill(Pid::from_raw(pid), None) == Err(Errno::ESRCH));
        if ended {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, Write as _};
    use std::os::unix::fs::{MetadataExt as _, symlink};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use super::*;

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
