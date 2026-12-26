use crate::factory::github::Commenting;
use crate::factory::runs::RunError;
use crate::factory::worker::{Guard, Worker};

pub struct Calls<'a> {
    tracker: &'a dyn Commenting,
    worker: &'a dyn Worker,
    guard: &'a dyn Guard,
}

impl<'a> Calls<'a> {
    pub fn new(tracker: &'a dyn Commenting, worker: &'a dyn Worker, guard: &'a dyn Guard) -> Self {
        Self {
            tracker,
            worker,
            guard,
        }
    }

    pub fn held(&self) -> Result<u64, RunError> {
        Ok(self.guard.check()?)
    }

    pub fn guard(&self) -> &'a dyn Guard {
        self.guard
    }

    pub fn tracker(&self) -> Result<&'a dyn Commenting, RunError> {
        self.held()?;
        Ok(self.tracker)
    }

    pub fn worker(&self) -> Result<&'a dyn Worker, RunError> {
        self.held()?;
        Ok(self.worker)
    }

    pub fn hide(&self, text: &str) -> String {
        self.tracker.hide(text)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::Calls;
    use crate::factory::runs::RunError;
    use crate::factory::runs::testing::Rig;
    use crate::factory::worker::Lost;

    #[test]
    fn a_lost_lease_stops_every_reach_for_the_tracker_and_the_worker_and_hide_still_answers() {
        let rig = Rig::new();
        let calls = Calls::new(&rig.tracker, &rig.worker, &Lost);
        assert!(matches!(calls.held(), Err(RunError::LeaseLost(_))));
        assert!(matches!(calls.tracker(), Err(RunError::LeaseLost(_))));
        assert!(matches!(calls.worker(), Err(RunError::LeaseLost(_))));
        assert_eq!(calls.hide("x"), "x");
        assert!(rig.sim.calls().is_empty());
        assert!(rig.worker.calls().is_empty());
        assert!(rig.worker.host_calls().is_empty());
    }
}
