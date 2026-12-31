use super::*;

#[test]
fn skips_a_finished_run() {
    let world = guarded(|world| {
        world
            .rig
            .ledger
            .finish(
                &world.run,
                crate::factory::ledger::events::Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Gate, "seed"),
                None,
            )
            .unwrap();
    });
    assert_skips(&world, Skip::Finished);
}

#[test]
fn skips_a_run_with_no_session() {
    let rig = Rig::on_fake();
    let run = run_id(1);
    rig.write(
        &run,
        Event::Claimed {
            machine: m1().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.moved(&run, State::Triage, State::Building);
    let world = World::of(rig, run);
    instructor_activity(&world);
    assert_skips(&world, Skip::NoSession);
}

#[test]
fn skips_every_state_but_building() {
    let rig = Rig::on_fake();
    let run = run_id(1);
    started(&rig, &run, "main");
    let world = World::of(rig, run);
    world
        .rig
        .moved(&world.run, State::Building, State::NeedsInfo);
    instructor_activity(&world);
    assert_skips(&world, Skip::NotBuilding);
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::Stuck {
                reason: "x".into(),
                branch: None,
                commits_ahead: None,
            },
        );
        world.rig.moved(&world.run, State::Building, State::Stuck);
    });
    assert_skips(&world, Skip::NotBuilding);
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        passed_gate(&world.rig, &world.run);
        world.rig.moved(&world.run, State::Building, State::PrOpen);
    });
    assert_skips(&world, Skip::NotBuilding);
}

#[test]
fn skips_a_run_whose_gate_pass_is_recorded() {
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        passed_gate(&world.rig, &world.run);
    });
    assert_skips(&world, Skip::NotBuilding);
}

#[test]
fn skips_a_run_an_operator_asked_to_stop() {
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::StopRequested {
                by: "operator".into(),
            },
        );
    });
    assert_skips(&world, Skip::NotBuilding);
}

#[test]
fn skips_a_transition_to_stuck_or_needs_info_that_was_cut_short() {
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::Stuck {
                reason: "x".into(),
                branch: None,
                commits_ahead: None,
            },
        );
    });
    assert_skips(&world, Skip::NotBuilding);
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::QuestionsPosted {
                questions: "1. why".into(),
            },
        );
    });
    assert_skips(&world, Skip::NotBuilding);
}

#[test]
fn skips_a_run_whose_gate_send_is_pending() {
    let world = guarded(|world| {
        world.rig.step(&world.run, "gate-sending 1 1");
    });
    assert_skips(&world, Skip::GateSendPending);
    let world = guarded(|world| {
        world.rig.step(&world.run, "gate-sending 1 1");
        world.rig.write(
            &world.run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
    });
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn skips_a_run_with_a_relaunch_or_an_interruption_decided() {
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["review:11".into()],
                left: vec![],
                message: "m".into(),
            },
        );
    });
    assert_skips(&world, Skip::Relaunching);
    let world = guarded(|world| {
        world.rig.write(
            &world.run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: None,
                t3_error: None,
                ended_in_pass: 0,
            },
        );
    });
    assert_skips(&world, Skip::Relaunching);
}

#[test]
fn refuses_a_run_of_another_repo_before_touching_anything() {
    let world = guarded(|_| {});
    let other = RunId::new("rawphp/other", 8, 1).unwrap();
    let step = forward(&world.ctx(), &other).unwrap();
    assert_eq!(step, skipped(Skip::OtherRepo));
    assert_eq!(world.counted(), 0);
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn compares_the_repo_case_insensitively() {
    let mut world = guarded(|_| {});
    world.rig.project.repo = "RawPHP/SoftFac".into();
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn on_a_run_with_no_events_is_skipped_as_having_no_session() {
    let rig = Rig::on_fake();
    let world = World::of(rig, run_id(1));
    assert_eq!(forward_in(&world), skipped(Skip::NoSession));
    assert_eq!(world.counted(), 0);
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_failing_activity_read_is_an_error_with_nothing_sent_or_written() {
    let world = guarded(|_| {});
    let count = world.count();
    world.fail_at(world.counted(), false);
    assert!(forward(&world.ctx(), &world.run).is_err());
    assert!(world.sends().is_empty());
    assert_eq!(world.count(), count);
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn a_failed_send_transport_stops_the_call_and_the_rest_is_sent_in_order_under_the_same_count() {
    let world = forwarding();
    script(
        &world,
        vec![
            bare_comment("101", "tom", "one"),
            bare_comment("102", "tom", "two"),
            bare_comment("103", "tom", "three"),
        ],
        None,
    );
    world
        .rig
        .worker
        .on_send(Err(crate::sessions::factory::SendRefused::Failed {
            reason: "timed out".into(),
            prompts: None,
        }));
    assert!(forward(&world.ctx(), &world.run).is_err());
    assert!(forwarded_ids(&world).is_empty());
    assert_eq!(
        world.steps_of("send-intent"),
        ["send-intent forward-comment 101 1"]
    );
    allow(&world, 3);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forwarded_ids(&world), ["101", "102", "103"]);
    let ids: Vec<_> = world
        .sends()
        .into_iter()
        .map(|call| match call {
            Call::Send { message, .. } => message.body.unwrap(),
            _ => unreachable!(),
        })
        .collect();
    assert!(ids[0].contains("one") && ids[1].contains("one"), "{ids:?}");
}

#[test]
fn a_send_t3_refuses_is_dropped_with_a_notice_and_the_call_goes_on() {
    let world = forwarding();
    script(&world, vec![bare_comment("101", "tom", "one")], None);
    world
        .rig
        .worker
        .on_send(Err(crate::sessions::factory::SendRefused::BodyWithoutPath));
    assert_eq!(forward_in(&world), outcome(0, false));
    assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
    let notice = world.comments().join("\n");
    assert!(notice.contains("Foundry refused it"), "{notice}");
    assert!(world.steps().contains(&"comment-dropped 101".to_string()));
    let cause = world.events().pop().unwrap().cause.unwrap();
    assert_eq!(cause["reason"], "comment-dropped");
    let count = world.count();
    let notices = world.comments().len();
    assert_eq!(forward_in(&world), outcome(0, false));
    assert_eq!(world.sends().len(), 1);
    assert_eq!(world.comments().len(), notices);
    assert_eq!(world.count(), count);
}

#[test]
fn a_failed_edit_send_leaves_the_comments_recorded_and_the_edit_for_the_next_call() {
    let world = forwarding();
    instructor_activity(&world);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
    world
        .rig
        .worker
        .on_send(Err(crate::sessions::factory::SendRefused::Failed {
            reason: "timed out".into(),
            prompts: None,
        }));
    assert!(forward(&world.ctx(), &world.run).is_err());
    assert_eq!(forwarded_ids(&world), ["101"]);
    assert!(world.steps_of("body-edit-forwarded").is_empty());
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(0, true));
    assert_eq!(
        world.sends(),
        vec![
            comment_send("tom", "one"),
            body_send("tom", "new"),
            body_send("tom", "new"),
        ]
    );
    assert_eq!(world.steps_of("body-edit-forwarded").len(), 1);
}

#[test]
fn a_thread_that_no_longer_exists_skips_the_call_and_sends_nothing() {
    let mut world = forwarding();
    world.rig.view = fleet().build();
    instructor_activity(&world);
    assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
    assert!(world.sends().is_empty());
    assert!(world.comments().is_empty());
}

#[test]
fn a_session_at_work_holds_what_is_to_be_sent_back_and_writes_nothing() {
    let mut world = forwarding();
    world.rig.view = building_view(SessionState::Working, Some((1, 1)));
    instructor_activity(&world);
    let count = world.count();
    let step = forward_in(&world);
    assert_eq!(
        step,
        ForwardStep {
            held_back: true,
            ..outcome(0, false)
        }
    );
    assert!(world.sends().is_empty());
    assert_eq!(world.count(), count);
}

#[test]
fn a_newest_turn_that_building_has_not_read_is_read_first() {
    let mut world = forwarding();
    world.rig.view = building_view(SessionState::Idle, Some((2, 2)));
    instructor_activity(&world);
    let step = forward_in(&world);
    assert!(step.held_back);
    assert!(world.sends().is_empty());
    world.rig.step(&world.run, "turn-read 2");
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn a_session_the_fleet_shows_no_turn_for_is_waited_for() {
    let mut world = forwarding();
    world.rig.view = building_view(SessionState::Idle, None);
    instructor_activity(&world);
    assert!(forward_in(&world).held_back);
    assert!(world.sends().is_empty());
}

#[test]
fn a_session_with_a_question_waiting_is_waited_for_and_nothing_is_written() {
    let mut world = forwarding();
    world.rig.view = fleet()
        .workspace(workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()))
        .session(session_record(
            m1(),
            the_session(),
            old(),
            SessionState::Idle,
        ))
        .turn(foundry_proto::factory::SessionTurn {
            session: the_session(),
            workspace: old(),
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: true,
        })
        .build();
    instructor_activity(&world);
    let count = world.count();
    assert!(forward_in(&world).held_back);
    assert!(world.sends().is_empty());
    assert_eq!(world.count(), count);
}

#[test]
fn a_session_that_has_not_taken_its_first_message_is_waited_for() {
    let mut world = forwarding();
    world.rig.view = building_view(SessionState::Idle, Some((0, FIRST_PROMPT_COUNT)));
    instructor_activity(&world);
    assert!(forward_in(&world).held_back);
    assert!(world.sends().is_empty());
    world.rig.view = building_view(SessionState::Idle, Some((1, 1)));
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
}
