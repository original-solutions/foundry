use foundry_proto::ids::WorkspaceId;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::db::Touched;
use super::{Store, StoreError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measurement {
    pub at: i64,
    pub size: u64,
    pub free: u64,
    pub worktrees: u64,
    pub build_files: u64,
    pub clones: u64,
    pub foundry: u64,
    pub other: Option<u64>,
    pub unread: u64,
    pub workspaces: Vec<WorkspaceSize>,
    pub unclaimed: Vec<NamedSize>,
    pub outside: Vec<NamedSize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSize {
    pub id: WorkspaceId,
    pub worktree: u64,
    pub build_files: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NamedSize {
    pub name: String,
    pub bytes: u64,
}

impl Store {
    pub fn keep_measurement(&mut self, measurement: &Measurement) -> Result<(), StoreError> {
        let json = serde_json::to_string(measurement)?;
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached(
                "INSERT INTO storage (only, measurement) VALUES (1, ?1)
                 ON CONFLICT (only) DO UPDATE SET measurement = excluded.measurement",
            )?
            .execute(params![json])?;
            Ok(())
        })
    }

    pub fn measurement(&self) -> Result<Option<Measurement>, StoreError> {
        let json: Option<String> = self
            .db
            .read("SELECT measurement FROM storage")?
            .query_row([], |row| row.get(0))
            .optional()?;
        Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(at: i64) -> Measurement {
        Measurement {
            at,
            size: 1_000,
            free: 400,
            worktrees: 100,
            build_files: 200,
            clones: 50,
            foundry: 25,
            other: Some(225),
            unread: 3,
            workspaces: vec![WorkspaceSize {
                id: WorkspaceId::random(),
                worktree: 60,
                build_files: 200,
            }],
            unclaimed: vec![NamedSize {
                name: "left-behind".into(),
                bytes: 40,
            }],
            outside: vec![NamedSize {
                name: ".cache".into(),
                bytes: 2_000_000_000,
            }],
        }
    }

    #[test]
    fn a_reopened_store_still_has_the_newest_measurement_whatever_time_it_carries() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("foundry.db");
        let mut store = Store::open(&file).unwrap();
        assert_eq!(store.measurement().unwrap(), None);

        store.keep_measurement(&measurement(9_000)).unwrap();
        let newest = Measurement {
            other: None,
            ..measurement(5_000)
        };
        store.keep_measurement(&newest).unwrap();
        drop(store);

        let store = Store::open(&file).unwrap();
        assert_eq!(store.measurement().unwrap(), Some(newest));
    }

    #[test]
    fn a_measurement_is_not_a_record_and_never_syncs() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        store.keep_measurement(&measurement(1)).unwrap();
        assert!(
            store
                .since(foundry_proto::ids::MachineId::random(), 0)
                .unwrap()
                .is_empty()
        );
        assert!(store.versions().unwrap().is_empty());
    }
}
