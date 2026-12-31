use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use nix::libc;

#[derive(Debug, PartialEq, Eq)]
pub struct Plain {
    pub len: u64,
    pub head: Vec<u8>,
}

pub const WHOLE: u64 = u64::MAX;

pub fn plain_file(worktree: &Path, relative: &str, cap: u64) -> io::Result<Plain> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::{Mode, SFlag, fstat};
    use std::io::Read as _;
    let (folders, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    let mut folder = open(
        worktree,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    for part in folders.split('/').filter(|part| !part.is_empty()) {
        folder = openat(
            &folder,
            part,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )?;
    }
    let handle = openat(
        &folder,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    let stat = fstat(&handle)?;
    if stat.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFREG.bits() {
        return Err(io::Error::other("it is not a plain file"));
    }
    let mut head = Vec::new();
    std::fs::File::from(handle)
        .take(cap)
        .read_to_end(&mut head)?;
    Ok(Plain {
        len: u64::try_from(stat.st_size).unwrap_or_default(),
        head,
    })
}

pub(crate) async fn read_plain(worktree: &Path, relative: &str, cap: u64) -> io::Result<Plain> {
    let (worktree, relative) = (worktree.to_path_buf(), relative.to_owned());
    tokio::task::spawn_blocking(move || plain_file(&worktree, &relative, cap)).await?
}

pub(crate) fn is_missing_or_a_link(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || error.raw_os_error() == Some(nix::libc::ELOOP)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Append,
}

pub(crate) fn open_plain(path: &Path, access: Access) -> io::Result<File> {
    open_plain_after(path, access, || ())
}

pub(crate) fn open_plain_after(
    path: &Path,
    access: Access,
    between: impl FnOnce(),
) -> io::Result<File> {
    let looked = match std::fs::symlink_metadata(path) {
        Ok(looked) => {
            must_be_plain(&looked)?;
            Some(looked)
        }
        Err(error) if access == Access::Append && error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    between();
    let file = OpenOptions::new()
        .read(true)
        .append(access == Access::Append)
        .create_new(looked.is_none())
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    must_be_plain(&opened)?;
    if looked.is_some_and(|looked| identity(&looked) != identity(&opened)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the file was swapped while it was opened",
        ));
    }
    Ok(file)
}

pub(crate) fn open_no_link(path: &Path) -> io::Result<(File, Metadata)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    Ok((file, opened))
}

fn must_be_plain(metadata: &Metadata) -> io::Result<()> {
    if metadata.is_file() && metadata.nlink() == 1 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "not a regular file with one name",
    ))
}

pub(crate) fn identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const RESULT: &str = ".factory/review-result.txt";

    #[test]
    fn a_link_at_the_file_or_its_folder_is_refused_as_a_link() {
        let (tree, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(outside.path().join("review-result.txt"), "secret").unwrap();
        symlink(outside.path(), tree.path().join(".factory")).unwrap();
        let folder = plain_file(tree.path(), RESULT, WHOLE).unwrap_err();
        assert!(is_missing_or_a_link(&folder), "{folder}");

        std::fs::remove_file(tree.path().join(".factory")).unwrap();
        std::fs::create_dir(tree.path().join(".factory")).unwrap();
        let missing = plain_file(tree.path(), RESULT, WHOLE).unwrap_err();
        assert!(is_missing_or_a_link(&missing), "{missing}");
        symlink(
            outside.path().join("review-result.txt"),
            tree.path().join(RESULT),
        )
        .unwrap();
        let file = plain_file(tree.path(), RESULT, WHOLE).unwrap_err();
        assert!(is_missing_or_a_link(&file), "{file}");
    }

    #[test]
    fn a_folder_in_the_files_place_is_no_link_and_no_file() {
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tree.path().join(RESULT)).unwrap();
        let error = plain_file(tree.path(), RESULT, WHOLE).unwrap_err();
        assert!(!is_missing_or_a_link(&error), "{error}");
    }

    #[test]
    fn a_file_with_two_names_is_opened_and_a_link_to_it_is_not() {
        let tree = tempfile::tempdir().unwrap();
        let file = tree.path().join("file");
        std::fs::write(&file, "text").unwrap();
        std::fs::hard_link(&file, tree.path().join("second")).unwrap();
        symlink("file", tree.path().join("link")).unwrap();

        let (_, opened) = open_no_link(&file).unwrap();
        assert!(opened.is_file());

        let error = open_no_link(&tree.path().join("link")).unwrap_err();
        assert!(is_missing_or_a_link(&error), "{error}");
    }
}
