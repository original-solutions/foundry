use std::fs::{File, Metadata};
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::removal::gone;

const LOCK: &str = "index.lock";
const UNLINKED: &str = "foundry-index.lock";
const MARKER: &str = "foundry-merge.json";
const MERGE_FILES: [&str; 3] = ["MERGE_MSG", "MERGE_MODE", "MERGE_HEAD"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Lock {
    device: u64,
    inode: u64,
    made: Option<SystemTime>,
}

impl Lock {
    fn of(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            made: meta.created().ok(),
        }
    }

    fn is_in(&self, gitdir: &Path) -> bool {
        gitdir
            .join(LOCK)
            .symlink_metadata()
            .is_ok_and(|meta| Self::of(&meta) == *self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Started {
    pub head: String,
    pub tip: String,
    pub tree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Marker {
    lock: Lock,
    merge: Option<Started>,
}

impl Marker {
    fn write(&self, scratch: &Path) -> io::Result<()> {
        let partial = scratch.join(format!("{MARKER}.partial"));
        std::fs::write(&partial, serde_json::to_vec(self)?)?;
        std::fs::rename(partial, scratch.join(MARKER))
    }

    fn read(scratch: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(scratch.join(MARKER)).ok()?).ok()
    }
}

pub(super) struct Held {
    gitdir: PathBuf,
    scratch: PathBuf,
    lock: Lock,
    file: Arc<File>,
}

impl Held {
    pub(super) async fn take(gitdir: &Path, scratch: &Path) -> io::Result<Option<Self>> {
        let (gitdir, scratch) = (gitdir.to_owned(), scratch.to_owned());
        on_disk(move || {
            let unlinked = gitdir.join(UNLINKED);
            gone(std::fs::remove_file(&unlinked))?;
            let file = File::create_new(&unlinked)?;
            let lock = Lock::of(&file.metadata()?);
            let marker = Marker {
                lock: lock.clone(),
                merge: None,
            };
            let linked = marker
                .write(&scratch)
                .and_then(|()| std::fs::hard_link(&unlinked, gitdir.join(LOCK)));
            gone(std::fs::remove_file(&unlinked))?;
            match linked {
                Ok(()) => Ok(Some(Self {
                    gitdir,
                    scratch,
                    lock,
                    file: Arc::new(file),
                })),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }

    pub(super) async fn starts(&self, merge: Started) -> io::Result<()> {
        let marker = Marker {
            lock: self.lock.clone(),
            merge: Some(merge),
        };
        let scratch = self.scratch.clone();
        on_disk(move || marker.write(&scratch)).await
    }

    pub(super) async fn install(&self) -> io::Result<()> {
        let (gitdir, scratch, file) =
            (self.gitdir.clone(), self.scratch.clone(), self.file.clone());
        on_disk(move || install(&gitdir, &scratch, &file)).await
    }

    pub(super) async fn install_unfinished(&self) -> io::Result<()> {
        let (gitdir, scratch, file) =
            (self.gitdir.clone(), self.scratch.clone(), self.file.clone());
        on_disk(move || place(&scratch, &gitdir).and_then(|()| install(&gitdir, &scratch, &file)))
            .await
    }

    pub(super) async fn take_merge_files_back(&self) -> io::Result<()> {
        let gitdir = self.gitdir.clone();
        on_disk(move || remove_all(MERGE_FILES.map(|name| gitdir.join(name)))).await
    }

    pub(super) async fn release(self) -> io::Result<()> {
        on_disk(move || release(&self.gitdir, &self.lock)).await
    }
}

pub(super) struct Left {
    gitdir: PathBuf,
    lock: Lock,
    pub merge: Option<Started>,
}

impl Left {
    pub(super) async fn find(gitdir: &Path, scratch: &Path) -> io::Result<Option<Self>> {
        let (gitdir, scratch) = (gitdir.to_owned(), scratch.to_owned());
        on_disk(move || {
            Ok(Marker::read(&scratch)
                .filter(|marker| marker.lock.is_in(&gitdir))
                .map(|marker| Self {
                    gitdir,
                    lock: marker.lock,
                    merge: marker.merge,
                }))
        })
        .await
    }

    pub(super) async fn take_merge_files_back(&self) -> io::Result<()> {
        let gitdir = self.gitdir.clone();
        on_disk(move || {
            remove_all(MERGE_FILES.map(|name| gitdir.join(name)))
                .and(remove_all(MERGE_FILES.map(|name| partial(&gitdir, name))))
        })
        .await
    }

    pub(super) async fn release(self) -> io::Result<()> {
        on_disk(move || release(&self.gitdir, &self.lock)).await
    }
}

pub(super) async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

pub(super) fn plain(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_file() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is not a plain file",
            path.display()
        )))
    }
}

pub(super) async fn copy_index(gitdir: &Path, scratch: &Path) -> io::Result<()> {
    let (from, to) = (gitdir.join("index"), scratch.join("index"));
    on_disk(move || {
        plain(&from)?;
        copy(&from, &File::create_new(to)?)
    })
    .await
}

fn copy(from: &Path, mut to: &File) -> io::Result<()> {
    to.write_all(&std::fs::read(from)?)?;
    to.set_modified(std::fs::metadata(from)?.modified()?)
}

fn install(gitdir: &Path, scratch: &Path, file: &File) -> io::Result<()> {
    copy(&scratch.join("index"), file)?;
    std::fs::rename(gitdir.join(LOCK), gitdir.join("index"))
}

fn release(gitdir: &Path, lock: &Lock) -> io::Result<()> {
    if lock.is_in(gitdir) {
        gone(std::fs::remove_file(gitdir.join(LOCK)))?;
    }
    Ok(())
}

fn remove_all(paths: [PathBuf; 3]) -> io::Result<()> {
    paths
        .map(|path| gone(std::fs::remove_file(path)))
        .into_iter()
        .collect()
}

fn partial(gitdir: &Path, name: &str) -> PathBuf {
    gitdir.join(format!("{name}.lock"))
}

fn place(scratch: &Path, gitdir: &Path) -> io::Result<()> {
    for name in MERGE_FILES {
        let partial = partial(gitdir, name);
        let mut file = File::create_new(&partial)?;
        let placed = std::fs::read(scratch.join(name))
            .and_then(|text| file.write_all(&text))
            .and_then(|()| std::fs::rename(&partial, gitdir.join(name)));
        if let Err(error) = placed {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
    }
    Ok(())
}
