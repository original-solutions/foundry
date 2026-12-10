use std::fs::Metadata;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::time::SystemTime;

const STAMP_SETTLES_AFTER_SECS: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    ctime_sec: i64,
    ctime_nsec: i64,
    mode: u32,
}

impl FileStamp {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime_sec: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            mode: meta.permissions().mode() & 0o777,
        }
    }

    pub fn mode(&self) -> u32 {
        self.mode
    }

    pub fn settled(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let changed = self.mtime_sec.max(self.ctime_sec);
        i64::try_from(now).is_ok_and(|now| now - changed >= STAMP_SETTLES_AFTER_SECS)
    }

    pub fn bytes(&self) -> [u8; 60] {
        let mut out = [0u8; 60];
        let fields = [
            self.dev.to_le_bytes(),
            self.ino.to_le_bytes(),
            self.len.to_le_bytes(),
            self.mtime_sec.to_le_bytes(),
            self.mtime_nsec.to_le_bytes(),
            self.ctime_sec.to_le_bytes(),
            self.ctime_nsec.to_le_bytes(),
        ];
        for (at, field) in fields.iter().enumerate() {
            out[at * 8..at * 8 + 8].copy_from_slice(field);
        }
        out[56..].copy_from_slice(&self.mode.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_settles_once_its_last_change_is_old_enough() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = FileStamp::of(&std::fs::metadata(dir.path()).unwrap());
        assert!(!stamp.settled());
        let earlier = FileStamp {
            mtime_sec: stamp.mtime_sec - 60,
            ctime_sec: stamp.ctime_sec - 60,
            ..stamp
        };
        assert!(earlier.settled());
        let changed_since = FileStamp {
            ctime_sec: stamp.ctime_sec,
            ..earlier
        };
        assert!(!changed_since.settled());
    }
}
