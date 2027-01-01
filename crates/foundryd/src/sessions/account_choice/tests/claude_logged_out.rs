use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::claude_auth::{LOGIN_UNCHECKED, NOT_LOGGED_IN};

struct Fake {
    dir: tempfile::TempDir,
    claude: Vec<String>,
}

impl Fake {
    fn new(answer: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude");
        std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\n[ \"$*\" = 'auth status --json' ] || exit 7\na=$(cat '{answer}')\necho \"$a\" >> '{asked}'\ncase \"$a\" in *slow*) sleep 2 ;; esac\nprintf '%s' \"$a\"\n",
                    answer = dir.path().join("answer").display(),
                    asked = dir.path().join("asked").display(),
                ),
            )
            .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fake = Self {
            claude: vec![script.to_string_lossy().into_owned()],
            dir,
        };
        fake.answer(answer);
        fake
    }

    fn answer(&self, answer: &str) {
        std::fs::write(self.dir.path().join("answer"), answer).unwrap();
    }

    fn asked(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("asked"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn login(&self, url: Option<&str>) -> Arc<Login> {
        Arc::new(Login::new(self.claude.clone(), url.map(str::to_owned)))
    }
}

const LOGGED_OUT: &str = r#"{"loggedIn": false}"#;
const LOGGED_IN: &str = r#"{"loggedIn": true}"#;
const NAMED: &str =
    r#"{"loggedIn": true, "email": "a@a.dev", "orgId": "org", "subscriptionType": "max"}"#;

async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "waited for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn the_login_is_checked_every_five_minutes() {
    assert_eq!(
        Login::new(Vec::new(), None).every,
        Duration::from_secs(5 * 60)
    );
}

#[tokio::test]
async fn with_no_url_the_first_check_runs_at_once_and_a_logged_out_answer_is_kept() {
    let fake = Fake::new(LOGGED_OUT);
    let login = fake.login(None);
    assert_eq!(login.logged_out(), None);

    let task = tokio::spawn(login.clone().run());
    until("the first check", || login.logged_out().is_some()).await;
    task.abort();

    assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
    assert_eq!(fake.asked(), 1);
    assert_eq!(LoggedOut::NotLoggedIn.said(), NOT_LOGGED_IN);
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_is_kept_as_not_checked() {
    for answer in ["not json", "{}", r#"{"loggedIn": "yes"}"#] {
        let fake = Fake::new(answer);
        let login = fake.login(None);

        let SessionError::Refused(said) = login.check().await.unwrap_err() else {
            panic!("not refused");
        };

        assert_eq!(said, LOGIN_UNCHECKED, "{answer}");
        assert_eq!(login.logged_out(), Some(LoggedOut::Unchecked), "{answer}");
        assert_eq!(LoggedOut::Unchecked.said(), LOGIN_UNCHECKED);
    }
}

#[tokio::test]
async fn a_later_check_that_answers_logged_in_clears_it() {
    let fake = Fake::new(LOGGED_OUT);
    let mut login = Login::new(fake.claude.clone(), None);
    login.every = Duration::from_millis(50);
    let login = Arc::new(login);

    let task = tokio::spawn(login.clone().run());
    until("the logged-out answer", || login.logged_out().is_some()).await;
    fake.answer(LOGGED_IN);
    until("the logged-in answer", || login.logged_out().is_none()).await;
    let asked = fake.asked();
    until("another check", || fake.asked() > asked).await;
    task.abort();

    assert_eq!(login.logged_out(), None);
}

#[tokio::test]
async fn with_a_url_auth_status_is_never_run_and_nothing_is_kept() {
    for url in ["http://gw.test:8317", "http://127.0.0.1:9/gateway"] {
        let fake = Fake::new(LOGGED_OUT);
        let mut login = Login::new(fake.claude.clone(), Some(url.to_owned()));
        login.every = Duration::from_millis(20);
        let login = Arc::new(login);

        let ran = tokio::time::timeout(Duration::from_millis(500), login.clone().run()).await;

        assert!(ran.is_err(), "the check task returned");
        assert_eq!(fake.asked(), 0);
        assert_eq!(login.logged_out(), None);
    }
}

#[tokio::test]
async fn an_empty_url_is_no_url_and_is_checked() {
    let fake = Fake::new(LOGGED_OUT);
    let login = fake.login(Some(""));

    let task = tokio::spawn(login.clone().run());
    until("the first check", || login.logged_out().is_some()).await;
    task.abort();
}

#[tokio::test]
async fn a_check_that_began_earlier_never_overwrites_a_later_ones_answer() {
    let fake = Fake::new(r#"{"loggedIn": false, "slow": 1}"#);
    let login = fake.login(None);

    let earlier = tokio::spawn({
        let login = login.clone();
        async move { login.check().await }
    });
    until("the earlier check to ask", || fake.asked() == 1).await;
    fake.answer(LOGGED_IN);
    login.check().await.unwrap();
    assert!(earlier.await.unwrap().is_err());

    assert_eq!(login.logged_out(), None);
}

#[tokio::test]
async fn a_login_that_names_no_account_is_kept_until_it_names_one_or_is_out() {
    let fake = Fake::new(LOGGED_IN);
    let login = fake.login(None);
    assert_eq!(login.signed_in_unnamed(), None);

    login.round().await;
    assert_eq!(login.signed_in_unnamed(), Some(true));

    fake.answer(NAMED);
    login.round().await;
    assert_eq!(login.signed_in_unnamed(), Some(false));

    fake.answer(LOGGED_IN);
    login.round().await;
    assert_eq!(login.signed_in_unnamed(), Some(true));

    fake.answer(LOGGED_OUT);
    login.round().await;
    assert_eq!(login.signed_in_unnamed(), Some(false));
}

#[tokio::test]
async fn a_check_that_gave_no_answer_leaves_what_the_last_one_said_of_the_account() {
    for (answer, said) in [(LOGGED_IN, true), (NAMED, false)] {
        let fake = Fake::new("not json");
        let login = fake.login(None);
        login.round().await;
        assert_eq!(login.signed_in_unnamed(), None);

        fake.answer(answer);
        login.round().await;
        fake.answer("not json");
        login.round().await;

        assert_eq!(login.logged_out(), Some(LoggedOut::Unchecked));
        assert_eq!(login.signed_in_unnamed(), Some(said));
    }
}

mod stored_gateway_url {
    use super::*;
    use crate::secrets::{Edit, GATEWAY_URL, MemorySecrets, SecretsError};

    const STORED: &str = "http://stored.test/gateway";

    struct UrlFails(Option<Option<&'static str>>);

    impl Secrets for UrlFails {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            assert_eq!(name, GATEWAY_URL);
            Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            })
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

    #[tokio::test]
    async fn a_stored_url_forgets_a_login_that_names_no_account() {
        let fake = Fake::new(LOGGED_IN);
        let login = fake.login(None);
        let secrets = Arc::new(MemorySecrets::default());
        login.set_secrets(secrets.clone());

        login.round().await;
        assert_eq!(login.signed_in_unnamed(), Some(true));

        secrets.set(GATEWAY_URL, STORED).unwrap();
        login.round().await;
        assert_eq!(login.signed_in_unnamed(), Some(false));
    }

    #[tokio::test]
    async fn a_stored_url_stops_the_check_and_a_cleared_one_brings_it_back() {
        let fake = Fake::new(LOGGED_OUT);
        let login = fake.login(None);
        let secrets = Arc::new(MemorySecrets::default());
        login.set_secrets(secrets.clone());

        login.round().await;
        assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
        assert_eq!(fake.asked(), 1);

        secrets.set(GATEWAY_URL, STORED).unwrap();
        login.round().await;
        assert_eq!(fake.asked(), 1, "auth status was asked with a stored URL");
        assert_eq!(login.logged_out(), None);

        secrets.set(GATEWAY_URL, "").unwrap();
        login.round().await;
        assert_eq!(fake.asked(), 2, "auth status was not asked once cleared");
        assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_read_and_last_held_no_url_leaves_the_check_on_its_own_login() {
        for last in [None, Some("")] {
            let fake = Fake::new(LOGGED_OUT);
            let login = fake.login(None);
            login.set_secrets(Arc::new(UrlFails(Some(last))));

            login.round().await;
            assert_eq!(fake.asked(), 1);
            assert_eq!(login.logged_out(), Some(LoggedOut::NotLoggedIn));
        }
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_read_and_last_held_a_url_or_was_never_read_asks_nothing() {
        for (last, unnamed, pending) in
            [(Some(Some(STORED)), Some(false), false), (None, None, true)]
        {
            let fake = Fake::new(LOGGED_OUT);
            let login = fake.login(None);
            login.set_secrets(Arc::new(UrlFails(last)));

            login.round().await;
            assert_eq!(fake.asked(), 0, "auth status was asked");
            assert_eq!(login.logged_out(), None);
            assert_eq!(login.signed_in_unnamed(), unnamed);
            assert_eq!(login.check_pending(), pending, "last held: {last:?}");
        }
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_read_and_was_never_read_keeps_what_the_last_check_said() {
        for (body, said) in [(LOGGED_IN, true), (LOGGED_OUT, false)] {
            let fake = Fake::new(body);
            let login = fake.login(None);
            login.round().await;
            assert_eq!(login.signed_in_unnamed(), Some(said));
            assert!(!login.check_pending(), "the check answered");

            login.set_secrets(Arc::new(UrlFails(None)));
            login.round().await;
            assert_eq!(fake.asked(), 1, "auth status was asked");
            assert_eq!(login.signed_in_unnamed(), Some(said));
            assert_eq!(login.logged_out(), None);
            assert!(login.check_pending(), "nothing was checked");
        }
    }
}
