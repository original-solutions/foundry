use super::*;

#[test]
fn the_stuck_comment_is_recorded_as_intended_before_it_is_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let steps = rig.steps(&run);
    assert!(
        steps.iter().any(|s| s.starts_with("stuck-commenting")),
        "{steps:?}"
    );
    let names = rig.names(&run);
    let intent = names.iter().rposition(|n| n == "step_changed").unwrap();
    let stuck = names.iter().position(|n| n == "stuck").unwrap();
    assert!(intent < stuck);
}

#[test]
fn a_stuck_comment_says_when_a_kept_host_workspace_is_removed_and_only_then() {
    for (claimed, worktree, says) in [
        (None, true, false),
        (Some("vims"), true, true),
        (Some("vims"), false, false),
    ] {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        if let Some(claimed) = claimed {
            at.machine = Some(claimed.into());
        }
        if !worktree {
            at.worktree = None;
        }
        let _ = go_stuck(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            StuckCode::Other("c".into()),
            stuck_stop(),
            None,
        )
        .unwrap();
        let comments = rig.sim.comments();
        let stuck = comments
            .iter()
            .find(|c| c.contains("Reason: the session said stuck"))
            .expect("a stuck comment");
        assert!(stuck.starts_with(STUCK_HEADER), "{stuck}");
        assert_eq!(
                    stuck.contains(
                        "Its Vims workspace is being stopped and is kept. It is removed when this issue leaves `factory:stuck`, or 14 days after this run stopped, whichever comes first."
                    ),
                    says,
                    "{claimed:?} {worktree}: {stuck}"
                );
    }
}

#[test]
fn a_stuck_comment_names_the_machine_the_runs_session_ran_on() {
    let mut rig = Rig::new();
    rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comments = rig.sim.comments();
    let comment = comments
        .iter()
        .find(|c| c.contains("could not finish"))
        .expect("a stuck comment");
    assert!(
        comment.contains("Reason: the session said stuck\n\nMachine: foundry-w2\n\n"),
        "{comment}"
    );
}

fn stuck_comment(rig: &Rig) -> String {
    rig.sim
        .comments()
        .into_iter()
        .find(|c| c.contains("could not finish"))
        .expect("a stuck comment")
}

#[test]
fn a_stuck_comment_of_a_machine_the_settings_do_not_name_shows_its_id() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(
        comment.contains(&format!("\n\nMachine: {}\n\n", machine())),
        "{comment}"
    );
}

#[test]
fn a_stuck_comment_of_a_run_on_a_host_names_the_host() {
    let rig = Rig::new();
    let host = run_id(2);
    rig.step(&host, &format!("approved {LABELED_AT}"));
    rig.write(
        &host,
        Event::Claimed {
            machine: "vims".into(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&host, State::Ready, State::Triage);
    rig.write(
        &host,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: None,
            branch: None,
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None::<ResumedFrom>,
            base: None,
            title: None,
        },
    );
    rig.moved(&host, State::Triage, State::Building);
    let mut at = progress(&rig, &host, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(comment.contains("\n\nMachine: vims\n\n"), "{comment}");
}

#[test]
fn a_stuck_comment_without_a_recorded_stop_names_the_machine_too() {
    let mut rig = Rig::new();
    rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    assert!(at.stop.is_none());
    let actions = [Action::PostStuckComment {
        reason: "unknown".into(),
    }];
    let cause = Cause::new(CauseStep::Start, "test");
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause,
        &ActionPayload::default(),
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(
        comment.contains("Reason: the factory stopped this run\n\nMachine: foundry-w2\n\n"),
        "{comment}"
    );
}

#[test]
fn a_stuck_comment_of_a_claim_that_moved_names_the_machine_it_moved_to() {
    let mut rig = Rig::new();
    let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
    rig.settings.machines = vec![
        named_machine(machine(), "foundry-w2"),
        named_machine(moved_to, "foundry-w7"),
    ];
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, &format!("claim-moved {moved_to}"));
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
    assert!(!comment.contains("foundry-w2"), "{comment}");
}

#[test]
fn a_run_resumed_onto_another_machine_names_it_in_the_stuck_comment_and_the_status_after() {
    let mut rig = Rig::new();
    let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
    rig.settings.machines = vec![
        named_machine(machine(), "foundry-w2"),
        named_machine(moved_to, "foundry-w7"),
    ];
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, &format!("resume-machine 1 {moved_to}"));
    rig.step(
        &run,
        "resume-workspace 1 00000000-0000-0000-0000-000000000b22",
    );
    let mut at = progress(&rig, &run, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::UpdateStatusComment],
        &cause,
        &ActionPayload::default(),
    )
    .unwrap();
    let status = rig.sim.comments().pop().unwrap();
    assert!(status.contains("- Machine: foundry-w7\n"), "{status}");
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
    let status = rig
        .sim
        .comments()
        .into_iter()
        .rfind(|c| c.contains("Factory status:"))
        .unwrap();
    assert!(status.contains("- Machine: foundry-w7\n"), "{status}");
}

#[test]
fn a_run_whose_last_round_was_feedback_on_another_machine_names_it_in_the_stuck_comment() {
    let mut rig = Rig::new();
    let moved_to = MachineId(uuid::Uuid::from_u128(0x7));
    rig.settings.machines = vec![
        named_machine(machine(), "foundry-w2"),
        named_machine(moved_to, "foundry-w7"),
    ];
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, &format!("feedback-machine 1 {moved_to}"));
    rig.step(
        &run,
        "feedback-workspace 1 00000000-0000-0000-0000-000000000b22",
    );
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comment = stuck_comment(&rig);
    assert!(comment.contains("Machine: foundry-w7\n\n"), "{comment}");
    assert!(!comment.contains("foundry-w2"), "{comment}");
}

#[test]
fn a_stuck_comment_of_a_run_that_placed_no_session_names_no_machine() {
    let mut rig = Rig::new();
    rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    let mut at = progress(&rig, &run, State::Triage);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let comments = rig.sim.comments();
    let comment = comments
        .iter()
        .find(|c| c.contains("could not finish"))
        .expect("a stuck comment");
    assert!(!comment.contains("Machine:"), "{comment}");
}

#[test]
fn the_status_comment_the_runner_updates_names_the_machine() {
    let mut rig = Rig::new();
    rig.settings.machines = vec![named_machine(machine(), "foundry-w2")];
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    let actions = [Action::UpdateStatusComment];
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &actions,
        &cause,
        &ActionPayload::default(),
    )
    .unwrap();
    assert!(
        rig.sim
            .comments()
            .iter()
            .any(|c| c.contains("- Machine: foundry-w2\n")),
        "{:?}",
        rig.sim.comments()
    );
}

#[test]
fn the_status_comment_names_a_host_as_its_kind_and_a_ledger_text_that_is_no_target_as_written() {
    for (written, shown) in [("vims", "vims"), ("not a target", "not a target")] {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        at.machine = Some(written.to_owned());
        let cause = Cause::new(CauseStep::Start, "test");
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &[Action::UpdateStatusComment],
            &cause,
            &ActionPayload::default(),
        )
        .unwrap();
        let wanted = format!("- Machine: {shown}\n");
        assert!(
            rig.sim.comments().iter().any(|c| c.contains(&wanted)),
            "{written}: {:?}",
            rig.sim.comments()
        );
    }
}

#[test]
fn a_stuck_comment_intended_and_already_the_newest_is_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "stuck-commenting");
    let said = messages::stuck(&stuck_stop().reason, None, None, None);
    rig.tracker.post_comment(REPO, ISSUE.into(), &said).unwrap();
    let before = rig.sim.comments().len();
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("Reason: the session said stuck"))
        .count();
    assert_eq!(posted, 1);
    assert!(
        rig.sim.comments().len() <= before + 1,
        "only the status comment"
    );
    assert!(rig.names(&run).contains(&"stuck".to_string()));
    assert!(rig.finished(&run));
}

#[test]
fn the_stuck_decision_step_holds_no_session_or_setup_text() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let stop = Stop {
        session_text: Some("ghp_abcdef\nghijkl".into()),
        recorded_text: Some("ghp_abcdef\nghijkl".into()),
        detail: Some("ghp_abcdef\nghijkl".into()),
        ..stuck_stop()
    };
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stop,
        None,
    )
    .unwrap();
    let steps = rig.steps(&run);
    let decision = steps
        .iter()
        .find(|s| s.starts_with("stuck-stop "))
        .unwrap_or_else(|| panic!("{steps:?}"));
    assert!(
        !decision.contains("ghp_abc") && !decision.contains("ghijkl"),
        "{decision}"
    );
}

#[test]
fn the_stuck_detail_is_a_plain_step_hidden_as_the_stuck_line_holds_it() {
    let mut rig = Rig::new();
    use crate::factory::ledger::testing::{T0, hiding, open_store, ticking};
    let (dir, store) = open_store();
    rig.ledger = Ledger::new(
        store,
        MachineId(uuid::Uuid::from_u128(0x1)),
        1,
        hiding("ghp_abcdefghijkl"),
    )
    .with_wall(ticking(T0, 1000));
    rig._dir = dir;
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let stop = Stop {
        detail: Some("the start was refused: ghp_abcdef\nghijkl".into()),
        ..stuck_stop()
    };
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stop,
        None,
    )
    .unwrap();
    let steps = rig.steps(&run);
    let detail = steps
        .iter()
        .position(|s| s.starts_with("stuck-detail "))
        .unwrap_or_else(|| panic!("{steps:?}"));
    let decision = steps
        .iter()
        .position(|s| s.starts_with("stuck-stop "))
        .unwrap();
    assert!(detail < decision, "{steps:?}");
    let stuck = rig
        .events(&run)
        .into_iter()
        .find(|e| e.event == "stuck")
        .unwrap();
    let reason = stuck.data["reason"].as_str().unwrap();
    assert_eq!(steps[detail], format!("stuck-detail {reason}"));
    assert!(
        !reason.contains("ghp_abc") && !reason.contains("ghijkl"),
        "{reason}"
    );
    assert!(reason.starts_with("the start was refused: "), "{reason}");
}

#[test]
fn an_earlier_runs_stuck_comment_is_not_taken_as_this_runs() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let said = messages::stuck(&stuck_stop().reason, None, None, None);
    rig.tracker.post_comment(REPO, ISSUE.into(), &said).unwrap();
    let id = rig
        .ctx()
        .tracker()
        .unwrap()
        .issue_comments(REPO, ISSUE.into())
        .unwrap()
        .iter()
        .map(|c| c.id)
        .max()
        .unwrap();
    rig.step(&run, &format!("stuck-commenting {id}"));
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("Reason: the session said stuck"))
        .count();
    assert_eq!(posted, 2);
}

#[test]
fn a_stuck_comment_under_a_later_comment_of_the_factory_is_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "stuck-commenting 0");
    let said = messages::stuck(&stuck_stop().reason, None, None, None);
    for body in [said.as_str(), "A comment was dropped."] {
        rig.tracker.post_comment(REPO, ISSUE.into(), body).unwrap();
    }
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("Reason: the session said stuck"))
        .count();
    assert_eq!(posted, 1);
}

mod a_decision_comment {
    use super::*;
    use crate::factory::decision::{self, Asked, Choice, ChoiceKind, Question};

    fn asked() -> Asked {
        let choice = |kind, text: &str| Choice {
            kind,
            text: text.into(),
        };
        Asked {
            k: 1,
            head: "0123456789abcdef0123456789abcdef01234567".into(),
            pr: 12,
            url: "https://github.com/o/r/pull/12".into(),
            questions: vec![Question {
                id: "F1".into(),
                text: "Should an empty name be kept?".into(),
                choices: vec![
                    choice(ChoiceKind::Settle, "Keep it empty."),
                    choice(ChoiceKind::Fix, "Refuse an empty name."),
                ],
            }],
            decided: Vec::new(),
            ..Asked::default()
        }
    }

    fn posted_after(before: impl Fn(&Rig, &RunId)) -> usize {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let kept = serde_json::to_string(&asked()).unwrap();
        rig.step(&run, &format!("director-asked {kept}"));
        rig.step(&run, "stuck-commenting 0");
        before(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        let _ = go_stuck(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            StuckCode::ArbiterUnsure,
            stuck_stop(),
            None,
        )
        .unwrap();
        let marker = decision::marker(&run);
        let comments = rig.sim.comments();
        comments.iter().filter(|c| c.contains(&marker)).count()
    }

    fn decision_of(rig: &Rig, run: &RunId) {
        let body = decision::comment(&asked(), &[]);
        rig.tracker
            .post_decision(REPO, ISSUE.into(), run, &body)
            .unwrap();
    }

    #[test]
    fn that_did_not_land_is_posted() {
        assert_eq!(posted_after(|_, _| {}), 1);
    }

    #[test]
    fn that_landed_is_not_posted_again() {
        assert_eq!(posted_after(decision_of), 1);
    }

    #[test]
    fn under_a_later_comment_of_the_factory_is_not_posted_again() {
        let posted = posted_after(|rig, run| {
            decision_of(rig, run);
            rig.tracker
                .post_comment(REPO, ISSUE.into(), "A comment was dropped.")
                .unwrap();
        });
        assert_eq!(posted, 1);
    }
}

#[test]
fn a_stuck_comment_intended_and_not_on_the_issue_is_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "stuck-commenting");
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("Reason: the session said stuck"))
        .count();
    assert_eq!(posted, 1);
}

#[test]
fn the_questions_comment_intended_and_already_the_newest_is_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "questions-commenting");
    rig.tracker
        .post_comment(REPO, ISSUE.into(), &messages::questions("which one?"))
        .unwrap();
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostQuestions {
            questions: "which one?".into(),
        }],
        &Cause::new(CauseStep::Start, "t"),
        &ActionPayload::default(),
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("which one?"))
        .count();
    assert_eq!(posted, 1);
    assert!(rig.names(&run).contains(&"questions_posted".to_string()));
}

fn ask(rig: &Rig, run: &RunId) -> Result<(), RunError> {
    let mut at = progress(rig, run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostQuestions {
            questions: "which one?".into(),
        }],
        &Cause::new(CauseStep::Start, "t"),
        &ActionPayload::default(),
    )
}

#[test]
fn a_questions_comment_under_a_later_comment_of_the_factory_is_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "questions-commenting 0");
    let questions = messages::questions("which one?");
    for body in [questions.as_str(), "A comment was dropped."] {
        rig.tracker.post_comment(REPO, ISSUE.into(), body).unwrap();
    }
    ask(&rig, &run).unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("which one?"))
        .count();
    assert_eq!(posted, 1);
    assert!(rig.names(&run).contains(&"questions_posted".to_string()));
}

#[test]
fn another_comment_of_the_factory_is_not_taken_as_the_questions_that_never_landed() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.step(&run, "questions-commenting 0");
    rig.tracker
        .post_comment(REPO, ISSUE.into(), "A comment was dropped.")
        .unwrap();
    ask(&rig, &run).unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("which one?"))
        .count();
    assert_eq!(posted, 1);
    assert!(rig.names(&run).contains(&"questions_posted".to_string()));
}

#[test]
fn an_earlier_identical_questions_comment_is_not_taken_as_this_ones() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.tracker
        .post_comment(REPO, ISSUE.into(), &messages::questions("which one?"))
        .unwrap();
    rig.sim.fail("issue comment", 1);
    assert!(ask(&rig, &run).is_err());
    ask(&rig, &run).unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("which one?"))
        .count();
    assert_eq!(posted, 2);
    assert!(rig.names(&run).contains(&"questions_posted".to_string()));
}

#[test]
fn each_stop_comment_opens_as_the_header_it_is_found_by() {
    let questions = messages::questions("which one?");
    assert!(questions.starts_with(QUESTIONS_HEADER), "{questions}");
    let stuck = messages::stuck("why", None, None, None);
    assert!(stuck.starts_with(STUCK_HEADER), "{stuck}");
}

#[test]
fn a_lookalike_by_another_login_does_not_stand_in_for_the_factorys_comment() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let questions = messages::questions("which one?");
    rig.sim.fail("issue comment", 1);
    assert!(ask(&rig, &run).is_err());
    rig.sim
        .comment_as("mallory", &as_posted(&rig.ctx(), &questions));
    ask(&rig, &run).unwrap();
    let asked = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("which one?"))
        .count();
    assert_eq!(asked, 2, "mallory's and the factory's");
    let stuck = messages::stuck(&stuck_stop().reason, None, None, None);
    rig.sim.fail("issue comment", 1);
    let mut at = progress(&rig, &run, State::Building);
    assert!(
        go_stuck(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            StuckCode::Other("c".into()),
            stuck_stop(),
            None
        )
        .is_err()
    );
    rig.sim
        .comment_as("mallory", &as_posted(&rig.ctx(), &stuck));
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let posted = rig
        .sim
        .comments()
        .iter()
        .filter(|c| c.contains("Reason: the session said stuck"))
        .count();
    assert_eq!(posted, 2, "mallory's and the factory's");
}

#[test]
fn the_stuck_and_questions_intents_record_the_newest_own_comments_id() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.tracker
        .post_comment(REPO, ISSUE.into(), "an earlier comment")
        .unwrap();
    let id = newest_own_id(&rig.ctx(), ISSUE.into()).unwrap();
    assert!(id > 0);
    ask(&rig, &run).unwrap();
    assert!(
        rig.steps(&run)
            .contains(&format!("questions-commenting {id}")),
        "{:?}",
        rig.steps(&run)
    );
    let newest = newest_own_id(&rig.ctx(), ISSUE.into()).unwrap();
    assert!(newest > id);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(
        rig.steps(&run)
            .contains(&format!("stuck-commenting {newest}")),
        "{:?}",
        rig.steps(&run)
    );
}

#[test]
fn the_questions_comment_is_recorded_as_intended_before_it_is_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[Action::PostQuestions {
            questions: "which one?".into(),
        }],
        &Cause::new(CauseStep::Start, "t"),
        &ActionPayload::default(),
    )
    .unwrap();
    assert!(
        rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("questions-commenting ")),
        "{:?}",
        rig.steps(&run)
    );
}

#[test]
fn ends_the_session_posts_the_reason_labels_releases_and_finishes() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("test-stuck".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(rig.worker.calls().len(), 1);
    assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
    assert!(rig.sim.assignees().is_empty());
    let comments = rig.sim.comments();
    assert!(comments[0].contains("Reason: the session said stuck"));
    assert!(comments[1].contains("**Factory status:** stuck"));
    let names = rig.names(&run);
    assert_eq!(
        names[names.len() - 3..],
        ["stuck", "state_changed", "finished"]
    );
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.data["outcome"], "stuck");
    assert_eq!(finished.cause.unwrap()["reason"], "test-stuck");
    assert_eq!(at.state, State::Stuck);
}

#[test]
fn a_session_that_cannot_be_ended_writes_nothing() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    let before = rig.names(&run);
    let mut at = progress(&rig, &run, State::Building);
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    );
    assert!(matches!(result, Err(RunError::Worker(_))));
    assert!(rig.sim.writes().is_empty());
    assert_eq!(rig.names(&run), before);
}

#[test]
fn a_workspace_that_cannot_be_kept_writes_nothing_and_the_next_try_keeps_it() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.worker
        .on_keep(Err(WorkerError::Failed("no room".into())));
    let before = rig.names(&run);
    let mut at = progress(&rig, &run, State::Building);
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    );
    assert!(matches!(result, Err(RunError::Worker(_))));
    assert!(rig.sim.writes().is_empty());
    assert_eq!(rig.names(&run), before);
    assert!(!rig.finished(&run));
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.finished(&run));
    assert_eq!(rig.worker.host_calls().len(), 2);
}

#[test]
fn a_lost_lease_changes_nothing() {
    let mut rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.guard = Box::new(Lost);
    let before = rig.names(&run);
    let mut at = progress(&rig, &run, State::Building);
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    );
    assert!(matches!(result, Err(RunError::LeaseLost(_))));
    assert!(rig.worker.calls().is_empty());
    assert!(rig.sim.writes().is_empty());
    assert_eq!(rig.names(&run), before);
}

#[test]
fn the_stuck_comment_the_ledger_already_records_is_not_posted_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.write(
        &run,
        Event::Stuck {
            reason: "earlier".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(
        rig.sim
            .comments()
            .iter()
            .all(|c| !c.contains("could not finish"))
    );
    assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
}

#[test]
fn a_run_going_stuck_keeps_its_build_workspace_once_its_session_is_stopped() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let workspace = workspace_id(WORKSPACE).unwrap();
    let kept = rig.worker.host_calls();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let (before, call) = kept[0];
    assert_eq!(call, HostCall::Keep { workspace });
    assert!(
        rig.worker.calls()[..before]
            .iter()
            .any(|call| matches!(call, Call::EndSessions { .. })),
        "the session is stopped before the workspace is kept"
    );
}

#[test]
fn a_run_with_no_workspace_keeps_nothing_when_it_goes_stuck() {
    let rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, "approved x");
    let mut at = progress(&rig, &run, State::Triage);
    assert_eq!(at.worktree, None);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.worker.host_calls().is_empty());
}

#[test]
fn a_run_already_stuck_is_not_kept_again() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.moved(&run, State::Building, State::Stuck);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.worker.host_calls().is_empty());
}

#[test]
fn a_run_already_stuck_only_finishes() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.moved(&run, State::Building, State::Stuck);
    let mut at = progress(&rig, &run, State::Building);
    let end = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(end, StuckEnd::Stuck);
    assert!(rig.sim.writes().is_empty());
    assert!(rig.worker.calls().is_empty());
    assert!(rig.finished(&run));
}

fn snapped_rig() -> (Rig, RunId) {
    let mut rig = Rig::new();
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    let run = run_id(1);
    building(&rig, &run);
    (rig, run)
}

fn own_merge(rig: &Rig, run: &RunId) {
    rig.write(
        run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    rig.sim.set_pull(
        12,
        SimPull {
            state: "MERGED",
            draft: false,
            head: "fac/8-1".into(),
            base: "main".into(),
            cross: false,
        },
    );
}

fn end_sessions(rig: &Rig) -> usize {
    rig.worker
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::EndSessions { .. }))
        .count()
}

#[test]
fn an_open_issue_in_the_snapshot_goes_stuck_after_one_live_read() {
    let (rig, run) = snapped_rig();
    let mut at = progress(&rig, &run, State::Building);
    let end = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(end, StuckEnd::Stuck);
    assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
    assert!(
        rig.sim
            .comments()
            .iter()
            .any(|c| c.contains("the session said stuck"))
    );
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.data["outcome"], "stuck");
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 2);
}

#[test]
fn an_issue_closed_by_the_runs_own_merge_ends_the_run_as_merged_and_writes_nothing() {
    let (rig, run) = snapped_rig();
    own_merge(&rig, &run);
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let end = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(end, StuckEnd::Ended);
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "pr-open");
    assert_eq!(finished.data["pr_end"], "merged");
    assert_eq!(end_sessions(&rig), 1);
    assert!(rig.worker.host_calls().is_empty());
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
}

#[test]
fn an_issue_closed_by_a_person_abandons_the_run_and_writes_nothing() {
    let (rig, run) = snapped_rig();
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let ran = std::cell::Cell::new(false);
    let after_stop = || {
        ran.set(true);
        Ok(())
    };
    let end = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        Some(&after_stop),
    )
    .unwrap();
    assert_eq!(end, StuckEnd::Abandoned);
    assert!(!ran.get(), "after_stop ran");
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "stuck");
    assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
    assert_eq!(end_sessions(&rig), 1);
    assert!(rig.worker.host_calls().is_empty());
}

#[test]
fn a_failed_live_read_leaves_the_run_going_stuck_as_today() {
    let (rig, run) = snapped_rig();
    rig.sim.set_closed(true);
    rig.sim.fail("issue view", 1);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
    assert!(!rig.sim.comments().is_empty());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.data["outcome"], "stuck");
    assert_ne!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
}

#[test]
fn a_closed_issue_whose_pull_request_cannot_be_read_changes_nothing_and_fails() {
    let (rig, run) = snapped_rig();
    own_merge(&rig, &run);
    rig.sim.set_closed(true);
    rig.sim.fail("pr view 12", 1);
    let mut at = progress(&rig, &run, State::Building);
    let ran = std::cell::Cell::new(false);
    let after_stop = || {
        ran.set(true);
        Ok(())
    };
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        Some(&after_stop),
    );
    assert!(result.is_err());
    assert!(!ran.get());
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    assert_eq!(end_sessions(&rig), 0);
    assert!(rig.worker.host_calls().is_empty());
    assert!(!rig.finished(&run));
}

#[test]
fn a_closed_issue_that_left_the_snapshot_is_read_once_and_abandons_the_run() {
    let mut rig = Rig::new();
    rig.snapshot = Some(snapshot_without_the_issue());
    let run = run_id(1);
    building(&rig, &run);
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "stuck");
    assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
}

#[test]
fn an_own_merge_whose_issue_left_the_snapshot_ends_the_run_as_merged_and_writes_nothing() {
    let mut rig = Rig::new();
    rig.snapshot = Some(snapshot_without_the_issue());
    let run = run_id(1);
    building(&rig, &run);
    own_merge(&rig, &run);
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "pr-open");
    assert_eq!(finished.data["pr_end"], "merged");
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
}

#[test]
fn a_stuck_run_whose_issue_left_the_snapshot_and_cannot_be_read_goes_stuck_as_today() {
    let mut rig = Rig::new();
    rig.snapshot = Some(snapshot_without_the_issue());
    let run = run_id(1);
    building(&rig, &run);
    rig.sim.set_closed(true);
    rig.sim.fail("issue view", 1);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 2);
    assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
    assert!(
        rig.sim
            .comments()
            .iter()
            .any(|c| c.contains("the session said stuck"))
    );
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.data["outcome"], "stuck");
    assert_ne!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
}

#[test]
fn a_lost_lease_at_the_read_of_the_issue_writes_nothing_whatever_the_snapshot_holds() {
    for snapshot in [
        snapshot_holding(&["factory:building"], &[LOGIN], UPDATED),
        snapshot_without_the_issue(),
    ] {
        let mut rig = Rig::new();
        rig.snapshot = Some(snapshot);
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_closed(true);
        rig.guard = Box::new(Lost);
        let before = rig.names(&run);
        let mut at = progress(&rig, &run, State::Building);
        let result = go_stuck_after(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            StuckCode::Other("c".into()),
            stuck_stop(),
            None,
            Ending::Ended { keep: None },
        );
        assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
        assert!(rig.sim.calls().is_empty(), "{:?}", rig.sim.calls());
        assert!(rig.worker.calls().is_empty());
        assert!(rig.worker.host_calls().is_empty());
        assert_eq!(rig.names(&run), before);
    }
}

#[test]
fn a_closed_issue_with_the_session_already_ended_stops_nothing_and_writes_nothing() {
    let (rig, run) = snapped_rig();
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck_after(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
        Ending::Ended {
            keep: Some(workspace_id(WORKSPACE).unwrap()),
        },
    )
    .unwrap();
    assert_eq!(end_sessions(&rig), 0);
    assert!(rig.worker.host_calls().is_empty());
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    assert!(rig.finished(&run));
}

#[test]
fn an_own_merge_with_the_session_already_ended_ends_the_run_as_merged_and_stops_nothing() {
    let (rig, run) = snapped_rig();
    own_merge(&rig, &run);
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck_after(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
        Ending::Ended {
            keep: Some(workspace_id(WORKSPACE).unwrap()),
        },
    )
    .unwrap();
    assert_eq!(end_sessions(&rig), 0);
    assert!(rig.worker.host_calls().is_empty());
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "pr-open");
    assert_eq!(finished.data["pr_end"], "merged");
}

#[test]
fn a_closed_issue_whose_session_cannot_be_stopped_writes_nothing_and_fails() {
    let (rig, run) = snapped_rig();
    rig.sim.set_closed(true);
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    let mut at = progress(&rig, &run, State::Building);
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    );
    assert!(matches!(result, Err(RunError::Worker(_))), "{result:?}");
    assert_eq!(end_sessions(&rig), 1);
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    assert!(rig.worker.host_calls().is_empty());
    assert!(!rig.finished(&run));
}

#[test]
fn an_own_merge_whose_session_cannot_be_stopped_writes_nothing_and_fails() {
    let (rig, run) = snapped_rig();
    own_merge(&rig, &run);
    rig.sim.set_closed(true);
    rig.worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    let mut at = progress(&rig, &run, State::Building);
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    );
    assert!(matches!(result, Err(RunError::Worker(_))), "{result:?}");
    assert_eq!(end_sessions(&rig), 1);
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    assert!(rig.worker.host_calls().is_empty());
    assert!(!rig.finished(&run));
}

#[test]
fn an_own_merge_after_a_recorded_gate_pass_ends_the_run_as_merged_and_writes_nothing() {
    let (rig, run) = snapped_rig();
    own_merge(&rig, &run);
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 5,
        },
    );
    rig.step(&run, &format!("gate-passed {SHA} 1"));
    assert!(rig.ctx().seen(&run).unwrap().pass.is_some());
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck_after(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
        Ending::Ended { keep: None },
    )
    .unwrap();
    assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "pr-open");
    assert_eq!(finished.data["pr_end"], "merged");
}

#[test]
fn a_pr_open_run_with_a_snapshot_goes_stuck_without_reading_its_issue() {
    let mut rig = Rig::new();
    rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[LOGIN], UPDATED));
    let run = run_id(1);
    building(&rig, &run);
    own_merge(&rig, &run);
    rig.moved(&run, State::Building, State::PrOpen);
    rig.sim.set_closed(true);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let finished = rig.events(&run).pop().unwrap();
    assert_eq!(finished.data["outcome"], "stuck");
    assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
    assert!(
        !rig.sim
            .calls()
            .iter()
            .any(|args| args.first().is_some_and(|w| w == "pr")
                && args.get(1).is_some_and(|w| w == "view")),
        "{:?}",
        rig.sim.calls()
    );
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
}

#[test]
fn without_a_snapshot_going_stuck_reads_no_issue() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    assert!(rig.sim.labels().iter().any(|l| l == "factory:stuck"));
}
#[test]
fn a_ready_pull_request_goes_back_to_draft_before_anything_is_posted() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    rig.moved(&run, State::Building, State::PrOpen);
    let mut at = progress(&rig, &run, State::Building);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    let writes = rig.sim.writes();
    assert!(writes[0].starts_with("pr ready 12"));
    assert!(writes[0].ends_with("--undo"));
    assert!(writes[1].starts_with("issue comment"));
}

#[test]
fn the_work_left_names_the_branch_and_the_base() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let stop = Stop {
        branch: Some("fac/8-1".into()),
        commits_ahead: Some(2),
        ..stuck_stop()
    };
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stop,
        None,
    )
    .unwrap();
    assert!(rig.sim.comments()[0].contains("2 commits ahead of `main`"));
    let stuck = rig
        .events(&run)
        .into_iter()
        .find(|e| e.event == "stuck")
        .unwrap();
    assert_eq!(stuck.data["branch"], "fac/8-1");
    assert_eq!(stuck.data["commits_ahead"], 2);
}

#[test]
fn what_runs_after_the_stop_runs_before_the_label_moves() {
    let rig = Rig::new();
    let run = run_id(1);
    building(&rig, &run);
    let mut at = progress(&rig, &run, State::Building);
    let failing = || Err(RunError::Invalid("after the stop".into()));
    let result = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        Some(&failing),
    );
    assert!(matches!(result, Err(RunError::Invalid(_))));
    assert_eq!(rig.worker.calls().len(), 1);
    assert!(rig.sim.writes().is_empty());
}

#[test]
fn an_unlaunched_run_in_triage_goes_stuck_with_no_session_to_end() {
    let rig = Rig::new();
    let run = run_id(1);
    rig.step(&run, "approved x");
    rig.moved(&run, State::Ready, State::Triage);
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
    let mut at = progress(&rig, &run, State::Triage);
    let _ = go_stuck(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        StuckCode::Other("c".into()),
        stuck_stop(),
        None,
    )
    .unwrap();
    assert!(rig.worker.calls().is_empty());
    assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
}
