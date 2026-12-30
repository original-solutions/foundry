use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use crate::process::PROBE_LIMIT;

const ASKS: u32 = 100;

#[derive(Clone)]
pub(crate) struct Walk {
    limit: Duration,
    walking: Arc<tokio::sync::Mutex<()>>,
}

impl Default for Walk {
    fn default() -> Self {
        Self {
            limit: PROBE_LIMIT,
            walking: Arc::default(),
        }
    }
}

impl Walk {
    pub(crate) fn run<T: Send + 'static>(
        &self,
        look: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let late = || {
            format!(
                "the folders beside what a build must not read were not listed in {} s",
                self.limit.as_secs()
            )
        };
        let walking = self.turn().ok_or_else(late)?;
        let (send, looked) = channel();
        std::thread::Builder::new()
            .name("codex-build-walk".to_owned())
            .spawn(move || {
                let send = send;
                let _walking = walking;
                drop(send.send(look()));
            })
            .map_err(|error| format!("the look at the folders did not start: {error}"))?;
        looked.recv_timeout(self.limit).unwrap_or_else(|gone| {
            Err(match gone {
                RecvTimeoutError::Timeout => late(),
                RecvTimeoutError::Disconnected => "the look at the folders stopped".to_owned(),
            })
        })
    }

    fn turn(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        (0..=ASKS).find_map(|ask| {
            if ask > 0 {
                std::thread::sleep(self.limit / ASKS);
            }
            self.walking.clone().try_lock_owned().ok()
        })
    }

    #[cfg(test)]
    pub(crate) fn within(limit: Duration) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn hold(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.walking.clone().try_lock_owned().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATE: &str = "the folders beside what a build must not read were not listed in 0 s";

    fn free(walk: &Walk) {
        drop(walk.walking.blocking_lock());
    }

    #[test]
    fn a_look_that_hangs_is_left_and_no_second_one_starts_until_it_ends() {
        let walk = Walk::within(Duration::from_millis(50));
        let (release, held) = channel::<()>();

        let hung = walk.run(move || {
            let _ = held.recv();
            Ok(1)
        });
        assert_eq!(hung, Err(LATE.to_owned()));
        let second = walk.run(|| -> Result<i32, _> { panic!("a second look started") });
        assert_eq!(second, Err(LATE.to_owned()));

        drop(release);
        free(&walk);
        let next = Walk {
            limit: PROBE_LIMIT,
            ..walk
        };
        assert_eq!(next.run(|| Ok(2)), Ok(2));
    }

    #[test]
    fn a_look_waits_for_the_one_before_it() {
        let walk = Walk::default();
        let before = walk.hold();
        let (send, looked) = channel();
        let next = walk.clone();
        let waiting = std::thread::spawn(move || send.send(next.run(|| Ok(1))));

        let early = looked.recv_timeout(Duration::from_millis(50));
        assert_eq!(early, Err(RecvTimeoutError::Timeout));
        drop(before);

        assert_eq!(looked.recv_timeout(PROBE_LIMIT), Ok(Ok(1)));
        waiting.join().unwrap().unwrap();
    }

    #[test]
    fn a_look_that_panics_says_it_stopped_and_the_next_one_runs() {
        let walk = Walk::default();
        let stopped = walk.run(|| -> Result<i32, _> { panic!("the look") });
        assert_eq!(stopped, Err("the look at the folders stopped".to_owned()));
        assert_eq!(walk.run(|| Ok(2)), Ok(2));
    }
}
