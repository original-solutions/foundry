use super::*;

const NAME: &str = "plugin:licence:API_KEY";
const VALUE: &str = "unique-plugin-secret-mark";

#[test]
fn it_is_kept_from_stdin_and_from_the_route_and_replaced() {
    let secrets = MemorySecrets::default();
    set_from(&secrets, NAME, format!("{VALUE}\n").as_bytes()).unwrap();
    assert_eq!(secrets.get(NAME).unwrap().as_deref(), Some(VALUE));
    store_value(&secrets, NAME, "another-value").unwrap();
    assert_eq!(secrets.get(NAME).unwrap().as_deref(), Some("another-value"));
}

#[test]
fn a_name_that_is_not_a_check_and_a_secret_is_refused_without_being_quoted() {
    let secrets = MemorySecrets::default();
    for name in [
        "plugin:",
        "plugin:licence",
        "plugin:licence:",
        "plugin::API_KEY",
        "plugin:Licence:API_KEY",
        "plugin:review-gate:API_KEY",
        "plugin:council:API_KEY",
        "plugin:licence:API KEY",
        "plugin:licence:API_KEY:MORE",
        "Plugin:licence:API_KEY",
        " plugin:licence:API_KEY",
    ] {
        let from_stdin = set_from(&secrets, name, VALUE.as_bytes()).unwrap_err();
        assert!(matches!(from_stdin, SetError::UnknownName), "{name}");
        let from_route = store_value(&secrets, name, VALUE).unwrap_err();
        assert!(matches!(from_route, StoreError::UnknownName), "{name}");
    }
    assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
}

#[test]
fn hide_known_hides_its_value() {
    let secrets = MemorySecrets::default();
    secrets.set(NAME, VALUE).unwrap();
    assert_eq!(
        hide_known(&format!("the check printed {VALUE} here"), &secrets),
        "the check printed *** here"
    );
}

#[test]
fn both_unknown_name_texts_name_it() {
    for text in [
        SetError::UnknownName.to_string(),
        StoreError::UnknownName.to_string(),
    ] {
        assert!(
            text.ends_with(", and plugin:<name>:<SECRET>, for a secret a check or a script names"),
            "{text}"
        );
    }
}

#[test]
fn one_checks_prefix_is_not_the_start_of_anothers() {
    assert_eq!(plugin_secret("licence", "API_KEY"), NAME);
    assert!(NAME.starts_with(&plugin_prefix("licence")));
    assert!(!NAME.starts_with(&plugin_prefix("lic")));
}
