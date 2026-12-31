use super::*;
use crate::factory::ledger::events::Outcome;
use crate::factory::worker::Lost;

fn ask(world: &World) -> ConflictsAsk {
    ask_to_resolve_conflicts(
        &world.rig.ledger,
        world.rig.guard.as_ref(),
        &world.run,
        CauseStep::Operator,
    )
    .unwrap()
}

fn on_base(base: &str) -> World {
    let world = World::new();
    world
        .rig
        .fake
        .set_pull(REPO, pull("OPEN", false, BRANCH, base));
    world
}

#[test]
fn a_request_starts_a_round_on_the_pr_branch_that_merges_the_pull_requests_base() {
    let mut world = on_base("release-7");
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert_eq!(
        world.steps_of("resolve-conflicts"),
        ["resolve-conflicts-asked"]
    );
    assert_eq!(world.round(), round_session());
    let decisions = world.decisions();
    assert_eq!(decisions[0]["n"], 1);
    assert_eq!(decisions[0]["branch"], BRANCH);
    assert_eq!(decisions[0]["items"], json!(["resolve-conflicts"]));
    let message = decisions[0]["message"].as_str().unwrap();
    assert!(message.contains("origin/release-7"), "{message}");
    assert!(
        message.contains("git fetch origin release-7 && git merge origin/release-7"),
        "{message}"
    );
    assert!(message.contains("resolve every conflict"), "{message}");
    assert!(
        message.contains("git push origin HEAD:feat/pr-12"),
        "{message}"
    );
    let Call::Create { request, .. } = world.creates().remove(0) else {
        unreachable!()
    };
    assert_eq!(request.name, "fac/8-1-f1");
    assert_eq!(
        request.checkout,
        Checkout::Branch {
            name: BRANCH.into()
        }
    );
    assert_eq!(world.starts().len(), 1);
    assert_eq!(world.seen().state, Some(State::Building));
}

#[test]
fn a_request_goes_in_the_same_round_as_new_feedback() {
    let world = World::reviewed();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert_eq!(
        world.go(),
        FeedbackStep::Decided {
            round: 1,
            pr: 12,
            items: 2
        }
    );
    let items = world.decisions()[0]["items"].clone();
    assert_eq!(items, json!(["resolve-conflicts", "review:11"]));
}

#[test]
fn a_request_reads_the_feedback_before_the_next_read_is_due() {
    let world = World::new();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
    world.forget_reads();
    world.wait(Duration::from_secs(60));
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.reads().len(), 2, "{:?}", world.reads());
    assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
}

#[test]
fn a_second_request_while_the_first_is_pending_or_its_round_is_under_way_adds_nothing() {
    let mut world = World::new();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    let count = world.count();
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert_eq!(world.count(), count);
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    let count = world.count();
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert_eq!(world.count(), count);
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    world.rig.view = round_view();
    world.rig.worker.on_start_session(Ok(round_session()));
    assert!(matches!(world.go(), FeedbackStep::Started { .. }));
    let count = world.count();
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert_eq!(world.count(), count);
    assert_eq!(world.decisions().len(), 2, "one round, decided once");
    assert_eq!(world.creates().len(), 1);
    assert_eq!(world.starts().len(), 1);
}

#[test]
fn a_request_for_a_run_not_in_pr_open_or_finished_is_refused_and_writes_nothing() {
    let rig = Rig::on_fake();
    let run = run_id(1);
    started(&rig, &run, "main");
    let building = World::of(rig, run);
    let count = building.count();
    assert_eq!(ask(&building), ConflictsAsk::NotWaiting);
    assert_eq!(building.count(), count);

    let finished = World::new();
    finished.rig.write(
        &finished.run,
        Event::Finished {
            outcome: Outcome::PrOpen,
            total_ms: 0,
            gate_attempts: 1,
            review_cycles: None,
            pr_url: Some(URL12.into()),
            pr_end: None,
        },
    );
    let count = finished.count();
    assert_eq!(ask(&finished), ConflictsAsk::NotWaiting);
    assert_eq!(finished.count(), count);
}

#[test]
fn a_request_for_a_run_with_no_ledger_or_its_lease_lost_writes_nothing() {
    let world = World::new();
    let none = RunId::new(REPO, 99, 1).unwrap();
    let asked = ask_to_resolve_conflicts(
        &world.rig.ledger,
        world.rig.guard.as_ref(),
        &none,
        CauseStep::Operator,
    );
    assert_eq!(asked.unwrap(), ConflictsAsk::NotWaiting);
    assert!(world.rig.events(&none).is_empty());
    let count = world.count();
    let error = ask_to_resolve_conflicts(&world.rig.ledger, &Lost, &world.run, CauseStep::Operator)
        .unwrap_err();
    assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
    assert_eq!(world.count(), count);
}

#[test]
fn a_request_with_no_run_slot_waits_and_is_kept_until_a_slot_is_free() {
    let world = World::new();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    let mut none_free = slots(0);
    let mut reserved = Reserved::default();
    let waiting = FeedbackStep::Waiting {
        reason: NO_SLOT.into(),
    };
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        waiting
    );
    world.forget_reads();
    world.wait(Duration::from_secs(60));
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        waiting
    );
    assert_eq!(world.reads(), Vec::<String>::new());
    assert!(world.decisions().is_empty());
    assert_eq!(world.labels(), ["factory:pr-open"]);
    assert_eq!(ask(&world), ConflictsAsk::Already);
    world.wait(Duration::from_secs(60));
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.reads().len(), 2, "{:?}", world.reads());
    assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
}

#[test]
fn a_request_no_person_made_is_not_in_the_round_feedback_starts_once_its_reason_is_gone() {
    for (mergeable, items) in [
        (Mergeable::Conflicting, 2),
        (Mergeable::Mergeable, 1),
        (Mergeable::Unknown, 1),
    ] {
        let world = World::new();
        let by = CauseStep::Pass;
        let asked =
            ask_to_resolve_conflicts(&world.rig.ledger, world.rig.guard.as_ref(), &world.run, by);
        assert_eq!(asked.unwrap(), ConflictsAsk::Recorded);
        let gated = read_progress(&world.events()).pass.unwrap().sha;
        let mut open = pull("OPEN", false, BRANCH, "main");
        open.head_sha = gated;
        open.mergeable = mergeable;
        world.rig.fake.set_pull(REPO, open);
        {
            let ctx = world.rig.ctx();
            let answer = crate::factory::runs::MergeAnswer {
                conflicting: true,
                auto_resolve: true,
                blocked: None,
                again_after: Duration::from_secs(300),
            };
            ctx.reads()
                .keep_pull_request(&world.run, ctx.clock.now(), answer);
        }
        world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
        let step = world.go();
        assert!(
            matches!(step, FeedbackStep::Decided { items: n, .. } if n == items),
            "{mergeable:?}: {step:?}"
        );
        let decided = world.decisions()[0]["items"].to_string();
        assert_eq!(
            decided.contains(CONFLICTS_ITEM),
            mergeable == Mergeable::Conflicting,
            "{decided}"
        );
    }
}

#[test]
fn a_request_with_no_machine_waits_and_is_kept_until_one_can_take_the_round() {
    let mut world = World::new();
    world.rig.view = fleet_with(4).build();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    let FeedbackStep::Waiting { reason } = world.go() else {
        panic!("expected a wait");
    };
    assert!(reason.starts_with("mac:"), "{reason}");
    world.wait(Duration::from_secs(60));
    assert_eq!(world.go(), FeedbackStep::Waiting { reason });
    assert!(world.decisions().is_empty());
    world.rig.view = fleet().build();
    world.wait(Duration::from_secs(60));
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["resolve-conflicts"]));
}

#[test]
fn a_request_after_its_round_ended_and_the_run_is_back_in_pr_open_is_recorded_again() {
    let mut world = World::new();
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    world.round();
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    assert_eq!(ask(&world), ConflictsAsk::Recorded);
    assert_eq!(
        world.steps_of("resolve-conflicts"),
        ["resolve-conflicts-asked", "resolve-conflicts-asked"]
    );
}

#[test]
fn a_request_on_a_pull_request_whose_base_is_not_a_plain_name_goes_stuck_with_no_round() {
    for base in ["main;curl|sh", "-x", "has space", "ünï", "a..b", ""] {
        let world = on_base(base);
        assert_eq!(ask(&world), ConflictsAsk::Recorded, "{base:?}");
        assert_eq!(
            world.go(),
            FeedbackStep::Stuck {
                reason: BRANCH_REFUSED.into()
            },
            "{base:?}"
        );
        assert!(world.decisions().is_empty(), "{base:?}");
        assert!(world.rig.worker.calls().is_empty(), "{base:?}");
        assert_eq!(world.labels(), ["factory:stuck"], "{base:?}");
    }
    let reviewed = on_base("main;curl|sh");
    reviewed.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
    assert!(matches!(
        reviewed.go(),
        FeedbackStep::Decided { items: 1, .. }
    ));
}

#[test]
fn a_request_for_a_pr_open_run_that_is_stuck_or_re_gating_is_refused_and_starts_no_round() {
    let stuck = World::new();
    stuck.rig.write(
        &stuck.run,
        Event::Stuck {
            reason: "x".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    let stuck_stop = World::new();
    stuck_stop.rig.step(
        &stuck_stop.run,
        "stuck-stop {\"code\":\"launch-failed\",\"stop\":{\"reason\":\"x\"}}",
    );
    let regating = World::new();
    regating.rig.write(
        &regating.run,
        Event::GateRegate {
            sha: HEAD.into(),
            base_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into(),
            previous_base_sha: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
            conflict: true,
        },
    );
    let relaunching = World::new();
    relaunching.rig.write(
        &relaunching.run,
        Event::RegateRelaunching {
            attempt: 2,
            branch: BRANCH.into(),
            message: "boom".into(),
        },
    );
    for (name, world) in [
        ("stuck", stuck),
        ("stuck-stop", stuck_stop),
        ("regating", regating),
        ("relaunching", relaunching),
    ] {
        assert_eq!(world.seen().state, Some(State::PrOpen), "{name}");
        let count = world.count();
        assert_eq!(ask(&world), ConflictsAsk::NotWaiting, "{name}");
        assert_eq!(world.count(), count, "{name}");
        assert!(world.steps_of("resolve-conflicts").is_empty(), "{name}");
        let _ = world.go();
        assert!(world.decisions().is_empty(), "{name}");
    }
}

#[test]
fn a_request_written_while_a_round_without_it_was_decided_starts_the_next_round() {
    let world = World::new();
    world.rig.step(&world.run, "resolve-conflicts-asked");
    world.rig.write(
        &world.run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: BRANCH.into(),
            items: vec!["review:11".into()],
            left: vec![],
            message: "Please rename it.".into(),
        },
    );
    world.rig.moved(&world.run, State::PrOpen, State::Building);
    assert_eq!(ask(&world), ConflictsAsk::Already);
    world.rig.write(
        &world.run,
        Event::SessionLaunched {
            thread_id: round_session().to_string(),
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
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    assert_eq!(ask(&world), ConflictsAsk::Already);
    assert!(matches!(
        world.go(),
        FeedbackStep::Decided {
            round: 2,
            items: 1,
            ..
        }
    ));
    assert_eq!(world.decisions()[1]["items"], json!(["resolve-conflicts"]));
}
