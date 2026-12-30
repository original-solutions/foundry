use super::book::Queueing;
use super::overflow::targets;
use super::*;
use crate::factory::placing::{GateRoom, GateWait, Need, Refused};

const NONE_LEFT: &str =
    "no allowed machine is left in the fleet: choose one in Settings → Projects";

fn mini() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x4))
}

fn studio() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x5))
}

fn holding() -> MachineHeld {
    MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        sandbox: Some(true),
        ..Default::default()
    }
}

fn add(rig: &mut Rig, id: MachineId, name: &str) {
    rig.shared.machines.push(Machine {
        id,
        name: name.into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(id, limits(8));
}

fn both_free() -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(mini())
        .sample(sample(builder_machine(), 0))
        .sample(sample(mini(), 3))
        .held(builder_machine(), holding())
        .held(mini(), holding())
        .build()
}

fn only_on(machines: &[MachineId]) -> Rig {
    let mut rig = Rig::new();
    add(&mut rig, mini(), "mini");
    rig.view = both_free();
    rig.project_settings(|f| f.machines = machines.iter().copied().collect());
    rig
}

fn waits_unclaimed(rig: &mut Rig) -> String {
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(report.claimed.is_empty(), "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(rig).is_empty(), "{report:?}");
    waiting_reason(&report, 5).unwrap_or_else(|| panic!("the issue waits: {report:?}"))
}

fn said_of(report: &PassReport, run: &RunId) -> String {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn a_claim_goes_to_the_allowed_machine_though_another_ranks_first() {
    let mut any = only_on(&[]);
    any.hub.ready(5);
    any.pass();
    assert_eq!(targets(&any), vec![Target::Machine(builder_machine())]);

    let mut rig = only_on(&[mini()]);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.claimed.len(), 1, "{report:?}");
    assert_eq!(targets(&rig), vec![Target::Machine(mini())]);
}

#[test]
fn a_paused_allowed_machine_leaves_the_issue_unclaimed_while_the_other_is_free() {
    let mut rig = only_on(&[mini()]);
    rig.shared.paused.insert(mini());
    assert_eq!(
        waits_unclaimed(&mut rig),
        "waiting for an allowed machine: mini: paused"
    );
}

#[test]
fn the_card_names_each_allowed_machine_and_why_it_cannot_take_the_issue() {
    let mut rig = only_on(&[mini(), studio()]);
    add(&mut rig, studio(), "studio");
    rig.shared.paused.insert(mini());
    assert_eq!(
        waits_unclaimed(&mut rig),
        "waiting for an allowed machine: mini: paused; studio: offline"
    );
}

#[test]
fn a_project_whose_allowed_machines_all_left_the_fleet_waits_and_says_so() {
    let mut rig = only_on(&[studio()]);
    assert_eq!(waits_unclaimed(&mut rig), NONE_LEFT);
}

#[test]
fn an_allowed_machine_that_left_the_fleet_is_not_chosen_though_it_still_reports() {
    let mut rig = only_on(&[mini()]);
    rig.shared.machines.retain(|machine| machine.id != mini());
    assert_eq!(waits_unclaimed(&mut rig), NONE_LEFT);
}

#[test]
fn another_project_is_claimed_while_a_higher_one_waits_for_its_allowed_machine() {
    let mut x = only_on(&[mini()]);
    x.shared.paused.insert(mini());
    x.project_settings(|f| f.priority = Priority::High);
    x.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    let mut y = Rig::new();
    y.project.id = other_project();
    y.shared = x.shared.clone();
    y.view = both_free();
    y.book = x.book.clone();
    x.book.seed(other_project(), Held::default());
    assert_eq!(
        waits_unclaimed(&mut x),
        "waiting for an allowed machine: mini: paused"
    );
    y.hub.ready(5);
    let report = y.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(report.claimed.len(), 1, "{report:?}");
    assert_eq!(targets(&y), vec![Target::Machine(builder_machine())]);
}

#[test]
fn a_resume_goes_only_to_the_allowed_machine_and_waits_while_it_is_paused() {
    let mut rig = Rig::new();
    add(&mut rig, mini(), "mini");
    let run = super::a_host_project_s_resume::interrupted_with_its_resume_owed(&mut rig);
    rig.project_settings(|f| f.machines = [mini()].into());
    rig.view = both_free();
    rig.shared.paused.insert(mini());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(targets(&rig).is_empty(), "{said}");
    assert!(
        said.contains("the resume waits for a machine: mini: paused"),
        "{said}"
    );
    rig.shared.paused.clear();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        targets(&rig),
        vec![Target::Machine(mini())],
        "{}",
        said_of(&report, &run)
    );
}

#[test]
fn a_retry_of_a_stuck_issue_is_claimed_on_the_allowed_machine() {
    let mut rig = only_on(&[mini()]);
    rig.run_in(5, 1, State::Stuck);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        report.claimed,
        vec![RunId::new(REPO, 5, 2).unwrap()],
        "{report:?}"
    );
    assert_eq!(targets(&rig), vec![Target::Machine(mini())]);
}

#[test]
fn a_run_already_building_stays_where_it_is_when_the_list_leaves_its_machine_out() {
    let mut rig = Rig::new();
    add(&mut rig, mini(), "mini");
    let run = super::following_a_building_run::building_with_report(&mut rig);
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.ledger
        .write(
            &run,
            &Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: Some(workspace.to_string()),
                branch: Some("fac/5-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Issue 5".into()),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(mini())
        .sample(sample(builder_machine(), 1))
        .sample(sample(mini(), 0))
        .held(builder_machine(), holding())
        .held(mini(), holding())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Working).at(2))
        .build();
    rig.project_settings(|f| f.machines = [mini()].into());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(targets(&rig).is_empty(), "{report:?}");
    assert!(
        !rig.worker
            .inner
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Archive { .. })),
        "{report:?}"
    );
    assert!(!said_of(&report, &run).contains("Stuck"), "{report:?}");
    assert_eq!(rig.hub.labels(5), vec!["factory:building".to_owned()]);
    assert!(report.runs.iter().any(|(r, _)| *r == run), "{report:?}");
}

fn fleet_of_two(machines: &[MachineId]) -> SharedSettings {
    only_on(machines).shared
}

fn place(
    book: &Book,
    project: ProjectId,
    settings: &SharedSettings,
    issue: u64,
) -> Result<MachineId, Refused> {
    let ticket = book.ticket(project);
    assert!(book.begin(ticket, Held::default()));
    let run = RunId::new(REPO, issue, 1).unwrap();
    let room = Queueing {
        book,
        ticket,
        pass: 1,
    };
    let placed = room.place(
        &both_free(),
        settings,
        placing::For::project(LOGIN, settings, project),
        Need::Gate,
        &run,
        "fac/gate",
    );
    if placed.is_err() {
        room.wait(GateWait {
            run: &run,
            attempt: 1,
            need: Need::Gate,
            room: true,
            login: LOGIN,
            since: None,
            now: issue,
            provider: foundry_proto::factory::Provider::Claude,
            floor: crate::factory::placing::Floor::Any,
        });
    }
    placed
}

#[test]
fn a_waiting_gate_keeps_no_machine_its_project_does_not_allow() {
    let mut settings = fleet_of_two(&[mini()]);
    settings.limits.get_mut(&mini()).unwrap().max_load_per_core = 0.0;
    settings
        .project_factory
        .insert(other_project(), ProjectFactory::default());
    let book = Book::default();
    assert!(place(&book, project_id(), &settings, 5).is_err());
    assert_eq!(
        place(&book, other_project(), &settings, 7),
        Ok(builder_machine())
    );
}

mod a_wait_for_an_allowed_machine {
    use super::super::a_claim_placed_away_from_its_archived_workspace::steps_of;
    use super::super::a_host_project_s_resume::interrupted_with_its_resume_owed;
    use super::super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
        pass_reviewed, reviewed_pr_open,
    };
    use super::super::which_step_acts::interrupted_with_its_resume_owed as reported_and_interrupted;
    use super::*;
    use crate::wall::system_ms;

    const HUNDRED_HOURS_MS: u64 = 100 * 60 * 60 * 1000;

    fn a_limit_of(rig: &Rig, minutes: u64, head: &str) {
        let mut hub = rig.hub.lock();
        hub.config = CONFIG.replace("minutes: 90", &format!("minutes: {minutes}"));
        hub.head = head.into();
    }

    fn a_resume_owed_since_a_hundred_hours(rig: &mut Rig) -> RunId {
        a_limit_of(rig, 1_000_000, SHA);
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(|| system_ms() - HUNDRED_HOURS_MS));
        interrupted_with_its_resume_owed(rig)
    }

    fn the_hundred_hours_pass(rig: &mut Rig) {
        rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
        a_limit_of(rig, 90, SHA2);
    }

    #[test]
    fn a_resume_waiting_longer_than_the_time_limit_is_still_placed() {
        let mut rig = Rig::new();
        add(&mut rig, mini(), "mini");
        let run = a_resume_owed_since_a_hundred_hours(&mut rig);
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.view = both_free();
        rig.shared.paused.insert(mini());
        let waiting = "the resume waits for a machine: mini: paused";
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), waiting);
        the_hundred_hours_pass(&mut rig);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(said_of(&report, &run), waiting);
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].limits_minutes, Some(90));
        assert!(runs[0].minutes_used < 60, "{}", runs[0].minutes_used);
        rig.shared.paused.clear();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            targets(&rig),
            vec![Target::Machine(mini())],
            "{}",
            said_of(&report, &run)
        );
    }

    #[test]
    fn a_resume_waiting_with_no_list_still_uses_up_the_time_limit() {
        let mut rig = Rig::new();
        let run = a_resume_owed_since_a_hundred_hours(&mut rig);
        rig.shared.paused.insert(builder_machine());
        let first = rig.pass();
        assert!(
            said_of(&first, &run).starts_with("the resume waits for a machine: "),
            "{first:?}"
        );
        the_hundred_hours_pass(&mut rig);
        let report = rig.pass();
        assert!(said_of(&report, &run).starts_with("stuck: "), "{report:?}");
    }

    const NO_SLOT: &str = "the resume waits for a run slot: no run slot is free";

    fn waiting_on_mini(rig: &mut Rig) -> RunId {
        add(rig, mini(), "mini");
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = a_resume_owed_since_a_hundred_hours(rig);
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.view = both_free();
        rig.shared.paused.insert(mini());
        assert_eq!(
            said_after_a_pass(rig, &run),
            "the resume waits for a machine: mini: paused"
        );
        run
    }

    fn said_after_a_pass(rig: &mut Rig, run: &RunId) -> String {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        said_of(&report, run)
    }

    fn holds_a_slot(rig: &Rig) -> bool {
        let runs = rig.status().runs;
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(rig.book.runs_free(1) == 0, runs[0].holds_slot);
        runs[0].holds_slot
    }

    fn times_over(rig: &Rig, run: &RunId) -> usize {
        steps_of(rig, run)
            .iter()
            .filter(|step| *step == "machine-wait-over")
            .count()
    }

    #[test]
    fn a_list_cleared_while_a_resume_waits_brings_the_time_limit_back() {
        let mut rig = Rig::new();
        let run = waiting_on_mini(&mut rig);
        rig.project_settings(|f| f.machines.clear());
        rig.shared.paused.insert(builder_machine());
        for _ in 0..2 {
            let said = said_after_a_pass(&mut rig, &run);
            assert!(
                said.starts_with("the resume waits for a machine: "),
                "{said}"
            );
            assert_eq!(times_over(&rig, &run), 1);
        }
        assert!(holds_a_slot(&rig));
        the_hundred_hours_pass(&mut rig);
        let said = said_after_a_pass(&mut rig, &run);
        assert!(said.starts_with("stuck: "), "{said}");
    }

    #[test]
    fn a_resume_waiting_for_its_allowed_machine_leaves_its_run_slot_to_another_project() {
        let mut x = Rig::new();
        let run = waiting_on_mini(&mut x);
        assert!(!holds_a_slot(&x));
        x.shared.project_factory.insert(
            other_project(),
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
        let mut y = Rig::new();
        y.project.id = other_project();
        y.shared = x.shared.clone();
        y.view = both_free();
        y.book = x.book.clone();
        x.book.seed(other_project(), Held::default());
        y.hub.ready(5);
        let report = y.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(report.claimed.len(), 1, "{report:?}");

        x.shared.paused.clear();
        for _ in 0..2 {
            assert_eq!(said_after_a_pass(&mut x, &run), NO_SLOT);
            assert!(targets(&x).is_empty());
        }
        x.book.seed(other_project(), Held::default());
        let said = said_after_a_pass(&mut x, &run);
        assert_eq!(targets(&x), vec![Target::Machine(mini())], "{said}");
        assert!(holds_a_slot(&x));
    }

    #[test]
    fn a_resume_refused_again_gives_back_the_slot_it_took() {
        let mut rig = Rig::new();
        let run = waiting_on_mini(&mut rig);
        for _ in 0..2 {
            assert_eq!(
                said_after_a_pass(&mut rig, &run),
                "the resume waits for a machine: mini: paused"
            );
            assert!(!holds_a_slot(&rig));
        }
        assert_eq!(times_over(&rig, &run), 0);
    }

    #[test]
    fn a_resume_refused_again_leaves_the_last_slot_to_a_round_due_in_the_same_pass() {
        let mut rig = Rig::new();
        let run = waiting_on_mini(&mut rig);
        let reviewed = reviewed_pr_open(&mut rig, 8);
        let report = pass_reviewed(&mut rig);
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            said_of(&report, &run),
            "the resume waits for a machine: mini: paused"
        );
        assert_eq!(
            said_of(&report, &reviewed),
            "feedback: Waiting { reason: \"mini: paused\" }"
        );
        let order: Vec<&RunId> = report.runs.iter().map(|(run, _)| run).collect();
        assert_eq!(order, vec![&run, &reviewed]);
    }

    #[test]
    fn a_round_waiting_for_its_allowed_machine_takes_a_run_slot_when_the_machine_is_back() {
        let mut rig = Rig::new();
        add(&mut rig, mini(), "mini");
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.view = both_free();
        let run = reviewed_pr_open(&mut rig, 8);
        let said = |rig: &mut Rig| {
            let report = pass_reviewed(rig);
            assert_eq!(report.failed, None, "{report:?}");
            said_of(&report, &run)
        };
        let decided = said(&mut rig);
        assert!(decided.starts_with("feedback: Decided"), "{decided}");
        let prepares = said(&mut rig);
        assert!(prepares.starts_with("feedback: Preparing"), "{prepares}");
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), holding())
            .unreachable(mini(), crate::factory::runs::progress::UNREACHABLE_FOR)
            .build();
        let waits = said(&mut rig);
        assert!(waits.starts_with("feedback: Waiting"), "{waits}");
        assert!(steps_of(&rig, &run).contains(&"machine-waiting".to_owned()));
        assert!(!holds_a_slot(&rig));
        for _ in 0..2 {
            let waits = said(&mut rig);
            assert!(waits.contains("feedback: Waiting"), "{waits}");
            assert_eq!(times_over(&rig, &run), 0, "{waits}");
            assert!(!holds_a_slot(&rig));
        }

        let placed = format!("feedback-machine 1 {}", mini());
        let times_placed = |rig: &Rig| {
            steps_of(rig, &run)
                .iter()
                .filter(|step| step.starts_with(&placed))
                .count()
        };
        assert_eq!(times_placed(&rig), 1);
        let other = |runs| Held {
            runs,
            ..Held::default()
        };
        rig.view = both_free();
        rig.book.seed(other_project(), other(1));
        let refused = said(&mut rig);
        assert!(refused.contains("no run slot is free"), "{refused}");
        assert_eq!(times_placed(&rig), 1);
        rig.book.seed(other_project(), other(0));
        let goes_on = said(&mut rig);
        assert_eq!(times_placed(&rig), 2, "{goes_on}");
        assert!(holds_a_slot(&rig));
    }

    fn a_claim_on_the_builder_cut_off(rig: &mut Rig) -> RunId {
        add(rig, mini(), "mini");
        rig.fleet_settings(|f| f.max_runs = 1);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.claimed.len(), 1, "{report:?}");
        assert_eq!(targets(rig), vec![Target::Machine(builder_machine())]);
        let run = report.claimed[0].clone();
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.shared.paused.insert(mini());
        rig.view = StoreView::builder()
            .online(me())
            .online(mini())
            .sample(sample(mini(), 0))
            .held(mini(), holding())
            .unreachable(
                builder_machine(),
                crate::factory::runs::progress::UNREACHABLE_FOR,
            )
            .build();
        assert_eq!(
            said_after_a_pass(rig, &run),
            "the resume waits for a machine: mini: paused"
        );
        assert!(!holds_a_slot(rig));
        rig.view = both_free();
        run
    }

    #[test]
    fn a_claim_whose_own_machine_comes_back_takes_a_slot_again_and_stops_waiting() {
        let mut rig = Rig::new();
        let run = a_claim_on_the_builder_cut_off(&mut rig);
        let said = said_after_a_pass(&mut rig, &run);
        assert!(!said.starts_with("the resume waits"), "{said}");
        assert_eq!(times_over(&rig, &run), 1, "{said}");
        assert!(holds_a_slot(&rig));
    }

    #[test]
    fn a_claim_whose_own_machine_comes_back_waits_while_the_slots_are_taken() {
        let mut rig = Rig::new();
        let run = a_claim_on_the_builder_cut_off(&mut rig);
        rig.book.seed(
            other_project(),
            Held {
                runs: 1,
                ..Held::default()
            },
        );
        assert_eq!(said_after_a_pass(&mut rig, &run), NO_SLOT);
        assert_eq!(times_over(&rig, &run), 0);
    }

    fn other_project_holds(rig: &Rig, runs: u32) {
        rig.book.seed(
            other_project(),
            Held {
                runs,
                ..Held::default()
            },
        );
    }

    fn the_builder_is_back_with_the_old_workspace(online: bool) -> StoreView {
        let view = StoreView::builder()
            .online(me())
            .online(mini())
            .sample(sample(builder_machine(), 0))
            .sample(sample(mini(), 3))
            .held(builder_machine(), holding())
            .held(mini(), holding())
            .workspace(workspace_record(
                builder_machine(),
                WorkspaceId(uuid::Uuid::from_u128(0x55)),
                "fac/5-1",
            ));
        if online {
            view.online(builder_machine()).build()
        } else {
            view.build()
        }
    }

    #[test]
    fn a_resume_that_archives_its_old_workspace_again_no_longer_waits_for_a_machine() {
        for (online, step) in [
            (true, "resume: Archiving"),
            (false, "resume: Waiting(Archive)"),
        ] {
            let mut rig = Rig::new();
            let run = waiting_on_mini(&mut rig);
            rig.view = the_builder_is_back_with_the_old_workspace(online);
            other_project_holds(&rig, 1);
            assert_eq!(said_after_a_pass(&mut rig, &run), NO_SLOT, "{step}");
            assert_eq!(times_over(&rig, &run), 0, "{step}");
            other_project_holds(&rig, 0);
            for _ in 0..2 {
                let said = said_after_a_pass(&mut rig, &run);
                assert!(said.starts_with(step), "{said}");
                assert_eq!(times_over(&rig, &run), 1, "{step}");
                assert!(holds_a_slot(&rig), "{step}");
            }
            rig.view = both_free();
            assert_eq!(
                said_after_a_pass(&mut rig, &run),
                "the resume waits for a machine: mini: paused"
            );
            assert!(!holds_a_slot(&rig), "{step}");
        }
    }

    #[test]
    fn an_issue_claimed_again_after_its_claim_waited_for_a_machine_needs_a_run_slot() {
        let mut rig = Rig::new();
        let first = a_claim_on_the_builder_cut_off(&mut rig);
        rig.shared.paused.clear();
        rig.hub.ready(5);
        other_project_holds(&rig, 1);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert!(report.claimed.is_empty(), "{report:?}");
        assert_eq!(rig.book.runs_free(1), 0);
        let held = |rig: &Rig| -> Vec<RunId> {
            rig.status()
                .runs
                .into_iter()
                .filter(|run| run.holds_slot)
                .map(|run| run.run)
                .collect()
        };
        assert_eq!(held(&rig), Vec::<RunId>::new(), "{first:?}: {report:?}");
        other_project_holds(&rig, 0);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(held(&rig).len(), 1, "{report:?}");
        assert_eq!(rig.book.runs_free(1), 0);
    }

    #[test]
    fn a_resume_whose_pull_request_is_reported_waits_for_its_machine_and_no_run_slot() {
        let mut rig = Rig::new();
        add(&mut rig, mini(), "mini");
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = reported_and_interrupted(&mut rig, true);
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.view = both_free();
        rig.shared.paused.insert(mini());
        assert_eq!(
            said_after_a_pass(&mut rig, &run),
            "the resume waits for a machine: mini: paused"
        );
        rig.shared.paused.clear();
        other_project_holds(&rig, 1);
        let before = targets(&rig).len();
        let said = said_after_a_pass(&mut rig, &run);
        assert_eq!(targets(&rig)[before..], [Target::Machine(mini())], "{said}");
    }

    #[test]
    fn a_resume_whose_pull_request_is_reported_archives_its_old_workspace_with_no_run_slot() {
        let mut rig = Rig::new();
        add(&mut rig, mini(), "mini");
        rig.fleet_settings(|f| f.max_runs = 1);
        let run = reported_and_interrupted(&mut rig, true);
        rig.project_settings(|f| f.machines = [mini()].into());
        rig.view = both_free();
        rig.shared.paused.insert(mini());
        assert_eq!(
            said_after_a_pass(&mut rig, &run),
            "the resume waits for a machine: mini: paused"
        );
        rig.view = the_builder_is_back_with_the_old_workspace(true);
        other_project_holds(&rig, 1);
        let said = said_after_a_pass(&mut rig, &run);
        assert!(said.starts_with("resume: Archiving"), "{said}");
        assert_eq!(times_over(&rig, &run), 1, "{said}");
    }
}

mod a_claim_whose_workspace_was_archived {
    use super::super::a_claim_placed_away_from_its_archived_workspace::{
        archived, claimed_with_its_workspace_archived_on_the_builder, steps_of,
    };
    use super::*;

    fn claimed(machines: &[MachineId]) -> (Rig, RunId) {
        let mut rig = Rig::new();
        add(&mut rig, mini(), "mini");
        add(&mut rig, studio(), "studio");
        let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .online(mini())
            .online(studio())
            .sample(sample(builder_machine(), 0))
            .sample(sample(mini(), 1))
            .sample(sample(studio(), 2))
            .held(builder_machine(), holding())
            .held(mini(), holding())
            .held(studio(), holding())
            .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
            .build();
        rig.project_settings(|f| f.machines = machines.iter().copied().collect());
        (rig, run)
    }

    #[test]
    fn it_ends_at_once_when_every_allowed_machine_keeps_its_branch() {
        let (mut rig, run) = claimed(&[builder_machine()]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(targets(&rig).is_empty(), "{said}");
        assert!(
            said.contains("every allowed machine still keeps this claim's branch"),
            "{said}"
        );
        assert_eq!(rig.hub.labels(5), vec!["factory:stuck".to_owned()]);
        rig.hub.issue(5, &[]);
        rig.hub.ready(5);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            report.claimed,
            vec![RunId::new(REPO, 5, 2).unwrap()],
            "{report:?}"
        );
        assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
    }

    #[test]
    fn it_waits_for_the_allowed_machine_without_its_branch_and_moves_there() {
        let (mut rig, run) = claimed(&[builder_machine(), mini()]);
        rig.shared.paused.insert(mini());
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert!(targets(&rig).is_empty(), "{said}");
        assert!(
            said.starts_with("the resume waits for a machine: "),
            "{said}"
        );
        assert!(said.contains("mini: paused"), "{said}");
        assert!(!said.contains("studio"), "{said}");
        rig.shared.paused.clear();
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        let said = said_of(&report, &run);
        assert_eq!(targets(&rig), vec![Target::Machine(mini())], "{said}");
        let moved = format!("claim-moved {}", mini());
        assert!(steps_of(&rig, &run).contains(&moved), "{said}");
    }

    #[test]
    fn it_waits_when_no_allowed_machine_is_left_in_the_fleet() {
        let (mut rig, run) = claimed(&[MachineId(uuid::Uuid::from_u128(0x9))]);
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(
            said_of(&report, &run),
            format!("the resume waits for a machine: {NONE_LEFT}")
        );
    }
}
