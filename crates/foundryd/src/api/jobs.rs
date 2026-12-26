use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use foundry_proto::ids::WorkspaceId;
use tokio::task::JoinHandle;

use crate::lock::lock;

struct Job<K, V> {
    key: K,
    value: V,
    stopped: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl<K, V> Job<K, V> {
    fn stop(self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.task.abort();
    }
}

pub(crate) struct Jobs<K, V> {
    jobs: Arc<Mutex<HashMap<WorkspaceId, Job<K, V>>>>,
}

impl<K, V> Clone for Jobs<K, V> {
    fn clone(&self) -> Self {
        Self {
            jobs: self.jobs.clone(),
        }
    }
}

impl<K, V> Default for Jobs<K, V> {
    fn default() -> Self {
        Self {
            jobs: Arc::default(),
        }
    }
}

impl<K: PartialEq, V> Jobs<K, V> {
    pub(crate) fn begin(
        &self,
        workspace: WorkspaceId,
        key: K,
        value: V,
        spawn: impl FnOnce(Arc<AtomicBool>) -> JoinHandle<()>,
    ) {
        let mut jobs = lock(&self.jobs);
        if jobs.get(&workspace).is_some_and(|job| job.key == key) {
            return;
        }
        if let Some(old) = jobs.remove(&workspace) {
            old.stop();
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let task = spawn(stopped.clone());
        jobs.insert(
            workspace,
            Job {
                key,
                value,
                stopped,
                task,
            },
        );
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, key: &K) -> bool {
        lock(&self.jobs)
            .get(&workspace)
            .is_some_and(|job| job.key == *key)
    }

    pub(crate) fn with<R>(
        &self,
        workspace: WorkspaceId,
        read: impl FnOnce(&K, &V) -> R,
    ) -> Option<R> {
        lock(&self.jobs)
            .get(&workspace)
            .map(|job| read(&job.key, &job.value))
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        match lock(&self.jobs).remove(&workspace) {
            Some(job) => {
                job.stop();
                true
            }
            None => false,
        }
    }

    pub(crate) fn forget(&self, workspace: WorkspaceId, stopped: &Arc<AtomicBool>) {
        let mut jobs = lock(&self.jobs);
        if jobs
            .get(&workspace)
            .is_some_and(|job| Arc::ptr_eq(&job.stopped, stopped))
        {
            jobs.remove(&workspace);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use foundry_proto::ids::WorkspaceId;

    use super::Jobs;

    struct Dropped(Arc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    async fn settles(flag: &AtomicBool) -> bool {
        for _ in 0..200 {
            if flag.load(Ordering::SeqCst) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        false
    }

    fn workspace() -> WorkspaceId {
        WorkspaceId::random()
    }

    #[tokio::test]
    async fn a_second_begin_with_the_same_key_spawns_nothing_and_leaves_the_first_running() {
        let jobs: Jobs<(String, u32), u32> = Jobs::default();
        let at = workspace();
        let spawns = AtomicUsize::new(0);
        let stops: std::sync::Mutex<Vec<Arc<AtomicBool>>> = Default::default();
        let dropped = Arc::new(AtomicBool::new(false));

        let guard = Dropped(dropped.clone());
        jobs.begin(at, ("abc".into(), 1), 7, |stopped| {
            spawns.fetch_add(1, Ordering::SeqCst);
            stops.lock().unwrap().push(stopped);
            tokio::spawn(async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            })
        });
        jobs.begin(at, ("abc".into(), 1), 8, |stopped| {
            spawns.fetch_add(1, Ordering::SeqCst);
            stops.lock().unwrap().push(stopped);
            tokio::spawn(async {})
        });
        tokio::time::sleep(Duration::from_millis(20)).await;

        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert!(!stops.lock().unwrap()[0].load(Ordering::SeqCst));
        assert!(!dropped.load(Ordering::SeqCst));
        assert!(jobs.has(at, &("abc".into(), 1)));
        assert_eq!(jobs.with(at, |_, value| *value), Some(7));
    }

    #[tokio::test]
    async fn a_begin_with_another_key_stops_and_aborts_the_older_job_and_holds_the_new_one() {
        let jobs: Jobs<(String, u32), u32> = Jobs::default();
        let at = workspace();
        let first_stop: std::sync::Mutex<Option<Arc<AtomicBool>>> = Default::default();
        let dropped = Arc::new(AtomicBool::new(false));

        let guard = Dropped(dropped.clone());
        jobs.begin(at, ("abc".into(), 1), 7, |stopped| {
            *first_stop.lock().unwrap() = Some(stopped);
            tokio::spawn(async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            })
        });
        jobs.begin(at, ("def".into(), 2), 8, |_| {
            tokio::spawn(std::future::pending::<()>())
        });

        let first = first_stop.lock().unwrap().clone().unwrap();
        assert!(first.load(Ordering::SeqCst));
        assert!(settles(&dropped).await);
        assert!(!jobs.has(at, &("abc".into(), 1)));
        assert!(jobs.has(at, &("def".into(), 2)));
        assert_eq!(
            jobs.with(at, |key, value| (key.clone(), *value)),
            Some((("def".to_owned(), 2), 8))
        );
    }

    #[tokio::test]
    async fn a_stop_of_a_held_workspace_stops_its_job_once() {
        let jobs: Jobs<(String, u32), u32> = Jobs::default();
        let at = workspace();
        let stop: std::sync::Mutex<Option<Arc<AtomicBool>>> = Default::default();
        let dropped = Arc::new(AtomicBool::new(false));

        let guard = Dropped(dropped.clone());
        jobs.begin(at, ("abc".into(), 1), 7, |stopped| {
            *stop.lock().unwrap() = Some(stopped);
            tokio::spawn(async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            })
        });

        assert!(jobs.stop(at));
        assert!(stop.lock().unwrap().clone().unwrap().load(Ordering::SeqCst));
        assert!(settles(&dropped).await);
        assert!(!jobs.has(at, &("abc".into(), 1)));
        assert_eq!(jobs.with(at, |_, value| *value), None);
        assert!(!jobs.stop(at));
        assert!(!jobs.stop(workspace()));
    }

    #[tokio::test]
    async fn forget_removes_a_job_only_while_it_holds_that_stop_flag() {
        let jobs: Jobs<(String, u32), u32> = Jobs::default();
        let at = workspace();
        let flags: std::sync::Mutex<Vec<Arc<AtomicBool>>> = Default::default();

        jobs.begin(at, ("abc".into(), 1), 7, |stopped| {
            flags.lock().unwrap().push(stopped);
            tokio::spawn(std::future::pending::<()>())
        });
        jobs.begin(at, ("def".into(), 2), 8, |stopped| {
            flags.lock().unwrap().push(stopped);
            tokio::spawn(std::future::pending::<()>())
        });
        let (replaced, current) = {
            let flags = flags.lock().unwrap();
            (flags[0].clone(), flags[1].clone())
        };

        jobs.forget(at, &replaced);
        assert!(jobs.has(at, &("def".into(), 2)));
        assert!(!current.load(Ordering::SeqCst));

        jobs.forget(at, &Arc::new(AtomicBool::new(false)));
        assert!(jobs.has(at, &("def".into(), 2)));

        jobs.forget(at, &current);
        assert!(!jobs.has(at, &("def".into(), 2)));
        assert_eq!(jobs.with(at, |_, value| *value), None);
        assert!(!jobs.stop(at));
    }

    #[tokio::test]
    async fn a_clone_shares_the_held_jobs() {
        let jobs: Jobs<(String, u32), u32> = Jobs::default();
        let other = jobs.clone();
        let at = workspace();

        jobs.begin(at, ("abc".into(), 1), 7, |_| {
            tokio::spawn(std::future::pending::<()>())
        });

        assert!(other.has(at, &("abc".into(), 1)));
        assert!(other.stop(at));
        assert!(!jobs.has(at, &("abc".into(), 1)));
    }
}
