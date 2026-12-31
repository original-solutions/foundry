use super::*;

fn world_between_report_and_pass(between: Vec<Event>) -> World {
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
    for event in between {
        rig.write(&run, event);
    }
    passed_gate(&rig, &run);
    rig.moved(&run, State::Building, State::PrOpen);
    rig.fake.set_labels(REPO, run.issue(), &["factory:pr-open"]);
    rig.fake.set_assignees(REPO, run.issue(), &[LOGIN]);
    rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, "main"));
    World::of(rig, run)
}

fn step_event(text: &str) -> Event {
    Event::StepChanged { step: text.into() }
}

fn ms_of(world: &World, name: &str) -> u64 {
    world
        .events()
        .into_iter()
        .find(|event| event.event == name || event.data["step"].as_str() == Some(name))
        .expect("such an event")
        .ms
}

fn nothing_starts(world: &World) {
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
    assert!(world.rig.worker.calls().is_empty());
}

#[test]
fn a_comment_forwarded_between_the_report_and_the_pass_is_not_read_again() {
    let world = world_between_report_and_pass(vec![Event::CommentForwarded {
        comment_id: "42".into(),
    }]);
    let forwarded = ms_of(&world, "comment_forwarded");
    assert!(world.seen().pr_open_since.unwrap() <= forwarded);
    world.set_activity(activity(vec![issue_comment(
        "42",
        "2026-10-04T11:00:00Z",
        "forwarded",
    )]));
    nothing_starts(&world);
}

#[test]
fn a_comment_reported_as_dropped_between_the_report_and_the_pass_is_not_read_again() {
    let world = world_between_report_and_pass(vec![step_event("comment-dropped 43")]);
    let dropped = ms_of(&world, "comment-dropped 43");
    assert!(world.seen().pr_open_since.unwrap() <= dropped);
    world.set_activity(activity(vec![issue_comment(
        "43",
        "2026-10-04T11:01:00Z",
        "dropped",
    )]));
    nothing_starts(&world);
}

#[test]
fn an_issue_comment_sent_as_feedback_between_the_report_and_the_pass_is_not_read_again() {
    let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
        n: 1,
        run_ordinal: Some(1),
        items: vec!["issue-comment:44".into()],
        message: "the block".into(),
    }]);
    let sent = ms_of(&world, "feedback_forwarding");
    assert!(world.seen().pr_open_since.unwrap() <= sent);
    world.set_activity(activity(vec![issue_comment(
        "44",
        "2026-10-04T11:02:00Z",
        "sent",
    )]));
    nothing_starts(&world);
}

#[test]
fn a_review_sent_as_feedback_between_the_report_and_the_pass_is_not_read_again() {
    let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
        n: 1,
        run_ordinal: Some(1),
        items: vec!["review:11".into()],
        message: "the block".into(),
    }]);
    let sent = ms_of(&world, "feedback_forwarding");
    assert!(world.seen().pr_open_since.unwrap() <= sent);
    world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
    nothing_starts(&world);
}

#[test]
fn a_forwarded_body_edit_is_never_read_by_the_pr_open_read_so_it_starts_no_round() {
    let world =
        world_between_report_and_pass(vec![step_event(&format!("body-edit-forwarded {EDITED}"))]);
    assert!(world.seen().body_edits.contains(EDITED));
    world.set_activity(Activity {
        comments: vec![],
        body_edit: Some(edit(EDITED, "tom", "new")),
        dropped: vec![],
    });
    nothing_starts(&world);
}

#[test]
fn a_dropped_body_edit_is_never_read_by_the_pr_open_read_so_it_starts_no_round() {
    let world =
        world_between_report_and_pass(vec![step_event(&format!("body-edit-dropped {EDITED}"))]);
    assert!(world.seen().body_edits.contains(EDITED));
    world.set_activity(Activity {
        comments: vec![],
        body_edit: Some(edit(EDITED, "tom", "new")),
        dropped: vec![],
    });
    nothing_starts(&world);
}

fn at_ms(ms: u64) -> String {
    let text = crate::factory::ledger::format_ts(ms);
    format!("{}Z", &text[..19])
}

fn world_with_the_review_gate_round_posted() -> (World, u64) {
    let world = world_between_report_and_pass(vec![
        step_event("padding"),
        step_event("padding"),
        step_event("padding"),
    ]);
    let report = ms_of(&world, "pr_opened");
    let pass = world.seen().pass.expect("a pass").at_ms;
    assert!(pass >= report + 3_000);
    assert_eq!(world.seen().pr_open_since, Some(report));
    (world, report + 1_000)
}

#[test]
fn a_pr_conversation_comment_made_between_the_report_and_the_pass_is_not_read() {
    let (world, made) = world_with_the_review_gate_round_posted();
    world.set_feedback(vec![pr_comment(31, &at_ms(made), "review-gate round")]);
    nothing_starts(&world);
}

#[test]
fn a_pr_review_made_between_the_report_and_the_pass_is_not_read() {
    let (world, made) = world_with_the_review_gate_round_posted();
    world.set_feedback(vec![item(
        "review:32",
        ItemKind::Review {
            state: "COMMENTED".into(),
        },
        &at_ms(made),
        "review-gate round",
    )]);
    nothing_starts(&world);
}

#[test]
fn a_forward_that_may_have_typed_between_the_report_and_the_pass_is_not_read_again() {
    let world = world_between_report_and_pass(vec![step_event("send-intent forward-comment 77 1")]);
    world.set_activity(activity(vec![issue_comment(
        "77",
        "2026-10-04T11:00:00Z",
        "forwarded",
    )]));
    nothing_starts(&world);
}

#[test]
fn a_forward_refused_on_every_try_between_the_report_and_the_pass_is_read_and_starts_a_round() {
    let world = world_between_report_and_pass(vec![
        step_event("send-intent forward-comment 78 1"),
        step_event("send-refused forward-comment 78"),
    ]);
    world.set_activity(activity(vec![issue_comment(
        "78",
        "2026-10-04T11:00:00Z",
        "not delivered",
    )]));
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    assert_eq!(world.decisions()[0]["items"], json!(["issue-comment:78"]));
}

#[test]
fn an_issue_comment_made_between_the_report_and_the_pass_still_starts_a_round() {
    let (world, made) = world_with_the_review_gate_round_posted();
    world.set_activity(activity(vec![issue_comment(
        "45",
        &at_ms(made),
        "also do this",
    )]));
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
}

#[test]
fn the_issue_is_read_from_the_report_and_the_pull_request_from_the_pass() {
    let (world, _) = world_with_the_review_gate_round_posted();
    let report = second_before(world.seen().pr_open_since.unwrap());
    let pass = second_before(world.seen().pass.unwrap().at_ms);
    assert_ne!(report, pass);
    assert_eq!(world.go(), FeedbackStep::None);
    assert_eq!(
        world.reads(),
        vec![
            format!("feedback 12 {pass} {pass} tom"),
            format!("activity {ISSUE} {report} tom"),
        ]
    );
}

mod a_round_whose_text_was_cut {
    use super::*;

    fn message(world: &World) -> String {
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        world.decisions()[0]["message"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn names_the_review_on_the_pull_request_and_its_inline_comment() {
        let world = World::new();
        world.set_feedback(vec![Item {
            body: "a".repeat(20_001),
            ..review(11, "2026-10-04T11:00:00Z")
        }]);
        let message = message(&world);
        for command in [
            format!("gh api repos/{REPO}/pulls/12/reviews/11 --jq .body"),
            format!("gh api repos/{REPO}/pulls/comments/21 --jq .body"),
        ] {
            assert!(
                message.contains(&format!("\n[Read all of this text with: {command}]\n")),
                "{command}"
            );
        }
    }

    #[test]
    fn names_the_issues_own_body() {
        let world = World::new();
        world.set_activity(Activity {
            comments: vec![],
            body_edit: Some(edit("2026-10-04T11:00:00Z", "tom", &"a".repeat(20_001))),
            dropped: vec![],
        });
        let command = format!("gh issue view {ISSUE} --repo {REPO} --json body --jq .body");
        assert!(message(&world).contains(&format!("\n[Read all of this text with: {command}]\n")));
    }
}

mod a_round_that_leaves_items_out {
    use std::collections::BTreeSet;

    use super::*;

    const MADE: u32 = 1_000;

    fn comments() -> Vec<Item> {
        (1..=u64::from(MADE))
            .map(|id| pr_comment(id, "2026-10-04T11:00:00Z", "Rename this one, please."))
            .collect()
    }

    fn named(decision: &Value, field: &str) -> Vec<String> {
        decision[field]
            .as_array()
            .into_iter()
            .flatten()
            .map(|id| id.as_str().unwrap().to_string())
            .collect()
    }

    fn shown(decision: &Value) -> usize {
        let message = decision["message"].as_str().unwrap();
        message.matches("\n\nFeedback ").count()
    }

    fn back_to_pr_open(world: &mut World) {
        world.pad(100);
        passed_gate(&world.rig, &world.run);
        world.rig.moved(&world.run, State::Building, State::PrOpen);
        world.rig.view = fleet().build();
        world.forget_reads();
    }

    fn world_with_items_left() -> World {
        let mut world = World::reviewed();
        world.set_feedback(comments());
        world.round();
        back_to_pr_open(&mut world);
        world
    }

    #[test]
    fn records_as_sent_only_the_items_its_message_shows() {
        let world = World::new();
        world.set_feedback(comments());
        let step = world.go();
        let decision = &world.decisions()[0];
        let sent = named(decision, "items");
        assert!(
            sent.len() > 1 && sent.len() < MADE as usize,
            "{}",
            sent.len()
        );
        assert_eq!(sent.len(), shown(decision));
        assert!(matches!(step, FeedbackStep::Decided { items, .. } if items == sent.len()));
        let left = named(decision, "left");
        assert_eq!(
            [sent, left].concat(),
            comments()
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn is_followed_by_rounds_that_send_the_rest_once_each() {
        let world = world_with_items_left();
        world.wait(TEN_MINUTES);
        let first = named(&world.decisions()[0], "items");
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        let last = world.decisions().pop().unwrap();
        assert_eq!(last["n"], 2);
        let second = named(&last, "items");
        assert_eq!(second.len(), shown(&last));
        let mut sent = BTreeSet::new();
        for id in first.iter().chain(&second) {
            assert!(sent.insert(id.clone()), "{id} was sent twice");
        }
        let rest = named(&last, "left");
        assert_eq!(sent.len() + rest.len(), MADE as usize);
    }

    #[test]
    fn makes_the_next_one_read_from_the_report_before_it() {
        let mut world = World::reviewed();
        let reported = second_before(world.seen().pr_open_since.unwrap());
        world.set_feedback(comments());
        world.round();
        back_to_pr_open(&mut world);
        world.wait(TEN_MINUTES);
        assert!(reported < second_before(world.seen().pr_open_since.unwrap()));
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        assert_eq!(world.reads(), reads(&reported, &reported));
    }

    #[test]
    fn does_not_make_the_next_one_send_what_is_never_read_as_feedback() {
        let world = world_with_items_left();
        world.wait(TEN_MINUTES);
        let gated = world.seen().pass.unwrap().at_ms;
        let mut items = comments();
        items.push(pr_comment(
            5_000,
            &at_ms(gated - 5_000),
            "review-gate round",
        ));
        items.push(pr_comment(5_001, &at_ms(gated + 5_000), "and this"));
        world.set_feedback(items);
        world.set_activity(Activity {
            comments: vec![
                issue_comment("51", &at_ms(gated - 5_000), "before the pass"),
                issue_comment("52", &at_ms(gated + 5_000), "after the pass"),
            ],
            body_edit: None,
            dropped: vec![],
        });
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        let last = world.decisions().pop().unwrap();
        let named = [named(&last, "items"), named(&last, "left")].concat();
        assert!(!named.contains(&"pr-comment:5000".to_string()));
        assert!(named.contains(&"pr-comment:5001".to_string()));
        assert!(!named.contains(&"issue-comment:51".to_string()));
        assert!(named.contains(&"issue-comment:52".to_string()));
    }

    #[test]
    fn is_read_again_and_carried_by_the_round_that_resolves_conflicts() {
        let world = world_with_items_left();
        let left = named(&world.decisions()[0], "left");
        assert!(!left.is_empty());
        world.rig.step(&world.run, "resolve-conflicts-asked");
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        assert!(!world.reads().is_empty());
        let last = world.decisions().pop().unwrap();
        let sent = named(&last, "items");
        assert_eq!(sent.len(), shown(&last));
        assert_eq!(sent[0], "resolve-conflicts");
        assert!(sent.len() > 1, "{sent:?}");
        assert_eq!([&sent[1..], &named(&last, "left")].concat(), left);
    }

    fn left_before_the_next_report() -> (World, Vec<String>) {
        let mut world = World::reviewed();
        let gated = world.seen().pass.unwrap().at_ms;
        let made = |seconds: u64| at_ms(gated + seconds * 1_000);
        world.set_feedback(
            (1..=u64::from(MADE))
                .map(|id| pr_comment(id, &made(5), "Rename this one, please."))
                .collect(),
        );
        world.set_activity(Activity {
            comments: vec![
                issue_comment("41", &made(6), "and this"),
                issue_comment("42", &made(6), "and that"),
            ],
            body_edit: Some(edit(&made(7), "tom", "the new brief")),
            dropped: vec![],
        });
        world.round();
        back_to_pr_open(&mut world);
        world.wait(TEN_MINUTES);
        let seen = world.seen();
        for start in [seen.pr_open_since, seen.pr_open_reached_ms] {
            assert!(gated + 7_000 < start.unwrap() - 1_000);
        }
        let left = named(&world.decisions()[0], "left");
        let edited = format!("issue-body:{}", made(7));
        let last = ["issue-comment:41", "issue-comment:42", edited.as_str()];
        assert!(left.len() > last.len());
        assert_eq!(left[left.len() - last.len()..], last);
        (world, left)
    }

    #[test]
    fn is_followed_by_one_that_sends_what_was_left_from_before_the_new_report() {
        let (world, left) = left_before_the_next_report();
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        let last = world.decisions().pop().unwrap();
        let sent = named(&last, "items");
        assert_eq!(sent.len(), shown(&last));
        assert_eq!([sent, named(&last, "left")].concat(), left);
    }

    #[test]
    fn has_what_it_left_sent_once_by_the_run_that_resumes_it() {
        let world = World::reviewed();
        let gated = world.seen().pass.unwrap().at_ms;
        let old = at_ms(gated - 60_000);
        let edited = format!("issue-body:{old}");
        let left = ["pr-comment:2", "issue-comment:42", edited.as_str()];
        world.rig.write(
            &world.run,
            Event::FeedbackLeft {
                items: left.map(str::to_owned).to_vec(),
                since_ms: gated - 120_000,
            },
        );
        world.set_feedback(vec![
            pr_comment(1, &old, "sent by the stuck run"),
            pr_comment(2, &old, "left by it"),
        ]);
        world.set_activity(Activity {
            comments: vec![
                issue_comment("41", &old, "sent by the stuck run"),
                issue_comment("42", &old, "left by it"),
            ],
            body_edit: Some(edit(&old, "tom", "the new brief")),
            dropped: vec![],
        });
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 1, .. }));
        let from = second_before(gated - 120_000);
        assert_eq!(world.reads(), reads(&from, &from));
        let decision = &world.decisions()[0];
        assert_eq!(named(decision, "items"), left);
        assert_eq!(decision.get("left"), None);
    }

    #[test]
    fn keeps_the_pull_request_waiting_until_what_it_left_is_sent() {
        let mut world = world_with_items_left();
        assert!(waiting(&world.events()));
        world.wait(TEN_MINUTES);
        let left = named(&world.decisions()[0], "left");
        world.set_feedback(
            comments()
                .into_iter()
                .filter(|item| left.last() == Some(&item.id))
                .collect(),
        );
        assert!(matches!(world.go(), FeedbackStep::Decided { round: 2, .. }));
        assert_eq!(world.decisions().pop().unwrap().get("left"), None);
        let second = WorkspaceId(uuid::Uuid::from_u128(0xf2));
        world.rig.worker.on_create(Ok(second));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view_in(second, "fac/8-1-f2");
        world.rig.worker.on_start_session(Ok(round_session()));
        assert_eq!(
            world.go(),
            FeedbackStep::Started {
                round: 2,
                session: round_session()
            }
        );
        back_to_pr_open(&mut world);
        assert!(!waiting(&world.events()));
    }

    #[test]
    fn keeps_the_pull_request_waiting_through_a_failed_read_until_one_finds_nothing() {
        let world = world_with_items_left();
        world.set_feedback(Vec::new());
        world.wait(TEN_MINUTES);
        world.rig.fake.fail(Op::PrFeedback, 1);
        assert!(world.try_go().is_err());
        assert!(waiting(&world.events()));
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(!waiting(&world.events()));
    }

    #[test]
    fn keeps_the_pull_request_of_the_run_that_resumes_it_waiting() {
        let world = World::reviewed();
        assert!(!waiting(&world.events()));
        world.rig.write(
            &world.run,
            Event::FeedbackLeft {
                items: vec!["pr-comment:2".into()],
                since_ms: 1,
            },
        );
        assert!(waiting(&world.events()));
    }

    #[test]
    fn is_over_once_a_round_shows_all_that_was_left() {
        let world = world_with_items_left();
        world.wait(TEN_MINUTES);
        let left = named(&world.decisions()[0], "left");
        world.set_feedback(
            comments()
                .into_iter()
                .filter(|item| left.last() == Some(&item.id))
                .collect(),
        );
        assert!(matches!(
            world.go(),
            FeedbackStep::Decided {
                round: 2,
                items: 1,
                ..
            }
        ));
        assert_eq!(world.decisions().pop().unwrap().get("left"), None);
    }
}

mod a_body_edit_not_sent {
    use super::*;

    const LATER: &str = "2026-10-04T10:20:00Z";

    fn edited(at: &str, body: &str) -> Activity {
        Activity {
            comments: vec![],
            body_edit: Some(edit(at, "tom", body)),
            dropped: vec![],
        }
    }

    fn key(at: &str) -> String {
        format!("forward-body-edit body-edit-forwarded {at}")
    }

    #[test]
    fn starts_one_round_with_its_editor_and_the_new_body() {
        let world = World::new();
        world.set_activity(edited(EDITED, "the new brief"));
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        let decisions = world.decisions();
        assert!(decisions.iter().all(|decision| decision["n"] == 1));
        assert_eq!(
            decisions[0]["items"],
            json!([format!("issue-body:{EDITED}")])
        );
        let message = decisions[0]["message"].as_str().unwrap();
        for words in ["Author: tom", "Kind: edited issue body", "the new brief"] {
            assert!(message.contains(words), "{words}: {message}");
        }
    }

    #[test]
    fn is_read_with_the_comments_in_the_order_they_were_made() {
        let world = World::new();
        world.set_activity(Activity {
            comments: vec![
                issue_comment("41", "2026-10-04T10:14:00Z", "before"),
                issue_comment("42", "2026-10-04T10:16:00Z", "after"),
            ],
            ..edited(EDITED, "the new brief")
        });
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 3, .. }));
        assert_eq!(
            world.decisions()[0]["items"],
            json!([
                "issue-comment:41",
                format!("issue-body:{EDITED}"),
                "issue-comment:42"
            ])
        );
    }

    #[test]
    fn that_an_earlier_round_took_starts_no_other_and_a_later_edit_does() {
        let world = world_between_report_and_pass(vec![Event::FeedbackForwarding {
            n: 1,
            run_ordinal: Some(1),
            items: vec![format!("issue-body:{EDITED}")],
            message: "the block".into(),
        }]);
        world.set_activity(edited(EDITED, "the new brief"));
        nothing_starts(&world);

        world.set_activity(edited(LATER, "a newer brief"));
        world.wait(TEN_MINUTES);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        assert_eq!(
            world.decisions()[0]["items"],
            json!([format!("issue-body:{LATER}")])
        );
    }

    #[test]
    fn is_not_sent_again_into_the_session_of_its_round_and_a_later_edit_is() {
        let mut world = World::new();
        world.set_activity(edited(EDITED, "the new brief"));
        world.round();
        world.rig.view = session_view(SessionState::Idle, Some((1, 1)));
        world.rig.step(&world.run, "turn-read 1");
        assert_eq!(forward_in(&world), outcome(0, false));
        assert!(world.sends().is_empty());

        world.set_activity(edited(LATER, "a newer brief"));
        world.rig.worker.on_send(Ok(1));
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(world.sends().len(), 1);
    }

    #[test]
    fn whose_send_may_have_typed_starts_no_round() {
        let world = world_between_report_and_pass(vec![step_event(&format!(
            "send-intent {} 1",
            key(EDITED)
        ))]);
        world.set_activity(edited(EDITED, "the new brief"));
        nothing_starts(&world);
    }

    #[test]
    fn whose_send_was_refused_on_every_try_starts_a_round() {
        let world = world_between_report_and_pass(vec![
            step_event(&format!("send-intent {} 1", key(EDITED))),
            step_event(&format!("send-refused {}", key(EDITED))),
        ]);
        world.set_activity(edited(EDITED, "the new brief"));
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    }
}
