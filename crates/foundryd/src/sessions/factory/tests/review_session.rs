use foundry_proto::record::ReviewSession;

use super::factory_resume::resume_of;
use super::*;

const MODEL: &str = "review-model";
const TASK: &str = "Look for a lost bin.";
const SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_args
- hook: {event: SessionStart}
- print: started
- wait_input
";

fn of(persona: &str) -> ReviewSession {
    ReviewSession {
        pull_request: Some(7),
        round: 2,
        persona: persona.into(),
        head: "a".repeat(40),
        outcome: None,
    }
}

async fn started(f: &Fx, project: ProjectId, review: ReviewSession) -> SessionId {
    f.sessions
        .start_review_seat(
            WorkspaceId::random(),
            f.worktree.path(),
            "Review: a seat",
            GateStart {
                project,
                model: MODEL.into(),
                effort: REVIEW_EFFORT.into(),
            },
            Fx::message(TASK),
            review,
        )
        .await
        .unwrap()
}

fn records(f: &Fx) -> Vec<foundry_proto::record::Session> {
    let held = f.store.lock().unwrap().sessions_of(f.me).unwrap();
    held.into_iter().map(|record| record.body).collect()
}

fn recorded(f: &Fx, id: SessionId) -> foundry_proto::record::Session {
    records(f).into_iter().find(|body| body.id == id).unwrap()
}

fn after<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == name)?;
    args.get(at + 1).map(String::as_str)
}

fn assert_bounds(f: &Fx, id: SessionId, seen: &str) {
    let args = args(seen);
    assert_eq!(after(&args, "--tools"), Some("Read,Grep,Glob"), "{args:?}");
    assert_eq!(after(&args, "--setting-sources"), Some(""), "{args:?}");
    assert_eq!(after(&args, "--effort"), Some("high"), "{args:?}");
    assert!(
        args.iter().any(|a| a == "--dangerously-skip-permissions"),
        "{args:?}"
    );
    for absent in ["--add-dir", "--plugin-dir", "--append-system-prompt"] {
        assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
    }
    for name in ["GH_TOKEN=", "GITHUB_TOKEN=", "FOUNDRY_GIT_TOKEN="] {
        assert!(
            value(seen, name).is_none_or(|token| token.is_empty()),
            "{name} {seen}"
        );
    }
    assert!(!seen.contains(TOKEN), "{seen}");
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    let curl = f.sessions_dir().join(format!("{id}.curl"));
    assert_eq!(
        settings["hooks"]["PreToolUse"],
        claude::council_settings_json(&curl, &seat_refusals(&folder(&f.sessions_dir(), id)))["hooks"]
            ["PreToolUse"],
        "{settings}"
    );
    assert!(f.sessions.is_gate_session(id));
}

#[tokio::test]
async fn a_persona_and_the_checker_start_within_their_bounds_and_say_what_they_are_for() {
    let f = Fx::new(SCRIPT).await;
    let project = ProjectId::random();
    for persona in ["security", "checker"] {
        let id = started(&f, project, of(persona)).await;
        let seen = f.shown(id, |t| t.contains("started")).await;
        assert_bounds(&f, id, &seen);
        assert_eq!(recorded(&f, id).review, Some(of(persona)));
    }
}

#[tokio::test]
async fn a_review_session_is_resumed_within_the_same_bounds_and_still_says_what_it_is_for() {
    let f = Fx::new(SCRIPT).await;
    let workspace = WorkspaceId::random();
    f.archive(workspace, ProjectId::random(), false);
    let resume = Resume {
        review: Some(of("security")),
        ..resume_of(workspace, SessionId::random())
    };

    f.sessions
        .start_resumed(f.worktree.path(), &resume)
        .await
        .unwrap();
    let id = records(&f).pop().unwrap().id;

    let seen = f.shown(id, |t| t.contains("started")).await;
    assert_bounds(&f, id, &seen);
    assert_eq!(after(&args(&seen), "--resume"), Some("conv-a"), "{seen}");
    assert!(!seen.contains(TASK), "{seen}");
    let body = recorded(&f, id);
    assert_eq!(body.review, Some(of("security")));
    assert_eq!(body.conversation.as_deref(), Some("conv-a"));
}

#[tokio::test]
async fn a_review_session_whose_workspace_has_no_record_is_not_resumed() {
    let f = Fx::new(SCRIPT).await;
    let resume = Resume {
        review: Some(of("security")),
        ..resume_of(WorkspaceId::random(), SessionId::random())
    };

    let refused = f
        .sessions
        .start_resumed(f.worktree.path(), &resume)
        .await
        .unwrap_err();

    assert!(
        refused.to_string().contains("workspace has no record"),
        "{refused}"
    );
}
