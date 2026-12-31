use super::*;
use crate::factory::worker::HostPlace;

fn vims_run_finishing(rig: &mut Rig, issue: u64) -> RunId {
    let run = RunId::new(REPO, issue, 1).unwrap();
    rig.project.host = None;
    rig.project.finishing.insert(run.clone(), HostKind::Vims);
    run
}

fn create_targets(rig: &Rig) -> Vec<Target> {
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

fn building(rig: &Rig, issue: u64) -> RunId {
    let run = rig.run_in(issue, 1, State::Building);
    rig.hub.issue(issue, &[State::Building.label()]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    run
}

fn claimed_at_vims(rig: &Rig, issue: u64, attempt: u32) {
    let run = RunId::new(REPO, issue, attempt).unwrap();
    rig.hub.issue(issue, &["factory:triage"]);
    rig.hub
        .edit(issue, |issue| issue.assignees = vec![LOGIN.into()]);
    rig.hub.comment_as(
        issue,
        LOGIN,
        &crate::factory::github::claim_comment(&run, &Target::Host(HostKind::Vims)),
    );
}

#[test]
fn a_vims_claim_of_a_run_that_finishes_on_vims_is_not_foreign() {
    let mut rig = Rig::new();
    vims_run_finishing(&mut rig, 5);
    claimed_at_vims(&rig, 5, 1);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(report.foreign, vec![], "{report:?}");
}

#[test]
fn a_vims_claim_of_an_attempt_that_is_not_finishing_stays_foreign() {
    let mut rig = Rig::new();
    vims_run_finishing(&mut rig, 5);
    claimed_at_vims(&rig, 5, 2);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        report.foreign,
        vec![ForeignClaim {
            issue: 5.into(),
            title: "Issue 5".into(),
            state: "triage".into(),
        }]
    );
}

#[test]
fn a_vims_run_resumes_on_vims_with_the_projects_vims_switch_off() {
    let mut rig = Rig::new();
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    vims_run_finishing(&mut rig, 5);
    let run = super::a_host_project_s_resume::interrupted_with_its_resume_owed(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        create_targets(&rig),
        vec![Target::Host(HostKind::Vims)],
        "{run}: {report:?}"
    );
    assert!(rig.worker.inner.rooms().is_empty(), "{report:?}");
}

#[test]
fn a_ready_issue_is_claimed_on_the_fleet_while_a_vims_run_finishes() {
    let mut rig = Rig::new();
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    vims_run_finishing(&mut rig, 5);
    building(&rig, 5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
    assert!(
        create_targets(&rig)
            .iter()
            .all(|target| matches!(target, Target::Machine(_))),
        "{:?}",
        create_targets(&rig)
    );
}

#[test]
fn a_vims_run_shows_its_host_with_the_projects_vims_switch_off() {
    let mut rig = Rig::new();
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    let run = vims_run_finishing(&mut rig, 5);
    building(&rig, 5);
    rig.worker.inner.on_host_place(
        &run,
        HostPlace {
            workspace: "fac/5-1".into(),
            waits_on: None,
            rested: false,
            slotless: false,
            excused: Vec::new(),
            power: None,
            workspaces: Vec::new(),
        },
    );
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert_eq!(
        live.host.as_ref().map(|host| host.kind),
        Some(HostKind::Vims),
        "{live:?}"
    );
}

#[test]
fn a_fleet_run_of_a_project_on_vims_has_no_place_on_vims() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    let run = building(&rig, 5);
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert_eq!(live.host, None, "{live:?}");
}

#[test]
fn a_vims_run_s_order_comes_from_its_host_with_the_projects_vims_switch_off() {
    let mut rig = Rig::new();
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    rig.project.host = None;
    let carrying_on = building(&rig, 1);
    let gating = building(&rig, 2);
    rig.ledger
        .write(
            &gating,
            &Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let rested = building(&rig, 3);
    let both = building(&rig, 4);
    rig.ledger
        .write(
            &both,
            &Event::StepChanged {
                step: format!("gate-requested 1 1 {SHA} {SHA2} vims"),
            },
            &Cause::new(CauseStep::Gate, "test"),
        )
        .unwrap();
    rig.claimed_at = None;
    let fleet = building(&rig, 5);
    rig.ledger
        .write(
            &fleet,
            &Event::PrOpened {
                pr: 15,
                url: "https://github.com/rawphp/softfac/pull/15".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    for run in [&carrying_on, &gating, &rested, &both] {
        rig.project.finishing.insert(run.clone(), HostKind::Vims);
    }
    for run in [&rested, &both] {
        rig.worker.inner.on_host_place(
            run,
            HostPlace {
                workspace: "fac/5-1".into(),
                waits_on: None,
                rested: true,
                slotless: false,
                excused: Vec::new(),
                power: None,
                workspaces: Vec::new(),
            },
        );
    }
    let report = rig.pass();
    let order: Vec<RunId> = report.runs.iter().map(|(run, _)| run.clone()).collect();
    assert_eq!(
        order,
        [rested, gating, both, carrying_on, fleet],
        "{:?}",
        report.runs
    );
}

fn refused_place() -> HostPlace {
    HostPlace {
        workspace: "fac/5-1".into(),
        waits_on: Some("QUOTA_EXCEEDED: the quota is spent".into()),
        rested: false,
        slotless: true,
        excused: Vec::new(),
        power: None,
        workspaces: Vec::new(),
    }
}

fn triage_on_vims(rig: &mut Rig, issue: u64) -> RunId {
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    vims_run_finishing(rig, issue);
    let run = rig.run_in(issue, 1, State::Triage);
    rig.hub.issue(issue, &[State::Triage.label()]);
    rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
    rig.claimed_at = None;
    rig.worker.inner.on_host_place(&run, refused_place());
    run
}

#[test]
fn a_vims_run_whose_create_was_refused_holds_no_slot_with_the_projects_vims_switch_off() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = triage_on_vims(&mut rig, 5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
    assert_eq!(rig.book.runs_free(1), 1);
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(!live.holds_slot, "{live:?}");
}

#[test]
fn a_ready_issue_takes_the_slot_a_refused_vims_run_does_not_hold() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    triage_on_vims(&mut rig, 5);
    rig.hub.ready(6);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
}

#[test]
fn a_fleet_run_of_a_project_on_vims_holds_its_slot_whatever_vims_says_of_it() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = building(&rig, 5);
    rig.worker.inner.on_host_place(&run, refused_place());
    rig.pass();
    assert!(rig.worker.inner.grants().is_empty());
    assert_eq!(rig.book.runs_free(1), 0);
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert!(live.holds_slot, "{live:?}");
}

#[test]
fn three_passes_on_which_vims_could_not_be_reached_raise_idle_with_the_projects_vims_switch_off() {
    let mut rig = Rig::new();
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    vims_run_finishing(&mut rig, 5);
    building(&rig, 5);
    rig.host_online = Some(false);
    rig.pass();
    rig.pass();
    assert_eq!(rig.status().idle, None);
    rig.pass();
    let idle = rig.status().idle.expect("idle on the third pass");
    assert!(
        idle.contains("Vims has not answered for 3 passes"),
        "{idle}"
    );
}

#[test]
fn the_hosts_the_unfinished_runs_were_claimed_at_are_read_without_a_run_s_events() {
    let mut rig = Rig::new();
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    let on_vims = rig.run_in(5, 1, State::Building);
    let ended = rig.run_in(6, 1, State::Building);
    rig.ledger
        .write(
            &ended,
            &Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.claimed_at = None;
    let on_fleet = rig.run_in(7, 1, State::Building);
    let ids_and_claims = 3 + 3;
    let before = Store::run_rows_read();
    let hosts = run_hosts(&rig.store.lock().unwrap(), REPO).unwrap();
    assert_eq!(Store::run_rows_read() - before, ids_and_claims);
    assert_eq!(
        hosts,
        BTreeMap::from([(on_vims, Some(HostKind::Vims)), (on_fleet, None)])
    );
}

#[test]
fn a_run_claimed_again_keeps_the_host_of_its_first_claim_as_the_pass_reads_it() {
    let mut rig = Rig::new();
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    let run = rig.run_in(5, 1, State::Building);
    rig.ledger
        .write(
            &run,
            &Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    let hosts = run_hosts(&rig.store.lock().unwrap(), REPO).unwrap();
    let known = known_of(&rig.ledger, REPO).unwrap();
    let pass_reads = known
        .iter()
        .find(|known| known.info.id == run)
        .map(Known::host);
    assert_eq!(pass_reads, Some(Some(HostKind::Vims)));
    assert_eq!(hosts.get(&run).copied(), pass_reads);
}
