use std::fs::{DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;

const OWNER_ONLY: u32 = 0o700;

pub(crate) fn make(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(OWNER_ONLY)
        .create(folder)
}

pub(crate) fn make_new(folder: &Path) -> io::Result<()> {
    DirBuilder::new().mode(OWNER_ONLY).create(folder)
}

pub(crate) fn close_to_others(folder: &Path) -> io::Result<()> {
    std::fs::set_permissions(folder, Permissions::from_mode(OWNER_ONLY))
}

pub(crate) fn make_own(folder: &Path) -> io::Result<()> {
    if let Some(parent) = folder.parent() {
        make(parent)?;
    }
    make_new(folder)?;
    close_to_others(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(folder: &Path) -> u32 {
        std::fs::metadata(folder).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn make_closes_every_folder_it_makes_and_leaves_one_that_exists_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join("held");
        std::fs::create_dir(&held).unwrap();
        std::fs::set_permissions(&held, Permissions::from_mode(0o755)).unwrap();
        make(&held.join("a/b")).unwrap();
        make(&held).unwrap();
        assert_eq!(mode(&held.join("a")), 0o700);
        assert_eq!(mode(&held.join("a/b")), 0o700);
        assert_eq!(mode(&held), 0o755);
    }

    #[test]
    fn make_new_refuses_a_folder_that_exists_or_has_no_parent() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("new");
        make_new(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(
            make_new(&folder).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            make_new(&dir.path().join("no/parent")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn close_to_others_shuts_a_folder_that_was_open() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("open");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
        close_to_others(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
    }

    #[test]
    fn make_own_makes_the_folders_above_and_refuses_one_that_exists() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("above/own");
        make_own(&folder).unwrap();
        assert_eq!(mode(&dir.path().join("above")), 0o700);
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(
            make_own(&folder).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
