use std::ffi::OsString;
use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read as _, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};

use nix::fcntl::OFlag;
use ring::digest::{Context, SHA256};

use crate::file_stamp::FileStamp;
use crate::private_folder;

const LINKS_FOLLOWED: usize = 40;
const FILE_MODE: u32 = 0o7777;
const FOLDER_MODE: u32 = 0o777;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    File,
    Link(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    path: PathBuf,
    kind: Kind,
    stamp: FileStamp,
}

impl Entry {
    pub(super) fn settled(&self) -> bool {
        self.stamp.settled()
    }
}

pub fn digest(folder: &Path) -> Result<String, String> {
    digest_of(folder, &entries(folder)?)
}

pub(super) fn digest_of(folder: &Path, entries: &[Entry]) -> Result<String, String> {
    let mut hash = Context::new(&SHA256);
    for entry in entries {
        let path = entry.path.as_os_str().as_bytes();
        match &entry.kind {
            Kind::Folder => {
                hash.update(b"d");
                part(&mut hash, path);
                hash.update(&(mode_of(folder, entry)? & FOLDER_MODE).to_be_bytes());
            }
            Kind::Link(to) => {
                hash.update(b"l");
                part(&mut hash, path);
                part(&mut hash, to.as_os_str().as_bytes());
            }
            Kind::File => {
                let (mut file, mode) = open(folder, entry)?;
                let mut contents = Context::new(&SHA256);
                pour(&mut file, |bytes| {
                    contents.update(bytes);
                    Ok(())
                })
                .map_err(|error| unread(&entry.path, &error))?;
                hash.update(b"f");
                part(&mut hash, path);
                hash.update(&mode.to_be_bytes());
                hash.update(contents.finish().as_ref());
            }
        }
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub(super) fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let entries = entries(from)?;
    let unwritten =
        |entry: &Entry, error: io::Error| format!("{:?} cannot be copied: {error}", entry.path);
    let mut folders = Vec::new();
    for entry in &entries {
        let target = to.join(&entry.path);
        match &entry.kind {
            Kind::Folder => {
                let mode = mode_of(from, entry)? & FOLDER_MODE;
                private_folder::make_new(&target).map_err(|error| unwritten(entry, error))?;
                folders.push((entry, target, mode));
            }
            Kind::Link(link) => std::os::unix::fs::symlink(link, &target)
                .map_err(|error| unwritten(entry, error))?,
            Kind::File => {
                let (mut source, mode) = open(from, entry)?;
                write(&mut source, &target, mode).map_err(|error| unwritten(entry, error))?;
            }
        }
    }
    for (entry, target, mode) in folders.into_iter().rev() {
        close(&target, mode).map_err(|error| unwritten(entry, error))?;
    }
    File::open(to)
        .and_then(|folder| folder.sync_all())
        .map_err(|error| format!("the copy cannot be written: {error}"))
}

fn write(source: &mut File, target: &Path, mode: u32) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)?;
    pour(source, |bytes| file.write_all(bytes))?;
    file.set_permissions(Permissions::from_mode(mode))?;
    file.sync_all()
}

fn close(folder: &Path, mode: u32) -> io::Result<()> {
    let opened = File::open(folder)?;
    opened.set_permissions(Permissions::from_mode(mode))?;
    opened.sync_all()
}

fn pour(file: &mut File, mut to: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => to(&buffer[..read])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn part(hash: &mut Context, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn unread(path: &Path, error: &io::Error) -> String {
    format!("{path:?} cannot be read: {error}")
}

fn mode_of(folder: &Path, entry: &Entry) -> Result<u32, String> {
    std::fs::symlink_metadata(folder.join(&entry.path))
        .map(|meta| meta.permissions().mode())
        .map_err(|error| unread(&entry.path, &error))
}

fn open(folder: &Path, entry: &Entry) -> Result<(File, u32), String> {
    let opened = || {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
            .open(folder.join(&entry.path))?;
        let meta = file.metadata()?;
        Ok((file, meta))
    };
    let (file, meta) = opened().map_err(|error| unread(&entry.path, &error))?;
    if !meta.is_file() {
        return Err(other(&entry.path));
    }
    Ok((file, meta.permissions().mode() & FILE_MODE))
}

fn other(path: &Path) -> String {
    format!("{path:?} is not a file, a folder or a link")
}

pub(super) fn entries(folder: &Path) -> Result<Vec<Entry>, String> {
    let mut found = Vec::new();
    let mut unlisted = vec![PathBuf::new()];
    while let Some(inside) = unlisted.pop() {
        let listed = std::fs::read_dir(folder.join(&inside)).map_err(|e| unread(&inside, &e))?;
        for item in listed {
            let path = inside.join(item.map_err(|e| unread(&inside, &e))?.file_name());
            let full = folder.join(&path);
            let meta = std::fs::symlink_metadata(&full).map_err(|e| unread(&path, &e))?;
            let kind = if meta.is_dir() {
                unlisted.push(path.clone());
                Kind::Folder
            } else if meta.is_symlink() {
                let to = std::fs::read_link(&full).map_err(|e| unread(&path, &e))?;
                if leaves(folder, &path) {
                    return Err(format!("{path:?} is a link that leaves the folder"));
                }
                Kind::Link(to)
            } else if meta.is_file() {
                Kind::File
            } else {
                return Err(other(&path));
            };
            found.push(Entry {
                path,
                kind,
                stamp: FileStamp::of(&meta),
            });
        }
    }
    found.sort_by(|a, b| {
        a.path
            .as_os_str()
            .as_bytes()
            .cmp(b.path.as_os_str().as_bytes())
    });
    Ok(found)
}

enum Step {
    Up,
    Into(OsString),
}

fn leaves(folder: &Path, link: &Path) -> bool {
    let mut at = PathBuf::new();
    let mut steps: Vec<Step> = link
        .components()
        .rev()
        .map(|part| Step::Into(part.as_os_str().to_owned()))
        .collect();
    let mut followed = 0;
    while let Some(step) = steps.pop() {
        match step {
            Step::Up => {
                if !at.pop() {
                    return true;
                }
            }
            Step::Into(name) => {
                at.push(name);
                let Ok(to) = std::fs::read_link(folder.join(&at)) else {
                    continue;
                };
                followed += 1;
                if followed > LINKS_FOLLOWED {
                    return true;
                }
                at.pop();
                for part in to.components().rev() {
                    match part {
                        Component::CurDir => {}
                        Component::ParentDir => steps.push(Step::Up),
                        Component::Normal(name) => steps.push(Step::Into(name.to_owned())),
                        Component::RootDir | Component::Prefix(_) => return true,
                    }
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    fn sample(folder: &Path) {
        fs::create_dir_all(folder.join("lib/deep")).unwrap();
        for (path, text, mode) in [
            ("check", "#!/bin/sh\n", 0o755),
            ("lib/a", "one", 0o644),
            ("lib/b", "two", 0o600),
            ("lib/deep/c", "", 0o444),
        ] {
            fs::write(folder.join(path), text).unwrap();
            chmod(&folder.join(path), mode);
        }
        symlink("../check", folder.join("lib/run")).unwrap();
        chmod(&folder.join("lib"), 0o755);
        chmod(&folder.join("lib/deep"), 0o755);
    }

    fn made() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        sample(dir.path());
        dir
    }

    #[test]
    fn the_digest_is_64_hex_characters_that_stay_the_same_across_builds() {
        assert_eq!(
            digest(made().path()).unwrap(),
            "a18e4341904989b8a3009ad571a8b6bb7f32f82f87e70ea69c099d4ab58be9d3"
        );
    }

    #[test]
    fn the_digest_is_the_same_wherever_the_folder_is_and_in_whatever_order_it_was_made() {
        let one = made();
        let two = tempfile::tempdir().unwrap();
        fs::create_dir(two.path().join("lib")).unwrap();
        fs::write(two.path().join("lib/z"), "").unwrap();
        fs::create_dir(two.path().join("lib/deep")).unwrap();
        fs::remove_file(two.path().join("lib/z")).unwrap();
        fs::remove_dir_all(two.path().join("lib")).unwrap();
        sample(two.path());
        chmod(two.path(), 0o755);
        assert_eq!(digest(one.path()), digest(two.path()));
        let copied = tempfile::tempdir().unwrap();
        copy(one.path(), copied.path()).unwrap();
        assert_eq!(digest(one.path()), digest(copied.path()));
    }

    #[test]
    fn one_byte_one_mode_one_name_or_one_link_changes_the_digest() {
        let before = digest(made().path()).unwrap();
        let mut seen = vec![before];
        let edits: [fn(&Path); 11] = [
            |dir| fs::write(dir.join("lib/a"), "onE").unwrap(),
            |dir| fs::write(dir.join("lib/a"), "one\n").unwrap(),
            |dir| chmod(&dir.join("lib/a"), 0o645),
            |dir| chmod(&dir.join("check"), 0o4755),
            |dir| chmod(&dir.join("lib/deep"), 0o700),
            |dir| fs::rename(dir.join("lib/a"), dir.join("lib/A")).unwrap(),
            |dir| fs::rename(dir.join("lib/deep"), dir.join("lib/deeq")).unwrap(),
            |dir| fs::create_dir(dir.join("empty")).unwrap(),
            |dir| fs::write(dir.join("empty"), "").unwrap(),
            |dir| fs::remove_file(dir.join("lib/deep/c")).unwrap(),
            |dir| {
                fs::remove_file(dir.join("lib/run")).unwrap();
                symlink("a", dir.join("lib/run")).unwrap();
            },
        ];
        for (at, edit) in edits.iter().enumerate() {
            let dir = made();
            edit(dir.path());
            let after = digest(dir.path()).unwrap();
            assert!(!seen.contains(&after), "edit {at}");
            seen.push(after);
        }
    }

    #[test]
    fn bytes_moved_from_one_file_to_the_next_change_the_digest() {
        let of = |a: &str, b: &str| {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("a"), a).unwrap();
            fs::write(dir.path().join("b"), b).unwrap();
            digest(dir.path()).unwrap()
        };
        assert_ne!(of("xy", "z"), of("x", "yz"));
    }

    #[test]
    fn a_link_that_leaves_the_folder_is_refused() {
        for (link, to) in [
            ("out", "/etc/passwd"),
            ("out", ".."),
            ("out", "../sibling"),
            ("out", "lib/../../sibling"),
            ("lib/out", "../../sibling"),
            ("lib/out", "deep/../../../sibling"),
            ("out", "out"),
        ] {
            let dir = made();
            symlink(to, dir.path().join(link)).unwrap();
            let why = digest(dir.path()).unwrap_err();
            assert!(why.contains("is a link that leaves the folder"), "{why}");
            assert!(why.contains(link), "{why}");
        }
        let dir = made();
        symlink(
            dir.path().join("check"),
            dir.path().join("lib/back-by-full-path"),
        )
        .unwrap();
        assert!(digest(dir.path()).is_err());
    }

    #[test]
    fn a_link_that_leaves_the_folder_through_another_link_is_refused() {
        let dir = made();
        symlink("lib/deep", dir.path().join("short")).unwrap();
        assert!(digest(dir.path()).is_ok());
        symlink("short/../../inside", dir.path().join("ok")).unwrap();
        assert!(digest(dir.path()).is_ok());
        symlink("short/../../../outside", dir.path().join("far")).unwrap();
        assert!(digest(dir.path()).unwrap_err().contains("far"));
    }

    #[test]
    fn a_link_inside_the_folder_is_taken_even_when_nothing_is_there() {
        let dir = made();
        symlink("./lib/none", dir.path().join("dangling")).unwrap();
        symlink(".", dir.path().join("self")).unwrap();
        digest(dir.path()).unwrap();
    }

    #[test]
    fn a_pipe_is_refused_at_the_top_and_in_a_folder() {
        for path in ["pipe", "lib/pipe"] {
            let dir = made();
            nix::unistd::mkfifo(&dir.path().join(path), nix::sys::stat::Mode::S_IRWXU).unwrap();
            let why = digest(dir.path()).unwrap_err();
            assert!(why.contains(&format!("{path:?} is not a file")), "{why}");
        }
    }

    #[test]
    fn a_copy_keeps_each_mode_even_of_a_folder_closed_to_writing() {
        let from = made();
        chmod(&from.path().join("lib/deep"), 0o555);
        let to = tempfile::tempdir().unwrap();
        copy(from.path(), to.path()).unwrap();
        for path in ["check", "lib", "lib/a", "lib/b", "lib/deep", "lib/deep/c"] {
            let mode = |root: &Path| {
                fs::metadata(root.join(path)).unwrap().permissions().mode() & FILE_MODE
            };
            assert_eq!(mode(from.path()), mode(to.path()), "{path}");
        }
        assert_eq!(
            fs::read_link(to.path().join("lib/run")).unwrap(),
            Path::new("../check")
        );
        for root in [from.path(), to.path()] {
            chmod(&root.join("lib/deep"), 0o755);
        }
    }
}
