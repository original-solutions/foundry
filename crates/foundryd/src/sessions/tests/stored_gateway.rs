use super::*;
use crate::secrets::Edit;

struct Unread;

impl Secrets for Unread {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        assert_eq!(
            name,
            crate::secrets::GATEWAY_URL,
            "a key is read with no gateway URL"
        );
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
        unreachable!()
    }
    fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
        unreachable!()
    }
}

#[test]
fn a_gateway_gives_a_child_its_url_and_key() {
    let gateway = Gateway {
        base_url: "http://gw.test".into(),
        key: KEY.into(),
    };
    assert_eq!(
        gateway.env(),
        [
            (
                "ANTHROPIC_BASE_URL".to_string(),
                "http://gw.test".to_string()
            ),
            ("ANTHROPIC_AUTH_TOKEN".to_string(), KEY.to_string()),
        ]
    );
}

#[test]
fn no_url_in_either_place_gives_no_gateway_and_reads_no_key() {
    for url in [None, Some(String::new())] {
        assert!(stored_gateway(url, Some(&Unread)).unwrap().is_none());
    }
}

#[test]
fn a_url_takes_the_key_the_store_holds_now() {
    let secrets = MemorySecrets::default();
    secrets.set(GATEWAY, KEY).unwrap();
    let gateway = stored_gateway(Some("http://gw.test".into()), Some(&secrets))
        .unwrap()
        .unwrap();
    assert_eq!(
        (gateway.base_url.as_str(), gateway.key.as_str()),
        ("http://gw.test", KEY)
    );
}

struct Broken;

impl Secrets for Broken {
    fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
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
}

#[test]
fn a_url_with_an_unreadable_store_is_refused_without_its_path() {
    let missing = stored_gateway(Some("http://gw.test".into()), Some(&Broken)).unwrap_err();
    assert_eq!(
        missing.said,
        "sessions cannot start: the secret gateway could not be read; see the daemon log"
    );
    assert!(
        missing.log.contains("/data/secrets.json"),
        "{}",
        missing.log
    );
}

#[test]
fn a_url_with_an_empty_key_or_no_store_is_refused_as_not_set() {
    let empty = MemorySecrets::default();
    empty.set(GATEWAY, "").unwrap();
    for secrets in [Some(&empty as &dyn Secrets), None] {
        assert_eq!(
            stored_gateway(Some("http://gw.test".into()), secrets)
                .unwrap_err()
                .said,
            "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
        );
    }
}

#[test]
fn a_taken_up_session_with_no_given_file_writes_one_only_from_a_set_key() {
    let set = MemorySecrets::default();
    set.set(GATEWAY, KEY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("set.given");
    assert_eq!(
        given_or_write(&SessionId::random(), &path, Some(&set)),
        [KEY]
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(claude::read_given(&path).unwrap(), [KEY]);

    let empty = MemorySecrets::default();
    empty.set(GATEWAY, "").unwrap();
    for (name, secrets) in [
        ("empty", Some(&empty as &dyn Secrets)),
        ("broken", Some(&Broken as &dyn Secrets)),
        ("none", None),
    ] {
        let path = dir.path().join(format!("{name}.given"));
        assert!(
            given_or_write(&SessionId::random(), &path, secrets).is_empty(),
            "{name}"
        );
        assert!(!path.exists(), "{name} wrote a given file");
    }
}
