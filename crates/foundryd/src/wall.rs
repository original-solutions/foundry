use std::time::{SystemTime, UNIX_EPOCH};

pub trait WallClock: Send + Sync {
    fn now(&self) -> u64;
}

pub struct SystemWall;

impl WallClock for SystemWall {
    fn now(&self) -> u64 {
        system_ms()
    }
}

pub fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
