use super::*;

#[test]
fn is_login_takes_an_underscore_anywhere_and_still_refuses_any_other_character() {
    for login in ["octo_acme", "_octo", "octo_", "a_b-c_1", "_"] {
        assert!(is_login(login), "{login}");
    }
    assert!(is_login(&format!("{}a", "a_".repeat(19))));
    for login in ["", "Fm.User", "a b", "a/b", "octo@acme", "é_a"] {
        assert!(!is_login(login), "{login}");
    }
    assert!(!is_login(&"a_".repeat(20)));
}

#[test]
fn the_login_rule_names_the_underscore() {
    assert_eq!(
        LOGIN_RULE,
        "letters, digits, - and _, at most 39 characters"
    );
}

#[test]
fn a_token_for_a_login_with_an_underscore_is_stored_and_listed() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:octo_acme", "ghp_emu").unwrap();
    assert_eq!(
        github_token(&secrets, "octo_acme").unwrap().as_deref(),
        Some("ghp_emu")
    );
    assert_eq!(github_logins(&secrets).unwrap(), vec!["octo_acme"]);
}
