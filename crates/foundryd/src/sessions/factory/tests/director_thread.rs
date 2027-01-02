use super::*;

const DIRECTOR_HOOKS: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: Notification, message: odd, transcript_path: ''}
- hook: {event: Stop, last_assistant_message: done}
- wait_input
";

pub(super) fn started(project: ProjectId) -> ArbiterStart {
    ArbiterStart {
        project,
        effort: EFFORT.into(),
    }
}

pub(super) fn gate(project: ProjectId) -> GateStart {
    GateStart {
        project,
        model: MODEL.into(),
        effort: EFFORT.into(),
        run: None,
    }
}

pub(super) fn council(project: ProjectId) -> CouncilStart {
    CouncilStart {
        provider: Provider::Claude,
        project,
        lens: Some(CouncilLens::Intent),
        label: "intent".into(),
        model: MODEL.into(),
        effort: EFFORT.into(),
        account: None,
        added: None,
        repo: None,
    }
}

async fn draft(f: &Fx, project: ProjectId) -> SessionId {
    f.sessions
        .start_director_session(
            WorkspaceId::random(),
            f.worktree.path(),
            started(project),
            f.line(),
        )
        .await
        .unwrap()
}

async fn ruling(f: &Fx, project: ProjectId) -> SessionId {
    f.sessions
        .start_arbiter_session(
            WorkspaceId::random(),
            f.worktree.path(),
            started(project),
            f.line(),
        )
        .await
        .unwrap()
}

fn written(f: &Fx, id: SessionId) -> String {
    std::fs::read_to_string(f.mark_file(id)).unwrap()
}

pub(super) fn mark(f: &Fx, id: SessionId, text: &str) {
    let folder = f.sessions_dir().join(id.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(MARK), text).unwrap();
}

fn held(f: &Fx, id: SessionId) -> Option<Mark> {
    crate::sessions::lock(&f.sessions.inner.factory)
        .marks
        .get(&id)
        .copied()
}

#[test]
fn a_mark_names_its_owner_and_kind_and_reads_back() {
    let project = ProjectId::random();
    let kinds = [
        (MarkKind::Build, "build"),
        (MarkKind::Gate, "gate"),
        (MarkKind::Review, "review"),
        (MarkKind::Draft, "draft"),
        (MarkKind::Ruling, "ruling"),
        (MarkKind::HandOff, "hand-off"),
        (MarkKind::Conversation, "conversation"),
        (MarkKind::ReleaseManager, "release-manager"),
    ];
    for (kind, word) in kinds {
        for (owner, named) in [
            (MarkOwner::Project(project), project.to_string()),
            (MarkOwner::Director, "director".to_owned()),
        ] {
            let mark = Mark {
                owner,
                kind: Some(kind),
            };
            let dir = tempfile::tempdir().unwrap();
            mark.write(dir.path()).unwrap();
            let text = std::fs::read_to_string(dir.path().join(MARK)).unwrap();
            assert_eq!(text, format!("{named}\n{word}\n"));
            assert_eq!(Mark::read(&text), Some(mark));
        }
    }
}

#[test]
fn a_mark_with_only_a_project_or_a_later_kind_reads_as_the_projects_and_junk_as_none() {
    let project = ProjectId::random();
    let plain = Some(Mark {
        owner: MarkOwner::Project(project),
        kind: None,
    });
    for rest in ["", "\n", "\n\n", "\nseance\n"] {
        assert_eq!(Mark::read(&format!("{project}{rest}")), plain, "{rest:?}");
    }
    for junk in ["", "\n", "draft", "not a project\ndraft\n"] {
        assert_eq!(Mark::read(junk), None, "{junk:?}");
    }
}

#[tokio::test]
async fn each_start_writes_the_kind_it_is_and_a_draft_and_a_ruling_differ() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let (ws, tree) = (WorkspaceId::random, f.worktree.path());
    let build = f.start_factory(ws(), project).await;
    let gated = f
        .sessions
        .start_gate_session(ws(), tree, gate(project), f.line())
        .await
        .unwrap();
    let review = f
        .sessions
        .start_review_session(ws(), tree, gate(project), None, f.line())
        .await
        .unwrap();
    let (draft, ruling) = (draft(&f, project).await, ruling(&f, project).await);
    let release = f
        .sessions
        .start_release_manager_session(
            ws(),
            tree,
            ArbiterStart {
                project,
                effort: EFFORT.into(),
            },
            f.line(),
        )
        .await
        .unwrap();

    for (id, kind, word) in [
        (build, MarkKind::Build, "build"),
        (gated, MarkKind::Gate, "gate"),
        (review, MarkKind::Review, "review"),
        (draft, MarkKind::Draft, "draft"),
        (ruling, MarkKind::Ruling, "ruling"),
        (release, MarkKind::ReleaseManager, "release-manager"),
    ] {
        let mark = Mark {
            owner: MarkOwner::Project(project),
            kind: Some(kind),
        };
        assert_eq!(written(&f, id), format!("{project}\n{word}\n"));
        assert_eq!(held(&f, id), Some(mark));
        assert_eq!(f.sessions.is_factory(id), Some(project));
    }
    assert_ne!(written(&f, draft), written(&f, ruling));
}

#[tokio::test]
async fn a_council_seats_mark_names_its_project_and_no_kind() {
    let f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();

    let seat = f
        .sessions
        .start_council_session(
            WorkspaceId::random(),
            f.worktree.path(),
            council(project),
            f.line(),
        )
        .await
        .unwrap();

    assert_eq!(written(&f, seat), project.to_string());
    assert_eq!(f.sessions.is_factory(seat), Some(project));
}

#[tokio::test]
async fn after_adopt_an_old_mark_is_its_projects_and_a_new_one_keeps_its_owner_and_kind() {
    let mut f = Fx::new("- wait_input\n").await;
    let project = ProjectId::random();
    let drafted = draft(&f, project).await;
    let old = f.start_factory(WorkspaceId::random(), project).await;
    std::fs::write(f.mark_file(old), project.to_string()).unwrap();
    let own = SessionId::random();
    mark(&f, own, "director\nconversation\n");

    f.restart().await;

    assert_eq!(
        held(&f, old),
        Some(Mark {
            owner: MarkOwner::Project(project),
            kind: None
        })
    );
    assert_eq!(f.sessions.is_factory(old), Some(project));
    assert_eq!(
        held(&f, drafted),
        Some(Mark {
            owner: MarkOwner::Project(project),
            kind: Some(MarkKind::Draft)
        })
    );
    assert_eq!(
        held(&f, own),
        Some(Mark {
            owner: MarkOwner::Director,
            kind: Some(MarkKind::Conversation)
        })
    );
    assert_eq!(f.sessions.is_factory(own), None);
    let mut both = [drafted, old];
    both.sort();
    assert_eq!(f.sessions.factory_sessions(project), both);
}

#[tokio::test]
async fn a_draft_and_a_ruling_keep_the_newest_transcript_of_any_hook_past_a_clear() {
    let f = Fx::new(DIRECTOR_HOOKS).await;
    let project = ProjectId::random();
    for id in [draft(&f, project).await, ruling(&f, project).await] {
        f.until_turn(id, 1, 0).await;
        assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
    }
}

#[tokio::test]
async fn a_build_a_gate_and_a_review_session_keep_no_transcript() {
    let f = Fx::new(DIRECTOR_HOOKS).await;
    let project = ProjectId::random();
    let (ws, tree) = (WorkspaceId::random, f.worktree.path());
    let build = f.start_factory(ws(), project).await;
    let gated = f
        .sessions
        .start_gate_session(ws(), tree, gate(project), f.line())
        .await
        .unwrap();
    let review = f
        .sessions
        .start_review_session(ws(), tree, gate(project), None, f.line())
        .await
        .unwrap();
    for id in [build, gated, review] {
        f.until_turn(id, 1, 0).await;
        assert_eq!(f.sessions.transcript(id), None);
    }
}

#[tokio::test]
async fn a_session_the_director_owns_takes_the_factory_path_with_no_projects_record() {
    let f = Fx::new(
        "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: Stop, last_assistant_message: the answer}
- wait_input
",
    )
    .await;
    let id = draft(&f, ProjectId::random()).await;
    until("the first hook", || f.sessions.transcript(id).is_some()).await;
    crate::sessions::lock(&f.sessions.inner.factory)
        .marks
        .insert(
            id,
            Mark {
                owner: MarkOwner::Director,
                kind: Some(MarkKind::Conversation),
            },
        );

    f.type_keys(id, b"\r".to_vec()).await;
    until("the turn's file", || f.turn_file(id, 1).is_file()).await;
    until("the session to rest", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    let turn = f.sessions.turn_text(id, 1).await.unwrap();
    assert_eq!(turn.message, "the answer");
    assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
    assert_eq!(f.turn_of(id), None);
    assert_eq!(f.sessions.all_factory_sessions(), [id]);
}

#[tokio::test]
async fn a_session_the_director_owns_is_swept_though_its_turns_were_never_recorded() {
    let f = Fx::new(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
    ))
    .await;
    let project = ProjectId::random();
    let id = draft(&f, project).await;
    let workspace = {
        let mut state = crate::sessions::lock(&f.sessions.inner.factory);
        state.marks.insert(
            id,
            Mark {
                owner: MarkOwner::Director,
                kind: Some(MarkKind::Conversation),
            },
        );
        state.workspaces[&id]
    };
    until("the turn's file", || f.turn_file(id, 1).is_file()).await;
    f.sessions.end_factory(workspace).await.unwrap();
    until("the session to end", || {
        matches!(
            f.state(id),
            Some(SessionState::Finished | SessionState::Failed)
        )
    })
    .await;
    let behind = f.sessions.inner.tally(id).await.unwrap();
    assert_ne!(behind.want, behind.stored);
    let folder = f.sessions_dir().join(id.to_string());
    assert!(folder.exists());

    f.archive(workspace, project, true);

    until("the folder to go", || !folder.exists()).await;
    assert_eq!(f.turn_of(id), None);
}

#[test]
fn forgetting_a_session_drops_its_transcript() {
    let mut state = FactoryState::default();
    let id = SessionId::random();
    state.transcripts.insert(id, "/t/a.jsonl".to_owned());

    state.forget(id);

    assert!(state.transcripts.is_empty());
}
