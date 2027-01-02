use super::*;

const POSTER: &str = "original-solutions-foundry[bot]";
const REVIEW_TOKEN: &str = "ghs_reviewTokenValue0123456789abcdefXYZ";
const GATEWAY_KEY: &str = "sk-gateway-key-0123456789abcdef";

fn review_of(sha: &str) -> ReviewSetup {
    ReviewSetup {
        repo: "rawphp/softfac".into(),
        pr: 12,
        issue: 9.into(),
        attempt: 1,
        k: 2,
        base: "main".into(),
        base_sha: String::new(),
        head: sha.into(),
        title: "$(touch pwned)".into(),
        body: "-rf the body\n\n## Issue #9\n\nDo it; rm -rf /".into(),
        poster: POSTER.into(),
        token: REVIEW_TOKEN.into(),
        settles: Vec::new(),
        built_in: None,
    }
}

fn with_checkout(setup: &mut Setup) -> PathBuf {
    let tools = setup.remotes.path().join("tools");
    let checkout = tools.join("tc-review-gate");
    std::fs::create_dir_all(checkout.join("review_gate")).unwrap();
    std::fs::write(checkout.join("review_gate").join("__main__.py"), "").unwrap();
    let skill = checkout.join("skills").join("review-gate");
    std::fs::create_dir_all(&skill).unwrap();
    let link = tools.join("review-gate");
    std::os::unix::fs::symlink(&skill, &link).unwrap();
    Arc::get_mut(&mut setup.workspaces.inner)
        .unwrap()
        .review_link = Some(link);
    std::fs::canonicalize(checkout).unwrap()
}

fn worktree(setup: &Setup) -> PathBuf {
    let folder = setup.remotes.path().join("worktree");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn env_has(env: &[(String, String)], key: &str, value: &str) -> bool {
    env.iter().any(|(k, v)| k == key && v == value)
}

#[tokio::test]
async fn a_review_request_is_written_with_the_untrusted_text_as_data_and_never_the_token() {
    let mut setup = Setup::new();
    let checkout = with_checkout(&mut setup);
    let folder = worktree(&setup);
    let sha = "a".repeat(40);

    setup
        .workspaces
        .write_review_request(&folder, review_of(&sha))
        .await
        .unwrap();

    assert!(!folder.join("pwned").exists(), "the title ran");
    let text = std::fs::read_to_string(folder.join(".factory/review-request.json")).unwrap();
    assert!(!text.contains(REVIEW_TOKEN), "{text}");
    let request: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        request,
        serde_json::json!({
            "repo": "rawphp/softfac",
            "pr": 12,
            "issue": 9,
            "attempt": 1,
            "k": 2,
            "base": "main",
            "head": sha,
            "title": "$(touch pwned)",
            "body": "-rf the body\n\n## Issue #9\n\nDo it; rm -rf /",
            "login": POSTER,
            "checkout": checkout,
            "out": ".factory/review-out",
        })
    );
}

mod review_settles {
    use super::*;

    fn settle() -> ReviewSettle {
        ReviewSettle {
            id: "F1".into(),
            reason: "the caller checks it".into(),
        }
    }

    #[tokio::test]
    async fn the_settles_are_written_into_the_review_request() {
        let mut setup = Setup::new();
        with_checkout(&mut setup);
        let folder = worktree(&setup);

        setup
            .workspaces
            .write_review_request(
                &folder,
                ReviewSetup {
                    settles: vec![settle()],
                    ..review_of(&"a".repeat(40))
                },
            )
            .await
            .unwrap();

        let text = std::fs::read_to_string(folder.join(".factory/review-request.json")).unwrap();
        let request: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            request["settles"],
            serde_json::json!([{"id": "F1", "reason": "the caller checks it"}])
        );
    }

    #[test]
    fn a_setup_with_no_settles_reads_and_writes_as_it_did_before_them() {
        let bare = review_of("abc");
        let value = serde_json::to_value(&bare).unwrap();
        assert!(value.get("settles").is_none(), "{value}");
        assert_eq!(serde_json::from_value::<ReviewSetup>(value).unwrap(), bare);

        let full = ReviewSetup {
            settles: vec![settle()],
            ..bare
        };
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(serde_json::from_value::<ReviewSetup>(value).unwrap(), full);
        assert!(format!("{full:?}").contains("the caller checks it"));
    }
}

mod built_in_review {
    use super::*;
    use crate::review_prompts::Prompts;
    use crate::workspaces::BuiltInReview;

    fn built_in() -> ReviewSetup {
        ReviewSetup {
            built_in: Some(BuiltInReview {
                prompts: Prompts::built_in(),
                pull_request: "the pull request's own words".into(),
                issue: "the issue's own words".into(),
                comments: vec!["an instructor's own words".into()],
            }),
            title: "the title's own words".into(),
            body: "the body's own words".into(),
            ..review_of(&"a".repeat(40))
        }
    }

    #[tokio::test]
    async fn its_request_needs_no_checkout_and_holds_the_prompts_but_no_text_or_token() {
        let setup = Setup::new();
        let folder = worktree(&setup);

        setup
            .workspaces
            .write_review_request(&folder, built_in())
            .await
            .unwrap();

        let text = std::fs::read_to_string(folder.join(".factory/review-request.json")).unwrap();
        assert!(!text.contains(REVIEW_TOKEN), "{text}");
        assert!(!text.contains("own words"), "{text}");
        let request: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(request.get("checkout").is_none(), "{request}");
        assert_eq!(
            request["built_in"],
            serde_json::to_value(Prompts::built_in()).unwrap()
        );
    }

    #[test]
    fn a_setup_reads_back_whole_and_one_without_it_is_as_it_was() {
        let full = built_in();
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(serde_json::from_value::<ReviewSetup>(value).unwrap(), full);

        let value = serde_json::to_value(review_of("abc")).unwrap();
        assert!(value.get("built_in").is_none(), "{value}");
    }
}

#[tokio::test]
async fn a_factory_folder_that_is_a_link_in_the_reviewed_commit_is_refused() {
    let mut setup = Setup::new();
    with_checkout(&mut setup);
    let folder = worktree(&setup);
    let outside = setup.remotes.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join(".factory")).unwrap();

    let error = setup
        .workspaces
        .write_review_request(&folder, review_of(&"a".repeat(40)))
        .await
        .unwrap_err();

    assert!(
        matches!(error, WorkspaceError::ReviewNotReady(_)),
        "{error:?}"
    );
    assert!(!outside.join("review-request.json").exists());
}

#[tokio::test]
async fn a_machine_with_no_review_gate_checkout_refuses_the_request_without_its_token() {
    let setup = Setup::new();
    let folder = worktree(&setup);

    let error = setup
        .workspaces
        .write_review_request(&folder, review_of(&"a".repeat(40)))
        .await
        .unwrap_err();

    let said = error.to_string();
    assert!(said.contains("review-gate"), "{said}");
    assert!(!said.contains(REVIEW_TOKEN), "{said}");
    assert!(!format!("{error:?}").contains(REVIEW_TOKEN));
    assert!(!folder.join(".factory").exists());
}

#[tokio::test]
async fn a_review_env_has_the_round_token_and_blanked_helpers_and_no_model() {
    let setup = Setup::new();

    let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

    for (key, value) in [
        ("GITHUB_TOKEN", REVIEW_TOKEN),
        ("GH_TOKEN", ""),
        ("GIT_ASKPASS", ""),
        ("GH_CONFIG_DIR", "/dev/null"),
    ] {
        assert!(env_has(&env, key, value), "no {key} in {env:?}");
    }
    assert_eq!(env.iter().filter(|(k, _)| k == "GITHUB_TOKEN").count(), 1);
    assert!(
        !env.iter().any(|(key, _)| key.starts_with("ANTHROPIC_")),
        "a model variable reached the review env"
    );
}

#[tokio::test]
async fn a_review_env_gets_the_gateway_when_its_key_is_stored() {
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
    let mut setup = Setup::with_secrets(secrets);
    Arc::get_mut(&mut setup.workspaces.inner)
        .unwrap()
        .gateway_url = Some("https://gw.example".into());

    let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

    for (key, value) in [
        ("GITHUB_TOKEN", REVIEW_TOKEN),
        ("ANTHROPIC_BASE_URL", "https://gw.example"),
        ("ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY),
    ] {
        assert!(env_has(&env, key, value), "no {key} in the review env");
    }
}

#[tokio::test]
async fn a_review_env_whose_gateway_has_no_key_is_refused_without_the_token() {
    let mut setup = Setup::new();
    Arc::get_mut(&mut setup.workspaces.inner)
        .unwrap()
        .gateway_url = Some("https://gw.example".into());

    let error = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap_err();

    assert!(
        matches!(error, WorkspaceError::ReviewNotReady(_)),
        "{error:?}"
    );
    assert!(!error.to_string().contains(REVIEW_TOKEN));
    assert!(!format!("{error:?}").contains(REVIEW_TOKEN));
}

#[tokio::test]
async fn a_review_env_that_came_with_no_token_is_refused() {
    let setup = Setup::new();

    let error = setup.workspaces.review_env("").await.unwrap_err();

    assert!(
        matches!(error, WorkspaceError::ReviewNotReady(_)),
        "{error:?}"
    );
}

#[test]
fn the_debug_of_a_review_setup_and_of_a_review_start_hides_the_token() {
    let review = review_of(&"a".repeat(40));
    let debug = format!("{review:?}");
    assert!(!debug.contains(REVIEW_TOKEN), "{debug}");
    assert!(debug.contains(POSTER), "{debug}");
    let start = crate::factory::worker::ReviewStart {
        project: ProjectId::random(),
        model: "m".into(),
        effort: "high".into(),
        review,
    };
    let debug = format!("{start:?}");
    assert!(!debug.contains(REVIEW_TOKEN), "{debug}");
    assert!(debug.contains(POSTER), "{debug}");
}

mod gateway_url {
    use super::*;

    const STORED: &str = "https://stored.gw.example";

    #[tokio::test]
    async fn a_review_env_takes_a_stored_url_when_no_install_url_is_set() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
        secrets.set(crate::secrets::GATEWAY_URL, STORED).unwrap();
        let setup = Setup::with_secrets(secrets.clone());

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
        assert!(env_has(&env, "ANTHROPIC_BASE_URL", STORED), "{env:?}");
        assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY));

        secrets.set(crate::secrets::GATEWAY_URL, "").unwrap();
        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
        assert!(!env.iter().any(|(key, _)| key.starts_with("ANTHROPIC_")));
    }

    #[tokio::test]
    async fn a_review_env_takes_the_install_url_over_a_stored_one() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
        secrets.set(crate::secrets::GATEWAY_URL, STORED).unwrap();
        let mut setup = Setup::with_secrets(secrets);
        Arc::get_mut(&mut setup.workspaces.inner)
            .unwrap()
            .gateway_url = Some("https://gw.example".into());

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
        assert!(env_has(&env, "ANTHROPIC_BASE_URL", "https://gw.example"));
    }
}

mod issued_keys {
    use super::*;
    use foundry_proto::factory::KeysMode;

    fn in_mode(secrets: Arc<MemorySecrets>, mode: KeysMode) -> Setup {
        let mut setup = Setup::with_secrets(secrets);
        let inner = Arc::get_mut(&mut setup.workspaces.inner).unwrap();
        inner.gateway_url = Some("https://gw.example".into());
        inner.keys_mode = mode;
        setup
    }

    #[tokio::test]
    async fn a_review_env_in_issued_mode_names_the_gateway_and_holds_no_model_key() {
        for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
            let setup = in_mode(secrets, mode);

            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

            for (key, value) in [
                ("GITHUB_TOKEN", REVIEW_TOKEN),
                ("ANTHROPIC_BASE_URL", "https://gw.example"),
                ("ANTHROPIC_AUTH_TOKEN", ""),
                ("ANTHROPIC_API_KEY", ""),
            ] {
                assert!(env_has(&env, key, value), "no {key}={value} in {mode:?}");
            }
            assert!(
                !env.iter().any(|(_, value)| value.contains(GATEWAY_KEY)),
                "the gateway key reached the review env in {mode:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_review_env_in_issued_mode_needs_no_stored_gateway_key() {
        let setup = in_mode(Arc::new(MemorySecrets::default()), KeysMode::Issued);

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

        assert!(env_has(&env, "ANTHROPIC_BASE_URL", "https://gw.example"));
        assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", ""));
    }

    #[tokio::test]
    async fn a_review_env_in_static_mode_is_as_before() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
        let setup = in_mode(secrets, KeysMode::Static);

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

        assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY));
        assert!(!env.iter().any(|(key, _)| key == "ANTHROPIC_API_KEY"));
    }

    struct NoUrlReads(MemorySecrets);

    impl Secrets for NoUrlReads {
        fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
            if name == crate::secrets::GATEWAY_URL {
                return Err(crate::secrets::SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), crate::secrets::SecretsError> {
            self.0.set(name, value)
        }
        fn update(
            &self,
            name: &str,
            edit: crate::secrets::Edit<'_>,
        ) -> Result<(), crate::secrets::SecretsError> {
            self.0.update(name, edit)
        }
    }

    #[tokio::test]
    async fn a_review_env_in_issued_mode_whose_gateway_url_cannot_be_read_is_not_ready() {
        for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
            let secrets = NoUrlReads(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
            let mut setup = Setup::with_secrets(Arc::new(secrets));
            let inner = Arc::get_mut(&mut setup.workspaces.inner).unwrap();
            inner.gateway_url = None;
            inner.keys_mode = mode;

            let error = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap_err();

            assert!(
                matches!(&error, WorkspaceError::ReviewNotReady(said) if said.contains(crate::secrets::GATEWAY_URL)),
                "{error:?} in {mode:?}"
            );
            assert!(!format!("{error:?}").contains(GATEWAY_KEY));
        }
    }
}
