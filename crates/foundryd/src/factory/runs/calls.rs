#[cfg(test)]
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
