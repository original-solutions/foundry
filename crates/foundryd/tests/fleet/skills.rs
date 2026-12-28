use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

mod hub_lessons {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use foundry_proto::ids::WorkspaceId;
    use foundryd::lessons::Queue;
    use foundryd::secrets::{Edit, Secrets, SecretsError};
    use foundryd::sessions::{self, Sessions};
    use foundryd::terminals::Terminals;

    use std::net::SocketAddr;

    use super::WAIT;
    use crate::*;

    const SKILL: &str = "weekly-deps";
    const BULLET: &str = "- 2026-12-05: pin the lockfile before the audit";
    const SCRIPT: &str = "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"go\"}\n- hook: {event: Stop}\n- sleep_ms: 600000\n";

    #[derive(Default)]
    struct Keys(Mutex<BTreeMap<String, String>>);

    impl Secrets for Keys {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }

        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.0
                .lock()
                .unwrap()
                .insert(name.to_owned(), value.to_owned());
            Ok(())
        }

        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            let mut held = self.0.lock().unwrap();
            if let Some(value) = edit(held.get(name).cloned()) {
                held.insert(name.to_owned(), value);
            }
            Ok(())
        }

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }

        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            Ok(self.0.lock().unwrap().clone())
        }
    }

    fn built(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().and_then(Path::parent).unwrap().join(name);
        assert!(
            path.exists(),
            "{} is not built: run `cargo test --workspace`",
            path.display()
        );
        path
    }

    fn appending_claude(dir: &Path) -> PathBuf {
        let claude = dir.join("claude");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\nprev=\nfor arg in \"$@\"; do\n  [ \"$prev\" = --append-system-prompt ] && prompt=$arg\n  prev=$arg\ndone\nfolder=$(printf '%s' \"$prompt\" | sed -n 's/.*a file `\\(.*\\)\\/lessons\\/<name>\\.md`.*/\\1/p')\nprintf '%s\\n' '{BULLET}' >> \"$folder/lessons/{SKILL}.md\"\nexec \"{}\" \"$@\"\n",
                built("foundry-fake-agent").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        claude
    }

    fn close_holders(data: &Path) {
        use std::io::Write as _;
        let Ok(entries) = std::fs::read_dir(data.join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
            }
        }
    }

    struct Harvest {
        id: foundry_proto::ids::SessionId,
        data: tempfile::TempDir,
        queued: tokio::task::JoinHandle<()>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Harvest {
        fn stop(self) {
            self.queued.abort();
            self.server.abort();
            close_holders(self.data.path());
        }
    }

    async fn harvest_on_b(fleet: &Fleet) -> Harvest {
        let b = &fleet.daemons[1];
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert!(home.join(".claude/skills").join(SKILL).is_dir());

        let data = tempfile::Builder::new()
            .prefix("fh")
            .tempdir_in("/tmp")
            .unwrap();
        let script = data.path().join("script.yaml");
        std::fs::write(&script, SCRIPT).unwrap();
        let claude = appending_claude(data.path());
        let terminals = Arc::new(Terminals::new(
            b.id,
            b.store.clone(),
            data.path(),
            built("foundry-holder"),
        ));
        let hooks = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secrets = Keys::default();
        secrets.set("gateway", "unused").unwrap();
        let queue = Queue::new();
        let sessions = Arc::new(
            Sessions::new(
                b.id,
                b.store.clone(),
                terminals,
                data.path(),
                sessions::Config {
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec![
                        claude.display().to_string(),
                        "--script".into(),
                        script.display().to_string(),
                    ],
                    claude_json: home.join(".claude.json"),
                    hook_port: hooks.local_addr().unwrap().port(),
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                    sandbox: None,
                },
            )
            .with_secrets(Arc::new(secrets))
            .with_lessons(queue.sender()),
        );
        let router = sessions.router();
        let server = tokio::spawn(async move {
            axum::serve(
                hooks,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let queued = tokio::spawn(queue.run(b.coordinator()));
        until(WAIT, "every machine hears b", || {
            fleet
                .daemons
                .iter()
                .filter(|d| d.id != b.id)
                .all(|d| d.peers.online().contains(&b.id))
        })
        .await;

        let worktree = tempfile::tempdir().unwrap();
        let id = sessions
            .start(WorkspaceId::random(), worktree.path(), "opus")
            .await
            .unwrap();
        let folder = foundryd::skills::folder(data.path(), id);
        until(WAIT, "the lessons file holds the bullet", || {
            std::fs::read_to_string(folder.join("lessons").join(format!("{SKILL}.md")))
                .is_ok_and(|text| text.contains(BULLET))
        })
        .await;
        Harvest {
            id,
            data,
            queued,
            server,
        }
    }

    fn home_with_the_hub_skill(git: bool) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let skill = home.path().join(".claude/skills").join(SKILL);
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {SKILL}\ndescription: Updates the dependencies.\n---\n# Deps\n"),
        )
        .unwrap();
        if git {
            std::fs::create_dir_all(home.path().join(".git")).unwrap();
        }
        let gitconfig = home.path().join(".gitconfig");
        std::fs::write(&gitconfig, "").unwrap();
        (home, gitconfig)
    }

    async fn a_session_on_b_harvests_a_lesson_for_a_hub_skill_no_setting_holds() {
        let fleet = Fleet::start_coordinated(3);
        assert!(
            fleet.daemons.iter().all(|d| d.settings().skills.is_empty()),
            "the shared library is empty"
        );
        let harvest = harvest_on_b(&fleet).await;
        let id = harvest.id;
        for (i, daemon) in fleet.daemons.iter().enumerate() {
            until(WAIT, &format!("machine {i} holds the lesson"), || {
                daemon
                    .settings()
                    .lessons
                    .values()
                    .any(|l| l.skill == SKILL && l.text == BULLET && l.session == id)
            })
            .await;
        }
        harvest.stop();
    }

    async fn a_lesson_harvested_on_b_is_appended_on_a_with_the_switch_and_then_gone() {
        let fleet = Fleet::start_coordinated(3);
        let a = &fleet.daemons[0];
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let hub = home.join(".claude/skills");
        let switch = tempfile::tempdir().unwrap();
        foundryd::lessons::set_write_here(switch.path(), true).unwrap();
        let appender = tokio::spawn(foundryd::lessons::append(
            a.store.clone(),
            switch.path().to_path_buf(),
            Some(hub.clone()),
            a.coordinator(),
        ));

        let harvest = harvest_on_b(&fleet).await;
        let file = hub.join(SKILL).join("references/field-lessons.md");
        until(WAIT, "a appends the lesson to its source folder", || {
            std::fs::read_to_string(&file).is_ok_and(|text| text.contains(BULLET))
        })
        .await;
        for (i, daemon) in fleet.daemons.iter().enumerate() {
            until(
                WAIT,
                &format!("machine {i} no longer holds the lesson"),
                || {
                    !daemon
                        .settings()
                        .lessons
                        .values()
                        .any(|l| l.skill == SKILL && l.text == BULLET)
                },
            )
            .await;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with(&format!("# {SKILL} field lessons\n")),
            "{text}"
        );
        assert_eq!(text.matches(BULLET).count(), 1, "{text}");
        appender.abort();
        harvest.stop();
    }

    #[test]
    fn a_lesson_harvested_on_b_is_appended_to_the_source_folder_of_the_machine_with_the_switch_and_then_gone_from_every_copy()
     {
        let name = "a_lesson_harvested_on_b_is_appended_to_the_source_folder_of_the_machine_with_the_switch_and_then_gone_from_every_copy";
        let module = module_path!();
        if ran_in_child(
            module,
            name,
            tokio::runtime::Builder::new_multi_thread(),
            a_lesson_harvested_on_b_is_appended_on_a_with_the_switch_and_then_gone,
        ) {
            return;
        }
        let (home, gitconfig) = home_with_the_hub_skill(true);
        run_child(module, name, home.path(), &gitconfig, |_| {});
    }

    #[test]
    fn a_lesson_a_session_on_b_appends_to_a_hub_skill_no_setting_holds_is_held_on_every_machine() {
        let name = "a_lesson_a_session_on_b_appends_to_a_hub_skill_no_setting_holds_is_held_on_every_machine";
        let module = module_path!();
        if ran_in_child(
            module,
            name,
            tokio::runtime::Builder::new_multi_thread(),
            a_session_on_b_harvests_a_lesson_for_a_hub_skill_no_setting_holds,
        ) {
            return;
        }
        let (home, gitconfig) = home_with_the_hub_skill(false);
        run_child(module, name, home.path(), &gitconfig, |_| {});
    }
}
