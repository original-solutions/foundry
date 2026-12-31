use super::*;
use crate::gateway::url_from;
use crate::secrets::{Edit, GATEWAY_URL};
use foundry_proto::factory::GatewayUrlSource;

const STORED: &str = "http://stored.test/gateway";
const INSTALL: &str = "http://install.test/gateway";

struct UrlUnread(MemorySecrets);

impl Secrets for UrlUnread {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        assert_ne!(
            name, GATEWAY_URL,
            "the stored URL is read while the install URL is set"
        );
        self.0.get(name)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
        unreachable!()
    }
    fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
        unreachable!()
    }
}

struct UrlBroken(Option<Option<&'static str>>);

impl Secrets for UrlBroken {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        if name == GATEWAY_URL {
            return Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            });
        }
        Ok(Some(KEY.into()))
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
        unreachable!()
    }
    fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
        unreachable!()
    }
    fn last_gateway_url(&self) -> Option<Option<String>> {
        self.0.map(|last| last.map(str::to_owned))
    }
}

fn keyed(url: Option<&str>) -> MemorySecrets {
    let secrets = MemorySecrets::default();
    secrets.set(GATEWAY, KEY).unwrap();
    if let Some(url) = url {
        secrets.set(GATEWAY_URL, url).unwrap();
    }
    secrets
}

#[test]
fn the_install_url_wins_and_leaves_the_stored_one_unread() {
    let secrets = UrlUnread(keyed(Some(STORED)));
    assert_eq!(
        url_from(Some(INSTALL.into()), Some(&secrets)).unwrap(),
        Some((INSTALL.to_owned(), GatewayUrlSource::Install))
    );
    let gateway = stored_gateway(Some(INSTALL.into()), Some(&secrets))
        .unwrap()
        .unwrap();
    assert_eq!(gateway.base_url, INSTALL);
}

#[test]
fn with_no_install_url_the_stored_one_is_used() {
    for install in [None, Some(String::new())] {
        let secrets = keyed(Some(STORED));
        assert_eq!(
            url_from(install.clone(), Some(&secrets)).unwrap(),
            Some((STORED.to_owned(), GatewayUrlSource::Stored))
        );
        let gateway = stored_gateway(install, Some(&secrets)).unwrap().unwrap();
        assert_eq!(
            (gateway.base_url.as_str(), gateway.key.as_str()),
            (STORED, KEY)
        );
    }
}

#[test]
fn an_empty_or_missing_stored_url_and_no_install_url_is_none() {
    for secrets in [keyed(None), keyed(Some(""))] {
        assert_eq!(url_from(None, Some(&secrets)).unwrap(), None);
        assert!(stored_gateway(None, Some(&secrets)).unwrap().is_none());
    }
    assert_eq!(url_from(None, None).unwrap(), None);
}

#[test]
fn a_stored_url_with_no_key_is_refused_as_an_install_url_is() {
    let secrets = MemorySecrets::default();
    secrets.set(GATEWAY_URL, STORED).unwrap();
    assert_eq!(
        stored_gateway(None, Some(&secrets)).unwrap_err().said,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
}

#[test]
fn an_unreadable_store_last_read_with_no_url_is_no_gateway_and_is_logged() {
    for last in [None, Some("")] {
        let logged = Logged::default();
        let _guard = logged.capture();
        assert!(
            stored_gateway(None, Some(&UrlBroken(Some(last))))
                .unwrap()
                .is_none()
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("the secret gateway-url cannot be read")
                && warnings[0].contains("/data/secrets.json"),
            "{warnings:?}"
        );
    }
}

#[test]
fn an_unreadable_store_last_read_with_a_url_or_never_read_refuses_the_start() {
    for last in [Some(Some(STORED)), None] {
        let missing = stored_gateway(None, Some(&UrlBroken(last))).unwrap_err();
        assert_eq!(
            missing.said,
            "sessions cannot start: the secret gateway-url could not be read; see the daemon log"
        );
        assert!(
            missing.log.contains("/data/secrets.json"),
            "{}",
            missing.log
        );
    }
}

#[test]
fn an_unreadable_store_leaves_the_install_url_in_use() {
    for last in [None, Some(None), Some(Some(STORED))] {
        let gateway = stored_gateway(Some(INSTALL.into()), Some(&UrlBroken(last)))
            .unwrap()
            .unwrap();
        assert_eq!(
            (gateway.base_url.as_str(), gateway.key.as_str()),
            (INSTALL, KEY)
        );
    }
}

struct UrlFails(Arc<dyn Secrets>);

impl Secrets for UrlFails {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        if name == GATEWAY_URL {
            return Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            });
        }
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.0.set(name, value)
    }
    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        self.0.update(name, edit)
    }
    fn last_gateway_url(&self) -> Option<Option<String>> {
        self.0.last_gateway_url()
    }
}

fn failing_after_a_read(f: &mut Fixture) -> Arc<UrlFails> {
    let kept: Arc<dyn Secrets> = Arc::new(crate::secrets::Kept::new(f.secrets.clone()));
    kept.get(GATEWAY_URL).unwrap();
    let fails = Arc::new(UrlFails(kept));
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        f.sessions.inner.config.clone(),
    )
    .with_secrets(fails.clone());
    fails
}

#[tokio::test]
async fn a_start_with_an_unreadable_store_last_read_with_a_url_is_refused_and_asks_no_login() {
    let mut f = Fixture::new("- wait_input\n").await;
    let asked =
        super::optional_gateway::own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
    f.secrets.set(GATEWAY_URL, STORED).unwrap();
    failing_after_a_read(&mut f);

    let error = f
        .sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap_err();

    let SessionError::Refused(said) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        said,
        "sessions cannot start: the secret gateway-url could not be read; see the daemon log"
    );
    assert_eq!(session_records(&f.store, f.me), 0);
    assert!(!asked.exists(), "auth status was asked");
}

#[tokio::test]
async fn a_start_with_an_unreadable_store_last_read_with_no_url_runs_on_its_own_login() {
    let mut f = Fixture::new(
        "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
",
    )
    .await;
    let asked =
        super::optional_gateway::own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
    failing_after_a_read(&mut f);

    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    let seen = read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains("ANTHROPIC_AUTH_TOKEN")
    })
    .await;
    assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
    assert!(asked.exists(), "auth status was not asked");
}

#[tokio::test]
async fn the_store_given_to_sessions_decides_the_login_round() {
    let mut f = Fixture::new("- wait_input\n").await;
    let asked =
        super::optional_gateway::own_login(&mut f, None, "printf '{\"loggedIn\": false}'; exit 0");
    let login = f.sessions.login();
    let count = || {
        std::fs::read_to_string(&asked)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    };

    login.round().await;
    assert!(login.logged_out().is_some());
    assert_eq!(count(), 1);

    f.secrets.set(GATEWAY_URL, STORED).unwrap();
    login.round().await;
    assert_eq!(login.logged_out(), None);
    assert_eq!(count(), 1, "auth status was asked with a stored URL");
}

#[tokio::test]
async fn a_stored_url_reaches_the_next_start_and_a_cleared_one_leaves_the_next_on_its_own_login() {
    let mut f = Fixture::new(
        "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- wait_input
",
    )
    .await;
    let asked =
        super::optional_gateway::own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
    f.secrets.set(GATEWAY_URL, STORED).unwrap();

    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    let seen = read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains("ANTHROPIC_AUTH_TOKEN")
    })
    .await;
    assert!(
        seen.contains(&format!("ANTHROPIC_BASE_URL={STORED}")),
        "{seen}"
    );
    assert!(!asked.exists(), "auth status was asked with a stored URL");

    f.secrets.set(GATEWAY_URL, "").unwrap();
    let id = f.start().await;
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    let seen = read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains("ANTHROPIC_AUTH_TOKEN")
    })
    .await;
    assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
    assert!(
        asked.exists(),
        "auth status was not asked once the URL was cleared"
    );
}
