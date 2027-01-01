use super::*;

#[derive(Default)]
struct Unlisted(MemorySecrets);

impl Secrets for Unlisted {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.0.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.0.set(name, value)
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        self.0.update(name, edit)
    }
}

struct ListFails(MemorySecrets);

impl Secrets for ListFails {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.0.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.0.set(name, value)
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        self.0.update(name, edit)
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Err(SecretsError::Io {
            path: PathBuf::from("secrets"),
            source: io::Error::other("unreadable"),
        })
    }
}

#[test]
fn a_token_for_a_login_held_in_another_case_replaces_its_token() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:fm_kept_login", "t1").unwrap();
    store_value(&secrets, "github:FM_KEPT_LOGIN", "t2").unwrap();
    assert_eq!(github_logins(&secrets).unwrap(), vec!["fm_kept_login"]);
    assert_eq!(
        github_token(&secrets, "fm_kept_login").unwrap().as_deref(),
        Some("t2")
    );
}

#[test]
fn a_login_held_in_one_case_only_is_stored_as_given() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:octo", "t1").unwrap();
    store_value(&secrets, "github:Work", "t2").unwrap();
    assert_eq!(github_logins(&secrets).unwrap(), vec!["Work", "octo"]);
    assert_eq!(
        github_token(&secrets, "Work").unwrap().as_deref(),
        Some("t2")
    );
}

#[test]
fn a_store_holding_two_spellings_keeps_both_and_replaces_the_one_it_picks() {
    let secrets = MemorySecrets::default();
    secrets.set("github:fm_kept_login", "lower").unwrap();
    secrets.set("github:FM_KEPT_LOGIN", "upper").unwrap();

    store_value(&secrets, "github:fm_kept_login", "t1").unwrap();
    assert_eq!(
        secrets.entries().unwrap(),
        BTreeMap::from([
            ("github:FM_KEPT_LOGIN".to_owned(), "upper".to_owned()),
            ("github:fm_kept_login".to_owned(), "t1".to_owned()),
        ])
    );

    store_value(&secrets, "github:FM_KEPT_LOGIN", "t2").unwrap();
    store_value(&secrets, "github:Fm_Kept_Login", "t3").unwrap();
    assert_eq!(
        secrets.entries().unwrap(),
        BTreeMap::from([
            ("github:FM_KEPT_LOGIN".to_owned(), "t3".to_owned()),
            ("github:fm_kept_login".to_owned(), "t1".to_owned()),
        ])
    );
    assert_eq!(
        github_logins(&secrets).unwrap(),
        vec!["FM_KEPT_LOGIN", "fm_kept_login"]
    );
}

#[test]
fn a_store_that_cannot_list_stores_under_the_name_given() {
    let secrets = Unlisted::default();
    secrets.set("github:fm_kept_login", "t1").unwrap();
    store_value(&secrets, "github:FM_KEPT_LOGIN", "t2").unwrap();
    assert_eq!(
        secrets.0.entries().unwrap(),
        BTreeMap::from([
            ("github:FM_KEPT_LOGIN".to_owned(), "t2".to_owned()),
            ("github:fm_kept_login".to_owned(), "t1".to_owned()),
        ])
    );
}

#[test]
fn a_store_whose_names_cannot_be_read_stores_nothing() {
    let secrets = ListFails(MemorySecrets::default());
    let why = store_value(&secrets, "github:octo", "ghp_secret").unwrap_err();
    assert!(matches!(why, StoreError::Store(_)), "{why:?}");
    assert!(!why.to_string().contains("ghp_secret"));
    assert!(secrets.0.entries().unwrap().is_empty());
}

#[test]
fn a_name_that_is_no_github_login_is_stored_as_given() {
    let secrets = ListFails(MemorySecrets::default());
    store_value(&secrets, GATEWAY, "gw").unwrap();
    store_value(&secrets, VIMS, "vt").unwrap();
    assert_eq!(
        secrets.0.entries().unwrap(),
        BTreeMap::from([
            (GATEWAY.to_owned(), "gw".to_owned()),
            (VIMS.to_owned(), "vt".to_owned()),
        ])
    );
}

#[test]
fn the_cli_stores_a_login_held_in_another_case_under_the_held_name() {
    let secrets = MemorySecrets::default();
    set_from(&secrets, "github:octo", "t1\n".as_bytes()).unwrap();
    set_from(&secrets, "github:OCTO", "t2\n".as_bytes()).unwrap();
    assert_eq!(github_logins(&secrets).unwrap(), vec!["octo"]);
    assert_eq!(
        github_token(&secrets, "octo").unwrap().as_deref(),
        Some("t2")
    );
}

#[test]
fn a_login_that_is_the_default_keeps_its_spelling_while_another_case_is_held() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:fm_bot", "t1").unwrap();
    secrets.set(GITHUB_DEFAULT, "FM_BOT").unwrap();
    store_value(&secrets, "github:FM_BOT", "t2").unwrap();
    assert_eq!(github_logins(&secrets).unwrap(), vec!["FM_BOT", "fm_bot"]);
    assert_eq!(
        github_token(&secrets, "FM_BOT").unwrap().as_deref(),
        Some("t2")
    );
    assert_eq!(
        github_token(&secrets, "fm_bot").unwrap().as_deref(),
        Some("t1")
    );
}

#[test]
fn the_cli_names_the_spelling_it_stored_the_token_under() {
    let secrets = MemorySecrets::default();
    set_from(&secrets, "github:octo", "t1\n".as_bytes()).unwrap();
    assert_eq!(
        set_from(&secrets, "github:OCTO", "t2\n".as_bytes()).unwrap(),
        "github:octo"
    );
    assert_eq!(
        set_from(&secrets, "github:Work", "t3\n".as_bytes()).unwrap(),
        "github:Work"
    );
    assert_eq!(
        stored_message("github:octo"),
        "foundryd secret set github:octo: stored; no restart is needed"
    );
}

#[test]
fn a_login_held_and_default_in_one_spelling_still_folds_another_case_onto_it() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:fm_kept_login", "t1").unwrap();
    secrets.set(GITHUB_DEFAULT, "fm_kept_login").unwrap();
    store_value(&secrets, "github:FM_KEPT_LOGIN", "t2").unwrap();
    assert_eq!(github_logins(&secrets).unwrap(), vec!["fm_kept_login"]);
    assert_eq!(
        github_token(&secrets, "fm_kept_login").unwrap().as_deref(),
        Some("t2")
    );
}

#[test]
fn a_login_typed_in_a_third_case_folds_onto_the_held_one_not_the_default() {
    let secrets = MemorySecrets::default();
    store_value(&secrets, "github:fm_bot", "t1").unwrap();
    secrets.set(GITHUB_DEFAULT, "FM_BOT").unwrap();
    assert_eq!(
        store_value(&secrets, "github:Fm_Bot", "t2").unwrap(),
        "github:fm_bot"
    );
    assert_eq!(github_logins(&secrets).unwrap(), vec!["fm_bot"]);
    assert_eq!(
        github_token(&secrets, "fm_bot").unwrap().as_deref(),
        Some("t2")
    );
}

struct DefaultFails(MemorySecrets);

impl Secrets for DefaultFails {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        if name == GITHUB_DEFAULT {
            return Err(SecretsError::Io {
                path: PathBuf::from("secrets"),
                source: io::Error::other("unreadable"),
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

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.0.names()
    }
}

#[test]
fn a_store_whose_default_cannot_be_read_stores_nothing_for_another_case() {
    let secrets = DefaultFails(MemorySecrets::default());
    store_value(&secrets, "github:fm_bot", "t1").unwrap();
    let error = store_value(&secrets, "github:FM_BOT", "t2").unwrap_err();
    assert!(matches!(error, StoreError::Store(_)), "{error:?}");
    assert!(!error.to_string().contains("t2"));
    assert_eq!(github_logins(&secrets).unwrap(), vec!["fm_bot"]);
    assert_eq!(
        github_token(&secrets, "fm_bot").unwrap().as_deref(),
        Some("t1")
    );
}

mod a_login_github_confirmed {
    use super::*;
    use crate::test_log::Logged;

    struct Refuses {
        held: MemorySecrets,
        name: &'static str,
    }

    impl Refuses {
        fn holding(name: &'static str, token: &str) -> Refuses {
            let held = MemorySecrets::default();
            held.set(name, token).unwrap();
            Refuses { held, name }
        }
    }

    impl Secrets for Refuses {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.held.get(name)
        }

        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            if name == self.name {
                return Err(SecretsError::Io {
                    path: PathBuf::from("secrets"),
                    source: io::Error::other("the disk is full"),
                });
            }
            self.held.set(name, value)
        }

        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.held.update(name, edit)
        }

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.held.names()
        }
    }

    fn held(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn it_is_stored_as_github_spells_it_and_refreshes_every_other_spelling_held() {
        let secrets = MemorySecrets::default();
        secrets.set("github:octocat", "old").unwrap();
        secrets.set("github:OCTOCAT", "older").unwrap();
        secrets.set("github:octocat2", "kept").unwrap();
        secrets.set(GITHUB_DEFAULT, "octocat").unwrap();
        store_confirmed(&secrets, "OctoCat", "new").unwrap();
        assert_eq!(
            secrets.entries().unwrap(),
            held(&[
                (GITHUB_DEFAULT, "octocat"),
                ("github:OCTOCAT", "new"),
                ("github:OctoCat", "new"),
                ("github:octocat", "new"),
                ("github:octocat2", "kept"),
            ])
        );
    }

    #[test]
    fn another_spelling_that_cannot_be_refreshed_is_logged_and_the_sign_in_stands() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let secrets = Refuses::holding("github:octocat", "ghp_old");
        store_confirmed(&secrets, "OctoCat", "ghp_new").unwrap();
        assert_eq!(
            secrets.held.entries().unwrap(),
            held(&[("github:OctoCat", "ghp_new"), ("github:octocat", "ghp_old")])
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("login=octocat"), "{warnings:?}");
        assert!(warnings[0].contains("kept its old token"), "{warnings:?}");
        assert!(!logged.text().contains("ghp_"), "{warnings:?}");
    }

    #[test]
    fn the_spelling_github_gives_not_stored_leaves_every_other_one_as_it_was() {
        let secrets = Refuses::holding("github:OctoCat", "ghp_old");
        secrets.set("github:octocat", "ghp_older").unwrap();
        let why = store_confirmed(&secrets, "OctoCat", "ghp_new").unwrap_err();
        assert!(matches!(why, StoreError::Store(_)), "{why:?}");
        assert_eq!(
            secrets.held.entries().unwrap(),
            held(&[
                ("github:OctoCat", "ghp_old"),
                ("github:octocat", "ghp_older"),
            ])
        );
    }

    #[test]
    fn a_store_that_cannot_list_still_stores_it() {
        let secrets = Unlisted::default();
        store_confirmed(&secrets, "OctoCat", "new").unwrap();
        assert_eq!(
            secrets.0.entries().unwrap(),
            held(&[("github:OctoCat", "new")])
        );
    }

    #[test]
    fn a_store_whose_names_cannot_be_read_stores_nothing() {
        let secrets = ListFails(MemorySecrets::default());
        let why = store_confirmed(&secrets, "OctoCat", "ghp_secret").unwrap_err();
        assert!(matches!(why, StoreError::Store(_)), "{why:?}");
        assert!(secrets.0.entries().unwrap().is_empty());
    }

    #[test]
    fn a_token_or_login_a_paste_would_refuse_is_refused() {
        let secrets = MemorySecrets::default();
        let blank = store_confirmed(&secrets, "OctoCat", " ").unwrap_err();
        assert!(matches!(blank, StoreError::Blank), "{blank:?}");
        let name = store_confirmed(&secrets, "octo/cat", "new").unwrap_err();
        assert!(matches!(name, StoreError::UnknownName), "{name:?}");
        assert!(secrets.entries().unwrap().is_empty());
    }
}

mod a_token_looked_up_in_another_case {
    use super::*;

    fn token(secrets: &dyn Secrets, login: &str) -> Option<String> {
        github_token(secrets, login).unwrap()
    }

    #[test]
    fn the_one_spelling_held_gives_its_token() {
        let secrets = MemorySecrets::default();
        secrets.set("github:FM_BOT", "t1").unwrap();
        assert_eq!(token(&secrets, "fm_bot").as_deref(), Some("t1"));
        assert_eq!(github_logins(&secrets).unwrap(), vec!["FM_BOT"]);
    }

    #[test]
    fn each_spelling_held_gives_its_own_and_a_third_gives_the_first_in_order() {
        let secrets = MemorySecrets::default();
        secrets.set("github:fm_bot", "t2").unwrap();
        secrets.set("github:FM_BOT", "t1").unwrap();
        assert_eq!(token(&secrets, "FM_BOT").as_deref(), Some("t1"));
        assert_eq!(token(&secrets, "fm_bot").as_deref(), Some("t2"));
        assert_eq!(token(&secrets, "Fm_Bot").as_deref(), Some("t1"));
    }

    #[test]
    fn another_account_gives_none() {
        let secrets = MemorySecrets::default();
        secrets.set("github:FM_BOT", "t1").unwrap();
        for login in ["fm-bot", "fm_bot2", "fm_bo", "fm_bot ", ""] {
            assert_eq!(token(&secrets, login), None, "{login:?}");
        }
    }

    #[test]
    fn a_store_that_cannot_list_gives_only_the_exact_spelling() {
        let secrets = Unlisted::default();
        secrets.set("github:FM_BOT", "t1").unwrap();
        assert_eq!(token(&secrets, "fm_bot"), None);
        assert_eq!(token(&secrets, "FM_BOT").as_deref(), Some("t1"));
    }

    #[test]
    fn names_that_cannot_be_read_are_an_error_and_not_a_missing_token() {
        let secrets = ListFails(MemorySecrets::default());
        secrets.set("github:FM_BOT", "t1").unwrap();
        let why = github_token(&secrets, "fm_bot").unwrap_err();
        assert!(matches!(why, SecretsError::Io { .. }), "{why:?}");
    }

    #[test]
    fn a_login_held_exactly_is_found_without_listing_the_names() {
        let secrets = ListFails(MemorySecrets::default());
        secrets.set("github:FM_BOT", "t1").unwrap();
        assert_eq!(token(&secrets, "FM_BOT").as_deref(), Some("t1"));
    }

    #[test]
    fn an_exact_spelling_that_cannot_be_read_is_an_error_and_not_another_spellings_token() {
        let secrets = OneUnreadable(MemorySecrets::default(), "github:fm_bot");
        secrets.set("github:FM_BOT", "t1").unwrap();
        let read = github_token(&secrets, "fm_bot").map(|token| token.is_some());
        assert!(matches!(read, Err(SecretsError::Io { .. })), "{read:?}");
    }

    #[test]
    fn a_name_that_is_not_a_login_gives_none_even_when_one_is_stored_under_it() {
        let secrets = MemorySecrets::default();
        secrets.set("github:not a login!", "t1").unwrap();
        assert!(token(&secrets, "not a login!").is_none());
    }

    struct OneUnreadable(MemorySecrets, &'static str);

    impl Secrets for OneUnreadable {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == self.1 {
                return Err(SecretsError::Io {
                    path: PathBuf::from("secrets"),
                    source: io::Error::other("unreadable"),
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

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.0.names()
        }
    }
}
