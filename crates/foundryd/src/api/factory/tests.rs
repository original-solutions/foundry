use super::*;

mod the_copy_after_a_save {
    use std::time::Duration;

    use super::*;

    const KEY: SettingKey = SettingKey::ProjectFactory(ProjectId(uuid::Uuid::from_u128(7)));
    const LOOKED: Duration = Duration::from_millis(500);
    const LONG: Duration = Duration::from_secs(60);

    fn stamp(seq: u64) -> Stamp {
        Stamp {
            seq,
            by: MachineId(uuid::Uuid::from_u128(1)),
        }
    }

    fn copy_at(seq: u64) -> SharedSettings {
        SharedSettings {
            seq,
            stamps: [(StampKey::Setting(KEY), stamp(seq))].into(),
            ..SharedSettings::default()
        }
    }

    fn store_in(dir: &tempfile::TempDir) -> Arc<Mutex<Store>> {
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert!(store.apply_settings(copy_at(1)).unwrap());
        Arc::new(Mutex::new(store))
    }

    #[tokio::test]
    async fn a_wait_for_the_copy_reads_the_settings_again_only_when_the_store_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let keys = [KEY];
        let wait = copy_since(&store, &keys, stamp(2), LONG);
        tokio::pin!(wait);
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

        let unannounced = serde_json::to_string(&copy_at(2)).unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute("UPDATE settings SET seq = 2, settings = ?1", [&unannounced])
            .unwrap();
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

        assert!(lock(&store).apply_settings(copy_at(3)).unwrap());
        let held = tokio::time::timeout(LONG / 2, wait).await.unwrap();
        assert_eq!(held, Some(copy_at(3)));
    }

    #[tokio::test]
    async fn a_wait_ends_at_its_limit_when_the_copy_that_came_is_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let keys = [KEY];
        let wait = copy_since(&store, &keys, stamp(3), LOOKED * 2);
        tokio::pin!(wait);
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);
        assert!(lock(&store).apply_settings(copy_at(2)).unwrap());
        assert_eq!(wait.await, None);
    }
}

mod factory_build_session {
    use super::*;

    fn body(run: Option<&str>) -> Bytes {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "login": "rawphp",
            "model": "opus",
            "effort": "high",
            "message": {"line": "/factory-build o/r#5"},
        });
        if let Some(run) = run {
            body["run"] = run.into();
        }
        Bytes::from(body.to_string())
    }

    #[test]
    fn a_start_reads_the_run_it_names() {
        let Ok(start) = read::<Start>(&body(Some("acme__widgets__2056__1"))) else {
            panic!("a start naming its run is read");
        };
        assert_eq!(
            start.run,
            Some(foundry_proto::factory::RunId::new("acme/widgets", 2056, 1).unwrap())
        );
    }

    #[test]
    fn a_start_from_an_older_build_reads_with_no_run() {
        let Ok(start) = read::<Start>(&body(None)) else {
            panic!("a start naming no run is read");
        };
        assert_eq!(start.run, None);
    }
}

mod whole_suite_elsewhere {
    use super::*;

    fn sent(said: Option<bool>) -> Start {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "login": "bot",
            "model": "opus",
            "effort": "high",
            "message": {"line": "/factory-build o/r#5"},
            "run": "o__r__5__1",
        });
        if let Some(said) = said {
            body["suite_elsewhere"] = said.into();
        }
        let Ok(start) = read::<Start>(&Bytes::from(body.to_string())) else {
            panic!("the start is read");
        };
        start
    }

    fn begun(said: Option<bool>) -> bool {
        let Ok((_, Begin::Login(factory))) = sent(said).begun() else {
            panic!("the start begins a session under a login");
        };
        factory.suite_elsewhere
    }

    fn taken_up(said: Option<bool>) -> bool {
        let Ok((_, _, factory)) = sent(said).taken_up() else {
            panic!("the resume is taken up");
        };
        factory.suite_elsewhere
    }

    #[test]
    fn a_started_session_is_told_whether_its_suite_runs_elsewhere() {
        assert!(begun(Some(true)));
        assert!(!begun(Some(false)));
    }

    #[test]
    fn a_resumed_session_is_told_whether_its_suite_runs_elsewhere() {
        assert!(taken_up(Some(true)));
        assert!(!taken_up(Some(false)));
    }

    #[test]
    fn a_call_from_an_older_build_refuses_nothing_new() {
        assert!(!begun(None));
        assert!(!taken_up(None));
    }
}

mod factory_resume {
    use super::*;

    fn status(answer: Result<Response, ApiError>) -> StatusCode {
        match answer {
            Ok(response) => response.status(),
            Err(error) => error.unlogged().1.status(),
        }
    }

    fn body(run: Option<&str>) -> Bytes {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "login": "rawphp",
            "model": "opus",
            "effort": "high",
            "message": {"line": "You were stopped as stuck."},
        });
        if let Some(run) = run {
            body["run"] = run.into();
        }
        Bytes::from(body.to_string())
    }

    #[tokio::test]
    async fn a_started_resume_answers_the_session_and_terminal() {
        let (session, terminal) = (SessionId::random(), TerminalId::random());
        let Ok(answer) = resume_answer(
            SessionId::random(),
            FactoryResumed::Started {
                session,
                terminal,
                comment: Some(31),
            },
        ) else {
            panic!("a started resume is answered");
        };
        assert_eq!(answer.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["session"], session.to_string());
        assert_eq!(value["terminal"], terminal.to_string());
        assert_eq!(value["comment"], 31);
    }

    #[test]
    fn each_other_answer_has_its_own_status() {
        let id = SessionId::random();
        assert_eq!(
            status(resume_answer(id, FactoryResumed::Gone)),
            StatusCode::GONE
        );
        assert_eq!(
            status(resume_answer(id, FactoryResumed::Unknown)),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status(resume_answer(id, FactoryResumed::Unrestored("why".into()))),
            StatusCode::CONFLICT
        );
    }

    #[tokio::test]
    async fn a_replacement_not_taken_up_is_unanswered_so_the_holder_asks_again() {
        let answer = resume_answer(
            SessionId::random(),
            FactoryResumed::NotTakenUp("no holder at https://bot:pw0123@github.com/a".into()),
        )
        .unwrap_or_else(IntoResponse::into_response);
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["reason"], UNANSWERED, "{value}");
        let said = value["error"].as_str().unwrap();
        assert!(said.contains("no holder"), "{said}");
        assert!(!said.contains("pw0123"), "{said}");
    }

    #[tokio::test]
    async fn a_resume_naming_no_run_is_400() {
        let dir = tempfile::tempdir().unwrap();
        let api = super::review_session::api(dir.path());
        let answer = resume(&api, SessionId::random(), &body(None)).await;
        assert_eq!(status(answer), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_resume_of_a_session_the_machine_has_no_record_of_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let api = super::review_session::api(dir.path());
        let run = Some("acme__widgets__2056__2");
        let answer = resume(&api, SessionId::random(), &body(run)).await;
        assert_eq!(status(answer), StatusCode::NOT_FOUND);
    }
}

mod create_login {
    use super::*;

    fn body(login: Option<&str>) -> Bytes {
        let mut body = serde_json::json!({
            "machine": uuid::Uuid::from_u128(2).to_string(),
            "project": uuid::Uuid::from_u128(5).to_string(),
            "name": "fac/5-2",
            "checkout": {"kind": "commit", "sha": "0123456789abcdef0123456789abcdef01234567"},
            "setup": {"kind": "none"},
        });
        if let Some(login) = login {
            body["login"] = login.into();
        }
        Bytes::from(body.to_string())
    }

    #[test]
    fn a_create_reads_the_login_it_carries() {
        let Ok(create) = read::<Create>(&body(Some("rawphp"))) else {
            panic!("a create with a login is read");
        };
        assert_eq!(create.login.as_deref(), Some("rawphp"));
    }

    #[test]
    fn a_create_from_an_older_build_reads_with_no_login() {
        let Ok(create) = read::<Create>(&body(None)) else {
            panic!("a create with no login is read");
        };
        assert_eq!(create.login, None);
    }
}

mod turn_api_error {
    use super::*;

    fn text(api_error: Option<&str>) -> TurnText {
        TurnText {
            message: "API Error: Request rejected (429)".into(),
            question: None,
            api_error: api_error.map(str::to_owned),
        }
    }

    #[test]
    fn a_turn_that_ended_on_an_api_error_carries_it() {
        assert_eq!(
            turn_answer(text(Some("rate_limit"))),
            serde_json::json!({
                "message": "API Error: Request rejected (429)",
                "question": null,
                "api_error": "rate_limit",
            })
        );
    }

    #[test]
    fn any_other_turn_has_no_api_error_field() {
        assert_eq!(
            turn_answer(text(None)),
            serde_json::json!({
                "message": "API Error: Request rejected (429)",
                "question": null,
            })
        );
    }
}

#[test]
fn every_fleet_setting_has_a_refusal_sentence_of_its_own() {
    let Value::Object(fields) = serde_json::to_value(FactorySettings::default()).unwrap() else {
        panic!("the factory settings are not an object");
    };
    let sentences: std::collections::BTreeSet<String> = fields
        .keys()
        .map(|key| fleet_field_takes(key).unwrap_or_else(|| panic!("{key} has no sentence")))
        .collect();
    assert_eq!(sentences.len(), fields.len(), "{sentences:?}");
    assert_eq!(fleet_field_takes("not_a_setting"), None);
}

fn sent(line: &str, body: Option<&str>) -> Sent {
    Sent {
        line: line.to_owned(),
        body: body.map(str::to_owned),
    }
}

#[test]
fn a_message_is_one_line_under_the_limit_and_a_body_that_fits() {
    let line = "/factory-build o/r#1 {body}";
    let message = sent(line, Some("the brief\n")).checked().ok().unwrap();
    assert_eq!(message.line, line);
    assert_eq!(message.body.as_deref(), Some("the brief\n"));
    let longest = "x".repeat(LINE_LIMIT - 1);
    assert!(sent(&longest, None).checked().is_ok());
    let full = "x".repeat(BODY_LIMIT);
    assert!(sent("{body}", Some(&full)).checked().is_ok());

    let too_long = "x".repeat(LINE_LIMIT);
    let too_big = "x".repeat(BODY_LIMIT + 1);
    for (line, body) in [
        (too_long.as_str(), None),
        ("", None),
        ("   ", None),
        ("one\ntwo", None),
        ("one\rtwo", None),
        ("nul\0", None),
        ("escape \u{1b}[2J", None),
        ("{body}", Some(too_big.as_str())),
        ("{body}", Some("nul\0")),
    ] {
        assert!(
            sent(line, body).checked().is_err(),
            "{line:?} {:?}",
            body.map(str::len)
        );
    }
}

#[test]
fn a_model_or_effort_that_could_be_read_as_an_option_is_refused() {
    for good in ["high", "claude-opus-5-5", "max"] {
        assert!(one_word("an effort", good).is_ok(), "{good}");
    }
    for bad in ["", "-x", "--dangerously", "two words", "tab\there", "nl\n"] {
        assert!(one_word("an effort", bad).is_err(), "{bad:?}");
    }
}

#[test]
fn every_refused_send_is_409_with_its_reason_and_the_count_when_it_rose_or_was_read() {
    let cases = [
        (SendRefused::NotIdle, "not_idle"),
        (SendRefused::CountRose { now: 7 }, "count_rose"),
        (SendRefused::NoSuchSession, "no_such_session"),
        (SendRefused::BodyWithoutPath, "body_without_path"),
        (SendRefused::SecretsUnreadable, "secrets_unreadable"),
        (
            SendRefused::Failed {
                reason: "https://u:secret@example.com/x".into(),
                prompts: Some(4),
            },
            "failed",
        ),
        (
            SendRefused::Failed {
                reason: "the count was not read".into(),
                prompts: None,
            },
            "failed",
        ),
    ];
    for (refused, reason) in cases {
        let response = not_sent(&refused);
        assert_eq!(response.status(), StatusCode::CONFLICT, "{refused}");
        let body = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["reason"], reason, "{answer}");
        assert!(!answer.to_string().contains("secret@"), "{answer}");
        match refused {
            SendRefused::CountRose { now } => assert_eq!(answer["now"], now),
            _ => assert!(answer.get("now").is_none(), "{answer}"),
        }
        match refused {
            SendRefused::Failed { prompts, .. } => {
                assert_eq!(answer.get("prompts"), Some(&serde_json::json!(prompts)));
            }
            _ => assert!(answer.get("prompts").is_none(), "{answer}"),
        }
    }
}

#[test]
fn a_url_whose_scheme_falls_just_before_the_cut_keeps_its_password_hidden() {
    let after = "u:s3cret@example.com/r.git\n";
    let end = "more output\n";
    let padding = "y".repeat(TAIL_LIMIT - after.len() - end.len());
    let filler = "x".repeat(TAIL_LIMIT);
    let fetched = format!("{filler}\nfatal: https://{after}{padding}{end}");
    assert_eq!(&fetched[fetched.len() - TAIL_LIMIT..][..after.len()], after);
    let shown = shown_tail(&fetched);
    assert!(!shown.contains("s3cret"), "{}", &shown[..80]);
    assert!(shown.len() <= TAIL_LIMIT);
    assert!(shown.ends_with("more output\n"));
    assert_eq!(shown_tail("short\n"), "short\n");
}

#[test]
fn a_start_refused_for_what_its_caller_sent_or_an_end_is_4xx_and_any_other_stays_a_server_error() {
    let cases = [
        (
            SessionError::NoToken(NoToken::Unset {
                login: "nobody".into(),
            }),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            SessionError::BodyWithoutPath,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (SessionError::Ended, StatusCode::CONFLICT),
        (SessionError::NoAskpass, StatusCode::INTERNAL_SERVER_ERROR),
        (
            SessionError::SecretsUnreadable,
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    for (error, status) in cases {
        let said = error.to_string();
        assert_eq!(
            start_refused(error).into_response().status(),
            status,
            "{said}"
        );
    }
}

mod hidden_answer {
    use super::*;

    const SECRET: &str = "ghp_0123456789abcdefghij";

    fn hide(text: &str) -> String {
        text.replace(SECRET, "***")
    }

    #[test]
    fn a_test_text_key_that_hiding_changes_is_dropped_with_its_text() {
        let mut value = serde_json::json!({
            "text": format!("receipt {SECRET}"),
            "head": SECRET,
            "status": [format!("a/{SECRET}.rs")],
            "blobs": [format!("tests/{SECRET}.rs"), "tests/ok.rs"],
            "too_large": [format!("tests/{SECRET}.big")],
            "texts": {
                format!("tests/{SECRET}.rs"): "body",
                "tests/ok.rs": format!("fn ok() {{ \"{SECRET}\" }}"),
            },
        });

        hide_answer(&mut value, &hide).unwrap();

        let shown = value.to_string();
        assert!(!shown.contains(SECRET), "{shown}");
        assert_eq!(
            value["texts"],
            serde_json::json!({"tests/ok.rs": "fn ok() { \"***\" }"})
        );
        assert_eq!(value["head"], "***");
        assert_eq!(value["status"], serde_json::json!(["a/***.rs"]));
        assert_eq!(
            value["blobs"],
            serde_json::json!(["tests/***.rs", "tests/ok.rs"])
        );
        assert_eq!(value["too_large"], serde_json::json!(["tests/***.big"]));
    }

    #[test]
    fn an_unreadable_store_hides_nothing_and_is_an_error() {
        let unreadable = |_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned();
        let mut value = serde_json::json!({"texts": {"a": "b"}});

        assert!(hide_answer(&mut value, &unreadable).is_err());
        assert_eq!(value, serde_json::json!({"texts": {"a": "b"}}));
    }

    fn holding_the_secret() -> crate::api::test_secrets::Switch {
        let store = crate::api::test_secrets::Switch::default();
        store.set("github:softfac-bot", SECRET).unwrap();
        store
    }

    fn answer() -> Value {
        serde_json::json!({
            "text": format!("receipt {SECRET}"),
            "status": [format!("a/{SECRET}.rs")],
            "texts": {
                format!("tests/{SECRET}.rs"): "body",
                "tests/ok.rs": format!("fn ok() {{ \"{SECRET}\" }}"),
            },
        })
    }

    fn refused(answered: Result<Value, ApiError>) -> bool {
        matches!(
            answered,
            Err(ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why)) if !why.contains(SECRET)
        )
    }

    #[test]
    fn the_route_hides_a_held_secret_in_every_string_and_drops_a_key_it_changes() {
        let store = holding_the_secret();
        let before = store.reads();

        let Ok(shown) = hidden_files(answer(), Some(&store)) else {
            panic!("a readable store refused the answer");
        };

        assert_eq!(store.reads() - before, 1);

        assert!(!shown.to_string().contains(SECRET), "{shown}");
        assert_eq!(
            shown["texts"],
            serde_json::json!({"tests/ok.rs": "fn ok() { \"***\" }"})
        );
    }

    #[test]
    fn the_route_answers_503_and_shows_nothing_when_the_store_cannot_be_read() {
        let store = holding_the_secret();
        store.readable(false);

        assert!(refused(hidden_files(answer(), Some(&store))));
    }

    #[test]
    fn the_route_answers_503_and_shows_nothing_with_no_secret_store() {
        assert!(refused(hidden_files(answer(), None)));
    }
}

#[test]
fn a_tail_is_cut_to_its_last_bytes_on_a_character_boundary() {
    let text = format!("é{}", "x".repeat(10));
    assert_eq!(crate::tail::tail_bytes(&text, 11), "x".repeat(10));
    assert_eq!(crate::tail::tail_bytes(&text, 12), text);
    assert_eq!(crate::tail::tail_bytes("short", TAIL_LIMIT), "short");
}

mod factory_file {
    use super::*;

    #[test]
    fn only_the_two_factory_files_are_named_and_a_commit_is_hex() {
        assert_eq!(
            factory_file_named(".factory/ac-receipt.txt"),
            Some(FactoryFile::AcReceipt)
        );
        assert_eq!(
            factory_file_named(".factory/review-result.txt"),
            Some(FactoryFile::ReviewResult)
        );
        assert_eq!(factory_file_named(".factory/other.txt"), None);
        assert_eq!(factory_file_named("../.factory/ac-receipt.txt"), None);
        assert!(is_commit_id("0123456789abcdef0123456789abcdef01234567"));
        assert!(!is_commit_id("abc123"));
        assert!(!is_commit_id("0123456789ABCDEF0123456789abcdef01234567"));
        assert!(is_commit_id(&"a".repeat(64)));
        assert!(!is_commit_id("0123456789abcdef0123456789abcdef0123456"));
        assert!(!is_commit_id("0123456789abcdef0123456789abcdef0123456g"));
        assert!(!is_commit_id(""));
        assert!(!is_commit_id("--all"));
        assert!(!is_commit_id("HEAD"));
        assert!(!is_commit_id(&"a".repeat(41)));
    }
}
