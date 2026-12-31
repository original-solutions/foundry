use super::*;

mod the_copy_after_a_save {
    use std::time::Duration;

    use super::*;

    const KEY: SettingKey = SettingKey::ProjectFactory(ProjectId(uuid::Uuid::from_u128(7)));
    const LOOKED: Duration = Duration::from_millis(500);
    const LONG: Duration = Duration::from_secs(60);

    fn stamp(seq: u64) -> Stamp {
        Stamp {
            seq,
            by: MachineId(uuid::Uuid::from_u128(1)),
        }
    }

    fn copy_at(seq: u64) -> SharedSettings {
        SharedSettings {
            seq,
            stamps: [(StampKey::Setting(KEY), stamp(seq))].into(),
            ..SharedSettings::default()
        }
    }

    fn store_in(dir: &tempfile::TempDir) -> Arc<Mutex<Store>> {
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        assert!(store.apply_settings(copy_at(1)).unwrap());
        Arc::new(Mutex::new(store))
    }

    #[tokio::test]
    async fn a_wait_for_the_copy_reads_the_settings_again_only_when_the_store_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let keys = [KEY];
        let wait = copy_since(&store, &keys, stamp(2), LONG);
        tokio::pin!(wait);
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

        let unannounced = serde_json::to_string(&copy_at(2)).unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute("UPDATE settings SET seq = 2, settings = ?1", [&unannounced])
            .unwrap();
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

        assert!(lock(&store).apply_settings(copy_at(3)).unwrap());
        let held = tokio::time::timeout(LONG / 2, wait).await.unwrap();
        assert_eq!(held, Some(copy_at(3)));
    }

    #[tokio::test]
    async fn a_wait_ends_at_its_limit_when_the_copy_that_came_is_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let keys = [KEY];
        let wait = copy_since(&store, &keys, stamp(3), LOOKED * 2);
        tokio::pin!(wait);
        assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);
        assert!(lock(&store).apply_settings(copy_at(2)).unwrap());
        assert_eq!(wait.await, None);
    }
}

#[test]
fn every_fleet_setting_has_a_refusal_sentence_of_its_own() {
    let Value::Object(fields) = serde_json::to_value(FactorySettings::default()).unwrap() else {
        panic!("the factory settings are not an object");
    };
    let sentences: std::collections::BTreeSet<String> = fields
        .keys()
        .map(|key| fleet_field_takes(key).unwrap_or_else(|| panic!("{key} has no sentence")))
        .collect();
    assert_eq!(sentences.len(), fields.len(), "{sentences:?}");
    assert_eq!(fleet_field_takes("not_a_setting"), None);
}

#[test]
fn a_model_or_effort_that_could_be_read_as_an_option_is_refused() {
    for good in ["high", "claude-opus-5-5", "max"] {
        assert!(one_word("an effort", good).is_ok(), "{good}");
    }
    for bad in ["", "-x", "--dangerously", "two words", "tab\there", "nl\n"] {
        assert!(one_word("an effort", bad).is_err(), "{bad:?}");
    }
}
