use std::io;
use std::sync::{Arc, Mutex};

use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{Project, SettingKey, SharedSettings, Stamp, StampKey};
use rusqlite::params;
use tempfile::TempDir;

use super::*;

const LATER_KEY: &str = "later:00000000-0000-0000-0000-000000000001";

fn open() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("foundry.db")).unwrap();
    (dir, store)
}

fn hold(store: &Store, seq: u64, json: &str) {
    store
        .conn
        .execute(
            "INSERT INTO settings (only, seq, settings) VALUES (1, ?1, ?2)",
            params![i64::try_from(seq).unwrap(), json],
        )
        .unwrap();
}

#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn logged<T>(read: impl FnOnce() -> T) -> (T, String) {
    let logged = Logged::default();
    let writer = logged.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let value = tracing::subscriber::with_default(subscriber, read);
    let text = String::from_utf8(logged.0.lock().unwrap().clone()).unwrap();
    (value, text)
}

fn settings_a_later_build_wrote() -> (String, SharedSettings) {
    let by = MachineId(uuid::Uuid::from_u128(5));
    let project = Project {
        id: ProjectId(uuid::Uuid::from_u128(6)),
        name: "web".into(),
        repo: "acme/web".into(),
    };
    let key = SettingKey::Project(project.id);
    let stamp = Stamp { seq: 3, by };
    let json = serde_json::json!({
        "seq": 3,
        "machines": [],
        "priority": [],
        "projects": [project],
        "limits": {},
        "stamps": {
            key.to_string(): stamp,
            LATER_KEY: { "seq": 2, "by": by },
        },
        "overwritten": {
            LATER_KEY: { "kept": null, "lost": null, "lost_stamp": { "seq": 1, "by": by } },
            key.to_string(): {
                "kept": { "setting": "later", "value": {} },
                "lost": null,
                "lost_stamp": { "seq": 1, "by": by },
            },
        },
        "host": { "later": { "kind": "later" } },
    });
    let readable = SharedSettings {
        seq: 3,
        projects: vec![project],
        stamps: [(StampKey::Setting(key), stamp)].into(),
        ..SharedSettings::default()
    };
    (json.to_string(), readable)
}

#[test]
fn settings_a_later_build_wrote_are_read_past_what_this_build_cannot_name() {
    let (json, readable) = settings_a_later_build_wrote();
    assert!(serde_json::from_str::<SharedSettings>(&json).is_err());
    let (_dir, store) = open();
    hold(&store, 3, &json);
    assert_eq!(store.settings().unwrap(), readable);
    assert_eq!(store.settings_since(None).unwrap(), Some(readable));
    assert_eq!(store.settings_since(Some(3)).unwrap(), None);
}

#[test]
fn a_lenient_read_leaves_the_held_row_as_it_was() {
    let (json, _) = settings_a_later_build_wrote();
    let (_dir, store) = open();
    hold(&store, 3, &json);
    store.settings().unwrap();
    let held: String = store
        .conn
        .query_row("SELECT settings FROM settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(held, json);
}

#[test]
fn a_held_row_that_is_not_settings_is_still_an_error() {
    let (_dir, store) = open();
    hold(&store, 1, "{");
    assert!(matches!(store.settings(), Err(StoreError::Json(_))));
    assert!(matches!(
        store.settings_since(None),
        Err(StoreError::Json(_))
    ));
}

#[test]
fn a_held_row_neither_parse_reads_gives_the_strict_parse_error() {
    let (_dir, store) = open();
    let by = MachineId(uuid::Uuid::nil());
    let json = serde_json::json!({ "stamps": { LATER_KEY: { "seq": 1, "by": by } } });
    hold(&store, 1, &json.to_string());
    let Err(StoreError::Json(error)) = store.settings() else {
        panic!("a row with no seq is read");
    };
    assert!(error.to_string().contains("names no setting"), "{error}");
}

#[test]
fn a_lenient_read_warns_once_with_the_count_and_a_strict_read_does_not_warn() {
    let (json, readable) = settings_a_later_build_wrote();
    let (_dir, store) = open();
    hold(&store, 3, &json);
    let (read, text) = logged(|| store.settings().unwrap());
    assert_eq!(read, readable);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("dropped=4"), "{text}");

    let (_dir, store) = open();
    let strict = serde_json::to_string(&readable).unwrap();
    hold(&store, 3, &strict);
    let (read, text) = logged(|| store.settings().unwrap());
    assert_eq!(read, readable);
    assert_eq!(text, "");
}
