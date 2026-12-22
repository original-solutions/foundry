use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) type MountsIn = Arc<dyn Fn(&Path) -> io::Result<Option<PathBuf>> + Send + Sync>;

pub(super) fn system_mounts() -> MountsIn {
    Arc::new(|_| Ok(None))
}

pub(super) fn mounted_in(_table: &[u8], _top: &Path) -> Option<PathBuf> {
    None
}

pub(super) fn make_deletable(_top: &Path, _mounts: &MountsIn) -> io::Result<()> {
    Ok(())
}
