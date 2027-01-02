use foundry_proto::factory::{Provider, RunId};
use foundry_proto::record::{GatePart, GateSession, Session};

use super::*;
use crate::factory::gate;

const MODEL: &str = "gate-model";
const TASK: &str = "Judge the change.";
const PROMPTED: &str = r"
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/conv-a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/conv-a.jsonl, prompt: go}
- hook: {event: Stop, session_id: conv-a, transcript_path: /t/conv-a.jsonl, last_assistant_message: done}
- print: answered
- wait_input
";

pub(super) fn run() -> RunId {
    "original-solutions__foundry__3001__1".parse().unwrap()
}

pub(super) fn committed(worktree: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(worktree)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "gated"]);
    git(&["rev-parse", "HEAD"])
}

pub(super) fn named(f: &Fx, project: ProjectId, name: &str) -> WorkspaceId {
    let id = WorkspaceId::random();
    f.archive(id, project, false);
    let mut store = f.store.lock().unwrap();
    let mut record = store.workspace(id).unwrap().unwrap();
    record.body.name = name.into();
    record.version = store.own_next_version().unwrap();
    store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
    id
}

fn bodies(f: &Fx, id: SessionId) -> Session {
    let held = f.store.lock().unwrap().session(id).unwrap();
    held.unwrap().body
}

fn start(project: ProjectId, run: Option<RunId>) -> GateStart {
    GateStart {
        project,
        model: MODEL.into(),
        effort: REVIEW_EFFORT.into(),
        run,
    }
}

fn seat(project: ProjectId, repo: Option<String>) -> CouncilStart {
    CouncilStart {
        repo,
        ..CouncilStart::for_seats(project, &Default::default()).remove(0)
    }
}

async fn began(
    f: &Fx,
    workspace: WorkspaceId,
    project: ProjectId,
    part: GatePart,
    run: Option<RunId>,
) -> SessionId {
    let repo = run.as_ref().map(|run| run.repo().to_owned());
    let (sessions, at, first) = (&f.sessions, f.worktree.path(), Fx::message(TASK));
    let id = match part {
        GatePart::Criteria => {
            let start = start(project, run);
            sessions
                .start_gate_session(workspace, at, start, first)
                .await
        }
        GatePart::Review => {
            let start = start(project, None);
            sessions
                .start_review_session(workspace, at, start, repo, first)
                .await
        }
        _ => {
            let seat = seat(project, repo);
            assert_eq!(seat.provider, Provider::Claude);
            sessions
                .start_council_session(workspace, at, seat, first)
                .await
        }
    };
    id.unwrap()
}

const PARTS: [GatePart; 3] = [GatePart::Criteria, GatePart::Review, GatePart::Council];

#[tokio::test]
async fn each_session_of_a_runs_gate_says_which_gate_it_is_from_and_keeps_its_folder() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_input\n").await;
    let head = committed(f.worktree.path());
    let project = ProjectId::random();
    let second: RunId = "original-solutions__foundry__ISS-123__2".parse().unwrap();
    let of = |run: RunId, k: u32| PARTS.map(|part| (run.clone(), k, part));
    for (run, k, part) in of(run(), 2).into_iter().chain(of(second, 1)) {
        let workspace = named(&f, project, &gate::name(&run, k));
        let id = began(&f, workspace, project, part, Some(run.clone())).await;
        let body = bodies(&f, id);
        let said = GateSession {
            run,
            k,
            part,
            head: head.clone(),
        };
        assert_eq!(body.gate, Some(said));
        assert_eq!(body.run, None, "{part:?}");
        assert_eq!(
            body.folder.as_deref(),
            Some(&*f.worktree.path().to_string_lossy()),
            "{part:?}"
        );
    }
}

#[tokio::test]
async fn each_session_of_a_runs_gate_keeps_the_conversation_its_prompt_was_in() {
    let f = Fx::new(PROMPTED).await;
    committed(f.worktree.path());
    let project = ProjectId::random();
    let workspace = named(&f, project, &gate::name(&run(), 1));
    for part in PARTS {
        let id = began(&f, workspace, project, part, Some(run())).await;
        f.shown(id, |t| t.contains("answered")).await;
        let body = bodies(&f, id);
        assert_eq!(body.conversation.as_deref(), Some("conv-a"), "{part:?}");
        assert_eq!(
            body.transcript.as_deref(),
            Some("/t/conv-a.jsonl"),
            "{part:?}"
        );
    }
}

#[tokio::test]
async fn a_session_that_is_not_of_a_runs_gate_says_no_gate_and_keeps_no_conversation() {
    let f = Fx::new(PROMPTED).await;
    committed(f.worktree.path());
    let project = ProjectId::random();
    let gates = named(&f, project, &gate::name(&run(), 1));
    let shadow = named(&f, project, &gate::shadow_name(&run(), 1));
    let of_no_run = began(&f, gates, project, GatePart::Council, None).await;
    let of_a_shadow = began(&f, shadow, project, GatePart::Council, Some(run())).await;
    let arbiter = f
        .sessions
        .start_arbiter_session(
            named(&f, project, &gate::arbiter_name(&run(), 1)),
            f.worktree.path(),
            ArbiterStart {
                project,
                effort: REVIEW_EFFORT.into(),
            },
            Fx::message(TASK),
        )
        .await
        .unwrap();
    for id in [of_no_run, of_a_shadow, arbiter] {
        f.shown(id, |t| t.contains("answered")).await;
        let body = bodies(&f, id);
        assert_eq!(body.gate, None);
        assert_eq!((body.folder, body.conversation), (None, None));
    }
}

mod resumed_by_a_person {
    use super::super::factory_resume::resume_of;
    use super::super::review_session::{SCRIPT, after, assert_bounds};
    use super::*;

    fn of(part: GatePart) -> GateSession {
        GateSession {
            run: run(),
            k: 1,
            part,
            head: "a".repeat(40),
        }
    }

    fn resumed_as(f: &Fx, part: GatePart) -> SessionId {
        let held = f.store.lock().unwrap().sessions_of(f.me).unwrap();
        let is = |body: &Session| body.gate.as_ref().is_some_and(|gate| gate.part == part);
        held.iter().find(|held| is(&held.body)).unwrap().body.id
    }

    #[tokio::test]
    async fn each_part_keeps_its_gate_and_conversation_with_the_read_tools_alone() {
        let f = Fx::new(SCRIPT).await;
        let project = ProjectId::random();
        let workspace = named(&f, project, &gate::resumed_name(&run(), 1));
        for part in PARTS {
            let resume = Resume {
                gate: Some(of(part)),
                ..resume_of(workspace, SessionId::random())
            };
            f.sessions
                .start_resumed(f.worktree.path(), &resume)
                .await
                .unwrap();
            let id = resumed_as(&f, part);
            let seen = f.shown(id, |t| t.contains("started")).await;
            assert_bounds(&f, id, &seen);
            assert_eq!(after(&args(&seen), "--resume"), Some("conv-a"), "{seen}");
            let body = bodies(&f, id);
            assert_eq!(body.gate, Some(of(part)));
            assert_eq!(body.conversation.as_deref(), Some("conv-a"));
            assert_eq!(body.run, None);
            let own = f.sessions.factory_sessions(project);
            assert!(!own.contains(&id), "{own:?}");
            assert!(!f.sessions.gate_session_open(workspace).await.unwrap());
        }
    }

    #[tokio::test]
    async fn one_whose_workspace_has_no_record_is_refused() {
        let f = Fx::new(SCRIPT).await;
        let resume = Resume {
            gate: Some(of(GatePart::Criteria)),
            ..resume_of(WorkspaceId::random(), SessionId::random())
        };

        let refused = f
            .sessions
            .start_resumed(f.worktree.path(), &resume)
            .await
            .unwrap_err();

        assert_eq!(
            refused.to_string(),
            "this gate session's workspace has no record, so it cannot be resumed."
        );
    }
}
