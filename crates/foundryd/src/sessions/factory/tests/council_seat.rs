use foundry_proto::factory::FactorySettings;
use foundry_proto::settings::{CouncilLens, CouncilSeat, SharedSettings};

use super::*;

const SEAT_MODEL: &str = "seat-model";
const SEAT_LINE: &str = "Review the change through your lens.";
const SEAT_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_args
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
const READS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: inside-done
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: outside-done
- wait_input
"#;
const AFTER_RESTART: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- print: before-restart
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: refused-done
- hook: {event: PreToolUse, tool_name: Glob, tool_input: {pattern: "**/*.rs"}}
- print: after-restart
- wait_input
"#;
const ACROSS_A_RESTART: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: before-restart
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/hostname}}
- print: after-restart
- wait_input
"#;
const ALLOW: &str = r#""permissionDecision":"allow""#;
const DENY: &str = r#""permissionDecision":"deny""#;

mod on_codex {
    use foundry_proto::factory::{AgentModel, Provider};

    use super::*;

    fn settings(codex: Option<AgentModel>) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.council = settings.council.clone().with(
            foundry_proto::settings::CouncilLens::Intent,
            CouncilSeat {
                agent: None,
                model: Some("sonnet".into()),
                effort: Some("low".into()),
                codex,
                account: None,
            },
        );
        settings
    }

    fn started(settings: &SharedSettings, lens: CouncilLens) -> (Provider, String, String) {
        let start = CouncilStart::for_seat(ProjectId::random(), lens, settings);
        (start.provider, start.model, start.effort)
    }

    #[test]
    fn a_seat_with_codex_runs_its_codex_model_and_effort_and_no_other_seat_does() {
        let settings = settings(Some(AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "xhigh".into(),
        }));

        assert_eq!(
            started(&settings, CouncilLens::Intent),
            (Provider::Codex, "gpt-5.5-codex".into(), "xhigh".into())
        );
        for lens in [CouncilLens::Correctness, CouncilLens::ShippingRisk] {
            assert_eq!(started(&settings, lens).0, Provider::Claude);
        }
    }

    #[test]
    fn a_seat_whose_codex_is_cleared_runs_the_claude_model_beside_it() {
        assert_eq!(
            started(&settings(None), CouncilLens::Intent),
            (Provider::Claude, "sonnet".into(), "low".into())
        );
    }

    #[test]
    fn a_follow_ups_path_is_the_one_a_codex_seats_profile_grants() {
        let data = tempfile::tempdir().unwrap();
        let real = data.path().canonicalize().unwrap().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = data.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert_eq!(messages_home(link.clone(), Provider::Codex).unwrap(), real);
        assert_eq!(messages_home(link.clone(), Provider::Claude).unwrap(), link);
    }

    #[test]
    fn a_seats_messages_folder_is_made_for_this_user_only_also_with_no_message() {
        use std::os::unix::fs::PermissionsExt as _;
        let data = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        for body in [None, Some("the brief")] {
            let id = SessionId::random();
            let seat = SeatFiles {
                folder: folder(data.path(), id),
                mark: Mark {
                    owner: MarkOwner::Project(ProjectId::random()),
                    kind: None,
                },
                workspace: WorkspaceId::random(),
                body: body.map(str::to_owned),
                hider: turns::Hider {
                    memory: Vec::new(),
                    secrets: Some(Arc::new(crate::secrets::MemorySecrets::default())),
                },
            };

            let place = seat.write(worktree.path()).unwrap();

            let messages = std::fs::canonicalize(data.path())
                .unwrap()
                .join(id.to_string())
                .join("messages");
            assert_eq!(place.messages, messages);
            let mode = std::fs::metadata(&messages).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            match body {
                None => assert_eq!(place.body, None),
                Some(body) => {
                    let file = place.body.unwrap();
                    assert_eq!(file.parent(), Some(&*messages));
                    assert_eq!(std::fs::read_to_string(file).unwrap(), body);
                }
            }
        }
    }
}

mod on_antigravity {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    use foundry_proto::factory::Provider;
    use serde_json::json;

    use super::super::factory_resume::resume_of;
    use super::*;

    const STAND_IN: &str = r#"case "$*" in
  *--version) echo 1.6.4; exit ;;
  *"login --status") exit "$(cat "$0.signed-in")" ;;
esac
printf 'CWD=%s\n' "$(pwd -P)"
for name in GH_TOKEN GITHUB_TOKEN FOUNDRY_GIT_TOKEN GEMINI_API_KEY; do
  eval "printf '%s=%s\n' $name \"\${$name-unset}\""
done
printf 'ARG=%s\n' "$@"
echo READY=yes
exec cat
"#;
    const DENIED: &str = "/etc/passwd is outside this seat's workspace and its message files, so this read was refused.";

    async fn machine(signed_in: &str) -> Fx {
        let mut f = Fx::new("- wait_input\n").await;
        let stand_in = f.data.path().join("agy.sh");
        std::fs::write(&stand_in, STAND_IN).unwrap();
        std::fs::write(f.data.path().join("agy.sh.signed-in"), signed_in).unwrap();
        f.config.agy = vec!["sh".into(), stand_in.to_string_lossy().into_owned()];
        f.config.foundryd = built("foundryd");
        f.restart().await;
        f
    }

    async fn seated(f: &Fx) -> Result<SessionId, SessionError> {
        seated_in(f, WorkspaceId::random(), ProjectId::random()).await
    }

    async fn seated_in(
        f: &Fx,
        workspace: WorkspaceId,
        project: ProjectId,
    ) -> Result<SessionId, SessionError> {
        seated_as(f, workspace, seat(project)).await
    }

    async fn seated_as(
        f: &Fx,
        workspace: WorkspaceId,
        start: CouncilStart,
    ) -> Result<SessionId, SessionError> {
        let start = CouncilStart {
            provider: Provider::Antigravity,
            effort: String::new(),
            ..start
        };
        f.sessions
            .start_council_session(
                workspace,
                f.worktree.path(),
                start,
                Message {
                    line: format!("{SEAT_LINE} The change is in {BODY_PATH}."),
                    body: Some("the diff".into()),
                },
            )
            .await
    }

    fn folder_of(f: &Fx, id: SessionId) -> PathBuf {
        std::fs::canonicalize(folder(&f.sessions_dir(), id)).unwrap()
    }

    fn written(f: &Fx, id: SessionId, name: &str) -> serde_json::Value {
        let path = folder_of(f, id).join(name);
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn hooks_of(f: &Fx, id: SessionId) -> serde_json::Value {
        written(f, id, ".agents/hooks.json")["foundry"].clone()
    }

    async fn posted(command: &serde_json::Value, payload: serde_json::Value) -> String {
        let command = command.as_str().unwrap().to_owned();
        tokio::task::spawn_blocking(move || {
            let mut child = Command::new("sh")
                .args(["-c", &command])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(payload.to_string().as_bytes()).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        })
        .await
        .unwrap()
    }

    async fn asked_to_read(f: &Fx, id: SessionId, path: &Path) -> serde_json::Value {
        let check = &hooks_of(f, id)["PreToolUse"][0]["hooks"][0]["command"];
        let payload = json!({
            "hookEventName": "PreToolUse",
            "conversationId": "conversation-one",
            "toolCall": {"id": "1", "name": "read_file", "args": {"Path": path}},
        });
        serde_json::from_str(&posted(check, payload).await).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_starts_in_its_messages_folder_in_plan_mode_with_no_github_token() {
        let f = machine("0").await;

        let id = seated(&f).await.unwrap();

        let seen = f.shown(id, |t| value(t, "READY=").is_some()).await;
        let folder = folder_of(&f, id);
        let messages = folder.join("messages");
        let at = |path: &Path| path.to_string_lossy().into_owned();
        assert_eq!(value(&seen, "CWD="), Some(at(&messages)), "{seen}");
        for name in ["GH_TOKEN=", "GITHUB_TOKEN=", "GEMINI_API_KEY="] {
            assert_eq!(value(&seen, name).as_deref(), Some("unset"), "{seen}");
        }
        assert!(
            value(&seen, "FOUNDRY_GIT_TOKEN=")
                .is_some_and(|token| ["", "unset"].contains(&&*token)),
            "{seen}"
        );
        assert!(!seen.contains(TOKEN), "{seen}");
        let args = args(&seen);
        let settings = at(&folder.join("settings.json"));
        let worktree = at(&std::fs::canonicalize(f.worktree.path()).unwrap());
        assert_eq!(
            args[..13],
            [
                "--mode",
                "plan",
                "--sandbox",
                "--no-server",
                "--model",
                SEAT_MODEL,
                "--settings",
                &settings,
                "--add-dir",
                &at(&folder),
                "--add-dir",
                &worktree,
                "-i",
            ],
            "{args:?}"
        );
        assert!(args[13].starts_with(SEAT_LINE), "{args:?}");
        assert_eq!(args.len(), 14, "{args:?}");
        let denied = rules(&written(&f, id, "settings.json"), "deny");
        for rule in ["write_file(*)", "command(*)", "read_url(*)"] {
            assert!(denied.contains(&rule.to_owned()), "{rule}: {denied:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seats_hook_answers_as_antigravity_reads_it_also_after_a_restart() {
        let mut f = machine("0").await;
        let id = seated(&f).await.unwrap();
        f.shown(id, |t| value(t, "READY=").is_some()).await;
        let inside = f.worktree.path().join("lib.rs");
        std::fs::write(&inside, "fn main() {}").unwrap();

        for refused in 1..=2 {
            assert_eq!(
                asked_to_read(&f, id, &inside).await,
                json!({"decision": "allow"})
            );
            assert_eq!(
                asked_to_read(&f, id, Path::new("/etc/passwd")).await,
                json!({"decision": "deny", "reason": DENIED})
            );
            assert_eq!(f.sessions.seat_reads_refused(id), refused);
            f.restart().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_council_member_is_held_to_a_seats_rules_and_reads() {
        let f = machine("0").await;
        let start = member(ProjectId::random());

        let id = seated_as(&f, WorkspaceId::random(), start).await.unwrap();

        let seen = f.shown(id, |t| value(t, "READY=").is_some()).await;
        for name in ["GH_TOKEN=", "GITHUB_TOKEN="] {
            assert_eq!(value(&seen, name).as_deref(), Some("unset"), "{seen}");
        }
        assert_eq!(args(&seen)[..3], ["--mode", "plan", "--sandbox"]);
        let denied = rules(&written(&f, id, "settings.json"), "deny");
        for rule in ["write_file(*)", "command(*)", "read_url(*)"] {
            assert!(denied.contains(&rule.to_owned()), "{rule}: {denied:?}");
        }
        let inside = f.worktree.path().join("lib.rs");
        std::fs::write(&inside, "fn main() {}").unwrap();
        let link = f.worktree.path().join("link");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        for (path, wanted) in [(&inside, "allow"), (&link, "deny")] {
            let answer = asked_to_read(&f, id, path).await;
            assert_eq!(answer["decision"], wanted, "{path:?}");
        }
        assert_eq!(f.sessions.seat_reads_refused(id), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seats_state_comes_from_its_hooks() {
        let f = machine("0").await;
        let id = seated(&f).await.unwrap();
        f.shown(id, |t| value(t, "READY=").is_some()).await;
        let hooks = hooks_of(&f, id);
        let of = |event: &str| hooks[event][0]["command"].clone();
        let named = |event: &str| json!({"hookEventName": event, "conversationId": "one"});

        assert_eq!(
            posted(&of("PreInvocation"), named("PreInvocation")).await,
            "{}"
        );
        until("the seat to work", || {
            f.state(id) == Some(SessionState::Working)
        })
        .await;
        assert_eq!(posted(&of("Stop"), named("Stop")).await, "{}");
        until("the seat's turn to end", || {
            f.state(id) != Some(SessionState::Working)
        })
        .await;
        assert!(!f.state(id).unwrap().is_ended());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_idle_status_that_starts_after_the_prompt_ends_the_turn() {
        let f = machine("0").await;
        let id = seated(&f).await.unwrap();
        f.shown(id, |t| value(t, "READY=").is_some()).await;
        let prompt = &hooks_of(&f, id)["PreInvocation"][0]["command"];
        let status = &written(&f, id, "settings.json")["statusLine"]["command"];

        let prompted = json!({"hookEventName": "PreInvocation", "conversationId": "one"});
        posted(prompt, prompted).await;
        until("the seat to work", || {
            f.state(id) == Some(SessionState::Working)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        posted(status, json!({"agent_state": "idle", "session_id": "one"})).await;

        until("the seat's turn to end", || {
            f.state(id) != Some(SessionState::Working)
        })
        .await;
        assert!(!f.state(id).unwrap().is_ended());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seats_last_message_is_its_turns_text_and_a_missing_transcript_is_an_empty_one() {
        let f = machine("0").await;
        let id = seated(&f).await.unwrap();
        f.shown(id, |t| value(t, "READY=").is_some()).await;
        let hooks = hooks_of(&f, id);
        let of = |event: &str| hooks[event][0]["command"].clone();
        let answer = format!("The verdict.\n{}\nThe end.", "word ".repeat(400));
        let last = json!({
            "type": "PLANNER_RESPONSE",
            "source": "MODEL",
            "status": "DONE",
            "content": answer,
        });
        let told = f.data.path().join("transcript_full.jsonl");
        std::fs::write(&told, format!("{}\n{last}\n", json!({"type": "USER"}))).unwrap();
        let missing = f.data.path().join("none").join("transcript_full.jsonl");

        for (turn, transcript, message) in [(1, told, answer.as_str()), (2, missing, "")] {
            let named = |event: &str| {
                json!({
                    "hookEventName": event,
                    "conversationId": "one",
                    "transcriptPath": transcript,
                })
            };
            posted(&of("PreInvocation"), named("PreInvocation")).await;
            until("the seat to work", || {
                f.state(id) == Some(SessionState::Working)
            })
            .await;
            posted(&of("Stop"), named("Stop")).await;
            until("the seat's turn to end", || {
                f.turn_of(id).is_some_and(|held| held.turn == turn)
            })
            .await;

            let text = f.sessions.turn_text(id, turn).await.unwrap();
            assert_eq!(text.message, message, "turn {turn}");
            assert_eq!(text.api_error, None, "turn {turn}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_whose_council_file_is_gone_reads_nothing_after_a_restart() {
        let mut f = machine("0").await;
        let id = seated(&f).await.unwrap();
        f.shown(id, |t| value(t, "READY=").is_some()).await;
        let inside = f.worktree.path().join("lib.rs");
        std::fs::write(&inside, "fn main() {}").unwrap();
        assert_eq!(
            asked_to_read(&f, id, &inside).await,
            json!({"decision": "allow"})
        );
        std::fs::remove_file(folder_of(&f, id).join(COUNCIL)).unwrap();

        f.restart().await;

        for path in [inside.as_path(), Path::new("/etc/passwd")] {
            assert_eq!(
                asked_to_read(&f, id, path).await,
                json!({"decision": "deny", "reason": claude::SEAT_UNCHECKED}),
                "{path:?}"
            );
        }
        let noted_by_the_hook_alone = std::fs::read(seat_refusals(&folder_of(&f, id)));
        assert_eq!(noted_by_the_hook_alone.unwrap(), b"");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_does_not_start_where_antigravitys_version_cannot_be_read() {
        let f = machine("0").await;
        let silent = STAND_IN.replace("echo 1.6.4", "echo unknown");
        assert_ne!(silent, STAND_IN);
        std::fs::write(f.data.path().join("agy.sh"), silent).unwrap();

        let refused = seated(&f).await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(said, "Antigravity's version could not be read.");
        assert!(f.sessions.antigravity_factory_ready().await.is_err());
        f.assert_nothing_left(&f.sessions, ProjectId::random());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_does_not_start_where_antigravity_is_signed_out_or_unchecked() {
        for signed_in in ["1", "7"] {
            let f = machine(signed_in).await;

            let refused = seated(&f).await;

            let Err(SessionError::Refused(said)) = refused else {
                panic!("{refused:?}");
            };
            assert!(said.contains("signed in on"), "{said}");
            assert!(f.sessions.antigravity_factory_ready().await.is_err());
            f.assert_nothing_left(&f.sessions, ProjectId::random());
        }
        let f = machine("0").await;
        assert!(f.sessions.antigravity_factory_ready().await.is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_branch_that_commits_antigravity_hooks_starts_no_seat() {
        let f = machine("0").await;
        let hooks = f.worktree.path().join(".agents/hooks.json");
        std::fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        std::fs::write(hooks, "{}").unwrap();

        let refused = seated(&f).await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("{refused:?}");
        };
        assert!(said.contains(".agents/hooks.json"), "{said}");
        f.assert_nothing_left(&f.sessions, ProjectId::random());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_is_never_resumed() {
        let f = machine("0").await;
        let id = seated(&f).await.unwrap();
        let resume = Resume {
            provider: Provider::Antigravity,
            ..resume_of(WorkspaceId::random(), id)
        };

        let refused = resumed_seat(&f.sessions.inner, f.worktree.path(), &resume).await;

        let Err(SessionError::Refused(said)) = refused else {
            panic!("an Antigravity seat was resumed");
        };
        assert_eq!(said, "an Antigravity council seat cannot be resumed.");
        let manual = Resume {
            from: SessionId::random(),
            ..resume
        };
        let allowed = resumed_seat(&f.sessions.inner, f.worktree.path(), &manual).await;
        assert!(matches!(allowed, Ok(None)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_whose_workspace_was_archived_is_still_never_resumed() {
        let mut f = machine("0").await;
        let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
        let id = seated_in(&f, workspace, project).await.unwrap();
        let own = folder(&f.sessions_dir(), id);
        f.sessions.end_factory(workspace).await.unwrap();
        f.archive(workspace, project, true);
        until("the seat's folder to go", || !own.exists()).await;
        let resume = Resume {
            provider: Provider::Antigravity,
            ..resume_of(workspace, id)
        };

        for restarted in [false, true] {
            if restarted {
                f.restart().await;
                tokio::time::sleep(SWEEP_EVERY * 2).await;
            }
            let refused = resumed_seat(&f.sessions.inner, f.worktree.path(), &resume).await;

            let Err(SessionError::Refused(said)) = refused else {
                panic!("restarted: {restarted}, a swept Antigravity seat was resumed");
            };
            assert_eq!(said, "an Antigravity council seat cannot be resumed.");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_seat_that_cannot_be_marked_does_not_start() {
        let f = machine("0").await;
        std::fs::write(f.data.path().join("agy"), "").unwrap();

        let refused = seated(&f).await;

        assert!(
            matches!(refused, Err(SessionError::Io { .. })),
            "{refused:?}"
        );
        f.assert_nothing_left(&f.sessions, ProjectId::random());
    }

    #[test]
    fn a_follow_ups_path_is_the_one_an_antigravity_seats_settings_allow() {
        let data = tempfile::tempdir().unwrap();
        let real = data.path().canonicalize().unwrap().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = data.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        assert_eq!(messages_home(link, Provider::Antigravity).unwrap(), real);
    }
}

fn seat(project: ProjectId) -> CouncilStart {
    CouncilStart {
        provider: Provider::Claude,
        project,
        lens: Some(CouncilLens::Correctness),
        label: "correctness".into(),
        model: SEAT_MODEL.into(),
        effort: EFFORT.into(),
        account: None,
        added: None,
        repo: None,
    }
}

fn member(project: ProjectId) -> CouncilStart {
    CouncilStart {
        lens: None,
        label: "Member 01".into(),
        ..seat(project)
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .map(|i| args[i + 1].clone())
}

async fn start_seat(f: &Fx, workspace: WorkspaceId, project: ProjectId) -> SessionId {
    f.sessions
        .start_council_session(
            workspace,
            f.worktree.path(),
            seat(project),
            Fx::message(SEAT_LINE),
        )
        .await
        .unwrap()
}

fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
}

fn rules(settings: &serde_json::Value, key: &str) -> Vec<String> {
    settings["permissions"][key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rule| rule.as_str().map(str::to_owned))
        .collect()
}

async fn ended(f: &Fx, id: SessionId) -> Option<SessionState> {
    until("the seat to end", || {
        f.state(id).is_some_and(SessionState::is_ended)
    })
    .await;
    f.state(id)
}

#[test]
fn a_refusal_the_check_noted_in_its_own_file_is_counted_with_the_daemons() {
    let kept = tempfile::tempdir().unwrap();
    let folder = kept.path().join("seat");
    std::fs::create_dir(&folder).unwrap();
    let by_check = kept.path().join("by-check");
    note_refusal(&seat_refusals(&folder)).unwrap();
    assert_eq!(all_refusals_in(&folder), 1);
    let named = folder.join(SEAT_REFUSALS_OF_CHECK);
    std::fs::write(named, by_check.as_os_str().as_bytes()).unwrap();
    std::fs::write(&by_check, "").unwrap();
    assert_eq!(all_refusals_in(&folder), 1);
    note_refusal(&by_check).unwrap();
    note_refusal(&by_check).unwrap();
    assert_eq!(all_refusals_in(&folder), 3);
}

#[test]
fn a_check_whose_own_file_is_no_plain_file_counts_as_refused() {
    let kept = tempfile::tempdir().unwrap();
    let folder = kept.path().join("seat");
    std::fs::create_dir(&folder).unwrap();
    let by_check = kept.path().join("by-check");
    let named = folder.join(SEAT_REFUSALS_OF_CHECK);
    std::fs::write(&named, by_check.as_os_str().as_bytes()).unwrap();
    assert_eq!(all_refusals_in(&folder), u32::MAX);
    let empty = kept.path().join("empty");
    std::fs::write(&empty, "").unwrap();
    std::os::unix::fs::symlink(&empty, &by_check).unwrap();
    assert_eq!(all_refusals_in(&folder), u32::MAX);
    std::fs::remove_file(&by_check).unwrap();
    std::fs::create_dir(&by_check).unwrap();
    assert_eq!(all_refusals_in(&folder), u32::MAX);
    std::fs::remove_file(&named).unwrap();
    std::fs::create_dir(&named).unwrap();
    assert_eq!(all_refusals_in(&folder), u32::MAX);
}

#[tokio::test]
async fn a_seats_refusals_file_is_made_empty_and_this_users_only_when_it_starts() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = Fx::new(SEAT_SCRIPT).await;

    let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;

    let path = seat_refusals(&folder(&f.sessions_dir(), id));
    let made = std::fs::metadata(&path).unwrap();
    assert_eq!(made.permissions().mode() & 0o777, 0o600);
    assert_eq!(made.len(), 0);
    assert_eq!(f.sessions.seat_reads_refused(id), 0);
    note_refusal(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SEAT_REFUSAL);
}

#[tokio::test]
async fn a_seat_starts_read_only_on_its_own_model_with_no_github_token_hub_or_lessons() {
    let f = Fx::new(SEAT_SCRIPT).await;
    let project = ProjectId::random();

    let id = start_seat(&f, WorkspaceId::random(), project).await;

    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let args = args(&seen);
    assert_eq!(
        flag(&args, "--model").as_deref(),
        Some(SEAT_MODEL),
        "{args:?}"
    );
    assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
    assert_eq!(
        flag(&args, "--tools").as_deref(),
        Some("Read,Grep,Glob"),
        "{args:?}"
    );
    assert_eq!(
        flag(&args, "--setting-sources").as_deref(),
        Some(""),
        "{args:?}"
    );
    assert!(
        args.contains(&"--dangerously-skip-permissions".to_owned()),
        "{args:?}"
    );
    for absent in ["--add-dir", "--plugin-dir", "--append-system-prompt"] {
        assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
    }
    assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
    assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
    assert!(
        value(&seen, "FOUNDRY_GIT_TOKEN=").is_none_or(|v| v.is_empty()),
        "{seen}"
    );
    assert!(!seen.contains(TOKEN), "{seen}");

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
    let curl = f.sessions_dir().join(format!("{id}.curl"));
    assert_eq!(
        settings["hooks"]["PreToolUse"],
        claude::council_settings_json(&curl, &seat_refusals(&folder(&f.sessions_dir(), id)))["hooks"]
            ["PreToolUse"],
        "{settings}"
    );
    assert!(
        !crate::skills::folder(f.data.path(), id)
            .join("lessons")
            .exists()
    );
    let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
    assert_eq!(typed, SEAT_LINE);
    assert_eq!(f.sessions.is_factory(id), Some(project));
    assert!(f.sessions.is_gate_session(id));
}

#[tokio::test]
async fn a_council_member_starts_read_only_and_is_held_to_a_seats_reads() {
    let f = Fx::new(SEAT_SCRIPT).await;
    let id = f
        .sessions
        .start_council_session(
            WorkspaceId::random(),
            f.worktree.path(),
            member(ProjectId::random()),
            Fx::message(SEAT_LINE),
        )
        .await
        .unwrap();

    let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    let args = args(&seen);
    for (name, wanted) in [("--tools", "Read,Grep,Glob"), ("--setting-sources", "")] {
        assert_eq!(flag(&args, name).as_deref(), Some(wanted), "{args:?}");
    }
    for name in ["GH_TOKEN=", "GITHUB_TOKEN="] {
        assert_eq!(value(&seen, name).as_deref(), Some(""), "{seen}");
    }
    assert!(!seen.contains(TOKEN), "{seen}");
    assert_eq!(
        settings_of(&f, id)["hooks"]["PreToolUse"],
        claude::council_settings_json(
            &f.sessions_dir().join(format!("{id}.curl")),
            &seat_refusals(&folder(&f.sessions_dir(), id)),
        )["hooks"]["PreToolUse"],
    );

    let inside = f.worktree.path().join("lib.rs");
    std::fs::write(&inside, "fn main() {}").unwrap();
    let link = f.worktree.path().join("link");
    std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
    for (tool, path, wanted) in [
        ("Read", inside.as_path(), ALLOW),
        ("Read", Path::new("/etc/passwd"), DENY),
        ("Read", link.as_path(), DENY),
        ("Write", inside.as_path(), DENY),
    ] {
        let input = serde_json::json!({"file_path": path});
        let answer = asked(&f, id, tool, input, Duration::ZERO).await;
        assert!(
            answer.body.contains(wanted),
            "{tool} {path:?}: {}",
            answer.body
        );
    }
    assert_eq!(f.sessions.seat_reads_refused(id), 3);
}

#[tokio::test]
async fn a_seats_read_inside_its_worktree_is_allowed_and_one_outside_is_denied_and_counted() {
    let f = Fx::new(READS).await;
    let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;

    let seen = f.shown(id, |t| t.contains("outside-done")).await;

    let (inside, outside) = seen.split_once("inside-done").unwrap();
    assert!(inside.contains(ALLOW), "{seen}");
    assert!(!inside.contains(DENY), "{seen}");
    assert!(outside.contains(DENY), "{seen}");
    assert!(outside.contains("/etc/passwd is outside"), "{seen}");
    assert_eq!(f.sessions.seat_reads_refused(id), 1);
}

#[tokio::test]
async fn a_seat_reads_its_own_message_files_in_its_session_folder() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    let messages = folder(&f.sessions_dir(), id).join(MESSAGES);
    std::fs::create_dir_all(&messages).unwrap();
    let file = messages.join("brief.md");
    std::fs::write(&file, "the brief").unwrap();

    let answer = asked(
        &f,
        id,
        "Read",
        serde_json::json!({"file_path": file}),
        Duration::ZERO,
    )
    .await;

    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(ALLOW), "{}", answer.body);
    assert_eq!(f.sessions.seat_reads_refused(id), 0);
}

#[tokio::test]
async fn a_daemon_that_adopts_a_seat_still_answers_its_reads() {
    let mut f = Fx::new(AFTER_RESTART).await;
    let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
    f.shown(id, |t| t.contains("before-restart")).await;

    f.restart().await;
    f.type_keys(id, b"\n".to_vec()).await;

    let seen = f.shown(id, |t| t.contains("after-restart")).await;
    let (refused, globbed) = seen.split_once("refused-done").unwrap();
    assert!(refused.contains("/etc/passwd is outside"), "{seen}");
    assert!(globbed.contains(ALLOW), "{seen}");
    assert!(!globbed.contains(DENY), "{seen}");
    assert_eq!(f.sessions.seat_reads_refused(id), 1);
    assert!(f.sessions.is_gate_session(id));
}

#[tokio::test]
async fn a_read_refused_before_a_restart_is_still_counted_after_it() {
    let mut f = Fx::new(ACROSS_A_RESTART).await;
    let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
    f.shown(id, |t| t.contains("before-restart")).await;
    assert_eq!(f.sessions.seat_reads_refused(id), 1);

    f.restart().await;
    assert_eq!(f.sessions.seat_reads_refused(id), 1);
    f.type_keys(id, b"\n".to_vec()).await;

    let seen = f.shown(id, |t| t.contains("after-restart")).await;
    assert!(seen.contains("/etc/hostname is outside"), "{seen}");
    assert_eq!(f.sessions.seat_reads_refused(id), 2);
}

#[tokio::test]
async fn a_refusal_count_that_cannot_be_read_is_the_most_there_is() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
    let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
    f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    assert_eq!(f.sessions.seat_reads_refused(id), 0);

    let refusals = seat_refusals(&folder(&f.sessions_dir(), id));
    std::fs::remove_file(&refusals).unwrap();
    std::fs::create_dir(&refusals).unwrap();

    assert_eq!(f.sessions.seat_reads_refused(id), u32::MAX);
}

const IDLE_SEAT: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

struct Answer {
    status: axum::http::StatusCode,
    body: String,
    after: Duration,
}

async fn asked(
    f: &Fx,
    id: SessionId,
    tool: &str,
    input: serde_json::Value,
    ago: Duration,
) -> Answer {
    let inner = f.sessions.inner.clone();
    let live = inner.live(id).unwrap();
    let started = Instant::now().checked_sub(ago).unwrap();
    let call = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input,
    });
    let response = crate::sessions::hooks::answered(
        inner,
        live,
        crate::sessions::state::Hook::PreToolUse,
        call,
        started,
    )
    .await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Answer {
        status,
        body: String::from_utf8(body.to_vec()).unwrap(),
        after: started.elapsed(),
    }
}

async fn idle_seat(f: &Fx) -> SessionId {
    let id = start_seat(f, WorkspaceId::random(), ProjectId::random()).await;
    f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    id
}

fn check_gives_up() -> Duration {
    Duration::from_secs(claude::SEAT_CHECK_SECONDS)
}

#[tokio::test]
async fn a_valid_read_is_allowed_before_the_check_gives_up_while_the_store_takes_no_write() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    {
        let store = f.store.lock().unwrap();
        store.fail(Op::Apply("session"), usize::MAX);
        store.fail(Op::ApplyFactory, usize::MAX);
    }

    let answer = asked(
        &f,
        id,
        "Read",
        serde_json::json!({"file_path": "src/lib.rs"}),
        Duration::from_millis(2800),
    )
    .await;

    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(ALLOW), "{}", answer.body);
    assert!(answer.after < check_gives_up(), "{:?}", answer.after);
    assert_eq!(f.sessions.seat_reads_refused(id), 0);
}

#[tokio::test]
async fn a_read_outside_is_refused_and_counted_while_the_store_takes_no_write() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    {
        let store = f.store.lock().unwrap();
        store.fail(Op::Apply("session"), usize::MAX);
        store.fail(Op::ApplyFactory, usize::MAX);
    }

    let answer = asked(
        &f,
        id,
        "Read",
        serde_json::json!({"file_path": "/etc/passwd"}),
        Duration::from_millis(2800),
    )
    .await;

    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(DENY), "{}", answer.body);
    assert!(answer.after < check_gives_up(), "{:?}", answer.after);
    assert_eq!(f.sessions.seat_reads_refused(id), 1);
}

#[tokio::test]
async fn a_stop_after_a_read_answered_before_it_was_recorded_leaves_the_seat_at_rest() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    {
        let store = f.store.lock().unwrap();
        store.fail(Op::Apply("session"), usize::MAX);
        store.fail(Op::ApplyFactory, usize::MAX);
    }
    let answer = asked(
        &f,
        id,
        "Read",
        serde_json::json!({"file_path": "src/lib.rs"}),
        Duration::from_millis(3800),
    )
    .await;
    assert!(answer.body.contains(ALLOW), "{}", answer.body);
    assert!(!f.sessions.at_rest(id));
    f.store.lock().unwrap().clear_faults();

    let inner = f.sessions.inner.clone();
    let live = inner.live(id).unwrap();
    let stopped = crate::sessions::hooks::answered(
        inner,
        live,
        crate::sessions::state::Hook::Stop,
        serde_json::json!({"hook_event_name": "Stop", "background_tasks": []}),
        Instant::now(),
    )
    .await;
    assert_eq!(stopped.status(), axum::http::StatusCode::NO_CONTENT);
    tokio::time::sleep(Duration::from_secs(3)).await;

    assert!(f.sessions.at_rest(id));
}

#[tokio::test]
async fn a_wildcard_check_that_runs_out_of_time_is_refused_in_time_and_not_counted() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    std::fs::create_dir_all(f.worktree.path().join("crate/tests")).unwrap();

    let answer = asked(
        &f,
        id,
        "Glob",
        serde_json::json!({"pattern": "**/tests/*.rs"}),
        check_gives_up() - Duration::from_millis(500),
    )
    .await;

    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(answer.body.contains(DENY), "{}", answer.body);
    assert!(
        answer.body.contains("took too long to check"),
        "{}",
        answer.body
    );
    assert!(answer.after < check_gives_up(), "{:?}", answer.after);
    assert_eq!(f.sessions.seat_reads_refused(id), 0);
}

#[tokio::test]
async fn a_refusal_answered_after_the_check_gave_up_adds_no_line_to_the_refusals() {
    let f = Fx::new(IDLE_SEAT).await;
    let id = idle_seat(&f).await;
    let outside = serde_json::json!({"file_path": "/etc/passwd"});

    let late = asked(&f, id, "Read", outside.clone(), check_gives_up()).await;
    assert!(late.body.contains(DENY), "{}", late.body);
    assert_eq!(f.sessions.seat_reads_refused(id), 0);

    let in_time = asked(&f, id, "Read", outside, Duration::ZERO).await;
    assert!(in_time.body.contains(DENY), "{}", in_time.body);
    assert_eq!(f.sessions.seat_reads_refused(id), 1);
}

#[tokio::test]
async fn ending_one_seat_leaves_the_gate_session_and_the_other_seat_running() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
    let workspace = WorkspaceId::random();
    let project = ProjectId::random();
    let gate = f
        .sessions
        .start_gate_session(
            workspace,
            f.worktree.path(),
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
            },
            f.line(),
        )
        .await
        .unwrap();
    let one = start_seat(&f, workspace, project).await;
    let two = start_seat(&f, workspace, project).await;
    for id in [gate, one, two] {
        f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
    }

    f.sessions.end_factory_session(one).await.unwrap();

    assert_eq!(ended(&f, one).await, Some(SessionState::Finished));
    tokio::time::sleep(Duration::from_millis(200)).await;
    for id in [gate, two] {
        assert!(
            !f.state(id).is_some_and(SessionState::is_ended),
            "{:?}",
            f.state(id)
        );
    }
    let mut running = vec![gate, two];
    running.sort();
    assert_eq!(f.sessions.factory_sessions(project), running);
}

#[tokio::test]
async fn a_begin_looks_among_the_sessions_but_the_seats() {
    let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
    let workspace = WorkspaceId::random();
    let project = ProjectId::random();
    let seat = start_seat(&f, workspace, project).await;
    f.shown(seat, |t| value(t, "PROMPT=").is_some()).await;

    assert_eq!(f.sessions.factory_sessions(project), [seat]);
    assert!(f.sessions.factory_sessions_but_seats(project).is_empty());

    let gate = f
        .sessions
        .start_gate_session(
            workspace,
            f.worktree.path(),
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
            },
            f.line(),
        )
        .await
        .unwrap();
    f.shown(gate, |t| value(t, "PROMPT=").is_some()).await;

    assert_eq!(f.sessions.factory_sessions_but_seats(project), [gate]);
    assert!(
        f.sessions
            .factory_sessions_but_seats(ProjectId::random())
            .is_empty()
    );
    let mut both = vec![seat, gate];
    both.sort();
    assert_eq!(f.sessions.factory_sessions(project), both);
}

#[tokio::test]
async fn ending_a_session_the_daemon_does_not_know_is_not_an_error() {
    let f = Fx::new("- wait_input\n").await;

    f.sessions
        .end_factory_session(SessionId::random())
        .await
        .unwrap();

    assert_eq!(f.sessions.seat_reads_refused(SessionId::random()), 0);
}

fn factory_settings(model: &str, effort: &str) -> FactorySettings {
    FactorySettings {
        model: model.into(),
        effort: effort.into(),
        ..FactorySettings::default()
    }
}

#[test]
fn every_seat_of_the_list_starts_on_its_own_agent_under_its_own_name() {
    use foundry_proto::settings::{CouncilSettings, LensSeat, SeatAgent};
    let on = |lens, provider| LensSeat {
        lens,
        seat: CouncilSeat {
            agent: Some(SeatAgent {
                provider,
                model: "a-model".into(),
                effort: Some("low".into()),
            }),
            ..CouncilSeat::default()
        },
    };
    let settings = SharedSettings {
        factory: Some(factory_settings("opus", "high")),
        council: CouncilSettings::of(vec![
            on(CouncilLens::ShippingRisk, Provider::Grok),
            LensSeat {
                lens: CouncilLens::Intent,
                seat: CouncilSeat::default(),
            },
            on(CouncilLens::ShippingRisk, Provider::Codex),
        ]),
        ..SharedSettings::default()
    };

    let starts = CouncilStart::for_seats(ProjectId::random(), &settings);
    let said: Vec<_> = starts
        .iter()
        .map(|start| (start.label.as_str(), start.provider, start.model.as_str()))
        .collect();

    assert_eq!(
        said,
        [
            ("shipping_risk 1", Provider::Grok, "a-model"),
            ("intent", Provider::Claude, "opus"),
            ("shipping_risk 2", Provider::Codex, "a-model"),
        ]
    );
}

#[test]
fn a_seat_with_no_model_of_its_own_takes_the_fleets_whatever_its_project_sets() {
    let project = ProjectId::random();
    let own = foundry_proto::factory::ProjectFactory {
        model: "sonnet".into(),
        effort: "low".into(),
        ..Default::default()
    };
    let settings = SharedSettings {
        factory: Some(factory_settings("opus", "high")),
        project_factory: [(project, own)].into(),
        ..SharedSettings::default()
    };
    let starts = CouncilStart::for_seats(project, &settings);
    assert!(!starts.is_empty());
    for start in starts {
        assert_eq!((&*start.model, &*start.effort), ("opus", "high"));
    }
}

#[test]
fn a_seat_with_its_model_and_effort_set_runs_on_both() {
    let project = ProjectId::random();
    let mut settings = SharedSettings {
        factory: Some(factory_settings("opus", "high")),
        ..SharedSettings::default()
    };
    settings.council = settings.council.clone().with(
        foundry_proto::settings::CouncilLens::ShippingRisk,
        CouncilSeat {
            agent: None,
            codex: None,
            model: Some("sonnet".into()),
            effort: Some("low".into()),
            account: None,
        },
    );

    let start = CouncilStart::for_seat(project, CouncilLens::ShippingRisk, &settings);

    assert_eq!(start.project, project);
    assert_eq!(start.lens, Some(CouncilLens::ShippingRisk));
    assert_eq!(
        (start.model.as_str(), start.effort.as_str()),
        ("sonnet", "low")
    );
}

#[test]
fn a_seat_with_only_a_model_takes_its_effort_from_the_factory() {
    let mut settings = SharedSettings {
        factory: Some(factory_settings("opus", "medium")),
        ..SharedSettings::default()
    };
    settings.council = settings.council.clone().with(
        foundry_proto::settings::CouncilLens::Intent,
        CouncilSeat {
            agent: None,
            codex: None,
            model: Some("sonnet".into()),
            effort: None,
            account: None,
        },
    );

    let start = CouncilStart::for_seat(ProjectId::random(), CouncilLens::Intent, &settings);

    assert_eq!(start.lens, Some(CouncilLens::Intent));
    assert_eq!(
        (start.model.as_str(), start.effort.as_str()),
        ("sonnet", "medium")
    );
}

#[test]
fn a_seat_with_neither_set_takes_both_from_the_factory_or_its_defaults() {
    let mut settings = SharedSettings {
        factory: Some(factory_settings("haiku", "max")),
        ..SharedSettings::default()
    };
    settings.council = settings.council.clone().with(
        foundry_proto::settings::CouncilLens::ShippingRisk,
        CouncilSeat {
            agent: None,
            codex: None,
            model: Some("sonnet".into()),
            effort: Some("low".into()),
            account: None,
        },
    );

    let set = CouncilStart::for_seat(ProjectId::random(), CouncilLens::Correctness, &settings);
    settings.factory = None;
    let unset = CouncilStart::for_seat(ProjectId::random(), CouncilLens::Correctness, &settings);

    assert_eq!((set.model.as_str(), set.effort.as_str()), ("haiku", "max"));
    let defaults = FactorySettings::default();
    assert_eq!(
        (unset.model, unset.effort),
        (defaults.model, defaults.effort)
    );
}

mod named_accounts_and_added_lenses {
    use foundry_proto::factory::IdentityKey;
    use foundry_proto::ids::LensId;
    use foundry_proto::settings::{AddedLens, CouncilSettings, LensSeat};

    use super::*;

    #[test]
    fn a_seat_starts_with_its_account_and_its_added_lenss_question() {
        let added = AddedLens {
            id: LensId::random(),
            name: "Security".into(),
            question: "Can a stranger reach this?".into(),
        };
        let account = IdentityKey::new("org", "seat@example.com");
        let mut council = CouncilSettings::of(vec![
            LensSeat {
                lens: CouncilLens::Added(added.id),
                seat: CouncilSeat {
                    account: Some(account.clone()),
                    ..CouncilSeat::default()
                },
            },
            LensSeat {
                lens: CouncilLens::Intent,
                seat: CouncilSeat::default(),
            },
        ]);
        council.lenses = vec![added.clone()];
        let settings = SharedSettings {
            council,
            ..SharedSettings::default()
        };

        let starts = CouncilStart::for_seats(ProjectId::random(), &settings);

        assert_eq!(starts[0].account, Some(account));
        assert_eq!(starts[0].added, Some(added));
        assert_eq!((&starts[1].account, &starts[1].added), (&None, &None));
    }
}

mod its_transcript {
    use foundry_proto::factory::IdentityKey;
    use foundry_proto::ids::TerminalId;
    use foundry_proto::record::{AnyRecord, Record, Session, SessionAccount};

    use super::*;

    const CONVERSATION: &str = "conv-seat";
    const EIGHT_DAYS_MS: u64 = 8 * 24 * 60 * 60 * 1000;

    fn record(f: &Fx, id: SessionId) -> Record<Session> {
        f.store.lock().unwrap().session(id).unwrap().unwrap()
    }

    #[tokio::test]
    async fn a_seat_the_council_started_expires_and_its_transcript_stays() {
        let config = tempfile::tempdir().unwrap();
        let folder = config.path().join("projects").join("-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let transcript = folder.join(format!("{CONVERSATION}.jsonl"));
        let said = format!("{{\"type\":\"user\",\"sessionId\":\"{CONVERSATION}\"}}\n");
        std::fs::write(&transcript, &said).unwrap();
        let path = transcript.to_string_lossy().into_owned();
        let f = Fx::new(&format!(
            "
- hook: {{event: SessionStart, session_id: {CONVERSATION}, transcript_path: '{path}'}}
- wait_prompt
- hook: {{event: UserPromptSubmit, session_id: {CONVERSATION}, transcript_path: '{path}', prompt: go}}
- print: asked
- wait_input
"
        ))
        .await;
        let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
        f.shown(id, |t| t.contains("asked")).await;
        f.sessions.end_factory_session(id).await.unwrap();
        ended(&f, id).await;
        until("the seat to be closed", || {
            !lock(&f.sessions.inner.live).contains_key(&id)
        })
        .await;
        let held = record(&f, id);
        assert_eq!(held.body.review, None);
        let body = Session {
            terminal: TerminalId::random(),
            since: held.body.since.map(|since| since - EIGHT_DAYS_MS),
            conversation: Some(CONVERSATION.into()),
            transcript: Some(path),
            account: Some(SessionAccount {
                identity: IdentityKey::new("org", "a@example.com"),
                directory: config.path().to_string_lossy().into_owned(),
                past_gateway: false,
            }),
            ..held.body
        };
        f.store
            .lock()
            .unwrap()
            .write_own(|version| {
                AnyRecord::Session(Record {
                    owner: f.me,
                    version,
                    deleted: false,
                    body,
                })
            })
            .unwrap();

        f.sessions.expire_settled().await;

        assert!(record(&f, id).deleted);
        assert_eq!(std::fs::read_to_string(&transcript).unwrap(), said);
    }
}
