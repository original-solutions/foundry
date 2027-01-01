use super::*;
use crate::factory::github::{Budget, Gh};

const NO_BLOCK: &str = "tracker:\n  backend: do-work-io\n";

struct Spent;

impl Gh for Spent {
    fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
        Err(TrackerError::Paused {
            login: LOGIN.into(),
            budget: Budget::Rest,
            until: "2026-11-28T12:00:00.000Z".into(),
        })
    }

    fn label_writes(&self, _: &str) -> u64 {
        0
    }
}

fn rig_with(config: &str) -> Rig {
    let rig = Rig::new();
    rig.hub.lock().config = config.to_owned();
    rig
}

fn commit(rig: &Rig, fill: &str, config: &str) {
    let mut hub = rig.hub.lock();
    hub.config = config.to_owned();
    hub.no_config = false;
    hub.head = fill.repeat(40);
}

#[test]
fn a_repo_with_no_config_file_is_idle_and_says_its_config_is_missing() {
    let mut rig = Rig::new();
    rig.hub.lock().no_config = true;
    rig.pass();
    let status = rig.status();
    assert!(status.holds);
    assert_eq!(
        status.idle.as_deref(),
        Some("the .dw/config.yml on main is missing")
    );
    assert!(status.config_missing);
}

#[test]
fn a_file_with_no_factory_key_says_its_config_is_missing() {
    for config in [NO_BLOCK, "", "# nothing yet\n", "todo\n", "- todo\n"] {
        let mut rig = rig_with(config);
        rig.pass();
        let status = rig.status();
        assert!(status.idle.is_some(), "{config:?}");
        assert!(status.config_missing, "{config:?}");
    }
}

#[test]
fn a_factory_block_that_does_not_load_is_not_missing() {
    let nonsense = format!("{CONFIG}  autonomy: nonsense\n");
    for config in [nonsense.as_str(), "factory:\n", "factory: [\n"] {
        let mut rig = rig_with(config);
        rig.pass();
        let status = rig.status();
        assert!(status.idle.is_some(), "{config:?}");
        assert!(!status.config_missing, "{config:?}");
    }
}

#[test]
fn a_project_that_runs_or_is_idle_for_another_reason_is_not_missing_its_config() {
    let mut rig = Rig::new();
    rig.pass();
    assert_eq!(rig.status().idle, None);
    assert!(!rig.status().config_missing);

    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.pass();
    assert!(rig.status().idle.is_some());
    assert!(!rig.status().config_missing);
}

#[test]
fn the_first_pass_that_finds_the_block_clears_it_even_when_that_pass_fails() {
    let mut rig = rig_with(NO_BLOCK);
    rig.pass();
    assert!(rig.status().config_missing);
    commit(&rig, "c", CONFIG);
    rig.hub.fail("factory:ready", 1);
    assert!(rig.pass().failed.is_some());
    assert!(!rig.status().config_missing);
    assert_eq!(rig.status().idle, None);
}

#[test]
fn a_block_that_does_not_load_clears_it_and_leaves_the_project_idle() {
    let mut rig = Rig::new();
    rig.hub.lock().no_config = true;
    rig.pass();
    assert!(rig.status().config_missing);
    commit(&rig, "c", &format!("{CONFIG}  autonomy: nonsense\n"));
    rig.pass();
    assert!(rig.status().idle.is_some());
    assert!(!rig.status().config_missing);
}

#[test]
fn a_failed_pass_keeps_it_while_it_keeps_the_reason_and_drops_it_with_the_reason() {
    let mut rig = rig_with(NO_BLOCK);
    rig.pass();
    let missing = rig.status().idle;
    rig.hub.fail("git/ref/heads/main", 3);
    for _ in 0..2 {
        assert!(rig.pass().failed.is_some());
        assert_eq!(rig.status().idle, missing);
        assert!(rig.status().config_missing);
    }
    assert!(rig.pass().failed.is_some());
    assert_ne!(rig.status().idle, missing);
    assert!(!rig.status().config_missing);
    rig.pass();
    assert_eq!(rig.status().idle, missing);
    assert!(rig.status().config_missing);
}

#[test]
fn a_spent_github_limit_replaces_the_reason_and_clears_it() {
    let mut rig = rig_with(NO_BLOCK);
    rig.pass();
    assert!(rig.status().config_missing);
    rig.tracker = Hiding::new(Arc::new(Spent), Arc::new(|text: &str| text.to_string()));
    assert!(rig.pass().failed.is_some());
    let idle = rig.status().idle.unwrap_or_default();
    assert!(idle.contains("is spent until"), "{idle}");
    assert!(!rig.status().config_missing);
}

#[test]
fn a_status_that_does_not_hold_the_lease_does_not_say_it() {
    let mut rig = rig_with(NO_BLOCK);
    rig.pass();
    assert!(rig.status().config_missing);
    rig.guard = Box::new(Lost);
    rig.lease = LeaseState::Unknown { reason: "x".into() };
    rig.pass();
    assert!(!rig.status().holds);
    assert!(!rig.status().config_missing);
}
