use super::overflow::{
    OTHER, VIMS, both_on, held, holding_both, holding_both_at, no_machine, targets, vims_switch,
};
use super::*;
use crate::factory::worker::HostState;

const ROOM: &str = "the vCPU limit is reached";
const REFUSED: &str = "the Vims profile does not hold the factory-build skill";
const QUOTA: &str = "QUOTA_EXCEEDED: the quota is spent";
const O6: &str = "its last run's Vims workspace is still to be removed";

fn machine_reason() -> String {
    let mut rig = Rig::new();
    no_machine(&mut rig);
    rig.hub.ready(5);
    let report = rig.pass();
    let reason = waiting_reason(&report, 5).expect("the issue waits");
    assert!(reason.starts_with(placing::MACHINES_PAUSED), "{reason}");
    reason
}

fn and_vims(why: &str) -> String {
    format!("{}, and Vims cannot take it: {why}", machine_reason())
}

fn waiting(report: &PassReport, issue: u64) -> Waiting {
    report
        .waiting
        .iter()
        .find(|w| w.issue == issue)
        .cloned()
        .unwrap_or_else(|| panic!("{issue} does not wait: {report:?}"))
}

fn left_on_both(setup: impl Fn(&mut Rig)) -> String {
    let mut rig = both_on();
    no_machine(&mut rig);
    setup(&mut rig);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.book.waiting_pass(project_id()).is_some());
    waiting_reason(&report, 5).expect("the issue waits")
}

#[test]
fn with_no_machine_and_no_vims_room_the_reason_gains_vims_s_room_reason() {
    let reason = left_on_both(|rig| {
        rig.worker.inner.on_room(Err(ROOM.into()));
    });
    assert_eq!(reason, and_vims(ROOM));
}

#[test]
fn with_every_machine_kept_and_no_vims_room_the_reason_is_waiting_behind_and_vims() {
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
    holding_both_at(&mut rig, 8);
    rig.worker.inner.on_room(Err(ROOM.into()));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some("waiting behind Y, and Vims cannot take it: the vCPU limit is reached")
    );
}

#[test]
fn each_form_of_the_machine_reason_gains_vims_s_why() {
    let refused = |all_gates: bool, all_kept: bool| placing::Refused {
        reasons: vec!["builder: 1 of 1 sessions".into(), "big: offline".into()],
        kept_for: vec!["Y".into(), "Z".into()],
        all_kept,
        busy: true,
        paused: false,
        gates: 2,
        all_gates,
        unheard: false,
        at_limit: false,
        reader: crate::factory::placing::Reach::None,
        allowed: placing::Allowed::Any,
    };
    assert_eq!(
        and_vims_reason(&no_machine_reason(&refused(false, false)), Some(ROOM)),
        "no machine can take it now: builder: 1 of 1 sessions; big: offline, and Vims cannot \
         take it: the vCPU limit is reached"
    );
    assert_eq!(
        and_vims_reason(&no_machine_reason(&refused(false, true)), Some(ROOM)),
        "waiting behind Y, Z, and Vims cannot take it: the vCPU limit is reached"
    );
    assert_eq!(
        and_vims_reason(&no_machine_reason(&refused(true, false)), Some(ROOM)),
        "waiting behind 2 gate(s), and Vims cannot take it: the vCPU limit is reached"
    );
    assert_eq!(
        and_vims_reason(&no_machine_reason(&refused(true, false)), None),
        "waiting behind 2 gate(s)"
    );
}

mod machine_pause {
    use super::*;

    const PAUSED_REASON: &str = "every machine that can take it is paused: ";

    fn every_machine_paused(rig: &mut Rig) {
        holding_both(rig);
        rig.shared.paused.extend([me(), builder_machine()]);
    }

    #[test]
    fn a_paused_refusal_s_reason_is_the_pause_reason() {
        let refused = placing::Refused {
            reasons: vec!["builder: paused".into(), "big: 2 of 2 sessions".into()],
            kept_for: Vec::new(),
            all_kept: false,
            busy: false,
            paused: true,
            gates: 0,
            all_gates: false,
            unheard: false,
            at_limit: false,
            reader: crate::factory::placing::Reach::None,
            allowed: placing::Allowed::Any,
        };
        assert_eq!(
            no_machine_reason(&refused),
            "every machine that can take it is paused: builder: paused; big: 2 of 2 sessions"
        );
    }

    #[test]
    fn with_every_machine_paused_and_overflow_on_the_claim_goes_to_vims() {
        let mut rig = both_on();
        every_machine_paused(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS]);
    }

    #[test]
    fn with_a_paused_machine_beside_a_busy_one_and_overflow_on_the_claim_goes_to_vims() {
        let mut rig = both_on();
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(me(), 0))
            .sample(sample(builder_machine(), 0))
            .held(
                me(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .build();
        rig.shared.limits.insert(builder_machine(), limits(0));
        rig.shared.limits.insert(me(), limits(8));
        rig.shared.paused.insert(me());
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
        assert_eq!(targets(&rig), vec![VIMS]);
    }

    #[test]
    fn with_every_machine_paused_and_overflow_off_the_claim_waits_with_the_pause_reason() {
        let mut rig = Rig::new();
        every_machine_paused(&mut rig);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        assert!(targets(&rig).is_empty());
        let reason = waiting_reason(&report, 5).expect("the issue waits");
        assert!(reason.starts_with(PAUSED_REASON), "{reason}");
        assert!(reason.contains("builder: paused"), "{reason}");
    }

    #[test]
    fn with_every_machine_paused_and_no_vims_room_the_pause_reason_gains_vims_s_why() {
        let mut rig = both_on();
        every_machine_paused(&mut rig);
        rig.worker.inner.on_room(Err(ROOM.into()));
        rig.hub.ready(5);
        let report = rig.pass();
        assert!(rig.claimed_issues().is_empty(), "{report:?}");
        let reason = waiting_reason(&report, 5).expect("the issue waits");
        assert!(reason.starts_with(PAUSED_REASON), "{reason}");
        assert!(
            reason.ends_with(&format!(", and Vims cannot take it: {ROOM}")),
            "{reason}"
        );
    }
}

#[test]
fn a_paused_vims_switch_is_vims_s_why() {
    let reason = left_on_both(|rig| {
        rig.shared
            .project_host
            .get_mut(&project_id())
            .unwrap()
            .paused = true;
    });
    assert_eq!(reason, and_vims("its Vims claims are paused"));
}

#[test]
fn a_failed_condition_s_text_is_vims_s_why() {
    let reason = left_on_both(|rig| {
        rig.worker.inner.on_host_state(Some(HostState {
            refused: Some(REFUSED.into()),
            ..HostState::default()
        }));
    });
    assert_eq!(reason, and_vims(REFUSED));
}

#[test]
fn a_step_waiting_on_a_refusal_is_vims_s_why() {
    let reason = left_on_both(|rig| {
        rig.worker.inner.on_host_state(Some(HostState {
            waits: Some(QUOTA.into()),
            ..HostState::default()
        }));
    });
    assert_eq!(reason, and_vims(&format!("a step waits on Vims: {QUOTA}")));
}

#[test]
fn vims_not_answering_is_vims_s_why() {
    let reason = left_on_both(|rig| rig.host_online = Some(false));
    assert_eq!(reason, and_vims("host vims does not answer"));
}

#[test]
fn the_login_rule_is_vims_s_why() {
    let reason = left_on_both(|rig| {
        rig.project_settings(|f| f.logins = vec![LOGIN.into(), OTHER.into()]);
    });
    assert_eq!(
        reason,
        and_vims(
            "cannot overflow to vims while factory:<project>.logins is not host:vims.login alone"
        )
    );
}

#[test]
fn a_project_vims_login_other_than_the_fleets_is_vims_s_why() {
    let reason = left_on_both(|rig| {
        rig.shared
            .project_host
            .insert(project_id(), vims_switch(OTHER));
    });
    assert_eq!(
        reason,
        and_vims("host:<project>.login is not host:vims.login")
    );
}

#[test]
fn a_fleet_project_s_reason_names_no_vims() {
    let reason = machine_reason();
    assert!(!reason.contains("Vims"), "{reason}");
}

#[test]
fn after_the_pass_finds_no_machine_each_later_issue_asks_vims() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5, 6], "{report:?}");
    assert_eq!(targets(&rig), vec![VIMS, VIMS]);
    assert_eq!(rig.worker.inner.rooms(), [false, false]);
}

#[test]
fn after_the_pass_finds_no_vims_room_a_later_issue_is_left_without_asking_or_a_blockers_read() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker.inner.on_room(Err(ROOM.into()));
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(rig.worker.inner.rooms(), [false]);
    let first = waiting(&report, 5);
    assert!(first.blockers_read, "{report:?}");
    let later = waiting(&report, 6);
    assert!(!later.blockers_read, "{report:?}");
    let expected = and_vims(ROOM);
    assert_eq!(first.reason, expected);
    assert_eq!(later.reason, expected);
    assert!(rig.book.waiting_pass(project_id()).is_some());
}

#[test]
fn with_vims_ruled_out_a_later_issue_is_left_with_vims_s_why_and_no_blockers_read() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.host_online = Some(false);
    rig.hub.ready(5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    let later = waiting(&report, 6);
    assert!(!later.blockers_read, "{report:?}");
    assert_eq!(later.reason, and_vims("host vims does not answer"));
}

#[test]
fn priority_counts_the_project_s_runs_on_both_hosts() {
    let mut rig = both_on();
    rig.run_in(3, 1, State::Building);
    rig.hub.issue(3, &["factory:building"]);
    rig.claimed_at = Some(VIMS);
    rig.run_in(4, 1, State::Building);
    rig.hub.issue(4, &["factory:building"]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let runs = rig.book.lock().held.get(&project_id()).map(|h| h.runs);
    assert_eq!(runs, Some(2));
}

#[test]
fn three_passes_of_vims_not_answering_raise_factory_idle_naming_vims() {
    let mut rig = both_on();
    rig.host_online = Some(false);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    assert_eq!(
        rig.status().idle.as_deref(),
        Some("Vims has not answered for 3 passes")
    );
}

#[test]
fn three_passes_of_a_vims_step_waiting_on_a_refusal_raise_factory_idle_while_machines_claim() {
    let mut rig = both_on();
    rig.worker.inner.on_host_state(Some(HostState {
        waits: Some(QUOTA.into()),
        ..HostState::default()
    }));
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5]);
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
    rig.hub.ready(6);
    rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5, 6]);
    assert_eq!(rig.status().idle, None);
    rig.pass();
    assert_eq!(
        rig.status().idle.as_deref(),
        Some(format!("a step has waited on Vims for 3 passes: {QUOTA}").as_str())
    );
}

#[test]
fn a_failed_vims_condition_raises_no_factory_idle_while_machines_take_claims() {
    let mut rig = both_on();
    rig.worker.inner.on_host_state(Some(HostState {
        refused: Some(REFUSED.into()),
        ..HostState::default()
    }));
    for n in [5, 6, 7] {
        rig.hub.ready(n);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().idle, None);
    }
    assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
}

fn no_idle_while_machines_claim(mut rig: Rig) {
    for n in [5, 6, 7] {
        rig.hub.ready(n);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(rig.status().idle, None, "pass of #{n}");
    }
    assert_eq!(rig.claimed_issues(), vec![5, 6, 7]);
}

#[test]
fn vims_paused_and_unasked_raises_no_factory_idle_while_machines_take_claims() {
    let mut rig = both_on();
    pause_vims(&mut rig, true);
    rig.worker.inner.on_host_state(Some(HostState {
        unasked: Some("its Vims claims are paused".into()),
        ..HostState::default()
    }));
    no_idle_while_machines_claim(rig);
}

#[test]
fn vims_on_another_login_and_offline_raises_no_factory_idle_while_machines_take_claims() {
    let mut rig = both_on();
    rig.shared
        .project_host
        .insert(project_id(), vims_switch(OTHER));
    rig.host_online = Some(false);
    no_idle_while_machines_claim(rig);
}

fn pause_vims(rig: &mut Rig, paused: bool) {
    if let Some(host) = rig.shared.project_host.get_mut(&project_id()) {
        host.paused = paused;
    }
}

#[test]
fn a_vims_pause_between_silent_passes_starts_the_count_of_silent_passes_again() {
    let mut rig = both_on();
    rig.host_online = Some(false);
    rig.hub.ready(5);
    rig.pass();
    rig.pass();
    assert_eq!(rig.status().idle, None);
    pause_vims(&mut rig, true);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    pause_vims(&mut rig, false);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    assert_eq!(
        rig.status().idle.as_deref(),
        Some("Vims has not answered for 3 passes")
    );
}

#[test]
fn a_failed_vims_condition_raises_no_factory_idle_when_no_machine_takes_claims() {
    let mut rig = both_on();
    no_machine(&mut rig);
    rig.worker.inner.on_host_state(Some(HostState {
        refused: Some(REFUSED.into()),
        ..HostState::default()
    }));
    rig.hub.ready(5);
    for pass in 1..=3 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(waiting_reason(&report, 5), Some(and_vims(REFUSED)));
        assert_eq!(rig.status().idle, None, "pass {pass}");
    }
    assert!(rig.claimed_issues().is_empty());
}

fn still_to_remove(rig: &Rig, issue: u64, waits_on: Option<&str>) {
    rig.worker.inner.on_to_remove(Some(vec![HostWorkspace {
        kind: HostKind::Vims,
        run: RunId::new(&REPO.to_uppercase(), issue, 1).unwrap(),
        name: format!("fac/{issue}-1"),
        waits_on: waits_on.map(str::to_owned),
        on_host: None,
    }]));
}

fn waits_with_o6(mut rig: Rig, waits_on: &str) {
    still_to_remove(&rig, 5, Some(waits_on));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(O6));
}

#[test]
fn an_issue_whose_last_run_has_a_vims_workspace_to_remove_is_claimed_on_neither_host() {
    let unremoved = "its removal is under way";
    waits_with_o6(both_on(), unremoved);
    let mut rig = both_on();
    no_machine(&mut rig);
    waits_with_o6(rig, unremoved);
}

#[test]
fn an_issue_whose_last_run_has_an_unanswered_vims_create_is_claimed_on_neither_host() {
    let unanswered = "Vims has not answered its create";
    waits_with_o6(both_on(), unanswered);
    let mut rig = both_on();
    no_machine(&mut rig);
    waits_with_o6(rig, unanswered);
}

#[test]
fn a_workspace_to_remove_of_another_issue_holds_back_no_claim() {
    let mut rig = both_on();
    still_to_remove(&rig, 4, Some("its removal is under way"));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn a_workspace_to_remove_of_another_repo_holds_back_no_claim() {
    let mut rig = both_on();
    rig.worker.inner.on_to_remove(Some(vec![HostWorkspace {
        kind: HostKind::Vims,
        run: RunId::new("acme/other", 5, 1).unwrap(),
        name: "fac/5-1".into(),
        waits_on: Some("its removal is under way".into()),
        on_host: None,
    }]));
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn a_fleet_project_whose_last_run_still_owes_a_vims_workspace_claims_nothing_for_it() {
    waits_with_o6(Rig::new(), "its removal is under way");
}

#[test]
fn a_workspace_with_nothing_owed_holds_back_no_claim() {
    let mut rig = both_on();
    still_to_remove(&rig, 5, None);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
}
