use foundry_proto::director_thread::{
    CloseReason, DirectorAct, DirectorActionState as ActionState,
};

use super::*;

const SAID: &str = "Leave the old endpoint in place.";

fn commented(world: &World, issue: u64, seq: u64, text: &str, state: ActionState) -> String {
    world
        .rig
        .ctx()
        .director
        .keep_comment(REPO, issue, seq, text, state)
}

fn told(world: &World, seq: u64, text: &str) -> String {
    commented(world, ISSUE, seq, text, ActionState::Done)
}

fn quiet() -> World {
    let world = forwarding();
    script(&world, vec![], None);
    world
}

fn bodies(world: &World) -> Vec<String> {
    world
        .sends()
        .into_iter()
        .map(|call| match call {
            Call::Send { message, .. } => message.body.unwrap(),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn reaches_a_live_build_once() {
    let world = quiet();
    let id = told(&world, 1, SAID);
    allow(&world, 2);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forward_in(&world), outcome(0, false));
    let bodies = bodies(&world);
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains(SAID));
    assert_eq!(forwarded_ids(&world), [id]);
}

#[test]
fn says_whose_words_they_are_and_that_the_body_and_an_instructor_win() {
    let world = quiet();
    told(&world, 1, SAID);
    allow(&world, 1);
    forward_in(&world);
    let body = bodies(&world).remove(0);
    for said in [
        "the factory's Director",
        "for a person's message",
        "It never overrides the issue body or an instructor's comment",
        "FACTORY-STOP: needs-info",
    ] {
        assert!(body.contains(said), "{said}: {body}");
    }
}

#[test]
fn goes_after_the_instructors_comments_and_before_the_edit() {
    let world = forwarding();
    instructor_activity(&world);
    told(&world, 1, SAID);
    allow(&world, 3);
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forward_in(&world), outcome(1, false));
    assert_eq!(forward_in(&world), outcome(0, true));
    let bodies = bodies(&world);
    assert!(bodies[0].contains("one"));
    assert!(bodies[1].contains(SAID));
    assert!(bodies[2].contains("new"));
}

#[test]
fn two_of_them_go_in_the_order_they_were_asked_for() {
    let world = quiet();
    let second = told(&world, 10, "second");
    let first = told(&world, 9, "first");
    allow(&world, 2);
    forward_in(&world);
    forward_in(&world);
    assert_eq!(forwarded_ids(&world), [first, second]);
}

#[test]
fn is_sent_while_the_issue_s_last_read_still_holds() {
    let mut world = forwarding();
    world.rig.snapshot = Some(snapshot_holding(
        &["factory:building"],
        &[LOGIN],
        "2026-10-05T10:00:00Z",
    ));
    script(&world, vec![], None);
    assert_eq!(forward_in(&world), outcome(0, false));
    let reads = activity_reads(&world).len();
    assert_eq!(forward_in(&world), outcome(0, false));
    assert_eq!(activity_reads(&world).len(), reads, "the read holds");
    told(&world, 1, SAID);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn is_sent_to_a_reported_build_whose_issue_has_not_moved() {
    let mut world = quiet();
    reported(&world);
    world.rig.snapshot = Some(snapshot_holding(
        &["factory:building"],
        &[LOGIN],
        "2026-01-01T00:00:00Z",
    ));
    told(&world, 1, SAID);
    allow(&world, 1);
    assert_eq!(forward_in(&world), outcome(1, false));
}

#[test]
fn that_was_not_posted_or_is_another_issue_s_reaches_no_session() {
    let world = quiet();
    let reason = || "The Director is paused.".to_owned();
    commented(&world, ISSUE, 1, SAID, ActionState::Asked);
    commented(
        &world,
        ISSUE,
        2,
        SAID,
        ActionState::Refused { reason: reason() },
    );
    commented(
        &world,
        ISSUE,
        3,
        SAID,
        ActionState::Unknown { reason: reason() },
    );
    commented(&world, ISSUE + 1, 4, SAID, ActionState::Done);
    let director = world.rig.ctx().director;
    director.keep_comment("rawphp/other", ISSUE, 5, SAID, ActionState::Done);
    director.keep_act(
        6,
        DirectorAct::Close {
            repo: REPO.into(),
            issue: ISSUE.into(),
            reason: CloseReason::NotNeeded,
            other: None,
            why: Some(SAID.into()),
        },
        ActionState::Done,
    );
    assert_eq!(forward_in(&world), outcome(0, false));
    assert!(world.sends().is_empty());
}

#[test]
fn on_github_with_the_marker_and_no_record_reaches_no_session() {
    let world = quiet();
    world.rig.fake.add_comment(
        REPO,
        ISSUE,
        Some("tom"),
        &format!("{SAID}\n\n<!-- foundry-director-act 1-a-0 -->"),
    );
    assert_eq!(forward_in(&world), outcome(0, false));
    assert!(world.sends().is_empty());
    assert!(forwarded_ids(&world).is_empty());

    let world = World::new();
    world.rig.fake.add_comment(
        REPO,
        ISSUE,
        Some("tom"),
        &format!("{SAID}\n\n<!-- foundry-director-act 1-a-0 -->"),
    );
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
}

#[test]
fn the_session_cannot_take_is_said_on_the_issue_and_not_tried_again() {
    let world = quiet();
    let id = told(&world, 1, SAID);
    world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
    assert_eq!(forward_in(&world), outcome(0, false));
    let said = world.comments();
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("Director"), "{said:?}");
    assert!(!said[0].contains("#issuecomment-"), "{said:?}");
    assert_eq!(
        world.steps_of("comment-dropped"),
        [format!("comment-dropped {id}")]
    );
    assert_eq!(forward_in(&world), outcome(0, false));
    assert_eq!(world.sends().len(), 1);
}

#[test]
fn starts_one_round_of_an_open_pull_request() {
    let mut world = World::new();
    let id = told(&world, 1, SAID);
    assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    let decided = world.decisions().remove(0);
    assert_eq!(decided["items"], json!([format!("issue-comment:{id}")]));
    let message = decided["message"].as_str().unwrap();
    for said in [
        SAID,
        "It never overrides the issue body or an instructor's comment",
        "FACTORY-STOP: needs-info",
    ] {
        assert!(message.contains(said), "{said}: {message}");
    }
    assert!(!message.contains("gh api repos/"), "{message}");
    world.rig.view = round_view();
}

#[test]
fn a_build_had_does_not_start_a_round_when_its_pull_request_opens() {
    let world = World::new();
    let id = told(&world, 1, SAID);
    world.rig.write(&world.run, comment_forwarded_line(&id));
    assert_eq!(world.go(), FeedbackStep::None);
    assert!(world.decisions().is_empty());
}
