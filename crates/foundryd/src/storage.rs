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
        todo!()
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
    todo!()
}

async fn round(store: &Arc<Mutex<Store>>, workspaces: &Workspaces, places: &Places) {
    todo!()
}

struct StopsWhenDropped(Arc<AtomicBool>);

impl Drop for StopsWhenDropped {
    fn drop(&mut self) {
        todo!()
    }
}

pub fn measure(
    places: &Places,
    on_disk: &OnDisk,
    goes_on: &dyn Fn(&Path) -> bool,
) -> Result<Measurement, StorageError> {
    todo!()
}

#[derive(Clone, Copy, Debug)]
struct Parts {
    worktrees: u64,
    build_files: u64,
    clones: u64,
    foundry: u64,
}

fn other(volume: machine::Volume, parts: Parts) -> Option<u64> {
    todo!()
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
        todo!()
    }
}

#[cfg(test)]
mod tests;
