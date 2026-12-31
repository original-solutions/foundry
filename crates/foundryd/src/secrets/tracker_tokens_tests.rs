use super::*;

const TOKEN: &str = "lin_api_unique-tracker-mark";
const PROJECT: &str = "00000000-0000-0000-0000-0000000000c7";
const NAME: &str = "tracker:00000000-0000-0000-0000-0000000000c7";

fn project() -> ProjectId {
    ProjectId(PROJECT.parse().unwrap())
}

#[test]
fn it_is_named_after_its_project() {
    assert_eq!(tracker_project(NAME), Some(project()));
    assert_eq!(tracker_secret(project()), NAME);
}

#[test]
fn the_store_takes_it_from_the_route_and_replaces_it() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, NAME, "lin_api_old").unwrap();
    store_value(&secrets, NAME, TOKEN).unwrap();
    assert_eq!(secrets.get(NAME).unwrap().as_deref(), Some(TOKEN));
}

#[test]
fn secret_set_takes_it_from_stdin() {
    let secrets = MemorySecrets::default();
    set_from(&secrets, NAME, format!("{TOKEN}\n").as_bytes()).unwrap();
    assert_eq!(secrets.get(NAME).unwrap().as_deref(), Some(TOKEN));
}

#[test]
fn a_name_that_is_no_project_as_foundry_writes_it_is_refused_and_stores_nothing() {
    let secrets = MemorySecrets::default();
    let loud = format!("tracker:{}", PROJECT.to_uppercase());
    let bare = format!("tracker:{}", PROJECT.replace('-', ""));
    let braced = format!("tracker:{{{PROJECT}}}");
    let longer = format!("{NAME}0");
    for name in [
        "tracker",
        "tracker:",
        "tracker:lin_api_unique-tracker-mark",
        "Tracker:00000000-0000-0000-0000-0000000000c7",
        &loud,
        &bare,
        &braced,
        &longer,
    ] {
        let refused = store_value(&secrets, name, TOKEN).unwrap_err();
        assert!(matches!(refused, StoreError::UnknownName), "{name}");
        assert!(!refused.to_string().contains("unique"), "{refused}");
        let refused = set_from(&secrets, name, TOKEN.as_bytes()).unwrap_err();
        assert!(!refused.to_string().contains("unique"), "{refused}");
        assert_eq!(tracker_project(name), None, "{name}");
    }
    assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
}

#[test]
fn a_blank_or_broken_token_is_refused_without_quoting_it() {
    let secrets = MemorySecrets::default();
    for value in ["", "  ", "unique\nmark", "unique\tmark"] {
        let refused = store_value(&secrets, NAME, value).unwrap_err();
        assert!(!refused.to_string().contains("unique"), "{refused}");
    }
    assert_eq!(secrets.get(NAME).unwrap(), None);
}

#[test]
fn hide_known_hides_it() {
    let secrets = MemorySecrets::default();
    secrets.set(NAME, TOKEN).unwrap();
    assert_eq!(
        hide_known(&format!("the tracker refused {TOKEN} today"), &secrets),
        "the tracker refused *** today"
    );
}

#[test]
fn the_projects_a_store_holds_one_for_are_read_from_its_names_alone_in_order() {
    let names = [
        "gateway",
        "tracker:00000000-0000-0000-0000-0000000000c9",
        "tracker:odd",
        NAME,
        "github:tom",
    ]
    .map(str::to_owned);
    let later = ProjectId("00000000-0000-0000-0000-0000000000c9".parse().unwrap());
    assert_eq!(tracker_projects(&names), [project(), later]);
}
