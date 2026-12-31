use super::*;

const LOGGED_OUT: &str = "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)";
const UNCHECKED: &str =
    "sessions cannot start: Claude Code's login could not be checked; see the daemon log";
const SAID: &str = "acct-said-by-auth-status-4471";
const BOTH: &str = "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
";

fn unreadable() -> SecretsError {
    SecretsError::Unreadable {
        path: PathBuf::from("/data/secrets.json"),
    }
}

#[test]
fn no_url_gives_no_gateway_whether_the_key_is_set_missing_or_unreadable() {
    for url in [None, Some(String::new())] {
        for key in [Ok(Some(KEY.to_owned())), Ok(None), Err(unreadable())] {
            assert!(gateway(url.clone(), key).unwrap().is_none());
        }
    }
}

#[test]
fn a_url_with_no_key_or_an_unreadable_store_is_refused_with_todays_text() {
    let url = || Some("http://gw.test".to_owned());
    assert_eq!(
        gateway(url(), Ok(None)).unwrap_err().said,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
    assert_eq!(
        gateway(url(), Err(unreadable())).unwrap_err().said,
        "sessions cannot start: the secret gateway could not be read; see the daemon log"
    );
}

pub(super) fn own_login(f: &mut Fixture, gateway_url: Option<&str>, answer: &str) -> PathBuf {
    let asked = f.data.path().join("auth-asked");
    let claude = f.data.path().join("claude.sh");
    std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\ncase \"$*\" in *\"auth status --json\") echo asked >> '{}'; {answer} ;; esac\nexec '{}' \"$@\"\n",
                asked.display(),
                fake_agent().display()
            ),
        )
        .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = Config {
        claude: vec![
            claude.to_string_lossy().into_owned(),
            "--script".into(),
            f.data
                .path()
                .join("script.yaml")
                .to_string_lossy()
                .into_owned(),
        ],
        gateway_url: gateway_url.map(str::to_owned),
        ..f.sessions.inner.config.clone()
    };
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        config,
    )
    .with_secrets(f.secrets.clone());
    asked
}

pub(super) async fn refused(f: &Fixture) -> String {
    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();
    let SessionError::Refused(said) = error else {
        panic!("{error:?}");
    };
    said
}

fn files_left(f: &Fixture) -> usize {
    ["sessions", "terminals"]
        .iter()
        .map(|dir| {
            std::fs::read_dir(f.data.path().join(dir))
                .map(|dir| dir.flatten().count())
                .unwrap_or(0)
        })
        .sum()
}

async fn seen(f: &Fixture, id: SessionId, done: impl Fn(&str) -> bool) -> String {
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    read_until(&snapshot.bytes, &mut output, done).await
}

#[tokio::test]
async fn a_start_with_no_gateway_gives_a_child_with_neither_variable_and_an_empty_given_file() {
    let mut f = Fixture::new(BOTH).await;
    let asked = own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");

    let id = f.start().await;

    let seen = seen(&f, id, |seen| seen.contains("ANTHROPIC_AUTH_TOKEN")).await;
    assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
    assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
    assert!(!seen.contains(&f.key), "{seen}");
    assert_eq!(std::fs::read_to_string(f.given_file(id)).unwrap(), "{}");
    assert!(asked.exists(), "auth status was not asked");
}

#[tokio::test]
async fn a_start_with_a_gateway_never_runs_auth_status() {
    let mut f = Fixture::new(BOTH).await;
    let asked = own_login(
        &mut f,
        Some("http://127.0.0.1:9/gateway"),
        "printf '{\"loggedIn\": false}'; exit 1",
    );

    let id = f.start().await;

    let seen = seen(&f, id, |seen| seen.contains("ANTHROPIC_AUTH_TOKEN")).await;
    assert!(
        seen.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:9/gateway"),
        "{seen}"
    );
    assert!(!asked.exists(), "auth status was asked");
}

#[tokio::test]
async fn a_logged_out_claude_refuses_the_start_whatever_its_exit_code_and_leaves_nothing() {
    for code in [1, 0] {
        let mut f = Fixture::new("- wait_input\n").await;
        own_login(
            &mut f,
            None,
            &format!("printf '{{\"loggedIn\": false}}'; exit {code}"),
        );

        assert_eq!(refused(&f).await, LOGGED_OUT, "exit {code}");
        assert_eq!(session_records(&f.store, f.me), 0);
        assert_eq!(files_left(&f), 0, "exit {code}");
    }
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_refuses_the_start_and_the_log_holds_none_of_it() {
    let logged = Logged::everywhere();
    let answers = [
        (
            format!("{{\"loggedIn\": true, \"email\": \"{SAID}\"}}"),
            2,
            "exit code",
        ),
        (format!("not json {SAID}"), 0, "not JSON"),
        (format!("[true, \"{SAID}\"]"), 0, "not JSON"),
        (format!("{{\"email\": \"{SAID}\"}}"), 0, "no loggedIn"),
        (format!("{{\"loggedIn\": \"{SAID}\"}}"), 0, "no loggedIn"),
    ];
    for (print, code, case) in answers {
        let mut f = Fixture::new("- wait_input\n").await;
        own_login(
            &mut f,
            None,
            &format!("printf '%s' '{print}'; echo '{SAID}' >&2; exit {code}"),
        );
        let before = logged.text().len();

        assert_eq!(refused(&f).await, UNCHECKED, "{print}");
        assert_eq!(session_records(&f.store, f.me), 0);
        assert_eq!(files_left(&f), 0, "{print}");
        let now = logged.text()[before..].to_owned();
        assert!(now.contains(&format!("checked: {case}")), "{case}: {now}");
    }
    assert!(!logged.text().contains(SAID), "{}", logged.text());
    assert!(
        !logged.text().contains("line 1 column"),
        "{}",
        logged.text()
    );
}

#[tokio::test]
async fn a_claude_that_cannot_be_started_refuses_the_start_as_unchecked() {
    let mut f = Fixture::new("- wait_input\n").await;
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        Config {
            claude: vec!["/nonexistent/claude".into()],
            gateway_url: None,
            ..f.sessions.inner.config.clone()
        },
    )
    .with_secrets(f.secrets.clone());
    let logged = Logged::everywhere();
    let before = logged.text().len();

    assert_eq!(refused(&f).await, UNCHECKED);
    assert_eq!(files_left(&f), 0);
    let now = logged.text()[before..].to_owned();
    assert!(now.contains("checked: spawn failed"), "{now}");
}

#[tokio::test]
async fn an_auth_status_that_does_not_exit_within_10_seconds_refuses_the_start() {
    let mut f = Fixture::new("- wait_input\n").await;
    let pid = f.data.path().join("auth-pid");
    own_login(
        &mut f,
        None,
        &format!(
            "echo $$ > '{}'; echo '{SAID}'; echo '{SAID}' >&2; exec sleep 74333",
            pid.display()
        ),
    );
    let logged = Logged::everywhere();
    let before = logged.text().len();
    let began = Instant::now();

    assert_eq!(refused(&f).await, UNCHECKED);

    assert!(
        began.elapsed() >= Duration::from_secs(10),
        "{:?}",
        began.elapsed()
    );
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(files_left(&f), 0);
    let now = logged.text()[before..].to_owned();
    assert!(now.contains("checked: timed out"), "{now}");
    assert!(!now.contains(SAID), "{now}");
    let pid = std::fs::read_to_string(&pid).unwrap().trim().to_owned();
    until("the timed-out auth status to be killed", || {
        let state = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        state.trim().is_empty() || state.trim().starts_with('Z')
    })
    .await;
}

mod inherited_credentials {
    use super::*;

    const AUTH: &str = "sk-ant-oat-inherited-auth-5521";
    const API: &str = "sk-ant-api-inherited-key-8830";

    fn given(f: &Fixture, id: SessionId) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(f.given_file(id)).unwrap()).unwrap()
    }

    fn held(f: &Fixture, id: SessionId) -> Vec<String> {
        lock(&f.sessions.inner.live)[&id].given.clone()
    }

    #[tokio::test]
    async fn sessions_given_no_test_values_read_the_daemons_own_environment() {
        let f = Fixture::new("- wait_input\n").await;

        assert_eq!(
            f.sessions.inner.inherited("PATH"),
            std::env::var_os("PATH").map(|path| path.to_string_lossy().into_owned())
        );
        assert!(f.sessions.inner.inherited("PATH").is_some());
        assert_eq!(f.sessions.inner.inherited("ANTHROPIC_API_KEY"), None);
        assert_eq!(f.sessions.inner.inherited("ANTHROPIC_AUTH_TOKEN"), None);
    }

    #[tokio::test]
    async fn a_start_with_no_gateway_holds_both_inherited_credentials_under_their_own_names() {
        let mut f = Fixture::new(BOTH).await;
        own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
        f.sessions
            .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

        let id = f.start().await;

        assert_eq!(
            given(&f, id),
            serde_json::json!({
                "ANTHROPIC_AUTH_TOKEN": AUTH,
                "ANTHROPIC_API_KEY": API,
                "auth_token_inherited": true,
            })
        );
        let held = held(&f, id);
        assert!(held.contains(&AUTH.to_owned()), "{held:?}");
        assert!(held.contains(&API.to_owned()), "{held:?}");
        let hidden = f.secrets.hidden().unwrap();
        assert!(hidden.contains(&AUTH.to_owned()), "auth token not held");
        assert!(hidden.contains(&API.to_owned()), "api key not held");
    }

    #[tokio::test]
    async fn a_start_with_no_gateway_and_only_the_api_key_set_holds_the_api_key_alone() {
        let mut f = Fixture::new(BOTH).await;
        own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
        f.sessions
            .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", ""), ("ANTHROPIC_API_KEY", API)]);

        let id = f.start().await;

        assert_eq!(
            given(&f, id),
            serde_json::json!({ "ANTHROPIC_API_KEY": API })
        );
        assert_eq!(held(&f, id), [API.to_owned()]);
        assert!(f.secrets.hidden().unwrap().contains(&API.to_owned()));
    }

    #[tokio::test]
    async fn a_start_with_no_gateway_and_neither_credential_set_or_both_blank_gives_as_today() {
        let empty = [("ANTHROPIC_AUTH_TOKEN", ""), ("ANTHROPIC_API_KEY", "")];
        let white = [
            ("ANTHROPIC_AUTH_TOKEN", " "),
            ("ANTHROPIC_API_KEY", "\t\n "),
        ];
        for inherited in [&[][..], &empty[..], &white[..]] {
            let mut f = Fixture::new(BOTH).await;
            own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
            f.sessions.set_inherited(inherited);

            let id = f.start().await;

            assert_eq!(
                std::fs::read_to_string(f.given_file(id)).unwrap(),
                "{}",
                "{inherited:?}"
            );
            assert!(held(&f, id).is_empty(), "{inherited:?}");
        }
    }

    #[tokio::test]
    async fn a_gateway_start_holds_an_inherited_api_key_and_keeps_the_gateway_key_as_the_auth_token()
     {
        let f = Fixture::new(BOTH).await;
        f.sessions
            .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

        let id = f.start().await;

        assert_eq!(
            given(&f, id),
            serde_json::json!({ "ANTHROPIC_AUTH_TOKEN": f.key, "ANTHROPIC_API_KEY": API })
        );
        let held = held(&f, id);
        assert!(held.contains(&f.key), "{held:?}");
        assert!(held.contains(&API.to_owned()), "{held:?}");
        assert!(!held.contains(&AUTH.to_owned()), "{held:?}");
        assert!(f.secrets.hidden().unwrap().contains(&API.to_owned()));
    }
}
