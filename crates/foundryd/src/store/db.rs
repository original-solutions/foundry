use rusqlite::types::FromSql;
use rusqlite::{CachedStatement, Connection, Params, Transaction};
use tokio::sync::watch;

use super::StoreError;

pub(super) struct Db {
    conn: Connection,
    count: u64,
    changed: watch::Sender<u64>,
}

impl Db {
    pub(super) fn new(conn: Connection) -> Self {
        Self {
            conn,
            count: 1,
            changed: watch::Sender::new(1),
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
        work: impl FnOnce(&Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let before = self.conn.total_changes();
        let tx = self.conn.transaction()?;
        let done = work(&tx)?;
        tx.commit()?;
        if self.conn.total_changes() != before {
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
