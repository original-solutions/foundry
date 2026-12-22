use std::collections::{HashMap, HashSet};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::machine::{self, MachineError};
use crate::store::{Measurement, NamedSize, SharedStore, Store, StoreError, WorkspaceSize};
use crate::usage::unix_now;
use crate::workspaces::{OnDisk, WorkspaceError, Workspaces};

pub const FIRST_AFTER: Duration = Duration::from_secs(5 * 60);

pub const AGAIN_AFTER: Duration = Duration::from_secs(60 * 60);

pub const LISTED_OVER: u64 = 1_000_000_000;

const BLOCK: u64 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
}

impl Platform {
    pub fn here() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
}

#[derive(Clone, Debug)]
pub struct Places {
    pub data: PathBuf,
    pub user_home: Option<PathBuf>,
    pub platform: Platform,
    pub listed_over: u64,
}

impl Places {
    pub fn new(data: PathBuf, user_home: Option<PathBuf>) -> Self {
        Self {
            data,
            user_home,
            platform: Platform::here(),
            listed_over: LISTED_OVER,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("the data folder {path} could not be read: {source}")]
    Data { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Volume(#[from] MachineError),
    #[error(transparent)]
    Workspaces(#[from] WorkspaceError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the walk failed: {0}")]
    Walk(#[from] tokio::task::JoinError),
    #[error("the walk was stopped")]
    Stopped,
}

pub async fn run(store: Arc<Mutex<Store>>, workspaces: Arc<Workspaces>, places: Places) {
    rounds(|| round(&store, &workspaces, &places)).await
}

async fn rounds<R: Future<Output = ()>>(mut round: impl FnMut() -> R) {
    tokio::time::sleep(FIRST_AFTER).await;
    loop {
        round().await;
        tokio::time::sleep(AGAIN_AFTER).await;
    }
}

async fn round(store: &Arc<Mutex<Store>>, workspaces: &Workspaces, places: &Places) {
    if let Err(error) = keep_newest(store, workspaces, places, measure).await {
        tracing::warn!(
            %error,
            "what fills this machine's disk could not be measured; the last measurement is kept"
        );
    }
}

struct StopsWhenDropped(Arc<AtomicBool>);

impl Drop for StopsWhenDropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

async fn keep_newest(
    store: &Arc<Mutex<Store>>,
    workspaces: &Workspaces,
    places: &Places,
    measure: impl FnOnce(&Places, &OnDisk, &dyn Fn(&Path) -> bool) -> Result<Measurement, StorageError>
    + Send
    + 'static,
) -> Result<(), StorageError> {
    let on_disk = workspaces.on_disk().await?;
    let stopped = Arc::new(AtomicBool::new(false));
    let _stops = StopsWhenDropped(stopped.clone());
    let places = places.clone();
    let measured = tokio::task::spawn_blocking(move || {
        measure(&places, &on_disk, &|_| !stopped.load(Ordering::Relaxed))
    })
    .await??;
    SharedStore::from(store.clone())
        .run(move |store| store.keep_measurement(&measured))
        .await?;
    Ok(())
}

pub fn measure(
    places: &Places,
    on_disk: &OnDisk,
    goes_on: &dyn Fn(&Path) -> bool,
) -> Result<Measurement, StorageError> {
    let unreadable = |source| StorageError::Data {
        path: places.data.clone(),
        source,
    };
    let data = places.data.canonicalize().map_err(unreadable)?;
    let device = std::fs::symlink_metadata(&data).map_err(unreadable)?.dev();
    let mut walk = Walk::new(device, goes_on);

    let mut apart = HashMap::new();
    let mut builds = HashMap::new();
    for (at, workspace) in on_disk.workspaces.iter().enumerate() {
        if let Ok(folder) = workspace.folder.canonicalize() {
            apart.insert(folder, Apart::Slot(1 + at));
        }
        for build in &workspace.build_files {
            if let Ok(build) = build.canonicalize() {
                apart.insert(build.clone(), Apart::Left);
                builds.insert(build, at);
            }
        }
    }
    let first_unclaimed = 1 + on_disk.workspaces.len();
    for (at, unclaimed) in on_disk.unclaimed.iter().enumerate() {
        if let Some(path) = as_met(&unclaimed.path) {
            apart.insert(path, Apart::Slot(first_unclaimed + at));
        }
    }
    let mut slots = vec![0; first_unclaimed + on_disk.unclaimed.len()];
    let left = walk.size(&data.join("worktrees"), &apart, &mut slots)?;

    let mut built = vec![0; on_disk.workspaces.len()];
    for folder in left {
        let bytes = walk.whole(&folder)?;
        if let Some(at) = builds.get(&folder) {
            built[*at] += bytes;
        }
    }

    let parts = ["worktrees", "clones", "fetches"].map(|name| data.join(name));
    let clones = walk.whole(&parts[1])? + walk.whole(&parts[2])?;
    let measured = parts.map(|part| (part, Apart::Left)).into();
    let mut rest = [0];
    walk.size(&data, &measured, &mut rest)?;
    let outside = outside(&mut walk, places, &data)?;

    let volume = machine::volume(&data)?;
    let parts = Parts {
        worktrees: slots.iter().sum(),
        build_files: built.iter().sum(),
        clones,
        foundry: rest[0],
    };
    Ok(Measurement {
        at: unix_now(),
        size: volume.size,
        free: volume.free,
        worktrees: parts.worktrees,
        build_files: parts.build_files,
        clones: parts.clones,
        foundry: parts.foundry,
        other: other(volume, parts),
        unread: walk.unread,
        workspaces: on_disk
            .workspaces
            .iter()
            .enumerate()
            .map(|(at, workspace)| WorkspaceSize {
                id: workspace.id,
                worktree: slots[1 + at],
                build_files: built[at],
            })
            .collect(),
        unclaimed: on_disk
            .unclaimed
            .iter()
            .zip(&slots[first_unclaimed..])
            .map(|(unclaimed, bytes)| NamedSize {
                name: unclaimed.name.clone(),
                bytes: *bytes,
            })
            .collect(),
        outside,
    })
}

#[derive(Clone, Copy, Debug)]
struct Parts {
    worktrees: u64,
    build_files: u64,
    clones: u64,
    foundry: u64,
}

fn other(volume: machine::Volume, parts: Parts) -> Option<u64> {
    [
        volume.free,
        parts.worktrees,
        parts.build_files,
        parts.clones,
        parts.foundry,
    ]
    .into_iter()
    .try_fold(volume.size, u64::checked_sub)
}

fn outside(
    walk: &mut Walk<'_>,
    places: &Places,
    data: &Path,
) -> Result<Vec<NamedSize>, StorageError> {
    let (Platform::Linux, Some(user_home)) = (places.platform, &places.user_home) else {
        return Ok(Vec::new());
    };
    let entries = user_home
        .canonicalize()
        .and_then(|home| Ok((std::fs::read_dir(&home)?, home)));
    let (entries, home) = match entries {
        Ok(read) => read,
        Err(error) => {
            walk.unread += u64::from(!gone(&error));
            return Ok(Vec::new());
        }
    };
    if home.starts_with(data) {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(_) => {
                walk.unread += 1;
                break;
            }
        }
    }
    paths.sort();
    let left = HashMap::from([(data.to_path_buf(), Apart::Left)]);
    let mut listed = Vec::new();
    for path in paths {
        let folder = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
        if !folder || path == data {
            continue;
        }
        let mut bytes = [0];
        walk.size(&path, &left, &mut bytes)?;
        if bytes[0] > places.listed_over {
            listed.push(NamedSize {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                bytes: bytes[0],
            });
        }
    }
    Ok(listed)
}

fn as_met(path: &Path) -> Option<PathBuf> {
    let folder = path.parent()?.canonicalize().ok()?;
    Some(folder.join(path.file_name()?))
}

fn gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

#[derive(Clone, Copy, Debug)]
enum Apart {
    Slot(usize),
    Left,
}

struct Folder {
    path: PathBuf,
    slot: usize,
    bytes: u64,
}

struct Walk<'a> {
    device: u64,
    linked: HashSet<u64>,
    unread: u64,
    goes_on: &'a dyn Fn(&Path) -> bool,
}

impl<'a> Walk<'a> {
    fn new(device: u64, goes_on: &'a dyn Fn(&Path) -> bool) -> Self {
        Self {
            device,
            linked: HashSet::new(),
            unread: 0,
            goes_on,
        }
    }

    fn whole(&mut self, root: &Path) -> Result<u64, StorageError> {
        let mut bytes = [0];
        self.size(root, &HashMap::new(), &mut bytes)?;
        Ok(bytes[0])
    }

    fn size(
        &mut self,
        root: &Path,
        apart: &HashMap<PathBuf, Apart>,
        slots: &mut [u64],
    ) -> Result<Vec<PathBuf>, StorageError> {
        let mut left = Vec::new();
        let mut folders = Vec::new();
        if !self.meet(root.to_path_buf(), 0, &mut folders, slots) {
            self.unread += 1;
        }
        while let Some(folder) = folders.pop() {
            if !(self.goes_on)(&folder.path) {
                return Err(StorageError::Stopped);
            }
            let entries = match std::fs::read_dir(&folder.path) {
                Ok(entries) => entries,
                Err(error) if gone(&error) => continue,
                Err(_) => {
                    slots[folder.slot] += folder.bytes;
                    self.unread += 1;
                    continue;
                }
            };
            slots[folder.slot] += folder.bytes;
            let mut read = true;
            for entry in entries {
                let Ok(entry) = entry else {
                    read = false;
                    break;
                };
                let path = entry.path();
                let slot = match apart.get(&path) {
                    Some(Apart::Left) => {
                        left.push(path);
                        continue;
                    }
                    Some(Apart::Slot(slot)) => *slot,
                    None => folder.slot,
                };
                read &= self.meet(path, slot, &mut folders, slots);
            }
            self.unread += u64::from(!read);
        }
        Ok(left)
    }

    fn meet(
        &mut self,
        path: PathBuf,
        slot: usize,
        folders: &mut Vec<Folder>,
        slots: &mut [u64],
    ) -> bool {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => return gone(&error),
        };
        if meta.dev() != self.device {
            return true;
        }
        let bytes = meta.blocks() * BLOCK;
        if meta.is_dir() {
            folders.push(Folder { path, slot, bytes });
        } else if meta.nlink() < 2 || self.linked.insert(meta.ino()) {
            slots[slot] += bytes;
        }
        true
    }
}

#[cfg(test)]
mod tests;
