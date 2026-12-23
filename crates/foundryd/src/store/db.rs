use rusqlite::types::FromSql;
use rusqlite::{CachedStatement, Connection, Params, Transaction};
use tokio::sync::watch;

use super::StoreError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Touched {
    Local,
    Fleet,
    Thread,
    RunEvents,
    Settings,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Local,
    Fleet,
    Settings,
}

#[cfg(test)]
pub(super) const TABLES: &[(&str, Kind)] = &[
    ("records", Kind::Fleet),
    ("factory_records", Kind::Fleet),
    ("factory_catch_up", Kind::Fleet),
    ("settings", Kind::Settings),
    ("own_version", Kind::Local),
    ("own_factory_version", Kind::Local),
    ("own_thread_count", Kind::Local),
    ("director_covered", Kind::Local),
    ("director_covers_read", Kind::Local),
    ("usage", Kind::Local),
    ("storage", Kind::Local),
    ("cleanups", Kind::Local),
];

impl Touched {
    #[cfg(test)]
    pub(super) fn allows(self, table: &str) -> bool {
        let Some(&(_, kind)) = TABLES.iter().find(|(name, _)| *name == table) else {
            return false;
        };
        match (self, kind) {
            (_, Kind::Local)
            | (Self::Fleet | Self::Thread, Kind::Fleet)
            | (Self::Settings, Kind::Settings) => true,
            (Self::RunEvents, Kind::Fleet) => table == "factory_records",
            _ => false,
        }
    }
}

#[cfg(test)]
type Wrote = std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;

pub(super) struct Db {
    conn: Connection,
    count: u64,
    fleet: u64,
    thread: u64,
    settings: u64,
    changed: watch::Sender<u64>,
    #[cfg(test)]
    wrote: Wrote,
}

impl Db {
    pub(super) fn new(conn: Connection) -> Self {
        #[cfg(test)]
        let (conn, wrote) = watch_tables(conn);
        Self {
            conn,
            count: 1,
            fleet: 1,
            thread: 1,
            settings: 1,
            changed: watch::Sender::new(1),
            #[cfg(test)]
            wrote,
        }
    }

    pub(super) fn read(&self, sql: &str) -> Result<CachedStatement<'_>, StoreError> {
        let statement = self.conn.prepare_cached(sql)?;
        if !statement.readonly() {
            return Err(rusqlite::Error::InvalidQuery.into());
        }
        Ok(statement)
    }

    pub(super) fn pragma<T: FromSql>(&self, name: &str) -> Result<T, StoreError> {
        Ok(self.conn.pragma_query_value(None, name, |row| row.get(0))?)
    }

    pub(super) fn write<T>(
        &mut self,
        touched: Touched,
        work: impl FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        #[cfg(test)]
        self.wrote
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let before = self.conn.total_changes();
        let tx = self.conn.transaction()?;
        let done = work(&tx)?;
        #[cfg(test)]
        for table in self
            .wrote
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            assert!(
                touched.allows(table),
                "a write declared {touched:?} changed {table}"
            );
        }
        tx.commit()?;
        if self.conn.total_changes() != before {
            match touched {
                Touched::Fleet => self.fleet += 1,
                Touched::Thread => {
                    self.fleet += 1;
                    self.thread += 1;
                }
                Touched::Settings => self.settings += 1,
                Touched::Local | Touched::RunEvents => {}
            }
            self.count += 1;
            let _ = self.changed.send(self.count);
        }
        Ok(done)
    }

    pub(super) fn memo(&self, sql: &'static str, params: impl Params) -> rusqlite::Result<usize> {
        if !is_temp(sql) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        self.conn.prepare_cached(sql)?.execute(params)
    }

    pub(super) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(super) fn revision(&self) -> Result<(u64, i64), StoreError> {
        Ok((self.count, self.pragma("data_version")?))
    }

    pub(super) fn fleet_revision(&self) -> Result<(u64, i64), StoreError> {
        Ok((self.fleet, self.pragma("data_version")?))
    }

    pub(super) fn thread_revision(&self) -> Result<(u64, i64), StoreError> {
        Ok((self.thread, self.pragma("data_version")?))
    }

    pub(super) fn settings_revision(&self) -> Result<(u64, i64), StoreError> {
        Ok((self.settings, self.pragma("data_version")?))
    }

    #[cfg(test)]
    pub(super) fn conn(&self) -> &Connection {
        &self.conn
    }
}

fn is_temp(sql: &str) -> bool {
    sql.starts_with("CREATE TEMP TABLE IF NOT EXISTS ")
        || sql.starts_with("INSERT INTO temp.")
        || sql.starts_with("INSERT OR IGNORE INTO temp.")
}

#[cfg(test)]
fn watch_tables(mut conn: Connection) -> (Connection, Wrote) {
    let wrote: Wrote = std::sync::Arc::default();
    let into = std::sync::Arc::clone(&wrote);
    conn.update_hook(Some(
        move |_: rusqlite::hooks::Action, db: &str, table: &str, _: i64| {
            if db == "main" {
                into.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(table.to_owned());
            }
        },
    ))
    .expect("a test store watches the tables its writes touch");
    (conn, wrote)
}
