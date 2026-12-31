use foundry_proto::ids::{ProjectId, WorkspaceId};
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::db::Touched;
use super::{Store, StoreError};

const DAY: i64 = 86_400;
const KEEP: i64 = 90 * DAY;
const FREED_OVER: i64 = 7 * DAY;
const STUCK_TRIES: i64 = 3;
const PAGE: i64 = 100;

macro_rules! columns {
    () => {
        "id, at, ended, project, workspace, name, kind, reason, folder, state, bytes, tries, error"
    };
}

pub(super) const OPEN_CLEANUP_OF_FOLDER: &str =
    "SELECT id FROM cleanups WHERE folder = ?1 AND state <> 'done'";
pub(super) const OPEN_CLEANUPS: &str = concat!(
    "SELECT ",
    columns!(),
    " FROM cleanups WHERE state <> 'done' ORDER BY id DESC"
);
pub(super) const STUCK_CLEANUPS: &str =
    "SELECT COUNT(*) FROM cleanups WHERE state <> 'done' AND tries >= ?1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleaned {
    pub project: Option<ProjectId>,
    pub workspace: Option<WorkspaceId>,
    pub name: Option<String>,
    pub kind: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CleanupState {
    Waiting,
    Failed,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleanup {
    pub id: i64,
    pub at: i64,
    pub ended: Option<i64>,
    pub project: Option<ProjectId>,
    pub workspace: Option<WorkspaceId>,
    pub name: Option<String>,
    pub kind: String,
    pub reason: String,
    pub folder: Option<WorkspaceId>,
    pub state: CleanupState,
    pub bytes: Option<u64>,
    pub tries: u32,
    pub error: Option<String>,
}

impl Store {
    pub fn start_cleanup(
        &mut self,
        folder: WorkspaceId,
        at: i64,
        cleaned: &Cleaned,
    ) -> Result<i64, StoreError> {
        let folder = folder.to_string();
        self.db.write(Touched::Local, |tx| {
            let held = tx
                .prepare_cached(OPEN_CLEANUP_OF_FOLDER)?
                .query_row(params![folder], |row| row.get(0))
                .optional()?;
            if let Some(id) = held {
                return Ok(id);
            }
            tx.prepare_cached(
                "INSERT INTO cleanups
                     (at, project, workspace, name, kind, reason, folder, state, tries)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'waiting', 0)",
            )?
            .execute(params![
                at,
                cleaned.project.map(|id| id.to_string()),
                cleaned.workspace.map(|id| id.to_string()),
                cleaned.name,
                cleaned.kind,
                cleaned.reason,
                folder,
            ])?;
            Ok(tx.last_insert_rowid())
        })
    }

    pub fn record_cleanup_in_place(
        &mut self,
        at: i64,
        ended: i64,
        cleaned: &Cleaned,
    ) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached(
                "INSERT INTO cleanups
                     (at, ended, project, workspace, name, kind, reason, state, tries)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'done', 0)",
            )?
            .execute(params![
                at,
                ended,
                cleaned.project.map(|id| id.to_string()),
                cleaned.workspace.map(|id| id.to_string()),
                cleaned.name,
                cleaned.kind,
                cleaned.reason,
            ])?;
            Ok(())
        })
    }

    pub fn measure_cleanup(&mut self, id: i64, bytes: u64) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached("UPDATE cleanups SET bytes = ?2 WHERE id = ?1 AND bytes IS NULL")?
                .execute(params![id, i64::try_from(bytes).unwrap_or(i64::MAX)])?;
            Ok(())
        })
    }

    pub fn finish_cleanup(&mut self, id: i64, ended: i64) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached("UPDATE cleanups SET state = 'done', ended = ?2 WHERE id = ?1")?
                .execute(params![id, ended])?;
            Ok(())
        })
    }

    pub fn fail_cleanup(&mut self, id: i64, error: &str) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached(
                "UPDATE cleanups SET state = 'failed', tries = tries + 1, error = ?2
                 WHERE id = ?1",
            )?
            .execute(params![id, error])?;
            Ok(())
        })
    }

    pub fn lose_cleanup(&mut self, id: i64, ended: i64) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached(
                "UPDATE cleanups SET state = 'done', ended = ?2, bytes = NULL
                 WHERE id = ?1 AND state <> 'done'",
            )?
            .execute(params![id, ended])?;
            Ok(())
        })
    }

    pub fn forget_cleanups(&mut self, now: i64) -> Result<(), StoreError> {
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached("DELETE FROM cleanups WHERE state = 'done' AND ended <= ?1")?
                .execute(params![now - KEEP])?;
            Ok(())
        })
    }

    pub fn open_cleanups(&self) -> Result<Vec<Cleanup>, StoreError> {
        let mut query = self.db.read(OPEN_CLEANUPS)?;
        let rows = query.query_map([], cleanup)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn done_cleanups(&self, before: Option<i64>) -> Result<Vec<Cleanup>, StoreError> {
        let mut query = self.db.read(concat!(
            "SELECT ",
            columns!(),
            " FROM cleanups WHERE state = 'done' AND (?1 IS NULL OR id < ?1)
             ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = query.query_map(params![before, PAGE], cleanup)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn cleanup_bytes_freed(&self, now: i64) -> Result<u64, StoreError> {
        let mut query = self.db.read(
            "SELECT COALESCE(SUM(bytes), 0) FROM cleanups WHERE state = 'done' AND ended > ?1",
        )?;
        let freed: i64 = query.query_row(params![now - FREED_OVER], |row| row.get(0))?;
        Ok(freed.unsigned_abs())
    }

    pub fn stuck_cleanups(&self) -> Result<u32, StoreError> {
        let mut query = self.db.read(STUCK_CLEANUPS)?;
        Ok(query.query_row(params![STUCK_TRIES], |row| row.get(0))?)
    }
}

fn cleanup(row: &Row<'_>) -> rusqlite::Result<Cleanup> {
    Ok(Cleanup {
        id: row.get(0)?,
        at: row.get(1)?,
        ended: row.get(2)?,
        project: parsed(row, 3)?.map(ProjectId),
        workspace: parsed(row, 4)?.map(WorkspaceId),
        name: row.get(5)?,
        kind: row.get(6)?,
        reason: row.get(7)?,
        folder: parsed(row, 8)?.map(WorkspaceId),
        state: match row.get::<_, String>(9)?.as_str() {
            "waiting" => CleanupState::Waiting,
            "failed" => CleanupState::Failed,
            "done" => CleanupState::Done,
            other => return Err(unreadable(9, format!("no cleanup state is {other}").into())),
        },
        bytes: row.get::<_, Option<i64>>(10)?.map(i64::unsigned_abs),
        tries: row.get(11)?,
        error: row.get(12)?,
    })
}

fn parsed(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<uuid::Uuid>> {
    row.get::<_, Option<String>>(index)?
        .map(|text| uuid::Uuid::parse_str(&text).map_err(|e| unreadable(index, e.into())))
        .transpose()
}

fn unreadable(index: usize, why: Box<dyn std::error::Error + Send + Sync>) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, Type::Text, why)
}
