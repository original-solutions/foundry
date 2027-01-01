use super::*;

const RIVAL: &str = "rawphp";

fn held(runs: u32) -> Held {
    Held {
        runs,
        gates: 0,
        ..Held::default()
    }
}

fn on(login: &str, priority: Priority) -> ProjectFactory {
    ProjectFactory {
        on: true,
        logins: vec![login.into()],
        priority,
        ..Default::default()
    }
}

fn builder_holding(rig: &mut Rig, logins: &[&str]) {
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(
            builder_machine(),
            MachineHeld {
                logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .build();
}

fn waits(rig: &mut Rig, project: ProjectId, priority: Priority, runs: u32, name: &str) {
    rig.shared
        .project_factory
        .insert(project, on(RIVAL, priority));
    rig.book.seed(project, held(runs));
    let ticket = rig.book.ticket(project);
    rig.book.wait(ticket, 7, RIVAL, name);
}

fn rival_rig(x: &Rig) -> Rig {
    let mut y = Rig::new();
    y.project.id = other_project();
    y.shared
        .project_factory
        .insert(other_project(), on(LOGIN, Priority::Normal));
    y.book = x.book.clone();
    y
}

fn named(rig: &mut Rig, project: ProjectId, name: &str) {
    rig.shared.projects.push(foundry_proto::settings::Project {
        id: project,
        name: name.into(),
        repo: REPO.into(),
        login: None,
    });
}

fn status_pass(rig: &Rig, project: ProjectId) -> u64 {
    rig.store
        .lock()
        .unwrap()
        .statuses(project)
        .unwrap()
        .into_iter()
        .find(|(writer, _)| *writer == me())
        .map(|(_, status)| status.pass)
        .expect("a status")
}

fn granted(rig: &Rig, project: ProjectId) -> Option<u64> {
    rig.book.lock().granted.get(&project).copied()
}

#[test]
fn a_run_that_finishes_frees_a_slot_the_waiting_project_claims_and_the_finisher_does_not() {
    let mut x = Rig::new();
    let mut runs = Vec::new();
    for n in [3, 4, 5] {
        runs.push(x.run_in(n, 1, State::Building));
        x.hub.issue(n, &["factory:building"]);
    }
    x.hub.ready(9);
    x.shared
        .project_factory
        .insert(other_project(), on(LOGIN, Priority::Normal));
    let mut y = rival_rig(&x);
    named(&mut y, other_project(), "Y");
    y.hub.ready(5);
    x.pass();
    let report = y.pass();
    assert!(y.claimed_issues().is_empty(), "{report:?}");
    assert!(y.book.waiting_pass(other_project()).is_some());

    x.ledger
        .write(
            &runs[2],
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
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(x.claimed_issues().is_empty(), "{:?}", x.claimed_issues());
    assert_eq!(
        waiting_reason(&report, 9).as_deref(),
        Some("waiting behind Y")
    );
    assert_eq!(x.book.runs_free(3), 1, "the slot is still free for Y");

    let report = y.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(y.claimed_issues(), vec![5]);
    assert_eq!(x.book.runs_free(3), 0);
}

#[test]
fn a_claim_that_placement_refuses_stamps_no_grant_and_one_that_is_made_does() {
    let mut x = Rig::new();
    x.hub.ready(5);
    x.view = StoreView::builder().online(me()).build();
    x.pass();
    assert!(x.claimed_issues().is_empty());
    assert_eq!(
        granted(&x, project_id()),
        None,
        "a refused claim is no grant"
    );
    builder_holding(&mut x, &[LOGIN]);
    x.pass();
    assert_eq!(x.claimed_issues(), vec![5]);
    assert_eq!(granted(&x, project_id()), Some(1));
}

#[test]
fn a_claim_that_reuses_its_own_triage_slot_is_not_held_back_for_a_waiting_project() {
    let mut x = Rig::new();
    x.fleet_settings(|f| f.max_runs = 1);
    x.hub.ready(5);
    x.run_in(5, 1, State::Triage);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let reason = waiting_reason(&report, 5).unwrap_or_default();
    assert!(
        !reason.contains("waiting behind") && !reason.contains("kept for"),
        "{report:?}"
    );
}

#[test]
fn a_machine_kept_for_an_earlier_issue_does_not_hold_back_a_claim_that_reuses_its_own_slot() {
    let mut x = Rig::new();
    x.hub.ready(4);
    x.hub.ready(5);
    x.run_in(5, 1, State::Triage);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        waiting_reason(&report, 4).as_deref(),
        Some("waiting behind Y")
    );
    assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
}

#[test]
fn a_refusal_of_a_claim_that_reuses_its_own_slot_does_not_replace_the_reason_kept_for_later_issues()
{
    let mut x = Rig::new();
    for n in [4, 5, 6] {
        x.hub.ready(n);
    }
    x.run_in(5, 1, State::Triage);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    x.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 8))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into(), RIVAL.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .build();
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(x.claimed_issues().is_empty(), "{report:?}");
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
        "{report:?}"
    );
    for n in [4, 6] {
        assert_eq!(
            waiting_reason(&report, n).as_deref(),
            Some("waiting behind Y"),
            "{report:?}"
        );
    }
}

#[test]
fn a_refusal_of_a_claim_that_reuses_its_own_slot_that_comes_first_is_not_kept_for_later_issues() {
    let mut x = Rig::new();
    for n in [4, 5] {
        x.hub.ready(n);
    }
    x.run_in(4, 1, State::Triage);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    x.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 8))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into(), RIVAL.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .build();
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        waiting_reason(&report, 4).is_some_and(|r| r.contains("no machine")),
        "{report:?}"
    );
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some("waiting behind Y"),
        "{report:?}"
    );
}

#[test]
fn an_issue_kept_as_blocked_from_an_earlier_read_does_not_make_the_project_wait_for_a_slot() {
    let mut x = Rig::new();
    x.fleet_settings(|f| f.max_runs = 1);
    x.hub.ready(5);
    x.hub.issue(2, &[]);
    x.hub.edit(5, |issue| issue.linked = vec![2]);
    x.pass();
    assert!(x.claimed_issues().is_empty());
    assert_eq!(x.book.waiting_pass(project_id()), None);

    x.book.seed(other_project(), held(1));
    x.clock.advance(Duration::from_secs(30));
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
}

#[test]
fn an_issue_edited_since_its_blocked_read_counts_as_unblocked_when_no_slot_is_free() {
    let mut x = Rig::new();
    x.fleet_settings(|f| f.max_runs = 1);
    x.hub.ready(5);
    x.hub.issue(2, &[]);
    x.hub.edit(5, |issue| issue.linked = vec![2]);
    x.pass();
    x.hub
        .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
    x.book.seed(other_project(), held(1));
    x.clock.advance(SNAPSHOT_EVERY);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
}

#[test]
fn an_issue_whose_kept_verdict_has_lapsed_counts_as_unblocked_when_no_slot_is_free() {
    let mut x = Rig::new();
    x.fleet_settings(|f| f.max_runs = 1);
    x.hub.ready(5);
    x.hub.issue(2, &[]);
    x.hub.edit(5, |issue| issue.linked = vec![2]);
    x.pass();
    x.book.seed(other_project(), held(1));
    x.clock.advance(BLOCKERS_EVERY);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
}

#[test]
fn a_claim_that_reuses_its_own_slot_waits_behind_a_refusal_that_kept_no_machine() {
    let mut x = Rig::new();
    x.hub.ready(4);
    x.hub.ready(5);
    x.hub.issue(2, &[]);
    x.hub.edit(5, |issue| issue.linked = vec![2]);
    x.run_in(5, 1, State::Triage);
    x.view = StoreView::builder().online(me()).build();
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(x.claimed_issues().is_empty(), "{report:?}");
    let refused = waiting_reason(&report, 4).unwrap_or_default();
    assert!(refused.contains("no machine"), "{report:?}");
    assert_eq!(waiting_reason(&report, 5), Some(refused), "{report:?}");
}

#[test]
fn a_ready_issue_whose_claim_is_refused_or_fails_does_not_make_the_project_wait() {
    let mut refused = Rig::new();
    refused.hub.ready(5);
    refused.hub.lock().config = CONFIG.replace("[tom]", "[ann]");
    let ticket = refused.book.ticket(project_id());
    refused.book.wait(ticket, 1, LOGIN, "X");
    let report = refused.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(refused.claimed_issues().is_empty(), "{report:?}");
    assert_eq!(refused.book.waiting_pass(project_id()), None, "{report:?}");

    let mut fails = Rig::new();
    let older = fails.run_in(5, 1, State::Building);
    fails
        .ledger
        .write(
            &older,
            &Event::GateCheckout {
                attempt: 1,
                dir: "/gate".into(),
                sha: SHA.into(),
                base_sha: SHA.into(),
            },
            &Cause::new(CauseStep::Gate, "test"),
        )
        .unwrap();
    fails.hub.ready(5);
    let ticket = fails.book.ticket(project_id());
    fails.book.wait(ticket, 1, LOGIN, "X");
    let report = fails.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(fails.claimed_issues().is_empty(), "{report:?}");
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("is running")),
        "{report:?}"
    );
    assert_eq!(fails.book.waiting_pass(project_id()), None, "{report:?}");
}

#[test]
fn a_ready_issue_whose_claim_is_skipped_does_not_make_the_project_wait() {
    let mut x = Rig::new();
    x.hub.ready(5);
    x.hub
        .edit(5, |issue| issue.assignees = vec!["someone".into()]);
    let ticket = x.book.ticket(project_id());
    x.book.wait(ticket, 1, LOGIN, "X");
    let report = x.pass();
    assert!(x.claimed_issues().is_empty());
    assert!(
        waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
        "{report:?}"
    );
    assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
}

#[test]
fn the_pass_asks_again_before_each_claim_since_its_own_runs_grow() {
    let mut x = Rig::new();
    x.hub.ready(9);
    x.hub.ready(10);
    waits(&mut x, other_project(), Priority::Normal, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(x.claimed_issues(), vec![9]);
    assert_eq!(
        waiting_reason(&report, 10).as_deref(),
        Some("waiting behind Y")
    );
}

#[test]
fn a_waiting_project_is_named_by_its_name_and_its_mark_is_its_passs_number() {
    let mut x = Rig::new();
    for n in [3, 4] {
        x.run_in(n, 1, State::Building);
        x.hub.issue(n, &["factory:building"]);
    }
    x.hub.ready(9);
    named(&mut x, project_id(), "Xname");
    x.shared
        .project_factory
        .insert(other_project(), on(LOGIN, Priority::Normal));
    let mut y = rival_rig(&x);
    named(&mut y, other_project(), "Yname");
    y.fleet_settings(|f| f.max_runs = 0);
    y.hub.ready(5);

    y.pass();
    let first = y.book.waiting_pass(other_project());
    assert_eq!(first, Some(status_pass(&y, other_project())));
    y.pass();
    let second = y.book.waiting_pass(other_project());
    assert_eq!(second, Some(status_pass(&y, other_project())));
    assert!(second > first, "{first:?} {second:?}");

    let report = x.pass();
    assert_eq!(
        waiting_reason(&report, 9).as_deref(),
        Some("waiting behind Yname")
    );
    assert_eq!(
        x.book.waiting_pass(project_id()),
        Some(status_pass(&x, project_id()))
    );
    assert_eq!(x.book.lock().waiting[&project_id()].name, "Xname");
    let mut z = Rig::new();
    z.hub.ready(5);
    z.fleet_settings(|f| f.max_runs = 0);
    z.pass();
    assert_eq!(z.book.lock().waiting[&project_id()].name, REPO);
}

#[test]
fn a_machine_that_holds_only_the_claimers_login_is_free_to_it_whoever_waits() {
    let mut x = Rig::new();
    x.hub.ready(9);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN]);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(x.claimed_issues(), vec![9]);
}

#[test]
fn a_mark_that_stops_changing_holds_a_project_back_for_two_of_its_passes() {
    let mut x = Rig::new();
    x.hub.ready(9);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    for _ in 0..2 {
        let report = x.pass();
        assert_eq!(
            waiting_reason(&report, 9).as_deref(),
            Some("waiting behind Y")
        );
        assert!(x.claimed_issues().is_empty());
    }
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(x.claimed_issues(), vec![9], "the mark no longer holds it");
}

#[test]
fn a_mark_that_is_set_again_holds_a_project_back_again() {
    let mut x = Rig::new();
    x.hub.ready(9);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    x.pass();
    x.pass();
    let ticket = x.book.ticket(other_project());
    x.book.wait(ticket, 8, RIVAL, "Y");
    let report = x.pass();
    assert_eq!(
        waiting_reason(&report, 9).as_deref(),
        Some("waiting behind Y")
    );
    assert!(x.claimed_issues().is_empty());
}

#[test]
fn every_project_that_is_waited_behind_is_named() {
    let mut x = Rig::new();
    x.hub.ready(9);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    waits(
        &mut x,
        ProjectId(uuid::Uuid::from_u128(0x7003)),
        Priority::High,
        0,
        "Z",
    );
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    let report = x.pass();
    assert_eq!(
        waiting_reason(&report, 9).as_deref(),
        Some("waiting behind Y, Z")
    );
}

#[test]
fn a_machine_refused_for_another_reason_puts_the_kept_for_in_the_list() {
    let mut x = Rig::new();
    x.hub.ready(9);
    x.hub.ready(10);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    let second = MachineId(uuid::Uuid::from_u128(0x3));
    x.shared.machines.push(Machine {
        id: second,
        name: "second".into(),
        address: String::new(),
        key: Hex::default(),
    });
    x.shared.limits.insert(second, limits(1));
    let held_by = |logins: &[&str]| MachineHeld {
        logins: logins.iter().map(|l| (*l).to_owned()).collect(),
        skill: true,
        sandbox: Some(true),
        ..Default::default()
    };
    x.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(second)
        .sample(sample(builder_machine(), 0))
        .sample(sample(second, 1))
        .held(builder_machine(), held_by(&[LOGIN, RIVAL]))
        .held(second, held_by(&[LOGIN]))
        .build();
    let report = x.pass();
    let reason = "no machine can take it now: builder: kept for Y; second: sessions 1 at limit 1";
    assert_eq!(waiting_reason(&report, 9).as_deref(), Some(reason));
    assert_eq!(waiting_reason(&report, 10).as_deref(), Some(reason));
    assert!(x.claimed_issues().is_empty());
}

#[test]
fn a_project_with_a_ready_issue_left_for_a_slot_or_a_machine_is_waiting() {
    let mut slot = Rig::new();
    slot.fleet_settings(|f| f.max_runs = 1);
    slot.book.seed(other_project(), held(1));
    slot.hub.ready(5);
    slot.pass();
    assert!(slot.book.waiting_pass(project_id()).is_some());

    let mut machine = Rig::new();
    machine.view = StoreView::builder().online(me()).build();
    machine.hub.ready(5);
    machine.pass();
    assert!(machine.book.waiting_pass(project_id()).is_some());
}

#[test]
fn a_project_that_claims_all_it_has_is_not_waiting() {
    let mut x = Rig::new();
    x.hub.ready(5);
    let ticket = x.book.ticket(project_id());
    x.book.wait(ticket, 1, LOGIN, "X");
    x.pass();
    assert_eq!(x.claimed_issues(), vec![5]);
    assert_eq!(x.book.waiting_pass(project_id()), None);
}

#[test]
fn a_paused_project_and_a_paused_fleet_are_never_waiting() {
    for fleet in [false, true] {
        let mut x = Rig::new();
        x.hub.ready(5);
        if fleet {
            x.fleet_settings(|f| f.paused = true);
        } else {
            x.project_settings(|p| p.paused = true);
        }
        let ticket = x.book.ticket(project_id());
        x.book.wait(ticket, 1, LOGIN, "X");
        let report = x.pass();
        assert!(x.claimed_issues().is_empty());
        assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
        assert_eq!(x.book.waiting_pass(project_id()), None, "fleet {fleet}");
    }
}

#[test]
fn a_project_whose_ready_issues_are_all_blocked_is_never_waiting() {
    let mut x = Rig::new();
    x.hub.issue(4, &[]);
    x.hub.ready(5);
    x.hub.edit(5, |issue| issue.linked = vec![4]);
    let ticket = x.book.ticket(project_id());
    x.book.wait(ticket, 1, LOGIN, "X");
    x.pass();
    assert!(x.claimed_issues().is_empty());
    assert_eq!(x.book.waiting_pass(project_id()), None);
}

#[test]
fn a_postponed_issue_does_not_make_a_project_wait() {
    let mut x = Rig::new();
    x.hub.issue(5, &["factory:ready", "postponed"]);
    x.pass();
    assert_eq!(x.book.waiting_pass(project_id()), None);
}

#[test]
fn a_pass_that_does_not_hold_the_lease_stops_waiting() {
    for lease in [
        LeaseState::NoToken,
        LeaseState::HeldBy {
            machine: builder_machine(),
            generation: 4,
        },
    ] {
        let mut x = Rig::new();
        x.hub.ready(5);
        let ticket = x.book.ticket(project_id());
        x.book.wait(ticket, 1, LOGIN, "X");
        x.lease = lease;
        x.guard = Box::new(Lost);
        x.pass();
        assert_eq!(x.book.waiting_pass(project_id()), None);
    }
}

struct LostOnceWaiting {
    book: Arc<Book>,
}

impl Guard for LostOnceWaiting {
    fn check(&self) -> Result<u64, LeaseLost> {
        if self.book.waiting_pass(project_id()).is_some() {
            Err(LeaseLost {
                reason: "the test's guard lost the lease once the project waited".into(),
            })
        } else {
            Ok(1)
        }
    }
}

#[test]
fn a_pass_that_loses_the_lease_after_its_claims_left_an_issue_stops_waiting() {
    let mut x = Rig::new();
    x.fleet_settings(|f| f.max_runs = 0);
    x.hub.ready(5);
    let run = x.run_in(4, 1, State::Building);
    x.ledger
        .write(
            &run,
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
    x.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .workspace(workspace_record(
            builder_machine(),
            WorkspaceId(uuid::Uuid::from_u128(0x44)),
            "fac/4-1",
        ))
        .build();
    x.guard = Box::new(LostOnceWaiting {
        book: x.book.clone(),
    });
    let report = x.pass();
    assert!(report.lease_lost, "{report:?}");
    assert!(report.archived.is_empty(), "{report:?}");
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
}

#[test]
fn a_rival_pass_that_fails_does_not_age_a_waiting_mark() {
    let mut x = Rig::new();
    x.hub.ready(9);
    waits(&mut x, other_project(), Priority::High, 0, "Y");
    builder_holding(&mut x, &[LOGIN, RIVAL]);
    x.hub.fail("search(type: ISSUE", 2);
    for _ in 0..2 {
        let report = x.pass();
        assert!(report.failed.is_some(), "{report:?}");
    }
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        waiting_reason(&report, 9).as_deref(),
        Some("waiting behind Y"),
        "two failed passes are not two passes that saw the mark"
    );
}

#[test]
fn with_every_project_normal_and_nobody_waiting_a_claim_is_as_it_was() {
    let mut x = Rig::new();
    x.hub.ready(5);
    x.hub.ready(6);
    x.shared
        .project_factory
        .insert(other_project(), on(LOGIN, Priority::Normal));
    x.book.seed(other_project(), held(1));
    x.pass();
    assert_eq!(x.claimed_issues(), vec![5, 6]);
}
