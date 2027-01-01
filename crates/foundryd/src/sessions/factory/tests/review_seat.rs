use foundry_proto::settings::CouncilLens;

use super::*;

const IDLE: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

async fn review_seat(f: &Fx, workspace: WorkspaceId, project: ProjectId) -> SessionId {
    f.sessions
        .start_seat(
            workspace,
            f.worktree.path(),
            Provider::Claude,
            "PR #12 round 3: Security",
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
            },
            f.line(),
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

    let review = GateKind::review_seat(Provider::Claude, project);
    let council = GateKind::council(Provider::Claude, project, None);

    assert_eq!(review.mark, Mark::of(project, MarkKind::ReviewSeat));
    assert_eq!(council.mark.kind, None);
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
                lens: CouncilLens::Correctness,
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
    assert_eq!(f.sessions.factory_sessions(project), [council]);
}
