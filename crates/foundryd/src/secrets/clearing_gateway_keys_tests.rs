use super::*;

#[test]
fn a_clear_empties_the_gateway_key_so_the_next_session_read_finds_it_not_set() {
    let secrets = MemorySecrets::default();
    secrets.set(GATEWAY_URL, "http://gw.test").unwrap();
    secrets.set(GATEWAY, "sk-old").unwrap();
    clear_value(&secrets, GATEWAY).unwrap();
    assert_eq!(secrets.get(GATEWAY).unwrap().as_deref(), Some(""));
    let missing = crate::gateway::stored_gateway(None, Some(&secrets as &dyn Secrets)).unwrap_err();
    assert!(
        missing.said.contains("the secret gateway is not set"),
        "{}",
        missing.said
    );
}

#[test]
fn a_clear_empties_the_management_key_so_the_next_check_finds_it_not_set() {
    let secrets = MemorySecrets::default();
    secrets.set(GATEWAY_MANAGEMENT, "m-old").unwrap();
    clear_value(&secrets, GATEWAY_MANAGEMENT).unwrap();
    let read = secrets.get(GATEWAY_MANAGEMENT);
    assert_eq!(read.as_ref().unwrap().as_deref(), Some(""));
    assert!(matches!(
        crate::gateway::check(
            "http://127.0.0.1:9",
            read.as_ref().map(|key| key.as_deref())
        ),
        crate::gateway::Health::NotSet
    ));
}

#[test]
fn clearing_a_gateway_key_that_is_not_set_succeeds() {
    let secrets = MemorySecrets::default();
    for name in [GATEWAY, GATEWAY_MANAGEMENT] {
        clear_value(&secrets, name).unwrap();
        assert_eq!(secrets.get(name).unwrap().as_deref(), Some(""), "{name}");
    }
}

#[test]
fn a_cleared_gateway_key_stays_hidden() {
    let kept = Kept::new(MemorySecrets::default());
    kept.set(GATEWAY, "sk-cleared-gateway").unwrap();
    kept.set(GATEWAY_MANAGEMENT, "m-cleared-management")
        .unwrap();
    clear_value(&kept, GATEWAY).unwrap();
    clear_value(&kept, GATEWAY_MANAGEMENT).unwrap();
    let hidden = kept.hidden().unwrap();
    assert!(hidden.contains(&"sk-cleared-gateway".to_owned()));
    assert!(hidden.contains(&"m-cleared-management".to_owned()));
    assert_eq!(
        hide_known("saw sk-cleared-gateway and m-cleared-management", &kept),
        "saw *** and ***"
    );
}

#[test]
fn any_name_but_the_three_is_still_refused() {
    let secrets = MemorySecrets::default();
    secrets.set("vims", "v-kept").unwrap();
    secrets.set("github:octo", "t-kept").unwrap();
    assert_eq!(
        StoreError::NotClearable.to_string(),
        "only gateway, gateway-management and gateway-url can be cleared"
    );
    for name in ["vims", "github:octo", "gateway-other", ""] {
        assert!(
            matches!(clear_value(&secrets, name), Err(StoreError::NotClearable)),
            "{name}"
        );
    }
    assert_eq!(secrets.get("vims").unwrap().as_deref(), Some("v-kept"));
    assert_eq!(
        secrets.get("github:octo").unwrap().as_deref(),
        Some("t-kept")
    );
}
