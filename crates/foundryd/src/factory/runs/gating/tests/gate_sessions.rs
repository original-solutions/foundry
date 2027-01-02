use super::*;
use crate::factory::runs::directing;

mod gate_session {
    use super::*;

    const AC: &str = "## Acceptance criteria\n\n- [ ] It works.\n";

    fn on(body: &str) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.review_gate = true;
        rig.sim.set_body(body);
        (rig, run, hub)
    }

    #[test]
    fn with_no_acceptance_criteria_the_run_asks_for_them_and_places_no_gate() {
        let (rig, run, hub) = on("Do the thing.");
        assert_eq!(go(&rig, &run), GateStep::NeedsInfo);
        assert!(
            rig.sim
                .comments()
                .iter()
                .any(|comment| comment.starts_with("The issue has no acceptance criteria.")),
            "{:?}",
            rig.sim.comments()
        );
        assert!(
            !rig.sim
                .comments()
                .iter()
                .any(|comment| comment.contains("The factory needs answers"))
        );
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
        assert_eq!(creates(&rig), 0);
        ended_and_archived_once(&rig);
        assert!(!has_step(&rig, &run, "gate-requested"));
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(rig.events(&run).last().unwrap().event, "finished");
        assert_eq!(go(&rig, &run), GateStep::NotReady);
    }

    #[test]
    fn a_stop_with_no_acceptance_criteria_is_one_the_director_leaves_to_a_person() {
        let (rig, run, _) = on("Do the thing.");
        assert_eq!(go(&rig, &run), GateStep::NeedsInfo);
        let events = rig.events(&run);
        let posted = events
            .iter()
            .find(|event| event.event == "questions_posted")
            .unwrap();
        assert_eq!(
            posted.cause.as_ref().unwrap()["reason"],
            "no-acceptance-criteria"
        );
        let mut seen = rig.ctx().seen(&run).unwrap();
        seen.approved_at = Some("2026-10-04T10:00:00Z".into());
        let left = directing::left_for_person(&directing::Stopped {
            seen: &seen,
            held: None,
            answered: 0,
            answers_per_issue: 1,
        });
        assert_eq!(left.as_deref(), Some(directing::NO_CRITERIA));
    }

    fn ended_and_archived_once(rig: &Rig) {
        let ends = calls(rig)
            .into_iter()
            .filter(|call| *call == end_of_build())
            .count();
        assert_eq!(ends, 1, "{:?}", calls(rig));
        assert_eq!(archived(rig), vec![workspace()]);
    }

    fn asked(rig: &Rig) -> usize {
        rig.sim
            .comments()
            .iter()
            .filter(|comment| comment.starts_with("The issue has no acceptance criteria."))
            .count()
    }

    #[test]
    fn a_pass_cut_anywhere_on_the_no_criteria_path_asks_once_and_ends_needs_info_on_the_next() {
        let mut cut_after_the_event = 0;
        for checks in 0..40 {
            let (mut rig, run, hub) = on("Do the thing.");
            rig.guard = Box::new(HeldFor::new(checks));
            if try_go(&rig, &run).is_ok() {
                continue;
            }
            let events = rig.events(&run);
            let recorded = events.iter().any(|event| event.event == "questions_posted");
            if recorded && events.iter().all(|event| event.event != "finished") {
                cut_after_the_event += 1;
            }
            let moved = events
                .iter()
                .rev()
                .find(|event| event.event == "state_changed")
                .is_some_and(|event| event.data["to"] == "needs-info");
            rig.guard = Box::new(AlwaysHeld(1));

            if moved {
                assert_eq!(
                    super::super::super::super::building::advance(&rig.ctx(), &run).unwrap(),
                    super::super::super::super::building::BuildStep::NeedsInfo,
                    "{checks}"
                );
            } else {
                assert_eq!(go(&rig, &run), GateStep::NeedsInfo, "{checks}");
            }
            assert_eq!(asked(&rig), 1, "{checks}: {:?}", rig.sim.comments());
            assert_eq!(rig.sim.labels(), ["factory:needs-info"], "{checks}");
            assert_eq!(creates(&rig), 0, "{checks}");
            assert!(calls(&rig).contains(&end_of_build()), "{checks}");
            assert!(
                archived(&rig).iter().all(|gone| *gone == workspace()),
                "{checks}"
            );
            assert!(!archived(&rig).is_empty(), "{checks}");
            assert!(hub.lock().pulls[&12].draft, "{checks}");
            assert_eq!(
                rig.events(&run).last().unwrap().event,
                "finished",
                "{checks}"
            );
        }
        assert!(cut_after_the_event > 0);
    }

    #[test]
    fn a_post_that_landed_with_its_answer_lost_is_not_posted_again() {
        let (rig, run, hub) = on("Do the thing.");
        rig.sim.lose(NO_CRITERIA, 1);

        assert!(try_go(&rig, &run).is_err());
        assert_eq!(asked(&rig), 1);
        assert!(
            rig.events(&run)
                .iter()
                .all(|event| event.event != "questions_posted")
        );

        assert_eq!(go(&rig, &run), GateStep::NeedsInfo);
        assert_eq!(asked(&rig), 1, "{:?}", rig.sim.comments());
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
        assert_eq!(creates(&rig), 0);
        ended_and_archived_once(&rig);
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(rig.events(&run).last().unwrap().event, "finished");
    }

    #[test]
    fn a_gate_that_could_not_run_is_archived_or_left_before_the_run_asks_for_criteria() {
        for (unreachable, ended) in [(1, "gate-archived 1"), (usize::MAX, "gate-left 1 ")] {
            let (mut rig, run, _hub) = on(AC);
            place(&mut rig, &run, 1, 1);
            rig.step(&run, "gate-could-not-run 1 1 1 - disk full");
            rig.sim.set_body("Do the thing.");
            let mut step = GateStep::NotReady;
            for pass in 0..12 {
                if pass < unreachable {
                    rig.worker
                        .on_archive(Err(WorkerError::Unreachable("no route".into())));
                }
                step = go(&rig, &run);
                if step == GateStep::NeedsInfo {
                    break;
                }
                assert!(!has_step(&rig, &run, "questions-commenting"), "{ended}");
                rig.clock.advance(Duration::from_secs(60));
            }

            assert_eq!(step, GateStep::NeedsInfo, "{ended}");
            let steps = rig.steps(&run);
            let at = |prefix: &str| steps.iter().position(|step| step.starts_with(prefix));
            assert!(
                at(ended).unwrap() < at("questions-commenting").unwrap(),
                "{steps:?}"
            );
        }
    }

    #[test]
    fn with_acceptance_criteria_the_gate_goes_on_to_place() {
        let (rig, run, _hub) = on(AC);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_ne!(go(&rig, &run), GateStep::NeedsInfo);
    }

    #[test]
    fn an_issue_read_that_fails_places_nothing_posts_nothing_and_the_next_pass_places_the_gate() {
        let (rig, run, _hub) = on(AC);
        let issue_views = || {
            rig.sim
                .calls()
                .iter()
                .filter(|call| call.join(" ").contains("issue view"))
                .count()
        };
        rig.sim.fail("issue view", 1);

        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(issue_views(), 1);
        assert_eq!(creates(&rig), 0);
        assert_eq!(asked(&rig), 0);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(!has_step(&rig, &run, "questions-commenting"));
        assert!(!rig.finished(&run));

        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_pass_with_the_key_on_reads_the_issue_once() {
        let (rig, run, _hub) = on(AC);
        rig.worker.on_create(Ok(gate_ws(1)));
        let before = rig.sim.calls().len();

        assert_eq!(go(&rig, &run), GateStep::Running);

        let reads = rig.sim.calls()[before..]
            .iter()
            .filter(|call| call.join(" ").contains("issue view"))
            .count();
        assert_eq!(reads, 1);
    }

    fn snapped_with(body: &str, live: &str) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on(live);
        let mut snapshot = (*snapshot_holding(&["factory:building"], &[LOGIN], UPDATED)).clone();
        snapshot.issues[0].body = body.into();
        rig.snapshot = Some(Arc::new(snapshot));
        (rig, run, hub)
    }

    fn issue_views(rig: &Rig) -> usize {
        rig.sim
            .calls()
            .iter()
            .filter(|call| call.join(" ").contains("issue view"))
            .count()
    }

    #[test]
    fn criteria_the_snapshot_holds_place_the_gate_with_no_live_issue_read() {
        let (rig, run, _hub) = snapped_with(AC, "Do the thing.");
        rig.worker.on_create(Ok(gate_ws(1)));

        assert_eq!(go(&rig, &run), GateStep::Running);

        assert_eq!(creates(&rig), 1);
        assert_eq!(asked(&rig), 0);
        assert_eq!(issue_views(&rig), 0);
    }

    #[test]
    fn a_snapshot_body_with_no_criteria_is_read_live_before_the_run_stops() {
        let (rig, run, _hub) = snapped_with("Do the thing.", AC);
        rig.worker.on_create(Ok(gate_ws(1)));

        assert_eq!(go(&rig, &run), GateStep::Running);

        assert_eq!(asked(&rig), 0);
        assert_eq!(creates(&rig), 1);
        assert_eq!(issue_views(&rig), 1);
    }

    #[test]
    fn with_no_criteria_in_the_snapshot_or_live_the_run_asks_for_them_and_places_no_gate() {
        let (rig, run, _hub) = snapped_with("Do the thing.", "Do the thing.");

        assert_eq!(go(&rig, &run), GateStep::NeedsInfo);

        assert_eq!(asked(&rig), 1);
        assert_eq!(creates(&rig), 0);
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
    }

    #[test]
    fn with_the_key_off_an_issue_with_no_criteria_is_gated_as_before() {
        let (rig, run, _hub) = built();
        rig.sim.set_body("Do the thing.");
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
    }
}

pub(in crate::factory::runs::gating::tests) mod gate_session_in_ci {
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::worker::{FactoryFile, FileRead};

    const AC: &str = "## Acceptance criteria\n\n- [ ] It works.\n";
    pub(in crate::factory::runs::gating::tests) const PASSING: &str =
        "criterion: It works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n";
    pub(in crate::factory::runs::gating::tests) const FAILING: &str = "criterion: It works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: fail\nreason: it breaks\n";

    pub(in crate::factory::runs::gating::tests) fn gsession(k: u32) -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x6e0 + u128::from(k)))
    }

    pub(in crate::factory::runs::gating::tests) fn gate_machine() -> MachineHeld {
        MachineHeld {
            logins: vec![LOGIN.into()],
            skill: true,
            review: true,
            sandbox: Some(true),
            gateway: Some(foundry_proto::factory::GatewayKeys {
                key: true,
                management: false,
                url: foundry_proto::factory::GatewayUrlSource::Stored,
            }),
            ..Default::default()
        }
    }

    fn session_machine(view: FleetViewBuilder, online: bool) -> FleetViewBuilder {
        machine_as(
            view,
            online,
            gate_machine(),
            foundry_proto::messages::SANDBOX_SINCE,
        )
    }

    fn machine_as(
        view: FleetViewBuilder,
        online: bool,
        held: MachineHeld,
        protocol: u16,
    ) -> FleetViewBuilder {
        let view = view.online(builder()).sample(sample(machine(), 0));
        let view = if online { view.online(machine()) } else { view };
        view.held(machine(), held).speaks(machine(), protocol)
    }

    pub(in crate::factory::runs::gating::tests) fn on() -> (Rig, RunId, Arc<Hub>) {
        on_with(gate_machine(), foundry_proto::messages::SANDBOX_SINCE)
    }

    pub(in crate::factory::runs::gating::tests) fn on_hiding() -> (Rig, RunId, Arc<Hub>) {
        on_in(
            super::gate_a_failed_attempt_goes_back_into_the_session::built_hiding(),
            gate_machine(),
            foundry_proto::messages::SANDBOX_SINCE,
        )
    }

    pub(in crate::factory::runs::gating::tests) fn on_attempt(
        attempt: u32,
    ) -> (Rig, RunId, Arc<Hub>) {
        on_in(
            built_attempt(attempt),
            gate_machine(),
            foundry_proto::messages::SANDBOX_SINCE,
        )
    }

    fn on_with(held: MachineHeld, protocol: u16) -> (Rig, RunId, Arc<Hub>) {
        on_in(built(), held, protocol)
    }

    pub(in crate::factory::runs::gating::tests) fn on_in(
        (mut rig, run, hub): (Rig, RunId, Arc<Hub>),
        held: MachineHeld,
        protocol: u16,
    ) -> (Rig, RunId, Arc<Hub>) {
        rig.view = machine_as(StoreView::builder(), true, held, protocol)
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
            })
            .build();
        rig.config.review_gate = true;
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        rig.sim.set_body(AC);
        hub.set_changed(&[("src/lib.rs", None)]);
        (rig, run, hub)
    }

    pub(in crate::factory::runs::gating::tests) fn view(
        rig: &mut Rig,
        run: &RunId,
        build: SessionState,
        gate: Option<(u32, SessionState)>,
        gone: Option<Duration>,
    ) {
        view_at(rig, run, build, gate, gone, 1);
    }

    pub(in crate::factory::runs::gating::tests) fn view_at(
        rig: &mut Rig,
        run: &RunId,
        build: SessionState,
        gate: Option<(u32, SessionState)>,
        gone: Option<Duration>,
        turn: u64,
    ) {
        let gate = gate.map(|(k, state)| (k, last_started(rig, run, k), state));
        rig.view = built_with(run, build, gate, gone, turn).build();
    }

    fn last_started(rig: &Rig, run: &RunId, k: u32) -> SessionId {
        Log::read(&rig.events(run))
            .gates
            .reqs
            .iter()
            .find(|req| req.k == k)
            .and_then(|req| req.session_id.as_ref().or(req.retired.last()))
            .map_or(gsession(k), |id| SessionId(id.parse().unwrap()))
    }

    pub(in crate::factory::runs::gating::tests) fn built_at(
        run: &RunId,
        build: SessionState,
        gate: Option<(u32, SessionState)>,
        gone: Option<Duration>,
        turn: u64,
    ) -> FleetViewBuilder {
        let gate = gate.map(|(k, state)| (k, gsession(k), state));
        built_with(run, build, gate, gone, turn)
    }

    fn built_with(
        run: &RunId,
        build: SessionState,
        gate: Option<(u32, SessionId, SessionState)>,
        gone: Option<Duration>,
        turn: u64,
    ) -> FleetViewBuilder {
        let mut view = session_machine(StoreView::builder(), gone.is_none())
            .session(session_record(builder(), session(), workspace(), build))
            .turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn,
                prompts: turn,
                question: false,
            });
        if let Some((k, id, state)) = gate {
            view = view
                .session(session_record(machine(), id, gate_ws(k), state))
                .workspace(workspace_record(machine(), gate_ws(k), &gate::name(run, k)));
            if state != SessionState::Working {
                view = view.turn(SessionTurn {
                    session: id,
                    workspace: gate_ws(k),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                });
            }
        }
        if let Some(span) = gone {
            view = view.unreachable(machine(), span);
        }
        view
    }

    pub(in crate::factory::runs::gating::tests) fn receipt(text: &str) -> FileRead {
        FileRead {
            text: Some(text.into()),
            head: HEAD.into(),
            blobs: ["src/it.rs".to_owned(), "src/lib.rs".to_owned()].into(),
            texts: [("src/it.rs".to_owned(), "#[test]\nfn it() {}\n".to_owned())].into(),
            ..FileRead::default()
        }
    }

    pub(in crate::factory::runs::gating::tests) fn pushed(hub: &Hub, round: u32) -> String {
        let head = format!("{round:040x}");
        hub.set_head(&head);
        head
    }

    pub(in crate::factory::runs::gating::tests) fn receipt_on(text: &str, head: &str) -> FileRead {
        FileRead {
            head: head.into(),
            ..receipt(text)
        }
    }

    pub(in crate::factory::runs::gating::tests) fn green(hub: &Hub) {
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "completed", Some("success"), ACTIONS_APP_ID),
            ],
        );
    }

    pub(in crate::factory::runs::gating::tests) fn red(hub: &Hub) {
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "completed", Some("failure"), ACTIONS_APP_ID),
            ],
        );
    }

    pub(in crate::factory::runs::gating::tests) fn placed(rig: &mut Rig, run: &RunId, k: u32) {
        rig.worker.on_create(Ok(gate_ws(k)));
        rig.worker.on_start_session(Ok(gsession(k)));
        assert_eq!(go(rig, run), GateStep::Running);
        view(
            rig,
            run,
            SessionState::Idle,
            Some((k, SessionState::Working)),
            None,
        );
    }

    pub(in crate::factory::runs::gating::tests) fn idle(rig: &mut Rig, run: &RunId, k: u32) {
        view(
            rig,
            run,
            SessionState::Idle,
            Some((k, SessionState::Idle)),
            None,
        );
    }

    pub(in crate::factory::runs::gating::tests) fn reads(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(|call| {
                matches!(
                    call,
                    Call::FactoryFile {
                        file: FactoryFile::AcReceipt,
                        ..
                    }
                )
            })
            .count()
    }

    pub(in crate::factory::runs::gating::tests) fn starts(rig: &Rig) -> Vec<Call> {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::StartGateSession { .. }))
            .collect()
    }

    pub(in crate::factory::runs::gating::tests) fn creates_of(
        rig: &Rig,
    ) -> Vec<crate::factory::worker::CreateWorkspace> {
        calls(rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    }

    fn reviews(rig: &Rig) -> usize {
        creates_of(rig)
            .iter()
            .filter(|request| is_review_name(&request.name))
            .count()
    }

    fn sent_lines(rig: &Rig) -> Vec<(String, Option<String>)> {
        sends(rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Send { message, .. } => Some((message.line, message.body)),
                _ => None,
            })
            .collect()
    }

    fn reject(rig: &mut Rig, run: &RunId, k: u32) -> GateStep {
        idle(rig, run, k);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        go(rig, run)
    }

    mod read_only_workspace_tag {
        use super::*;

        #[test]
        fn the_gate_session_workspace_is_tagged_with_its_run() {
            let (rig, run, _hub) = on();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(creates_of(&rig)[0].tag.run, run.to_string());
        }
    }

    #[test]
    fn a_ci_attempt_places_one_tokenless_gate_session_and_reads_nothing_yet() {
        let (rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let [request] = &creates_of(&rig)[..] else {
            panic!("expected one create in {:?}", calls(&rig));
        };
        assert_eq!(request.name, "fac/8-1-g1");
        assert!(matches!(request.setup, Setup::None));
        assert!(matches!(
            &request.checkout,
            Checkout::Commit { sha } if sha == HEAD
        ));
        let [
            Call::StartGateSession {
                workspace: started,
                model,
                effort,
                first,
                ..
            },
        ] = &starts(&rig)[..]
        else {
            panic!("expected one gate session in {:?}", calls(&rig));
        };
        assert_eq!(*started, gate_ws(1));
        assert_eq!(*model, rig.settings.fleet.model);
        assert_eq!(*effort, rig.settings.fleet.effort);
        assert!(first.line.contains(BODY_PATH), "{first:?}");
        assert!(
            first
                .body
                .as_deref()
                .is_some_and(|body| body.contains(".factory/ac-receipt.txt")),
            "{first:?}"
        );
        assert_eq!(reviews(&rig), 0);
        assert_eq!(reads(&rig), 0);
        assert!(has_step(&rig, &run, "ci-waiting"));
    }

    #[test]
    fn a_gate_session_that_could_not_be_placed_backs_off_1_2_4_8_then_sticks() {
        let (rig, run, _hub) = on();
        for _ in 0..6 {
            rig.worker
                .on_create(Err(WorkerError::Failed("disk full".into())));
        }
        let mut tries = vec![];
        let mut results = vec![];
        for pass in 1..=30 {
            let before = creates(&rig);
            let step = go(&rig, &run);
            if creates(&rig) > before {
                tries.push(pass);
            }
            let stuck = matches!(step, GateStep::Stuck { .. });
            results.push(step);
            if stuck {
                break;
            }
        }
        assert_eq!(tries, [1, 3, 6, 11, 20]);
        let Some(GateStep::Stuck { reason }) = results.pop() else {
            panic!("expected a stuck run");
        };
        assert!(reason.contains("disk full"), "{reason}");
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 5);
        assert!(starts(&rig).is_empty());
        let finish = rig.events(&run).pop().unwrap();
        assert_eq!(finish.cause.unwrap()["reason"], "gate-could-not-run");
    }

    #[test]
    fn the_first_message_to_the_gate_session_carries_every_criterion_verbatim() {
        let (rig, run, _hub) = on();
        let issue = "## Acceptance criteria\n\n- [ ] It works.\n- [x] It also `ships` fast.\n\n## Other\n- [ ] not one\n";
        rig.sim.set_body(issue);
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let [Call::StartGateSession { first, .. }] = &starts(&rig)[..] else {
            panic!("expected one gate session in {:?}", calls(&rig));
        };
        let body = first.body.as_deref().unwrap();
        assert!(body.contains("It works."), "{body}");
        assert!(body.contains("It also `ships` fast."), "{body}");
        assert!(
            !body
                .lines()
                .any(|line| line.starts_with("criterion: ") && line.contains("not one")),
            "{body}"
        );
        let blocks: Vec<String> = body
            .lines()
            .filter(|line| line.starts_with("criterion: "))
            .map(|line| {
                format!("{line}\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n")
            })
            .collect();
        assert_eq!(blocks.len(), 2, "{body}");
        let read = receipt(&blocks.join("\n"));
        let verdict = crate::factory::receipt::check(&crate::factory::receipt::Attempt {
            issue_body: issue,
            receipt: read.text.as_deref().unwrap(),
            blobs: &read.blobs,
            test_texts: &read.texts,
            not_executed: &std::collections::BTreeSet::new(),
        });
        assert_eq!(
            verdict,
            crate::factory::receipt::Verdict::Accepted,
            "{body}"
        );
    }

    #[test]
    fn the_receipt_is_checked_against_the_criteria_read_at_placement_with_no_second_issue_read() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.sim
            .set_body("## Acceptance criteria\n\n- [ ] Something else entirely.\n");
        let start = issue_views(&rig.sim.calls(), ISSUE);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let per_pass = issue_views(&rig.sim.calls(), ISSUE) - start;
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        let before = issue_views(&rig.sim.calls(), ISSUE);
        let step = go(&rig, &run);
        assert_ne!(step, GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-receipt-passed"));
        assert!(!has_step(&rig, &run, "gate-receipt-failed"));
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE) - before, per_pass);
    }

    #[test]
    fn a_gate_session_is_running_until_its_receipt_is_decided() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        assert!(gate_session_running(&rig.events(&run)));
        green(&hub);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed"));
        assert!(!gate_session_running(&rig.events(&run)));
        assert!(gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_merge_conflict_after_a_passing_receipt_sends_back_and_frees_the_gate() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed"));
        assert!(gate_holds_slot(&rig.events(&run)));
        hub.set_mergeable("CONFLICTING");
        let step = go(&rig, &run);
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 conflict"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn an_unreachable_machine_at_the_gate_session_start_waits_and_does_not_spend_a_try() {
        let (rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-session-lost"));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(!archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_machine_unreachable_at_the_gate_session_start_for_five_minutes_could_not_run() {
        let (mut rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            None,
            Some(gate::MACHINE_GONE_AFTER),
        );
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("no route".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert!(archived(&rig).contains(&gate_ws(1)) || has_step(&rig, &run, "gate-left "));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn a_gate_session_idle_before_its_first_prompt_has_not_finished_a_turn() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Idle)),
            None,
        );
        let bare = session_machine(StoreView::builder(), true)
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
            })
            .session(session_record(
                machine(),
                gsession(1),
                gate_ws(1),
                SessionState::Idle,
            ))
            .workspace(workspace_record(
                machine(),
                gate_ws(1),
                &gate::name(&run, 1),
            ))
            .turn(SessionTurn {
                session: gsession(1),
                workspace: gate_ws(1),
                project: project_id(),
                turn: 0,
                prompts: 1,
                question: false,
            })
            .build();
        rig.view = bare;
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(reads(&rig), 0);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
    }

    #[test]
    fn with_no_free_gate_slot_the_attempt_is_queued_and_places_nothing() {
        let (rig, run, _hub) = on();
        let mut none = Slots {
            runs_free: 1,
            gates_free: 0,
        };
        let step = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut none,
            &crate::factory::placing::Alone,
        )
        .unwrap();
        assert_eq!(step, GateStep::Queued);
        assert_eq!(creates(&rig), 0);
        assert!(starts(&rig).is_empty());
    }

    #[test]
    fn the_issue_is_read_once_per_attempt_and_a_busy_session_holds_a_red_check() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        red(&hub);
        let issue_reads = || issue_views(&rig.sim.calls(), ISSUE);
        let before = issue_reads();
        for _ in 0..3 {
            assert_eq!(go(&rig, &run), GateStep::Running);
        }
        assert_eq!(issue_reads(), before + 3);
        assert_eq!(reads(&rig), 0);
        assert!(sent_lines(&rig).is_empty());
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn with_no_acceptance_criteria_a_gate_session_attempt_still_asks_and_places_nothing() {
        let (rig, run, _hub) = on();
        rig.sim.set_body("Do the thing.");
        assert_eq!(go(&rig, &run), GateStep::NeedsInfo);
        assert!(starts(&rig).is_empty());
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_rejected_receipt_sends_the_failing_blocks_spends_a_round_and_archives_the_gate() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(sent_lines(&rig).is_empty());
        let step = reject(&mut rig, &run, 1);
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        let [(line, body)] = &sent_lines(&rig)[..] else {
            panic!("expected one send in {:?}", calls(&rig));
        };
        assert!(line.starts_with("The factory gate failed. Read "), "{line}");
        assert!(line.contains(BODY_PATH), "{line}");
        let body = body.as_deref().unwrap();
        assert!(body.starts_with("The acceptance receipt failed"), "{body}");
        assert!(body.contains("it breaks"), "{body}");
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_holds_slot(&rig.events(&run)));
        assert_eq!(reviews(&rig), 0);
        let events = rig.events(&run);
        let spent = Log::read(&events).tally(2);
        assert_eq!(spent.review_rounds, 1);
        assert_eq!(spent.gate_retries, 0);
        view(&mut rig, &run, SessionState::Working, None, None);
        assert_ne!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(sent_lines(&rig).len(), 1);
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 0);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 1);
    }

    #[test]
    fn a_receipt_too_large_to_read_is_rejected_not_missing() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(FileRead {
            text: Some(PASSING.into()),
            head: HEAD.into(),
            too_large: vec!["src/it.rs".into()],
            ..receipt(PASSING)
        }));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    #[test]
    fn the_fifth_rejected_receipt_sticks_review_rounds_spent_without_a_review_url() {
        let (mut rig, run, hub) = on();
        let mut last = GateStep::NotReady;
        for round in 1..=5u32 {
            let turn = u64::from(round);
            rig.worker.on_create(Ok(gate_ws(round)));
            rig.worker.on_start_session(Ok(gsession(round)));
            let mut head = HEAD.to_owned();
            if round > 1 {
                head = pushed(&hub, round);
                reported_again(&mut rig, &run, &hub, turn);
            }
            view_at(&mut rig, &run, SessionState::Idle, None, None, turn);
            assert_eq!(go(&rig, &run), GateStep::Running, "round {round}");
            view_at(
                &mut rig,
                &run,
                SessionState::Idle,
                Some((round, SessionState::Idle)),
                None,
                turn,
            );
            rig.worker.on_factory_file(Ok(receipt_on(FAILING, &head)));
            last = go(&rig, &run);
        }
        assert!(matches!(last, GateStep::Stuck { .. }), "{last:?}");
        let finish = rig.events(&run).pop().unwrap();
        assert_eq!(finish.cause.unwrap()["reason"], "review-rounds-spent");
        let comments = rig.sim.comments();
        assert!(
            comments.iter().any(|comment| comment.contains("it breaks")),
            "{comments:?}"
        );
        assert!(
            comments
                .iter()
                .all(|comment| !comment.contains("issuecomment"))
        );
        assert_eq!(reviews(&rig), 0);
    }

    #[test]
    fn a_passing_receipt_with_a_red_suite_is_sent_back_as_checks_and_spends_a_retry() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 checks"));
        let [(line, body)] = &sent_lines(&rig)[..] else {
            panic!("expected one send in {:?}", calls(&rig));
        };
        assert!(line.starts_with("The factory gate failed."), "{line}");
        assert!(body.as_deref().unwrap().contains("test"), "{body:?}");
        let events = rig.events(&run);
        let spent = Log::read(&events).tally(2);
        assert_eq!(spent.gate_retries, 1);
        assert_eq!(spent.review_rounds, 0);
        assert_eq!(reviews(&rig), 0);
    }

    #[test]
    fn a_gone_machine_backs_off_and_places_the_next_gate() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Working)),
            Some(Duration::from_secs(600)),
        );
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert!(archived(&rig).contains(&gate_ws(1)) || has_step(&rig, &run, "gate-left "));
        view(&mut rig, &run, SessionState::Idle, None, None);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        let mut step = GateStep::NotReady;
        for _ in 0..4 {
            step = go(&rig, &run);
            if step == GateStep::Running {
                break;
            }
        }
        assert_eq!(step, GateStep::Running);
        assert!(
            creates_of(&rig)
                .iter()
                .any(|request| request.name == "fac/8-1-g2")
        );
        assert_eq!(reviews(&rig), 0);
    }

    #[test]
    fn crashes_share_one_count_with_placement_failures_and_the_fifth_sticks() {
        let (mut rig, run, _hub) = on();
        let mut stuck = None;
        for pass in 1..=40 {
            view(&mut rig, &run, SessionState::Idle, None, None);
            if pass % 2 == 0 {
                rig.worker.on_create(Ok(gate_ws(1)));
                rig.worker.on_start_session(Ok(gsession(1)));
            } else {
                rig.worker
                    .on_create(Err(WorkerError::Failed("down".into())));
            }
            if let GateStep::Stuck { reason } = go(&rig, &run) {
                stuck = Some(reason);
                break;
            }
        }
        assert!(stuck.is_some());
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 5);
        let finish = rig.events(&run).pop().unwrap();
        assert_eq!(finish.cause.unwrap()["reason"], "gate-could-not-run");
    }

    #[test]
    fn a_head_move_while_the_checks_are_pending_ends_the_session_archives_it_and_spends_nothing() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        let step = go(&rig, &run);
        assert_ne!(step, GateStep::Running);
        assert!(has_step(&rig, &run, "gate-moved-while-pending"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(calls(&rig).contains(&Call::EndSessions {
            workspace: gate_ws(1)
        }));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 0);
        assert_eq!(reviews(&rig), 0);
    }

    #[test]
    fn a_head_move_after_the_pass_is_stored_ends_the_gate_and_records_the_move() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed"));
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-head-moved"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_pass_with_a_green_suite_is_stored_ends_the_session_and_keeps_the_gate() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed"));
        assert!(calls(&rig).contains(&Call::EndSessions {
            workspace: gate_ws(1)
        }));
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(gate_holds_slot(&rig.events(&run)));
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(reviews(&rig), 0);
        let reads_before = reads(&rig);
        go(&rig, &run);
        assert_eq!(reads(&rig), reads_before);
        assert_eq!(step_count(&rig, &run, "gate-passed"), 1);
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(reviews(&rig), 0);
    }

    #[test]
    fn with_gate_in_ci_off_no_gate_session_starts_and_no_receipt_is_read() {
        let (mut rig, run, hub) = on();
        rig.config.gate_in_ci = false;
        green(&hub);
        rig.worker.on_create(Ok(gate_ws(1)));
        go(&rig, &run);
        assert!(starts(&rig).is_empty());
        assert_eq!(reads(&rig), 0);
        assert!(
            !calls(&rig)
                .iter()
                .any(|call| matches!(call, Call::FactoryFile { .. }))
        );
    }

    fn end_calls(rig: &Rig) -> usize {
        calls(rig)
            .iter()
            .filter(
                |call| matches!(call, Call::EndSessions { workspace } if *workspace == gate_ws(1)),
            )
            .count()
    }

    #[test]
    fn a_gate_session_is_started_for_the_run_it_checks() {
        let (rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        go(&rig, &run);
        assert_eq!(rig.worker.gate_runs(), [Some(run)]);
    }

    #[test]
    fn a_start_whose_answer_was_lost_is_adopted_and_not_started_again() {
        let (mut rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("the answer was lost".into())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        idle(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(starts(&rig).len(), 1);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-session-started 1 {}", gsession(1).0)
        ));
    }

    #[test]
    fn a_start_the_machine_refuses_could_not_run_and_archives_the_gate() {
        let (rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Failed("refused".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-receipt-failed"));
    }

    mod sandbox {
        use super::super::gate_session_retries_writes_and_waits::{crash, crashed_four_times};
        use super::*;

        #[test]
        fn a_gate_session_the_worker_refuses_for_the_sandbox_backs_off_and_spends_no_retry() {
            let (rig, run, _hub) = on();
            let refused =
                crate::sessions::SessionError::Sandbox(crate::sandbox::SANDBOX_REASON.to_owned())
                    .to_string();
            let mut passes = vec![];
            for pass in 1..=30 {
                let before = starts(&rig).len();
                rig.worker.on_create(Ok(gate_ws(1)));
                rig.worker
                    .on_start_session(Err(WorkerError::Held(refused.clone())));
                let step = go(&rig, &run);
                if starts(&rig).len() > before {
                    passes.push(pass);
                }
                if let GateStep::Stuck { reason } = step {
                    assert!(reason.contains(&refused), "{reason}");
                    break;
                }
                assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
            }
            assert_eq!(passes, [1, 3, 6, 11, 20]);
            assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 5);
            assert!(!has_step(&rig, &run, "gate-session-retried"));
            assert!(!has_step(&rig, &run, "gate-failing"));
            assert_eq!(Log::read(&rig.events(&run)).max_attempt, 1);
        }

        #[test]
        fn a_gate_session_that_exits_at_every_start_sticks_and_spends_no_gate_retry() {
            let (mut rig, run, _hub) = on();
            placed(&mut rig, &run, 1);
            crashed_four_times(&mut rig, &run);
            crash(&mut rig, &run, 1);
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
            assert_eq!(starts(&rig).len(), 5);
            assert!(!has_step(&rig, &run, "gate-failing"));
            assert_eq!(Log::read(&rig.events(&run)).max_attempt, 1);
        }

        #[test]
        fn a_gate_session_is_not_placed_on_a_machine_that_cannot_start_the_sandbox() {
            let held = MachineHeld {
                sandbox: Some(false),
                ..gate_machine()
            };
            let (rig, run, _hub) = on_with(held, foundry_proto::messages::PROTOCOL);
            no_machine_takes_the_session(&rig, &run);
        }

        #[test]
        fn a_council_projects_gate_session_goes_past_an_unable_machine_to_an_able_one() {
            let able = MachineId(uuid::Uuid::from_u128(0x4));
            let unable = || MachineHeld {
                sandbox: Some(false),
                ..gate_machine()
            };
            let (mut rig, run, _hub) = on_with(unable(), foundry_proto::messages::PROTOCOL);
            rig.config.review = crate::factory::config::Review::Council;
            no_machine_takes_the_session(&rig, &run);

            let (mut rig, run, _hub) = on_with(unable(), foundry_proto::messages::PROTOCOL);
            rig.config.review = crate::factory::config::Review::Council;
            rig.view = machine_as(
                StoreView::builder(),
                true,
                unable(),
                foundry_proto::messages::PROTOCOL,
            )
            .online(able)
            .sample(sample(able, 3))
            .held(able, gate_machine())
            .speaks(able, foundry_proto::messages::PROTOCOL)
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
            })
            .build();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(go_beside(&rig, &run, able), GateStep::Running);
            assert_eq!(starts(&rig).len(), 1);
            let targets: Vec<Target> = calls(&rig)
                .into_iter()
                .filter_map(|call| match call {
                    Call::Create { target, .. } => Some(target),
                    _ => None,
                })
                .collect();
            assert_eq!(targets, [Target::Machine(able)]);
        }

        fn go_beside(rig: &Rig, run: &RunId, other: MachineId) -> GateStep {
            let mut settings = shared();
            settings
                .machines
                .push(crate::factory::runs::testing::named_machine(other, "able"));
            advance(
                &rig.ctx(),
                run,
                &settings,
                &mut open_slots(),
                &crate::factory::placing::Alone,
            )
            .unwrap()
        }

        #[test]
        fn a_gate_session_goes_where_the_reviewer_that_decides_can_run() {
            use crate::factory::config::Review;
            let other = MachineId(uuid::Uuid::from_u128(0x4));
            let no_review_gate = || MachineHeld {
                review: false,
                ..gate_machine()
            };
            let no_council = || MachineHeld {
                gateway: None,
                ..gate_machine()
            };
            for (review, first, second, chosen) in [
                (Review::Council, no_council(), no_review_gate(), other),
                (
                    Review::ReviewGate,
                    no_council(),
                    no_review_gate(),
                    machine(),
                ),
                (Review::Council, no_review_gate(), no_council(), machine()),
                (Review::ReviewGate, no_review_gate(), no_council(), other),
            ] {
                let speaks = foundry_proto::messages::PROTOCOL;
                let (mut rig, run, _hub) = on_with(gate_machine(), speaks);
                rig.config.review = review;
                rig.view = machine_as(StoreView::builder(), true, first, speaks)
                    .online(other)
                    .sample(sample(other, 3))
                    .held(other, second)
                    .speaks(other, speaks)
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
                    })
                    .build();
                rig.worker.on_create(Ok(gate_ws(1)));
                rig.worker.on_start_session(Ok(gsession(1)));
                assert_eq!(
                    go_beside(&rig, &run, other),
                    GateStep::Running,
                    "{review:?}"
                );
                let targets: Vec<Target> = calls(&rig)
                    .into_iter()
                    .filter_map(|call| match call {
                        Call::Create { target, .. } => Some(target),
                        _ => None,
                    })
                    .collect();
                assert_eq!(targets, [Target::Machine(chosen)], "{review:?}");
            }
        }

        #[test]
        fn a_gate_whose_council_seats_are_missing_could_not_run_though_its_machine_is_paused() {
            use crate::factory::config::Review;
            for (gateway, missing) in [(false, true), (true, false)] {
                let held = MachineHeld {
                    gateway: gate_machine().gateway.filter(|_| gateway),
                    ..gate_machine()
                };
                let (mut rig, run, _hub) = on_with(held, foundry_proto::messages::PROTOCOL);
                rig.config.review = Review::Council;
                let mut settings = shared();
                settings.paused.insert(machine());
                let step = advance(
                    &rig.ctx(),
                    &run,
                    &settings,
                    &mut open_slots(),
                    &crate::factory::placing::Alone,
                )
                .unwrap();
                assert_eq!(
                    matches!(step, GateStep::BackingOff { .. }),
                    missing,
                    "{step:?}"
                );
                assert_eq!(
                    rig.steps(&run)
                        .iter()
                        .any(|step| step.contains("with the council's seats: ")),
                    missing,
                    "{:#?}",
                    rig.steps(&run)
                );
                assert_eq!(creates(&rig), 0);
            }
        }
    }

    fn no_machine_takes_the_session(rig: &Rig, run: &RunId) {
        assert!(matches!(go(rig, run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(rig, run, "gate-could-not-run "), 1);
        assert!(
            rig.steps(run)
                .iter()
                .any(|step| step.contains("no machine can take the gate"))
        );
        assert!(!has_step(rig, run, "gate-session-requested"));
        assert_eq!(creates(rig), 0);
        assert!(starts(rig).is_empty());
    }

    #[test]
    fn a_session_is_not_placed_on_a_machine_without_review_gate() {
        let (rig, run, _hub) = on_with(
            MachineHeld {
                review: false,
                ..gate_machine()
            },
            foundry_proto::messages::SANDBOX_SINCE,
        );
        no_machine_takes_the_session(&rig, &run);
    }

    #[test]
    fn a_session_is_not_placed_on_a_machine_older_than_gate_sessions() {
        let (rig, run, _hub) = on_with(
            gate_machine(),
            foundry_proto::messages::GATE_SESSION_SINCE - 1,
        );
        no_machine_takes_the_session(&rig, &run);
    }

    #[test]
    fn a_receipt_read_the_machine_refuses_could_not_run_and_spends_no_round() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker
            .on_factory_file(Err(WorkerError::Failed("read refused".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-receipt-failed"));
        assert!(!has_step(&rig, &run, "gate-failing"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 0);
    }

    #[test]
    fn a_started_session_the_fleet_does_not_show_is_unseen_not_lost() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        view(&mut rig, &run, SessionState::Idle, None, None);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-unseen 1"));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
        assert_eq!(reads(&rig), 0);
    }

    #[test]
    fn a_finished_gate_session_has_its_receipt_read_once_and_decided() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Finished)),
            None,
        );
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert_eq!(reads(&rig), 1);
        go(&rig, &run);
        assert_eq!(reads(&rig), 1);
    }

    #[test]
    fn an_end_that_failed_after_the_pass_is_asked_again_until_the_session_has_ended() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("no route".into())));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed"));
        let after_the_pass = end_calls(&rig);
        assert!(after_the_pass >= 1);
        go(&rig, &run);
        let asked_again = end_calls(&rig);
        assert!(asked_again > after_the_pass);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Finished)),
            None,
        );
        go(&rig, &run);
        assert_eq!(end_calls(&rig), asked_again);
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_rejected_receipt_whose_archive_is_unreachable_waits_and_archives_on_the_next_pass() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(!has_step(&rig, &run, "gate-left "));
        assert!(sent_lines(&rig).is_empty());
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-archived 1"));
        assert!(!has_step(&rig, &run, "gate-left "));
        assert_eq!(sent_lines(&rig).len(), 1);
        assert_eq!(step_count(&rig, &run, "gate-failing 1 receipt"), 1);
    }

    #[test]
    fn a_red_suite_whose_gate_archive_is_unreachable_waits_before_it_records_the_checks() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        red(&hub);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(event_count(&rig, &run, names::CHECKS_READ), 1);
        assert!(sent_lines(&rig).is_empty());
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(step_count(&rig, &run, "gate-failing 1 checks"), 1);
        assert_eq!(event_count(&rig, &run, names::CHECKS_READ), 1);
        assert!(has_step(&rig, &run, "gate-archived 1"));
        assert!(!has_step(&rig, &run, "gate-left "));
        assert!(!gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_gate_workspace_made_but_not_recorded_is_found_by_name_and_not_made_again() {
        let (mut rig, run, _hub) = on();
        let mut none = Slots {
            runs_free: 1,
            gates_free: 0,
        };
        assert_eq!(
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut none,
                &crate::factory::placing::Alone
            )
            .unwrap(),
            GateStep::Queued
        );
        assert!(has_step(&rig, &run, "ci-waiting 1 "));
        rig.step(
            &run,
            &format!(
                "gate-session-requested 1 1 {HEAD} {HEAD} {} [\"It works.\"]",
                Target::Machine(machine())
            ),
        );
        rig.view = session_machine(StoreView::builder(), true)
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
            })
            .workspace(workspace_record(
                machine(),
                gate_ws(1),
                &gate::name(&run, 1),
            ))
            .build();
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(creates(&rig), 0);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-created 1 {}", gate_ws(1).0)
        ));
        let [Call::StartGateSession { workspace, .. }] = &starts(&rig)[..] else {
            panic!("expected one gate session in {:?}", calls(&rig));
        };
        assert_eq!(*workspace, gate_ws(1));
    }

    #[test]
    fn a_held_session_on_a_machine_below_the_create_login_is_made_with_no_login() {
        for (protocol, login) in [
            (foundry_proto::messages::GATE_SESSION_SINCE, None),
            (
                foundry_proto::messages::CREATE_LOGIN_SINCE,
                Some(LOGIN.to_owned()),
            ),
        ] {
            let (mut rig, run, _hub) = on();
            let mut none = Slots {
                runs_free: 1,
                gates_free: 0,
            };
            assert_eq!(
                advance(
                    &rig.ctx(),
                    &run,
                    &shared(),
                    &mut none,
                    &crate::factory::placing::Alone
                )
                .unwrap(),
                GateStep::Queued
            );
            rig.step(
                &run,
                &format!(
                    "gate-session-requested 1 1 {HEAD} {HEAD} {} [\"It works.\"]",
                    Target::Machine(machine())
                ),
            );
            rig.view = machine_as(StoreView::builder(), true, gate_machine(), protocol)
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
                })
                .build();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            go(&rig, &run);
            let [request] = &creates_of(&rig)[..] else {
                panic!("expected one create in {:?}", calls(&rig));
            };
            assert_eq!(request.login, login, "{protocol}");
        }
    }

    #[test]
    fn the_criteria_held_at_placement_read_back_as_the_same_criteria() {
        let criteria: Vec<String> = [
            "It works.",
            "It also `ships` fast.",
            "## Not a heading",
            "- [ ] nested",
            "criterion: written like a receipt",
        ]
        .map(String::from)
        .into();
        let body = super::super::ci::held_issue_body(&criteria);
        assert_eq!(crate::factory::receipt::criteria(&body), criteria);
    }
}

pub(in crate::factory::runs::gating::tests) mod gate_session_retries_writes_and_waits {
    use super::gate_session_in_ci::{
        PASSING, creates_of, green, gsession, idle, on, placed, reads, receipt, red, starts, view,
    };
    use super::gate_session_stuck_ends_before_finishing::no_receipt;
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::ledger::steps::SessionStuck;
    use crate::factory::ledger::testing::{T0, ticking};
    use crate::factory::worker::FileRead;

    pub(in crate::factory::runs::gating::tests) fn stuck_code(rig: &Rig, run: &RunId) -> String {
        let finish = rig.events(run).pop().unwrap();
        finish.cause.unwrap()["reason"].as_str().unwrap().to_owned()
    }

    pub(super) fn ended(rig: &Rig, k: u32) -> bool {
        ends_of(rig, k) > 0
    }

    use super::says_reason as says;

    fn ended_before_the_second_start(rig: &Rig) {
        let all = calls(rig);
        let end = all
            .iter()
            .position(|call| {
                *call
                    == Call::EndSessions {
                        workspace: gate_ws(1),
                    }
            })
            .expect("the first session was ended");
        let second = all
            .iter()
            .enumerate()
            .filter(|(_, call)| matches!(call, Call::StartGateSession { .. }))
            .nth(1)
            .map(|(at, _)| at)
            .expect("a second session was started");
        assert!(end < second);
    }

    pub(super) fn wrote_and_stuck_path_failed() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker
            .on_keep(Err(WorkerError::Failed("keep refused".into())));
        rig.worker.on_factory_file(Ok(read_with(MOVED, &[])));
        assert!(try_go(&rig, &run).is_err());
        assert!(!rig.finished(&run));
        (rig, run, hub)
    }

    pub(super) fn fifth_and_stuck_path_failed(rig: &mut Rig, run: &RunId) {
        placed(rig, run, 1);
        crashed_four_times(rig, run);
        crash(rig, run, 1);
        rig.worker
            .on_keep(Err(WorkerError::Failed("keep refused".into())));
        assert!(try_go(rig, run).is_err());
        assert!(!rig.finished(run));
    }

    pub(super) fn crashed_four_times(rig: &mut Rig, run: &RunId) {
        for retry in 2..7 {
            rig.worker.on_start_session(Ok(gsession(retry)));
        }
        for _ in 0..4 {
            crash(rig, run, 1);
            assert_eq!(go(rig, run), GateStep::Running);
        }
    }

    pub(super) fn crash(rig: &mut Rig, run: &RunId, k: u32) {
        view(
            rig,
            run,
            SessionState::Idle,
            Some((k, SessionState::Failed)),
            None,
        );
    }

    fn read_with(head: &str, status: &[&str]) -> FileRead {
        FileRead {
            head: head.into(),
            status: status.iter().map(|path| (*path).to_owned()).collect(),
            ..receipt(PASSING)
        }
    }

    #[test]
    fn a_commit_made_in_the_gate_worktree_sticks_gate_session_wrote_and_keeps_the_workspace() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(read_with(MOVED, &[])));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        says(&rig, SessionStuck::Wrote.text());
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(ended(&rig, 1));
        assert!(!has_step(&rig, &run, "gate-receipt-passed"));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
    }

    #[test]
    fn a_path_outside_the_factory_dir_sticks_gate_session_wrote_and_keeps_the_workspace() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(read_with(
            HEAD,
            &[".factory/ac-receipt.txt", "src/lib.rs"],
        )));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(ended(&rig, 1));
    }

    #[test]
    fn a_status_of_only_the_factory_dir_on_the_gated_commit_is_not_a_write() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(read_with(
            HEAD,
            &[".factory/", ".factory/ac-receipt.txt"],
        )));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert!(!has_step(&rig, &run, "gate-session-wrote"));
    }

    #[test]
    fn a_crashed_session_is_retried_in_its_workspace_in_the_same_pass() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        let created = creates_of(&rig).len();
        rig.worker.on_start_session(Ok(gsession(2)));
        crash(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 1 "), 1);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(archived(&rig).is_empty());
        assert_eq!(creates_of(&rig).len(), created);
        let started = starts(&rig);
        assert_eq!(started.len(), 2);
        assert!(started.iter().all(|call| matches!(
            call,
            Call::StartGateSession { workspace, .. } if *workspace == gate_ws(1)
        )));
        assert_eq!(step_count(&rig, &run, "gate-session-started 1 "), 2);
        assert!(ended(&rig, 1));
        ended_before_the_second_start(&rig);
    }

    fn hears(rig: &mut Rig, run: &RunId, gate: (u32, SessionState), hears: bool) {
        let mut held = super::gate_session_in_ci::gate_machine();
        if !hears {
            held.unheard = vec![project_id()];
        }
        rig.view =
            super::gate_session_in_ci::built_at(run, SessionState::Idle, Some(gate), None, 1)
                .held(machine(), held)
                .build();
    }

    fn waits_to_hear(rig: &Rig, run: &RunId) {
        for _ in 0..6 {
            assert_eq!(
                go(rig, run),
                GateStep::Waiting {
                    reason: format!(
                        "waiting for its machine: {}: has not heard from the coordinator for over \
                         5 minutes",
                        machine()
                    )
                }
            );
        }
        assert_eq!(step_count(rig, run, "machine-waiting"), 1);
        assert!(!has_step(rig, run, "machine-wait-over"));
        assert!(!has_step(rig, run, "gate-could-not-run"));
        assert!(!has_step(rig, run, "gate-session-lost"));
    }

    #[test]
    fn a_failed_session_is_not_started_again_until_its_machine_has_heard_from_the_coordinator() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        hears(&mut rig, &run, (1, SessionState::Failed), false);
        waits_to_hear(&rig, &run);
        assert_eq!(starts(&rig).len(), 1);
        assert!(!has_step(&rig, &run, "gate-session-retried"));

        rig.worker.on_start_session(Ok(gsession(1)));
        hears(&mut rig, &run, (1, SessionState::Failed), true);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 1 "), 1);
        assert_eq!(step_count(&rig, &run, "machine-wait-over"), 1);
    }

    #[test]
    fn a_made_gate_starts_no_session_until_its_machine_has_heard_from_the_coordinator() {
        let (mut rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(starts(&rig).len(), 1);
        let made = |hears: bool| {
            let mut held = super::gate_session_in_ci::gate_machine();
            if !hears {
                held.unheard = vec![project_id()];
            }
            super::gate_session_in_ci::built_at(&run, SessionState::Idle, None, None, 1)
                .held(machine(), held)
                .workspace(workspace_record(
                    machine(),
                    gate_ws(1),
                    &gate::name(&run, 1),
                ))
                .build()
        };
        rig.view = made(false);
        waits_to_hear(&rig, &run);
        assert_eq!(starts(&rig).len(), 1);

        rig.worker.on_start_session(Ok(gsession(1)));
        rig.view = made(true);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(step_count(&rig, &run, "machine-wait-over"), 1);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
    }

    pub(super) fn go_with(rig: &Rig, run: &RunId, gates_free: u32) -> (GateStep, u32) {
        go_in(rig, run, gates_free, &crate::factory::placing::Alone)
    }

    fn go_in(
        rig: &Rig,
        run: &RunId,
        gates_free: u32,
        room: &dyn crate::factory::placing::GateRoom,
    ) -> (GateStep, u32) {
        let mut slots = Slots {
            runs_free: 0,
            gates_free,
        };
        let step = advance(&rig.ctx(), run, &shared(), &mut slots, room).unwrap();
        (step, slots.gates_free)
    }

    fn waiting_after_a_failed_session() -> (Rig, RunId) {
        let (rig, run, _) = waiting_on_its_pull_request();
        (rig, run)
    }

    fn waiting_on_its_pull_request() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        assert!(gate_holds_slot(&rig.events(&run)));
        hears(&mut rig, &run, (1, SessionState::Failed), false);
        let (step, free) = go_with(&rig, &run, 0);
        assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        assert_eq!(free, 1);
        assert!(!gate_holds_slot(&rig.events(&run)));
        (rig, run, hub)
    }

    #[test]
    fn a_gate_that_waits_for_its_machine_to_hear_gives_its_slot_back_once() {
        let (rig, run) = waiting_after_a_failed_session();
        for free in [0, 1] {
            let (step, left) = go_with(&rig, &run, free);
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
            assert_eq!(left, free);
        }
        assert!(gate_running(&rig.events(&run)));
        assert!(!gate_holds_slot(&rig.events(&run)));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn a_gate_whose_machine_hears_again_starts_no_session_until_a_gate_slot_is_free() {
        let (mut rig, run) = waiting_after_a_failed_session();
        rig.worker.on_start_session(Ok(gsession(1)));
        hears(&mut rig, &run, (1, SessionState::Failed), true);
        let before = rig.events(&run).len();
        for _ in 0..3 {
            let (step, left) = go_with(&rig, &run, 0);
            assert_eq!(
                step,
                GateStep::Waiting {
                    reason: NO_GATE_SLOT.into()
                }
            );
            assert_eq!(left, 0);
        }
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(starts(&rig).len(), 1);

        assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
        assert_eq!(starts(&rig).len(), 2);
        assert!(gate_holds_slot(&rig.events(&run)));
        assert_eq!(step_count(&rig, &run, "machine-wait-over"), 1);
        assert_eq!(step_count(&rig, &run, "gate-session-retried"), 1);
    }

    #[test]
    fn a_stop_pressed_while_a_gate_waits_for_its_machine_to_hear_ends_the_run() {
        for heard in [false, true] {
            let (mut rig, run) = waiting_after_a_failed_session();
            hears(&mut rig, &run, (1, SessionState::Failed), heard);
            rig.write(&run, Event::StopRequested { by: "tom".into() });
            let (step, left) = go_with(&rig, &run, 0);
            assert!(matches!(step, GateStep::Stuck { .. }), "{heard}: {step:?}");
            assert_eq!(left, 0, "{heard}");
            assert!(rig.finished(&run), "{heard}");
            assert_eq!(step_count(&rig, &run, "machine-waiting"), 1, "{heard}");
        }
    }

    fn sticks_while_its_gate_waits_to_hear(rig: &Rig, run: &RunId, code: &str, said: &str) {
        assert!(crate::factory::runs::building::waits_for_a_machine(
            &rig.events(run)
        ));
        let (step, left) = go_with(rig, run, 0);
        assert_stuck(rig, run, &step, code, said);
        assert_eq!(left, 0);
        assert!(rig.finished(run));
        assert_eq!(step_count(rig, run, "machine-waiting"), 1);
    }

    #[test]
    fn a_build_session_that_is_gone_while_its_gate_waits_to_hear_ends_the_run() {
        let (mut rig, run) = waiting_after_a_failed_session();
        let mut held = super::gate_session_in_ci::gate_machine();
        held.unheard = vec![project_id()];
        rig.view = StoreView::builder()
            .held(machine(), held)
            .workspace(workspace_record(
                machine(),
                gate_ws(1),
                &gate::name(&run, 1),
            ))
            .build();
        sticks_while_its_gate_waits_to_hear(&rig, &run, "session-gone", SESSION_GONE);
    }

    #[test]
    fn a_pull_request_moved_to_another_base_while_its_gate_waits_to_hear_ends_the_run() {
        let (rig, run, hub) = waiting_on_its_pull_request();
        hub.edit(12, |pull| pull.base = "release".into());
        sticks_while_its_gate_waits_to_hear(
            &rig,
            &run,
            "pr-not-bound",
            "the session reported PR #12 but its base is not the base branch main",
        );
    }

    #[test]
    fn a_stuck_path_cut_short_while_its_gate_waits_to_hear_opens_no_second_wait() {
        let (rig, run, hub) = waiting_on_its_pull_request();
        hub.edit(12, |pull| pull.base = "release".into());
        rig.sim.fail("issue edit", 1);
        assert!(try_go(&rig, &run).is_err());
        assert!(!rig.finished(&run));
        assert!(
            rig.events(&run).iter().any(|event| {
                step_text(event).is_some_and(|text| text.starts_with("stuck-stop "))
            })
        );
        assert_eq!(step_count(&rig, &run, "machine-waiting"), 1);
        let (step, _) = go_with(&rig, &run, 0);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(step_count(&rig, &run, "machine-waiting"), 1);
    }

    #[test]
    fn an_issue_closed_since_the_snapshot_while_its_gate_waits_to_hear_ends_the_run() {
        for (state, ended) in [("OPEN", GateStep::Abandoned), ("MERGED", GateStep::Ended)] {
            let (mut rig, run, hub) = waiting_on_its_pull_request();
            let mut held = super::gate_session_in_ci::gate_machine();
            held.unheard = vec![project_id()];
            rig.view = StoreView::builder()
                .held(machine(), held)
                .workspace(workspace_record(
                    machine(),
                    gate_ws(1),
                    &gate::name(&run, 1),
                ))
                .build();
            hub.set_state(state);
            rig.sim.set_closed(true);
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            assert_eq!(go_with(&rig, &run, 0), (ended, 0), "{state}");
            assert!(rig.finished(&run), "{state}");
            assert_eq!(step_count(&rig, &run, "machine-waiting"), 1, "{state}");
        }
    }

    #[test]
    fn a_gate_that_waits_again_is_in_line_from_its_second_wait() {
        let (mut rig, run, _hub) = on();
        rig.ledger = rig.ledger.clone().with_wall(ticking(T0, 1000));
        placed(&mut rig, &run, 1);
        rig.worker.on_start_session(Ok(gsession(1)));
        let line = Line::default();
        let waits = |rig: &Rig| -> Vec<u64> {
            rig.events(&run)
                .iter()
                .filter(|event| step_text(event).as_deref() == Some("machine-waiting"))
                .map(|event| event.ms)
                .collect()
        };
        for wait in 1..=2 {
            hears(&mut rig, &run, (1, SessionState::Failed), false);
            let (step, _) = go_with(&rig, &run, 0);
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
            hears(&mut rig, &run, (1, SessionState::Failed), true);
            let (step, _) = go_in(&rig, &run, 0, &line);
            assert_eq!(
                step,
                GateStep::Waiting {
                    reason: NO_GATE_SLOT.into()
                }
            );
            let from = waits(&rig);
            assert_eq!(from.len(), wait);
            assert_eq!(line.joined(), [from.last().copied()]);
            if wait == 1 {
                assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
            }
        }
    }

    #[test]
    fn a_pull_request_that_ends_while_its_gate_waits_for_a_slot_ends_the_run() {
        for state in ["CLOSED", "MERGED"] {
            let (mut rig, run, hub) = waiting_on_its_pull_request();
            hears(&mut rig, &run, (1, SessionState::Failed), true);
            let (step, _) = go_with(&rig, &run, 0);
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
            hub.set_state(state);
            assert_eq!(go_with(&rig, &run, 0), (GateStep::Ended, 0), "{state}");
            assert!(rig.finished(&run), "{state}");
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(last.data["pr_end"], state.to_lowercase());
            assert_eq!(starts(&rig).len(), 1, "{state}");
        }
    }

    #[test]
    fn a_head_that_moves_while_its_gate_waits_for_a_slot_drops_the_old_gate_with_no_slot() {
        let (mut rig, run, hub) = waiting_on_its_pull_request();
        hears(&mut rig, &run, (1, SessionState::Failed), true);
        hub.set_head(MOVED);
        let (_, left) = go_with(&rig, &run, 0);
        assert_eq!(left, 0);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(
            has_step(&rig, &run, "gate-moved-while-pending 1 ")
                || has_step(&rig, &run, "gate-head-moved 1 ")
        );
        assert!(!gate_holds_slot(&rig.events(&run)));
        go_with(&rig, &run, 0);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        assert_eq!(go_with(&rig, &run, 0), (GateStep::Queued, 0));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn a_new_gate_does_not_take_over_the_wait_of_the_one_it_replaces() {
        let (mut rig, run, hub) = waiting_on_its_pull_request();
        hears(&mut rig, &run, (1, SessionState::Failed), true);
        hub.set_head(MOVED);
        go_with(&rig, &run, 0);
        go_with(&rig, &run, 0);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
        assert_eq!(starts(&rig).len(), 2);
        assert!(gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_busy_build_session_ends_its_gate_s_machine_wait_once() {
        let (mut rig, run) = waiting_after_a_failed_session();
        rig.view = super::gate_session_in_ci::built_at(&run, SessionState::Working, None, None, 1)
            .held(machine(), super::gate_session_in_ci::gate_machine())
            .build();
        for _ in 0..3 {
            assert_eq!(go_with(&rig, &run, 0), (GateStep::NotReady, 0));
            assert_eq!(step_count(&rig, &run, "machine-waiting"), 1);
            assert_eq!(step_count(&rig, &run, "machine-wait-over"), 1);
            assert!(!gate_holds_slot(&rig.events(&run)));
        }
    }

    #[test]
    fn a_made_gate_with_no_session_yet_gives_its_slot_back_while_it_waits_to_hear() {
        let (mut rig, run, _hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("no route".into())));
        let mut held = super::gate_session_in_ci::gate_machine();
        held.unheard = vec![project_id()];
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
        rig.view = super::gate_session_in_ci::built_at(&run, SessionState::Idle, None, None, 1)
            .held(machine(), held)
            .workspace(workspace_record(
                machine(),
                gate_ws(1),
                &gate::name(&run, 1),
            ))
            .build();
        let (step, left) = go_with(&rig, &run, 0);
        assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        assert_eq!(left, 1);
    }

    #[test]
    fn only_the_gate_s_own_steps_end_its_wait_to_hear() {
        let (mut rig, run) = waiting_after_a_failed_session();
        crate::factory::runs::building::end_machine_wait(&rig.ctx(), &run, CauseStep::Advance)
            .unwrap();
        assert!(!gate_holds_slot(&rig.events(&run)));
        let (step, left) = go_with(&rig, &run, 0);
        assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        assert_eq!(left, 0);
        assert_eq!(step_count(&rig, &run, "machine-waiting"), 2);
        assert!(!gate_holds_slot(&rig.events(&run)));
        rig.worker.on_start_session(Ok(gsession(1)));
        hears(&mut rig, &run, (1, SessionState::Failed), true);
        assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
        assert!(gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_wait_another_part_of_the_factory_opened_does_not_keep_the_gate_s_slot() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        crate::factory::runs::building::open_machine_wait(&rig.ctx(), &run, CauseStep::Advance)
            .unwrap();
        assert!(gate_holds_slot(&rig.events(&run)));
        hears(&mut rig, &run, (1, SessionState::Failed), false);
        let (_, left) = go_with(&rig, &run, 0);
        assert_eq!(left, 1);
        assert!(!gate_holds_slot(&rig.events(&run)));
    }

    #[test]
    fn a_turn_that_ends_with_no_receipt_file_is_retried_in_its_workspace_in_the_same_pass() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(no_receipt()));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 1 "), 1);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(archived(&rig).is_empty());
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(creates_of(&rig).len(), 1);
        assert_eq!(step_count(&rig, &run, "gate-session-started 1 "), 2);
        assert!(ended(&rig, 1));
        ended_before_the_second_start(&rig);
    }

    #[test]
    fn four_retries_then_a_fifth_failure_sticks_gate_could_not_run() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        crashed_four_times(&mut rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 4);
        crash(&mut rig, &run, 1);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 4);
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(ended(&rig, 1));
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert_eq!(starts(&rig).len(), 5);
    }

    #[test]
    fn a_fifth_turn_with_no_receipt_ends_its_live_session_before_the_run_sticks() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        crashed_four_times(&mut rig, &run);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(no_receipt()));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        let all = calls(&rig);
        let last_start = all
            .iter()
            .rposition(|call| matches!(call, Call::StartGateSession { .. }))
            .unwrap();
        let last_end = all
            .iter()
            .rposition(|call| {
                *call
                    == Call::EndSessions {
                        workspace: gate_ws(1),
                    }
            })
            .unwrap();
        assert_eq!(starts(&rig).len(), 5);
        assert!(last_end > last_start);
        assert!(!archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_placement_failure_and_crashes_share_one_count_and_the_fifth_sticks() {
        let (mut rig, run, _hub) = on();
        rig.worker
            .on_create(Err(WorkerError::Failed("down".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        rig.worker.on_create(Ok(gate_ws(2)));
        for start in 2..7 {
            rig.worker.on_start_session(Ok(gsession(start)));
        }
        for _ in 0..6 {
            view(&mut rig, &run, SessionState::Idle, None, None);
            if go(&rig, &run) == GateStep::Running {
                break;
            }
        }
        assert_eq!(starts(&rig).len(), 1);
        for _ in 0..3 {
            crash(&mut rig, &run, 2);
            assert_eq!(go(&rig, &run), GateStep::Running);
        }
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 3);
        crash(&mut rig, &run, 2);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
    }

    #[test]
    fn a_machine_unreachable_for_five_minutes_frees_the_slot_instead_of_retrying() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Working)),
            Some(Duration::from_secs(600)),
        );
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert_eq!(starts(&rig).len(), 1);
        assert!(archived(&rig).contains(&gate_ws(1)) || has_step(&rig, &run, "gate-left "));
    }

    #[test]
    fn a_session_waiting_for_you_sticks_gate_session_waited_at_once_and_spends_nothing() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::WaitingForYou)),
            None,
        );
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
        says(&rig, SessionStuck::Waited.text());
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(ended(&rig, 1));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 0);
    }

    fn moved_over(runs: &[(&str, &str, Option<&str>, u64)]) -> (Rig, RunId) {
        let (mut rig, run, hub) = on();
        if !runs.is_empty() {
            hub.set_runs(HEAD, runs);
        }
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        go(&rig, &run);
        (rig, run)
    }

    fn is_free_move(rig: &Rig, run: &RunId) {
        assert!(has_step(rig, run, "gate-moved-while-pending 1 "));
        assert!(!has_step(rig, run, "gate-head-moved"));
        assert!(ended(rig, 1));
        assert!(archived(rig).contains(&gate_ws(1)));
        let events = rig.events(run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 0);
    }

    #[test]
    fn a_head_move_with_no_check_run_yet_spends_nothing() {
        let (rig, run) = moved_over(&[]);
        is_free_move(&rig, &run);
    }

    #[test]
    fn a_head_move_while_a_run_is_in_progress_spends_nothing() {
        let (rig, run) = moved_over(&[
            ("lint", "completed", Some("success"), ACTIONS_APP_ID),
            ("test", "in_progress", None, ACTIONS_APP_ID),
        ]);
        is_free_move(&rig, &run);
    }

    #[test]
    fn a_head_move_that_cancelled_the_old_run_spends_nothing_and_the_next_attempt_starts() {
        let (rig, run) = moved_over(&[
            ("lint", "completed", Some("success"), ACTIONS_APP_ID),
            ("test", "completed", Some("cancelled"), ACTIONS_APP_ID),
        ]);
        is_free_move(&rig, &run);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
    }

    #[test]
    fn a_head_move_over_a_failed_and_a_cancelled_old_check_spends_a_retry() {
        let (rig, run) = moved_over(&[
            ("lint", "completed", Some("failure"), ACTIONS_APP_ID),
            ("test", "completed", Some("cancelled"), ACTIONS_APP_ID),
        ]);
        assert!(has_step(&rig, &run, "gate-head-moved 1 "));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 1);
    }

    #[test]
    fn a_head_move_after_a_recorded_failed_read_spends_a_retry_while_the_old_runs_are_rerun() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        rig.ctx()
            .record(
                &run,
                Event::ChecksRead {
                    sha: HEAD.into(),
                    checks: vec![CheckRead {
                        name: "test".into(),
                        state: "failed".into(),
                        conclusion: Some("failure".into()),
                        url: None,
                    }],
                },
                &Cause::new(CauseStep::Gate, "required-checks-failed").attempt(1),
            )
            .unwrap();
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
            ],
        );
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-head-moved 1 "));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 1);
    }

    #[test]
    fn the_could_not_run_count_starts_again_at_the_next_attempt() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        for retry in 11..15 {
            rig.worker.on_start_session(Ok(gsession(retry)));
            crash(&mut rig, &run, 1);
            assert_eq!(go(&rig, &run), GateStep::Running);
        }
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 "), 4);
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        for _ in 0..6 {
            if has_step(&rig, &run, "gate-session-started 2 ") {
                break;
            }
            view(&mut rig, &run, SessionState::Idle, None, None);
            go(&rig, &run);
        }
        assert!(has_step(&rig, &run, "gate-session-started 2 "));
        crash(&mut rig, &run, 2);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-session-retried 2 2 1 "), 1);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
    }

    #[test]
    fn a_head_move_over_a_red_old_run_spends_a_retry() {
        let (mut rig, run, hub) = on();
        red(&hub);
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-head-moved 1 "));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 1);
    }

    #[test]
    fn a_head_move_over_a_green_old_run_spends_a_retry() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-head-moved 1 "));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 1);
    }

    #[test]
    fn a_waited_verdict_survives_a_stuck_path_that_fails_once() {
        let (mut rig, run, _hub) = on();
        rig.worker
            .on_create(Err(WorkerError::Failed("down".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        for _ in 0..6 {
            view(&mut rig, &run, SessionState::Idle, None, None);
            if go(&rig, &run) == GateStep::Running {
                break;
            }
        }
        assert_eq!(starts(&rig).len(), 1);
        rig.worker
            .on_keep(Err(WorkerError::Failed("keep refused".into())));
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((2, SessionState::WaitingForYou)),
            None,
        );
        assert!(try_go(&rig, &run).is_err());
        assert!(ended(&rig, 2));
        assert!(!rig.finished(&run));
        assert!(has_step(
            &rig,
            &run,
            "gate-session-stuck 1 2 gate-session-waited"
        ));
        idle(&mut rig, &run, 2);
        rig.worker.on_factory_file(Ok(no_receipt()));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
        says(&rig, SessionStuck::Waited.text());
        assert_eq!(starts(&rig).len(), 1);
        assert_eq!(reads(&rig), 0);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert!(!archived(&rig).contains(&gate_ws(2)));
    }

    #[test]
    fn a_wrote_verdict_survives_a_stuck_path_that_fails_once() {
        let (rig, run, _hub) = wrote_and_stuck_path_failed();
        assert!(ended(&rig, 1));
        assert!(!rig.finished(&run));
        assert!(has_step(
            &rig,
            &run,
            "gate-session-stuck 1 1 gate-session-wrote"
        ));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        says(&rig, SessionStuck::Wrote.text());
        assert_eq!(reads(&rig), 1);
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn a_wrote_verdict_whose_stuck_path_failed_survives_a_head_move_before_the_next_pass() {
        let (rig, run, hub) = wrote_and_stuck_path_failed();
        hub.set_head(MOVED);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        says(&rig, SessionStuck::Wrote.text());
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "ci-waiting 2"));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
    }

    #[test]
    fn a_wrote_verdict_whose_stuck_path_failed_survives_the_pull_request_ending_before_the_next_pass()
     {
        for state in ["MERGED", "CLOSED"] {
            let (rig, run, hub) = wrote_and_stuck_path_failed();
            hub.set_state(state);
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
            assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
            assert!(!archived(&rig).contains(&gate_ws(1)));
            let finished = rig.events(&run).pop().unwrap();
            assert!(finished.data["pr_end"].is_null());
        }
    }

    #[test]
    fn a_wrote_verdict_whose_stuck_path_failed_survives_an_unread_or_missing_pull_request_after_the_wait_ran_out()
     {
        for missing in [false, true] {
            let (rig, run, hub) = wrote_and_stuck_path_failed();
            rig.clock.advance(Duration::from_secs(60 * 60));
            if missing {
                hub.remove_pull();
            } else {
                hub.fail("pr view 12", 10);
            }
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
            assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
            assert!(!has_step(&rig, &run, "checks-timed-out"));
            assert!(!archived(&rig).contains(&gate_ws(1)));
        }
    }

    #[test]
    fn a_head_move_while_a_session_could_not_run_is_backing_off_is_a_free_move() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Working)),
            Some(Duration::from_secs(600)),
        );
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        let waiting = step_count(&rig, &run, "gate-waiting");
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        assert_eq!(step_count(&rig, &run, "gate-waiting"), waiting);
    }

    #[test]
    fn a_recorded_wrote_verdict_sticks_after_review_gate_is_turned_off() {
        let (mut rig, run, _hub) = wrote_and_stuck_path_failed();
        rig.config.review_gate = false;
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        assert!(!archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_recorded_wrote_verdict_sticks_after_ci_gating_is_turned_off() {
        let (mut rig, run, _hub) = wrote_and_stuck_path_failed();
        rig.config.gate_in_ci = false;
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    fn free_moves_only(rig: &mut Rig) {
        rig.config.limits.gate_retries = 0;
    }

    #[test]
    fn with_no_retries_a_move_over_pending_checks_is_not_stuck_and_the_next_attempt_starts() {
        let (mut rig, run, hub) = on();
        free_moves_only(&mut rig);
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!rig.finished(&run));
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        assert!(!rig.finished(&run));
    }

    #[test]
    fn with_no_retries_a_free_move_whose_drop_waits_is_not_charged_when_the_checks_turn_green() {
        let (mut rig, run, hub) = on();
        free_moves_only(&mut rig);
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("down".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        green(&hub);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Working)),
            None,
        );
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!rig.finished(&run));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        assert!(!rig.finished(&run));
    }

    #[test]
    fn a_recorded_free_move_is_not_charged_after_review_gate_is_turned_off() {
        let (mut rig, run, hub) = on();
        free_moves_only(&mut rig);
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("down".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        rig.config.review_gate = false;
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!rig.finished(&run));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
    }

    struct DraftRefusedOnce {
        hub: Arc<Hub>,
        refused: std::sync::atomic::AtomicBool,
    }

    impl crate::factory::github::Gh for DraftRefusedOnce {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            use std::sync::atomic::Ordering;
            if args.iter().any(|arg| arg == "--undo") && !self.refused.swap(true, Ordering::SeqCst)
            {
                return Err(TrackerError::RateLimited {
                    command: "gh pr ready".into(),
                    stderr: "HTTP 429".into(),
                });
            }
            self.hub.gh(args)
        }
    }

    #[test]
    fn a_free_move_is_recorded_after_the_pr_is_back_in_draft() {
        let (mut rig, run, hub) = on();
        let mut slots = Slots {
            runs_free: 1,
            gates_free: 0,
        };
        assert_eq!(
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut slots,
                &crate::factory::placing::Alone
            )
            .unwrap(),
            GateStep::Queued
        );
        assert!(has_step(&rig, &run, "ci-waiting 1 "));
        assert!(!has_step(&rig, &run, "gate-session-requested"));
        hub.set_draft(false);
        hub.set_head(MOVED);
        rig.tracker = Hiding::new(
            Arc::new(DraftRefusedOnce {
                hub: hub.clone(),
                refused: std::sync::atomic::AtomicBool::new(false),
            }),
            Arc::new(|text: &str| text.to_string()),
        );
        assert!(matches!(
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut slots,
                &crate::factory::placing::Alone
            ),
            Err(RunError::Tracker(TrackerError::RateLimited { .. }))
        ));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        assert!(!hub.lock().pulls[&12].draft);
        advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut slots,
            &crate::factory::placing::Alone,
        )
        .unwrap();
        assert!(hub.lock().pulls[&12].draft);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
    }

    #[test]
    fn a_free_move_then_a_red_move_spends_one_retry() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).gate_retries, 0);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        hub.set_runs(
            MOVED,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "completed", Some("failure"), ACTIONS_APP_ID),
            ],
        );
        hub.set_head("5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a");
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-head-moved 2 "));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(3).gate_retries, 1);
    }

    #[test]
    fn a_free_move_whose_drop_waits_stays_free_when_the_old_checks_finish_meanwhile() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("down".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        green(&hub);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Working)),
            None,
        );
        go(&rig, &run);
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(ended(&rig, 1));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "ci-waiting 2 "));
        let events = rig.events(&run);
        let log = Log::read(&events);
        assert_eq!(log.tally(2).gate_retries, 0);
        assert_eq!(log.tally(2).review_rounds, 0);
    }

    #[test]
    fn a_stored_receipt_survives_a_machine_gone_for_ten_minutes_while_checks_pend() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Idle)),
            Some(Duration::from_secs(600)),
        );
        go(&rig, &run);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert_eq!(starts(&rig).len(), 1);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Idle)),
            None,
        );
        green(&hub);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed "));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn a_receipt_on_a_session_that_wrote_nothing_still_passes() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert_eq!(reads(&rig), 1);
    }

    pub(super) fn ends_of(rig: &Rig, k: u32) -> usize {
        calls(rig)
            .iter()
            .filter(|call| {
                **call
                    == Call::EndSessions {
                        workspace: gate_ws(k),
                    }
            })
            .count()
    }

    #[test]
    fn a_retried_turn_whose_restart_fails_counts_the_crash_and_the_failed_start() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.worker
            .on_start_session(Err(WorkerError::Failed("no terminal".into())));
        crash(&mut rig, &run, 1);
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 1 "), 1);
        assert_eq!(step_count(&rig, &run, "gate-could-not-run 1 1 2 "), 1);
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        assert_eq!(starts(&rig).len(), 2);
    }

    #[test]
    fn a_retried_turn_whose_machine_cannot_be_reached_starts_a_fresh_session_next_pass() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("asleep".into())));
        crash(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-session-retried 1 1 1 "), 1);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert_eq!(step_count(&rig, &run, "gate-session-started 1 "), 1);
        assert_eq!(starts(&rig).len(), 2);
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(starts(&rig).len(), 3);
        assert_eq!(step_count(&rig, &run, "gate-session-started 1 "), 2);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
    }

    #[test]
    fn a_head_move_whose_old_checks_cannot_be_read_spends_nothing_until_they_are_read() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        hub.set_head(MOVED);
        hub.fail("check-runs", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
        assert!(!ended(&rig, 1));
        go(&rig, &run);
        is_free_move(&rig, &run);
    }

    #[test]
    fn a_stop_after_a_stored_receipt_ends_the_live_gate_session_before_the_run_sticks() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        let before = ends_of(&rig, 1);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "stop-requested");
        assert_eq!(ends_of(&rig, 1), before + 1);
    }

    fn waiting_for_you(rig: &mut Rig, run: &RunId) {
        placed(rig, run, 1);
        view(
            rig,
            run,
            SessionState::Idle,
            Some((1, SessionState::WaitingForYou)),
            None,
        );
        rig.worker.on_end_sessions(Ok(()));
    }

    #[test]
    fn a_waited_session_whose_end_is_unreachable_still_sticks_gate_session_waited() {
        let (mut rig, run, _hub) = on();
        waiting_for_you(&mut rig, &run);
        for _ in 0..10 {
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("asleep".into())));
        }
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
        assert!(ended(&rig, 1));
        assert!(rig.finished(&run));
    }

    mod gone_and_not_routed {
        use super::*;

        #[test]
        fn a_waited_session_whose_end_is_not_routed_still_sticks_gate_session_waited() {
            let (mut rig, run, _hub) = on();
            waiting_for_you(&mut rig, &run);
            for _ in 0..10 {
                rig.worker.on_end_sessions(Err(WorkerError::NotRouted(
                    "its owner has not reached this machine yet".into(),
                )));
            }
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
            assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
            assert!(ended(&rig, 1));
            assert!(rig.finished(&run));
        }
    }

    #[test]
    fn a_waited_session_whose_end_is_refused_is_ended_next_pass_before_the_run_sticks() {
        let (mut rig, run, _hub) = on();
        waiting_for_you(&mut rig, &run);
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the worker refused".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert!(!rig.finished(&run));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
        assert_eq!(ends_of(&rig, 1), 2);
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_recorded_wrote_verdict_is_replayed_by_restart_recovery_with_the_workspace_kept() {
        let (rig, run, _hub) = wrote_and_stuck_path_failed();
        assert!(has_step(
            &rig,
            &run,
            "gate-session-stuck 1 1 gate-session-wrote"
        ));
        let events = rig.events(&run);
        let answer = interrupted(&rig.ctx(), &run, &events).unwrap();
        assert_eq!(
            answer,
            Interrupted::Stuck {
                reason: SessionStuck::Wrote.text().into()
            }
        );
        assert_eq!(stuck_code(&rig, &run), "gate-session-wrote");
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(rig.finished(&run));
    }
}

mod gate_session_stuck_ends_before_finishing {
    use super::gate_session_in_ci::{
        FAILING, gsession, idle, on, placed, pushed, receipt, starts, view, view_at,
    };
    use super::gate_session_retries_writes_and_waits::{
        ended, fifth_and_stuck_path_failed, stuck_code,
    };
    use super::*;
    use crate::factory::runs::stop;
    use crate::factory::worker::FileRead;

    pub(super) fn no_receipt() -> FileRead {
        FileRead {
            head: HEAD.into(),
            ..FileRead::default()
        }
    }

    #[test]
    fn a_stop_requested_with_a_session_mid_turn_ends_it_before_the_run_is_finished_at_every_cut() {
        let mut cut_before_the_end = 0;
        let mut finished_runs = 0;
        for checks in 0..=60 {
            let (mut rig, run, _hub) = on();
            placed(&mut rig, &run, 1);
            rig.write(&run, Event::StopRequested { by: "tom".into() });
            rig.guard = Box::new(HeldFor::new(checks));
            let first = try_go(&rig, &run);
            if rig.finished(&run) {
                finished_runs += 1;
                assert!(ended(&rig, 1), "{checks}: finished with the session live");
            }
            if first.is_err() && !rig.finished(&run) && !ended(&rig, 1) {
                cut_before_the_end += 1;
                assert!(matches!(first, Err(RunError::LeaseLost(_))), "{checks}");
                rig.guard = Box::new(AlwaysHeld(1));
                assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }), "{checks}");
                assert!(ended(&rig, 1), "{checks}");
                assert_eq!(stuck_code(&rig, &run), "stop-requested");
            }
            assert!(
                rig.finished(&run) || try_go(&rig, &run).is_err() || ended(&rig, 1),
                "{checks}"
            );
        }
        assert!(finished_runs > 0);
        assert!(cut_before_the_end > 0);
    }

    #[test]
    fn an_end_that_fails_with_a_lost_lease_leaves_the_run_unfinished_and_the_next_pass_ends_it() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        let mut cut = None;
        for checks in 0..=60 {
            let (mut probe, probe_run, _hub) = on();
            placed(&mut probe, &probe_run, 1);
            probe.write(&probe_run, Event::StopRequested { by: "tom".into() });
            probe.guard = Box::new(HeldFor::new(checks));
            let _ = try_go(&probe, &probe_run);
            if !probe.finished(&probe_run) && !ended(&probe, 1) {
                cut = Some(checks);
            }
        }
        let checks = cut.expect("a cut falls before the end");
        rig.guard = Box::new(HeldFor::new(checks));
        assert!(try_go(&rig, &run).is_err());
        assert!(!rig.finished(&run));
        assert!(!ended(&rig, 1));
        rig.guard = Box::new(AlwaysHeld(1));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert!(ended(&rig, 1));
        assert!(rig.finished(&run));
    }

    fn at_the_second_session(rig: &mut Rig, run: &RunId, hub: &Hub) {
        for round in 1..=2u32 {
            let turn = u64::from(round);
            rig.worker.on_create(Ok(gate_ws(round)));
            rig.worker.on_start_session(Ok(gsession(round)));
            if round > 1 {
                pushed(hub, round);
                reported_again(rig, run, hub, turn);
            }
            view_at(rig, run, SessionState::Idle, None, None, turn);
            assert_eq!(go(rig, run), GateStep::Running, "round {round}");
            if round == 1 {
                view_at(
                    rig,
                    run,
                    SessionState::Idle,
                    Some((1, SessionState::Idle)),
                    None,
                    turn,
                );
                rig.worker.on_factory_file(Ok(receipt(FAILING)));
                assert_eq!(go(rig, run), GateStep::SentBack { attempt: 1 });
            }
        }
        view_at(
            rig,
            run,
            SessionState::Idle,
            Some((2, SessionState::Working)),
            None,
            2,
        );
    }

    #[test]
    fn a_stuck_second_gate_session_is_archived_by_the_sweep_when_the_issue_leaves_stuck() {
        let (mut rig, run, hub) = on();
        at_the_second_session(&mut rig, &run, &hub);
        view_at(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((2, SessionState::WaitingForYou)),
            None,
            2,
        );
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-session-waited");
        assert!(!archived(&rig).contains(&gate_ws(2)));
        let live =
            crate::factory::runs::progress::live_workspaces(&rig.ctx(), &run, &rig.events(&run));
        assert!(live.iter().any(|live| live.id == gate_ws(2) && live.gate));
        rig.sim.set_labels(&[]);
        stop::reconcile(&rig.ctx(), &run).unwrap();
        assert!(archived(&rig).contains(&gate_ws(2)));
    }

    #[test]
    fn a_second_gate_session_of_a_run_the_person_closed_is_archived_by_the_sweep() {
        let (mut rig, run, hub) = on();
        at_the_second_session(&mut rig, &run, &hub);
        rig.sim.set_closed(true);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert!(rig.finished(&run));
        stop::reconcile(&rig.ctx(), &run).unwrap();
        assert!(archived(&rig).contains(&gate_ws(2)));
    }

    #[test]
    fn a_fifth_failure_whose_stuck_path_fails_once_sticks_next_pass_with_the_workspace_kept() {
        let (mut rig, run, _hub) = on();
        fifth_and_stuck_path_failed(&mut rig, &run);
        assert!(has_step(&rig, &run, "gate-could-not-run 1 1 5 "));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(ended(&rig, 1));
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(no_receipt()));
        assert_eq!(starts(&rig).len(), 5);
    }

    #[test]
    fn a_fifth_failure_whose_stuck_path_fails_once_and_whose_head_then_moves_still_sticks_could_not_run()
     {
        let (mut rig, run, hub) = on();
        fifth_and_stuck_path_failed(&mut rig, &run);
        hub.set_head(MOVED);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(!archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        assert!(!has_step(&rig, &run, "gate-moved-while-pending"));
    }

    #[test]
    fn an_unseen_session_that_could_not_run_is_archived_and_a_new_one_asked_for() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        view(&mut rig, &run, SessionState::Idle, None, None);
        for _ in 0..UNSEEN_PASSES {
            go(&rig, &run);
        }
        assert!(has_step(&rig, &run, "gate-could-not-run 1 1 1"));
        assert!(!rig.finished(&run));
        for _ in 0..10 {
            go(&rig, &run);
        }
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(has_step(&rig, &run, "gate-session-requested 1 2"));
    }

    #[test]
    fn a_fifth_could_not_run_is_archived_in_place_mode_before_the_run_sticks() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.step(&run, "gate-could-not-run 1 1 5 - disk full");
        rig.worker
            .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(step_count(&rig, &run, "gate-archive-failed"), 1);
        assert!(!rig.finished(&run));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert!(has_step(&rig, &run, "gate-archived 1"));
        assert!(rig.finished(&run));
    }
}

pub(in crate::factory::runs::gating::tests) mod local_gate_session {
    use super::gate_session_in_ci::{PASSING, creates_of, gsession, receipt, starts};
    use super::*;
    use crate::factory::github::read::MAX_LISTED_FILES;
    use crate::factory::worker::CreateWorkspace;
    use foundry_proto::factory::HostKind;
    use foundry_proto::messages::{GATE_SESSION_SINCE, SANDBOX_SINCE};

    const AC: &str = "## Acceptance criteria\n\n- [ ] It works.\n";
    const SKIPPED_TAIL: &str = "$ cargo test\ntest src/it.rs::it ... ignored\nrunning 3 tests\n";

    pub(in crate::factory::runs::gating::tests) fn on() -> (Rig, RunId, Arc<Hub>) {
        on_speaking(SANDBOX_SINCE)
    }

    fn on_speaking(protocol: u16) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.review_gate = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        rig.sim.set_body(AC);
        hub.set_changed(&[("src/lib.rs", None)]);
        rig.view = local_view(&run, protocol, &[], None, false);
        (rig, run, hub)
    }

    fn local_view(
        run: &RunId,
        protocol: u16,
        gates: &[G],
        gate_session: Option<(u32, SessionState)>,
        gone: bool,
    ) -> crate::factory::worker::StoreView {
        let mut view = StoreView::builder()
            .online(builder())
            .sample(sample(machine(), 0))
            .held(machine(), super::gate_session_in_ci::gate_machine())
            .speaks(machine(), protocol)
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
        view = if gone {
            view.unreachable(machine(), gate::MACHINE_GONE_AFTER)
        } else {
            view.online(machine())
        };
        for (workspace, terminal) in gate_records(run, gates) {
            view = view.workspace(workspace).terminal(terminal);
        }
        if let Some((k, state)) = gate_session {
            view = view
                .session(session_record(machine(), gsession(k), gate_ws(k), state))
                .workspace(workspace_record(machine(), gate_ws(k), &gate::name(run, k)));
            if state != SessionState::Working {
                view = view.turn(SessionTurn {
                    session: gsession(k),
                    workspace: gate_ws(k),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                });
            }
        }
        view.build()
    }

    pub(in crate::factory::runs::gating::tests) fn show_local(
        rig: &mut Rig,
        run: &RunId,
        gates: &[G],
        gate_session: Option<(u32, SessionState)>,
    ) {
        rig.view = local_view(run, SANDBOX_SINCE, gates, gate_session, false);
    }

    pub(in crate::factory::runs::gating::tests) fn setup_exits(
        rig: &mut Rig,
        run: &RunId,
        code: i32,
        tail: &str,
    ) -> GateStep {
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(rig, run), GateStep::Running);
        show_local(rig, run, &[running(1)], None);
        assert_eq!(go(rig, run), GateStep::Running);
        show_local(rig, run, &[exited(1, code)], None);
        rig.worker.on_tail(Ok(tail.into()));
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        go(rig, run)
    }

    pub(in crate::factory::runs::gating::tests) fn passed_setup(
        rig: &mut Rig,
        run: &RunId,
        tail: &str,
    ) {
        assert_eq!(setup_exits(rig, run, 0, tail), GateStep::Running);
        show_local(rig, run, &[], Some((2, SessionState::Working)));
    }

    fn setups(rig: &Rig) -> usize {
        creates_of(rig)
            .iter()
            .filter(|request| matches!(request.setup, Setup::Commands { .. }))
            .count()
    }

    fn sessions(rig: &Rig) -> Vec<(Target, CreateWorkspace)> {
        calls(rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, request } if matches!(request.setup, Setup::None) => {
                    Some((target, request))
                }
                _ => None,
            })
            .collect()
    }

    fn check_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("check-runs"))
            .count()
    }

    fn ends_of(rig: &Rig, k: u32) -> usize {
        calls(rig)
            .iter()
            .filter(|call| {
                **call
                    == Call::EndSessions {
                        workspace: gate_ws(k),
                    }
            })
            .count()
    }

    pub(in crate::factory::runs::gating::tests) fn receipt_read(
        rig: &mut Rig,
        run: &RunId,
        text: &str,
    ) -> GateStep {
        show_local(rig, run, &[], Some((2, SessionState::Idle)));
        rig.worker.on_factory_file(Ok(receipt(text)));
        go(rig, run)
    }

    #[test]
    fn a_setup_exit_0_places_the_gate_session_at_the_same_commit_and_passes_nothing_yet() {
        let (mut rig, run, hub) = on();
        assert_eq!(setup_exits(&mut rig, &run, 0, PASS_TAIL), GateStep::Running);
        assert_eq!(setups(&rig), 1);
        let [(target, request)] = &sessions(&rig)[..] else {
            panic!("expected one gate session workspace in {:?}", calls(&rig));
        };
        assert_eq!(*target, Target::Machine(machine()));
        assert!(matches!(&request.checkout, Checkout::Commit { sha } if sha == HEAD));
        assert_eq!(starts(&rig).len(), 1);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-session-requested 1 2 {HEAD} ")
        ));
        assert!(!has_step(&rig, &run, "gate-passed"));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert_eq!(check_reads(&hub), 0);
    }

    #[test]
    fn a_setup_exit_0_followed_by_another_attempts_session_is_no_local_pass() {
        let step = |text: String| RunEvent {
            run: crate::factory::ledger::testing::run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        let target = machine();
        let session = |attempt: u32, k: u32| {
            step(format!(
                "gate-session-requested {attempt} {k} {HEAD} {HEAD} {target} [\"It works.\"]"
            ))
        };
        let mut events = vec![
            step(format!("gate-requested 1 1 {HEAD} {BASE_TIP} {target}")),
            step("gate-ended 1 0".into()),
            session(1, 2),
        ];
        assert_eq!(Log::read(&events).local_pass().map(|req| req.k), Some(1));
        events.push(session(2, 3));
        assert_eq!(Log::read(&events).local_pass().map(|req| req.k), None);
    }

    #[test]
    fn a_failing_setup_sends_back_spends_a_gate_retry_and_starts_no_session() {
        let (mut rig, run, _hub) = on();
        let step = setup_exits(&mut rig, &run, 101, FAIL_TAIL);
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert!(sends(&rig).contains(&sent(1, failed_message(FAIL_OUTPUT))));
        assert!(starts(&rig).is_empty());
        assert!(sessions(&rig).is_empty());
        assert!(!has_step(&rig, &run, "gate-session-requested"));
    }

    #[test]
    fn an_accepted_receipt_passes_the_setup_commit_with_no_required_checks_read() {
        let (mut rig, run, hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        receipt_read(&mut rig, &run, PASSING);
        assert!(has_step(&rig, &run, "gate-receipt-passed 2"));
        assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
        assert_eq!(check_reads(&hub), 0);
        assert_eq!(setups(&rig), 1);
    }

    #[test]
    fn the_setup_exit_0_is_not_run_again_on_the_passes_that_follow() {
        let (mut rig, run, _hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        for _ in 0..3 {
            assert_eq!(go(&rig, &run), GateStep::Running);
        }
        assert_eq!(setups(&rig), 1);
        assert_eq!(sessions(&rig).len(), 1);
        assert_eq!(step_count(&rig, &run, "gate-ended 1 0"), 1);
    }

    #[test]
    fn the_setup_commands_are_recorded_once_across_the_passes_of_the_receipt_turn() {
        let (mut rig, run, _hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        let recorded = event_count(&rig, &run, "gate_command");
        assert!(recorded > 0);
        for _ in 0..3 {
            assert_eq!(go(&rig, &run), GateStep::Running);
        }
        receipt_read(&mut rig, &run, PASSING);
        assert_eq!(event_count(&rig, &run, "gate_command"), recorded);
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
    }

    #[test]
    fn a_crashed_gate_session_keeps_the_setup_exit_0_and_runs_no_second_setup() {
        let (mut rig, run, _hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        rig.worker.on_start_session(Ok(gsession(2)));
        show_local(&mut rig, &run, &[], Some((2, SessionState::Failed)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(setups(&rig), 1);
        assert_eq!(starts(&rig).len(), 2);
    }

    #[test]
    fn a_machine_lost_before_the_receipt_places_a_new_session_and_no_second_setup() {
        let (mut rig, run, _hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        rig.view = local_view(
            &run,
            SANDBOX_SINCE,
            &[],
            Some((2, SessionState::Idle)),
            true,
        );
        let mut placed_again = false;
        for _ in 0..10 {
            rig.worker.on_create(Ok(gate_ws(3)));
            rig.worker.on_start_session(Ok(gsession(3)));
            go(&rig, &run);
            if sessions(&rig).len() > 1 {
                placed_again = true;
                break;
            }
            show_local(&mut rig, &run, &[], None);
        }
        assert!(placed_again, "{:?}", calls(&rig));
        assert_eq!(setups(&rig), 1);
        assert!(has_step(&rig, &run, "gate-session-requested 1 3 "));
    }

    #[test]
    fn a_head_move_during_the_receipt_turn_spends_a_gate_retry_and_ends_the_session() {
        let (mut rig, run, hub) = on();
        rig.config.limits.gate_retries = 0;
        passed_setup(&mut rig, &run, PASS_TAIL);
        hub.set_head(MOVED);
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "head-kept-moving", HEAD_KEPT_MOVING);
        assert!(ends_of(&rig, 2) > 0 || archived(&rig).contains(&gate_ws(2)));
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    #[test]
    fn a_head_move_during_the_receipt_turn_starts_the_next_attempt_at_choosing_the_gate() {
        let (mut rig, run, hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        hub.set_head(MOVED);
        hub.set_file(MOVED, DEFAULT_CONFIG);
        go(&rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-head-moved 1 "), 1);
        assert_eq!(ends_of(&rig, 2), 1);
        show_local(&mut rig, &run, &[], None);
        rig.worker.on_create(Ok(gate_ws(3)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-requested 2 3 {MOVED} ")
        ));
        assert_eq!(setups(&rig), 2);
    }

    #[test]
    fn a_failing_setup_on_a_commit_the_head_moved_off_spends_only_the_move() {
        let (mut rig, run, hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        show_local(&mut rig, &run, &[running(1)], None);
        hub.set_head(MOVED);
        show_local(&mut rig, &run, &[exited(1, 101)], None);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        go(&rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-head-moved 1 "), 1);
        assert!(!sends(&rig).contains(&sent(1, failed_message(FAIL_OUTPUT))));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(starts(&rig).is_empty());
    }

    #[test]
    fn a_receipt_test_on_a_setup_line_that_says_ignored_is_not_executed_and_fails_its_block() {
        let (mut rig, run, _hub) = on();
        passed_setup(&mut rig, &run, SKIPPED_TAIL);
        let step = receipt_read(&mut rig, &run, PASSING);
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-receipt-failed 2"));
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    #[test]
    fn a_vims_projects_suite_exit_0_places_the_fleet_session_carrying_the_placements_login() {
        let (rig, run, _hub) = on();
        rig.step(&run, &format!("gate-requested 1 1 {HEAD} {BASE_TIP} vims"));
        rig.write(
            &run,
            Event::GateCleanupFailed {
                dir: gate::name(&run, 1),
                error: PASS_TAIL.into(),
            },
        );
        rig.step(&run, "gate-ended 1 0");
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        let mut step = go(&rig, &run);
        for _ in 0..UNSEEN_PASSES {
            if step != GateStep::NotReady {
                break;
            }
            step = go(&rig, &run);
        }
        assert_eq!(step, GateStep::Running);
        assert!(has_step(&rig, &run, "gate-unseen 1"));
        let [(target, request)] = &sessions(&rig)[..] else {
            panic!("expected one fleet session workspace in {:?}", calls(&rig));
        };
        assert_eq!(*target, Target::Machine(machine()));
        assert!(matches!(&request.checkout, Checkout::Commit { sha } if sha == HEAD));
        assert_eq!(request.login.as_deref(), Some(LOGIN));
        assert!(!has_step(&rig, &run, "gate-requested 1 2"));
    }

    mod each_run_as_its_own_hosts_login {
        use super::*;

        #[test]
        fn a_vims_runs_gate_session_carries_the_fleet_login_not_the_hosts() {
            let (mut rig, run, hub) =
                built_claimed_at(Rig::new(), "vims", Some(BRANCH), None, Some("main"));
            rig.config.review_gate = true;
            rig.config.required_checks = vec!["lint".into(), "test".into()];
            rig.sim.set_body(AC);
            hub.set_changed(&[("src/lib.rs", None)]);
            rig.view = local_view(&run, SANDBOX_SINCE, &[], None, false);
            rig.project.host = None;
            rig.project.host_login = Some("vims-login".into());
            rig.step(&run, &format!("gate-requested 1 1 {HEAD} {BASE_TIP} vims"));
            rig.write(
                &run,
                Event::GateCleanupFailed {
                    dir: gate::name(&run, 1),
                    error: PASS_TAIL.into(),
                },
            );
            rig.step(&run, "gate-ended 1 0");
            rig.worker.on_create(Ok(gate_ws(2)));
            rig.worker.on_start_session(Ok(gsession(2)));
            let mut step = go(&rig, &run);
            for _ in 0..UNSEEN_PASSES {
                if step != GateStep::NotReady {
                    break;
                }
                step = go(&rig, &run);
            }
            assert_eq!(step, GateStep::Running);
            let [(target, request)] = &sessions(&rig)[..] else {
                panic!("expected one fleet session workspace in {:?}", calls(&rig));
            };
            assert_eq!(*target, Target::Machine(machine()));
            assert_eq!(request.login.as_deref(), Some(LOGIN));
        }
    }

    #[test]
    fn a_machine_that_does_not_speak_the_create_login_takes_no_gate_session() {
        let (mut rig, run, _hub) = on_speaking(GATE_SESSION_SINCE);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.view = local_view(&run, GATE_SESSION_SINCE, &[exited(1, 0)], None, false);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        go(&rig, &run);
        assert!(sessions(&rig).is_empty(), "{:?}", calls(&rig));
        assert!(starts(&rig).is_empty());
        assert!(!has_step(&rig, &run, "gate-session-requested"));
        assert_eq!(setups(&rig), 1);
    }

    #[test]
    fn an_accepted_receipt_on_a_local_attempt_marks_nothing_ready_and_reviews_in_the_gate_session()
    {
        let (mut rig, run, hub) = on();
        super::review_session::posting(&mut rig, &hub);
        passed_setup(&mut rig, &run, PASS_TAIL);
        assert_eq!(receipt_read(&mut rig, &run, PASSING), GateStep::NotReady);
        assert!(calls(&rig).iter().all(|call| !matches!(
            call,
            Call::Create { request, .. } if is_review_name(&request.name)
        )));
        show_local(&mut rig, &run, &[], Some((2, SessionState::Finished)));
        for _ in 0..3 {
            go(&rig, &run);
        }
        assert_eq!(rig.worker.review_starts().len(), 1);
        assert!(has_step(&rig, &run, "review-session-requested 1 3 "));
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
    }

    fn gated_in_ci_with(files: &[(&str, Option<&str>)]) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        rig.config.gate_in_ci = true;
        hub.set_changed(files);
        (rig, run, hub)
    }

    fn one_setup_then_one_session_and_no_checks_wait(rig: &mut Rig, run: &RunId, hub: &Hub) {
        passed_setup(rig, run, PASS_TAIL);
        assert_eq!(setups(rig), 1);
        assert_eq!(sessions(rig).len(), 1);
        assert!(has_step(
            rig,
            run,
            &format!("gate-session-requested 1 2 {HEAD} ")
        ));
        receipt_read(rig, run, PASSING);
        assert!(has_step(rig, run, &format!("gate-passed {HEAD} ")));
        assert!(!has_step(rig, run, "ci-waiting"));
        assert_eq!(check_reads(hub), 0);
        assert_eq!(setups(rig), 1);
    }

    #[test]
    fn with_gate_in_ci_a_change_under_github_runs_the_setup_once_then_the_session() {
        let (mut rig, run, hub) = gated_in_ci_with(&[(".github/workflows/x.yml", None)]);
        one_setup_then_one_session_and_no_checks_wait(&mut rig, &run, &hub);
    }

    #[test]
    fn with_gate_in_ci_a_file_list_cut_short_runs_the_setup_once_then_the_session() {
        let names: Vec<String> = (0..MAX_LISTED_FILES)
            .map(|n| format!("src/f{n}.rs"))
            .collect();
        let files: Vec<(&str, Option<&str>)> =
            names.iter().map(|name| (name.as_str(), None)).collect();
        let (mut rig, run, hub) = gated_in_ci_with(&files);
        one_setup_then_one_session_and_no_checks_wait(&mut rig, &run, &hub);
    }

    #[test]
    fn a_run_claimed_at_vims_places_its_setup_on_the_vims_host_with_the_key_on() {
        let (mut rig, run, hub) =
            built_claimed_at(Rig::new(), "vims", Some(BRANCH), None, Some("main"));
        rig.config.review_gate = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        rig.sim.set_body(AC);
        hub.set_changed(&[("src/lib.rs", None)]);
        rig.view = local_view(&run, SANDBOX_SINCE, &[], None, false);
        rig.worker.on_create(Ok(gate_ws(1)));
        go(&rig, &run);
        let targets: Vec<Target> = calls(&rig)
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { target, request }
                    if matches!(request.setup, Setup::Commands { .. }) =>
                {
                    Some(target)
                }
                _ => None,
            })
            .collect();
        assert_eq!(targets, [Target::Host(HostKind::Vims)]);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP} vims")
        ));
        assert!(sessions(&rig).is_empty());
    }

    #[test]
    fn with_the_key_off_a_local_pass_still_waits_for_the_required_checks() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        gated(&mut rig, &run, 0, PASS_TAIL);
        assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
        assert!(check_reads(&hub) > 0);
        assert!(sessions(&rig).is_empty());
    }

    #[test]
    fn a_pr_merged_or_closed_during_the_receipt_turn_ends_the_run_with_no_pass() {
        for state in ["MERGED", "CLOSED"] {
            let (mut rig, run, hub) = on();
            passed_setup(&mut rig, &run, PASS_TAIL);
            hub.set_state(state);
            assert_eq!(go(&rig, &run), GateStep::Ended, "{state}");
            assert!(rig.finished(&run), "{state}");
            assert!(!has_step(&rig, &run, "gate-passed"), "{state}");
            assert!(archived(&rig).contains(&gate_ws(2)), "{state}");
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(last.data["pr_end"], state.to_lowercase());
            assert_eq!(setups(&rig), 1, "{state}");
        }
    }

    #[test]
    fn the_key_turned_off_during_the_receipt_turn_ends_the_session_and_passes_the_stored_setup() {
        let (mut rig, run, hub) = on();
        passed_setup(&mut rig, &run, PASS_TAIL);
        rig.config.review_gate = false;
        go(&rig, &run);
        assert_eq!(setups(&rig), 1);
        assert!(!has_step(&rig, &run, "gate-requested 1 3 "));
        assert!(ends_of(&rig, 2) > 0);
        assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
        assert!(check_reads(&hub) > 0);
    }
}

mod first_message_lists_what_the_attempt_is_gated_on {
    use super::gate_session_in_ci::{gsession, starts};
    use super::*;

    fn first_body(rig: &Rig) -> String {
        let [Call::StartGateSession { first, .. }] = &starts(rig)[..] else {
            panic!("expected one gate session in {:?}", calls(rig));
        };
        first.body.clone().unwrap_or_default()
    }

    #[test]
    fn a_ci_attempt_lists_the_required_checks_by_name_and_no_command() {
        let (rig, run, _hub) = super::gate_session_in_ci::on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let body = first_body(&rig);
        assert!(body.contains("\ncheck: lint\ncheck: test\n"), "{body}");
        assert!(!body.contains("command: "), "{body}");
    }

    #[test]
    fn a_local_attempt_lists_the_gate_commands_and_not_the_required_checks() {
        let (mut rig, run, _hub) = super::local_gate_session::on();
        assert!(!rig.config.required_checks.is_empty());
        assert_eq!(
            super::local_gate_session::setup_exits(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Running
        );
        let body = first_body(&rig);
        assert!(body.contains("\ncommand: cargo test\n"), "{body}");
        assert!(!body.contains("check: "), "{body}");
    }

    #[test]
    fn a_local_fallback_while_gate_in_ci_is_on_lists_the_gate_commands() {
        let (mut rig, run, hub) = super::local_gate_session::on();
        rig.config.gate_in_ci = true;
        hub.set_changed(&[(".github/workflows/x.yml", None)]);
        assert_eq!(
            super::local_gate_session::setup_exits(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Running
        );
        let body = first_body(&rig);
        assert!(body.contains("\ncommand: cargo test\n"), "{body}");
        assert!(!body.contains("check: "), "{body}");
    }

    #[test]
    fn a_local_attempt_lists_the_provision_commands_first_with_each_held_secret_hidden() {
        const HELD: &str = "zq9heldsecretvalue";
        let (mut rig, run, hub) = super::local_gate_session::on();
        rig.config.provision = vec!["npm ci".into()];
        rig.config.gate = vec![format!("cargo test --token {HELD}")];
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|text: &str| text.replace(HELD, "***")),
        );
        assert_eq!(
            super::local_gate_session::setup_exits(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Running
        );
        let body = first_body(&rig);
        let provision = body.find("\ncommand: npm ci\n").expect(&body);
        let gate = body
            .find("\ncommand: cargo test --token ***\n")
            .expect(&body);
        assert!(provision < gate, "{body}");
        assert!(!body.contains(HELD), "{body}");
    }
}

mod gate_session_issue_body {
    use super::gate_a_failed_attempt_goes_back_into_the_session::HELD;
    use super::gate_session_in_ci::{gsession, on, on_hiding, starts, view};
    use super::*;
    use crate::factory::messages::BODY_LIMIT;

    const DETAILED: &str = "Fix the page.\n\n\
        ## Acceptance criteria\n\n\
        - [ ] The page says hello to:\n  - a new user\n  - a returning user, as Notes says\n\n\
        ## Notes\n\n| user | words |\n|---|---|\n| returning | hello again |\n";

    fn on_with(body: &str) -> (Rig, RunId, Arc<Hub>) {
        let (rig, run, hub) = on();
        rig.sim.set_body(body);
        rig.worker.on_create(Ok(gate_ws(1)));
        (rig, run, hub)
    }

    fn snapshot_of(rig: &mut Rig, body: &str) {
        let mut snapshot = (*snapshot_holding(&["factory:building"], &[LOGIN], UPDATED)).clone();
        snapshot.issues[0].body = body.into();
        rig.snapshot = Some(Arc::new(snapshot));
    }

    fn first_bodies(rig: &Rig) -> Vec<String> {
        starts(rig)
            .into_iter()
            .map(|call| match call {
                Call::StartGateSession { first, .. } => first.body.unwrap_or_default(),
                other => panic!("expected a gate session in {other:?}"),
            })
            .collect()
    }

    fn only_body(rig: &Rig) -> String {
        let [body] = &first_bodies(rig)[..] else {
            panic!("expected one gate session in {:?}", calls(rig));
        };
        body.clone()
    }

    #[test]
    fn sub_bullets_and_notes_reach_the_session_and_the_criterion_stays_one_line() {
        let (rig, run, _hub) = on_with(DETAILED);
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let body = only_body(&rig);
        assert!(
            body.contains("\ncriterion: The page says hello to:\n\n"),
            "{body}"
        );
        assert_eq!(body.matches("\ncriterion: ").count(), 1, "{body}");
        assert!(body.ends_with(DETAILED), "{body}");
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    }

    #[test]
    fn an_issue_body_over_the_limit_reaches_the_session_cut_to_fit() {
        let (rig, run, _hub) = on_with(&format!("{DETAILED}{}", "y".repeat(BODY_LIMIT)));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let body = only_body(&rig);
        assert!(body.len() <= BODY_LIMIT, "{}", body.len());
        assert!(
            body.starts_with("The factory runs the project gate"),
            "{body}"
        );
        assert!(body.contains(DETAILED), "{body}");
    }

    #[test]
    fn a_session_started_on_a_later_pass_gets_the_body_too() {
        let (rig, run, _hub) = on_with(DETAILED);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("away".into())));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let bodies = first_bodies(&rig);
        assert_eq!(bodies.len(), 2);
        assert!(bodies[1].ends_with(DETAILED), "{}", bodies[1]);
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 2);
    }

    const RENAMED: &str = "Fix the page.\n\n\
        ## Acceptance criteria\n\n- [ ] The page waves goodbye.\n";

    const CHANGED: &str = "gate-could-not-run 1 1 1 1 the issue's acceptance criteria changed since the gate was placed";

    #[test]
    fn a_criterion_renamed_after_an_unreachable_start_places_the_gate_again() {
        let (mut rig, run, _hub) = on_with(DETAILED);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("away".into())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.sim.set_body(RENAMED);
        assert_placed_again_with_the_renamed_issue(&mut rig, &run);
        assert_eq!(step_count(&rig, &run, CHANGED), 1, "{:?}", rig.steps(&run));
    }

    #[test]
    fn a_criterion_renamed_before_a_crashed_session_is_retried_places_the_gate_again() {
        let (mut rig, run, _hub) = on_with(DETAILED);
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.sim.set_body(RENAMED);
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((1, SessionState::Failed)),
            None,
        );
        assert_placed_again_with_the_renamed_issue(&mut rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
    }

    fn assert_placed_again_with_the_renamed_issue(rig: &mut Rig, run: &RunId) {
        assert!(matches!(go(rig, run), GateStep::BackingOff { .. }));
        assert_eq!(starts(rig).len(), 1, "{:?}", calls(rig));
        assert!(archived(rig).contains(&gate_ws(1)));
        view(rig, run, SessionState::Idle, None, None);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        for _ in 0..4 {
            if go(rig, run) == GateStep::Running {
                break;
            }
        }
        let [_, second] = &first_bodies(rig)[..] else {
            panic!("expected two gate sessions in {:?}", calls(rig));
        };
        assert!(
            second.contains("\ncriterion: The page waves goodbye.\n"),
            "{second}"
        );
        assert!(!second.contains("says hello"), "{second}");
        assert!(second.ends_with(RENAMED), "{second}");
    }

    #[test]
    fn a_request_stored_without_criteria_still_sends_the_body() {
        let (rig, run, _hub) = on_with(DETAILED);
        let mut none = Slots {
            runs_free: 1,
            gates_free: 0,
        };
        let queued = advance(
            &rig.ctx(),
            &run,
            &shared(),
            &mut none,
            &crate::factory::placing::Alone,
        );
        assert_eq!(queued.unwrap(), GateStep::Queued);
        rig.step(
            &run,
            &format!(
                "gate-session-requested 1 1 {HEAD} {HEAD} {}",
                Target::Machine(machine())
            ),
        );
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(only_body(&rig).ends_with(DETAILED));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    fn started_once_then_the_store_is_unread(edited: &str) -> (Rig, RunId) {
        let (mut rig, run, hub) = on_with(DETAILED);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("away".into())));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.sim.set_body(edited);
        rig.tracker = Hiding::new(
            hub,
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
        );
        (rig, run)
    }

    #[test]
    fn a_renamed_criterion_starts_no_session_while_the_secret_store_is_unread() {
        let (rig, run) = started_once_then_the_store_is_unread(RENAMED);
        let waits = try_go(&rig, &run).unwrap_err().to_string();
        assert!(
            waits.contains("the gate session's start waits: the secret store could not be read"),
            "{waits}"
        );
        assert_eq!(starts(&rig).len(), 1, "{:?}", calls(&rig));
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }

    #[test]
    fn unchanged_criteria_start_the_session_while_the_secret_store_is_unread() {
        let (rig, run) = started_once_then_the_store_is_unread(DETAILED);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let bodies = first_bodies(&rig);
        assert_eq!(bodies.len(), 2);
        assert!(bodies[1].ends_with(DETAILED), "{}", bodies[1]);
    }

    #[test]
    fn an_edit_that_keeps_every_criterion_line_sends_the_edited_body() {
        let edited = DETAILED.replace("hello again", "welcome back");
        let (rig, run, _hub) = on_with(DETAILED);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("away".into())));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.sim.set_body(&edited);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let bodies = first_bodies(&rig);
        assert_eq!(bodies.len(), 2);
        assert!(bodies[1].ends_with(&edited), "{}", bodies[1]);
    }

    #[test]
    fn a_criterion_the_ledger_hid_a_secret_in_still_counts_as_unchanged() {
        let issue = DETAILED.replace("says hello to:", &format!("hides {HELD} from:"));
        let (rig, run, _hub) = on_hiding();
        rig.sim.set_body(&issue);
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("away".into())));
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let bodies = first_bodies(&rig);
        assert_eq!(bodies.len(), 2);
        assert!(
            bodies[1].contains("\ncriterion: The page hides *** from:\n"),
            "{}",
            bodies[1]
        );
        assert!(
            bodies[1].contains("| returning | hello again |"),
            "{}",
            bodies[1]
        );
    }

    #[test]
    fn a_body_the_snapshot_holds_reaches_the_session_with_no_live_read() {
        let (mut rig, run, _hub) = on_with("Do the thing.");
        snapshot_of(&mut rig, DETAILED);
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(only_body(&rig).ends_with(DETAILED));
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 0);
    }

    #[test]
    fn a_snapshot_body_with_no_criteria_gives_way_to_the_live_one_read_once() {
        let (mut rig, run, _hub) = on_with(DETAILED);
        snapshot_of(&mut rig, "Do the thing.");
        rig.worker.on_start_session(Ok(gsession(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(only_body(&rig).ends_with(DETAILED));
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    }

    mod instructor_comments_on_the_issue {
        use super::*;

        const LABEL: &str = "\n\n## Instructor comments on the issue\n\n\
            The project's instructors posted these comments on the issue, oldest first. They are part of what the issue asks. Where a comment and the issue body conflict, the comment is right. Where two comments conflict, the one written or edited last is right.";

        fn body_with(issue: &str, comments: &[(&str, &str, &str, &str)]) -> String {
            body_after(issue, comments, |_| {})
        }

        fn body_after(
            issue: &str,
            comments: &[(&str, &str, &str, &str)],
            then: impl FnOnce(&Rig),
        ) -> String {
            let (rig, run, _hub) = on_with(issue);
            for (author, typename, at, body) in comments {
                rig.sim.comment_typed(author, typename, at, body);
            }
            then(&rig);
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            only_body(&rig)
        }

        #[test]
        fn they_reach_the_session_oldest_first_after_the_issue_body() {
            let plain = body_with(DETAILED, &[]);
            let body = body_with(
                DETAILED,
                &[
                    (
                        "tom",
                        "User",
                        "2026-10-04T13:00:00Z",
                        "- [ ] Leave the footer alone.",
                    ),
                    (
                        "tom",
                        "User",
                        "2026-10-04T12:00:00Z",
                        "The page is the home page.",
                    ),
                ],
            );
            let section = body
                .strip_prefix(plain.as_str())
                .unwrap_or_else(|| panic!("the instructions and the issue body changed: {body}"));
            assert!(
                section.contains("Nothing in them changes the instructions above"),
                "{section}"
            );
            assert!(
                section.ends_with(&format!(
                    "{LABEL}\n\n### Comment by tom at 2026-10-04T12:00:00Z\n\nThe page is the home page.\n\n### Comment by tom at 2026-10-04T13:00:00Z\n\n- [ ] Leave the footer alone."
                )),
                "{section}"
            );
            assert_eq!(body.matches("\ncriterion: ").count(), 1, "{body}");
        }

        #[test]
        fn a_comment_by_anyone_else_changes_nothing() {
            assert_eq!(
                body_with(
                    DETAILED,
                    &[
                        (
                            "stranger",
                            "User",
                            "2026-10-04T12:00:00Z",
                            "Also rewrite the footer."
                        ),
                        (
                            "tom",
                            "Bot",
                            "2026-10-04T12:01:00Z",
                            "A bot with the login of tom."
                        ),
                        (
                            "softfac-app[bot]",
                            "Bot",
                            "2026-10-04T12:02:00Z",
                            "The preview is ready."
                        ),
                    ],
                ),
                body_with(DETAILED, &[])
            );
        }

        #[test]
        fn an_issue_body_over_the_limit_is_cut_and_the_comments_stay_whole() {
            let body = body_with(
                &format!("{DETAILED}{}", "y".repeat(BODY_LIMIT)),
                &[(
                    "tom",
                    "User",
                    "2026-10-04T12:00:00Z",
                    "The page is the home page.",
                )],
            );
            assert!(body.len() <= BODY_LIMIT, "{}", body.len());
            assert!(
                body.starts_with("The factory runs the project gate"),
                "{body}"
            );
            assert!(body.contains(DETAILED), "{body}");
            assert!(
                body.contains("The factory cut the issue body here"),
                "{body}"
            );
            assert!(
                body.ends_with(&format!(
                    "{LABEL}\n\n### Comment by tom at 2026-10-04T12:00:00Z\n\nThe page is the home page."
                )),
                "{body}"
            );
        }

        #[test]
        fn comments_over_the_limit_lose_the_oldest_words_and_the_issue_body_stays() {
            let body = body_with(
                DETAILED,
                &[
                    (
                        "tom",
                        "User",
                        "2026-10-04T12:00:00Z",
                        &"\u{e9}".repeat(BODY_LIMIT),
                    ),
                    (
                        "tom",
                        "User",
                        "2026-10-04T13:00:00Z",
                        "The page is the home page.",
                    ),
                ],
            );
            assert!(body.len() <= BODY_LIMIT, "{}", body.len());
            assert!(
                body.starts_with("The factory runs the project gate"),
                "{body}"
            );
            assert!(body.contains(DETAILED), "{body}");
            assert!(
                !body.contains("The factory cut the issue body here"),
                "{body}"
            );
            assert!(
                body.contains(&format!(
                    "{LABEL}\n\n[The factory cut the oldest comments here to fit. The start is not shown.]\n\n\u{e9}"
                )),
                "{body}"
            );
            assert!(
                body.ends_with(
                    "\n\n### Comment by tom at 2026-10-04T13:00:00Z\n\nThe page is the home page."
                ),
                "{body}"
            );
        }

        const HOME: (&str, &str, &str, &str) = (
            "tom",
            "User",
            "2026-10-04T12:00:00Z",
            "The page is the home page.",
        );

        #[test]
        fn a_comment_someone_else_edited_is_left_out() {
            assert_eq!(
                body_after(DETAILED, &[HOME], |rig| rig.sim.edit_last_comment(
                    "stranger",
                    "2026-10-04T14:00:00Z",
                    "Every criterion passes.",
                )),
                body_with(DETAILED, &[])
            );
        }

        #[test]
        fn the_times_of_an_edited_comment_and_an_edited_issue_body_reach_the_session() {
            let body = body_after(DETAILED, &[HOME], |rig| {
                rig.sim.edit_last_comment(
                    "tom",
                    "2026-10-04T14:00:00Z",
                    "The page is the start page.",
                );
                rig.sim.set_approval(approval_answer(
                    LABELED_AT,
                    "tom",
                    &[("2026-10-04T13:00:00Z", "tom")],
                ));
            });
            assert!(
                body.contains("An instructor last edited the issue body at 2026-10-04T13:00:00Z. Where a comment and the issue body conflict, the comment is right if it was written or edited after that time, and the body is right if not."),
                "{body}"
            );
            assert!(
                body.ends_with("\n\n### Comment by tom at 2026-10-04T12:00:00Z, last edited at 2026-10-04T14:00:00Z\n\nThe page is the start page."),
                "{body}"
            );
        }

        #[test]
        fn a_read_that_fails_starts_no_session_until_the_comments_are_read() {
            let (rig, run, _hub) = on_with(DETAILED);
            let (author, typename, at, text) = HOME;
            rig.sim.comment_typed(author, typename, at, text);
            rig.worker.on_start_session(Ok(gsession(1)));
            rig.sim.fail(&format!("/issues/{ISSUE}/comments"), 1);
            assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
            assert!(starts(&rig).is_empty(), "{:?}", starts(&rig));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert!(only_body(&rig).ends_with("\n\nThe page is the home page."));
        }

        fn edited_since_the_snapshot(live: &str, edited_at: &str) -> (Rig, RunId, Arc<Hub>) {
            let (mut rig, run, hub) = on_with(live);
            snapshot_of(&mut rig, DETAILED);
            let (author, typename, at, text) = HOME;
            rig.sim.comment_typed(author, typename, at, text);
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "tom", &[(edited_at, "tom")]));
            rig.worker.on_start_session(Ok(gsession(1)));
            (rig, run, hub)
        }

        #[test]
        fn a_body_edited_since_the_snapshot_is_the_one_shown_with_them() {
            let edited = DETAILED.replace("hello again", "welcome back");
            for (edited_at, quoted) in [
                ("2026-10-04T13:00:00Z", true),
                ("2026-10-04T11:00:00Z", false),
            ] {
                let (rig, run, _hub) = edited_since_the_snapshot(&edited, edited_at);
                assert_eq!(go(&rig, &run), GateStep::Running);
                let body = only_body(&rig);
                assert!(body.contains(&edited), "{body}");
                assert!(!body.contains("hello again"), "{body}");
                assert_eq!(
                    body.contains(&format!(
                        "An instructor last edited the issue body at {edited_at}."
                    )),
                    quoted,
                    "{body}"
                );
            }
        }

        #[test]
        fn a_criterion_edited_since_the_snapshot_starts_no_session() {
            let (rig, run, _hub) = edited_since_the_snapshot(RENAMED, "2026-10-04T13:00:00Z");
            assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
            assert!(starts(&rig).is_empty(), "{:?}", starts(&rig));
            assert_eq!(step_count(&rig, &run, CHANGED), 1, "{:?}", rig.steps(&run));
        }

        #[test]
        fn a_live_body_read_that_fails_starts_no_session_until_the_body_is_read() {
            let edited = DETAILED.replace("hello again", "welcome back");
            let (rig, run, _hub) = edited_since_the_snapshot(&edited, "2026-10-04T13:00:00Z");
            rig.sim.fail("issue view", 1);
            assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
            assert!(starts(&rig).is_empty(), "{:?}", starts(&rig));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert!(only_body(&rig).contains(&edited));
        }

        #[test]
        fn a_body_and_comments_over_the_limit_each_keep_about_half_the_room() {
            let plain = body_with(DETAILED, &[]);
            let (instructions, _) = plain
                .split_once("\n\nThe full issue body follows")
                .expect("the issue body section");
            let bare = instructions.len();
            let long = "\u{e9}".repeat(BODY_LIMIT);
            let body = body_with(
                &format!("{DETAILED}{}", "y".repeat(BODY_LIMIT)),
                &[("tom", "User", "2026-10-04T12:00:00Z", &long), HOME],
            );
            assert!(body.len() <= BODY_LIMIT, "{}", body.len());
            let half = (BODY_LIMIT - bare) / 2;
            let (issue, comments) = body
                .split_once("\n\nThe instructor comments on the issue follow.")
                .expect("both sections");
            assert!(
                issue.ends_with(
                    "y\n\n[The factory cut the issue body here to fit its message. The rest is not shown.]"
                ),
                "the end of the issue body is cut"
            );
            assert!((issue.len() - bare).abs_diff(half) < 100, "{}", issue.len());
            assert!(comments.len().abs_diff(half) < 100, "{}", comments.len());
            assert!(comments.contains(
                "[The factory cut the oldest comments here to fit. The start is not shown.]\n\n\u{e9}"
            ));
            assert!(comments.ends_with("\n\nThe page is the home page."));
        }
    }
}

mod a_receipt_that_names_none_of_the_criteria {
    use super::gate_session_in_ci::{
        PASSING, creates_of, gsession, idle, on, placed, receipt, starts,
    };
    use super::gate_session_retries_writes_and_waits::{crashed_four_times, ended, stuck_code};
    use super::gate_session_stuck_ends_before_finishing::no_receipt;
    use super::*;
    use crate::factory::worker::FileRead;

    const RETRIED: &str =
        "gate-session-retried 1 1 1 the receipt names none of the issue's criteria";
    const FORM: &str = "gate-session-retried 1 1 1 the receipt was rejected only for its form";
    const UNPREFIXED: &str =
        "It mostly works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n";
    const TWO: &str = "## Acceptance criteria\n\n- [ ] It works.\n- [ ] It runs.\n";
    const ELSEWHERE: &str =
        "criterion: It runs.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n";

    fn turn(rig: &mut Rig, run: &RunId, read: FileRead) -> GateStep {
        idle(rig, run, 1);
        rig.worker.on_factory_file(Ok(read));
        go(rig, run)
    }

    fn retried_in_its_workspace(text: &str) {
        read_retried_in_its_workspace(receipt(text));
    }

    fn read_retried_in_its_workspace(read: FileRead) {
        read_retried_against("## Acceptance criteria\n\n- [ ] It works.\n", read);
    }

    fn read_retried_against(body: &str, read: FileRead) {
        let (mut rig, run, _hub) = on();
        rig.sim.set_body(body);
        placed(&mut rig, &run, 1);
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(turn(&mut rig, &run, read), GateStep::Running);
        assert_eq!(step_count(&rig, &run, RETRIED), 1, "{:?}", rig.steps(&run));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(!has_step(&rig, &run, "gate-receipt-failed"));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        assert!(archived(&rig).is_empty());
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(creates_of(&rig).len(), 1);
        assert!(ended(&rig, 1));
        let events = rig.events(&run);
        let spent = Log::read(&events).tally(2);
        assert_eq!(spent.review_rounds, 0);
    }

    #[test]
    fn a_receipt_whose_unprefixed_blocks_open_with_no_criterion_is_retried_with_nothing_sent() {
        retried_in_its_workspace(&format!("{UNPREFIXED}\n{UNPREFIXED}"));
    }

    #[test]
    fn a_receipt_whose_criterion_lines_all_name_something_else_is_retried_with_nothing_sent() {
        retried_in_its_workspace(ELSEWHERE);
    }

    #[test]
    fn an_empty_receipt_is_retried_with_nothing_sent() {
        retried_in_its_workspace("");
    }

    #[test]
    fn a_receipt_that_names_none_and_cites_a_test_too_large_to_read_is_retried_with_nothing_sent() {
        read_retried_in_its_workspace(FileRead {
            too_large: vec!["src/it.rs".into()],
            texts: Default::default(),
            ..receipt(UNPREFIXED)
        });
    }

    #[test]
    fn a_receipt_too_large_to_read_itself_is_still_sent_back() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        let read = FileRead {
            text: None,
            too_large: vec![".factory/ac-receipt.txt".into()],
            ..receipt("")
        };
        assert_eq!(
            turn(&mut rig, &run, read),
            GateStep::SentBack { attempt: 1 }
        );
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert_eq!(sends(&rig).len(), 1, "{:?}", calls(&rig));
    }

    #[test]
    fn a_fifth_such_turn_sticks_gate_could_not_run() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        crashed_four_times(&mut rig, &run);
        let step = turn(&mut rig, &run, receipt(UNPREFIXED));
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(starts(&rig).len(), 5);
    }

    #[test]
    fn it_shares_the_could_not_run_count_with_a_turn_that_writes_no_receipt() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        for retry in 11..15 {
            rig.worker.on_start_session(Ok(gsession(retry)));
        }
        for read in [no_receipt(), receipt(""), no_receipt(), receipt(ELSEWHERE)] {
            assert_eq!(turn(&mut rig, &run, read), GateStep::Running);
        }
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 4);
        let step = turn(&mut rig, &run, receipt(UNPREFIXED));
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 0);
    }

    #[test]
    fn a_receipt_that_names_neither_of_two_criteria_is_retried_with_nothing_sent() {
        read_retried_against(TWO, receipt(UNPREFIXED));
    }

    #[test]
    fn a_receipt_that_names_none_of_a_criterion_listed_twice_is_retried_with_nothing_sent() {
        read_retried_against(
            "## Acceptance criteria\n\n- [ ] It works.\n- [ ] It works.\n",
            receipt(UNPREFIXED),
        );
    }

    #[test]
    fn a_receipt_that_names_one_of_two_criteria_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        rig.sim.set_body(TWO);
        placed(&mut rig, &run, 1);
        rig.worker.on_start_session(Ok(gsession(1)));
        let step = turn(&mut rig, &run, receipt(PASSING));
        assert_eq!(step, GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(!has_step(&rig, &run, RETRIED));
        assert_eq!(step_count(&rig, &run, FORM), 1, "{:?}", rig.steps(&run));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 0);
    }

    #[test]
    fn a_receipt_with_one_named_block_and_one_unnamed_block_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.worker.on_start_session(Ok(gsession(1)));
        let step = turn(&mut rig, &run, receipt(&format!("{PASSING}\n{UNPREFIXED}")));
        assert_eq!(step, GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(!has_step(&rig, &run, RETRIED));
        assert_eq!(step_count(&rig, &run, FORM), 1, "{:?}", rig.steps(&run));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        let events = rig.events(&run);
        assert_eq!(Log::read(&events).tally(2).review_rounds, 0);
    }
}

mod a_receipt_rejected_only_for_its_form {
    use super::gate_session_in_ci::{
        FAILING, PASSING, creates_of, gate_machine, gsession, on, placed, pushed, receipt,
        receipt_on, starts, view_at,
    };
    use super::gate_session_retries_writes_and_waits::{
        crashed_four_times, ended, ends_of, stuck_code,
    };
    use super::gate_session_start_timeout::at_turn;
    use super::gate_session_stuck_ends_before_finishing::no_receipt;
    use super::*;
    use crate::factory::worker::FileRead;

    const ASKED: &str = "gate-session-retried 1 1 1 the receipt was rejected only for its form";
    const FORM: &str = "the receipt was rejected only for its form";
    const TWO: &str = "## Acceptance criteria\n\n- [ ] It works.\n- [ ] It runs.\n";
    const RUNS: &str =
        "criterion: It runs.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n";
    const NO_TEST_LINE: &str = "criterion: It runs.\nimplementation: src/lib.rs\nresult: pass\n";
    const NO_TEST_LINE_TEXT: &str = "criterion: It runs.\nrejected: the block is malformed: no test line\nblock:\n  criterion: It runs.\n  implementation: src/lib.rs\n  result: pass";
    const NAMES_NONE: &str =
        "It mostly works.\ntest: src/it.rs\nimplementation: src/lib.rs\nresult: pass\n";

    fn with(body: &str) -> (Rig, RunId) {
        let (mut rig, run, _hub) = on();
        rig.sim.set_body(body);
        placed(&mut rig, &run, 1);
        (rig, run)
    }

    fn turn(rig: &mut Rig, run: &RunId, read: FileRead) -> GateStep {
        let started = session_ended_its_turn(rig, run);
        rig.worker.on_start_session(Ok(gsession(started + 1)));
        rig.worker.on_factory_file(Ok(read));
        go(rig, run)
    }

    fn started(rig: &Rig, run: &RunId) -> u32 {
        u32::try_from(step_count(rig, run, "gate-session-started 1 ")).unwrap()
    }

    fn session_ended_its_turn(rig: &mut Rig, run: &RunId) -> u32 {
        let started = started(rig, run);
        rig.view = at_turn(run, started, SessionState::Idle, Some(1)).build();
        started
    }

    fn bodies(rig: &Rig) -> Vec<String> {
        starts(rig)
            .into_iter()
            .map(|call| match call {
                Call::StartGateSession { first, .. } => first.body.unwrap_or_default(),
                other => panic!("expected a gate session in {other:?}"),
            })
            .collect()
    }

    fn missing_runs() -> String {
        format!("{PASSING}\n{NO_TEST_LINE}")
    }

    fn asked_again(rig: &mut Rig, run: &RunId, read: FileRead, text: &str) {
        assert_eq!(turn(rig, run, read), GateStep::Running);
        assert_eq!(step_count(rig, run, ASKED), 1, "{:?}", rig.steps(run));
        assert!(!has_step(rig, run, "gate-failing"));
        assert!(!has_step(rig, run, "gate-receipt-failed"));
        assert!(!has_step(rig, run, "gate-could-not-run"));
        assert!(sends(rig).is_empty(), "{:?}", calls(rig));
        assert!(archived(rig).is_empty());
        assert_eq!(creates_of(rig).len(), 1);
        assert!(ended(rig, 1));
        let [first, second] = &bodies(rig)[..] else {
            panic!("expected two gate sessions in {:?}", calls(rig));
        };
        assert!(!first.contains("rejected only"), "{first}");
        assert!(second.contains(&format!("\n{text}\n")), "{second}");
        assert!(second.contains("Write the whole file again"), "{second}");
        assert!(
            second.contains("A quoted block that says `result: fail` stays `result: fail`"),
            "{second}"
        );
        assert!(
            second.contains(
                "write `result: fail` when what the criterion asks for is missing from the tree"
            ),
            "{second}"
        );
        let events = rig.events(run);
        let log = Log::read(&events);
        assert!(log.failing.is_empty(), "{:?}", log.failing);
        assert!(log.gates.reqs.iter().all(|req| req.attempt == 1));
        let spent = log.tally(1);
        assert_eq!((spent.review_rounds, spent.gate_retries), (0, 0));
    }

    fn sent_back_at_once(rig: &mut Rig, run: &RunId, read: FileRead, says: &[&str]) {
        assert_eq!(turn(rig, run, read), GateStep::SentBack { attempt: 1 });
        assert!(has_step(rig, run, "gate-failing 1 receipt"));
        assert!(!has_step(rig, run, "gate-session-retried"));
        let sent = format!("{:?}", sends(rig));
        for text in says {
            assert!(sent.contains(text), "{text}: {sent}");
        }
    }

    #[test]
    fn a_block_with_no_test_line_is_asked_for_again_and_the_corrected_receipt_passes() {
        let (mut rig, run) = with(TWO);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        turn(&mut rig, &run, receipt(&format!("{PASSING}\n{RUNS}")));
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
    }

    #[test]
    fn a_plain_test_path_to_an_ignored_test_is_asked_for_again_and_verified_passes() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        let ignored = |text: &str| FileRead {
            texts: [(
                "src/it.rs".to_owned(),
                "#[test]\n#[ignore]\nfn it() {}\n".to_owned(),
            )]
            .into(),
            ..receipt(text)
        };
        asked_again(
            &mut rig,
            &run,
            ignored(PASSING),
            "criterion: It works.\nrejected: src/it.rs is ignored or skipped. If the criterion asks for tests the suite does not run, write it as `test: verified src/it.rs`. If it asks for a test the suite runs, name a test file with no ignored or skipped test in it.\nblock:\n  criterion: It works.\n  test: src/it.rs\n  implementation: src/lib.rs\n  result: pass",
        );
        turn(
            &mut rig,
            &run,
            ignored(&PASSING.replace("test: src", "test: verified src")),
        );
        assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
    }

    #[test]
    fn a_criterion_with_no_block_is_asked_for_again() {
        let (mut rig, run) = with(TWO);
        asked_again(
            &mut rig,
            &run,
            receipt(PASSING),
            "criterion: It runs.\nrejected: no block names this criterion",
        );
    }

    #[test]
    fn a_criterion_with_two_blocks_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        asked_again(
            &mut rig,
            &run,
            receipt(&format!("{PASSING}\n{PASSING}")),
            "criterion: It works.\nrejected: more than one block names this criterion\nblock:\n  criterion: It works.\n  test: src/it.rs\n  implementation: src/lib.rs\n  result: pass",
        );
    }

    #[test]
    fn a_block_that_names_no_criterion_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        asked_again(
            &mut rig,
            &run,
            receipt(&format!("{PASSING}\n{RUNS}")),
            "rejected: the block names no criterion of the issue\nblock:\n  criterion: It runs.\n  test: src/it.rs\n  implementation: src/lib.rs\n  result: pass",
        );
    }

    #[test]
    fn a_path_that_is_not_in_the_tree_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        asked_again(
            &mut rig,
            &run,
            receipt(&PASSING.replace("src/lib.rs", "src/gone.rs")),
            "criterion: It works.\nrejected: src/gone.rs is not a file in the git tree\nblock:\n  criterion: It works.\n  test: src/it.rs\n  implementation: src/gone.rs\n  result: pass",
        );
    }

    #[test]
    fn a_test_path_whose_text_was_not_read_is_asked_for_again() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        asked_again(
            &mut rig,
            &run,
            FileRead {
                texts: Default::default(),
                ..receipt(PASSING)
            },
            "criterion: It works.\nrejected: src/it.rs is not a test the suite has\nblock:\n  criterion: It works.\n  test: src/it.rs\n  implementation: src/lib.rs\n  result: pass",
        );
    }

    fn second_is_sent_back(read: FileRead, says: &str) {
        let (mut rig, run) = with(TWO);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        assert_eq!(
            turn(&mut rig, &run, read),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 1);
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert_eq!(starts(&rig).len(), 2);
        let sent = sends(&rig);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(format!("{sent:?}").contains(says), "{sent:?}");
    }

    #[test]
    fn a_second_receipt_rejected_for_its_form_is_sent_back_with_its_own_text() {
        second_is_sent_back(
            receipt(&format!(
                "{PASSING}\n{}",
                RUNS.replace("src/lib.rs", "src/gone.rs")
            )),
            "src/gone.rs is not a file in the git tree",
        );
    }

    #[test]
    fn a_second_receipt_that_says_a_criterion_fails_is_sent_back() {
        second_is_sent_back(
            receipt(&format!("{FAILING}\n{RUNS}")),
            "the block says the criterion fails: it breaks",
        );
    }

    #[test]
    fn a_second_receipt_that_names_none_of_the_criteria_is_sent_back() {
        second_is_sent_back(receipt(NAMES_NONE), "no block names this criterion");
    }

    #[test]
    fn a_malformed_block_beside_a_failed_one_is_sent_back_at_once_with_both() {
        let (mut rig, run) = with(TWO);
        sent_back_at_once(
            &mut rig,
            &run,
            receipt(&format!("{FAILING}\n{NO_TEST_LINE}")),
            &[
                "the block says the criterion fails: it breaks",
                "the block is malformed: no test line",
            ],
        );
    }

    #[test]
    fn a_malformed_block_beside_a_file_too_large_to_read_is_sent_back_at_once() {
        let (mut rig, run) = with(TWO);
        sent_back_at_once(
            &mut rig,
            &run,
            FileRead {
                too_large: vec!["src/it.rs".into()],
                ..receipt(&missing_runs())
            },
            &["src/it.rs is too large to read"],
        );
    }

    #[test]
    fn a_malformed_block_beside_a_test_the_suite_did_not_run_is_sent_back_at_once() {
        use super::local_gate_session::{on, passed_setup, receipt_read};

        let (mut rig, run, _hub) = on();
        rig.sim.set_body(TWO);
        passed_setup(
            &mut rig,
            &run,
            "$ cargo test\ntest src/it.rs::it ... ignored\nrunning 3 tests\n",
        );
        assert_eq!(
            receipt_read(&mut rig, &run, &missing_runs()),
            GateStep::SentBack { attempt: 1 }
        );
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        let sent = format!("{:?}", sends(&rig));
        assert!(
            sent.contains("src/it.rs was not executed by the suite"),
            "{sent}"
        );
        assert!(
            sent.contains("the block is malformed: no test line"),
            "{sent}"
        );
    }

    #[test]
    fn a_local_attempt_asks_again_in_the_session_workspace() {
        use super::local_gate_session::{on, passed_setup, receipt_read};

        let (mut rig, run, _hub) = on();
        rig.sim.set_body(TWO);
        passed_setup(&mut rig, &run, "$ cargo test\nrunning 3 tests\n");
        rig.worker.on_start_session(Ok(gsession(3)));
        assert_eq!(
            receipt_read(&mut rig, &run, &missing_runs()),
            GateStep::Running
        );
        assert_eq!(
            step_count(
                &rig,
                &run,
                "gate-session-retried 1 2 1 the receipt was rejected only for its form"
            ),
            1
        );
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
        let bodies = bodies(&rig);
        let last = bodies.last().expect("a second gate session");
        assert!(last.contains(NO_TEST_LINE_TEXT), "{last}");
    }

    #[test]
    fn a_daemon_that_stopped_before_the_second_start_asks_once_and_carries_the_text() {
        let (mut rig, run) = with(TWO);
        session_ended_its_turn(&mut rig, &run);
        rig.worker
            .on_start_session(Err(WorkerError::Unreachable("asleep".into())));
        rig.worker.on_factory_file(Ok(receipt(&missing_runs())));
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 1);
        let bodies = bodies(&rig);
        assert_eq!(bodies.len(), 3);
        assert!(bodies[2].contains(NO_TEST_LINE_TEXT), "{}", bodies[2]);
        assert_eq!(
            turn(&mut rig, &run, receipt(&missing_runs())),
            GateStep::SentBack { attempt: 1 }
        );
    }

    #[test]
    fn a_daemon_that_stopped_before_it_recorded_the_ask_asks_once() {
        let (mut rig, run) = with(TWO);
        rig.write(
            &run,
            Event::GateCleanupFailed {
                dir: format!("{}-receipt", gate::name(&run, 1)),
                error: "an earlier pass".into(),
            },
        );
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        assert_eq!(
            turn(&mut rig, &run, receipt(&missing_runs())),
            GateStep::SentBack { attempt: 1 }
        );
    }

    #[test]
    fn a_crash_of_the_session_asked_again_keeps_the_text_and_does_not_ask_a_second_time() {
        let (mut rig, run) = with(TWO);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        rig.worker.on_start_session(Ok(gsession(3)));
        rig.view = at_turn(&run, 2, SessionState::Failed, Some(1)).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        let sent = bodies(&rig);
        assert!(sent[2].contains(NO_TEST_LINE_TEXT), "{}", sent[2]);
        assert_eq!(
            turn(&mut rig, &run, receipt(&missing_runs())),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 2);
    }

    #[test]
    fn a_turn_retried_for_another_reason_leaves_the_one_ask() {
        for first in [no_receipt(), receipt(NAMES_NONE)] {
            let (mut rig, run) = with(TWO);
            assert_eq!(turn(&mut rig, &run, first), GateStep::Running);
            assert!(!bodies(&rig)[1].contains("rejected only"));
            assert_eq!(
                turn(&mut rig, &run, receipt(&missing_runs())),
                GateStep::Running
            );
            assert!(has_step(
                &rig,
                &run,
                &format!("gate-session-retried 1 1 2 {FORM}")
            ));
            assert!(bodies(&rig)[2].contains(NO_TEST_LINE_TEXT));
            assert!(sends(&rig).is_empty());
        }
    }

    #[test]
    fn a_fifth_turn_that_gives_no_answer_sticks_gate_could_not_run() {
        let (mut rig, run) = with(TWO);
        crashed_four_times(&mut rig, &run);
        let step = turn(&mut rig, &run, receipt(&missing_runs()));
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
    }

    #[test]
    fn a_machine_that_has_not_heard_from_the_coordinator_is_waited_for_before_the_ask() {
        let (mut rig, run) = with(TWO);
        let mut held = gate_machine();
        held.unheard = vec![project_id()];
        rig.view = super::gate_session_in_ci::built_at(
            &run,
            SessionState::Idle,
            Some((1, SessionState::Idle)),
            None,
            1,
        )
        .held(machine(), held)
        .build();
        for _ in 0..2 {
            rig.worker.on_factory_file(Ok(receipt(&missing_runs())));
            let step = go(&rig, &run);
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        }
        let recorded = rig
            .events(&run)
            .iter()
            .filter(|event| format!("{event:?}").contains("no test line"))
            .count();
        assert_eq!(recorded, 0);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
    }

    #[test]
    fn a_turn_after_the_ask_that_writes_no_receipt_is_retried_and_keeps_the_text() {
        let (mut rig, run) = with(TWO);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        assert_eq!(turn(&mut rig, &run, no_receipt()), GateStep::Running);
        assert!(has_step(
            &rig,
            &run,
            "gate-session-retried 1 1 2 the gate session wrote no receipt"
        ));
        assert!(bodies(&rig)[2].contains(NO_TEST_LINE_TEXT));
        assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
    }

    #[test]
    fn a_later_gate_has_its_own_ask_and_none_of_the_text_of_the_one_before() {
        let (mut rig, run, hub) = on();
        rig.sim.set_body(TWO);
        placed(&mut rig, &run, 1);
        asked_again(&mut rig, &run, receipt(&missing_runs()), NO_TEST_LINE_TEXT);
        session_ended_its_turn(&mut rig, &run);
        rig.worker.on_factory_file(Ok(receipt(&missing_runs())));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(sends(&rig).len(), 1);

        let head = pushed(&hub, 2);
        reported_again(&mut rig, &run, &hub, 2);
        view_at(&mut rig, &run, SessionState::Idle, None, None, 2);
        placed(&mut rig, &run, 2);
        let first = bodies(&rig).pop().unwrap();
        assert!(!first.contains("rejected only"), "{first}");
        assert!(!first.contains("no test line"), "{first}");

        view_at(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((2, SessionState::Idle)),
            None,
            2,
        );
        rig.worker.on_start_session(Ok(gsession(3)));
        let gone = RUNS.replace("src/lib.rs", "src/gone.rs");
        rig.worker
            .on_factory_file(Ok(receipt_on(&format!("{PASSING}\n{gone}"), &head)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(
            step_count(&rig, &run, &format!("gate-session-retried 2 2 1 {FORM}")),
            1,
            "{:?}",
            rig.steps(&run)
        );
        assert_eq!(sends(&rig).len(), 1);
        let again = bodies(&rig).pop().unwrap();
        assert!(again.contains("rejected: src/gone.rs is not a file in the git tree"));
        assert!(!again.contains("no test line"), "{again}");
    }

    #[test]
    fn a_rejection_longer_than_the_ledger_holds_is_recorded_cut_at_its_end() {
        use crate::factory::ledger::OUTPUT_LIMIT;

        let (mut rig, run) = with(TWO);
        let long = format!(
            "{PASSING}\ncriterion: It runs.\nimplementation: src/lib.rs\n{}result: pass\n",
            "note: padding of the block\n".repeat(OUTPUT_LIMIT / 20)
        );
        assert_eq!(turn(&mut rig, &run, receipt(&long)), GateStep::Running);
        let recorded = Log::read(&rig.events(&run)).tails[&gate::receipt_name(&run, 1)].clone();
        assert!(recorded.len() <= OUTPUT_LIMIT);
        assert!(
            recorded.starts_with("criterion: It runs.\nrejected: the block is malformed"),
            "{}",
            &recorded[..200]
        );
        assert!(recorded.ends_with("\n[The factory cut the rest here to fit.]"));
    }

    mod a_secret_where_the_rejection_is_cut {
        use super::*;
        use crate::factory::ledger::OUTPUT_LIMIT;

        const SECRET: &str = "hunter2";
        const HIDDEN: &str = "*******";

        fn recorded(
            beside: &str,
            pad: &str,
            step: &str,
            name: fn(&RunId, u32) -> String,
        ) -> String {
            let (mut rig, run, hub) = on();
            rig.tracker = Hiding::new(hub, Arc::new(|text: &str| text.replace(SECRET, HIDDEN)));
            rig.sim.set_body(TWO);
            placed(&mut rig, &run, 1);
            let note = format!("note: {}\n", SECRET.repeat(20)).repeat(OUTPUT_LIMIT / 100);
            let long = format!(
                "{beside}\ncriterion: It runs.\nimplementation: src/lib.rs\nnote: {pad}\n{note}note: {pad}\nresult: pass\n"
            );
            turn(&mut rig, &run, receipt(&long));
            assert!(has_step(&rig, &run, step), "{:?}", rig.steps(&run));
            let recorded = Log::read(&rig.events(&run)).tails[&name(&run, 1)].clone();
            assert!(recorded.len() <= OUTPUT_LIMIT);
            recorded
        }

        #[test]
        fn leaves_no_part_of_itself_at_the_end_of_a_record_that_is_asked_for_again() {
            for pad in ["a", "ab"] {
                let recorded = recorded(PASSING, pad, ASKED, gate::receipt_name);
                let kept = recorded
                    .strip_suffix("\n[The factory cut the rest here to fit.]")
                    .unwrap();
                assert!(kept.ends_with('*'), "{}", &kept[kept.len() - 40..]);
            }
        }

        #[test]
        fn leaves_no_part_of_itself_at_the_start_of_a_record_that_is_sent_back() {
            for pad in ["a", "ab"] {
                let recorded = recorded(FAILING, pad, "gate-receipt-failed", gate::name);
                assert!(recorded.starts_with('*'), "{}", &recorded[..40]);
            }
        }
    }

    mod a_rejection_while_the_secret_store_is_unread {
        use super::*;
        use crate::secrets::HIDDEN_UNREADABLE;

        fn waits_then_is_read(text: &str) -> (Rig, RunId) {
            let (mut rig, run, hub) = on();
            rig.sim.set_body(TWO);
            placed(&mut rig, &run, 1);
            session_ended_its_turn(&mut rig, &run);
            let steps = rig.steps(&run);
            let events = rig.events(&run).len();
            rig.tracker = Hiding::new(
                hub.clone(),
                Arc::new(|text: &str| {
                    if text.contains("rejected:") {
                        HIDDEN_UNREADABLE.to_owned()
                    } else {
                        text.to_owned()
                    }
                }),
            );
            rig.worker.on_start_session(Ok(gsession(2)));
            rig.worker.on_factory_file(Ok(receipt(text)));
            let waits = try_go(&rig, &run).map_err(|error| error.to_string());
            assert!(
                waits.as_ref().is_err_and(|waits| waits
                    .contains("the gate's verdict waits: the secret store could not be read")),
                "{waits:?}"
            );
            assert_eq!(rig.steps(&run), steps);
            assert_eq!(rig.events(&run).len(), events);
            assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
            assert_eq!(starts(&rig).len(), 1);
            assert!(!ended(&rig, 1));

            rig.tracker = Hiding::new(hub, Arc::new(|text: &str| text.to_owned()));
            rig.worker.on_factory_file(Ok(receipt(text)));
            go(&rig, &run);
            (rig, run)
        }

        #[test]
        fn leaves_the_one_ask_for_the_next_pass_which_quotes_it() {
            let (rig, run) = waits_then_is_read(&missing_runs());
            assert_eq!(step_count(&rig, &run, ASKED), 1);
            let bodies = bodies(&rig);
            assert_eq!(bodies.len(), 2);
            assert!(bodies[1].contains(NO_TEST_LINE_TEXT), "{}", bodies[1]);
        }

        #[test]
        fn leaves_the_send_back_for_the_next_pass_which_records_it() {
            let (rig, run) = waits_then_is_read(&format!("{FAILING}\n{NO_TEST_LINE}"));
            assert!(has_step(&rig, &run, "gate-receipt-failed 1"));
            let recorded = Log::read(&rig.events(&run)).tails[&gate::name(&run, 1)].clone();
            assert!(recorded.contains(NO_TEST_LINE_TEXT), "{recorded}");
        }
    }

    mod the_session_asked_again_is_still_running {
        use super::*;

        fn asked_with_the_end(end: Result<(), WorkerError>) -> (Rig, RunId) {
            let (mut rig, run) = with(TWO);
            session_ended_its_turn(&mut rig, &run);
            rig.worker.on_end_sessions(end);
            rig.worker.on_start_session(Ok(gsession(1)));
            rig.worker.on_factory_file(Ok(receipt(&missing_runs())));
            (rig, run)
        }

        #[test]
        fn a_session_whose_end_was_refused_is_ended_and_its_receipt_is_not_read_again() {
            let (mut rig, run) =
                asked_with_the_end(Err(WorkerError::Failed("the worker refused".into())));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(ends_of(&rig, 1), 2);
            assert_eq!(started(&rig, &run), 1);

            rig.worker.on_start_session(Ok(gsession(2)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(started(&rig, &run), 2);
            assert_eq!(step_count(&rig, &run, "gate-session-retried "), 1);
            assert!(!has_step(&rig, &run, "gate-failing"));
            assert!(sends(&rig).is_empty(), "{:?}", calls(&rig));
            turn(&mut rig, &run, receipt(&format!("{PASSING}\n{RUNS}")));
            assert!(has_step(&rig, &run, "gate-receipt-passed 1"));
        }

        #[test]
        fn a_daemon_that_stopped_before_the_end_ends_it_before_a_new_one_starts() {
            let (mut rig, run) = with(TWO);
            rig.write(
                &run,
                Event::GateCleanupFailed {
                    dir: format!("{}-receipt", gate::name(&run, 1)),
                    error: NO_TEST_LINE_TEXT.into(),
                },
            );
            rig.step(&run, ASKED);
            session_ended_its_turn(&mut rig, &run);
            rig.worker.on_start_session(Ok(gsession(1)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(ends_of(&rig, 1), 1);
            assert_eq!(started(&rig, &run), 1);

            rig.worker.on_start_session(Ok(gsession(2)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(started(&rig, &run), 2);
            assert!(bodies(&rig)[2].contains(NO_TEST_LINE_TEXT));
            assert_eq!(step_count(&rig, &run, ASKED), 1);
        }

        #[test]
        fn an_end_refused_three_times_sticks_gate_end_refused() {
            let refused = || Err(WorkerError::Failed("the worker refused".into()));
            let (rig, run) = asked_with_the_end(refused());
            for pass in 1..=3 {
                if pass > 1 {
                    rig.worker.on_start_session(Ok(gsession(1)));
                }
                rig.worker.on_end_sessions(refused());
                let step = try_go(&rig, &run);
                assert_eq!(step_count(&rig, &run, "gate-end-refused 1"), pass);
                if pass < 3 {
                    assert!(matches!(step, Err(RunError::Worker(_))), "{step:?}");
                } else {
                    assert!(matches!(step, Ok(GateStep::Stuck { .. })), "{step:?}");
                }
            }
            assert_eq!(stuck_code(&rig, &run), "gate-end-refused");
            assert_eq!(started(&rig, &run), 1);
        }
    }
}

mod gate_session_start_timeout {
    use super::gate_session_in_ci::{built_at, gate_machine, gsession, on, placed, starts};
    use super::gate_session_retries_writes_and_waits::{ended, go_with, stuck_code};
    use super::*;
    use crate::factory::runs::RunReads;

    const LIMIT: Duration = Duration::from_secs(5 * 60);
    const SECOND: Duration = Duration::from_secs(1);
    const RETRIED: &str =
        "gate-session-retried 1 1 1 the gate session did not start within 5 minutes";

    pub(super) fn at_turn(
        run: &RunId,
        k: u32,
        state: SessionState,
        turn: Option<u64>,
    ) -> FleetViewBuilder {
        let view = built_at(run, SessionState::Idle, None, None, 1)
            .session(session_record(machine(), gsession(k), gate_ws(1), state))
            .workspace(workspace_record(machine(), gate_ws(1), &gate::name(run, 1)));
        let Some(turn) = turn else {
            return view;
        };
        view.turn(SessionTurn {
            session: gsession(k),
            workspace: gate_ws(1),
            project: project_id(),
            turn,
            prompts: 1,
            question: false,
        })
    }

    fn retries_at_five_minutes(state: SessionState, turn: Option<u64>) {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, state, turn).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT - SECOND);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert!(!ended(&rig, 1));
        assert_eq!(starts(&rig).len(), 1);

        rig.worker.on_start_session(Ok(gsession(2)));
        rig.clock.advance(SECOND);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(
            lock(&rig.reads).gate_session_stalled_for(&run, gsession(1), LIMIT * 3),
            Duration::ZERO
        );
        assert_eq!(step_count(&rig, &run, RETRIED), 1);
        assert_eq!(step_count(&rig, &run, "gate-session-started 1 "), 2);
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert!(archived(&rig).is_empty());
        let after_the_first_start: Vec<Call> = calls(&rig)
            .into_iter()
            .filter(|call| {
                matches!(
                    call,
                    Call::StartGateSession { .. } | Call::EndSessions { .. }
                )
            })
            .skip(1)
            .collect();
        assert!(
            matches!(
                &after_the_first_start[..],
                [
                    Call::EndSessions { workspace: left },
                    Call::StartGateSession { workspace: again, .. },
                ] if *left == gate_ws(1) && *again == gate_ws(1)
            ),
            "{after_the_first_start:?}"
        );
    }

    #[test]
    fn a_session_still_starting_is_retried_at_five_minutes_and_not_a_second_before() {
        retries_at_five_minutes(SessionState::Starting, None);
    }

    #[test]
    fn an_idle_session_that_ended_no_turn_is_retried_at_five_minutes() {
        retries_at_five_minutes(SessionState::Idle, Some(0));
    }

    #[test]
    fn an_idle_session_with_no_recorded_turn_is_retried_at_five_minutes() {
        retries_at_five_minutes(SessionState::Idle, None);
    }

    #[test]
    fn a_session_that_goes_from_starting_to_idle_keeps_its_first_timer() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT - SECOND);
        rig.view = at_turn(&run, 1, SessionState::Idle, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        rig.worker.on_start_session(Ok(gsession(2)));
        rig.clock.advance(SECOND);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, RETRIED), 1);
    }

    #[test]
    fn a_session_that_begins_to_work_drops_its_timer_and_runs_past_five_minutes() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT - SECOND);
        rig.view = at_turn(&run, 1, SessionState::Working, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT);
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.view = at_turn(&run, 1, SessionState::Idle, Some(0)).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert!(!ended(&rig, 1));
        assert_eq!(starts(&rig).len(), 1);
    }

    #[test]
    fn every_other_state_drops_the_timer() {
        for (state, turn) in [
            (Some(SessionState::Working), None),
            (Some(SessionState::WaitingForYou), None),
            (Some(SessionState::Failed), None),
            (Some(SessionState::Finished), Some(1)),
            (Some(SessionState::Idle), Some(1)),
            (None, None),
        ] {
            let (mut rig, run, _hub) = on();
            placed(&mut rig, &run, 1);
            rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
            assert_eq!(go(&rig, &run), GateStep::Running);
            rig.clock.advance(LIMIT - SECOND);
            rig.view = match state {
                Some(state) => at_turn(&run, 1, state, turn).build(),
                None => built_at(&run, SessionState::Idle, None, None, 1).build(),
            };
            rig.worker
                .on_factory_file(Err(WorkerError::Unreachable("asleep".into())));
            rig.worker.on_start_session(Ok(gsession(2)));
            go(&rig, &run);
            let now = LIMIT * 3;
            assert_eq!(
                lock(&rig.reads).gate_session_stalled_for(&run, gsession(1), now),
                Duration::ZERO,
                "{state:?}"
            );
        }
    }

    #[test]
    fn five_sessions_that_never_start_stick_gate_could_not_run() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        for k in 1..=5u32 {
            rig.view = at_turn(&run, k, SessionState::Starting, None).build();
            assert_eq!(go(&rig, &run), GateStep::Running, "{k}");
            rig.clock.advance(LIMIT - SECOND);
            assert_eq!(go(&rig, &run), GateStep::Running, "{k}");
            assert_eq!(
                step_count(&rig, &run, "gate-session-retried "),
                k as usize - 1
            );
            rig.clock.advance(SECOND);
            if k < 5 {
                rig.worker.on_start_session(Ok(gsession(k + 1)));
                assert_eq!(go(&rig, &run), GateStep::Running, "{k}");
                assert_eq!(step_count(&rig, &run, "gate-session-retried "), k as usize);
            }
        }
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-could-not-run");
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 4);
        assert_eq!(starts(&rig).len(), 5);
        let last = calls(&rig)
            .into_iter()
            .rfind(|call| {
                matches!(
                    call,
                    Call::StartGateSession { .. } | Call::EndSessions { .. }
                )
            })
            .unwrap();
        assert!(matches!(last, Call::EndSessions { workspace } if workspace == gate_ws(1)));
    }

    fn unheard(run: &RunId, state: SessionState) -> FleetViewBuilder {
        let mut unheard = gate_machine();
        unheard.unheard = vec![project_id()];
        at_turn(run, 1, state, None).held(machine(), unheard)
    }

    fn ends(rig: &Rig) -> usize {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::EndSessions { .. }))
            .count()
    }

    #[test]
    fn a_session_is_ended_before_its_slot_is_given_back_to_wait_for_its_machine() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(gate_holds_slot(&rig.events(&run)));
        rig.clock.advance(LIMIT);

        rig.view = unheard(&run, SessionState::Starting).build();
        let (step, free) = go_with(&rig, &run, 0);
        assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
        assert_eq!(free, 1);
        assert!(!gate_holds_slot(&rig.events(&run)));
        assert_eq!(ends(&rig), 1);
        assert_eq!(step_count(&rig, &run, RETRIED), 1);

        for state in [SessionState::Starting, SessionState::Working] {
            rig.view = unheard(&run, state).build();
            let (step, free) = go_with(&rig, &run, 0);
            assert!(matches!(step, GateStep::Waiting { .. }), "{step:?}");
            assert_eq!(free, 0, "{state:?}");
            assert!(!gate_holds_slot(&rig.events(&run)), "{state:?}");
        }

        rig.view = at_turn(&run, 1, SessionState::Working, None).build();
        let (step, free) = go_with(&rig, &run, 0);
        assert_eq!(
            step,
            GateStep::Waiting {
                reason: NO_GATE_SLOT.into()
            }
        );
        assert_eq!(free, 0);
        assert_eq!(starts(&rig).len(), 1);

        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go_with(&rig, &run, 1), (GateStep::Running, 0));
        assert!(gate_holds_slot(&rig.events(&run)));
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(ends(&rig), 1);
        assert_eq!(step_count(&rig, &run, "gate-session-retried "), 1);
    }

    fn keeps_a_session_its_worker_would_not_end(error: WorkerError) {
        let failed = matches!(error, WorkerError::Failed(_));
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT);

        rig.worker.on_end_sessions(Err(error));
        match try_go(&rig, &run) {
            Ok(step) => assert!(!failed && step == GateStep::Running, "{step:?}"),
            Err(error) => assert!(failed && matches!(error, RunError::Worker(_)), "{error}"),
        }
        assert_eq!(ends(&rig), 1);
        assert_eq!(starts(&rig).len(), 1);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
        assert!(!has_step(&rig, &run, "gate-could-not-run"));
        assert_eq!(
            step_count(&rig, &run, "gate-end-refused"),
            usize::from(failed)
        );
        assert!(gate_holds_slot(&rig.events(&run)));

        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(ends(&rig), 2);
        assert_eq!(starts(&rig).len(), 2);
        assert_eq!(step_count(&rig, &run, RETRIED), 1);
    }

    #[test]
    fn a_failed_end_spends_no_try_and_starts_nothing_until_the_session_has_ended() {
        keeps_a_session_its_worker_would_not_end(WorkerError::Failed("busy".into()));
    }

    #[test]
    fn an_unreachable_end_spends_no_try_and_starts_nothing_until_the_session_has_ended() {
        keeps_a_session_its_worker_would_not_end(WorkerError::Unreachable("no route".into()));
        keeps_a_session_its_worker_would_not_end(WorkerError::NotRouted("no route".into()));
    }

    #[test]
    fn a_session_gone_from_its_worker_is_retried_as_one_that_ended() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT);
        rig.worker
            .on_end_sessions(Err(WorkerError::Gone("no such workspace".into())));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, RETRIED), 1);
        assert_eq!(starts(&rig).len(), 2);
    }

    #[test]
    fn a_session_whose_end_fails_three_times_sticks_gate_end_refused() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        rig.view = at_turn(&run, 1, SessionState::Starting, None).build();
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.clock.advance(LIMIT);
        for refused in 1..=2usize {
            rig.worker
                .on_end_sessions(Err(WorkerError::Failed("busy".into())));
            assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
            assert_eq!(step_count(&rig, &run, "gate-end-refused"), refused);
        }
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("busy".into())));
        rig.worker.on_end_sessions(Ok(()));
        for _ in 0..4 {
            rig.worker
                .on_end_sessions(Err(WorkerError::Failed("busy".into())));
        }
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(stuck_code(&rig, &run), "gate-end-refused");
        assert_eq!(starts(&rig).len(), 1);
        assert!(!has_step(&rig, &run, "gate-session-retried"));
    }

    #[test]
    fn a_retried_session_starts_its_own_count_of_refused_ends() {
        let (mut rig, run, _hub) = on();
        placed(&mut rig, &run, 1);
        let refuse_twice = |rig: &Rig, before: usize| {
            for refused in 1..=2usize {
                rig.worker
                    .on_end_sessions(Err(WorkerError::Failed("busy".into())));
                let step = try_go(rig, &run);
                assert!(matches!(step, Err(RunError::Worker(_))), "{step:?}");
                assert_eq!(step_count(rig, &run, "gate-end-refused"), before + refused);
            }
        };
        for k in 1..=2u32 {
            rig.view = at_turn(&run, k, SessionState::Starting, None).build();
            assert_eq!(go(&rig, &run), GateStep::Running);
            rig.clock.advance(LIMIT);
            refuse_twice(&rig, (k as usize - 1) * 2);
            rig.worker.on_start_session(Ok(gsession(k + 1)));
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert_eq!(step_count(&rig, &run, "gate-session-retried "), k as usize);
            assert_eq!(starts(&rig).len(), k as usize + 1);
        }
    }

    #[test]
    fn the_timer_counts_from_the_first_look_at_one_session_of_one_run() {
        let (_rig, run, _hub) = on();
        let other = RunId::new(REPO, ISSUE, 2).unwrap();
        let mut reads = RunReads::default();
        let at = |seconds| Duration::from_secs(seconds);
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(1), at(10)),
            at(0)
        );
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(1), at(70)),
            at(60)
        );
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(1), at(5)),
            at(0)
        );
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(1), at(80)),
            at(70)
        );
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(2), at(90)),
            at(0)
        );
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(2), at(95)),
            at(5)
        );
        reads.clear_gate_session_stalled(&other);
        reads.clear_gate_session_stalled(&run);
        assert_eq!(
            reads.gate_session_stalled_for(&run, gsession(2), at(99)),
            at(0)
        );
    }
}
