use std::ffi::{CString, OsStr, OsString};
use std::fmt;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nix::dir::{Dir, Type};
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, open, openat};
use nix::sys::stat::{FchmodatFlags, FileStat, Mode, SFlag, fchmod, fchmodat, fstat, fstatat};

pub(super) type MountsIn = Arc<dyn Fn(&Path) -> io::Result<Option<PathBuf>> + Send + Sync>;

const BLOCK: u64 = 512;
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

pub(super) fn make_deletable(top: &Path, mounts: &MountsIn) -> io::Result<Option<u64>> {
    match std::fs::symlink_metadata(top) {
        Ok(meta) if meta.is_dir() => {}
        Ok(meta) => return Ok(Some(freed(meta.nlink(), meta.blocks()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    if let Some(mounted) = mounts(top)? {
        return Err(is_a_mount(&mounted));
    }
    let (Some(parent), Some(name)) = (top.parent(), top.file_name()) else {
        return Err(io::Error::other(format!("{} has no parent", top.display())));
    };
    let parent = open(parent, folder_flags() - OFlag::O_NOFOLLOW, Mode::empty())
        .map_err(|e| at(parent, e))?;
    let device = fstat(&parent).map_err(|e| at(top, e))?.st_dev;
    open_up(parent.as_fd(), name, top, device).map(Some)
}

fn open_up(
    parent: BorrowedFd<'_>,
    name: &OsStr,
    path: &Path,
    device: nix::libc::dev_t,
) -> io::Result<u64> {
    let folder = opened(parent, name).map_err(|e| at(path, e))?;
    let stat = fstat(&folder).map_err(|e| at(path, e))?;
    if cfg!(not(target_os = "linux")) && stat.st_dev != device {
        return Err(is_a_mount(path));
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
    let mut bytes = 0;
    for (name, kind) in entries {
        let name = OsStr::from_bytes(name.as_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let path = path.join(name);
        if kind == Some(Type::Directory) {
            bytes += open_up(folder.as_fd(), name, &path, device)?;
            continue;
        }
        let stat = match stat_of(folder.as_fd(), name) {
            Err(Errno::ENOENT) => continue,
            stat => stat.map_err(|e| at(&path, e))?,
        };
        bytes += if is_folder(&stat) {
            open_up(folder.as_fd(), name, &path, device)?
        } else {
            freed(stat.st_nlink, stat.st_blocks.unsigned_abs())
        };
    }
    Ok(bytes)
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
    let why = error.desc();
    let path = path.to_owned();
    io::Error::new(io::Error::from(error).kind(), At { path, why })
}

fn is_a_mount(path: &Path) -> io::Error {
    io::Error::other(At {
        path: path.to_owned(),
        why: "is a mount point",
    })
}

fn freed(links: impl Into<u64>, blocks: u64) -> u64 {
    if links.into() == 1 { blocks * BLOCK } else { 0 }
}

#[derive(Debug)]
struct At {
    path: PathBuf,
    why: &'static str,
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.why)
    }
}

impl std::error::Error for At {}

pub(super) fn why(error: &io::Error) -> String {
    let at = error.get_ref().and_then(|inner| inner.downcast_ref::<At>());
    let why = match (error.raw_os_error(), at) {
        (Some(code), _) => Errno::from_raw(code).desc().to_owned(),
        (None, Some(at)) => at.why.to_owned(),
        (None, None) => error.kind().to_string(),
    };
    let mut letters = why.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}
