#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::record::Session;
use tokio::task::AbortHandle;

use super::Inner;

#[derive(Default)]
pub(super) struct LimitState {
    pub(super) task: Mutex<Option<AbortHandle>>,
    #[cfg(test)]
    pub(super) fail_stop: AtomicBool,
    #[cfg(test)]
    pub(super) tried: AtomicU32,
}

impl Inner {
    pub(super) fn clock_now(&self) -> Duration {
        match self.clock.get() {
            Some(clock) => clock.now(),
            None => crate::clock::system().now(),
        }
    }

    pub(super) fn ensure_limits(self: &Arc<Self>) {}

    pub(super) async fn limit_pass(&self) {}

    pub(super) async fn limit_ended(&self, _body: &Session) {}
}
