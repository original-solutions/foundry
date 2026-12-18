pub trait WallClock: Send + Sync {
    fn now(&self) -> u64;
}
