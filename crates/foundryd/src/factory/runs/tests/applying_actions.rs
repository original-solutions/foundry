use super::*;

fn cause() -> Cause {
    Cause::new(CauseStep::Start, "test")
}

#[test]
fn a_forward_without_its_payload_is_an_invalid_transition() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let actions = [Action::ForwardComment {
        comment_id: "c1".into(),
    }];
    let result = apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &ActionPayload::default(),
    );
    assert!(matches!(result, Err(RunError::Transition(_))));
    assert!(rig.worker.calls().is_empty());
}

#[test]
fn a_forward_goes_to_the_session_and_is_recorded() {
    let mut rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let message = Message {
        line: "see this".into(),
        body: None,
    };
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: message.clone(),
            step: None,
        }),
        ..ActionPayload::default()
    };
    let actions = [Action::ForwardComment {
        comment_id: "c1".into(),
    }];
    rig.view = StoreView::builder()
        .turn(foundry_proto::factory::SessionTurn {
            session: session_id(SESSION).unwrap(),
            workspace: workspace_id(WORKSPACE).unwrap(),
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .build();
    rig.worker.on_send(Ok(1));
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    assert_eq!(
        rig.worker.calls(),
        vec![Call::Send {
            session: session_id(SESSION).unwrap(),
            message,
            only_if_prompts: Some(1),
        }]
    );
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
}

#[test]
fn a_forward_wakes_the_runs_workspace_before_it_is_sent() {
    let mut rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: Message {
                line: "see this".into(),
                body: None,
            },
            step: None,
        }),
        ..ActionPayload::default()
    };
    let actions = [Action::ForwardComment {
        comment_id: "c1".into(),
    }];
    rig.view = StoreView::builder()
        .turn(foundry_proto::factory::SessionTurn {
            session: session_id(SESSION).unwrap(),
            workspace: workspace_id(WORKSPACE).unwrap(),
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .build();
    rig.worker.on_send(Ok(1));
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    assert_eq!(
        rig.worker.host_calls(),
        [(
            0,
            HostCall::Wake {
                workspace: workspace_id(WORKSPACE).unwrap()
            }
        )]
    );
    assert!(matches!(rig.worker.calls()[0], Call::Send { .. }));
}

#[test]
fn the_gate_results_are_posted_once() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let actions = [Action::PostGateResults { pr: 12 }];
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let posted: Vec<String> = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .collect();
    assert_eq!(posted.len(), 1);
    assert_eq!(
        rig.steps(&run)
            .iter()
            .filter(|s| *s == "gate-results-posted")
            .count(),
        1
    );
}

#[test]
fn the_gate_results_whose_answer_was_lost_are_not_posted_twice() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let actions = [Action::PostGateResults { pr: 12 }];
    rig.sim.lose("pr comment", 1);
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &payload
        )
        .is_err()
    );
    let steps = rig.steps(&run);
    assert!(
        steps
            .iter()
            .any(|s| s.starts_with("gate-results-commenting"))
    );
    assert!(!steps.contains(&"gate-results-posted".to_string()));
    rig.tracker
        .post_comment(REPO, 12.into(), &payload.comment.clone().unwrap())
        .unwrap();
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let posted = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .count();
    assert_eq!(posted, 1);
    assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
}

#[test]
fn gate_results_under_a_later_comment_of_the_factory_are_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "gate-results-commenting 0");
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    for body in ["gate passed", "A comment was dropped."] {
        rig.tracker.post_comment(REPO, 12.into(), body).unwrap();
    }
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostGateResults { pr: 12 }],
        &cause(),
        &payload,
    )
    .unwrap();
    let posted = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .count();
    assert_eq!(posted, 0);
    assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
}

#[test]
fn a_second_rounds_gate_results_intended_and_not_landed_are_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let actions = [Action::PostGateResults { pr: 12 }];
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let id = rig
        .ctx()
        .tracker()
        .unwrap()
        .issue_comments(REPO, 12.into())
        .unwrap()
        .iter()
        .map(|c| c.id)
        .max()
        .unwrap();
    rig.step(&run, &format!("gate-results-commenting {id}"));
    let mut at = progress(&rig, &run, State::Building);
    at.gate_results_posted = false;
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let posted = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .count();
    assert_eq!(posted, 2);
}

#[test]
fn the_gate_results_intended_and_not_on_the_pull_request_are_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "gate-results-commenting");
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostGateResults { pr: 12 }],
        &cause(),
        &payload,
    )
    .unwrap();
    let posted = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .count();
    assert_eq!(posted, 1);
    assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
}

#[test]
fn gate_results_pasted_by_another_login_are_still_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let actions = [Action::PostGateResults { pr: 12 }];
    rig.sim.fail("pr comment", 1);
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &payload
        )
        .is_err()
    );
    rig.sim
        .comment_as("mallory", &as_posted(&rig.ctx(), "gate passed"));
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let posted = rig
        .sim
        .writes()
        .into_iter()
        .filter(|w| w.starts_with("pr comment 12"))
        .count();
    assert_eq!(posted, 2, "the failed post and the one after it");
    assert!(rig.steps(&run).contains(&"gate-results-posted".to_string()));
}

#[test]
fn the_gate_results_intent_records_the_newest_own_comments_id() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.tracker
        .post_comment(REPO, 12.into(), "an earlier comment")
        .unwrap();
    let id = newest_own_id(&rig.ctx(), 12.into()).unwrap();
    assert!(id > 0);
    let payload = ActionPayload {
        comment: Some("gate passed".into()),
        ..ActionPayload::default()
    };
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostGateResults { pr: 12 }],
        &cause(),
        &payload,
    )
    .unwrap();
    assert!(
        rig.steps(&run)
            .contains(&format!("gate-results-commenting {id}"))
    );
}

#[test]
fn a_forward_repeated_after_a_lost_answer_is_not_typed_twice() {
    let mut rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let turn = |prompts| foundry_proto::factory::SessionTurn {
        session: session_id(SESSION).unwrap(),
        workspace: workspace_id(WORKSPACE).unwrap(),
        project: project_id(),
        turn: 1,
        prompts,
        question: false,
    };
    let message = Message {
        line: "see this".into(),
        body: None,
    };
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: message.clone(),
            step: None,
        }),
        ..ActionPayload::default()
    };
    let actions = [Action::ForwardComment {
        comment_id: "c1".into(),
    }];
    rig.view = StoreView::builder().turn(turn(3)).build();
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &payload
        )
        .is_err()
    );
    assert!(
        rig.steps(&run)
            .contains(&"send-intent forward-comment c1 3".to_string())
    );
    rig.view = StoreView::builder().turn(turn(4)).build();
    rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    let counts: Vec<Option<u64>> = rig
        .worker
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Send {
                only_if_prompts, ..
            } => Some(only_if_prompts),
            _ => None,
        })
        .collect();
    assert_eq!(counts, vec![Some(3), Some(3)]);
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
}

fn forward_rig(prompts: u64) -> (Rig, RunId, ActionPayload, [Action; 1]) {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: Message {
                line: "see this".into(),
                body: None,
            },
            step: None,
        }),
        ..ActionPayload::default()
    };
    let actions = [Action::ForwardComment {
        comment_id: "c1".into(),
    }];
    let mut rig = rig;
    set_prompts(&mut rig, prompts);
    (rig, run, payload, actions)
}

fn set_prompts(rig: &mut Rig, prompts: u64) {
    rig.view = StoreView::builder()
        .turn(foundry_proto::factory::SessionTurn {
            session: session_id(SESSION).unwrap(),
            workspace: workspace_id(WORKSPACE).unwrap(),
            project: project_id(),
            turn: 1,
            prompts,
            question: false,
        })
        .build();
}

fn send_counts(rig: &Rig) -> Vec<Option<u64>> {
    rig.worker
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Send {
                only_if_prompts, ..
            } => Some(only_if_prompts),
            _ => None,
        })
        .collect()
}

#[test]
fn a_send_answered_ok_with_no_delivery_line_is_not_typed_again() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    let at = progress(&rig, &run, State::Building);
    rig.worker.on_send(Ok(4));
    send_once(
        &rig.ctx(),
        &at,
        session_id(SESSION).unwrap(),
        payload.forward.clone().unwrap().message,
        "forward-comment c1",
    )
    .unwrap();
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
}

#[test]
fn a_first_send_refused_count_rose_is_not_delivered() {
    let (rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &payload
        )
        .is_err()
    );
    assert!(!rig.names(&run).contains(&"comment_forwarded".to_string()));
    assert!(
        rig.steps(&run)
            .contains(&"send-intent forward-comment c1 4".to_string())
    );
}

#[test]
fn a_send_refused_not_idle_is_sent_under_the_new_count_when_retried() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &payload
        )
        .is_err()
    );
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Ok(5));
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause(),
        &payload,
    )
    .unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
}

#[test]
fn a_gate_failure_goes_to_the_session_under_its_count_and_is_recorded_with_its_attempt() {
    let (rig, run, _, _) = forward_rig(3);
    let message = Message {
        line: "the gate failed".into(),
        body: None,
    };
    let payload = ActionPayload {
        send: Some(SendPayload {
            message: message.clone(),
            attempt: 2,
            run_ordinal: 3,
        }),
        ..ActionPayload::default()
    };
    let actions = [Action::SendGateFailure {
        output: "boom".into(),
    }];
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(
        rig.worker.calls(),
        vec![Call::Send {
            session: session_id(SESSION).unwrap(),
            message,
            only_if_prompts: Some(3),
        }]
    );
    assert!(
        rig.steps(&run)
            .contains(&"send-intent gate-failure 2 3 3".to_string())
    );
    let sent = rig
        .events(&run)
        .into_iter()
        .find(|event| event.event == "gate_sent_back")
        .unwrap();
    assert_eq!(sent.data["attempt"], 2);
    assert_eq!(sent.data["run_ordinal"], 3);
    assert_eq!(sent.cause.unwrap()["attempt"], 2);
}

#[test]
fn a_body_edit_goes_to_the_session_and_its_step_is_recorded() {
    let (rig, run, _, _) = forward_rig(3);
    let step = "body-edit-forwarded 2026-10-04T11:00:00Z";
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: Message {
                line: "the body changed".into(),
                body: None,
            },
            step: Some(Step::BodyEditForwarded {
                edited_at: "2026-10-04T11:00:00Z".into(),
            }),
        }),
        ..ActionPayload::default()
    };
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &payload, &[Action::ForwardBodyEdit]).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3)]);
    let steps = rig.steps(&run);
    let intent = steps
        .iter()
        .position(|s| s == &format!("send-intent forward-body-edit {step} 3"))
        .unwrap();
    let recorded = steps.iter().position(|s| s == step).unwrap();
    assert!(intent < recorded, "{steps:?}");
}

#[test]
fn a_send_missing_its_payload_session_or_step_is_an_invalid_transition() {
    let (rig, run, _, _) = forward_rig(3);
    let gate = [Action::SendGateFailure {
        output: "boom".into(),
    }];
    let send = ActionPayload {
        send: Some(SendPayload {
            message: Message {
                line: "the gate failed".into(),
                body: None,
            },
            attempt: 1,
            run_ordinal: 1,
        }),
        ..ActionPayload::default()
    };
    let edit = ActionPayload {
        forward: Some(ForwardPayload {
            message: Message {
                line: "the body changed".into(),
                body: None,
            },
            step: None,
        }),
        ..ActionPayload::default()
    };
    assert!(matches!(
        forward(&rig, &run, &ActionPayload::default(), &gate),
        Err(RunError::Transition(_))
    ));
    assert!(matches!(
        forward(&rig, &run, &edit, &[Action::ForwardBodyEdit]),
        Err(RunError::Transition(_))
    ));
    let mut at = progress(&rig, &run, State::Building);
    at.thread_id = None;
    assert!(matches!(
        apply_actions(&rig.ctx(), ISSUE.into(), &mut at, &gate, &cause(), &send),
        Err(RunError::Transition(_))
    ));
    assert!(rig.worker.calls().is_empty());
}

fn forward(
    rig: &Rig,
    run: &RunId,
    payload: &ActionPayload,
    actions: &[Action],
) -> Result<(), RunError> {
    let mut at = progress(rig, run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        actions,
        &cause(),
        payload,
    )
}

#[test]
fn a_refused_repeat_of_a_send_that_may_have_typed_keeps_its_count() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    rig.worker.on_send(Err(SendRefused::CountRose { now: 4 }));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(3)]);
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
}

#[test]
fn a_send_stopped_by_a_lost_lease_records_no_try() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.guard = Box::new(Lost);
    assert!(matches!(
        forward(&rig, &run, &payload, &actions),
        Err(RunError::LeaseLost(_))
    ));
    assert!(rig.worker.calls().is_empty());
    assert!(
        !rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("send-intent ")),
        "{:?}",
        rig.steps(&run)
    );
    rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Ok(4));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(4)]);
}

mod a_lease_lost_at_each_check_of_a_send {
    use super::*;

    #[test]
    fn leaves_no_try_that_asked_nothing_of_the_worker_and_the_next_try_reads_the_count_anew() {
        let mut checks = 0;
        loop {
            let (mut rig, run, payload, actions) = forward_rig(3);
            rig.guard = Box::new(HeldFor::new(checks));
            let result = forward(&rig, &run, &payload, &actions);
            if !send_counts(&rig).is_empty() {
                break;
            }
            assert!(
                matches!(result, Err(RunError::LeaseLost(_))),
                "{checks}: {result:?}"
            );
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|step| step.starts_with("send-intent ")),
                "{checks}: {:?}",
                rig.steps(&run)
            );
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            set_prompts(&mut rig, 4);
            rig.worker.on_send(Ok(4));
            forward(&rig, &run, &payload, &actions).unwrap();
            assert_eq!(send_counts(&rig), vec![Some(4)], "{checks}");
            checks += 1;
            assert!(checks < 20, "the send was never made");
        }
        assert!(checks > 0, "the lease was never lost");
    }
}

#[test]
fn a_send_whose_wake_fails_records_no_try_and_sends_nothing() {
    let (rig, run, payload, actions) = forward_rig(3);
    rig.worker
        .on_wake(Err(crate::factory::worker::WorkerError::Failed(
            "still asleep".into(),
        )));
    assert!(matches!(
        forward(&rig, &run, &payload, &actions),
        Err(RunError::Worker(_))
    ));
    assert!(rig.worker.calls().is_empty());
    assert!(
        !rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("send-intent ")),
        "{:?}",
        rig.steps(&run)
    );
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3)]);
    assert_eq!(rig.worker.host_calls().len(), 2);
}

#[test]
fn a_send_to_a_session_that_shows_no_turn_waits_for_one() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.view = StoreView::builder().build();
    assert!(matches!(
        forward(&rig, &run, &payload, &actions),
        Err(RunError::NoPromptCount { .. })
    ));
    assert!(rig.worker.calls().is_empty());
    assert!(
        !rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("send-intent ")),
        "{:?}",
        rig.steps(&run)
    );
    set_prompts(&mut rig, 5);
    rig.worker.on_send(Ok(5));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(5)]);
}

fn gate_failure() -> (ActionPayload, [Action; 1]) {
    (
        ActionPayload {
            send: Some(SendPayload {
                message: Message {
                    line: "the gate failed".into(),
                    body: None,
                },
                attempt: 1,
                run_ordinal: 1,
            }),
            ..ActionPayload::default()
        },
        [Action::SendGateFailure {
            output: "boom".into(),
        }],
    )
}

#[test]
fn a_send_waits_while_another_to_the_session_may_have_typed() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    let at = progress(&rig, &run, State::Building);
    match send_once(
        &rig.ctx(),
        &at,
        session_id(SESSION).unwrap(),
        payload.forward.clone().unwrap().message,
        "result-line-reminder 1",
    ) {
        Err(RunError::SendPending { key }) => assert_eq!(key, "forward-comment c1"),
        other => panic!("{other:?}"),
    }
    assert_eq!(send_counts(&rig), vec![Some(3)]);
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert!(rig.names(&run).contains(&"comment_forwarded".to_string()));
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Ok(4));
    let at = progress(&rig, &run, State::Building);
    send_once(
        &rig.ctx(),
        &at,
        session_id(SESSION).unwrap(),
        payload.forward.clone().unwrap().message,
        "result-line-reminder 1",
    )
    .unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(4)]);
}

#[test]
fn a_gate_failure_settles_a_forward_whose_count_did_not_rise_and_goes() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    let (gate, gate_actions) = gate_failure();
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &gate, &gate_actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(3)]);
    assert!(rig.names(&run).contains(&"gate_sent_back".to_string()));
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(!seen.sends["forward-comment c1"].pending());
    assert!(!seen.sends["forward-comment c1"].typed);
    set_prompts(&mut rig, 4);
    rig.worker.on_send(Ok(4));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(3), Some(4)]);
}

#[test]
fn a_gate_failure_settles_a_forward_whose_count_rose_as_typed_and_goes() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    set_prompts(&mut rig, 4);
    let (gate, gate_actions) = gate_failure();
    rig.worker.on_send(Ok(4));
    forward(&rig, &run, &gate, &gate_actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(seen.sends["forward-comment c1"].typed);
    assert!(seen.forwarded.contains("c1"));
    forward(&rig, &run, &payload, &actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
}

#[test]
fn a_gate_failure_records_a_body_edit_whose_count_rose_as_forwarded() {
    let (mut rig, run, payload, _) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    let at = progress(&rig, &run, State::Building);
    assert!(
        send_once(
            &rig.ctx(),
            &at,
            session_id(SESSION).unwrap(),
            payload.forward.clone().unwrap().message,
            "forward-body-edit body-edit-forwarded 2026-10-04T10:15:00Z",
        )
        .is_err()
    );
    set_prompts(&mut rig, 4);
    let (gate, gate_actions) = gate_failure();
    rig.worker.on_send(Ok(4));
    forward(&rig, &run, &gate, &gate_actions).unwrap();
    assert!(
        rig.steps(&run)
            .contains(&"body-edit-forwarded 2026-10-04T10:15:00Z".to_owned()),
        "{:?}",
        rig.steps(&run)
    );
    assert!(
        rig.ctx()
            .seen(&run)
            .unwrap()
            .body_edits
            .contains("2026-10-04T10:15:00Z")
    );
}

#[test]
fn a_gate_failure_settles_no_forward_while_the_session_shows_no_turn() {
    let (mut rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    rig.view = StoreView::builder().build();
    let (gate, gate_actions) = gate_failure();
    assert!(forward(&rig, &run, &gate, &gate_actions).is_err());
    assert_eq!(send_counts(&rig), vec![Some(3)]);
    assert!(
        !rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("send-refused ")),
        "{:?}",
        rig.steps(&run)
    );
    assert!(rig.ctx().seen(&run).unwrap().sends["forward-comment c1"].pending());
}

#[test]
fn a_gate_failure_waits_for_a_pending_send_that_is_not_a_forward() {
    let (rig, run, payload, _) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "timed out".into(),
        prompts: Some(3),
    }));
    let at = progress(&rig, &run, State::Building);
    assert!(
        send_once(
            &rig.ctx(),
            &at,
            session_id(SESSION).unwrap(),
            payload.forward.clone().unwrap().message,
            "result-line-reminder 1",
        )
        .is_err()
    );
    let (gate, gate_actions) = gate_failure();
    match forward(&rig, &run, &gate, &gate_actions) {
        Err(RunError::SendPending { key }) => assert_eq!(key, "result-line-reminder 1"),
        other => panic!("{other:?}"),
    }
    assert_eq!(send_counts(&rig), vec![Some(3)]);
    assert!(
        !rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("send-refused ")),
        "{:?}",
        rig.steps(&run)
    );
}

mod send_once_recovery {
    use super::*;

    #[test]
    fn a_pending_send_the_turn_count_shows_typed_is_settled_and_the_next_send_goes() {
        let (mut rig, run, payload, actions) = forward_rig(3);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: Some(3),
        }));
        assert!(forward(&rig, &run, &payload, &actions).is_err());
        set_prompts(&mut rig, 4);
        rig.worker.on_send(Ok(4));
        let (gate, gate_actions) = gate_failure();
        forward(&rig, &run, &gate, &gate_actions).unwrap();
        assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
        assert!(
            rig.steps(&run)
                .contains(&"send-typed forward-comment c1".to_string())
        );
        assert!(rig.names(&run).contains(&"gate_sent_back".to_string()));
    }

    #[test]
    fn a_settled_send_is_not_typed_again() {
        let (mut rig, run, payload, actions) = forward_rig(3);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: Some(3),
        }));
        assert!(forward(&rig, &run, &payload, &actions).is_err());
        set_prompts(&mut rig, 4);
        rig.worker.on_send(Ok(4));
        let (gate, gate_actions) = gate_failure();
        forward(&rig, &run, &gate, &gate_actions).unwrap();
        forward(&rig, &run, &payload, &actions).unwrap();
        assert_eq!(send_counts(&rig), vec![Some(3), Some(4)]);
    }

    #[test]
    fn a_pending_send_whose_session_shows_no_turn_still_holds_the_next_back() {
        let (mut rig, run, payload, actions) = forward_rig(3);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: Some(3),
        }));
        assert!(forward(&rig, &run, &payload, &actions).is_err());
        rig.view = StoreView::builder().online(rig.machine).build();
        let (gate, gate_actions) = gate_failure();
        assert!(matches!(
            forward(&rig, &run, &gate, &gate_actions),
            Err(RunError::SendPending { key }) if key == "forward-comment c1"
        ));
        assert!(
            !rig.steps(&run)
                .contains(&"send-typed forward-comment c1".to_string())
        );
        assert_eq!(send_counts(&rig), vec![Some(3)]);
    }

    #[test]
    fn a_pending_send_whose_count_has_not_risen_still_holds_the_next_back() {
        let (rig, run, payload, actions) = forward_rig(3);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: Some(3),
        }));
        assert!(forward(&rig, &run, &payload, &actions).is_err());
        let at = progress(&rig, &run, State::Building);
        assert!(matches!(
            send_once(
                &rig.ctx(),
                &at,
                session_id(SESSION).unwrap(),
                payload.forward.clone().unwrap().message,
                "result-line-reminder 1",
            ),
            Err(RunError::SendPending { .. })
        ));
        assert!(
            !rig.steps(&run)
                .contains(&"send-typed forward-comment c1".to_string())
        );
    }
}

#[test]
fn a_refused_send_holds_back_no_other() {
    let (rig, run, payload, actions) = forward_rig(3);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    assert!(forward(&rig, &run, &payload, &actions).is_err());
    let (gate, gate_actions) = gate_failure();
    rig.worker.on_send(Ok(3));
    forward(&rig, &run, &gate, &gate_actions).unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3), Some(3)]);
}

#[test]
fn a_send_known_typed_is_not_sent_again() {
    let (rig, run, payload, _) = forward_rig(3);
    let message = payload.forward.clone().unwrap().message;
    let at = progress(&rig, &run, State::Building);
    rig.worker.on_send(Ok(3));
    send_once(
        &rig.ctx(),
        &at,
        session_id(SESSION).unwrap(),
        message.clone(),
        "forward-comment c1",
    )
    .unwrap();
    let at = progress(&rig, &run, State::Building);
    send_once(
        &rig.ctx(),
        &at,
        session_id(SESSION).unwrap(),
        message,
        "forward-comment c1",
    )
    .unwrap();
    assert_eq!(send_counts(&rig), vec![Some(3)]);
}

#[test]
fn a_label_that_does_not_move_the_state_writes_no_state_changed() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let before = rig.names(&run).len();
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::SetLabel {
            state: State::Building,
        }],
        &cause(),
        &ActionPayload::default(),
    )
    .unwrap();
    assert_eq!(rig.names(&run).len(), before);
}

#[test]
fn an_action_the_runner_does_not_apply_is_an_invalid_transition() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let actions = [Action::PostUnapproved {
        refusal: crate::factory::lifecycle::approval::Refusal::LabelNotFound,
    }];
    assert!(matches!(
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &actions,
            &cause(),
            &ActionPayload::default()
        ),
        Err(RunError::Transition(_))
    ));
}
