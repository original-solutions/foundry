use super::*;

#[test]
fn an_issue_comment_forwarded_or_reported_as_dropped_while_building_is_not_read_as_feedback() {
    let mut world = World::new();
    world.rig.write(
        &world.run,
        Event::CommentForwarded {
            comment_id: "42".into(),
        },
    );
    world.rig.step(&world.run, "comment-dropped 43");
    world.set_activity(activity(vec![
        issue_comment("42", "2026-10-04T11:00:00Z", "forwarded"),
        issue_comment("43", "2026-10-04T11:01:00Z", "dropped"),
    ]));
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
    world.set_activity(activity(vec![
        issue_comment("42", "2026-10-04T11:00:00Z", "forwarded"),
        issue_comment("43", "2026-10-04T11:01:00Z", "dropped"),
        issue_comment("44", "2026-10-04T11:02:00Z", "new"),
    ]));
    world.wait(TEN_MINUTES);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["issue-comment:44"]));
    world.rig.view = round_view();
}

#[test]
fn feedback_forwarded_into_a_paused_session_is_not_sent_again_by_a_relaunch() {
    let world = World::reviewed();
    world.rig.write(
        &world.run,
        Event::FeedbackForwarding {
            n: 1,
            run_ordinal: Some(1),
            items: vec!["review:11".into()],
            message: "the block".into(),
        },
    );
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

const REVIEW_LINE: &str = "The factory's gate session checks the acceptance criteria. The suite and the factory review run outside your session. Do not run `factory.gate`. Do not run the persona panel. Do not wait for CI or watch the pull request's checks: once you have pushed, report. The factory waits for them and sends back a failure. Never settle a finding, and never edit `.review.md` or `.dw/config.yml`. Merge the base branch only when your branch conflicts with it, when a required check failed because of a change on it, or when you need code that landed there, not each time it moves. Check for a conflict once, just before you report. After a merge, compile and run only the tests that cover the files the merge conflicted in and the files you changed. This replaces any rule in the skill to merge whenever the base moves.";

#[test]
fn a_feedback_round_carries_the_review_line_only_with_review_gate_on() {
    for on in [true, false] {
        let mut world = World::reviewed();
        world.rig.config.review_gate = on;
        world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view();
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        let Call::StartSession { first: sent, .. } = world.starts().remove(0) else {
            unreachable!()
        };
        let base = block(&[review(11, "2026-10-04T11:00:00Z")]);
        assert_eq!(sent, messages::reviewed(base, on));
        let body = sent.body.unwrap_or_default();
        assert_eq!(body.matches(REVIEW_LINE).count(), usize::from(on), "{body}");
    }
}

#[test]
fn feedback_too_long_for_one_message_keeps_the_launch_s_words_and_the_review_line() {
    for on in [true, false] {
        let mut world = World::new();
        let long = pr_comment(3, "2026-10-04T11:00:00Z", &"\u{1F600}".repeat(20_000));
        world.set_feedback(vec![long.clone()]);
        world.rig.config.review_gate = on;
        world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
        world.round();
        let Call::StartSession { first: sent, .. } = world.starts().remove(0) else {
            unreachable!()
        };
        if !on {
            assert_eq!(sent, block(std::slice::from_ref(&long)));
        }
        let body = sent.body.unwrap_or_default();
        assert!(body.len() <= messages::BODY_LIMIT, "{}", body.len());
        assert!(
            body.starts_with("The factory daemon launched this session unattended"),
            "{}",
            body.chars().take(80).collect::<String>()
        );
        assert_eq!(body.matches(REVIEW_LINE).count(), usize::from(on));
        assert!(body.contains(messages::END_WITH_DONE));
        let kept = body.matches('\u{1F600}').count();
        assert!(kept > 14_000, "{kept} kept");
        assert!(body.ends_with(&format!(
                    "\n[Read all of this text with: gh api repos/{REPO}/issues/comments/3 --jq .body]\n\n[The factory cut this feedback at {kept} characters.]"
                )));
    }
}

#[test]
fn an_instructor_review_relaunches_a_session_on_the_pr_branch_with_its_inline_comments() {
    let mut world = World::reviewed();
    world.rig.settings.machines = vec![named_machine(m1(), "foundry-w1")];
    let first = block(&[review(11, "2026-10-04T11:00:00Z")]);
    assert_eq!(
        world.go(),
        FeedbackStep::Decided {
            round: 1,
            pr: 12,
            items: 1
        }
    );
    let body = first.body.clone().unwrap();
    assert!(body.contains("Inline comment: src/a.rs:7\n"), "{body}");
    assert!(body.contains("use a better name"), "{body}");
    assert!(body.contains("git push origin HEAD:feat/pr-12"), "{body}");
    let decisions = world.decisions();
    assert_eq!(decisions[0]["n"], 1);
    assert_eq!(decisions[0]["branch"], BRANCH);
    assert_eq!(decisions[0]["items"], json!(["review:11"]));
    assert_eq!(decisions[0]["message"], body.as_str());
    let names = world.rig.names(&world.run);
    assert_eq!(
        &names[names.len() - 4..],
        [
            "feedback_relaunching",
            "step_changed",
            "state_changed",
            "feedback_relaunching"
        ],
        "the decision, the machine, the move, and the decision again"
    );
    assert_eq!(
        world.steps_of("feedback-machine"),
        [format!("feedback-machine 1 {}", m1())]
    );
    assert_eq!(world.labels(), ["factory:building"]);
    assert_eq!(world.assignees(), [LOGIN]);
    assert_eq!(world.counted_of(Op::MarkPrDraft, Some("12")), 1);
    let building: Vec<String> = world
        .writes()
        .into_iter()
        .filter(|write| write.contains("Factory status:** building"))
        .collect();
    assert_eq!(building.len(), 1, "{building:?}");
    assert!(
        building[0].contains("- Machine: foundry-w1"),
        "{building:?}"
    );
    let moved = world
        .events()
        .into_iter()
        .rev()
        .find(|event| event.event == "state_changed")
        .unwrap();
    assert_eq!(moved.data["from"], "pr-open");
    assert_eq!(moved.data["to"], "building");
    assert!(world.rig.worker.calls().is_empty(), "no workspace is live");
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    let Call::Create { target, request } = world.creates().remove(0) else {
        unreachable!()
    };
    assert_eq!(target, Target::Machine(m1()));
    assert_eq!(
        request,
        CreateWorkspace {
            project: project_id(),
            name: "fac/8-1-f1".into(),
            checkout: Checkout::Branch {
                name: BRANCH.into()
            },
            setup: Setup::Own,
            tag: FactoryTag {
                project: project_id(),
                run: world.run.to_string(),
            },
            turn_mode: Default::default(),
            login: None,
        }
    );
    assert_eq!(
        world.steps_of("feedback-"),
        [
            "feedback-read 1 0 found".to_string(),
            format!("feedback-machine 1 {}", m1()),
            "feedback-requested 1 fac/8-1-f1".to_string(),
            format!("feedback-workspace 1 {}", fresh()),
        ]
    );
    world.rig.view = round_view();
    world.rig.worker.on_start_session(Ok(round_session()));
    assert_eq!(
        world.go(),
        FeedbackStep::Started {
            round: 1,
            session: round_session()
        }
    );
    let Call::StartSession {
        workspace,
        project,
        login,
        model,
        effort,
        first: sent,
    } = world.starts().remove(0)
    else {
        unreachable!()
    };
    assert_eq!(
        (
            workspace,
            project,
            login.as_str(),
            model.as_str(),
            effort.as_str()
        ),
        (fresh(), project_id(), LOGIN, "opus", "high")
    );
    assert_eq!(sent, first);
    assert!(world.steps().contains(&"feedback-sending 1".to_string()));
    let launch = world.launches().pop().unwrap();
    assert_eq!(launch["thread_id"], round_session().to_string());
    assert_eq!(launch["worktree"], fresh().to_string());
    assert_eq!(launch["branch"], BRANCH);
    assert_eq!(launch["base"], "main");
    assert_eq!(launch["title"], "Make it faster");
    assert_eq!(
        launch["resumed_from"],
        json!({"run": world.run.to_string(), "branch": BRANCH})
    );
    let (op, status) = world.rig.fake.writes().pop().unwrap();
    assert_eq!(op, Op::EditIssueComment, "{status}");
    assert!(status.contains("Factory status:** building"), "{status}");
    assert!(status.contains("- Machine: foundry-w1"), "{status}");
    assert!(!status.contains("Session: none"), "{status}");
    let seen = world.seen();
    assert_eq!(seen.feedback_relaunches, 1);
    assert_eq!(seen.thread_id, Some(round_session().to_string()));
    assert_eq!(seen.state, Some(State::Building));
    assert_eq!(seen.resumed_from.as_deref(), Some(BRANCH));
    assert!(
        !world
            .events()
            .iter()
            .any(|e| e.event == "gate_regate" || e.event == "gate_sent_back")
    );
}

#[test]
fn a_review_a_conversation_comment_and_an_issue_comment_make_one_relaunch_in_time_order() {
    let world = World::new();
    let mut late = review(11, "2026-10-04T12:00:00Z");
    late.created_at = "2026-10-04T12:00:00Z".into();
    world.set_feedback(vec![
        late.clone(),
        pr_comment(21, "2026-10-04T11:00:00Z", "pr first"),
    ]);
    world.set_activity(activity(vec![issue_comment(
        "42",
        "2026-10-04T13:00:00Z",
        "issue last",
    )]));
    assert_eq!(
        world.go(),
        FeedbackStep::Decided {
            round: 1,
            pr: 12,
            items: 3
        }
    );
    assert_eq!(
        world.decisions()[0]["items"],
        json!(["pr-comment:21", "review:11", "issue-comment:42"])
    );
    let issue = item(
        "issue-comment:42",
        ItemKind::IssueComment,
        "2026-10-04T13:00:00Z",
        "issue last",
    );
    let want = block(&[
        pr_comment(21, "2026-10-04T11:00:00Z", "pr first"),
        late,
        issue,
    ]);
    assert_eq!(world.decisions()[0]["message"], want.body.unwrap().as_str());
}

#[test]
fn an_item_that_was_sent_is_not_sent_again_and_neither_is_an_edited_one() {
    let mut world = World::reviewed();
    world.set_activity(activity(vec![issue_comment(
        "42",
        "2026-10-04T13:00:00Z",
        "issue",
    )]));
    world.round();
    world.rig.view = fleet().build();
    passed_gate(&world.rig, &world.run);
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    let mut edited = review(11, "2026-10-04T11:00:00Z");
    edited.body = "Edited: never mind".into();
    world.set_feedback(vec![edited]);
    world.set_activity(activity(vec![issue_comment(
        "42",
        "2026-10-04T13:00:00Z",
        "edited issue comment",
    )]));
    world.wait(TEN_MINUTES);
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.starts().len(), 1);
    assert_eq!(world.count(), count + 1, "the read's own step only");
    world.set_feedback(vec![
        review(11, "2026-10-04T11:00:00Z"),
        pr_comment(30, "2026-10-04T14:00:00Z", "one more"),
    ]);
    world.wait(TEN_MINUTES);
    assert_eq!(
        world.go(),
        FeedbackStep::Decided {
            round: 2,
            pr: 12,
            items: 1
        }
    );
    let decided = world.decisions();
    assert_eq!(decided.len(), 4, "each round writes its decision twice");
    assert_eq!(decided[2]["n"], 2);
    assert_eq!(decided[2]["items"], json!(["pr-comment:30"]));
    assert_eq!(world.seen().feedback_relaunches, 2);
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    assert_eq!(
        world.steps_of("feedback-requested"),
        [
            "feedback-requested 1 fac/8-1-f1",
            "feedback-requested 2 fac/8-1-f2"
        ]
    );
}

#[test]
fn a_run_that_reached_pr_open_with_its_build_workspace_still_showing_has_it_archived_before_the_relaunch()
 {
    let mut world = World::reviewed();
    world.rig.view = fleet()
        .workspace(workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()))
        .build();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(
        world.steps_of("feedback-archiv"),
        [
            format!("feedback-archiving 1 {}", old()),
            "feedback-archive-asked 1".to_string()
        ]
    );
    assert_eq!(
        world.rig.worker.calls(),
        vec![Call::Archive { workspace: old() }]
    );
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Archive));
    assert_eq!(world.archives().len(), 2);
    assert!(world.creates().is_empty());
    world.rig.view = fleet().build();
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    assert_eq!(world.creates().len(), 1);
    assert_eq!(world.archives().len(), 2);
    world.rig.view = round_view();
}

#[test]
fn a_pass_cut_between_the_archive_and_its_record_asks_for_the_same_archive_again() {
    let showing = || {
        fleet()
            .workspace(workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()))
            .build()
    };
    let mut found = false;
    for checks in 0..40 {
        let mut world = World::reviewed();
        world.rig.view = showing();
        world.rig.guard = Box::new(HeldFor::new(checks));
        let cut = world.try_go().is_err();
        let asked = world.archives().len();
        world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        let between = !world.steps_of("feedback-archiving").is_empty()
            && world.steps_of("feedback-archive-asked").is_empty();
        if between {
            found = true;
            let label = format!("cut after {checks} checks");
            assert!(
                matches!(world.go(), FeedbackStep::Decided { .. }),
                "{label}"
            );
            assert_eq!(world.steps_of("feedback-archive-asked").len(), 1, "{label}");
            assert_eq!(
                world.go(),
                FeedbackStep::Preparing(Wait::Archive),
                "{label}"
            );
            assert!(world.creates().is_empty(), "{label}");
            world.rig.view = fleet().build();
            world.rig.worker.on_create(Ok(fresh()));
            assert_eq!(
                world.go(),
                FeedbackStep::Preparing(Wait::Workspace),
                "{label}"
            );
            assert_eq!(world.creates().len(), 1, "{label}");
            let archives = world.archives();
            assert_eq!(archives.len(), asked + 2, "{label}: {archives:?}");
            assert!(
                archives
                    .iter()
                    .all(|call| *call == Call::Archive { workspace: old() }),
                "{label}: {archives:?}"
            );
        }
        if !cut {
            break;
        }
    }
    assert!(found, "a pass was cut between the archive and its record");
}

#[test]
fn a_workspace_on_a_machine_unreachable_for_15_minutes_is_not_waited_for() {
    let mut world = World::reviewed();
    let gone = MachineId(uuid::Uuid::from_u128(0x3));
    let mut record = workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into());
    record.owner = gone;
    world.rig.view = fleet()
        .workspace(record.clone())
        .unreachable(gone, Duration::from_secs(14 * 60))
        .build();
    assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
    assert_eq!(
        world.archives().len(),
        1,
        "asked once, in the decision's pass"
    );
    world.rig.view = fleet()
        .workspace(record)
        .unreachable(gone, Duration::from_secs(14 * 60))
        .build();
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Archive));
    let mut record = workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into());
    record.owner = gone;
    world.rig.view = fleet()
        .workspace(record)
        .unreachable(gone, Duration::from_secs(15 * 60))
        .build();
    world.rig.worker.on_create(Ok(fresh()));
    assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
    assert_eq!(world.creates().len(), 1);
}

#[test]
fn a_round_with_every_run_slot_held_waits_in_pr_open_and_adds_nothing_to_worked_time() {
    let world = World::reviewed();
    world.pad(100);
    let before = world.count();
    let worked = world.seen().worked_ms;
    let mut none_free = slots(0);
    let mut reserved = Reserved::default();
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        FeedbackStep::Waiting {
            reason: NO_SLOT.into()
        }
    );
    assert_eq!(world.count(), before + 1);
    assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
    assert!(world.writes().is_empty());
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.decisions().is_empty());
    assert_eq!(world.labels(), ["factory:pr-open"]);
    world.wait(Duration::from_secs(3600));
    world.pad(100);
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        FeedbackStep::Waiting {
            reason: NO_SLOT.into()
        }
    );
    let seen = world.seen();
    assert_eq!(seen.state, Some(State::PrOpen));
    assert_eq!(seen.worked_ms, worked);
    assert_eq!(seen.working_since, None);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.labels(), ["factory:building"]);
}

#[test]
fn a_waiting_round_reads_github_once_every_feedback_seconds_and_is_still_reported_waiting() {
    let world = World::reviewed();
    let worked = world.seen().worked_ms;
    let mut none_free = slots(0);
    let mut reserved = Reserved::default();
    let waiting = FeedbackStep::Waiting {
        reason: NO_SLOT.into(),
    };
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        waiting
    );
    assert_eq!(world.reads(), first_reads(&world));
    assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
    world.forget_reads();
    let (calls, count) = (world.counted(), world.count());
    for _ in 0..9 {
        world.wait(Duration::from_secs(60));
        assert_eq!(
            world.try_pass(&mut none_free, &mut reserved).unwrap(),
            waiting
        );
    }
    assert_eq!(world.counted(), calls);
    assert!(world.reads().is_empty());
    assert_eq!(world.count(), count);
    assert!(world.writes().is_empty());
    assert!(world.rig.worker.calls().is_empty());
    world.wait(Duration::from_secs(60));
    assert_eq!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        waiting
    );
    assert_eq!(world.reads(), first_reads(&world));
    assert_eq!(
        world.steps_of("feedback-read"),
        ["feedback-read 1 0 found", "feedback-read 1 600000 found"]
    );
    let seen = world.seen();
    assert_eq!(seen.state, Some(State::PrOpen));
    assert_eq!(seen.worked_ms, worked);
    assert_eq!(seen.working_since, None);
}

#[test]
fn a_waiting_round_starts_on_the_first_pass_a_slot_is_free_before_the_next_read_is_due() {
    let world = World::reviewed();
    let mut none_free = slots(0);
    let mut reserved = Reserved::default();
    assert!(matches!(
        world.try_pass(&mut none_free, &mut reserved).unwrap(),
        FeedbackStep::Waiting { .. }
    ));
    world.forget_reads();
    world.wait(Duration::from_secs(60));
    let reads = first_reads(&world);
    let step = world.go();
    assert_eq!(
        step,
        FeedbackStep::Decided {
            round: 1,
            pr: 12,
            items: 1
        }
    );
    assert_eq!(world.reads(), reads);
    assert_eq!(world.labels(), ["factory:building"]);
}

#[test]
fn a_round_waiting_for_a_machine_reads_once_per_window_and_starts_when_one_can_take_it() {
    let mut world = World::reviewed();
    world.rig.view = fleet_with(4).build();
    let FeedbackStep::Waiting { reason } = world.go() else {
        panic!("expected a wait");
    };
    assert!(reason.starts_with("mac:"), "{reason}");
    assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
    world.forget_reads();
    let (calls, count) = (world.counted(), world.count());
    world.wait(Duration::from_secs(60));
    assert_eq!(world.go(), FeedbackStep::Waiting { reason });
    assert_eq!(world.counted(), calls);
    assert_eq!(world.count(), count);
    world.rig.view = fleet().build();
    world.wait(Duration::from_secs(60));
    let reads = first_reads(&world);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.reads(), reads);
}

#[test]
fn a_round_waits_when_placement_has_no_machine() {
    let mut world = World::reviewed();
    world.rig.view = fleet_with(4).build();
    let before = world.count();
    let step = world.go();
    let FeedbackStep::Waiting { reason } = step else {
        panic!("expected a wait, got {step:?}");
    };
    assert!(reason.starts_with("mac:"), "{reason}");
    assert_eq!(world.count(), before + 1);
    assert!(world.writes().is_empty());
    assert_eq!(world.labels(), ["factory:pr-open"]);
    world.rig.view = StoreView::builder().build();
    assert!(matches!(world.go(), FeedbackStep::Waiting { .. }));
    assert_eq!(world.count(), before + 1);
}

#[test]
fn two_runs_in_one_pass_do_not_both_take_the_last_run_slot() {
    let world = World::reviewed();
    let second = RunId::new(REPO, 9, 1).unwrap();
    pr_open_after(&world.rig, &second, &[]);
    let mut last = slots(1);
    let mut reserved = Reserved::default();
    let first = advance(
        &world.ctx(),
        &world.run,
        &shared(),
        &mut last,
        &mut reserved,
    );
    assert!(matches!(first, Ok(FeedbackStep::Decided { .. })));
    assert_eq!(last.runs_free, 0);
    let other = advance(&world.ctx(), &second, &shared(), &mut last, &mut reserved);
    assert_eq!(
        other.unwrap(),
        FeedbackStep::Waiting {
            reason: NO_SLOT.into()
        }
    );
    assert!(
        world
            .rig
            .events(&second)
            .iter()
            .all(|event| event.event != "feedback_relaunching")
    );
}

#[test]
fn two_runs_in_one_pass_do_not_both_land_on_the_machine_with_one_session_of_room() {
    let world = World::reviewed();
    let second = RunId::new(REPO, 9, 1).unwrap();
    pr_open_after(&world.rig, &second, &[]);
    let mut room = slots(2);
    let mut reserved = Reserved::default();
    let one = shared_with(1);
    let first = advance(&world.ctx(), &world.run, &one, &mut room, &mut reserved);
    assert!(matches!(first, Ok(FeedbackStep::Decided { .. })));
    let other = advance(&world.ctx(), &second, &one, &mut room, &mut reserved).unwrap();
    let FeedbackStep::Waiting { reason } = other else {
        panic!("expected a wait, got {other:?}");
    };
    assert!(reason.starts_with("mac:"), "{reason}");
    assert_eq!(room.runs_free, 1, "a round that waits takes no slot");
}

#[test]
fn an_issue_the_runner_left_in_pr_open_with_no_foundry_run_is_not_read_for_feedback() {
    let rig = Rig::on_fake();
    rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
    rig.fake
        .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
    rig.fake.set_labels(REPO, ISSUE, &["factory:pr-open"]);
    let run = run_id(1);
    let world = World::of(rig, run);
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
    assert!(world.reads().is_empty());
    assert!(world.rig.worker.calls().is_empty());
    assert!(world.events().is_empty());
    world
        .rig
        .step(&world.run, &format!("approved {LABELED_AT}"));
    world.rig.write(
        &world.run,
        Event::Claimed {
            machine: m1().to_string(),
            github_user: LOGIN.into(),
        },
    );
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
    assert_eq!(world.count(), count);
}

#[test]
fn a_run_that_is_not_waiting_in_pr_open_is_left_alone() {
    let rig = Rig::on_fake();
    let run = run_id(1);
    pr_open_after(&rig, &run, &[]);
    rig.moved(&run, State::PrOpen, State::Building);
    rig.fake
        .set_feedback(REPO, 12, vec![review(11, "2026-10-04T11:00:00Z")]);
    let building = World::of(rig, run);
    assert_eq!(building.go(), FeedbackStep::None);
    assert_eq!(building.counted(), 0);
    let finished = World::reviewed();
    finished
        .rig
        .ledger
        .finish(
            &finished.run,
            crate::factory::ledger::events::Outcome::PrOpen,
            None,
            None,
            &Cause::new(CauseStep::Gate, "seed"),
            None,
        )
        .unwrap();
    assert_eq!(finished.go(), FeedbackStep::None);
    assert_eq!(finished.counted(), 0);
    let stuck = World::reviewed();
    stuck.rig.moved(&stuck.run, State::PrOpen, State::Stuck);
    assert_eq!(stuck.go(), FeedbackStep::None);
    assert_eq!(stuck.counted(), 0);
    let stopping = World::reviewed();
    stopping.rig.write(
        &stopping.run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
    stopping
        .rig
        .moved(&stopping.run, State::PrOpen, State::Building);
    assert_eq!(stopping.go(), FeedbackStep::None);
    assert_eq!(stopping.counted(), 0);
}

#[test]
fn a_pr_open_run_with_a_stale_stop_line_has_its_feedback_read_as_the_runners_does() {
    let world = World::reviewed();
    world.rig.write(
        &world.run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
    assert!(world.seen().stop_requested);
    assert_eq!(world.seen().state, Some(State::PrOpen));
    let first = first_reads(&world);
    assert_eq!(
        world.go(),
        FeedbackStep::Decided {
            round: 1,
            pr: 12,
            items: 1
        }
    );
    assert_eq!(world.reads(), first);
    assert_eq!(world.decisions().len(), 2);
}

#[test]
fn a_project_whose_repo_is_spelled_in_another_case_still_has_its_round_decided() {
    let mut world = World::reviewed();
    world.rig.project.repo = "RawPHP/SoftFac".into();
    assert!(matches!(world.go(), FeedbackStep::Decided { round: 1, .. }));
}

#[test]
fn a_run_of_another_repo_is_left_alone_and_nothing_is_touched() {
    let world = World::reviewed();
    let other = RunId::new("acme/widgets", 8, 1).unwrap();
    pr_open_after(&world.rig, &other, &[]);
    let count = world.rig.events(&other).len();
    let step = advance(
        &world.ctx(),
        &other,
        &shared(),
        &mut slots(1),
        &mut Reserved::default(),
    );
    assert_eq!(step.unwrap(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
    assert_eq!(world.rig.events(&other).len(), count);
}

#[test]
fn a_re_gate_in_progress_is_left_to_the_gate() {
    let world = World::reviewed();
    world.rig.write(
        &world.run,
        Event::GateRegate {
            sha: HEAD.into(),
            base_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into(),
            previous_base_sha: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
            conflict: false,
        },
    );
    assert!(world.seen().regating);
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
}

#[test]
fn a_pending_re_gate_relaunch_holds_feedback_back_without_a_re_gate_on_record() {
    let world = World::reviewed();
    world.rig.write(
        &world.run,
        Event::RegateRelaunching {
            attempt: 2,
            branch: BRANCH.into(),
            message: "boom".into(),
        },
    );
    assert!(!world.seen().regating);
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
    assert_eq!(world.count(), count, "nothing is written");
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_re_gate_relaunch_whose_session_is_recorded_is_left_to_the_gate() {
    let world = World::reviewed();
    world.rig.write(
        &world.run,
        Event::RegateRelaunching {
            attempt: 2,
            branch: BRANCH.into(),
            message: "boom".into(),
        },
    );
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
    let count = world.count();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.counted(), 0);
    assert_eq!(world.count(), count);
}
