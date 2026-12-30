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
const INSTALLING: &str = "foundry-installing";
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

    fn read(scratch: &Path) -> io::Result<Option<Self>> {
        match std::fs::read(scratch.join(MARKER)) {
            Ok(text) => Ok(serde_json::from_slice(&text).ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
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
            Ok(link(&gitdir, &scratch, None)?.map(|(lock, file)| Self {
                gitdir,
                scratch,
                lock,
                file: Arc::new(file),
            }))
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
        let (gitdir, scratch) = (self.gitdir.clone(), self.scratch.clone());
        let (lock, file) = (self.lock.clone(), self.file.clone());
        on_disk(move || install(&gitdir, &scratch, &lock, &file)).await
    }

    pub(super) async fn install_unfinished(&self) -> io::Result<()> {
        let (gitdir, scratch) = (self.gitdir.clone(), self.scratch.clone());
        let (lock, file) = (self.lock.clone(), self.file.clone());
        on_disk(move || {
            place(&scratch, &gitdir)?;
            install(&gitdir, &scratch, &lock, &file)
        })
        .await
    }

    pub(super) async fn take_merge_files_back(&self) -> io::Result<()> {
        let gitdir = self.gitdir.clone();
        on_disk(move || remove_all(MERGE_FILES.map(|name| gitdir.join(name)))).await
    }

    pub(super) async fn release(self) -> io::Result<()> {
        on_disk(move || release(&self.gitdir, &self.scratch, self.lock)).await
    }
}

pub(super) struct Left {
    pub gitdir: PathBuf,
    scratch: PathBuf,
    lock: Lock,
    pub merge: Option<Started>,
}

impl Left {
    pub(super) async fn find(gitdir: Option<PathBuf>, scratch: &Path) -> io::Result<Option<Self>> {
        let scratch = scratch.to_owned();
        on_disk(move || {
            let Some(Marker { lock, merge }) = Marker::read(&scratch)? else {
                return Ok(None);
            };
            if let Some(gitdir) = gitdir.as_ref().filter(|gitdir| lock.is_in(gitdir)) {
                gone(std::fs::remove_file(scratch.join(INSTALLING)))?;
                return Ok(Some(Self {
                    gitdir: gitdir.clone(),
                    scratch,
                    lock,
                    merge,
                }));
            }
            if merge.is_none() || scratch.join(INSTALLING).try_exists()? {
                return Ok(None);
            }
            let gitdir = gitdir
                .ok_or_else(|| io::Error::other("the worktree's git folder is not its own"))?;
            let (lock, _) = link(&gitdir, &scratch, merge.clone())?
                .ok_or_else(|| io::Error::other("the index is locked by another git command"))?;
            Ok(Some(Self {
                gitdir,
                scratch,
                lock,
                merge,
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
        on_disk(move || release(&self.gitdir, &self.scratch, self.lock)).await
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

fn link(gitdir: &Path, scratch: &Path, merge: Option<Started>) -> io::Result<Option<(Lock, File)>> {
    let unlinked = gitdir.join(UNLINKED);
    gone(std::fs::remove_file(&unlinked))?;
    let file = File::create_new(&unlinked)?;
    let lock = Lock::of(&file.metadata()?);
    let marker = Marker {
        lock: lock.clone(),
        merge,
    };
    let linked = marker
        .write(scratch)
        .and_then(|()| std::fs::hard_link(&unlinked, gitdir.join(LOCK)));
    gone(std::fs::remove_file(&unlinked))?;
    match linked {
        Ok(()) => Ok(Some((lock, file))),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(error),
    }
}

fn install(gitdir: &Path, scratch: &Path, lock: &Lock, file: &File) -> io::Result<()> {
    copy(&scratch.join("index"), file)?;
    if !lock.is_in(gitdir) {
        return Err(io::Error::other("the lock on the index was taken away"));
    }
    let installing = scratch.join(INSTALLING);
    File::create_new(&installing)?;
    let installed = std::fs::rename(gitdir.join(LOCK), gitdir.join("index"));
    if installed.is_err() {
        gone(std::fs::remove_file(installing))?;
    }
    installed
}

fn release(gitdir: &Path, scratch: &Path, lock: Lock) -> io::Result<()> {
    let over = Marker { lock, merge: None };
    over.write(scratch)?;
    if over.lock.is_in(gitdir) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (gitdir, scratch) = (root.path().join("gitdir"), root.path().join("scratch"));
        for folder in [&gitdir, &scratch] {
            std::fs::create_dir(folder).unwrap();
        }
        (root, gitdir, scratch)
    }

    async fn started(gitdir: &Path, scratch: &Path) -> Held {
        let held = Held::take(gitdir, scratch).await.unwrap().unwrap();
        let [head, tip, tree] = ["head", "tip", "tree"].map(str::to_owned);
        held.starts(Started { head, tip, tree }).await.unwrap();
        held
    }

    #[tokio::test]
    async fn a_released_merge_is_not_found_again() {
        let (_root, gitdir, scratch) = folders();
        started(&gitdir, &scratch).await.release().await.unwrap();

        let left = Left::find(Some(gitdir.clone()), &scratch).await.unwrap();

        assert!(left.is_none());
        assert!(!gitdir.join(LOCK).exists());
    }

    #[tokio::test]
    async fn a_merge_whose_worktree_has_no_git_folder_of_its_own_is_an_error() {
        let (_root, gitdir, scratch) = folders();
        started(&gitdir, &scratch).await;

        assert!(Left::find(None, &scratch).await.is_err());
    }

    #[tokio::test]
    async fn a_merge_stopped_while_it_put_the_index_in_place_is_found() {
        let (_root, gitdir, scratch) = folders();
        started(&gitdir, &scratch).await;
        std::fs::write(scratch.join(INSTALLING), "").unwrap();

        let left = Left::find(Some(gitdir.clone()), &scratch).await.unwrap();

        assert!(left.unwrap().merge.is_some());
        std::fs::remove_file(gitdir.join(LOCK)).unwrap();
        let left = Left::find(Some(gitdir.clone()), &scratch).await.unwrap();
        assert!(left.unwrap().merge.is_some());
        assert!(gitdir.join(LOCK).exists());
    }

    #[tokio::test]
    async fn a_merge_whose_index_went_in_place_is_not_found() {
        for unfinished in [false, true] {
            let (_root, gitdir, scratch) = folders();
            let held = started(&gitdir, &scratch).await;
            std::fs::write(scratch.join("index"), "merged").unwrap();
            for name in MERGE_FILES {
                std::fs::write(scratch.join(name), name).unwrap();
            }

            if unfinished {
                held.install_unfinished().await.unwrap();
            } else {
                held.install().await.unwrap();
            }

            let left = Left::find(Some(gitdir.clone()), &scratch).await.unwrap();
            assert!(left.is_none(), "{unfinished}");
            assert!(!gitdir.join(LOCK).exists(), "{unfinished}");
            let index = std::fs::read_to_string(gitdir.join("index")).unwrap();
            assert_eq!(index, "merged", "{unfinished}");
        }
    }

    #[tokio::test]
    async fn a_merge_whose_index_could_not_go_in_place_is_found_without_its_lock() {
        let (_root, gitdir, scratch) = folders();
        let held = started(&gitdir, &scratch).await;
        std::fs::write(scratch.join("index"), "merged").unwrap();
        std::fs::create_dir(gitdir.join("index")).unwrap();

        assert!(held.install().await.is_err());

        std::fs::remove_file(gitdir.join(LOCK)).unwrap();
        let left = Left::find(Some(gitdir), &scratch).await.unwrap();
        assert!(left.unwrap().merge.is_some());
    }

    #[tokio::test]
    async fn an_index_does_not_go_in_place_before_its_merge_is_marked() {
        let (_root, gitdir, scratch) = folders();
        let held = started(&gitdir, &scratch).await;
        std::fs::write(scratch.join("index"), "merged").unwrap();
        std::fs::create_dir(scratch.join(INSTALLING)).unwrap();

        assert!(held.install().await.is_err());

        assert!(gitdir.join(LOCK).exists());
        assert!(!gitdir.join("index").exists());
    }

    #[tokio::test]
    async fn a_marker_that_cannot_be_read_is_an_error() {
        let (_root, gitdir, scratch) = folders();
        std::fs::create_dir(scratch.join(MARKER)).unwrap();

        assert!(Left::find(Some(gitdir), &scratch).await.is_err());
    }
}
