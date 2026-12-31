use foundry_proto::factory::KeysMode;

use super::*;
use crate::sessions::tests::issued_keys::{Keyed, NoGatewayReads, get_key, keyed};

const REVOKED: &str = "sessions cannot start: the gateway has revoked this machine";

async fn in_mode(f: &mut Fx, mode: KeysMode, secrets: Arc<dyn Secrets>) -> Keyed {
    f.server.abort();
    let _ = (&mut f.server).await;
    let keyed = keyed(mode, f.data.path());
    let sessions = f
        .again_using(Some(secrets))
        .with_session_keys(mode, keyed.keys.clone());
    drop(std::mem::replace(&mut f.sessions, sessions));
    f.server = serve(&f.listener, &f.sessions);
    keyed
}

async fn adopted(f: &mut Fx, mode: KeysMode, secrets: Arc<dyn Secrets>) -> Keyed {
    f.server.abort();
    let _ = (&mut f.server).await;
    let keyed = keyed(mode, f.data.path());
    let sessions = f
        .again_using(Some(secrets))
        .with_session_keys(mode, keyed.keys.clone());
    drop(std::mem::replace(&mut f.sessions, sessions));
    f.sessions.adopt().await;
    f.server = serve(&f.listener, &f.sessions);
    keyed
}

fn given(f: &Fx, id: SessionId) -> serde_json::Value {
    let given = f.sessions_dir().join(format!("{id}.given"));
    serde_json::from_str(&std::fs::read_to_string(given).unwrap()).unwrap()
}

#[tokio::test]
async fn a_factory_start_in_issued_mode_gives_gh_token_and_no_model_key() {
    let mut f = Fx::new(&format!(
        "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- print_env: GH_TOKEN\n- wait_input\n"
    ))
    .await;
    let secrets = f.secrets.clone();
    let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
    let seen = f.shown(id, |t| value(t, "GH_TOKEN=").is_some()).await;
    assert_eq!(value(&seen, "ANTHROPIC_AUTH_TOKEN=").as_deref(), Some(""));
    assert!(!seen.contains(&f.key), "{seen}");
    assert_eq!(keyed.issuer.issues(), 1);
    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(f.sessions_dir().join(format!("{id}.json"))).unwrap(),
    )
    .unwrap();
    assert!(settings["apiKeyHelper"].is_string(), "{settings}");
}

#[tokio::test]
async fn a_factory_session_adopted_in_issued_mode_holds_gh_token_and_no_model_key() {
    let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
    let secrets = f.secrets.clone();
    let before = in_mode(&mut f, KeysMode::Issued, secrets).await;
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the session to be idle", || {
        f.state(id) == Some(SessionState::Idle)
    })
    .await;

    let secrets = f.secrets.clone();
    let after = adopted(&mut f, KeysMode::Issued, secrets).await;

    assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
    assert!(
        !std::fs::read_to_string(f.sessions_dir().join(format!("{id}.given")))
            .unwrap()
            .contains(&f.key)
    );
    assert_eq!(before.issuer.issues(), 1);
    assert_eq!(before.issuer.revokes(), 0);
    assert_eq!(after.issuer.urls(), Vec::<String>::new());
    assert!(f.secrets.hidden().unwrap().contains(&TOKEN.to_owned()));
}

#[tokio::test]
async fn a_held_session_key_in_a_final_message_is_hidden() {
    let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
    let secrets = f.secrets.clone();
    let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
    let other = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;
    until("the other session to be idle", || {
        f.state(other) == Some(SessionState::Idle)
    })
    .await;
    let held = keyed.issuer.minted()[0].clone();
    f.rescript(&format!(
        "{IDLE}- stop: {{last_assistant_message: \"key {held} end\"}}\n- wait_input\n"
    ));
    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    f.until_turn(id, 1, 0).await;

    assert_eq!(keyed.issuer.issues(), 2);
    assert_eq!(
        f.sessions.turn_text(id, 1).await.unwrap().message,
        "key *** end"
    );
}

#[tokio::test]
async fn a_store_that_cannot_read_the_gateway_keys_still_starts_a_factory_session() {
    let mut f = Fx::new(&format!(
        "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- wait_input\n"
    ))
    .await;
    let secrets = Arc::new(NoGatewayReads(f.secrets.clone()));
    let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    let seen = f
        .shown(id, |t| value(t, "ANTHROPIC_AUTH_TOKEN=").is_some())
        .await;
    assert_eq!(value(&seen, "ANTHROPIC_AUTH_TOKEN=").as_deref(), Some(""));
    assert_eq!(keyed.issuer.issues(), 1);
}

#[tokio::test]
async fn a_refused_issue_ends_a_factory_start_as_a_missing_gateway_key_does() {
    let mut f = Fx::new("- wait_input\n").await;
    let secrets = f.secrets.clone();
    let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
    keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

    let error = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(ProjectId::random()),
            f.line(),
        )
        .await
        .unwrap_err();

    let SessionError::Refused(said) = error else {
        panic!("{error:?}");
    };
    assert_eq!(said, REVOKED);
    assert_eq!(f.session_records(), 0);
    let left = std::fs::read_dir(f.sessions_dir())
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    assert_eq!(left, 0);
}

mod a_factory_attempt_resumed {
    use foundry_proto::factory::RunId;

    use super::*;
    use crate::sessions::FactoryResumed;

    fn attempt(n: u32) -> RunId {
        RunId::new("acme/widgets", 2007, n).unwrap()
    }

    async fn restore_panics(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    fn curl_token(f: &Fx, id: SessionId) -> String {
        let config = std::fs::read_to_string(f.sessions_dir().join(format!("{id}.curl"))).unwrap();
        let after = config.split("Bearer ").nth(1).unwrap();
        after.split('"').next().unwrap().to_owned()
    }

    fn key_route(f: &Fx, id: SessionId) -> String {
        format!(
            "http://127.0.0.1:{}/hooks/{id}/key",
            f.listener.local_addr().unwrap().port()
        )
    }

    #[tokio::test]
    async fn the_new_attempt_gets_its_own_issued_key_helper_and_key_route() {
        let mut f = Fx::new("").await;
        let transcript = f.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        f.rescript(&format!(
            "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}
- wait_input
- exit: 0
",
            transcript.to_string_lossy()
        ));
        let secrets = f.secrets.clone();
        let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
        let project = ProjectId::random();
        let old = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                FactoryStart {
                    run: Some(attempt(1)),
                    ..f.start_for(project)
                },
                f.line(),
            )
            .await
            .unwrap();
        until("the old attempt's conversation", || {
            f.store
                .lock()
                .unwrap()
                .session(old)
                .unwrap()
                .is_some_and(|r| r.body.conversation.is_some())
        })
        .await;
        f.type_keys(old, b"\n".to_vec()).await;
        until("the old attempt to end", || {
            f.state(old).is_some_and(SessionState::is_ended)
        })
        .await;
        until("the old attempt's one revoke", || {
            keyed.issuer.revokes() == 1
        })
        .await;
        assert_eq!(keyed.issuer.issued_for(), [old.to_string()]);
        assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
        f.rescript(&format!("{IDLE}- wait_input\n"));

        let worktree = f.worktree.path().to_path_buf();
        let outcome = f
            .sessions
            .resume_factory(old, attempt(2), restore_panics, |resume| {
                let (f, worktree) = (&f, worktree.clone());
                async move {
                    f.sessions
                        .start_factory_resumed(
                            &worktree,
                            &resume,
                            FactoryStart {
                                run: Some(attempt(2)),
                                ..f.start_for(project)
                            },
                            Fx::message("carry on"),
                            None,
                        )
                        .await
                }
            })
            .await
            .unwrap();

        let FactoryResumed::Started { session: id, .. } = outcome else {
            panic!("{outcome:?}");
        };
        assert_ne!(id, old);
        let record = f.store.lock().unwrap().session(id).unwrap().unwrap();
        assert_eq!(record.body.resumed_from, Some(old));
        assert_eq!(record.body.run, Some(attempt(2)));
        assert_eq!(keyed.issuer.issued_for(), [old.to_string(), id.to_string()]);
        let keycurl = f.sessions_dir().join(format!("{id}.keycurl"));
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(f.sessions_dir().join(format!("{id}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(
            settings["apiKeyHelper"],
            format!(
                "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
                crate::sessions::claude::shell_quote(&keycurl.to_string_lossy())
            )
        );
        let token = curl_token(&f, id);
        let text = std::fs::read_to_string(&keycurl).unwrap();
        assert!(
            text.contains(&format!("header = \"Authorization: Bearer {token}\"")),
            "{text}"
        );
        assert!(
            text.contains(&format!("url = \"{}\"", key_route(&f, id))),
            "{text}"
        );
        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 2);
        assert_eq!(
            get_key(key_route(&f, id), Some(token)).await,
            (200, minted[1].clone())
        );
        assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
    }
}
