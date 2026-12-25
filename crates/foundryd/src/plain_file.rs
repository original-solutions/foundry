use std::io;
use std::path::Path;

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
}
