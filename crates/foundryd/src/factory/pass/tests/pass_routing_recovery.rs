use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::messages::TIME_LIMIT;
use crate::wall::system_ms;

const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;

fn write(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn step(rig: &Rig, run: &RunId, text: &str) {
    write(rig, run, Event::StepChanged { step: text.into() });
}

fn said_of(report: &PassReport, run: &RunId) -> String {
    report
        .runs
        .iter()
        .find(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .unwrap_or_else(|| panic!("the pass says nothing of the run: {report:?}"))
}

fn events_of(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .map(|e| e.event.clone())
        .collect()
}

fn two_hours_ago(rig: &mut Rig, make: impl FnOnce(&mut Rig) -> RunId) -> RunId {
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    let run = make(rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    run
}

fn pending_round(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    write(
        rig,
        &run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: "fac/5-1".into(),
            items: vec!["a".into()],
            left: vec![],
            message: "fix it".into(),
        },
    );
    run
}

#[test]
fn a_feedback_round_that_is_stopped_by_hand_goes_stuck() {
    let mut rig = Rig::new();
    let run = pending_round(&mut rig);
    write(
        &rig,
        &run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_of(&report, &run), "stuck: stopped by hand");
    assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
}

#[test]
fn a_feedback_round_that_hangs_past_the_time_limit_goes_stuck_for_it() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, pending_round);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_of(&report, &run), format!("stuck: {TIME_LIMIT}"));
    assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
}

#[test]
fn a_run_whose_report_starts_the_gate_forwards_no_comment_in_the_same_pass() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    rig.hub
        .comment_as(5, "tom", "please also handle the empty case");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.contains("gate: "), "{said}");
    assert!(!said.contains("forward"), "{said}");
    let activity_reads = rig
        .hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
        .count();
    assert_eq!(activity_reads, 0, "{said}");
}

#[test]
fn a_fleet_gate_waiting_before_its_checkout_past_the_time_limit_goes_stuck_for_it() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, |rig| {
        let run = building_with_report(rig);
        write(
            rig,
            &run,
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
        );
        step(
            rig,
            &run,
            &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
        );
        run
    });
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_of(&report, &run), format!("stuck: {TIME_LIMIT}"));
    let events = events_of(&rig, &run);
    assert_eq!(
        events[events.len() - 3..],
        ["stuck", "state_changed", "finished"]
    );
}

fn a_checked_out_gate(rig: &Rig, run: &RunId, attempt: u32) {
    write(
        rig,
        run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    step(
        rig,
        run,
        &format!(
            "gate-requested {attempt} {attempt} {SHA} {SHA} {}",
            builder_machine()
        ),
    );
    step(
        rig,
        run,
        &format!(
            "gate-created {attempt} {}",
            WorkspaceId(uuid::Uuid::from_u128(0x6a0 + u128::from(attempt)))
        ),
    );
    write(
        rig,
        run,
        Event::GateCheckout {
            attempt,
            dir: format!("fac/5-1-g{attempt}"),
            sha: SHA.into(),
            base_sha: SHA.into(),
        },
    );
}

fn is_left_to_its_gate(rig: &mut Rig, run: &RunId) {
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, run);
    assert!(said.starts_with("gate: "), "{said}");
    assert!(!said.contains(TIME_LIMIT), "{said}");
    let events = events_of(rig, run);
    assert!(
        !events.iter().any(|e| e == "stuck" || e == "finished"),
        "{events:?}"
    );
}

#[test]
fn a_fleet_gate_past_its_checkout_past_the_time_limit_is_left_to_the_gate() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, |rig| {
        let run = building_with_report(rig);
        a_checked_out_gate(rig, &run, 1);
        run
    });
    is_left_to_its_gate(&mut rig, &run);
}

#[test]
fn a_fleet_gate_checked_out_after_a_send_back_past_the_time_limit_is_left_to_the_gate() {
    let mut rig = Rig::new();
    let run = two_hours_ago(&mut rig, |rig| {
        let run = building_with_report(rig);
        a_checked_out_gate(rig, &run, 1);
        write(
            rig,
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 1,
                duration_ms: 1000,
            },
        );
        step(rig, &run, "gate-failing 1 command");
        write(
            rig,
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        a_checked_out_gate(rig, &run, 2);
        run
    });
    is_left_to_its_gate(&mut rig, &run);
}

#[test]
fn a_building_run_whose_gate_is_in_flight_while_a_resume_has_it_forwards_no_comment() {
    let mut rig = Rig::new();
    let run = building_with_report(&mut rig);
    write(
        &rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    step(
        &rig,
        &run,
        &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
    );
    write(
        &rig,
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: Some(1),
            branch: Some("fac/5-1".into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    write(
        &rig,
        &run,
        Event::SessionLaunched {
            thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
            worktree: None,
            branch: Some("fac/5-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: None,
        },
    );
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Working).at(2))
        .build();
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    rig.hub
        .comment_as(5, "tom", "please also handle the empty case");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert_eq!(said, "build: Running");
    let activity_reads = rig
        .hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
        .count();
    assert_eq!(activity_reads, 0, "{said}");
}

fn finish(rig: &Rig, run: &RunId) {
    write(
        rig,
        run,
        Event::Finished {
            outcome: crate::factory::ledger::events::Outcome::PrOpen,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    );
}

fn seeded_with_a_run_and_a_gate_waiting(rig: &Rig) -> RunId {
    let run = rig.run_in(3, 1, State::Building);
    rig.book.seed(
        project_id(),
        Held {
            runs: 1,
            gates: 0,
            queued: vec![super::book::Waited {
                run: RunId::new(REPO, 4, 1).unwrap(),
                attempt: 1,
                kind: crate::factory::ledger::steps::QueuedKind::Gate,
                ms: 1,
                login: LOGIN.into(),
                provider: foundry_proto::factory::Provider::Claude,
            }],
            ..Held::default()
        },
    );
    assert_eq!(rig.book.runs_free(3), 2);
    assert_eq!(rig.book.queued().len(), 1);
    run
}

#[test]
fn a_pass_without_the_lease_token_clears_what_the_book_was_seeded_with() {
    let mut rig = Rig::new();
    let run = seeded_with_a_run_and_a_gate_waiting(&rig);
    finish(&rig, &run);
    rig.lease = LeaseState::NoToken;
    rig.pass();
    assert_eq!(rig.book.runs_free(3), 3);
    assert!(rig.book.queued().is_empty(), "{:?}", rig.book.queued());
}

#[test]
fn a_pass_whose_guard_fails_clears_what_the_book_was_seeded_with() {
    let mut rig = Rig::new();
    let run = seeded_with_a_run_and_a_gate_waiting(&rig);
    finish(&rig, &run);
    rig.guard = Box::new(Lost);
    rig.pass();
    assert_eq!(rig.book.runs_free(3), 3);
    assert!(rig.book.queued().is_empty(), "{:?}", rig.book.queued());
}

fn mover() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn place_on_host(slotless: bool) -> crate::factory::worker::HostPlace {
    crate::factory::worker::HostPlace {
        workspace: "fac/5-1".into(),
        waits_on: None,
        rested: false,
        slotless,
        excused: Vec::new(),
        power: None,
        workspaces: Vec::new(),
    }
}

#[test]
fn a_slotless_triage_run_is_not_a_slot_freed_for_its_issue_s_claim() {
    let mut rig = Rig::new();
    super::overflow::overflowing(&mut rig);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    rig.fleet_settings(|f| f.max_runs = 1);
    let holder = rig.run_in(6, 1, State::Building);
    rig.hub.issue(6, &["factory:building"]);
    rig.hub.edit(6, |i| i.assignees = vec![LOGIN.into()]);
    rig.worker
        .inner
        .on_host_place(&holder, place_on_host(false));
    let slotless = rig.run_in(5, 1, State::Triage);
    rig.hub.ready(5);
    rig.worker
        .inner
        .on_host_place(&slotless, place_on_host(true));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        rig.hub
            .writes()
            .iter()
            .all(|w| !w.contains("foundry:claim")),
        "{:?}",
        rig.hub.writes()
    );
    assert_eq!(
        waiting_reason(&report, 5).as_deref(),
        Some(super::super::NO_SLOT),
        "{report:?}"
    );
}

#[test]
fn an_unconfirmed_run_in_stuck_is_finished() {
    let mut rig = Rig::new();
    rig.hub.issue(5, &["factory:stuck"]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    for event in [
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        Event::Stuck {
            reason: "it could not go on".into(),
            branch: None,
            commits_ahead: None,
        },
        Event::StateChanged {
            from: State::Triage,
            to: State::Stuck,
        },
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    assert_finished_stuck_unwritten(&mut rig, &run, "it could not go on", false);
}

fn assert_finished_stuck_unwritten(rig: &mut Rig, run: &RunId, reason: &str, retryable: bool) {
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let events = rig.ledger.read(run).unwrap();
    let finished = events
        .iter()
        .find(|e| e.event == "finished")
        .unwrap_or_else(|| panic!("{:?} {report:?}", events_of(rig, run)));
    assert_eq!(finished.data["outcome"], "stuck");
    assert!(
        rig.hub.writes().iter().all(|w| !w.contains("issues/5")),
        "{:?}",
        rig.hub.writes()
    );
    assert!(
        rig.hub.lock().issues[&5]
            .labels
            .iter()
            .any(|l| l == "factory:stuck")
    );
    rig.pass();
    let status = rig.status();
    assert!(status.runs.iter().all(|r| &r.run != run), "{status:?}");
    let held = status
        .held_up
        .iter()
        .find(|h| &h.run == run)
        .unwrap_or_else(|| panic!("{:?}", status.held_up));
    let stuck_ms = rig
        .store
        .lock()
        .unwrap()
        .run_events(run)
        .unwrap()
        .iter()
        .rev()
        .find(|e| e.event == "stuck")
        .map(|e| e.ms);
    assert_eq!(held.kind, HeldUpKind::Stuck, "{held:?}");
    assert_eq!(held.reason, reason, "{held:?}");
    assert_eq!(held.retryable, retryable, "{held:?}");
    assert!(held.held_since.is_some(), "{held:?}");
    assert_eq!(held.held_since, stuck_ms, "{held:?}");
    assert_eq!(held.title.as_deref(), Some("Issue 5"), "{held:?}");
}

fn unconfirmed_in_triage(rig: &Rig) -> RunId {
    rig.hub.issue(5, &["factory:stuck"]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    for event in [
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
    ] {
        write(rig, &run, event);
    }
    run
}

#[test]
fn an_unconfirmed_run_with_a_stuck_line_in_triage_is_finished() {
    let mut rig = Rig::new();
    let run = unconfirmed_in_triage(&rig);
    write(
        &rig,
        &run,
        Event::Stuck {
            reason: "it could not go on".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    assert_finished_stuck_unwritten(&mut rig, &run, "it could not go on", false);
}

#[test]
fn an_unconfirmed_run_whose_stuck_path_began_in_triage_is_finished() {
    let mut rig = Rig::new();
    let run = unconfirmed_in_triage(&rig);
    step(
        &rig,
        &run,
        r#"stuck-stop {"code":"label-removed","stop":{"reason":"a person moved it"}}"#,
    );
    assert_finished_stuck_unwritten(&mut rig, &run, "a person moved it", true);
}

#[test]
fn a_feedback_round_whose_stop_by_hand_already_went_stuck_is_carried_out() {
    let mut rig = Rig::new();
    let run = pending_round(&mut rig);
    for event in [
        Event::StopRequested {
            by: "operator".into(),
        },
        Event::Stuck {
            reason: "stopped by hand".into(),
            branch: None,
            commits_ahead: None,
        },
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
    ] {
        write(&rig, &run, event);
    }
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_of(&report, &run), "stuck: stopped by hand");
    assert_eq!(events_of(&rig, &run).last().unwrap(), "finished");
}

#[test]
fn a_run_whose_report_queues_its_gate_for_a_slot_forwards_no_comment_while_it_waits() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_gates = 1);
    let fleet = rig.book.ticket(other_project());
    assert!(rig.book.begin(
        fleet,
        Held {
            gates: 1,
            ..Held::default()
        }
    ));
    let run = building_with_report(&mut rig);
    rig.finishes_with_pull_12();
    rig.hub
        .comment_as(5, "tom", "please also handle the empty case");
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(said.contains("gate: Queued"), "{said}");
    let activity_reads = rig
        .hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
        .count();
    assert_eq!(activity_reads, 0, "{said}");
}

fn book_refreshed_by(rig: &mut Rig, lose: impl FnOnce(&mut Rig)) {
    let kept = rig.run_in(3, 1, State::Building);
    let ended = rig.run_in(4, 1, State::Building);
    rig.book.seed(
        project_id(),
        Held {
            runs: 2,
            ..Held::default()
        },
    );
    assert_eq!(rig.book.runs_free(3), 1);
    finish(rig, &ended);
    lose(rig);
    rig.pass();
    assert_eq!(rig.book.runs_free(3), 2, "{kept:?} still holds its slot");
}

#[test]
fn a_pass_without_the_lease_token_keeps_the_slot_of_a_run_still_live() {
    book_refreshed_by(&mut Rig::new(), |rig| rig.lease = LeaseState::NoToken);
}

#[test]
fn a_pass_whose_guard_fails_keeps_the_slot_of_a_run_still_live() {
    book_refreshed_by(&mut Rig::new(), |rig| rig.guard = Box::new(Lost));
}

fn gate_slot_free_after(rig: &mut Rig, gate_ends: bool, lose: impl FnOnce(&mut Rig)) -> bool {
    let run = rig.run_in(3, 1, State::Building);
    step(
        rig,
        &run,
        &format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
    );
    rig.book.seed(
        project_id(),
        Held {
            runs: 1,
            gates: 1,
            ..Held::default()
        },
    );
    if gate_ends {
        finish(rig, &run);
    }
    lose(rig);
    rig.pass();
    let other = rig.book.ticket(other_project());
    rig.book.take_gate(other, 1, None)
}

#[test]
fn a_pass_without_the_lease_token_frees_the_gate_slot_of_a_run_that_finished() {
    assert!(gate_slot_free_after(&mut Rig::new(), true, |rig| {
        rig.lease = LeaseState::NoToken;
    }));
}

#[test]
fn a_pass_whose_guard_fails_frees_the_gate_slot_of_a_run_that_finished() {
    assert!(gate_slot_free_after(&mut Rig::new(), true, |rig| {
        rig.guard = Box::new(Lost);
    }));
}

#[test]
fn a_pass_without_the_lease_token_keeps_the_gate_slot_of_a_gate_in_flight() {
    assert!(!gate_slot_free_after(&mut Rig::new(), false, |rig| {
        rig.lease = LeaseState::NoToken;
    }));
}

#[test]
fn a_pass_whose_guard_fails_keeps_the_gate_slot_of_a_gate_in_flight() {
    assert!(!gate_slot_free_after(&mut Rig::new(), false, |rig| {
        rig.guard = Box::new(Lost);
    }));
}

#[test]
fn a_pass_without_the_lease_token_frees_the_slot_of_a_run_its_host_refused() {
    let mut rig = Rig::new();
    rig.project.host = Some(HostKind::Vims);
    rig.host_online = Some(true);
    rig.claimed_at = Some(Target::Host(HostKind::Vims));
    let run = rig.run_in(3, 1, State::Building);
    rig.worker.inner.on_host_place(&run, place_on_host(true));
    rig.book.seed(
        project_id(),
        Held {
            runs: 1,
            ..Held::default()
        },
    );
    rig.lease = LeaseState::NoToken;
    rig.pass();
    assert_eq!(rig.book.runs_free(3), 3);
}

#[test]
fn a_live_run_whose_claim_moved_shows_the_machine_it_moved_to() {
    let mut rig = Rig::new();
    let run = rig.run_in(5, 1, State::Building);
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    step(&rig, &run, &format!("claim-moved {}", mover()));
    rig.pass();
    let status = rig.status();
    let live = status
        .runs
        .iter()
        .find(|r| r.run == run)
        .expect("a live run");
    assert_eq!(live.machine, mover(), "{live:?}");
}
