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
