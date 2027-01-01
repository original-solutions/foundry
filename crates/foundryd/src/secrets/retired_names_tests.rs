use super::*;

const TOKEN: &str = "lin_api_unique-tracker-mark";
const TRACKER: &str = "tracker:00000000-0000-0000-0000-0000000000c7";
const PLUGIN: &str = "plugin:licences:REGISTRY_TOKEN";

#[test]
fn a_value_an_earlier_build_stored_stays_out_of_what_foundry_prints() {
    for name in [TRACKER, PLUGIN] {
        let secrets = MemorySecrets::default();
        secrets.set(name, TOKEN).unwrap();
        let printed = hide_known(&format!("the tracker refused {TOKEN} today"), &secrets);
        assert!(!printed.contains(TOKEN), "{name}: {printed}");
        assert_eq!(secrets.get(name).unwrap().as_deref(), Some(TOKEN));
    }
}

#[test]
fn a_new_value_is_refused_and_stores_nothing() {
    for name in [TRACKER, PLUGIN] {
        let secrets = MemorySecrets::default();
        let refused = store_value(&secrets, name, TOKEN).unwrap_err();
        assert!(matches!(refused, StoreError::UnknownName), "{name}");
        let refused = set_from(&secrets, name, TOKEN.as_bytes()).unwrap_err();
        assert!(matches!(refused, SetError::UnknownName), "{name}");
        assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
    }
}
