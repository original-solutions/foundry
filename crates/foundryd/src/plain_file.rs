use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{OFlag, open, openat, renameat};
use nix::libc;
use nix::sys::stat::{Mode, mkdirat};
use nix::unistd::{UnlinkatFlags, unlinkat};

const FOLDER: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_CLOEXEC);

#[derive(Debug, PartialEq, Eq)]
pub struct Plain {
    pub len: u64,
    pub head: Vec<u8>,
}

pub const WHOLE: u64 = u64::MAX;

pub fn plain_file(worktree: &Path, relative: &str, cap: u64) -> io::Result<Plain> {
    use nix::sys::stat::{SFlag, fstat};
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

pub(crate) const MOST_READ: u64 = 64 * 1024;

#[derive(Debug)]
pub(crate) struct Folder(OwnedFd);

impl Folder {
    pub(crate) fn make(home: &Path, parts: &[&str]) -> io::Result<Self> {
        let folder = open(home, FOLDER, Mode::empty())?;
        parts
            .iter()
            .try_fold(Self(folder), |folder, part| folder.make_inner(part))
    }

    pub(crate) fn open(home: &Path, parts: &[&str]) -> io::Result<Self> {
        let folder = open(home, FOLDER, Mode::empty())?;
        parts
            .iter()
            .try_fold(Self(folder), |folder, part| folder.inner(part))
    }

    fn inner(&self, name: &str) -> io::Result<Self> {
        let flags = FOLDER | OFlag::O_NOFOLLOW;
        Ok(Self(openat(&self.0, name, flags, Mode::empty())?))
    }

    fn make_inner(&self, name: &str) -> io::Result<Self> {
        match mkdirat(&self.0, name, Mode::S_IRWXU) {
            Ok(()) | Err(Errno::EEXIST) => self.inner(name),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn names(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in Dir::openat(&self.0, ".", FOLDER, Mode::empty())?.iter() {
            if let Ok(name) = entry?.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    pub(crate) fn existing(&self, name: &str) -> io::Result<File> {
        self.plain(name, OFlag::O_RDWR)
    }

    pub(crate) fn existing_to_read(&self, name: &str) -> io::Result<File> {
        self.plain(name, OFlag::O_RDONLY)
    }

    pub(crate) fn existing_or_new(&self, name: &str) -> io::Result<File> {
        match self.new_file(name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => self.existing(name),
            made => made,
        }
    }

    pub(crate) fn new_file(&self, name: &str) -> io::Result<File> {
        self.plain(name, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)
    }

    fn plain(&self, name: &str, access: OFlag) -> io::Result<File> {
        let flags = access | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let mode = Mode::S_IRUSR | Mode::S_IWUSR;
        let file = File::from(openat(&self.0, name, flags, mode)?);
        must_be_plain(&file.metadata()?)?;
        Ok(file)
    }

    pub(crate) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let mut text = Vec::new();
        self.plain(name, OFlag::O_RDONLY)?
            .take(MOST_READ + 1)
            .read_to_end(&mut text)?;
        if text.len() as u64 > MOST_READ {
            return Err(io::Error::other("the file is too large"));
        }
        Ok(text)
    }

    pub(crate) fn replace(&self, name: &str, text: &[u8]) -> io::Result<()> {
        let beside = format!(".{name}.new");
        self.remove(&beside)?;
        self.new_file(&beside)?.write_all(text)?;
        renameat(&self.0, beside.as_str(), &self.0, name)?;
        Ok(())
    }

    pub(crate) fn remove_same(&self, name: &str, read: (u64, u64)) -> io::Result<bool> {
        if identity(&self.existing_to_read(name)?.metadata()?) != read {
            return Ok(false);
        }
        self.remove(name)?;
        Ok(true)
    }

    pub(crate) fn remove(&self, name: &str) -> io::Result<()> {
        match unlinkat(&self.0, name, UnlinkatFlags::NoRemoveDir) {
            Ok(()) | Err(Errno::ENOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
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

    mod only_the_file_that_was_read_is_removed {
        use super::*;

        #[test]
        fn a_file_or_link_put_in_its_place_stays() {
            let home = tempfile::tempdir().unwrap();
            let at = |name: &str| home.path().join(name);
            let folder = Folder::open(home.path(), &[]).unwrap();
            let look = || identity(&folder.existing_to_read("own").unwrap().metadata().unwrap());
            std::fs::write(at("own"), "read").unwrap();
            let read = look();

            std::fs::write(at("other"), "another").unwrap();
            std::fs::rename(at("other"), at("own")).unwrap();
            assert!(!folder.remove_same("own", read).unwrap());
            assert_eq!(std::fs::read_to_string(at("own")).unwrap(), "another");

            let read = look();
            std::fs::rename(at("own"), at("moved")).unwrap();
            symlink(at("moved"), at("own")).unwrap();
            let error = folder.remove_same("own", read).unwrap_err();
            assert!(is_missing_or_a_link(&error), "{error}");
            assert!(at("own").symlink_metadata().unwrap().is_symlink());

            std::fs::rename(at("moved"), at("own")).unwrap();
            assert!(folder.remove_same("own", read).unwrap());
            assert!(!at("own").exists());
        }
    }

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

    #[test]
    fn a_folder_is_made_closed_and_a_link_in_its_path_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (home, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        Folder::make(home.path(), &["one", "two"]).unwrap();
        Folder::make(home.path(), &["one", "two"]).unwrap();
        let mode = std::fs::metadata(home.path().join("one/two")).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o700);

        symlink(outside.path(), home.path().join("link")).unwrap();
        Folder::make(home.path(), &["link", "two"]).unwrap_err();
        Folder::open(home.path(), &["link"]).unwrap_err();
        Folder::open(home.path(), &["missing"]).unwrap_err();
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[test]
    fn a_folders_file_is_replaced_whole_and_read_back() {
        let home = tempfile::tempdir().unwrap();
        let folder = Folder::make(home.path(), &["one"]).unwrap();
        std::fs::write(home.path().join("one/.a.new"), "left by a kill").unwrap();
        folder.replace("a", b"first").unwrap();
        folder.replace("a", b"2").unwrap();
        assert_eq!(folder.read("a").unwrap(), b"2");
        assert!(folder.names().unwrap().contains(&"a".to_owned()));
        folder.remove("a").unwrap();
        folder.remove("a").unwrap();
        assert!(!folder.names().unwrap().contains(&"a".to_owned()));
    }

    #[test]
    fn a_folder_refuses_all_but_a_plain_file_of_64_kb() {
        let (home, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = Folder::make(home.path(), &["one"]).unwrap();
        let (held, secret) = (home.path().join("one"), outside.path().join("secret"));
        std::fs::write(&secret, "secret").unwrap();
        symlink(&secret, held.join("link")).unwrap();
        std::fs::hard_link(&secret, held.join("second")).unwrap();
        std::fs::create_dir(held.join("folder")).unwrap();
        nix::unistd::mkfifo(&held.join("pipe"), Mode::S_IRWXU).unwrap();
        for name in ["link", "second", "folder", "pipe"] {
            folder.read(name).expect_err(name);
            folder.existing(name).expect_err(name);
            folder.existing_or_new(name).expect_err(name);
        }

        folder.replace("link", b"mine").unwrap();
        assert_eq!(std::fs::read(&secret).unwrap(), b"secret");
        assert_eq!(folder.read("link").unwrap(), b"mine");

        let most = vec![b'a'; usize::try_from(MOST_READ).unwrap()];
        std::fs::write(held.join("most"), &most).unwrap();
        assert_eq!(folder.read("most").unwrap(), most);
        std::fs::write(held.join("more"), [most, vec![b'a']].concat()).unwrap();
        folder.read("more").unwrap_err();
    }
}
