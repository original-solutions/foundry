use super::*;

#[tokio::test]
async fn a_gate_begin_where_a_seat_already_runs_starts_the_gate_session_and_never_answers_with_the_seat()
 {
    let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "gate").await;
    let sessions = daemon.sessions.clone();
    let start = crate::sessions::factory::CouncilStart {
        provider: foundry_proto::factory::Provider::Claude,
        project,
        lens: Some(foundry_proto::settings::CouncilLens::Correctness),
        label: "correctness".into(),
        model: MODEL.into(),
        effort: "high".into(),
        account: None,
        added: None,
        repo: None,
    };
    let first = crate::factory::messages::Message {
        line: "Review the change.".into(),
        body: None,
    };
    let seat = daemon
        .workspaces
        .start_in(workspace, move |worktree| async move {
            Ok::<_, ApiError>(
                sessions
                    .start_council_session(workspace, &worktree, start, first)
                    .await?,
            )
        })
        .await
        .unwrap_or_else(|e| panic!("{}", e.into_response().status()));
    daemon.until_session(seat, SessionState::Idle).await;

    let reply = carried(
        &daemon,
        &format!("/api/workspaces/{workspace}/factory/session"),
        Some(serde_json::json!({
            "project": project,
            "model": MODEL,
            "effort": "high",
            "message": { "line": "Read the gate brief" },
        })),
    )
    .await;

    assert_eq!(reply.status, 201, "{}", reply.body);
    let gate: SessionId = reply.id();
    assert_ne!(gate, seat);
    assert!(daemon.sessions.is_gate_session(gate));
    assert_eq!(daemon.sessions.seat_reads_refused(seat), 0);
    assert!(
        daemon
            .sessions
            .factory_sessions_but_seats(project)
            .contains(&gate)
    );
}

mod seat_turn_that_failed {
    use foundry_proto::settings::CouncilLens;

    use super::seat_name::seated;
    use super::*;
    use crate::api::council_review::{CouncilHost, FailedTurn, LiveCouncil, Unsent};
    use crate::api::session_job::Look;

    async fn looked_at(
        council: &LiveCouncil,
        seat: SessionId,
        turn: u64,
    ) -> Result<Look, FailedTurn> {
        let mut looked = council.look(seat, turn).await;
        for _ in 0..400 {
            if looked != Ok(Look::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            looked = council.look(seat, turn).await;
        }
        looked
    }

    #[tokio::test]
    async fn a_live_seat_cut_off_by_a_server_error_takes_a_message_and_answers_in_its_next_turn() {
        let daemon = Daemon::new(
                "- hook: {event: SessionStart}\n- wait_prompt\n\
                 - hook: {event: StopFailure, error: server_error, last_assistant_message: \"half\"}\n\
                 - wait_prompt\n- stop: {last_assistant_message: \"the answer\"}\n- wait_input\n",
            )
            .await;
        let seat = seated(&daemon, CouncilLens::Correctness).await;
        let council = LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone());
        assert_eq!(
            looked_at(&council, seat, 1).await,
            Err(FailedTurn("server_error".into()))
        );
        assert_eq!(council.look(seat, 2).await, Ok(Look::Running));

        let carry_on = crate::factory::messages::Message {
            line: "Carry on.".into(),
            body: None,
        };
        let mut sent = council.send(seat, carry_on.clone()).await;
        for _ in 0..400 {
            if sent != Err(Unsent::Busy) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            sent = council.send(seat, carry_on.clone()).await;
        }

        assert_eq!(sent, Ok(()));
        assert_eq!(
            looked_at(&council, seat, 2).await,
            Ok(Look::Ended("the answer".into()))
        );
    }

    #[tokio::test]
    async fn the_live_council_says_why_a_seats_turn_failed() {
        let daemon = Daemon::new(
                "- hook: {event: StopFailure, error: server_error, last_assistant_message: \"half\"}\n- wait_input\n",
            )
            .await;
        let seat = seated(&daemon, CouncilLens::Correctness).await;
        let council = LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone());

        assert_eq!(
            looked_at(&council, seat, 1).await,
            Err(FailedTurn("server_error".into()))
        );
    }
}

mod antigravity_seat_asked_for_permission {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Stdio;

    use foundry_proto::settings::CouncilLens;
    use serde_json::{Value, json};

    use super::*;
    use crate::api::council_review::{CouncilHost, FailedTurn, LiveCouncil};
    use crate::api::session_job::Look;

    const STAND_IN: &str = r#"#!/bin/sh
case "$*" in
  *--version) echo 1.6.4; exit ;;
  *"login --status") exit 0 ;;
esac
exec cat
"#;

    async fn on_antigravity() -> Daemon {
        let mut daemon = Daemon::new("- wait_input\n").await;
        let data = tempfile::Builder::new()
            .prefix("fa")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let stand_in = data.path().join("agy.sh");
        std::fs::write(&stand_in, STAND_IN).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o700)).unwrap();
        let home = tempfile::tempdir().unwrap();
        let none = || Some(vec!["false".to_owned()]);
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let node = crate::daemon::build(crate::daemon::NodeConfig {
            home: data.path().to_path_buf(),
            port: addr.port(),
            secrets: daemon.secrets.clone(),
            exe: built("foundryd"),
            holder: built("foundry-holder"),
            claude_json: home.path().join(".claude.json"),
            gateway_url: None,
            gateway_keys: foundry_proto::factory::KeysMode::Static,
            clock: crate::clock::system(),
            sandbox: None,
            seams: crate::daemon::Seams {
                codex: none(),
                agy: Some(vec!["sh".into(), stand_in.to_string_lossy().into_owned()]),
                grok: none(),
                claude: none(),
                latest: None,
                installers: Some(crate::cli_install::Installers::stand_in(
                    &home.path().join("install.sh"),
                )),
                sign_in: none(),
                dialer: Some(daemon.dials.clone()),
                host_names: Some(Vec::new()),
                user_home: Some(home.path().to_path_buf()),
                tailscale: None,
                stop: Some(crate::sync::call::Stop::new(|| {})),
                gh: None,
                github: Some(Arc::new(github_sign_in_routes::Offline)),
            },
        })
        .await
        .unwrap();
        let served = node.app.clone();
        daemon.servers.push(tokio::spawn(async move {
            axum::serve(
                listener,
                served.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        }));
        daemon
            .servers
            .push(tokio::spawn(node.api.clone().place_waiting()));
        daemon.data = data;
        daemon._home = home;
        daemon.me = node.me;
        daemon.store = node.store;
        daemon.terminals = node.api.terminals.clone();
        daemon.workspaces = node.api.workspaces.clone();
        daemon.sessions = node.sessions;
        daemon.peers = node.peers;
        daemon.reader = node.gateway;
        daemon.addr = addr;
        daemon.placements = node.api.placements.clone();
        daemon.ui = node.ui;
        daemon
    }

    fn written(daemon: &Daemon, seat: SessionId, name: &str) -> Value {
        let folder = daemon.data.path().join("sessions").join(seat.to_string());
        serde_json::from_slice(&std::fs::read(folder.join(name)).unwrap()).unwrap()
    }

    async fn posted(command: &Value, payload: Value) {
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", command.as_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(payload.to_string().as_bytes())
            .await
            .unwrap();
        drop(stdin);
        assert!(child.wait().await.unwrap().success());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_live_seat_that_is_asked_for_permission_fails_its_turn_at_once() {
        let daemon = on_antigravity().await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "seat").await;
        let council = LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let start = crate::sessions::factory::CouncilStart {
            provider: foundry_proto::factory::Provider::Antigravity,
            project,
            lens: Some(CouncilLens::Correctness),
            label: "correctness".into(),
            model: MODEL.into(),
            effort: String::new(),
            account: None,
            added: None,
            repo: None,
        };
        let first = crate::factory::messages::Message {
            line: "Review the change.".into(),
            body: None,
        };
        let seat = council.start(workspace, start, first).await.unwrap();
        let hooks = written(&daemon, seat, ".agents/hooks.json")["foundry"].clone();
        let status = written(&daemon, seat, "settings.json")["statusLine"]["command"].clone();
        posted(
            &hooks["PreInvocation"][0]["command"],
            json!({"hookEventName": "PreInvocation", "conversationId": "one"}),
        )
        .await;
        daemon.until_session(seat, SessionState::Working).await;
        assert_eq!(council.look(seat, 1).await, Ok(Look::Running));
        tokio::time::sleep(Duration::from_millis(50)).await;

        posted(
            &status,
            json!({
                "agent_state": "tool_use",
                "session_id": "one",
                "tool_confirmation_pending": true,
            }),
        )
        .await;

        let mut looked = council.look(seat, 1).await;
        for _ in 0..200 {
            if looked != Ok(Look::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            looked = council.look(seat, 1).await;
        }
        let cause = "Antigravity asked for permission, and nobody answers in a seat.";
        assert_eq!(looked, Err(FailedTurn(cause.into())));
    }
}

mod seat_name {
    use foundry_proto::settings::CouncilLens;

    use super::*;
    use crate::api::council_review::{CouncilHost, LiveCouncil};
    use crate::test_log::Logged;

    pub(super) async fn seated(daemon: &Daemon, lens: CouncilLens) -> SessionId {
        labelled(daemon, lens, lens.as_str()).await
    }

    async fn labelled(daemon: &Daemon, lens: CouncilLens, label: &str) -> SessionId {
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "seat").await;
        let start = crate::sessions::factory::CouncilStart {
            project,
            lens: Some(lens),
            label: label.into(),
            model: MODEL.into(),
            effort: "high".into(),
            provider: foundry_proto::factory::Provider::Claude,
            account: None,
            added: None,
            repo: None,
        };
        let first = crate::factory::messages::Message {
            line: "Review the change.".into(),
            body: None,
        };
        LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone())
            .start(workspace, start, first)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_seats_record_is_named_by_its_lens() {
        for (lens, name) in [
            (CouncilLens::Correctness, "correctness"),
            (CouncilLens::ShippingRisk, "shipping risk"),
            (CouncilLens::Intent, "intent"),
        ] {
            let daemon = Daemon::new("- wait_input\n").await;
            let seat = seated(&daemon, lens).await;
            assert_eq!(
                session_record(&daemon, seat).body.name.as_deref(),
                Some(name)
            );
        }
    }

    #[tokio::test]
    async fn a_seat_that_shares_its_lens_is_named_by_its_number_too() {
        let daemon = Daemon::new("- wait_input\n").await;
        let seat = labelled(&daemon, CouncilLens::ShippingRisk, "shipping_risk 2").await;
        assert_eq!(
            session_record(&daemon, seat).body.name.as_deref(),
            Some("shipping risk 2")
        );
    }

    #[tokio::test]
    async fn a_seat_whose_name_cannot_be_written_still_starts() {
        let daemon = Daemon::new("- wait_input\n").await;
        let logged = Logged::default();
        let _capture = logged.capture();
        rusqlite::Connection::open(daemon.data.path().join("store.sqlite"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_name BEFORE UPDATE ON records
                     WHEN new.record LIKE '%shipping risk%'
                     BEGIN SELECT RAISE(ABORT, 'no name'); END;",
            )
            .unwrap();
        let seat = seated(&daemon, CouncilLens::ShippingRisk).await;
        assert_eq!(session_record(&daemon, seat).body.name, None);
        assert!(daemon.sessions.is_factory(seat).is_some());
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("a council seat could not be named")),
            "{warnings:?}"
        );
    }
}
