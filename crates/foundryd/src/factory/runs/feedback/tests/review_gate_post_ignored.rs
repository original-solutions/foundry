use super::*;

fn at_ms(ms: u64) -> String {
    let text = crate::factory::ledger::format_ts(ms);
    format!("{}Z", &text[..19])
}

fn review_saved_step(k: u32, round: u64, comment_id: u64) -> String {
    format!(
        "review-saved {k} done {round} 5 {HEAD} 0 0 0 https://github.com/rawphp/softfac/pull/12#issuecomment-{comment_id}"
    )
}

fn ms_of_step(world: &World, prefix: &str) -> u64 {
    world
        .events()
        .into_iter()
        .rev()
        .find(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with(prefix))
        })
        .expect("matching step")
        .ms
}

fn ms_of_pr_open(world: &World) -> u64 {
    world
        .events()
        .into_iter()
        .rev()
        .find(|event| {
            event.event == "state_changed" && event.data["to"].as_str() == Some("pr-open")
        })
        .expect("pr-open state_changed")
        .ms
}

fn reviewed_pr_open_world(comment_id: u64) -> (World, u64, u64, u64) {
    let mut rig = Rig::on_fake();
    rig.view = fleet().build();
    let run = run_id(1);
    started(&rig, &run, "main");
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    rig.write(
        &run,
        Event::StepChanged {
            step: format!("gate-passed {HEAD} 1"),
        },
    );
    let world = World::of(rig, run);
    let t1 = ms_of_step(&world, "gate-passed ");
    world.pad(60);
    world
        .rig
        .step(&world.run, &review_saved_step(1, 1, comment_id));
    let t2 = ms_of_step(&world, "review-saved ");
    world.rig.step(&world.run, "review-passed 1");
    world.rig.step(&world.run, "build-session-ended");
    world.rig.step(&world.run, "build-archiving");
    world.rig.step(&world.run, "build-archived");
    world.rig.step(&world.run, "gate-results-posted");
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    let t3 = ms_of_pr_open(&world);
    world
        .rig
        .fake
        .set_labels(REPO, world.run.issue(), &["factory:pr-open"]);
    world
        .rig
        .fake
        .set_assignees(REPO, world.run.issue(), &[LOGIN]);
    world
        .rig
        .fake
        .set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
    assert!(t2 >= t1 + 60_000);
    assert!(t3 > t2);
    (world, t1, t2, t3)
}

fn review_gate_summary(id: u64, at: &str) -> Item {
    pr_comment(
        id,
        at,
        &format!(
            "{}\n**two-way** · risk **low** · score **5/5** · round 1 · done",
            crate::factory::review::POSTED_MARKER
        ),
    )
}

fn review_gate_finding_body(finding: &str) -> String {
    format!("<!-- review-gate-v2:finding {HEAD} {finding} -->\n\n**Title** · action")
}

fn review_gate_inline(id: u64, at: &str, body: &str) -> Item {
    Item {
        inline: vec![ItemInline {
            id: None,
            path: "src/a.rs".into(),
            line: Some(7),
            body: body.into(),
        }],
        ..item(
            &format!("review:{id}"),
            ItemKind::Review {
                state: "COMMENTED".into(),
            },
            at,
            "",
        )
    }
}

#[test]
fn review_gate_comment_and_inline_review_posted_after_gate_pass_do_not_start_a_round() {
    let (world, t1, t2, _) = reviewed_pr_open_world(501);
    world.set_feedback(vec![
        review_gate_summary(501, &at_ms(t2)),
        review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
    ]);
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
    let since = second_before(world.seen().pr_open_since.unwrap());
    let pr_cursor = second_before(t1);
    assert_eq!(
        world.reads(),
        vec![
            format!("feedback 12 {pr_cursor} {pr_cursor} tom"),
            format!("activity {ISSUE} {since} tom"),
        ]
    );
}

#[test]
fn review_gate_marker_comment_clock_skewed_after_pr_open_does_not_start_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![review_gate_summary(503, &at_ms(t3 + 30_000))]);
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn review_gate_saved_comment_id_clock_skewed_after_pr_open_does_not_start_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![pr_comment(
        501,
        &at_ms(t3 + 30_000),
        "summary body without marker",
    )]);
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn review_gate_finding_inline_review_clock_skewed_after_pr_open_does_not_start_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![review_gate_inline(
        504,
        &at_ms(t3 + 30_000),
        &review_gate_finding_body("f1"),
    )]);
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn human_instructor_comment_and_review_after_pr_open_still_start_a_round() {
    let (world, _, t2, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![
        review_gate_summary(501, &at_ms(t2)),
        review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
        pr_comment(601, &at_ms(t3 + 10_000), "Please also handle empty input."),
        review(602, &at_ms(t3 + 20_000)),
    ]);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
    assert_eq!(
        world.decisions()[0]["items"],
        json!(["pr-comment:601", "review:602"])
    );
}

#[test]
fn human_instructor_comment_and_review_between_gate_pass_and_pr_open_still_start_a_round() {
    let (world, t1, t2, t3) = reviewed_pr_open_world(501);
    let t_review_passed = ms_of_step(&world, "review-passed ");
    let human_comment_ms = t1 + 30_000;
    let human_review_ms = t_review_passed + 1_000;
    assert!(t1 < human_comment_ms && human_comment_ms < t2);
    assert!(t_review_passed < human_review_ms && human_review_ms < t3);
    world.set_feedback(vec![
        review_gate_summary(501, &at_ms(t2)),
        review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
        pr_comment(
            601,
            &at_ms(human_comment_ms),
            "Please also handle empty input.",
        ),
        review(602, &at_ms(human_review_ms)),
    ]);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
    assert_eq!(
        world.decisions()[0]["items"],
        json!(["pr-comment:601", "review:602"])
    );
}

#[test]
fn human_pr_comment_quoting_review_gate_marker_mid_body_still_starts_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![pr_comment(
        603,
        &at_ms(t3 + 10_000),
        &format!(
            "Please check why {} appeared here.",
            crate::factory::review::POSTED_MARKER
        ),
    )]);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["pr-comment:603"]));
}

#[test]
fn human_inline_comment_quoting_review_gate_finding_marker_mid_body_still_starts_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![review_gate_inline(
        604,
        &at_ms(t3 + 10_000),
        &format!("Do not ignore {} comments.", REVIEW_GATE_FINDING_MARKER),
    )]);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["review:604"]));
}

#[test]
fn changes_requested_review_with_blank_body_and_marker_inline_comment_still_starts_a_round() {
    let (world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![Item {
        inline: vec![ItemInline {
            id: None,
            path: "src/a.rs".into(),
            line: Some(7),
            body: review_gate_finding_body("f1"),
        }],
        ..item(
            "review:605",
            ItemKind::Review {
                state: "CHANGES_REQUESTED".into(),
            },
            &at_ms(t3 + 10_000),
            "",
        )
    }]);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["review:605"]));
}

#[test]
fn second_read_after_clean_read_does_not_pull_in_pre_pr_open_review_gate_reviews() {
    let (world, t1, t2, _) = reviewed_pr_open_world(501);
    world.set_feedback(vec![
        review_gate_summary(501, &at_ms(t2)),
        review_gate_inline(502, &at_ms(t2), &review_gate_finding_body("f1")),
    ]);
    assert_eq!(world.go(), FeedbackStep::None);
    let clean = time_of(&world, "feedback-read", " clean");
    assert!(clean.saturating_sub(CLEAN_READ_MARGIN_MS) < t2);
    world.forget_reads();
    world.wait(TEN_MINUTES);
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    let since = second_before(world.seen().pr_open_since.unwrap());
    let pr_since = second_before(t1);
    let floor = second_before(t1.max(clean.saturating_sub(CLEAN_READ_MARGIN_MS)));
    assert_eq!(
        world.reads(),
        vec![
            format!("feedback 12 {pr_since} {floor} tom"),
            format!("activity {ISSUE} {since} tom"),
        ]
    );
}

#[test]
fn review_gate_post_after_a_feedback_relaunch_does_not_retrigger_a_second_round() {
    let (mut world, _, _, t3) = reviewed_pr_open_world(501);
    world.set_feedback(vec![pr_comment(
        601,
        &at_ms(t3 + 10_000),
        "Please also handle empty input.",
    )]);
    world.round();
    world.pad(10);
    world.rig.write(
        &world.run,
        Event::GateCommand {
            attempt: 2,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    world.rig.write(
        &world.run,
        Event::StepChanged {
            step: format!("gate-passed {HEAD} 2"),
        },
    );
    world.pad(60);
    world.rig.step(&world.run, &review_saved_step(2, 2, 701));
    let t2_second = ms_of_step(&world, "review-saved ");
    world.rig.step(&world.run, "review-passed 2");
    world.rig.step(&world.run, "build-session-ended");
    world.rig.step(&world.run, "build-archiving");
    world.rig.step(&world.run, "build-archived");
    world.rig.step(&world.run, "gate-results-posted");
    world.rig.moved(&world.run, State::Building, State::PrOpen);
    world.forget_reads();
    world.set_feedback(vec![
        review_gate_summary(701, &at_ms(t2_second)),
        review_gate_inline(702, &at_ms(t2_second), &review_gate_finding_body("f2")),
    ]);
    world.wait(TEN_MINUTES);
    let decisions_before = world.decisions().len();
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(world.decisions().len(), decisions_before);
    assert_eq!(world.seen().feedback_relaunches, 1);
}
