use foundry_proto::record::ReviewSession;
use foundry_proto::settings::CouncilLens;

use super::*;

const IDLE: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

fn of_a_review() -> ReviewSession {
    ReviewSession {
        pull_request: Some(12),
        round: 3,
        persona: "security".into(),
        head: "a".repeat(40),
        outcome: None,
    }
}

async fn review_seat(f: &Fx, workspace: WorkspaceId, project: ProjectId) -> SessionId {
    f.sessions
        .start_review_seat(
            workspace,
            f.worktree.path(),
            "PR #12 round 3: Security",
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
            },
            f.line(),
            of_a_review(),
        )
        .await
        .unwrap()
}

async fn shown(f: &Fx, id: SessionId) {
    f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
}

#[test]
fn a_review_seat_is_told_from_a_council_seat_by_its_mark() {
    let project = ProjectId::random();

    let review = GateKind::review_seat(project, of_a_review());
    let resumed = GateKind::review(project, of_a_review());
    let council = GateKind::council(Provider::Claude, project, None);

    assert_eq!(review.mark, Mark::of(project, MarkKind::ReviewSeat));
    assert_eq!(council.mark.kind, None);
    assert_eq!(resumed.mark.kind, None);
    assert!(review.args.reads_checked());
    assert_eq!(
        Mark::read(&format!("{project}\nreview-seat\n")),
        Some(review.mark)
    );
}

#[tokio::test]
async fn a_restart_ends_the_seats_of_a_built_in_review_and_leaves_a_council_seat() {
    let mut f = Fx::new(IDLE).await;
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    let council = f
        .sessions
        .start_council_session(
            workspace,
            f.worktree.path(),
            CouncilStart {
                provider: Provider::Claude,
                project,
                lens: Some(CouncilLens::Correctness),
                label: "correctness".into(),
                model: MODEL.into(),
                effort: EFFORT.into(),
                account: None,
                added: None,
            },
            f.line(),
        )
        .await
        .unwrap();
    let one = review_seat(&f, workspace, project).await;
    let two = review_seat(&f, WorkspaceId::random(), project).await;
    for id in [council, one, two] {
        shown(&f, id).await;
    }

    f.restart().await;

    for id in [one, two] {
        until("the review's seat to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;
    }
    assert!(!f.state(council).is_some_and(SessionState::is_ended));
    until("only the council seat to be left", || {
        f.sessions.factory_sessions(project) == [council]
    })
    .await;
    assert!(f.state(council).is_some_and(|state| !state.is_ended()));
}

#[tokio::test]
async fn the_seats_of_a_built_in_review_leave_the_session_limit_to_other_sessions() {
    let f = Fx::new(IDLE).await;
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    for _ in 0..2 {
        let seat = review_seat(&f, workspace, project).await;
        shown(&f, seat).await;
    }

    assert_eq!(lock(&f.store).live_session_count(f.me).unwrap(), 0);
}
