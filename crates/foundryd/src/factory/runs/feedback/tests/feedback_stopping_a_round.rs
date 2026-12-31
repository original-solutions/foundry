use super::*;

#[test]
fn a_changed_issue_text_sends_the_run_stuck_and_nothing_is_launched() {
    let world = World::reviewed();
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
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    assert!(world.seen().feedback_sent.is_empty());
    assert_eq!(world.labels(), ["factory:stuck"]);
    assert_eq!(
        world.counted_of(Op::MarkPrDraft, Some("12")),
        1,
        "a draft again"
    );
    assert!(world.rig.finished(&world.run));
}

#[test]
fn a_cut_off_edit_history_sends_the_run_stuck_as_unverifiable() {
    let world = World::reviewed();
    let mut history = approval_history(LABELED_AT, "tom", &[]);
    history.timeline_items.total_count = 2;
    world.rig.fake.set_history(REPO, ISSUE, history);
    assert_eq!(
        world.go(),
        FeedbackStep::Stuck {
            reason: messages::CANNOT_VERIFY_DURING_BUILD.into()
        }
    );
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    assert!(world.seen().feedback_sent.is_empty());
    assert_eq!(world.labels(), ["factory:stuck"]);
    assert_eq!(world.counted_of(Op::MarkPrDraft, Some("12")), 1);
    assert_eq!(
        world.events().pop().unwrap().cause.unwrap()["reason"],
        StuckCode::EditsUnverifiable.as_str()
    );
    assert!(world.rig.finished(&world.run));
}

#[test]
fn an_edit_history_that_cannot_be_read_is_an_error_and_nothing_is_launched() {
    let world = World::reviewed();
    world.rig.fake.fail(Op::TextCheck, 1);
    let step = world.try_go();
    assert!(
        step.is_err(),
        "an unreadable answer is an error, not a stop"
    );
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_merged_pull_request_ends_the_run_and_the_feedback_is_not_sent() {
    let world = World::reviewed();
    world
        .rig
        .fake
        .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
    assert_eq!(world.go(), FeedbackStep::Ended);
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    let end = world.events().pop().unwrap();
    assert_eq!(end.event, "finished");
    assert_eq!(end.data["outcome"], "pr-open");
    assert_eq!(end.data["pr_end"], "merged");
    assert!(world.writes().is_empty());
    assert_eq!(world.labels(), ["factory:pr-open"]);
}

#[test]
fn a_closed_pull_request_ends_the_run_too() {
    let world = World::reviewed();
    world
        .rig
        .fake
        .set_pull(REPO, pull("CLOSED", false, BRANCH, "main"));
    assert_eq!(world.go(), FeedbackStep::Ended);
    assert_eq!(world.events().pop().unwrap().data["pr_end"], "closed");
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_closed_issue_is_a_persons_move_and_the_feedback_is_not_sent() {
    let world = World::reviewed();
    world.set_closed(true);
    assert_eq!(world.go(), FeedbackStep::Abandoned);
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    assert!(world.rig.finished(&world.run));
}

#[test]
fn a_branch_that_is_not_a_plain_name_is_not_passed_to_a_session() {
    for head in ["x; rm -rf ~", "-x", "has space", "ünï", "a..b", ""] {
        let world = World::reviewed();
        world
            .rig
            .fake
            .set_pull(REPO, pull("OPEN", false, head, "main"));
        assert_eq!(
            world.go(),
            FeedbackStep::Stuck {
                reason: BRANCH_REFUSED.into()
            },
            "{head:?}"
        );
        assert!(world.decisions().is_empty(), "{head:?}");
        assert_eq!(world.labels(), ["factory:stuck"], "{head:?}");
    }
}

#[test]
fn a_pull_request_branch_named_a_dot_dot_b_is_refused_before_any_workspace_is_asked_for() {
    let world = World::reviewed();
    world
        .rig
        .fake
        .set_pull(REPO, pull("OPEN", false, "a..b", "main"));
    assert_eq!(
        world.go(),
        FeedbackStep::Stuck {
            reason: BRANCH_REFUSED.into()
        }
    );
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    assert!(world.steps_of("feedback-machine").is_empty());
    assert!(world.steps_of("feedback-requested").is_empty());
    assert!(world.rig.finished(&world.run));
    let comment = world.comments().join("\n");
    assert!(comment.contains(LAUNCH_FAILED), "{comment}");
    assert!(!comment.contains("a..b"), "{comment}");
}

fn a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
    world: &World,
    reason: &str,
    said: &str,
) {
    world.rig.fake.fail(Op::CreateIssueComment, 1);
    assert!(world.try_go().is_err());
    let seen = world.seen();
    assert!(seen.stuck_stop.is_some());
    assert_eq!(seen.state, Some(State::PrOpen));
    assert!(!seen.finished);
    assert!(world.comments().is_empty());
    assert_eq!(
        world.go(),
        FeedbackStep::Stuck {
            reason: reason.into()
        }
    );
    assert!(world.rig.finished(&world.run));
    assert_eq!(world.labels(), ["factory:stuck"]);
    let comments = world.comments();
    let stuck: Vec<&String> = comments
        .iter()
        .filter(|comment| comment.contains("could not finish this issue"))
        .collect();
    assert_eq!(stuck.len(), 1, "{comments:?}");
    assert!(stuck[0].contains(said), "{comments:?}");
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.count(), count);
}

mod the_live_location {
    use super::*;

    #[test]
    fn a_pr_open_stuck_path_finished_by_the_next_pass_names_the_machine_of_the_session_it_placed() {
        let world = World::reviewed();
        world.rig.fake.set_history(
            REPO,
            ISSUE,
            approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
        );
        world.rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(world.try_go().is_err());
        assert!(matches!(world.go(), FeedbackStep::Stuck { .. }));
        let comments = world.comments();
        let stuck = comments
            .iter()
            .find(|comment| comment.contains("could not finish this issue"))
            .expect("a stuck comment");
        assert!(stuck.contains("Machine:"), "{stuck}");
    }
}

#[test]
fn a_text_stop_from_pr_open_cut_before_the_move_is_finished_by_the_next_pass() {
    let world = World::reviewed();
    world.rig.fake.set_history(
        REPO,
        ISSUE,
        approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
    );
    a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
        &world,
        messages::CHANGED_DURING_BUILD,
        messages::CHANGED_DURING_BUILD,
    );
}

#[test]
fn a_refused_branch_cut_before_the_move_is_finished_by_the_next_pass() {
    let world = World::reviewed();
    world
        .rig
        .fake
        .set_pull(REPO, pull("OPEN", false, "a..b", "main"));
    a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
        &world,
        BRANCH_REFUSED,
        LAUNCH_FAILED,
    );
    let comment = world.comments().join("\n");
    assert!(!comment.contains("a..b"), "{comment}");
}

mod a_stuck_decision_replayed {
    use super::*;

    #[test]
    fn a_text_stop_cut_short_takes_no_detail_an_earlier_step_recorded() {
        let world = World::reviewed();
        world
            .rig
            .step(&world.run, "stuck-detail an older private detail");
        world.rig.fake.set_history(
            REPO,
            ISSUE,
            approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
        );
        a_pr_open_stuck_path_cut_short_is_finished_by_the_next_pass(
            &world,
            messages::CHANGED_DURING_BUILD,
            messages::CHANGED_DURING_BUILD,
        );
        let stuck = world
            .rig
            .events(&world.run)
            .into_iter()
            .rfind(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(stuck.data["reason"], messages::CHANGED_DURING_BUILD);
    }
}

#[test]
fn a_text_stop_after_an_earlier_round_cut_before_the_move_ends_no_session() {
    let mut world = World::reviewed();
    world.round();
    passed_gate(&world.rig, &world.run);
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    world.set_feedback(vec![
        review(11, "2026-10-04T11:00:00Z"),
        pr_comment(30, "2026-10-04T14:00:00Z", "one more"),
    ]);
    world.rig.fake.set_history(
        REPO,
        ISSUE,
        approval_history(LABELED_AT, "tom", &[("2026-10-04T10:30:00Z", "eve")]),
    );
    world.wait(TEN_MINUTES);
    let calls = world.rig.worker.calls().len();
    world.rig.fake.fail(Op::CreateIssueComment, 1);
    assert!(world.try_go().is_err());
    assert_eq!(world.seen().state, Some(State::PrOpen));
    assert_eq!(
        world.go(),
        FeedbackStep::Stuck {
            reason: messages::CHANGED_DURING_BUILD.into()
        }
    );
    assert!(world.rig.finished(&world.run));
    assert_eq!(world.rig.worker.calls().len(), calls);
}
