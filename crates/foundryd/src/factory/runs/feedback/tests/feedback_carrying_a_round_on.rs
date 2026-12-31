use super::*;

#[test]
fn a_round_recorded_at_a_host_is_refused_naming_the_kind() {
    let world = World::reviewed();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    world.rig.step(&world.run, "feedback-machine 1 vims");
    let Err(RunError::Worker(WorkerError::Failed(said))) = world.try_go() else {
        panic!("a host is refused");
    };
    assert!(said.contains("vims"), "{said}");
    assert!(
        !world
            .rig
            .worker
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Create { .. }))
    );
}

#[test]
fn building_and_resume_leave_a_round_being_set_up_alone() {
    let mut world = World::reviewed();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.seen().state, Some(State::Building));
    assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_some());
    let before = world.count();
    let built = crate::factory::runs::building::advance(&world.ctx(), &world.run).unwrap();
    assert!(
        matches!(
            built,
            crate::factory::runs::building::BuildStep::Skipped { .. }
        ),
        "{built:?}"
    );
    let resumed = crate::factory::runs::resume::advance(&world.ctx(), &world.run).unwrap();
    assert!(
        matches!(
            resumed,
            crate::factory::runs::resume::ResumeStep::Skipped { .. }
        ),
        "{resumed:?}"
    );
    assert_eq!(world.count(), before);
    assert!(world.rig.worker.calls().is_empty());
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_some());
    world.rig.view = round_view();
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(world.go(), FeedbackStep::Started { .. }));
    assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_none());
}

#[test]
fn a_crash_after_the_decision_starts_the_session_once() {
    let mut world = healthy();
    world.rig.guard = Box::new(HeldFor::new(0));
    assert!(world.try_go().is_err(), "a lost lease writes nothing");
    assert!(world.decisions().is_empty());
    world.rig.guard = Box::new(HeldFor::new(8));
    assert!(world.try_go().is_err(), "the cut pass fails");
    assert_eq!(world.decisions().len(), 1);
    assert!(world.steps_of("feedback-machine").is_empty());
    assert_eq!(world.seen().state, Some(State::PrOpen));
    world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
    let steps = drive(&mut world);
    assert!(
        matches!(steps.last(), Some(Ok(FeedbackStep::Started { .. }))),
        "{steps:?}"
    );
    assert_eq!(world.starts().len(), 1);
    assert_eq!(world.launches().len(), 2, "the build's and the round's");
    assert!(
        world
            .decisions()
            .iter()
            .all(|decision| decision["items"] == json!(["review:11"]))
    );
}

fn assert_settles_to_one_session(world: &mut World, label: &str) {
    let steps = drive(world);
    assert_eq!(world.starts().len(), 1, "{label}: {steps:?}");
    let Call::StartSession {
        workspace, first, ..
    } = world.starts().remove(0)
    else {
        unreachable!()
    };
    assert_eq!(workspace, fresh(), "{label}");
    let decided = world.decisions().pop().expect("a decision");
    assert_eq!(
        first.body.as_deref(),
        decided["message"].as_str(),
        "{label}"
    );
    let names: Vec<_> = world
        .creates()
        .into_iter()
        .map(|call| match call {
            Call::Create { request, .. } => request.name,
            _ => unreachable!(),
        })
        .collect();
    assert!(names.iter().all(|name| name == "fac/8-1-f1"), "{label}");
    assert_eq!(world.launches().len(), 2, "{label}");
    assert_eq!(world.labels(), ["factory:building"], "{label}");
    assert!(!round_pending(&world.events()), "{label}");
}

#[test]
fn a_pass_cut_at_any_lease_check_leaves_a_round_the_next_pass_carries_on() {
    let mut cut_with_a_decision = 0;
    for checks in 0..40 {
        let mut world = healthy();
        world.rig.guard = Box::new(HeldFor::new(checks));
        let cut = world.try_go().is_err();
        world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        let label = format!("cut after {checks} checks");
        if !world.decisions().is_empty() {
            assert!(round_pending(&world.events()), "{label}");
            cut_with_a_decision += usize::from(cut);
        }
        assert_settles_to_one_session(&mut world, &label);
        if !cut {
            break;
        }
    }
    assert!(cut_with_a_decision > 0, "a pass was cut after its decision");
}

#[test]
fn a_pass_cut_after_the_move_to_building_and_before_the_second_decision_leaves_the_round_pending() {
    let mut found = false;
    for checks in 0..40 {
        let mut world = healthy();
        world.rig.guard = Box::new(HeldFor::new(checks));
        let cut = world.try_go().is_err();
        world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        let names = world.rig.names(&world.run);
        let ends_at_the_move = names.last().is_some_and(|name| name == "state_changed")
            && world.decisions().len() == 1
            && world.seen().state == Some(State::Building);
        if ends_at_the_move {
            found = true;
            assert!(crate::factory::runs::progress::pending_relaunch(&world.seen()).is_none());
            assert!(round_pending(&world.events()));
            assert_settles_to_one_session(&mut world, "cut at the move");
            assert_eq!(world.decisions().len(), 2);
            break;
        }
        assert!(cut, "the pass finished without being cut at the move");
    }
    assert!(
        found,
        "no cut fell between the move and the second decision"
    );
}

#[test]
fn a_round_that_has_launched_is_no_longer_pending() {
    let mut world = healthy();
    assert!(!round_pending(&world.events()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert!(round_pending(&world.events()));
    drive(&mut world);
    assert!(!round_pending(&world.events()));
}

fn a_later_launch(world: &World) {
    world.rig.write(
        &world.run,
        Event::SessionLaunched {
            thread_id: SessionId(uuid::Uuid::from_u128(0x5e6)).to_string(),
            worktree: Some(fresh().to_string()),
            branch: Some(BRANCH.into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None::<ResumedFrom>,
            base: Some("main".into()),
            title: None,
        },
    );
}

#[test]
fn a_run_with_no_round_is_not_owned_by_one() {
    let world = healthy();
    assert!(!round_owns(&world.events()));
}

#[test]
fn a_round_owns_the_run_while_it_is_pending_and_after_its_launch() {
    let mut world = healthy();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert!(round_owns(&world.events()), "pending");
    drive(&mut world);
    assert!(!round_pending(&world.events()));
    assert!(
        round_owns(&world.events()),
        "the round's session is the newest"
    );
}

#[test]
fn a_later_launch_ends_the_rounds_hold_on_the_run() {
    let mut world = healthy();
    drive(&mut world);
    assert!(round_owns(&world.events()));
    a_later_launch(&world);
    assert!(!round_owns(&world.events()));
}

#[test]
fn a_finished_run_is_owned_by_no_round() {
    let world = healthy();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    world
        .rig
        .ledger
        .finish(
            &world.run,
            crate::factory::ledger::events::Outcome::Stuck,
            None,
            None,
            &Cause::new(CauseStep::Forward, "test"),
            None,
        )
        .unwrap();
    assert!(!round_owns(&world.events()));
}

fn cut_before_the_move() -> World {
    let mut world = healthy();
    world.rig.guard = Box::new(HeldFor::new(8));
    assert!(world.try_go().is_err(), "the cut pass fails");
    world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
    assert_eq!(world.decisions().len(), 1);
    assert_eq!(world.seen().state, Some(State::PrOpen));
    world
}

#[test]
fn a_round_carried_on_in_pr_open_waits_when_no_run_slot_is_free_and_writes_nothing() {
    let world = cut_before_the_move();
    let before = world.count();
    let mut free = slots(0);
    let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
    assert_eq!(
        step,
        FeedbackStep::Waiting {
            reason: NO_SLOT.into()
        }
    );
    assert_eq!(world.count(), before);
    assert_eq!(free.runs_free, 0);
    assert_eq!(world.labels(), ["factory:pr-open"]);
    assert!(world.writes().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_round_carried_on_in_pr_open_takes_the_free_run_slot() {
    let world = cut_before_the_move();
    let mut free = slots(1);
    let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
    assert!(
        matches!(step, FeedbackStep::Decided { round: 1, .. }),
        "{step:?}"
    );
    assert_eq!(free.runs_free, 0);
    assert_eq!(world.labels(), ["factory:building"]);
}

#[test]
fn a_round_whose_machine_is_gone_for_15_minutes_is_placed_again_and_starts_once() {
    let mut world = World::reviewed();
    let m2 = MachineId(uuid::Uuid::from_u128(0x9));
    let mut two = shared();
    two.machines.push(Machine {
        id: m2,
        name: "studio".into(),
        address: String::new(),
        key: Hex::default(),
    });
    two.limits.insert(
        m2,
        Limits {
            max_sessions: 4,
            max_load_per_core: 1.0,
            min_free_disk: Bytes(10_000_000_000),
        },
    );
    let pass = |world: &World| {
        advance(
            &world.ctx(),
            &world.run,
            &two,
            &mut slots(1),
            &mut Reserved::default(),
        )
        .unwrap()
    };
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(pass(&world), FeedbackStep::Decided { .. }));
    assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
    let away = |span| {
        StoreView::builder()
            .unreachable(m1(), span)
            .online(m2)
            .sample(sample(m2, 0))
            .held(
                m2,
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
    };
    world.rig.view = away(Duration::from_secs(14 * 60)).build();
    assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
    assert!(world.steps_of("feedback-machine-given-up").is_empty());
    world.rig.view = away(UNREACHABLE_FOR).build();
    assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
    assert_eq!(
        world.steps_of("feedback-machine"),
        [
            format!("feedback-machine 1 {}", m1()),
            format!("feedback-machine-given-up 1 {}", m1()),
            format!("feedback-machine 1 {m2}"),
        ]
    );
    let ours = WorkspaceId(uuid::Uuid::from_u128(0xb23));
    world.rig.worker.on_create(Ok(ours));
    assert_eq!(pass(&world), FeedbackStep::Preparing(Wait::Workspace));
    let creates: Vec<(Target, String)> = world
        .creates()
        .into_iter()
        .map(|call| match call {
            Call::Create { target, request } => (target, request.name),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        creates,
        [
            (Target::Machine(m1()), "fac/8-1-f1".into()),
            (Target::Machine(m2), "fac/8-1-f1".into())
        ]
    );
    let mut record = workspace_record(m1(), ours, "fac/8-1-f1").with(|w| {
        w.branch = BRANCH.into();
        w.setup = Some(setup_terminal());
    });
    record.owner = m2;
    let mut terminal = terminal_record(TerminalState::Exited, Some(0));
    terminal.owner = m2;
    terminal.body.workspace = ours;
    world.rig.view = away(UNREACHABLE_FOR)
        .workspace(record)
        .terminal(terminal)
        .build();
    world.rig.worker.on_start_session(Ok(round_session()));
    assert_eq!(
        pass(&world),
        FeedbackStep::Started {
            round: 1,
            session: round_session()
        }
    );
    let starts = world.starts();
    assert_eq!(starts.len(), 1);
    let Call::StartSession { workspace, .. } = &starts[0] else {
        unreachable!()
    };
    assert_eq!(*workspace, ours);
    assert_eq!(world.launches().len(), 2, "the build's and the round's");
    assert!(!matches!(pass(&world), FeedbackStep::Started { .. }));
    assert_eq!(world.starts().len(), 1);
}

#[test]
fn a_round_carried_on_in_pr_open_that_cannot_be_placed_takes_no_run_slot() {
    let mut world = cut_before_the_move();
    assert!(world.steps_of("feedback-machine").is_empty());
    world.rig.view = fleet_with(4).build();
    let mut free = slots(1);
    let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
    let FeedbackStep::Waiting { reason } = step else {
        panic!("expected a wait, got {step:?}");
    };
    assert!(reason.starts_with("mac:"), "{reason}");
    assert_eq!(free.runs_free, 1, "a round that waits takes no slot");
    assert_eq!(world.labels(), ["factory:pr-open"]);
}

#[test]
fn a_round_carried_on_in_building_has_its_slot_already_and_takes_none() {
    let mut world = healthy();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.seen().state, Some(State::Building));
    world.rig.worker.on_create(Ok(fresh()));
    let mut free = slots(2);
    let step = world.try_pass(&mut free, &mut Reserved::default()).unwrap();
    assert_eq!(step, FeedbackStep::Preparing(Wait::Workspace));
    assert_eq!(free.runs_free, 2);
    world.rig.view = round_view();
    world.rig.worker.on_start_session(Ok(round_session()));
    let mut none = slots(0);
    let step = world.try_pass(&mut none, &mut Reserved::default()).unwrap();
    assert!(matches!(step, FeedbackStep::Started { .. }), "{step:?}");
    assert_eq!(none.runs_free, 0);
}

#[test]
fn a_launch_that_is_cut_short_after_the_session_is_recorded_is_finished_without_a_second_launch() {
    let mut cut_after_a_start = 0;
    for checks in 0..40 {
        let mut world = healthy();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view();
        world.rig.guard = Box::new(HeldFor::new(checks));
        let cut = world.try_go().is_err();
        world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        if world.starts().len() == 1 {
            world.rig.view = session_view(SessionState::Working, Some((1, 1)));
            cut_after_a_start += usize::from(cut && world.launches().len() == 1);
        }
        let steps = drive(&mut world);
        assert_eq!(world.starts().len(), 1, "after {checks} checks: {steps:?}");
        assert_eq!(world.launches().len(), 2, "after {checks} checks");
        if !cut {
            break;
        }
    }
    assert!(cut_after_a_start > 0, "a start with no launch line was cut");
}

#[test]
fn a_rate_limit_between_the_ledger_and_the_tracker_write_is_finished_by_the_next_call() {
    let mut world = healthy();
    world.rig.fake.fail(Op::MarkPrDraft, 1);
    assert!(world.try_go().is_err());
    assert_eq!(world.decisions().len(), 1);
    assert_eq!(world.labels(), ["factory:pr-open"]);
    assert_eq!(world.seen().state, Some(State::PrOpen));
    assert!(world.starts().is_empty());
    world.forget_reads();
    let step = world.go();
    assert!(
        matches!(step, FeedbackStep::Decided { round: 1, .. }),
        "{step:?}"
    );
    assert!(world.reads().is_empty());
    assert_eq!(world.labels(), ["factory:building"]);
    assert_eq!(world.seen().state, Some(State::Building));
    let steps = drive(&mut world);
    assert!(matches!(
        steps.last(),
        Some(Ok(FeedbackStep::Started { .. }))
    ));
    assert_eq!(world.starts().len(), 1);
}

#[test]
fn a_feedback_relaunch_survives_a_failure_of_each_call() {
    let mut reference = healthy();
    let steps = drive(&mut reference);
    assert!(matches!(
        steps.last(),
        Some(Ok(FeedbackStep::Started { .. }))
    ));
    let ops: Vec<Op> = reference
        .rig
        .fake
        .calls()
        .into_iter()
        .map(|(op, _)| op)
        .collect();
    assert_eq!(
        ops,
        [
            Op::PrFeedback,
            Op::ActivitySince,
            Op::PullRequest,
            Op::Issue,
            Op::TextCheck,
            Op::MarkPrDraft,
            Op::Assign,
            Op::SetState,
            Op::IssueComments,
            Op::CreateIssueComment,
            Op::Issue,
            Op::PullRequest,
            Op::Issue,
            Op::PullRequest,
            Op::TextCheck,
            Op::IssueComments,
            Op::EditIssueComment,
        ]
    );
    let calls = ops.len();
    for call in 0..calls {
        for lose in [false, true] {
            let label = format!("call {call}, effect kept: {lose}");
            let mut world = healthy();
            world.fail_at(call, lose);
            let _steps = drive(&mut world);
            assert_eq!(world.starts().len(), 1, "{label}");
            assert_eq!(world.launches().len(), 2, "{label}");
            assert_eq!(world.seen().feedback_relaunches, 1, "{label}");
            assert_eq!(world.seen().state, Some(State::Building), "{label}");
            assert_eq!(world.labels(), ["factory:building"], "{label}");
            assert_eq!(world.assignees(), [LOGIN], "{label}");
            let names: Vec<_> = world
                .creates()
                .into_iter()
                .map(|call| match call {
                    Call::Create { request, .. } => request.name,
                    _ => unreachable!(),
                })
                .collect();
            assert!(names.iter().all(|name| name == "fac/8-1-f1"), "{label}");
            assert!(
                world
                    .decisions()
                    .iter()
                    .all(|decision| decision["items"] == json!(["review:11"])),
                "{label}"
            );
        }
    }
}

#[test]
fn a_gh_failure_in_the_middle_of_a_round_leaves_it_to_be_carried_on_with_no_second_session() {
    let mut world = healthy();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world.fail_at(world.counted(), false);
    assert!(world.try_go().is_err());
    assert!(world.starts().is_empty());
    let step = world.go();
    assert!(
        matches!(step, FeedbackStep::Started { round: 1, .. }),
        "{step:?}"
    );
    assert_eq!(world.starts().len(), 1);
    assert_eq!(world.launches().len(), 2);
    world.rig.view = session_view(SessionState::Working, Some((1, 1)));
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.starts().len(), 1);
}

#[test]
fn a_worker_that_cannot_be_reached_is_asked_again_and_the_session_starts_once() {
    let mut world = World::reviewed();
    world
        .rig
        .worker
        .on_create(Err(WorkerError::Unreachable("down".into())));
    world.rig.worker.on_create(Ok(fresh()));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Unreachable("down".into())));
    world.rig.worker.on_start_session(Ok(round_session()));
    let steps = drive(&mut world);
    assert!(
        matches!(steps.last(), Some(Ok(FeedbackStep::Started { .. }))),
        "{steps:?}"
    );
    assert_eq!(
        world.starts().len(),
        2,
        "the second answers the first's lost one"
    );
    assert_eq!(world.launches().len(), 2);
    assert!(
        world
            .rig
            .worker
            .calls()
            .contains(&Call::EndSessions { workspace: fresh() })
    );
    let steps = world.steps_of("feedback-");
    let sending = steps
        .iter()
        .position(|s| s == "feedback-sending 1")
        .unwrap();
    let ending = steps
        .iter()
        .position(|s| s == "feedback-ending-sessions 1")
        .unwrap();
    assert!(sending < ending);
}

#[test]
fn a_start_the_machine_refuses_for_the_sandbox_waits_and_starts_when_it_can() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    for _ in 0..3 {
        world.rig.worker.on_start_session(Err(WorkerError::Held(
            crate::sandbox::SANDBOX_REASON.into(),
        )));
        let error = world.try_go().unwrap_err().to_string();
        assert!(error.contains(crate::sandbox::SANDBOX_REASON), "{error}");
    }
    assert!(!world.rig.finished(&world.run));
    assert!(!world.labels().contains(&"factory:stuck".to_owned()));
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(world.go(), FeedbackStep::Started { .. }));
    assert_eq!(world.starts().len(), 4);
}

mod sandbox_wait {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::sandbox::SANDBOX_REASON;

    #[test]
    fn a_round_refused_for_the_sandbox_for_fifteen_minutes_is_stuck_with_that_reason() {
        let mut world = World::reviewed();
        world.rig.worker.on_create(Ok(fresh()));
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view();
        let cell = clocked(&mut world.rig);
        let refuse = |world: &World| {
            world
                .rig
                .worker
                .on_start_session(Err(WorkerError::Held(SANDBOX_REFUSAL.into())));
        };
        for after in [0, SANDBOX_LAST_WAIT - 1] {
            cell.fetch_add(after, Ordering::SeqCst);
            refuse(&world);
            assert!(world.try_go().is_err());
        }
        cell.fetch_add(1, Ordering::SeqCst);
        refuse(&world);
        assert_eq!(
            world.go(),
            FeedbackStep::Stuck {
                reason: SANDBOX_REFUSAL.into()
            }
        );
        assert_eq!(world.labels(), ["factory:stuck"]);
        let comments = format!("{:?}", world.comments());
        assert!(comments.contains(SANDBOX_REASON), "{comments}");
        assert!(!comments.contains("No permissions"), "{comments}");
    }
}

#[test]
fn a_refused_start_goes_stuck_without_saying_a_session_may_exist() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Failed("no such model".into())));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    let FeedbackStep::Stuck { reason } = world.go() else {
        panic!("expected stuck");
    };
    assert!(!reason.contains(messages::SESSION_MAY_EXIST), "{reason}");
    assert_eq!(world.labels(), ["factory:stuck"]);
    assert!(world.archives().is_empty());
}

#[test]
fn a_refused_second_start_says_a_session_may_exist_under_the_feedback_name() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Unreachable("down".into())));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Failed("no such model".into())));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    assert!(world.try_go().is_err(), "the machine could not be reached");
    let FeedbackStep::Stuck { reason } = world.go() else {
        panic!("expected stuck");
    };
    assert!(reason.contains(messages::SESSION_MAY_EXIST), "{reason}");
    assert!(
        reason.contains(&format!(
            "(launch command id foundry:{}:feedback-1)",
            world.run
        )),
        "{reason}"
    );
}

#[test]
fn a_setup_that_runs_is_waited_for_and_one_that_failed_goes_stuck_with_its_tail() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    let with_setup = |state, code| {
        fleet()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(state, code))
            .build()
    };
    world.rig.view = with_setup(TerminalState::Running, None);
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Setup));
    assert!(world.starts().is_empty());
    world.rig.view = with_setup(TerminalState::Exited, Some(2));
    world.rig.worker.on_tail(Ok("npm ERR! boom".into()));
    let FeedbackStep::Stuck { .. } = world.go() else {
        panic!("expected stuck");
    };
    assert!(world.starts().is_empty());
    assert_eq!(world.labels(), ["factory:stuck"]);
    let comments = world.comments().join("\n");
    assert!(comments.contains("npm ERR! boom"), "{comments}");
    assert!(world.archives().is_empty());
}

#[test]
fn a_setup_that_runs_is_advanced_each_pass_and_one_that_exited_is_not() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    let with_setup = |state, code| {
        fleet()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(state, code))
            .build()
    };
    world.rig.view = with_setup(TerminalState::Running, None);
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Setup));
    let advanced: Vec<_> = world
        .rig
        .worker
        .host_calls()
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(advanced, [HostCall::Advance { workspace: fresh() }]);
    world.rig.view = with_setup(TerminalState::Exited, Some(0));
    assert!(matches!(world.go(), FeedbackStep::Started { .. }));
    assert_eq!(world.rig.worker.host_calls().len(), 1);
}

#[test]
fn a_text_changed_after_the_decision_stops_the_round_before_its_session_starts() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world.rig.fake.set_history(
        REPO,
        ISSUE,
        approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
    );
    assert_eq!(
        world.go(),
        FeedbackStep::Stuck {
            reason: messages::CHANGED_DURING_BUILD.into()
        }
    );
    assert!(world.starts().is_empty());
    assert_eq!(world.labels(), ["factory:stuck"]);
}

fn stuck_path_cut_after_the_move(world: &World, code: &str, reason: &str) {
    world.rig.step(
        &world.run,
        &format!("stuck-stop {{\"code\":\"{code}\",\"stop\":{{\"reason\":\"{reason}\"}}}}"),
    );
    world.rig.write(
        &world.run,
        Event::Stuck {
            reason: reason.into(),
            branch: None,
            commits_ahead: None,
        },
    );
    world.rig.moved(&world.run, State::Building, State::Stuck);
    let seen = world.seen();
    assert_eq!(seen.state, Some(State::Stuck));
    assert!(!seen.finished);
    assert!(round_pending(&world.events()));
}

fn a_round_in_setup() -> World {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world
}

fn assert_finished_once_and_nothing_said_again(world: &World) {
    let comments = world.comments();
    let writes = world.writes();
    let calls = world.rig.worker.calls().len();
    let FeedbackStep::Stuck { .. } = world.go() else {
        panic!("the cut stuck path is finished by the next pass");
    };
    assert!(world.seen().finished);
    assert_eq!(world.events().last().unwrap().event, "finished");
    assert_eq!(world.comments(), comments);
    assert_eq!(world.writes(), writes);
    assert_eq!(world.rig.worker.calls().len(), calls);
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.count(), count);
}

#[test]
fn a_refused_start_of_a_round_on_an_issue_a_person_closed_abandons_the_run() {
    let mut world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    world
        .rig
        .worker
        .on_start_session(Err(WorkerError::Failed("no such model".into())));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    let before = world.issue_views();
    world
        .rig
        .fake
        .close_after(REPO, ISSUE, Op::Issue, before + 1);
    let writes = world.writes();
    assert_eq!(world.go(), FeedbackStep::Abandoned);
    assert_eq!(world.issue_views(), before + 2);
    assert!(world.rig.finished(&world.run));
    assert_eq!(world.writes(), writes);
}

#[test]
fn a_stuck_decision_of_a_round_on_an_issue_a_person_closed_abandons_the_run() {
    let mut world = a_round_in_setup();
    world.rig.step(
        &world.run,
        "stuck-stop {\"code\":\"text-changed-during-build\",\"stop\":{\"reason\":\"said so\"}}",
    );
    world.set_closed(true);
    world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_eq!(world.go(), FeedbackStep::Abandoned);
    assert!(world.rig.finished(&world.run));
}

#[test]
fn a_text_stop_of_a_round_cut_after_the_move_to_stuck_is_finished_by_the_next_pass() {
    let world = a_round_in_setup();
    stuck_path_cut_after_the_move(&world, "text-changed-during-build", "said so");
    assert_finished_once_and_nothing_said_again(&world);
}

#[test]
fn a_failed_setup_of_a_round_cut_after_the_move_to_stuck_is_finished_by_the_next_pass() {
    let world = a_round_in_setup();
    stuck_path_cut_after_the_move(
        &world,
        StuckCode::FeedbackSetupFailed.as_str(),
        "the setup failed",
    );
    assert_finished_once_and_nothing_said_again(&world);
}

#[test]
fn a_closed_issue_ends_a_round_under_way_and_ends_the_sessions_of_its_workspace() {
    let world = World::reviewed();
    world.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    world.set_closed(true);
    assert_eq!(world.go(), FeedbackStep::Abandoned);
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.rig.finished(&world.run));
    let mut made = World::reviewed();
    made.rig.worker.on_create(Ok(fresh()));
    assert!(matches!(made.go(), FeedbackStep::Decided { .. }));
    assert_eq!(made.go(), FeedbackStep::Preparing(Wait::Workspace));
    made.rig.view = round_view();
    made.set_closed(true);
    assert_eq!(made.go(), FeedbackStep::Abandoned);
    assert!(
        made.rig
            .worker
            .calls()
            .contains(&Call::EndSessions { workspace: fresh() })
    );
}

#[test]
fn a_pull_request_merged_or_closed_while_the_round_is_set_up_ends_the_run() {
    for (state, end) in [("MERGED", "merged"), ("CLOSED", "closed")] {
        let world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world
            .rig
            .fake
            .set_pull(REPO, pull(state, false, BRANCH, "main"));
        assert_eq!(world.go(), FeedbackStep::Ended, "{state}");
        assert!(world.rig.worker.calls().is_empty(), "{state}");
        let last = world.events().pop().unwrap();
        assert_eq!(last.event, "finished", "{state}");
        assert_eq!(last.data["pr_end"], end, "{state}");

        let mut made = World::reviewed();
        made.rig.worker.on_create(Ok(fresh()));
        assert!(matches!(made.go(), FeedbackStep::Decided { .. }));
        assert_eq!(made.go(), FeedbackStep::Preparing(Wait::Workspace));
        made.rig.view = round_view();
        made.rig
            .fake
            .set_pull(REPO, pull(state, false, BRANCH, "main"));
        assert_eq!(made.go(), FeedbackStep::Ended, "{state}");
        assert!(made.starts().is_empty(), "{state}");
        assert!(
            made.rig
                .worker
                .calls()
                .contains(&Call::EndSessions { workspace: fresh() }),
            "{state}"
        );
        assert!(made.rig.finished(&made.run), "{state}");
    }
}

#[test]
fn a_merge_that_closed_the_issue_ends_a_round_under_way() {
    let world = World::reviewed();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    world.set_closed(true);
    world
        .rig
        .fake
        .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
    assert_eq!(world.go(), FeedbackStep::Ended);
    let end = world.events().pop().unwrap();
    assert_eq!(end.event, "finished");
    assert_eq!(end.data["pr_end"], "merged");
}

#[test]
fn a_stop_asked_for_leaves_a_round_under_way_to_the_stop_step() {
    let world = World::reviewed();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    world.rig.write(
        &world.run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
    let before = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.count(), before);
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_session_idle_with_no_prompt_a_pass_later_is_sent_the_first_message_again_by_count() {
    let mut world = World::reviewed();
    world.round();
    world.rig.view = session_view(SessionState::Idle, None);
    world.rig.worker.on_send(Ok(0));
    assert_eq!(
        world.go(),
        FeedbackStep::Resent {
            session: round_session()
        }
    );
    assert_eq!(
        world.sends(),
        vec![Call::Send {
            session: round_session(),
            message: block(&[review(11, "2026-10-04T11:00:00Z")]),
            only_if_prompts: Some(0),
        }]
    );
    assert!(
        world
            .steps()
            .contains(&"feedback-resending 1 0".to_string())
    );
    world
        .rig
        .worker
        .on_send(Err(crate::sessions::factory::SendRefused::CountRose {
            now: 1,
        }));
    assert_eq!(world.go(), FeedbackStep::None);
    world.rig.view = session_view(SessionState::Idle, Some((0, 1)));
    let sends = world.sends().len();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.sends().len(), sends);
    world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.sends().len(), sends);
}

#[test]
fn a_feedback_relaunch_is_no_gate_attempt_and_the_session_is_waited_for_like_any_other() {
    use crate::factory::runs::building::{BuildStep, advance as build};
    let mut world = World::reviewed();
    world.round();
    world
        .rig
        .fake
        .set_pull(REPO, pull("OPEN", true, BRANCH, "main"));
    world.rig.view = session_view(SessionState::Working, Some((0, 1)));
    let step = build(&world.ctx(), &world.run).unwrap();
    assert_eq!(step, BuildStep::Running);
    world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
    world
        .rig
        .worker
        .on_turn(Ok(crate::sessions::turns::TurnText {
            message: format!("Fixed it.\nFACTORY-DONE: {URL12}"),
            question: None,
            api_error: None,
        }));
    let step = build(&world.ctx(), &world.run).unwrap();
    assert_eq!(
        step,
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into()
        }
    );
    let seen = world.seen();
    assert_eq!(seen.opened, [12]);
    assert!(seen.pr_reported);
    assert!(seen.sending.is_none());
    assert_eq!(
        world
            .events()
            .iter()
            .filter(|event| event.event == "pr_opened")
            .count(),
        2
    );
}

#[test]
fn forward_does_not_send_an_issue_comment_again_that_went_as_feedback() {
    let mut world = World::reviewed();
    world.set_activity(activity(vec![issue_comment(
        "42",
        "2026-10-04T13:00:00Z",
        "update the docs",
    )]));
    world.round();
    world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
    world.rig.step(&world.run, "turn-read 1");
    assert_eq!(forward_in(&world), outcome(0, false));
    assert!(world.sends().is_empty());
    world.set_activity(activity(vec![
        issue_comment("42", "2026-10-04T13:00:00Z", "update the docs"),
        issue_comment("43", "2026-10-04T14:00:00Z", "and the changelog"),
    ]));
    world.rig.worker.on_send(Ok(1));
    assert_eq!(forward_in(&world), outcome(1, false));
    let Call::Send { message, .. } = world.sends().remove(0) else {
        unreachable!()
    };
    assert!(message.body.unwrap().contains("and the changelog"));
}

#[test]
fn relaunches_on_a_run_base_and_records_it() {
    let mut rig = Rig::on_fake();
    rig.view = fleet().build();
    let run = run_id(1);
    pr_open_on(&rig, &run, &[], "feature/x");
    rig.fake
        .set_pull(REPO, pull("OPEN", false, BRANCH, "feature/x"));
    rig.fake
        .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
    let mut world = World::of(rig, run);
    world.round();
    let bases: Vec<_> = world
        .launches()
        .iter()
        .map(|launch| launch["base"].clone())
        .collect();
    assert_eq!(bases, [json!("feature/x"), json!("feature/x")]);
    assert_eq!(world.seen().base.as_deref(), Some("feature/x"));
}
