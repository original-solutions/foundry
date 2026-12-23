use super::*;

const KEY: &str = "provider-key:0c2f3f0e-3a55-4a1e-9d7c-2f1f6f4c9a10";
const URL: &str = "provider-url:0c2f3f0e-3a55-4a1e-9d7c-2f1f6f4c9a10";
const MARKER: &str = "sk-marker-7f3a9c51d2e84b06";

fn file() -> (tempfile::TempDir, FileSecrets) {
    let dir = tempfile::tempdir().unwrap();
    let store = FileSecrets::new(dir.path().join("secrets.json"));
    (dir, store)
}

#[test]
fn the_names_a_provider_key_and_its_url_are_held_under() {
    assert!(KEY.starts_with(PROVIDER_KEY_PREFIX));
    assert!(URL.starts_with(PROVIDER_URL_PREFIX));
}

#[test]
fn a_provider_key_is_hidden() {
    assert!(is_hidden_name(KEY));
    let secrets = MemorySecrets::default();
    secrets.set(KEY, MARKER).unwrap();
    let said = hide_known(&format!("the vendor said {MARKER} is wrong"), &secrets);
    assert!(!said.contains(MARKER), "{said}");
}

#[test]
fn neither_name_can_be_stored_or_cleared_by_hand() {
    let (_dir, secrets) = file();
    for name in [KEY, URL] {
        assert!(!storable(name), "{name}");
        assert!(matches!(
            store_value(&secrets, name, "https://proxy.test"),
            Err(StoreError::UnknownName)
        ));
        assert!(matches!(
            set_from(&secrets, name, "https://proxy.test\n".as_bytes()),
            Err(SetError::UnknownName)
        ));
        assert!(matches!(
            clear_value(&secrets, name),
            Err(StoreError::NotClearable)
        ));
    }
    assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
}

#[test]
fn a_removed_secret_leaves_the_file_and_the_others_stay() {
    let (dir, secrets) = file();
    secrets.set(KEY, MARKER).unwrap();
    secrets.set(GATEWAY, "sk-gateway").unwrap();
    secrets.remove(KEY).unwrap();
    assert_eq!(secrets.get(KEY).unwrap(), None);
    assert_eq!(secrets.names().unwrap(), vec![GATEWAY.to_owned()]);
    let text = fs::read_to_string(dir.path().join("secrets.json")).unwrap();
    assert!(!text.contains(MARKER), "{text}");
    assert!(!text.contains("provider-key:"), "{text}");
}

#[test]
fn removing_a_name_that_is_not_held_changes_nothing() {
    let (dir, secrets) = file();
    secrets.remove(KEY).unwrap();
    assert!(!dir.path().join("secrets.json").exists());
    secrets.set(GATEWAY, "sk-gateway").unwrap();
    secrets.remove(KEY).unwrap();
    assert_eq!(secrets.names().unwrap(), vec![GATEWAY.to_owned()]);
}

#[test]
fn a_kept_store_still_hides_a_key_it_removed() {
    let shared: Arc<dyn Secrets> = Arc::new(Kept::new(MemorySecrets::default()));
    shared.set(KEY, MARKER).unwrap();
    shared.remove(KEY).unwrap();
    assert_eq!(shared.get(KEY).unwrap(), None);
    let said = hide_known(&format!("late: {MARKER}"), &shared);
    assert!(!said.contains(MARKER), "{said}");
}

#[test]
fn a_store_that_cannot_remove_says_so() {
    struct Plain;
    impl Secrets for Plain {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
    }
    assert!(matches!(
        Plain.remove(KEY),
        Err(SecretsError::CannotRemove)
    ));
}
