use super::*;

const SCRIPT: &str = "- print_env: GH_TOKEN\n- wait_input\n";

fn gate(project: ProjectId) -> GateStart {
    GateStart {
        project,
        model: MODEL.into(),
        effort: EFFORT.into(),
        run: None,
    }
}

fn arbiter(project: ProjectId) -> ArbiterStart {
    ArbiterStart {
        project,
        effort: EFFORT.into(),
    }
}

fn stage_of(f: &Fx) -> PathBuf {
    std::fs::canonicalize(f.data.path())
        .unwrap()
        .join("hub-stage")
}

fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
}

fn trusted(f: &Fx, path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(&f.config.claude_json) else {
        return false;
    };
    let state: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    state["projects"][path.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true
}

fn rules(settings: &serde_json::Value, key: &str) -> Vec<String> {
    settings["permissions"][key]
        .as_array()
        .map(|all| all.iter().map(|r| r.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

fn no_hub_edit_denied(f: &Fx, settings: &serde_json::Value) -> bool {
    let mut foundry = serde_json::json!({});
    claude::deny_foundry(&mut foundry, f.data.path());
    let foundry = rules(&foundry, "deny");
    let denied = rules(settings, "deny");
    !denied.is_empty()
        && denied
            .iter()
            .all(|rule| rule.starts_with("Read(") || foundry.contains(rule))
}

async fn seen(f: &Fx, id: SessionId) -> Vec<String> {
    args(&f.shown(id, |t| value(t, "GH_TOKEN=").is_some()).await)
}

#[tokio::test]
async fn a_factory_build_and_a_gate_session_get_the_stage_trusted_with_rules_and_a_review_and_an_arbiter_get_none()
 {
    let f = Fx::new(SCRIPT).await;
    let project = ProjectId::random();
    let stage = stage_of(&f);
    let hub = f.git_home.path().join(".claude/skills");
    let built = f.start_factory(WorkspaceId::random(), project).await;
    let gated = f
        .sessions
        .start_gate_session(
            WorkspaceId::random(),
            f.worktree.path(),
            gate(project),
            f.line(),
        )
        .await
        .unwrap();
    for id in [built, gated] {
        let args = seen(&f, id).await;
        let at = args.iter().position(|a| a == "--add-dir").unwrap();
        assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
        let settings = settings_of(&f, id);
        assert!(
            rules(&settings, "allow").contains(&format!("Read(/{}/**)", stage.display())),
            "{settings}"
        );
        assert!(
            rules(&settings, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
            "{settings}"
        );
    }
    assert!(
        trusted(&f, &stage),
        "{:?}",
        std::fs::read_to_string(&f.config.claude_json)
    );

    let g = Fx::new(SCRIPT).await;
    let review = g
        .sessions
        .start_review_session(
            WorkspaceId::random(),
            g.worktree.path(),
            gate(project),
            None,
            g.line(),
        )
        .await
        .unwrap();
    let ruled = g
        .sessions
        .start_arbiter_session(
            WorkspaceId::random(),
            g.worktree.path(),
            arbiter(project),
            g.line(),
        )
        .await
        .unwrap();
    for id in [review, ruled] {
        let args = seen(&g, id).await;
        assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
        let settings = settings_of(&g, id);
        assert!(no_hub_edit_denied(&g, &settings), "{settings}");
        assert!(
            !rules(&settings, "allow")
                .iter()
                .any(|rule| rule.contains("hub-stage") || rule.contains(".claude/skills")),
            "{settings}"
        );
    }
    assert!(!trusted(&g, &stage_of(&g)));
    assert!(!stage_of(&g).exists());
}

#[tokio::test]
async fn a_factory_build_whose_hub_lost_factory_build_fails_with_the_text_and_starts_nothing() {
    let f = Fx::new(SCRIPT).await;
    let project = ProjectId::random();
    std::fs::remove_dir_all(f.git_home.path().join(".claude/skills/factory-build")).unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
    );
    f.assert_nothing_left(&f.sessions, project);
    let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(terminals.is_empty(), "{terminals:?}");
}

#[tokio::test]
async fn a_factory_build_on_a_machine_with_no_hub_fails_the_same_way_and_a_gate_session_starts_without_the_flag()
 {
    let f = Fx::new(SCRIPT).await;
    let project = ProjectId::random();
    std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(project),
            f.line(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
    );

    let gated = f
        .sessions
        .start_gate_session(
            WorkspaceId::random(),
            f.worktree.path(),
            gate(project),
            f.line(),
        )
        .await
        .unwrap();
    let args = seen(&f, gated).await;
    assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
    assert!(!stage_of(&f).exists());
    assert!(no_hub_edit_denied(&f, &settings_of(&f, gated)));
}

#[tokio::test]
async fn ending_a_factory_session_leaves_the_stage_the_hub_and_its_source_folders() {
    let f = Fx::new(SCRIPT).await;
    let project = ProjectId::random();
    let workspace = WorkspaceId::random();
    let id = f.start_factory(workspace, project).await;
    seen(&f, id).await;

    f.sessions.end_factory(workspace).await.unwrap();

    let stage = stage_of(&f);
    assert_eq!(
        std::fs::read_link(stage.join(".claude/skills")).unwrap(),
        f.git_home.path().join(".claude/skills")
    );
    assert_eq!(
        std::fs::read_to_string(stage.join(".claude/skills/factory-build/SKILL.md")).unwrap(),
        "# Factory build"
    );
}

mod lessons {
    use super::*;

    const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";

    async fn argv(f: &Fx, id: SessionId) -> Vec<String> {
        args(&f.shown(id, |t| t.contains("args-done")).await)
    }

    fn values(args: &[String], flag: &str) -> Vec<String> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].clone())
            .collect()
    }

    fn lessons_dir(f: &Fx, id: SessionId) -> PathBuf {
        crate::skills::folder(f.data.path(), id).join("lessons")
    }

    #[tokio::test]
    async fn a_factory_build_and_a_gate_session_get_the_lessons_files_prompt_and_grant() {
        let f = Fx::new(ARGS).await;
        let project = ProjectId::random();
        let built = f.start_factory(WorkspaceId::random(), project).await;
        let gated = f
            .sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap();
        for id in [built, gated] {
            let args = argv(&f, id).await;
            let folder = std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
            let mut prompts = values(&args, "--append-system-prompt");
            prompts.dedup();
            assert_eq!(prompts, [crate::lessons::lessons_prompt(&folder)]);
            assert!(values(&args, "--plugin-dir").is_empty(), "{args:?}");
            assert!(
                crate::lessons::lessons_file(&folder, "factory-build").is_file(),
                "{folder:?}"
            );
            let settings = settings_of(&f, id);
            assert!(
                rules(&settings, "allow")
                    .contains(&format!("Edit(/{}/lessons/*.md)", folder.display())),
                "{settings}"
            );
            assert!(
                rules(&settings, "additionalDirectories")
                    .contains(&folder.join("lessons").to_string_lossy().into_owned()),
                "{settings}"
            );
        }
    }

    #[tokio::test]
    async fn a_review_session_and_an_arbiter_session_get_no_lessons_files_prompt_or_grant() {
        let f = Fx::new(ARGS).await;
        let project = ProjectId::random();
        let review = f
            .sessions
            .start_review_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                None,
                f.line(),
            )
            .await
            .unwrap();
        let ruled = f
            .sessions
            .start_arbiter_session(
                WorkspaceId::random(),
                f.worktree.path(),
                arbiter(project),
                f.line(),
            )
            .await
            .unwrap();
        for id in [review, ruled] {
            let args = argv(&f, id).await;
            assert!(
                values(&args, "--append-system-prompt").is_empty(),
                "{args:?}"
            );
            assert!(values(&args, "--plugin-dir").is_empty(), "{args:?}");
            assert!(!lessons_dir(&f, id).exists());
            let settings = settings_of(&f, id);
            assert!(
                !rules(&settings, "allow")
                    .iter()
                    .any(|rule| rule.contains("lessons")),
                "{settings}"
            );
            assert!(
                rules(&settings, "additionalDirectories").is_empty(),
                "{settings}"
            );
        }
    }
}
