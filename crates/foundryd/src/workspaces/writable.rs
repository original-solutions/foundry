use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nix::dir::{Dir, Type};
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, open, openat};
use nix::sys::stat::{FchmodatFlags, FileStat, Mode, SFlag, fchmod, fchmodat, fstat, fstatat};

pub(super) type MountsIn = Arc<dyn Fn(&Path) -> io::Result<Option<PathBuf>> + Send + Sync>;

const MOUNT_TABLE: &str = "/proc/self/mountinfo";

pub(super) fn system_mounts() -> MountsIn {
    Arc::new(|top| {
        if !cfg!(target_os = "linux") {
            return Ok(None);
        }
        let top = std::fs::canonicalize(top)?;
        let table = std::fs::read(MOUNT_TABLE)
            .map_err(|error| io::Error::new(error.kind(), format!("{MOUNT_TABLE}: {error}")))?;
        Ok(mounted_in(&table, &top))
    })
}

pub(super) fn mounted_in(table: &[u8], top: &Path) -> Option<PathBuf> {
    table
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.split(|byte| *byte == b' ').nth(4))
        .map(unescaped)
        .find(|mounted| mounted.starts_with(top))
}

fn unescaped(field: &[u8]) -> PathBuf {
    let mut path = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = after
            .first_chunk::<3>()
            .filter(|_| byte == b'\\')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match escaped {
            Some(real) => {
                path.push(real);
                rest = &after[3..];
            }
            None => {
                path.push(byte);
                rest = after;
            }
        }
    }
    PathBuf::from(OsString::from_vec(path))
}

pub(super) fn make_deletable(top: &Path, mounts: &MountsIn) -> io::Result<()> {
    match std::fs::symlink_metadata(top) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    if let Some(mounted) = mounts(top)? {
        return Err(io::Error::other(format!(
            "{} is a mount point",
            mounted.display()
        )));
    }
    let (Some(parent), Some(name)) = (top.parent(), top.file_name()) else {
        return Err(io::Error::other(format!("{} has no parent", top.display())));
    };
    let parent = open(parent, folder_flags() - OFlag::O_NOFOLLOW, Mode::empty())
        .map_err(|e| at(parent, e))?;
    let device = fstat(&parent).map_err(|e| at(top, e))?.st_dev;
    open_up(parent.as_fd(), name, top, device)
}

fn open_up(
    parent: BorrowedFd<'_>,
    name: &OsStr,
    path: &Path,
    device: nix::libc::dev_t,
) -> io::Result<()> {
    let folder = opened(parent, name).map_err(|e| at(path, e))?;
    let stat = fstat(&folder).map_err(|e| at(path, e))?;
    if cfg!(not(target_os = "linux")) && stat.st_dev != device {
        return Err(io::Error::other(format!(
            "{} is a mount point",
            path.display()
        )));
    }
    if let Some(mode) = widened(&stat) {
        fchmod(&folder, mode).map_err(|e| at(path, e))?;
    }
    let mut folder = Dir::from_fd(folder).map_err(|e| at(path, e))?;
    let mut entries: Vec<(CString, Option<Type>)> = Vec::new();
    for entry in folder.iter() {
        let entry = entry.map_err(|e| at(path, e))?;
        entries.push((entry.file_name().to_owned(), entry.file_type()));
    }
    for (name, kind) in entries {
        let name = OsStr::from_bytes(name.as_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let path = path.join(name);
        let is_folder = match kind {
            Some(kind) => kind == Type::Directory,
            None => is_folder(&stat_of(folder.as_fd(), name).map_err(|e| at(&path, e))?),
        };
        if is_folder {
            open_up(folder.as_fd(), name, &path, device)?;
        }
    }
    Ok(())
}

fn opened(parent: BorrowedFd<'_>, name: &OsStr) -> nix::Result<OwnedFd> {
    let refused = match openat(parent, name, folder_flags(), Mode::empty()) {
        Err(Errno::EACCES) => Errno::EACCES,
        answer => return answer,
    };
    let stat = stat_of(parent, name)?;
    let mode = widened(&stat).filter(|_| is_folder(&stat)).ok_or(refused)?;
    fchmodat(parent, name, mode, FchmodatFlags::NoFollowSymlink)?;
    openat(parent, name, folder_flags(), Mode::empty())
}

fn folder_flags() -> OFlag {
    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC
}

fn stat_of(parent: BorrowedFd<'_>, name: &OsStr) -> nix::Result<FileStat> {
    fstatat(parent, name, AtFlags::AT_SYMLINK_NOFOLLOW)
}

fn is_folder(stat: &FileStat) -> bool {
    SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT == SFlag::S_IFDIR
}

fn widened(stat: &FileStat) -> Option<Mode> {
    let mode = Mode::from_bits_truncate(stat.st_mode);
    (!mode.contains(Mode::S_IRWXU)).then_some(mode | Mode::S_IRWXU)
}

fn at(path: &Path, error: Errno) -> io::Error {
    let error = io::Error::from(error);
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}
