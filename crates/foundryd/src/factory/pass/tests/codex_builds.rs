use super::a_claim_placed_away_from_its_archived_workspace::{
    archived, claimed_with_its_workspace_archived_on_the_builder, steps_of,
};
use super::overflow::{no_machine, overflowing, targets};
use super::*;
use crate::factory::runs::progress::UNREACHABLE_FOR;
use crate::factory::runs::testing::{
    ON_CODEX, codex_choice, codex_key, first_codex_key, holds_codex,
};
use foundry_proto::factory::{
    AccountRecord, AccountStatus, AgentCan, ClaudeCode, MachineHeld, Provider,
};

fn second() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn with_second(rig: &mut Rig) {
    rig.shared.machines.push(Machine {
        id: second(),
        name: "second".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(second(), limits(8));
    first_codex_key(&mut rig.shared);
}

fn both(second_can: bool) -> crate::factory::worker::FleetViewBuilder {
    both_with(second_can, AccountStatus::Ready)
}

fn both_with(
    second_can: bool,
    second_key: AccountStatus,
) -> crate::factory::worker::FleetViewBuilder {
    both_paying_with(second_can, codex_key(second(), second_key))
}

fn both_paying_with(
    second_can: bool,
    second_account: AccountRecord,
) -> crate::factory::worker::FleetViewBuilder {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(second())
        .sample(sample(builder_machine(), 0))
        .sample(sample(second(), 1))
        .held(builder_machine(), holds_codex(AgentCan::default()))
        .held(
            second(),
            holds_codex(AgentCan {
                can: second_can,
                why: None,
                account_only: false,
            }),
        )
        .account(codex_key(builder_machine(), AccountStatus::Ready))
        .account(second_account)
}

#[test]
fn a_stored_codex_choice_places_the_claim_where_a_build_can_run() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    rig.view = both(true).build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(targets(&rig), [Target::Machine(second())]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    assert!(steps_of(&rig, &run).contains(&ON_CODEX.to_owned()));
}

#[test]
fn a_stored_codex_choice_no_machine_can_run_waits_and_never_starts_on_claude() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    rig.view = both(false).build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let reason = waiting_reason(&report, 5).unwrap();
    for name in ["builder", "second"] {
        let said = format!("{name} has not reported that it can run a Codex build.");
        assert!(reason.contains(&said), "{reason}");
    }
    assert!(rig.claimed_issues().is_empty());
    assert!(targets(&rig).is_empty());
    assert!(rig.worker.inner.started_providers().is_empty());
}

#[test]
fn a_failed_key_keeps_the_next_build_off_its_machine_until_a_turn_completes_there() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    rig.view = both_with(true, AccountStatus::Failed).build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let reason = waiting_reason(&report, 5).unwrap();
    assert!(reason.contains("second: main is Failed"), "{reason}");
    assert!(targets(&rig).is_empty());

    rig.view = both(true).build();
    rig.pass();
    assert_eq!(targets(&rig), [Target::Machine(second())]);
}

mod a_chatgpt_plan_pays {
    use super::*;
    use foundry_proto::factory::AccountKind;

    fn on_a_plan(status: AccountStatus) -> StoreView {
        let plan = AccountRecord {
            kind: AccountKind::Subscription,
            ..codex_key(second(), status)
        };
        both_paying_with(true, plan).build()
    }

    #[test]
    fn a_plan_that_fails_after_one_claim_keeps_the_next_issue_waiting_until_a_turn_completes() {
        let mut rig = Rig::new();
        with_second(&mut rig);
        rig.fleet_settings(|f| f.codex = Some(codex_choice()));
        rig.view = on_a_plan(AccountStatus::Ready);
        rig.hub.ready(5);
        rig.pass();
        assert_eq!(rig.claimed_issues(), [5]);

        rig.view = on_a_plan(AccountStatus::Failed);
        rig.hub.ready(6);
        let report = rig.pass();
        let reason = waiting_reason(&report, 6).unwrap();
        assert!(reason.contains("second: main is Failed"), "{reason}");
        assert_eq!(rig.claimed_issues(), [5]);

        rig.view = on_a_plan(AccountStatus::Ready);
        rig.pass();
        assert_eq!(rig.claimed_issues(), [5, 6]);
    }
}

#[test]
fn a_claude_claim_is_placed_as_before_on_a_machine_that_reports_no_build() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.view = both(true).build();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(targets(&rig), [Target::Machine(builder_machine())]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    assert!(!steps_of(&rig, &run).contains(&ON_CODEX.to_owned()));
}

#[test]
fn a_codex_claim_with_no_machine_never_goes_to_vims() {
    let mut claude = Rig::new();
    overflowing(&mut claude);
    claude.hub.ready(5);
    claude.pass();
    assert_eq!(targets(&claude), [Target::Host(HostKind::Vims)]);

    let mut rig = Rig::new();
    overflowing(&mut rig);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    first_codex_key(&mut rig.shared);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
    assert!(targets(&rig).is_empty());
    assert!(rig.claimed_issues().is_empty());
    assert!(rig.worker.inner.rooms().is_empty());
}

#[test]
fn a_codex_claim_waits_with_placements_reason_when_every_machine_is_full() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    no_machine(&mut rig);
    rig.shared.limits.insert(second(), limits(0));
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    first_codex_key(&mut rig.shared);
    rig.view = both(true).build();
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(
        waiting_reason(&report, 5).unwrap().contains("builder"),
        "{report:?}"
    );
    assert!(rig.claimed_issues().is_empty());
}

fn made() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x77))
}

fn all_three() -> crate::factory::worker::FleetViewBuilder {
    both(false)
        .online(third())
        .sample(sample(third(), 2))
        .held(
            third(),
            holds_codex(AgentCan {
                can: true,
                why: None,
                account_only: false,
            }),
        )
        .account(codex_key(third(), AccountStatus::Ready))
        .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
}

fn moved(codex: bool) -> (Rig, RunId, String) {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.shared.machines.push(Machine {
        id: third(),
        name: "third".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(third(), limits(8));
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    if codex {
        let cause = Cause::new(CauseStep::Start, "test");
        let step = Event::StepChanged {
            step: ON_CODEX.into(),
        };
        rig.ledger.write(&run, &step, &cause).unwrap();
    } else {
        rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    }
    rig.view = all_three().build();
    rig.worker.inner.on_create(Ok(made()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    (rig, run, format!("{report:?}"))
}

fn third() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x4))
}

#[test]
fn a_moved_claim_of_a_codex_run_goes_where_a_codex_build_can_run_after_settings_leave_it() {
    let (rig, run, said) = moved(true);
    let step = format!("claim-moved {}", third());
    assert!(steps_of(&rig, &run).contains(&step), "{said}");
    assert_eq!(targets(&rig), [Target::Machine(third())], "{said}");
}

#[test]
fn a_moved_claim_of_a_claude_run_is_placed_for_claude_after_settings_turn_to_codex() {
    let (rig, run, said) = moved(false);
    let step = format!("claim-moved {}", second());
    assert!(steps_of(&rig, &run).contains(&step), "{said}");
    assert_eq!(targets(&rig), [Target::Machine(second())], "{said}");
}

fn started_there(rig: &mut Rig, there: MachineId) -> (WorkspaceId, String, String) {
    let name = rig
        .worker
        .inner
        .calls()
        .into_iter()
        .find_map(|call| match call {
            Call::Create { request, .. } => Some(request.name),
            _ => None,
        })
        .unwrap();
    rig.view = all_three()
        .workspace(workspace_record(there, made(), &name))
        .build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let starts: Vec<_> = rig
        .worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::StartSession {
                workspace,
                model,
                effort,
                ..
            } => Some((workspace, model, effort)),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 1, "{report:?}");
    starts.into_iter().next().unwrap()
}

#[test]
fn a_moved_claim_of_a_codex_run_starts_on_codex_with_the_model_and_effort_it_started_with() {
    let (mut rig, _, _) = moved(true);
    assert_eq!(rig.shared.factory.clone().unwrap_or_default().codex, None);
    assert_eq!(
        started_there(&mut rig, third()),
        (made(), "gpt-5.5-codex".into(), "medium".into())
    );
    assert_eq!(rig.worker.inner.started_providers(), [Provider::Codex]);
}

#[test]
fn a_moved_claim_of_a_claude_run_starts_on_claude_after_settings_turn_to_codex() {
    let (mut rig, _, _) = moved(false);
    let (workspace, model, effort) = started_there(&mut rig, second());
    assert_eq!((workspace, model.as_str()), (made(), "opus"));
    assert_ne!(effort, codex_choice().effort);
    assert_eq!(rig.worker.inner.started_providers(), [Provider::Claude]);
}

fn claimed_before_its_launch(rig: &Rig) -> RunId {
    let run = RunId::new(REPO, 5, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    for event in [
        Event::StepChanged {
            step: format!("approved {LABELED_AT}"),
        },
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.hub.issue(5, &["factory:triage"]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    run
}

fn builder_gone_for(span: Duration, held: MachineHeld) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(second())
        .unreachable(builder_machine(), span)
        .sample(sample(builder_machine(), 0))
        .sample(sample(second(), 1))
        .held(builder_machine(), held)
        .held(
            second(),
            holds_codex(AgentCan {
                can: true,
                why: None,
                account_only: false,
            }),
        )
        .account(codex_key(builder_machine(), AccountStatus::Ready))
        .account(codex_key(second(), AccountStatus::Ready))
        .build()
}

fn builder_that_can_build(can: bool) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(
            builder_machine(),
            holds_codex(AgentCan {
                can,
                why: None,
                account_only: false,
            }),
        )
        .account(codex_key(builder_machine(), AccountStatus::Ready))
        .build()
}

fn count(rig: &Rig, run: &RunId, step: &str) -> usize {
    steps_of(rig, run).iter().filter(|s| *s == step).count()
}

const CANNOT_BUILD: &str = "builder has not reported that it can run a Codex build.";

fn is_held_then_moves(mut rig: Rig, held: &MachineHeld, says: &str, decided: &str) {
    let run = claimed_before_its_launch(&rig);
    rig.view = builder_gone_for(UNREACHABLE_FOR - Duration::from_secs(1), held.clone());
    let report = rig.pass();
    assert!(format!("{report:?}").contains(says), "{report:?}");
    assert!(targets(&rig).is_empty(), "{report:?}");
    assert_eq!(count(&rig, &run, decided), 0);

    rig.view = builder_gone_for(UNREACHABLE_FOR, held.clone());
    rig.worker
        .inner
        .on_create(Err(WorkerError::Unreachable("gone".into())));
    rig.worker.inner.on_create(Ok(made()));
    let said: Vec<String> = (0..2).map(|_| format!("{:?}", rig.pass())).collect();
    let moved = format!("claim-moved {}", second());
    assert_eq!(count(&rig, &run, &moved), 1, "{said:#?}");
    assert_eq!(count(&rig, &run, decided), 1, "{said:#?}");
    assert_eq!(
        targets(&rig).last(),
        Some(&Target::Machine(second())),
        "{said:#?}"
    );
}

#[test]
fn a_claim_held_for_codex_moves_once_its_machine_is_long_unreachable() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    is_held_then_moves(
        rig,
        &holds_codex(AgentCan::default()),
        CANNOT_BUILD,
        ON_CODEX,
    );
}

#[test]
fn a_claim_held_for_claude_moves_once_its_machine_is_long_unreachable() {
    let mut rig = Rig::new();
    with_second(&mut rig);
    let held = MachineHeld {
        claude: Some(ClaudeCode { version: None }),
        ..holds_codex(AgentCan::default())
    };
    is_held_then_moves(
        rig,
        &held,
        "builder: Claude Code version unknown",
        "launch-model opus",
    );
}

#[test]
fn a_claim_held_for_codex_waits_once_in_its_ledger_until_its_machine_can_build() {
    let mut rig = Rig::new();
    first_codex_key(&mut rig.shared);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    let run = claimed_before_its_launch(&rig);
    rig.view = builder_that_can_build(false);
    for _ in 0..3 {
        let report = rig.pass();
        assert!(format!("{report:?}").contains(CANNOT_BUILD), "{report:?}");
    }
    assert_eq!(count(&rig, &run, "machine-waiting"), 1);
    assert_eq!(count(&rig, &run, "machine-wait-over"), 0);
    assert_eq!(count(&rig, &run, ON_CODEX), 0);
    assert!(targets(&rig).is_empty());

    rig.view = builder_that_can_build(true);
    rig.worker.inner.on_create(Ok(made()));
    rig.pass();
    assert_eq!(count(&rig, &run, "machine-waiting"), 1);
    assert_eq!(count(&rig, &run, "machine-wait-over"), 1);
    assert_eq!(count(&rig, &run, ON_CODEX), 1);
    assert_eq!(targets(&rig), [Target::Machine(builder_machine())]);
}

#[test]
fn a_claim_let_go_while_its_only_machine_was_away_is_held_again_when_it_returns_unable() {
    let mut rig = Rig::new();
    first_codex_key(&mut rig.shared);
    rig.fleet_settings(|f| f.codex = Some(codex_choice()));
    let run = claimed_before_its_launch(&rig);
    rig.view = StoreView::builder()
        .online(me())
        .unreachable(builder_machine(), UNREACHABLE_FOR)
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holds_codex(AgentCan::default()))
        .account(codex_key(builder_machine(), AccountStatus::Ready))
        .build();
    rig.worker
        .inner
        .on_create(Err(WorkerError::Unreachable("gone".into())));
    rig.pass();
    assert_eq!(count(&rig, &run, ON_CODEX), 1);
    let asked = targets(&rig);
    assert_eq!(asked, [Target::Machine(builder_machine())]);

    rig.view = builder_that_can_build(false);
    let waits = count(&rig, &run, "machine-waiting");
    for _ in 0..3 {
        let report = rig.pass();
        assert!(format!("{report:?}").contains(CANNOT_BUILD), "{report:?}");
    }
    assert_eq!(targets(&rig), asked);
    assert_eq!(count(&rig, &run, "machine-waiting"), waits + 1);
    assert_eq!(rig.worker.inner.started_providers(), []);

    rig.view = builder_that_can_build(true);
    rig.worker.inner.on_create(Ok(made()));
    rig.pass();
    assert_eq!(targets(&rig).len(), 2);
    assert_eq!(count(&rig, &run, ON_CODEX), 1);
}
