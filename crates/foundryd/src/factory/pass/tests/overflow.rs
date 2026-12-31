use super::*;
use crate::factory::worker::HostState;
use foundry_proto::factory::{HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings};

pub(super) const OTHER: &str = "someone-else";
pub(super) const VIMS: Target = Target::Host(HostKind::Vims);

pub(super) fn vims_switch(login: &str) -> ProjectHost {
    ProjectHost {
        on: true,
        paused: false,
        login: login.into(),
        options: HostOptions::Vims(VimsOptions {
            template: "widgets".into(),
            gate_template: String::new(),
        }),
    }
}

fn switch_both_on(rig: &mut Rig) {
    rig.project.overflow = Some(HostKind::Vims);
    rig.project.host_login = Some(LOGIN.into());
    rig.host_online = Some(true);
    rig.shared
        .project_host
        .insert(project_id(), vims_switch(LOGIN));
    match rig.shared.host.get_mut(&HostKind::Vims) {
        Some(HostSettings::Vims(vims)) => vims.login = LOGIN.into(),
        _ => {
            rig.shared.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    login: LOGIN.into(),
                    ..VimsSettings::default()
                }),
            );
        }
    }
}

pub(super) fn both_on() -> Rig {
    let mut rig = Rig::new();
    switch_both_on(&mut rig);
    rig
}

pub(super) fn no_machine(rig: &mut Rig) {
    rig.shared.limits.insert(builder_machine(), limits(0));
}

pub(super) fn overflowing(rig: &mut Rig) {
    switch_both_on(rig);
    no_machine(rig);
}

pub(super) fn targets(rig: &Rig) -> Vec<Target> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Create { target, .. } => Some(target),
            _ => None,
        })
        .collect()
}

pub(super) fn held(runs: u32) -> Held {
    Held {
        runs,
        gates: 0,
        ..Held::default()
    }
}

fn goes_to_a_machine(mut rig: Rig) {
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
    assert!(rig.worker.inner.rooms().is_empty());
}

#[test]
fn a_claim_goes_to_a_machine_with_room_and_vims_is_not_asked_for_room() {
    goes_to_a_machine(both_on());
}

#[test]
fn with_no_machine_with_room_the_claim_goes_to_vims_and_the_project_is_not_waiting() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS]);
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert_eq!(rig.book.waiting_pass(project_id()), None);
}

#[test]
fn four_ready_issues_and_vims_room_for_two_make_two_vims_claims_and_two_issues_wait() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker
        .inner
        .on_room(Ok(()))
        .on_room(Ok(()))
        .on_room(Err("the vCPU limit is reached".into()));
    for n in [5, 6, 7, 8] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5, 6], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS, VIMS]);
    for n in [7, 8] {
        assert!(waiting_reason(&report, n).is_some(), "{report:?}");
    }
}

#[test]
fn a_vims_claim_that_leaves_a_step_waiting_rules_vims_out_for_the_next_issue() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker.inner.on_host_state_after_create(HostState {
        waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
        ..HostState::default()
    });
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS]);
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert!(
        waiting_reason(&report, 6).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
        "{report:?}"
    );
}

#[test]
fn with_neither_host_the_issue_is_left_the_project_waits_and_machines_are_kept_for_it() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker
        .inner
        .on_room(Err("the vCPU limit is reached".into()));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
        "{report:?}"
    );
    assert!(rig.book.waiting_pass(project_id()).is_some());
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![OTHER.into()],
            priority: Priority::Low,
            ..Default::default()
        },
    );
    let rival = rig.book.ticket(other_project());
    assert!(rig.book.begin(rival, held(1)));
    assert!(
        rig.book
            .stronger_waiting(rival, &rig.shared)
            .iter()
            .any(|kept| kept.login == LOGIN)
    );
}

#[test]
fn with_every_machine_kept_for_a_stronger_project_nothing_is_claimed_and_vims_is_not_asked() {
    let mut rig = both_on();
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![OTHER.into()],
            priority: Priority::High,
            ..Default::default()
        },
    );
    rig.book.seed(other_project(), held(0));
    let rival = rig.book.ticket(other_project());
    rig.book.wait(rival, 7, OTHER, "Y");
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into(), OTHER.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
}

fn ruled_out(setup: impl Fn(&mut Rig)) {
    let mut rig = both_on();
    setup(&mut rig);
    goes_to_a_machine(rig);
    let mut rig = both_on();
    no_machine(&mut rig);
    setup(&mut rig);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
}

pub(super) fn holding_both(rig: &mut Rig) {
    holding_both_at(rig, 0);
}

pub(super) fn holding_both_at(rig: &mut Rig, sessions: u32) {
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), sessions))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into(), OTHER.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .build();
}

#[test]
fn a_daemon_with_no_vims_worker_claims_nothing_on_vims_and_the_project_waits() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker.no_host.store(true, Ordering::SeqCst);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED)),
        "{report:?}"
    );
    assert!(rig.book.waiting_pass(project_id()).is_some());
}

#[test]
fn vims_not_answering_rules_vims_out() {
    ruled_out(|rig| rig.host_online = Some(false));
}

#[test]
fn a_vims_step_waiting_on_a_refusal_rules_vims_out() {
    ruled_out(|rig| {
        rig.worker.inner.on_host_state(Some(HostState {
            waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
            ..HostState::default()
        }));
    });
}

#[test]
fn a_failed_claiming_condition_rules_vims_out() {
    ruled_out(|rig| {
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some("the Vims profile does not hold the factory-build skill".into()),
            ..HostState::default()
        }));
    });
}

#[test]
fn logins_other_than_the_vims_login_alone_rule_vims_out() {
    ruled_out(|rig| {
        rig.project_settings(|f| f.logins = vec![LOGIN.into(), OTHER.into()]);
        holding_both(rig);
    });
    ruled_out(|rig| {
        rig.project_settings(|f| f.logins = vec![OTHER.into()]);
        holding_both(rig);
    });
}

#[test]
fn a_project_vims_login_other_than_the_fleets_vims_login_rules_vims_out() {
    ruled_out(|rig| {
        rig.shared
            .project_host
            .insert(project_id(), vims_switch(OTHER));
        rig.project.host_login = Some(OTHER.into());
    });
}

#[test]
fn a_paused_vims_switch_sends_the_claim_to_a_machine_and_none_to_vims() {
    let mut rig = both_on();
    rig.shared
        .project_host
        .get_mut(&project_id())
        .unwrap()
        .paused = true;
    goes_to_a_machine(rig);
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.shared
        .project_host
        .get_mut(&project_id())
        .unwrap()
        .paused = true;
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(targets(&rig).is_empty());
}

#[test]
fn a_paused_factory_claims_nothing_on_either_host_and_live_runs_on_both_carry_on() {
    let mut rig = both_on();
    rig.project_settings(|f| f.paused = true);
    let fleet_run = rig.run_in(3, 1, State::Building);
    rig.hub.issue(3, &["factory:building"]);
    rig.claimed_at = Some(VIMS);
    let vims_run = rig.run_in(4, 1, State::Building);
    rig.hub.issue(4, &["factory:building"]);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(start::ClaimPause::Project.reason())
    );
    let live: Vec<RunId> = rig.status().runs.iter().map(|r| r.run.clone()).collect();
    assert!(live.contains(&fleet_run), "{live:?}");
    assert!(live.contains(&vims_run), "{live:?}");
}

#[test]
fn a_pool_hold_holds_the_issue_from_both_hosts_and_asks_neither() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.fleet_settings(|f| f.pool = PoolMode::DeferBulk);
    rig.pool = Pool::Spent {
        horizon: Some(Duration::from_secs(90 * 60)),
        no_accounts: false,
    };
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("model pool is spent")),
        "{report:?}"
    );
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(targets(&rig).is_empty());
    assert_eq!(rig.book.waiting_pass(project_id()), None);
}

#[test]
fn with_no_run_slot_nothing_is_claimed_on_either_host() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.fleet_settings(|f| f.max_runs = 0);
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(rig.worker.inner.rooms().is_empty());
    assert!(targets(&rig).is_empty());
}

#[test]
fn the_only_host_reason_stays_the_idle_reason_over_a_refusal_of_the_host() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig.claimed_at = Some(VIMS);
    let live = rig.run_in(4, 1, State::Building);
    rig.project.finishing.insert(live, HostKind::Vims);
    rig.hub.issue(4, &["factory:building"]);
    rig.hub.ready(5);
    rig.worker.inner.on_host_state(Some(HostState {
        refused: Some("the Vims profile does not hold the factory-build skill".into()),
        waits: Some("QUOTA_EXCEEDED: the quota is spent".into()),
        ..HostState::default()
    }));
    for _ in 0..3 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            rig.status().idle.as_deref(),
            Some(
                "only its vims switch (host:<project>) is on, and vims is overflow only, so \
                     nothing is claimed; turn its factory on"
            )
        );
    }
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_project_with_only_its_vims_switch_on_claims_nothing_and_says_why() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig.claimed_at = Some(VIMS);
    let live = rig.run_in(4, 1, State::Building);
    rig.hub.issue(4, &["factory:building"]);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    let status = rig.status();
    assert_eq!(
        status.idle.as_deref(),
        Some(
            "only its vims switch (host:<project>) is on, and vims is overflow only, so \
                 nothing is claimed; turn its factory on"
        )
    );
    assert!(status.runs.iter().any(|r| r.run == live), "{status:?}");
    assert_eq!(rig.book.waiting_pass(project_id()), None);
}
