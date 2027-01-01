use super::*;

const SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: FOUNDRY_BIN
- print_env: DISABLE_AUTO_COMPACT
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
const READS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: record.md}}
- print: inside-done
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: outside-done
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: refused-again
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: record.md}}
- print: after-restart
- wait_input
"#;
const TURN: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: Stop, last_assistant_message: the answer}
- wait_input
";
const LINE: &str = "Read record.md and answer.";
const ALLOW: &str = r#""permissionDecision":"allow""#;
const DENY: &str = r#""permissionDecision":"deny""#;

fn thread(kind: ThreadSessionKind) -> ThreadSessionStart {
    ThreadSessionStart {
        kind,
        effort: EFFORT.into(),
    }
}

fn own_folder(f: &Fx) -> PathBuf {
    let folder = f.data.path().join("director/conversation");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("record.md"), "a record").unwrap();
    folder
}

async fn start(f: &Fx, workspace: WorkspaceId, kind: ThreadSessionKind) -> SessionId {
    f.sessions
        .start_thread_session(workspace, &own_folder(f), thread(kind), LINE)
        .await
        .unwrap()
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .map(|i| args[i + 1].clone())
}

fn held(f: &Fx, id: SessionId) -> Option<Mark> {
    crate::sessions::lock(&f.sessions.inner.factory)
        .marks
        .get(&id)
        .copied()
}

#[tokio::test]
async fn it_starts_read_only_on_the_arbiters_model_with_no_autocompact_and_no_token() {
    let f = Fx::new(SCRIPT).await;

    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let args = args(&seen);
    for (name, wanted) in [
        ("--model", claude::ARBITER_MODEL),
        ("--effort", EFFORT),
        ("--tools", "Read,Grep,Glob"),
        ("--setting-sources", ""),
    ] {
        assert_eq!(flag(&args, name).as_deref(), Some(wanted), "{args:?}");
    }
    for absent in [
        "--autocompact",
        "--add-dir",
        "--plugin-dir",
        "--append-system-prompt",
    ] {
        assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
    }
    for name in ["GH_TOKEN=", "GITHUB_TOKEN="] {
        assert_eq!(value(&seen, name).as_deref(), Some(""), "{seen}");
    }
    for name in ["FOUNDRY_GIT_TOKEN=", "FOUNDRY_BIN="] {
        assert!(
            value(&seen, name).is_none_or(|v| v.is_empty()),
            "{name} {seen}"
        );
    }
    assert_eq!(
        value(&seen, "DISABLE_AUTO_COMPACT=").as_deref(),
        Some("1"),
        "{seen}"
    );
    assert!(!seen.contains(TOKEN), "{seen}");
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    assert_eq!(typed, LINE);

    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
    assert_eq!(settings["autoCompactEnabled"], false, "{settings}");
    assert_eq!(
        settings["hooks"],
        claude::thread_settings_json(
            &f.sessions_dir().join(format!("{id}.curl")),
            &seat_refusals(&folder(&f.sessions_dir(), id))
        )["hooks"],
        "{settings}"
    );
}

#[tokio::test]
async fn its_mark_names_the_director_and_its_kind_and_it_is_a_gate_session_of_no_project() {
    let f = Fx::new("- wait_input\n").await;
    for (kind, mark, word) in [
        (
            ThreadSessionKind::Conversation,
            MarkKind::Conversation,
            "conversation",
        ),
        (ThreadSessionKind::HandOff, MarkKind::HandOff, "hand-off"),
    ] {
        let id = start(&f, WorkspaceId::random(), kind).await;

        assert_eq!(
            std::fs::read_to_string(f.mark_file(id)).unwrap(),
            format!("director\n{word}\n")
        );
        assert_eq!(
            held(&f, id),
            Some(Mark {
                owner: MarkOwner::Director,
                kind: Some(mark),
            })
        );
        assert_eq!(f.sessions.is_factory(id), None);
        assert!(f.sessions.is_gate_session(id));
    }
}

#[tokio::test]
async fn it_starts_where_an_owners_git_setup_refuses_a_projects_session() {
    let f = Fx::new("- wait_input\n").await;
    std::fs::write(
        f.git_home.path().join(".netrc"),
        "machine github.com login someone password x\n",
    )
    .unwrap();
    let refused = f
        .sessions
        .start_director_session(
            WorkspaceId::random(),
            f.worktree.path(),
            ArbiterStart {
                project: ProjectId::random(),
                effort: EFFORT.into(),
            },
            Fx::message(LINE),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");

    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;

    assert_eq!(f.sessions.all_factory_sessions(), [id]);
}

#[tokio::test]
async fn it_reads_its_own_folder_and_nothing_else_before_and_after_a_restart() {
    let mut f = Fx::new(READS).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

    let seen = f.shown(id, |t| t.contains("outside-done")).await;
    let (inside, outside) = seen.split_once("inside-done").unwrap();
    assert!(inside.contains(ALLOW), "{seen}");
    assert!(!inside.contains(DENY), "{seen}");
    assert!(outside.contains("/etc/passwd is outside"), "{seen}");

    f.restart().await;
    f.type_keys(id, b"\n".to_vec()).await;

    let seen = f.shown(id, |t| t.contains("after-restart")).await;
    let (_, later) = seen.split_once("outside-done").unwrap();
    let (refused, read) = later.split_once("refused-again").unwrap();
    assert!(refused.contains("/etc/passwd is outside"), "{seen}");
    assert!(read.contains(ALLOW), "{seen}");
    assert!(!read.contains(DENY), "{seen}");
}

#[tokio::test]
async fn its_session_folder_is_no_second_place_it_may_read() {
    let f = Fx::new(SCRIPT).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let own = folder(&f.sessions_dir(), id);
    let mark = f.mark_file(id);
    let ask = |path: PathBuf| {
        let inner = f.sessions.inner.clone();
        async move {
            let live = inner.live(id).unwrap();
            let call = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "Read",
                "tool_input": {"file_path": path},
            });
            let answer = crate::sessions::hooks::answered(
                inner,
                live,
                crate::sessions::state::Hook::PreToolUse,
                call,
                Instant::now(),
            )
            .await;
            let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .unwrap();
            String::from_utf8(body.to_vec()).unwrap()
        }
    };

    assert!(own.is_dir());
    assert!(ask(mark).await.contains(DENY));
    assert!(ask(own.join("messages/x.md")).await.contains(DENY));
    let record = f.data.path().join("director/conversation/record.md");
    assert!(ask(record).await.contains(ALLOW));
}

#[tokio::test]
async fn a_skills_inline_command_is_refused_and_it_keeps_no_roots_of_a_project() {
    let f = Fx::new(SCRIPT).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;
    f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let inner = f.sessions.inner.clone();
    let live = inner.live(id).unwrap();
    let call = serde_json::json!({
        "hook_event_name": "PreSkillShellCommand",
        "tool_name": "Bash",
        "tool_input": {"command": "git status"},
    });

    let answer = crate::sessions::hooks::answered(
        inner,
        live,
        crate::sessions::state::Hook::PreSkillShellCommand,
        call,
        Instant::now(),
    )
    .await;

    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
        .await
        .unwrap();
    let said = String::from_utf8(body.to_vec()).unwrap();
    assert!(said.contains(DENY), "{said}");
    let own = folder(&f.sessions_dir(), id);
    assert_eq!(claude::read_reach(&own).unwrap(), None);
}

#[tokio::test]
async fn its_turns_are_files_and_no_record_and_a_projects_session_still_gets_one() {
    let f = Fx::new(TURN).await;
    let project = ProjectId::random();
    let theirs = f
        .sessions
        .start_director_session(
            WorkspaceId::random(),
            f.worktree.path(),
            ArbiterStart {
                project,
                effort: EFFORT.into(),
            },
            Fx::message(LINE),
        )
        .await
        .unwrap();
    f.until_turn(theirs, 1, 1).await;

    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    until("the turn's file", || f.turn_file(id, 1).is_file()).await;
    until("the session to rest", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        "the answer"
    );
    assert_eq!(f.turn_of(id), None);
    assert_eq!(f.turn_of(theirs).unwrap().project, project);
    assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));
}

#[tokio::test]
async fn end_factory_ends_it_by_its_workspace() {
    let f = Fx::new("- wait_input\n").await;
    let workspace = WorkspaceId::random();
    let id = start(&f, workspace, ThreadSessionKind::HandOff).await;
    assert_eq!(
        crate::sessions::lock(&f.sessions.inner.factory).workspaces[&id],
        workspace
    );

    f.sessions.end_factory(workspace).await.unwrap();

    until("the session to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    assert_eq!(f.sessions.factory_ends(workspace), 1);
}

#[tokio::test]
async fn a_forgotten_ones_own_folder_goes_once_it_has_ended_and_another_ones_stays() {
    let f = Fx::new("- wait_input\n").await;
    let workspace = WorkspaceId::random();
    let (gone, kept) = (
        start(&f, workspace, ThreadSessionKind::Conversation).await,
        start(&f, workspace, ThreadSessionKind::Conversation).await,
    );
    let own = |id: SessionId| f.sessions_dir().join(id.to_string());

    f.sessions.end_thread_session(gone).await.unwrap();

    until("the folder to go", || !own(gone).exists()).await;
    assert!(own(kept).is_dir());
    assert!(f.state(kept).is_some_and(|state| !state.is_ended()));
}

#[tokio::test]
async fn the_end_of_a_workspace_forgets_its_sessions_and_leaves_another_workspaces() {
    let f = Fx::new("- wait_input\n").await;
    let (ending, other) = (WorkspaceId::random(), WorkspaceId::random());
    let gone = [
        start(&f, ending, ThreadSessionKind::HandOff).await,
        start(&f, ending, ThreadSessionKind::HandOff).await,
    ];
    let kept = start(&f, other, ThreadSessionKind::HandOff).await;
    let own = |id: SessionId| f.sessions_dir().join(id.to_string());

    f.sessions.end_threads_in(ending).await.unwrap();

    until("both folders to go", || {
        gone.iter().all(|id| !own(*id).exists())
    })
    .await;
    assert!(own(kept).is_dir());
    assert!(f.state(kept).is_some_and(|state| !state.is_ended()));
}

#[tokio::test]
async fn one_ended_again_after_its_folder_went_brings_no_folder_back() {
    let f = Fx::new("- wait_input\n").await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    let own = folder(&f.sessions_dir(), id);
    let forgotten = || {
        let state = crate::sessions::lock(&f.sessions.inner.factory);
        !state.workspaces.contains_key(&id) && !state.done_with.contains(&id)
    };
    f.sessions.end_thread_session(id).await.unwrap();
    until("the session to be swept", || !own.exists() && forgotten()).await;
    assert!(f.sessions.holds_thread(id).await.unwrap());

    f.sessions.end_thread_session(id).await.unwrap();

    assert!(!own.exists());
    assert!(forgotten());
}

#[tokio::test]
async fn nothing_is_kept_for_one_whose_folder_is_gone() {
    let f = Fx::new("- wait_input\n").await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    f.sessions.end_factory_session(id).await.unwrap();
    until("the session to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    let own = folder(&f.sessions_dir(), id);
    std::fs::remove_dir_all(&own).unwrap();

    f.sessions.inner.keep_transcript(id, "/t/late.jsonl").await;
    assert!(!own.exists());

    f.sessions.end_thread_session(id).await.unwrap();
    assert!(!own.exists());
}

#[tokio::test]
async fn one_forgotten_before_a_restart_is_still_forgotten_after_it() {
    let mut f = Fx::new("- wait_input\n").await;
    let (alone, together) = (WorkspaceId::random(), WorkspaceId::random());
    let by_itself = start(&f, alone, ThreadSessionKind::Conversation).await;
    let by_workspace = start(&f, together, ThreadSessionKind::HandOff).await;
    f.sessions.end_thread_session(by_itself).await.unwrap();
    f.sessions.end_threads_in(together).await.unwrap();
    crate::sessions::lock(&f.sessions.inner.factory)
        .done_with
        .clear();

    f.restart().await;

    until("both folders to go", || {
        [by_itself, by_workspace]
            .iter()
            .all(|id| !folder(&f.sessions_dir(), *id).exists())
    })
    .await;
}

#[tokio::test]
async fn a_restarted_daemon_still_knows_its_transcript() {
    let mut f = Fx::new(TURN).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    until("the session to rest", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));

    f.restart().await;

    assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));
}

const OPENED: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/-x-director-conversation/a.jsonl}
- wait_input
";
const CLEARED: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/-x-director-conversation/a.jsonl}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/-x-director-conversation/b.jsonl}
- wait_input
";

#[tokio::test]
async fn its_record_names_the_newest_transcript_and_nothing_a_person_could_resume() {
    for (script, newest) in [
        (OPENED, "/t/-x-director-conversation/a.jsonl"),
        (CLEARED, "/t/-x-director-conversation/b.jsonl"),
    ] {
        for kind in [ThreadSessionKind::Conversation, ThreadSessionKind::HandOff] {
            let f = Fx::new(script).await;
            let id = start(&f, WorkspaceId::random(), kind).await;
            let record = || f.store.lock().unwrap().session(id).unwrap().unwrap().body;

            until("the newest transcript", || {
                record().transcript.as_deref() == Some(newest)
            })
            .await;

            let kept = record();
            assert!(kept.director_thread, "{kind:?}");
            assert_eq!((kept.conversation, kept.folder), (None, None), "{kind:?}");
        }
    }
}

#[tokio::test]
async fn the_page_finds_a_started_conversation_by_its_record() {
    use crate::factory::director_thread::conversation::running;
    let f = Fx::new(OPENED).await;

    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

    until("the conversation to be found", || {
        let found = running(&f.store.lock().unwrap(), &[]).unwrap();
        found.is_some_and(|record| record.body.id == id)
    })
    .await;
}

#[tokio::test]
async fn a_newer_transcript_is_the_one_a_restart_finds() {
    let mut f = Fx::new(TURN).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    until("the turn's file", || f.turn_file(id, 1).is_file()).await;
    f.sessions.inner.keep_transcript(id, "/t/b.jsonl").await;

    f.restart().await;

    assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
}

#[tokio::test]
async fn only_a_session_with_no_project_says_so_in_its_record() {
    let f = Fx::new(TURN).await;
    let ours = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    let theirs = f
        .sessions
        .start_director_session(
            WorkspaceId::random(),
            f.worktree.path(),
            ArbiterStart {
                project: ProjectId::random(),
                effort: EFFORT.into(),
            },
            Fx::message(LINE),
        )
        .await
        .unwrap();
    until("both to rest", || {
        [ours, theirs]
            .iter()
            .all(|id| f.state(*id) == Some(SessionState::Idle))
    })
    .await;

    let says_so = |id| {
        let kept = f.store.lock().unwrap().session(id).unwrap();
        kept.unwrap().body.director_thread
    };
    assert!(says_so(ours));
    assert!(!says_so(theirs));
}

async fn look(f: &Fx, id: SessionId) -> ThreadLook {
    f.sessions.thread_look(id).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_running_turn_is_working_and_a_finished_one_rests_with_its_number_and_text() {
    let f = Fx::new(
        "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - wait_input\n\
                 - hook: {event: Stop, last_assistant_message: the answer}\n\
                 - wait_input\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - wait_input\n",
    )
    .await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    until("the turn to run", || {
        f.state(id) == Some(SessionState::Working)
    })
    .await;
    assert_eq!(
        look(&f, id).await,
        ThreadLook {
            standing: ThreadStanding::Working,
            turn: 0,
            text: None,
        }
    );

    f.type_keys(id, b"\n".to_vec()).await;
    until("the session to rest", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    assert_eq!(
        look(&f, id).await,
        ThreadLook {
            standing: ThreadStanding::Rest,
            turn: 1,
            text: Some("the answer".into()),
        }
    );

    f.type_keys(id, b"\n".to_vec()).await;
    until("the next turn to run", || {
        f.state(id) == Some(SessionState::Working)
    })
    .await;
    assert_eq!(
        look(&f, id).await,
        ThreadLook {
            standing: ThreadStanding::Working,
            turn: 1,
            text: Some("the answer".into()),
        }
    );
}

#[tokio::test]
async fn a_live_sessions_last_turn_that_cannot_be_read_is_an_error_and_it_can_still_end() {
    let f = Fx::new(TURN).await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while look(&f, id).await.turn == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(f.turn_file(id, 1)).unwrap();

    assert!(f.sessions.thread_look(id).await.is_err());
    assert!(f.sessions.holds_thread(id).await.unwrap());
}

#[tokio::test]
async fn a_session_that_waits_for_its_first_turn_is_working() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_input\n").await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;
    assert_eq!(look(&f, id).await.standing, ThreadStanding::Working);
}

#[tokio::test]
async fn a_turn_that_failed_is_ended_with_its_error() {
    let f = Fx::new(
                "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - hook: {event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}\n\
                 - wait_input\n",
            )
            .await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
    let deadline = Instant::now() + WAIT;
    let mut seen = look(&f, id).await;
    while seen.standing == ThreadStanding::Working && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        seen = look(&f, id).await;
    }
    let ThreadStanding::Ended(reason) = &seen.standing else {
        panic!("{seen:?}");
    };
    assert!(reason.contains("rate_limit"), "{reason}");
    assert_eq!(seen.turn, 1);
}

#[tokio::test]
async fn a_session_that_exited_is_ended_and_stays_so_once_it_is_forgotten() {
    let f = Fx::new(
        "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - hook: {event: Stop, last_assistant_message: the answer}\n\
                 - exit: 0\n",
    )
    .await;
    let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;
    until("the session to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    assert_eq!(
        look(&f, id).await,
        ThreadLook {
            standing: ThreadStanding::Ended("the session ended".into()),
            turn: 1,
            text: Some("the answer".into()),
        }
    );

    f.sessions.end_thread_session(id).await.unwrap();
    until("the session's folder to go", || {
        !f.sessions_dir().join(id.to_string()).exists()
    })
    .await;
    until("the session to be forgotten", || {
        !crate::sessions::lock(&f.sessions.inner.factory)
            .workspaces
            .contains_key(&id)
    })
    .await;
    let after = look(&f, id).await;
    assert_eq!(
        after.standing,
        ThreadStanding::Ended("the session ended".into())
    );
    assert_eq!(after.text, None);
}

#[tokio::test]
async fn a_session_of_a_project_is_never_looked_at_as_one_with_no_project() {
    let f = Fx::new(TURN).await;
    let theirs = f
        .sessions
        .start_director_session(
            WorkspaceId::random(),
            f.worktree.path(),
            ArbiterStart {
                project: ProjectId::random(),
                effort: EFFORT.into(),
            },
            Fx::message(LINE),
        )
        .await
        .unwrap();
    assert_eq!(f.sessions.thread_look(theirs).await.unwrap(), None);
    let ended = SessionId::random();
    assert_eq!(
        f.sessions.thread_look(ended).await.unwrap(),
        Some(ThreadLook {
            standing: ThreadStanding::Ended("the session is not here".into()),
            turn: 0,
            text: None,
        })
    );
}
