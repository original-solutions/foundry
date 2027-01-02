use foundry_proto::record::{ReviewOutcome, ReviewSession};

use super::factory_resume::resume_of;
use super::*;

const MODEL: &str = "review-model";
const TASK: &str = "Look for a lost bin.";
pub(super) const SCRIPT: &str = r"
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
                run: None,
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

pub(super) fn after<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == name)?;
    args.get(at + 1).map(String::as_str)
}

pub(super) fn assert_bounds(f: &Fx, id: SessionId, seen: &str) {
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
        assert_eq!(recorded(&f, id).gate, None);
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

mod what_it_keeps {
    use super::*;

    const CLEARED: &str = r"
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/conv-a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/conv-a.jsonl, prompt: go}
- hook: {event: Stop, session_id: conv-a, transcript_path: /t/conv-a.jsonl, last_assistant_message: done}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a, transcript_path: /t/conv-a.jsonl}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/conv-b.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/conv-b.jsonl, prompt: again}
- hook: {event: Stop, session_id: conv-b, transcript_path: /t/conv-b.jsonl, last_assistant_message: done again}
- print: asked again
- sleep_ms: 600000
";

    async fn kept_after_a_clear(review: ReviewSession) -> (Option<String>, Option<String>) {
        let f = Fx::new(CLEARED).await;
        let id = started(&f, ProjectId::random(), review).await;
        f.shown(id, |t| t.contains("asked again")).await;
        until("both answers to be taken", || {
            f.turn_of(id).is_some_and(|counts| counts.turn == 2)
        })
        .await;
        let body = recorded(&f, id);
        (body.conversation, body.transcript)
    }

    #[tokio::test]
    async fn the_conversation_of_its_first_prompt_stays_after_a_clear() {
        assert_eq!(
            kept_after_a_clear(of("security")).await,
            (Some("conv-a".into()), Some("/t/conv-a.jsonl".into()))
        );
    }

    #[tokio::test]
    async fn a_review_that_names_no_pull_request_keeps_no_conversation() {
        let unnamed = ReviewSession {
            pull_request: None,
            ..of("security")
        };
        assert_eq!(kept_after_a_clear(unnamed).await, (None, None));
    }

    #[tokio::test]
    async fn an_open_session_of_a_review_that_broke_off_is_marked_incomplete_and_ended() {
        let f = Fx::new(CLEARED).await;
        let id = started(&f, ProjectId::random(), of("security")).await;
        f.shown(id, |t| t.contains("asked again")).await;
        let body = recorded(&f, id);
        assert!(!body.state.is_ended(), "{:?}", body.state);
        assert_eq!(body.review.unwrap().outcome, None);

        f.sessions.expire_settled().await;

        until("the session to end as one of an incomplete review", || {
            let body = recorded(&f, id);
            body.state.is_ended() && body.review.unwrap().outcome == Some(ReviewOutcome::Incomplete)
        })
        .await;
    }

    #[tokio::test]
    async fn a_session_that_could_not_be_closed_is_not_marked_until_a_pass_ends_it() {
        let f = Fx::new(CLEARED).await;
        let id = started(&f, ProjectId::random(), of("security")).await;
        f.shown(id, |t| t.contains("asked again")).await;
        let outcome = || recorded(&f, id).review.unwrap().outcome;
        let faults = 1000;
        f.store.lock().unwrap().fail(Op::Apply("terminal"), faults);

        f.sessions.expire_settled().await;

        let left = f.store.lock().unwrap().failing(Op::Apply("terminal"));
        assert!((1..faults).contains(&left), "{left}");
        assert_eq!(outcome(), None);

        f.store.lock().unwrap().clear_faults();
        f.sessions.expire_settled().await;

        until("the next pass to end and mark the session", || {
            recorded(&f, id).state.is_ended() && outcome() == Some(ReviewOutcome::Incomplete)
        })
        .await;
    }
}
