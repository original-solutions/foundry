use super::*;

mod a_gate_that_waits_on_its_host {
    use super::*;

    const PAUSING: &str = "the build workspace's pause is under way";
    const NO_ROOM: &str =
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";

    fn requested() -> (Rig, RunId) {
        let (rig, run, _hub) = built();
        rig.step(&run, &format!("gate-requested 1 1 {HEAD} {BASE_TIP} vims"));
        (rig, run)
    }

    fn spent_no_retry(rig: &Rig, run: &RunId) -> bool {
        !has_step(rig, run, "gate-could-not-run ") && !has_step(rig, run, "gate-left ")
    }

    #[test]
    fn a_gate_is_not_made_while_the_build_workspaces_pause_is_under_way() {
        let (rig, run) = requested();
        rig.worker
            .on_rest(Err(WorkerError::Unreachable(PAUSING.into())));
        assert_eq!(
            go(&rig, &run),
            GateStep::Waiting {
                reason: PAUSING.into()
            }
        );
        assert_eq!(creates(&rig), 0);
        assert!(
            rig.worker.rooms().is_empty(),
            "the room is asked after the pause"
        );
        assert!(spent_no_retry(&rig, &run));
    }

    #[test]
    fn a_gate_waits_for_room_and_spends_no_gate_retry() {
        let (rig, run) = requested();
        rig.worker.on_room(Err(NO_ROOM.into()));
        assert_eq!(
            go(&rig, &run),
            GateStep::Waiting {
                reason: NO_ROOM.into()
            }
        );
        assert_eq!(creates(&rig), 0);
        assert_eq!(rig.worker.rooms(), [true]);
        assert_eq!(rig.worker.gate_rooms(), [(run.clone(), 1)]);
        assert!(spent_no_retry(&rig, &run));
        let _ = try_go(&rig, &run);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_gate_is_made_only_on_a_pass_that_has_seen_the_pause_finish() {
        let (rig, run) = requested();
        rig.worker
            .on_rest(Err(WorkerError::Unreachable(PAUSING.into())));
        assert!(matches!(go(&rig, &run), GateStep::Waiting { .. }));
        assert_eq!(creates(&rig), 0);
        let _ = try_go(&rig, &run);
        assert_eq!(creates(&rig), 1);
        let rests = host_calls(&rig)
            .into_iter()
            .filter(|call| matches!(call, HostCall::Rest { .. }))
            .count();
        assert_eq!(rests, 2);
    }

    #[test]
    fn a_gate_on_a_machine_asks_the_host_for_no_room() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        assert!(rig.worker.rooms().is_empty());
    }

    #[test]
    fn a_gate_that_waited_takes_a_gate_slot_when_it_is_made_and_waits_for_one() {
        let (rig, run) = requested();
        let mut none_free = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        assert_eq!(
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut none_free,
                &crate::factory::placing::Alone
            )
            .unwrap(),
            GateStep::Waiting {
                reason: NO_GATE_SLOT.into()
            }
        );
        assert_eq!(creates(&rig), 0);
        assert!(spent_no_retry(&rig, &run));
        let mut one_free = open_slots();
        let _ = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut one_free,
            &crate::factory::placing::Alone,
        );
        assert_eq!(creates(&rig), 1);
        assert_eq!(one_free.gates_free, 0, "the gate took the slot");
    }

    #[test]
    fn a_gate_at_a_host_waiting_for_a_slot_joins_the_gate_queue_as_a_slot_waiter() {
        let (rig, run) = requested();
        let mut none_free = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        let _ = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut none_free,
            &crate::factory::placing::Alone,
        )
        .unwrap();
        assert!(has_step(&rig, &run, "gate-queued 1 gate "));
    }

    #[test]
    fn a_gate_at_a_host_placed_this_pass_that_waits_gives_its_slot_back() {
        let (rig, run) = requested();
        rig.worker.on_room(Err(NO_ROOM.into()));
        let ctx = rig.ctx();
        let events = rig.events(&run);
        let seen = read_progress(&events);
        let gate = Gate {
            ctx: &ctx,
            run: &run,
            shared: &shared(),
            room: &crate::factory::placing::Alone,
            issue: run.issue(),
            pr: seen.last_pr.clone().unwrap().pr,
            url: seen.last_pr.unwrap().url,
            session: session_id(&seen.thread_id.unwrap()).unwrap(),
            read: None,
            issue_body: std::cell::OnceCell::new(),
            slot_wait: std::cell::Cell::new(None),
            provider: foundry_proto::factory::Provider::Claude,
        };
        let req = Log::read(&events).gates.reqs.last().cloned().unwrap();
        let mut slots = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        assert!(matches!(
            gate.read_gate(req, &mut slots, true).unwrap(),
            GateStep::Waiting { .. }
        ));
        assert_eq!(slots.gates_free, 1, "the slot is given back");
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_gate_at_a_host_placed_this_pass_that_waits_on_its_pause_gives_its_slot_back() {
        let (rig, run) = requested();
        rig.worker
            .on_rest(Err(WorkerError::Unreachable(PAUSING.into())));
        let ctx = rig.ctx();
        let events = rig.events(&run);
        let seen = read_progress(&events);
        let gate = Gate {
            ctx: &ctx,
            run: &run,
            shared: &shared(),
            room: &crate::factory::placing::Alone,
            issue: run.issue(),
            pr: seen.last_pr.clone().unwrap().pr,
            url: seen.last_pr.unwrap().url,
            session: session_id(&seen.thread_id.unwrap()).unwrap(),
            read: None,
            issue_body: std::cell::OnceCell::new(),
            slot_wait: std::cell::Cell::new(None),
            provider: foundry_proto::factory::Provider::Claude,
        };
        let req = Log::read(&events).gates.reqs.last().cloned().unwrap();
        let mut slots = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        assert_eq!(
            gate.read_gate(req, &mut slots, true).unwrap(),
            GateStep::Waiting {
                reason: PAUSING.into()
            }
        );
        assert_eq!(slots.gates_free, 1, "the slot is given back");
        assert!(rig.worker.gate_rooms().is_empty(), "no room is asked");
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_gate_at_a_host_holds_a_gate_slot_only_once_it_is_made() {
        let (rig, run) = requested();
        assert!(gate_running(&rig.events(&run)));
        assert!(!gate_holds_slot(&rig.events(&run)));
        rig.step(&run, &format!("gate-created 1 {}", gate_ws(1).0));
        assert!(gate_holds_slot(&rig.events(&run)));
        let (rig, run, _hub) = built();
        rig.step(
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} {}", machine()),
        );
        assert!(gate_holds_slot(&rig.events(&run)));
    }

    fn go_with(rig: &Rig, run: &RunId, gates_free: u32) -> (Result<GateStep, RunError>, u32) {
        let mut slots = Slots {
            runs_free: 0,
            gates_free,
        };
        let step = advance(
            &rig.ctx(),
            run,
            &shared(),
            &mut slots,
            &crate::factory::placing::Alone,
        );
        (step, slots.gates_free)
    }

    fn times_left(rig: &Rig, run: &RunId) -> usize {
        rig.events(run)
            .iter()
            .filter(|event| {
                event.data["step"] == "machine-wait-over"
                    && event
                        .cause
                        .as_ref()
                        .is_some_and(|cause| cause["reason"] == "gate-queue-left")
            })
            .count()
    }

    fn held(rig: &Rig, run: &RunId) -> bool {
        let seen = read_progress(&rig.events(run));
        assert_ne!(seen.gate_queue_holds, seen.clock_runs());
        seen.gate_queue_holds
    }

    fn queued_after_the_request() -> (Rig, RunId) {
        let (rig, run) = requested();
        rig.step(&run, "gate-queued 1 gate 1000");
        assert!(held(&rig, &run));
        (rig, run)
    }

    #[test]
    fn a_gate_at_a_host_is_out_of_the_time_limit_only_while_a_slot_is_what_it_waits_for() {
        let wait = |rig: &Rig, reason: &str| {
            if reason == PAUSING {
                rig.worker
                    .on_rest(Err(WorkerError::Unreachable(reason.into())));
            } else {
                rig.worker.on_room(Err(reason.into()));
            }
        };
        for reason in [PAUSING, NO_ROOM] {
            let (rig, run) = queued_after_the_request();
            for left in 1..=2 {
                for _ in 0..2 {
                    wait(&rig, reason);
                    let (step, free) = go_with(&rig, &run, 1);
                    let reason = reason.into();
                    assert_eq!(step.unwrap(), GateStep::Waiting { reason });
                    assert_eq!(free, 1);
                    assert!(!held(&rig, &run));
                    assert_eq!(times_left(&rig, &run), left);
                }
                for _ in 0..2 {
                    let (step, _) = go_with(&rig, &run, 0);
                    let reason = NO_GATE_SLOT.into();
                    assert_eq!(step.unwrap(), GateStep::Waiting { reason });
                    assert!(held(&rig, &run));
                    let queued = step_count(&rig, &run, "gate-queued 1 gate 1000");
                    assert_eq!(queued, left + 1);
                }
            }
        }
    }

    #[test]
    fn a_gate_at_a_host_that_fails_to_be_made_is_back_in_the_time_limit() {
        let (rig, run) = queued_after_the_request();
        rig.worker
            .on_rest(Err(WorkerError::Failed("disk full".into())));
        assert!(go_with(&rig, &run, 1).0.is_err());
        assert!(!held(&rig, &run));

        let (rig, run) = queued_after_the_request();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("no answer".into())));
        let _ = go_with(&rig, &run, 1);
        assert_eq!(creates(&rig), 1);
        assert!(!has_step(&rig, &run, "gate-created "));
        assert!(!held(&rig, &run));
    }

    #[test]
    fn a_gate_that_waits_is_not_a_step_that_ends_a_stuck_path() {
        let waiting = GateStep::Waiting {
            reason: NO_ROOM.into(),
        };
        assert!(matches!(stuck_path_end(waiting), Err(RunError::Invalid(_))));
    }
}

mod a_busy_fleet_makes_the_gate_wait {
    use super::gate_session_in_ci::{gate_machine, gsession, on};
    use super::*;
    use foundry_proto::messages::SANDBOX_SINCE;

    fn fleet(
        held: MachineHeld,
        sessions: u32,
        load: f64,
        free_disk: u64,
        online: bool,
    ) -> FleetViewBuilder {
        let view = StoreView::builder()
            .online(builder())
            .sample(sample(machine(), sessions).with(|s| {
                s.load_per_core = load;
                s.free_data_volume = Bytes(free_disk);
            }))
            .held(machine(), held)
            .speaks(machine(), SANDBOX_SINCE)
            .session(session_record(
                builder(),
                session(),
                workspace(),
                SessionState::Idle,
            ))
            .turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            });
        if online { view.online(machine()) } else { view }
    }

    const ROOM: u64 = 100_000_000_000;

    fn busy(rig: &mut Rig) {
        rig.view = fleet(gate_machine(), 4, 1.5, ROOM, true).build();
    }

    fn roomy(rig: &mut Rig) {
        rig.view = fleet(gate_machine(), 0, 0.1, ROOM, true).build();
    }

    fn without_review_gate() -> MachineHeld {
        MachineHeld {
            review: false,
            ..gate_machine()
        }
    }

    fn waits(step: GateStep, text: &str) -> String {
        match step {
            GateStep::Waiting { reason } => {
                let placed = format!("waiting for room, 1 of 1 in the gate queue; {text}");
                assert!(reason.starts_with(&placed), "{reason}");
                reason
            }
            other => panic!("expected Waiting, got {other:?}"),
        }
    }

    fn nothing_was_counted_or_placed(rig: &Rig, run: &RunId) {
        assert!(!has_step(rig, run, "gate-could-not-run "));
        assert!(!has_step(rig, run, "gate-waiting "));
        assert!(!has_step(rig, run, "gate-session-requested"));
        assert!(!has_step(rig, run, "gate-requested"));
        assert_eq!(creates(rig), 0);
        assert!(starts(rig).is_empty());
    }

    fn could_not_run_failures(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .iter()
            .filter(|step| step.starts_with("gate-could-not-run "))
            .map(|step| step.split_whitespace().nth(3).unwrap().to_owned())
            .collect()
    }

    fn starts(rig: &Rig) -> Vec<Call> {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::StartGateSession { .. }))
            .collect()
    }

    #[test]
    fn every_machine_at_its_load_limit_makes_the_gate_wait_and_gives_the_slot_back() {
        let (mut rig, run, _hub) = on();
        busy(&mut rig);
        let mut slots = open_slots();
        let step = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut slots,
            &crate::factory::placing::Alone,
        )
        .unwrap();
        let reason = waits(step, "no machine can take the gate: ");
        assert!(reason.contains("load 1.5 over limit 1.0"), "{reason}");
        assert_eq!(slots.gates_free, 1);
        nothing_was_counted_or_placed(&rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-queued 1 review "), 1);
    }

    #[test]
    fn a_machine_at_its_session_limit_still_takes_the_gate_session() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 4, 0.1, ROOM, true).build();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, "gate-session-requested 1 1 "));
        assert!(!has_step(&rig, &run, "gate-queued "));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    #[test]
    fn a_waiting_gate_is_waiting_not_backing_off() {
        let (mut rig, run, _hub) = on();
        busy(&mut rig);
        for _ in 0..12 {
            let step = go(&rig, &run);
            assert!(!matches!(step, GateStep::BackingOff { .. }), "{step:?}");
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        }
        nothing_was_counted_or_placed(&rig, &run);
    }

    #[test]
    fn a_machine_without_review_gate_beside_one_at_its_load_limit_makes_it_wait() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 4, 1.5, ROOM, true)
            .sample(sample(builder(), 0))
            .held(builder(), without_review_gate())
            .speaks(builder(), SANDBOX_SINCE)
            .build();
        let reason = waits(go(&rig, &run), "no machine can take the gate: ");
        assert!(reason.contains("no review-gate"), "{reason}");
        assert!(reason.contains("load 1.5 over limit 1.0"), "{reason}");
        nothing_was_counted_or_placed(&rig, &run);
    }

    #[test]
    fn a_machine_at_its_load_limit_beside_an_offline_one_makes_the_gate_wait() {
        let (mut rig, run, _hub) = on();
        let away = MachineId::random();
        rig.view = fleet(gate_machine(), 4, 1.5, ROOM, true)
            .sample(sample(away, 0))
            .held(away, gate_machine())
            .speaks(away, SANDBOX_SINCE)
            .build();
        let mut settings = shared();
        settings
            .limits
            .insert(away, settings.limits[&machine()].clone());
        let step = advance(
            &rig.ctx(),
            &run,
            &settings,
            &mut open_slots(),
            &crate::factory::placing::Alone,
        )
        .unwrap();
        let reason = waits(step, "no machine can take the gate: ");
        assert!(reason.contains("load 1.5 over limit 1.0"), "{reason}");
        nothing_was_counted_or_placed(&rig, &run);
    }

    #[test]
    fn every_machine_without_review_gate_could_not_run_as_before() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(without_review_gate(), 4, 0.1, ROOM, true).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
    }

    mod council {
        use super::*;
        use crate::factory::config::Review;

        #[test]
        fn a_council_projects_gate_session_goes_to_a_machine_without_review_gate() {
            let (mut rig, run, _hub) = on();
            rig.config.review = Review::Council;
            rig.view = fleet(without_review_gate(), 4, 0.1, ROOM, true).build();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert!(has_step(&rig, &run, "gate-session-requested 1 1 "));
        }

        #[test]
        fn a_review_gate_or_shadow_project_is_still_refused_there() {
            for review in [Review::ReviewGate, Review::Shadow] {
                let (mut rig, run, _hub) = on();
                rig.config.review = review;
                rig.view = fleet(without_review_gate(), 4, 0.1, ROOM, true).build();
                assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
                let cnr = rig
                    .steps(&run)
                    .into_iter()
                    .find(|step| step.starts_with("gate-could-not-run "))
                    .unwrap();
                assert!(cnr.contains("no review-gate"), "{cnr}");
            }
        }

        #[test]
        fn a_council_projects_gate_that_waits_is_queued_as_a_council() {
            let (mut rig, run, _hub) = on();
            rig.config.review = Review::Council;
            rig.view = fleet(without_review_gate(), 4, 1.5, ROOM, true).build();
            waits(go(&rig, &run), "no machine can take the gate: ");
            assert_eq!(step_count(&rig, &run, "gate-queued 1 council "), 1);
            let (attempt, kind, _) = queued(&rig.events(&run)).unwrap();
            assert_eq!((attempt, kind), (1, QueuedKind::Council));
        }
    }

    #[test]
    fn the_only_review_gate_machine_at_a_session_limit_of_0_waits_as_paused() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 0, 0.1, ROOM, true).build();
        let mut settings = shared();
        settings.limits.get_mut(&machine()).unwrap().max_sessions = 0;
        let step = advance(
            &rig.ctx(),
            &run,
            &settings,
            &mut open_slots(),
            &crate::factory::placing::Alone,
        )
        .unwrap();
        let reason = waits(step, "every machine that can take it is paused: ");
        assert!(reason.contains("sessions 0 at limit 0"), "{reason}");
        nothing_was_counted_or_placed(&rig, &run);
    }

    #[test]
    fn the_only_qualifying_machine_over_its_disk_limit_could_not_run_as_before() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 0, 0.1, 1_000, true).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
    }

    #[test]
    fn a_machine_at_its_session_limit_and_over_disk_could_not_run_as_before() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 4, 0.1, 1_000, true).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
    }

    #[test]
    fn the_only_qualifying_machine_offline_could_not_run_as_before() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(gate_machine(), 4, 0.1, ROOM, false).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
    }

    #[test]
    fn after_a_busy_wait_the_next_pass_with_room_places_the_gate_as_attempt_1_k_1() {
        let (mut rig, run, _hub) = on();
        busy(&mut rig);
        waits(go(&rig, &run), "no machine can take the gate: ");
        waits(go(&rig, &run), "no machine can take the gate: ");
        roomy(&mut rig);
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, "gate-session-requested 1 1 "));
        assert_eq!(creates(&rig), 1);
        assert_eq!(starts(&rig).len(), 1);
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    #[test]
    fn a_busy_wait_neither_resets_nor_adds_to_the_could_not_run_failures_recorded() {
        let (mut rig, run, _hub) = on();
        rig.view = fleet(without_review_gate(), 0, 0.1, ROOM, true).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        busy(&mut rig);
        let mut step = go(&rig, &run);
        for _ in 0..4 {
            if !matches!(step, GateStep::BackingOff { .. }) {
                break;
            }
            step = go(&rig, &run);
        }
        waits(step, "no machine can take the gate: ");
        let waited = step_count(&rig, &run, "gate-waiting ");
        for _ in 0..6 {
            waits(go(&rig, &run), "no machine can take the gate: ");
        }
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert_eq!(step_count(&rig, &run, "gate-waiting "), waited);
        rig.view = fleet(without_review_gate(), 0, 0.1, ROOM, true).build();
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 2);
        assert_eq!(could_not_run_failures(&rig, &run), vec!["1", "2"]);
    }

    fn local_fleet(load: f64, online: bool) -> StoreView {
        let view = StoreView::builder()
            .online(builder())
            .sample(sample(machine(), 0).with(|s| s.load_per_core = load))
            .held(
                machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .session(session_record(
                builder(),
                session(),
                workspace(),
                SessionState::Idle,
            ))
            .turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            });
        if online { view.online(machine()) } else { view }.build()
    }

    #[test]
    fn a_local_gate_waits_when_every_machine_is_over_its_load_limit() {
        let (mut rig, run, _hub) = built();
        rig.view = local_fleet(2.0, true);
        let mut slots = open_slots();
        let step = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut slots,
            &crate::factory::placing::Alone,
        )
        .unwrap();
        let reason = waits(step, "no machine can take the gate: ");
        assert!(reason.contains("load 2.0 over limit 1.0"), "{reason}");
        assert_eq!(slots.gates_free, 1);
        nothing_was_counted_or_placed(&rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-queued 1 gate "), 1);
        rig.view = local_fleet(0.1, true);
        rig.worker.on_create(Ok(gate_ws(1)));
        advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut open_slots(),
            &crate::factory::placing::Alone,
        )
        .unwrap();
        assert!(has_step(&rig, &run, "gate-requested 1 1 "));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    #[test]
    fn a_local_gate_busy_wait_keeps_its_could_not_run_failures() {
        let (mut rig, run, _hub) = built();
        rig.view = local_fleet(0.1, false);
        let local = |rig: &Rig| {
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut open_slots(),
                &crate::factory::placing::Alone,
            )
            .unwrap()
        };
        assert!(matches!(local(&rig), GateStep::BackingOff { .. }));
        assert_eq!(could_not_run_failures(&rig, &run), vec!["1"]);
        rig.view = local_fleet(2.0, true);
        let mut step = local(&rig);
        for _ in 0..4 {
            if !matches!(step, GateStep::BackingOff { .. }) {
                break;
            }
            step = local(&rig);
        }
        waits(step, "no machine can take the gate: ");
        for _ in 0..4 {
            waits(local(&rig), "no machine can take the gate: ");
        }
        assert_eq!(could_not_run_failures(&rig, &run), vec!["1"]);
        rig.view = local_fleet(0.1, true);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(local(&rig), GateStep::Running);
        assert!(has_step(&rig, &run, "gate-requested 1 2 "));
        assert_eq!(could_not_run_failures(&rig, &run), vec!["1"]);
    }

    mod machine_pause {
        use super::*;

        const PAUSED: &str = "every machine that can take it is paused: ";

        fn paused() -> foundry_proto::settings::SharedSettings {
            let mut settings = shared();
            settings.paused.insert(machine());
            settings
        }

        fn step_with(
            rig: &Rig,
            run: &RunId,
            settings: &foundry_proto::settings::SharedSettings,
        ) -> GateStep {
            advance(
                &rig.ctx(),
                run,
                settings,
                &mut open_slots(),
                &crate::factory::placing::Alone,
            )
            .unwrap()
        }

        #[test]
        fn a_gate_session_waits_while_its_only_machine_is_paused_and_starts_once_unpaused() {
            let (mut rig, run, _hub) = on();
            roomy(&mut rig);
            for _ in 0..6 {
                let reason = waits(step_with(&rig, &run, &paused()), PAUSED);
                assert!(reason.ends_with(": paused"), "{reason}");
            }
            nothing_was_counted_or_placed(&rig, &run);
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(step_with(&rig, &run, &shared()), GateStep::Running);
            assert!(has_step(&rig, &run, "gate-session-requested 1 1 "));
            assert!(!has_step(&rig, &run, "gate-could-not-run "));
        }

        #[test]
        fn a_paused_machine_beside_a_busy_one_makes_the_gate_session_wait_as_paused() {
            let (mut rig, run, _hub) = on();
            let away = MachineId::random();
            rig.view = fleet(gate_machine(), 4, 1.5, ROOM, true)
                .sample(sample(away, 0))
                .held(away, gate_machine())
                .speaks(away, SANDBOX_SINCE)
                .online(away)
                .build();
            let mut settings = shared();
            settings
                .limits
                .insert(away, settings.limits[&machine()].clone());
            settings.paused.insert(away);
            let reason = waits(step_with(&rig, &run, &settings), PAUSED);
            assert!(reason.contains("load 1.5 over limit 1.0"), "{reason}");
            assert!(reason.contains(": paused"), "{reason}");
            nothing_was_counted_or_placed(&rig, &run);
        }

        #[test]
        fn a_local_gate_waits_while_its_only_machine_is_paused_and_runs_once_unpaused() {
            let (mut rig, run, _hub) = built();
            rig.view = local_fleet(0.1, true);
            let mut slots = open_slots();
            let step = advance(
                &rig.ctx(),
                &run,
                &paused(),
                &mut slots,
                &crate::factory::placing::Alone,
            )
            .unwrap();
            let reason = waits(step, PAUSED);
            assert!(reason.ends_with(": paused"), "{reason}");
            assert_eq!(slots.gates_free, 1);
            for _ in 0..4 {
                waits(step_with(&rig, &run, &paused()), PAUSED);
            }
            nothing_was_counted_or_placed(&rig, &run);
            rig.worker.on_create(Ok(gate_ws(1)));
            assert_eq!(step_with(&rig, &run, &shared()), GateStep::Running);
            assert!(has_step(&rig, &run, "gate-requested 1 1 "));
            assert!(!has_step(&rig, &run, "gate-could-not-run "));
        }
    }

    mod codex_builds {
        use super::*;
        use crate::factory::runs::testing::ON_CODEX;
        use foundry_proto::factory::{ClaudeCode, Provider};

        fn gated(on_codex: bool) -> (Rig, RunId, GateStep) {
            let (mut rig, run, _hub) = built();
            if on_codex {
                rig.step(&run, ON_CODEX);
            }
            let held = MachineHeld {
                claude: Some(ClaudeCode { version: None }),
                ..gate_machine()
            };
            rig.view = fleet(held, 0, 0.1, ROOM, true).build();
            rig.worker.on_create(Ok(gate_ws(1)));
            let step = advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut open_slots(),
                &crate::factory::placing::Alone,
            )
            .unwrap();
            (rig, run, step)
        }

        #[derive(Default)]
        struct Asked(std::sync::Mutex<Vec<Provider>>);

        impl placing::GateRoom for Asked {
            fn wait(&self, wait: placing::GateWait<'_>) -> placing::InLine {
                self.0.lock().unwrap().push(wait.provider);
                placing::Alone.wait(wait)
            }

            fn place(
                &self,
                view: &dyn crate::factory::worker::FleetView,
                settings: &foundry_proto::settings::SharedSettings,
                who: placing::For<'_>,
                need: placing::Need,
                run: &RunId,
                name: &str,
            ) -> Result<MachineId, placing::Refused> {
                placing::Alone.place(view, settings, who, need, run, name)
            }
        }

        #[test]
        fn a_gate_with_no_room_joins_the_queue_for_the_agent_of_its_run() {
            for (on_codex, agent) in [(true, Provider::Codex), (false, Provider::Claude)] {
                let (mut rig, run, _hub) = built();
                if on_codex {
                    rig.step(&run, ON_CODEX);
                }
                busy(&mut rig);
                let room = Asked::default();
                let step = advance(&rig.ctx(), &run, &shared(), &mut open_slots(), &room).unwrap();
                assert_eq!(*room.0.lock().unwrap(), [agent], "{step:?}");
                assert_eq!(creates(&rig), 0);
            }
        }

        #[test]
        fn a_codex_builds_gate_placed_at_once_takes_a_machine_without_claude_code() {
            let (rig, run, step) = gated(true);
            assert!(has_step(&rig, &run, "gate-requested 1 1 "), "{step:?}");
            assert_eq!(creates(&rig), 1);
        }

        #[test]
        fn a_claude_builds_gate_is_still_refused_there() {
            let (rig, run, step) = gated(false);
            assert!(!has_step(&rig, &run, "gate-requested"), "{step:?}");
            assert_eq!(creates(&rig), 0);
        }
    }

    mod allowed_machines {
        use super::*;
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::settings::SharedSettings;
        use std::sync::Arc;

        const NONE_LEFT: &str =
            "no allowed machine is left in the fleet: choose one in Settings → Projects";

        fn mini() -> MachineId {
            MachineId(uuid::Uuid::from_u128(0x4d))
        }

        fn only_on(machines: &[MachineId]) -> SharedSettings {
            let mut settings = shared();
            settings.machines.push(Machine {
                id: mini(),
                name: "mini".into(),
                address: String::new(),
                key: Hex::default(),
            });
            settings
                .limits
                .insert(mini(), settings.limits[&machine()].clone());
            settings.project_factory.insert(
                project_id(),
                ProjectFactory {
                    machines: machines.iter().copied().collect(),
                    ..ProjectFactory::default()
                },
            );
            settings
        }

        fn both_free() -> StoreView {
            fleet(gate_machine(), 0, 0.1, ROOM, true)
                .sample(sample(mini(), 3))
                .held(mini(), gate_machine())
                .speaks(mini(), SANDBOX_SINCE)
                .online(mini())
                .build()
        }

        fn step_with(rig: &Rig, run: &RunId, settings: &SharedSettings) -> GateStep {
            advance(
                &rig.ctx(),
                run,
                settings,
                &mut open_slots(),
                &crate::factory::placing::Alone,
            )
            .unwrap()
        }

        fn created_at(rig: &Rig) -> Vec<Target> {
            calls(rig)
                .into_iter()
                .filter_map(|call| match call {
                    Call::Create { target, .. } => Some(target),
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn a_gate_session_is_made_on_the_allowed_machine_though_another_is_freer() {
            let (mut rig, run, _hub) = on();
            rig.view = both_free();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            step_with(&rig, &run, &only_on(&[mini()]));
            assert_eq!(created_at(&rig), vec![Target::Machine(mini())]);
        }

        #[test]
        fn a_local_gate_is_made_on_the_allowed_machine_though_another_is_freer() {
            let (mut rig, run, _hub) = built();
            rig.view = both_free();
            rig.worker.on_create(Ok(gate_ws(1)));
            step_with(&rig, &run, &only_on(&[mini()]));
            assert_eq!(created_at(&rig), vec![Target::Machine(mini())]);
        }

        #[test]
        fn a_gate_waits_naming_its_offline_allowed_machine_and_counts_no_failure() {
            for (mut rig, run, _hub) in [on(), built()] {
                rig.view = fleet(gate_machine(), 0, 0.1, ROOM, true).build();
                for _ in 0..4 {
                    waits(
                        step_with(&rig, &run, &only_on(&[mini()])),
                        "waiting for an allowed machine: mini: offline",
                    );
                }
                nothing_was_counted_or_placed(&rig, &run);
            }
        }

        #[test]
        fn a_gate_waits_when_no_allowed_machine_is_left_in_the_fleet() {
            for (mut rig, run, _hub) in [on(), built()] {
                rig.view = both_free();
                let mut settings = only_on(&[mini()]);
                settings.machines.retain(|m| m.id != mini());
                waits(step_with(&rig, &run, &settings), NONE_LEFT);
                nothing_was_counted_or_placed(&rig, &run);
            }
        }

        #[test]
        fn the_hours_a_gate_waits_for_its_allowed_machine_are_left_out_of_the_time_limit() {
            use crate::factory::runs::building::{LimitStep, time_limit};
            for (mut rig, run, _hub) in [on(), built()] {
                let began = rig.events(&run).last().unwrap().ms;
                assert!(crate::wall::system_ms() - began > 100 * 60 * 60 * 1000);
                rig.ledger = rig.ledger.at(1).with_wall(Arc::new(move || began));
                rig.view = both_free();
                let mut settings = only_on(&[mini()]);
                settings.paused.insert(mini());
                for _ in 0..2 {
                    waits(
                        step_with(&rig, &run, &settings),
                        "waiting for an allowed machine: mini: paused",
                    );
                    assert_eq!(
                        time_limit(&rig.ctx(), &run, &[]).unwrap(),
                        LimitStep::Within
                    );
                }
                nothing_was_counted_or_placed(&rig, &run);
                let markers = rig
                    .events(&run)
                    .iter()
                    .filter(|event| event.data["step"] == "machine-waiting")
                    .count();
                assert_eq!(markers, 1);
                settings.paused.clear();
                rig.worker.on_create(Ok(gate_ws(1)));
                rig.worker.on_start_session(Ok(gsession(1)));
                step_with(&rig, &run, &settings);
                assert_eq!(created_at(&rig), vec![Target::Machine(mini())]);
            }
        }

        fn over(rig: &Rig, run: &RunId) -> Vec<u64> {
            rig.events(run)
                .iter()
                .filter(|event| event.data["step"] == "machine-wait-over")
                .map(|event| event.ms)
                .collect()
        }

        fn the_wait_stops_excusing_time(change: impl Fn(&mut SharedSettings), gates_free: u32) {
            use crate::factory::runs::building::excused_waits;
            for (mut rig, run, _hub) in [on(), built()] {
                rig.view = both_free();
                let mut settings = only_on(&[mini()]);
                settings.paused.insert(mini());
                waits(
                    step_with(&rig, &run, &settings),
                    "waiting for an allowed machine: mini: paused",
                );
                assert!(over(&rig, &run).is_empty());
                change(&mut settings);
                for _ in 0..2 {
                    let step = advance(
                        &rig.ctx(),
                        &run,
                        &settings,
                        &mut Slots {
                            runs_free: 1,
                            gates_free,
                        },
                        &crate::factory::placing::Alone,
                    )
                    .unwrap();
                    assert!(
                        matches!(step, GateStep::Waiting { .. } | GateStep::Queued),
                        "{step:?}"
                    );
                    let ended = over(&rig, &run);
                    assert_eq!(ended.len(), 1, "{step:?}");
                    let excused = excused_waits(&rig.events(&run), ended[0] + 1_000_000);
                    assert!(excused.iter().all(|(_, to)| *to <= ended[0]), "{excused:?}");
                }
            }
        }

        #[test]
        fn a_list_cleared_while_a_gate_waits_brings_the_time_limit_back() {
            the_wait_stops_excusing_time(
                |settings| {
                    settings.project_factory.clear();
                    let every = settings.machines.iter().map(|m| m.id).collect::<Vec<_>>();
                    settings.paused.extend(every);
                },
                1,
            );
        }

        #[test]
        fn a_gate_that_waits_for_a_gate_slot_no_longer_waits_for_its_allowed_machine() {
            the_wait_stops_excusing_time(|_| {}, 0);
        }

        #[test]
        fn a_session_that_goes_back_to_work_ends_its_gates_wait() {
            for (mut rig, run, _hub) in [on(), built()] {
                rig.view = both_free();
                let mut settings = only_on(&[mini()]);
                settings.paused.insert(mini());
                waits(
                    step_with(&rig, &run, &settings),
                    "waiting for an allowed machine: mini: paused",
                );
                assert!(over(&rig, &run).is_empty());
                show(&mut rig, &run, SessionState::Working, 1, &[]);
                for _ in 0..2 {
                    assert_eq!(step_with(&rig, &run, &settings), GateStep::NotReady);
                    assert_eq!(over(&rig, &run).len(), 1);
                }
                rig.view = both_free();
                waits(
                    step_with(&rig, &run, &settings),
                    "waiting for an allowed machine: mini: paused",
                );
                assert!(crate::factory::runs::building::waits_for_a_machine(
                    &rig.events(&run)
                ));
            }
        }
    }
}
