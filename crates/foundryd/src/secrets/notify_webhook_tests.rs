use super::*;

const URL: &str = "https://hooks.example.test/services/T0/B0/unique-hook-mark";

#[test]
fn it_is_named_notify_webhook() {
    assert_eq!(NOTIFY_WEBHOOK, "notify-webhook");
}

#[test]
fn the_store_takes_it_from_the_route_and_replaces_it() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "notify-webhook", "https://old.example.test").unwrap();
    store_value(&secrets, "notify-webhook", URL).unwrap();
    assert_eq!(secrets.get("notify-webhook").unwrap().as_deref(), Some(URL));
}

#[test]
fn secret_set_takes_it_from_stdin() {
    let secrets = MemorySecrets::default();
    set_from(&secrets, "notify-webhook", format!("{URL}\n").as_bytes()).unwrap();
    assert_eq!(secrets.get("notify-webhook").unwrap().as_deref(), Some(URL));
}

#[test]
fn a_value_that_is_no_web_url_is_refused_with_one_fixed_text_and_stores_nothing() {
    let secrets = MemorySecrets::default();
    for value in [
        "hooks.example.test/unique-hook-mark",
        "ftp://hooks.example.test/unique-hook-mark",
        " https://hooks.example.test/unique-hook-mark",
        "https://hooks.example.test/unique-hook-mark ",
        "https:///unique-hook-mark",
        "ghp_unique-hook-mark",
    ] {
        let from_route = store_value(&secrets, "notify-webhook", value).unwrap_err();
        let from_stdin =
            set_from(&secrets, "notify-webhook", format!("{value}\n").as_bytes()).unwrap_err();
        for refused in [from_route.to_string(), from_stdin.to_string()] {
            assert_eq!(
                refused,
                "the notification webhook must be an http or https URL with a host, on one line",
                "{value}"
            );
        }
        assert_eq!(secrets.get("notify-webhook").unwrap(), None, "{value}");
    }
}

#[test]
fn a_refused_value_leaves_the_stored_one() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "notify-webhook", URL).unwrap();
    store_value(&secrets, "notify-webhook", "hooks.example.test").unwrap_err();
    assert_eq!(secrets.get("notify-webhook").unwrap().as_deref(), Some(URL));
}

#[test]
fn a_name_close_to_it_is_still_refused() {
    let secrets = MemorySecrets::default();
    for name in [
        "notify-webhooks",
        "notify_webhook",
        "Notify-Webhook",
        "notify",
    ] {
        let refused = store_value(&secrets, name, URL).unwrap_err();
        assert!(matches!(refused, StoreError::UnknownName), "{name}");
    }
    assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
}

#[test]
fn it_cannot_be_cleared() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "notify-webhook", URL).unwrap();
    let refused = clear_value(&secrets, "notify-webhook").unwrap_err();
    assert!(matches!(refused, StoreError::NotClearable));
    assert_eq!(secrets.get("notify-webhook").unwrap().as_deref(), Some(URL));
}

#[test]
fn hide_known_hides_its_value() {
    let secrets = MemorySecrets::default();
    secrets.set("notify-webhook", URL).unwrap();
    assert_eq!(
        hide_known(&format!("posting to {URL} now"), &secrets),
        "posting to *** now"
    );
}

#[test]
fn both_unknown_name_texts_name_it() {
    assert_eq!(
        SetError::UnknownName.to_string(),
        "the name is not a secret to set here; the names are gateway, gateway-management, \
         gateway-url, notify-webhook, vims, tracker:<project> and github:<login>, where a login \
         is "
        .to_owned()
            + LOGIN_RULE
            + ", and github-app:<owner>, where the owner is a login too, \
               and plugin:<name>:<SECRET>, for a secret a check or a script names"
    );
    assert_eq!(
        StoreError::UnknownName.to_string(),
        "the name is not a secret to store here; the names are gateway, gateway-management, \
         gateway-url, notify-webhook, vims, tracker:<project> and github:<login>, where a login \
         is "
        .to_owned()
            + LOGIN_RULE
            + ", and plugin:<name>:<SECRET>, for a secret a check or a script names"
    );
}
