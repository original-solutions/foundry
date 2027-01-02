//! SQLite schema, migrations and record upsert.
//!
//! One database per machine holds every machine's records and the shared settings. A record
//! is taken only from its owner and only when its version is higher than the copy held, so
//! a record arriving late or twice changes nothing. Records are ordered by version, never by
//! a time: two machines' clocks may disagree.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::watch;

use db::{Db, Touched};

use foundry_proto::factory::RunId;
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use foundry_proto::settings::SharedSettings;
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::lock::lock;

pub mod cleanups;
mod db;
pub mod factory;
#[cfg(test)]
mod settings_tests;
mod storage;
#[cfg(test)]
mod tests;

pub use storage::{Measurement, NamedSize, WorkspaceSize};

/// The schema, one step per entry. A file's `user_version` counts the steps it has had, so
/// a step once released is never edited: a change is a new step at the end.
///
/// A rollback, or going back by hand with `install`, runs the previous build on the file a
/// newer build migrated. That build skips the steps it does not know and keeps working, so
/// a step may only add tables, non-unique indexes or nullable columns. It must never drop,
/// rename or change the meaning of an existing table or column, and nothing it adds may
/// refuse a write the previous build makes: the previous build still reads and writes them.
/// Rows a newer build stored that the previous build cannot parse are another matter: see
/// [`Store::since`].
///
/// The newer build comes back to the same file, and its step does not run again. Meanwhile
/// the previous build inserted rows with nothing in the added columns, updated rows without
/// touching them, and stored nothing in the added tables. So the newer build treats an added
/// column as empty or out of date and rebuilds it from the columns the previous build
/// writes, and never counts on a step having filled in existing rows. The test
/// `every_later_migration_step_only_adds` checks the add-only part for each step after the
/// first.
const MIGRATIONS: &[&str] = &[
    // 1: records keyed by kind and id, the owner's own version counter, shared settings.
    "CREATE TABLE records (
         kind TEXT NOT NULL,
         id TEXT NOT NULL,
         owner TEXT NOT NULL,
         version INTEGER NOT NULL,
         record TEXT NOT NULL,
         PRIMARY KEY (kind, id)
     );
     CREATE INDEX records_by_owner ON records (owner, version);
     CREATE TABLE own_version (
         only INTEGER PRIMARY KEY CHECK (only = 1),
         version INTEGER NOT NULL
     );
     INSERT INTO own_version (only, version) VALUES (1, 0);
     CREATE TABLE settings (
         only INTEGER PRIMARY KEY CHECK (only = 1),
         seq INTEGER NOT NULL,
         settings TEXT NOT NULL
     );",
    // 2: factory records keyed by kind and id, and the owner's own factory version counter.
    // The counter has no row until the first version is taken.
    "CREATE TABLE factory_records (
         kind TEXT NOT NULL,
         id TEXT NOT NULL,
         owner TEXT NOT NULL,
         version INTEGER NOT NULL,
         record TEXT NOT NULL,
         PRIMARY KEY (kind, id)
     );
     CREATE INDEX factory_records_by_owner ON factory_records (owner, version);
     CREATE TABLE own_factory_version (
         only INTEGER PRIMARY KEY CHECK (only = 1),
         version INTEGER NOT NULL
     );",
    // 3: session rows by their terminal and by their workspace, so one session is found
    // without reading every owner's. SQLite keeps both up to date on every write, the previous
    // build's included.
    "CREATE INDEX records_session_by_terminal
         ON records (json_extract(record, '$.body.terminal'), version) WHERE kind = 'session';
     CREATE INDEX records_session_by_workspace
         ON records (json_extract(record, '$.body.workspace'), version) WHERE kind = 'session';",
    // 4: per peer, the protocol the last link to it spoke and the highest on which a catch-up
    // of its factory records from zero ran to its end (`factory::CatchUp`).
    "CREATE TABLE factory_catch_up (
         peer TEXT NOT NULL PRIMARY KEY,
         spoke INTEGER NOT NULL,
         done INTEGER
     );",
    // 5: this machine's CPU and memory utilisation, one row a minute (`crate::usage`). `at` is
    // Unix seconds from this machine's clock, floored to the minute. Local history: these rows
    // are not records and never sync.
    "CREATE TABLE usage (
         at INTEGER NOT NULL PRIMARY KEY,
         cpu REAL NOT NULL,
         memory REAL NOT NULL
     );",
    "CREATE INDEX factory_records_relay_by_owner
         ON factory_records (owner, version)
         WHERE kind IN ('host_session', 'host_workspace');
     CREATE INDEX factory_records_run_event_name
         ON factory_records (
             CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END,
             id
         )
         WHERE kind = 'run_event';
     CREATE INDEX records_by_owner_kind
         ON records (owner, kind, version);
     CREATE INDEX records_live_workspaces
         ON records (version)
         WHERE kind = 'workspace'
             AND CASE WHEN json_valid(record) THEN json_extract(record, '$.deleted') END IS NOT 1;",
    "CREATE TABLE storage (
         only INTEGER PRIMARY KEY CHECK (only = 1),
         measurement TEXT NOT NULL
     );",
    "CREATE INDEX factory_records_away_by_owner
         ON factory_records (owner, version)
         WHERE kind = 'away_post';
     CREATE INDEX factory_records_away_by_post
         ON factory_records (
             CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.slot') END,
             CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.raised_at') END
         )
         WHERE kind = 'away_post';",
    "CREATE TABLE cleanups (
         id INTEGER PRIMARY KEY AUTOINCREMENT,
         at INTEGER NOT NULL,
         ended INTEGER,
         project TEXT,
         workspace TEXT,
         name TEXT,
         kind TEXT NOT NULL,
         reason TEXT NOT NULL,
         folder TEXT,
         state TEXT NOT NULL,
         bytes INTEGER,
         tries INTEGER NOT NULL,
         error TEXT
     );",
    "CREATE TABLE own_thread_count (
         only INTEGER PRIMARY KEY CHECK (only = 1),
         count INTEGER NOT NULL
     );",
    "CREATE INDEX factory_records_run_event_time ON factory_records (
         CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END,
         CASE WHEN json_valid(record) THEN
             CASE WHEN json_type(record, '$.body.ms') = 'integer'
                 AND json_extract(record, '$.body.ms') >= 0
                 THEN json_extract(record, '$.body.ms') END END)
       WHERE kind = 'run_event';",
    "CREATE INDEX factory_records_schedule_event_name
         ON factory_records (
             CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event.event') END,
             CASE WHEN json_valid(record) THEN json_extract(record, '$.body.at') END
         )
         WHERE kind = 'schedule_event';",
    "CREATE TABLE director_covered (
         entry TEXT PRIMARY KEY NOT NULL
     );
     CREATE TABLE director_covers_read (
         summary TEXT PRIMARY KEY NOT NULL,
         version INTEGER NOT NULL
     );",
    "CREATE INDEX factory_records_queue_joined
         ON factory_records (id)
         WHERE kind = 'run_event' AND CASE WHEN json_valid(record) THEN
             json_extract(record, '$.body.event') = 'step_changed'
             AND substr(json_extract(record, '$.body.data.step'), 1, 13) = 'queue-joined '
         END;",
    "CREATE INDEX cleanups_open ON cleanups (id) WHERE state <> 'done';",
    "CREATE INDEX factory_records_director_act_issue
         ON factory_records (
             CASE WHEN json_valid(record) THEN
                 lower(json_extract(record, '$.body.act.repo')) END,
             CASE WHEN json_valid(record) THEN
                 CAST(json_extract(record, '$.body.act.issue') AS TEXT) END
         )
         WHERE kind = 'director_action';",
];

/// The session row with an id, by the records table's key.
const SESSION_BY_ID: &str =
    "SELECT version, record FROM records WHERE kind = 'session' AND id = ?1";

/// The session rows of a terminal, by `records_session_by_terminal`, highest version first.
const SESSION_ON_TERMINAL: &str = "SELECT version, record FROM records WHERE kind = 'session' \
     AND json_extract(record, '$.body.terminal') = ?1 ORDER BY version DESC";

/// The session rows of a workspace, by `records_session_by_workspace`, highest version first.
const SESSION_IN_WORKSPACE: &str = "SELECT version, record FROM records WHERE kind = 'session' \
     AND json_extract(record, '$.body.workspace') = ?1 ORDER BY version DESC";

/// One minute of this machine's utilisation, as [`Store::usage_since`] reads it.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsageRow {
    /// Unix seconds from this machine's clock, floored to the minute.
    pub at: i64,
    /// CPU busy across all cores over the minute, 0 to 100.
    pub cpu: f64,
    /// Memory in use at the minute's end, 0 to 100.
    pub memory: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sums {
    pub minutes: u32,
    pub cpu: f64,
    pub cpu_max: f64,
    pub memory: f64,
    pub memory_max: f64,
}

impl Sums {
    pub fn minute(cpu: f64, memory: f64) -> Self {
        Self {
            minutes: 1,
            cpu,
            cpu_max: cpu,
            memory,
            memory_max: memory,
        }
    }

    pub fn add(&mut self, other: Sums) {
        self.minutes += other.minutes;
        self.cpu += other.cpu;
        self.cpu_max = self.cpu_max.max(other.cpu_max);
        self.memory += other.memory;
        self.memory_max = self.memory_max.max(other.memory_max);
    }
}

/// What [`Store::apply`] did with a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The record was new, or newer than the copy held, and is now stored.
    Stored,
    /// The copy held has an equal or higher version. Nothing changed.
    Stale,
    /// The record came from a machine that is not its owner, or claims a record another
    /// machine owns. Nothing changed.
    NotOwner,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("store: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("store: a record or the settings could not be written or read as JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "store: {what} {value} is larger than the store can hold ({})",
        i64::MAX
    )]
    TooLarge { what: &'static str, value: u64 },
    #[error("store: a Director thread entry was refused beside the record it reports: {0:?}")]
    ThreadEntry(Applied),
}

pub const USAGE_ROLLUP_STEP: i64 = 900;

fn rollup_slot(at: i64) -> i64 {
    at.div_euclid(USAGE_ROLLUP_STEP) * USAGE_ROLLUP_STEP
}

const LIVE_WORKSPACES: &str = "SELECT record FROM records INDEXED BY records_live_workspaces \
     WHERE kind = 'workspace' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.deleted') END IS NOT 1 \
     ORDER BY version";

const LIVE_SESSION_COUNT: &str = "SELECT record FROM records INDEXED BY records_by_owner_kind \
     WHERE owner = ?1 AND kind = 'session'";

struct UsageRollup {
    data_version: i64,
    sums: Vec<(i64, Sums)>,
}

#[cfg(test)]
fn fault_on(faults: &std::cell::RefCell<BTreeMap<Op, usize>>, op: Op) -> Result<(), StoreError> {
    let mut faults = faults.borrow_mut();
    match faults.get_mut(&op) {
        Some(left) if *left > 0 => {
            *left -= 1;
            Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                None,
            )))
        }
        _ => Ok(()),
    }
}

type CachedSettings = ((u64, i64), Arc<SharedSettings>);

#[derive(Default)]
pub(crate) struct SessionRows {
    pub(crate) records: Vec<Record<Session>>,
    pub(crate) unreadable: Vec<UnreadableSession>,
}

pub(crate) struct UnreadableSession {
    pub(crate) id: String,
    pub(crate) version: u64,
    pub(crate) text: String,
}

/// One machine's SQLite database.
pub struct Store {
    db: Db,
    usage_rollup: RefCell<Option<UsageRollup>>,
    settings_cache: RefCell<Option<CachedSettings>>,
    #[cfg(test)]
    faults: std::cell::RefCell<BTreeMap<Op, usize>>,
}

#[derive(Clone)]
pub struct SharedStore(Arc<Mutex<Store>>);

impl SharedStore {
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    pub fn inner(&self) -> &Arc<Mutex<Store>> {
        &self.0
    }

    pub fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.0)
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> T + Send + 'static,
    ) -> T {
        let shared = self.clone();
        match tokio::task::spawn_blocking(move || work(&mut shared.lock())).await {
            Ok(value) => value,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => std::future::pending().await,
        }
    }
}

impl From<Arc<Mutex<Store>>> for SharedStore {
    fn from(store: Arc<Mutex<Store>>) -> Self {
        Self(store)
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Op {
    Apply(&'static str),
    ApplyFactory,
    DirectorThread,
    SessionTurn,
    SessionsOf,
    Since,
    SlotEvents,
    ThreadEntry,
    Workspace,
}

impl Store {
    /// Opens or creates the database at `path` and brings its schema up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        // The write-ahead log with synchronous FULL keeps every commit on disk when it returns,
        // with one fsync instead of the rollback journal's four. NORMAL would save that fsync,
        // but a power cut could then lose this machine's last own versions, which peers may
        // already hold.
        let journal: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if !journal.eq_ignore_ascii_case("wal") {
            // The store still opens, in the journal SQLite kept.
            tracing::warn!(journal, "the store could not move to the write-ahead log");
        }
        conn.set_prepared_statement_cache_capacity(128);
        conn.execute_batch(
            "PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -32768;",
        )?;
        migrate(&mut conn, MIGRATIONS.len())?;
        Ok(Self {
            db: Db::new(conn),
            usage_rollup: RefCell::new(None),
            settings_cache: RefCell::new(None),
            #[cfg(test)]
            faults: std::cell::RefCell::default(),
        })
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        self.db.changes()
    }

    pub fn revision(&self) -> Result<(u64, i64), StoreError> {
        self.db.revision()
    }

    pub(crate) fn fleet_revision(&self) -> Result<(u64, i64), StoreError> {
        self.db.fleet_revision()
    }

    pub(crate) fn thread_revision(&self) -> Result<(u64, i64), StoreError> {
        self.db.thread_revision()
    }

    pub fn settings_shared(&self) -> Result<Arc<SharedSettings>, StoreError> {
        let rev = self.db.settings_revision()?;
        if let Some(hit) = self
            .settings_cache
            .borrow()
            .as_ref()
            .filter(|(cached, _)| *cached == rev)
            .map(|(_, s)| Arc::clone(s))
        {
            return Ok(hit);
        }
        let loaded = Arc::new(self.settings()?);
        *self.settings_cache.borrow_mut() = Some((rev, Arc::clone(&loaded)));
        Ok(loaded)
    }

    #[cfg(test)]
    pub(crate) fn fail(&self, op: Op, times: usize) {
        let mut faults = self.faults.borrow_mut();
        if times == 0 {
            faults.remove(&op);
        } else {
            faults.insert(op, times);
        }
    }

    #[cfg(test)]
    pub(crate) fn clear_faults(&self) {
        self.faults.borrow_mut().clear();
    }

    #[cfg(test)]
    pub(crate) fn failing(&self, op: Op) -> usize {
        self.faults.borrow().get(&op).copied().unwrap_or(0)
    }

    #[cfg(test)]
    fn fault(&self, op: Op) -> Result<(), StoreError> {
        fault_on(&self.faults, op)
    }

    /// While `on`, every write fails and reads still work: how a test makes the store refuse
    /// a write. A read-only data folder no longer does, because the write-ahead log's files
    /// stay open beside the store.
    #[cfg(test)]
    pub(crate) fn refuse_writes(&self, on: bool) {
        self.db
            .conn()
            .pragma_update(None, "query_only", on)
            .unwrap();
    }

    /// Stores `record`, received from machine `from`, when `from` owns it and its version is
    /// higher than the copy held. A deleted record is kept, so an older live copy that
    /// arrives later is [`Applied::Stale`] and cannot bring it back.
    pub fn apply(&mut self, record: &AnyRecord, from: MachineId) -> Result<Applied, StoreError> {
        if record.owner() != from {
            return Ok(Applied::NotOwner);
        }
        #[cfg(test)]
        self.fault(Op::Apply(key(record).0))?;
        self.db
            .write(Touched::Fleet, |tx| apply_in_tx(tx, record, from))
    }

    /// Stores a slice of records from `from` in one SQLite transaction, calling `on_not_owner`
    /// for any record `from` does not own. On error, commits the prefix already applied so
    /// nothing before the failing record is lost.
    pub fn apply_batch(
        &mut self,
        records: &[AnyRecord],
        from: MachineId,
        mut on_not_owner: impl FnMut(&AnyRecord),
    ) -> Result<(), StoreError> {
        if records.is_empty() {
            return Ok(());
        }
        self.db.write(Touched::Fleet, |tx| {
            let mut stored_any = false;
            for record in records {
                match apply_in_tx(tx, record, from) {
                    Ok(Applied::Stored) => stored_any = true,
                    Ok(Applied::Stale) => {}
                    Ok(Applied::NotOwner) => on_not_owner(record),
                    Err(error) if stored_any => return Ok(Err(error)),
                    Err(error) => return Err(error),
                }
            }
            Ok(Ok(()))
        })?
    }

    /// The version for this machine's next write of one of its own records. Each call gives
    /// a higher number than the last, across restarts too.
    pub fn own_next_version(&mut self) -> Result<u64, StoreError> {
        self.db.write(Touched::Local, next_own_version)
    }

    pub fn raise_own_versions(&mut self, records: u64, factory: u64) -> Result<bool, StoreError> {
        let (own, own_factory) = self.own_versions()?;
        if records <= own && factory <= own_factory {
            return Ok(false);
        }
        let records = to_sql("version", records)?;
        self.db.write(Touched::Local, |tx| {
            tx.prepare_cached("UPDATE own_version SET version = MAX(version, ?1)")?
                .execute([records])?;
            factory::raise_own_factory_version(tx, factory)
        })?;
        Ok(true)
    }

    fn own_versions(&self) -> Result<(u64, u64), StoreError> {
        let own: i64 = self
            .db
            .read("SELECT version FROM own_version")?
            .query_row([], |row| row.get(0))?;
        Ok((from_sql(own), factory::own_factory_version(&self.db)?))
    }

    pub fn own_left_below(
        &self,
        me: MachineId,
        records: u64,
        factory: u64,
    ) -> Result<(u64, u64), StoreError> {
        let (own, own_factory) = self.own_versions()?;
        let held = |rises: bool, sql: &str| -> Result<u64, StoreError> {
            if !rises {
                return Ok(0);
            }
            let count: i64 = self
                .db
                .read(sql)?
                .query_row([me.to_string()], |row| row.get(0))?;
            Ok(from_sql(count))
        };
        Ok((
            held(
                records > own,
                "SELECT COUNT(*) FROM records WHERE owner = ?1",
            )?,
            held(
                factory > own_factory,
                "SELECT COUNT(*) FROM factory_records WHERE owner = ?1",
            )?,
        ))
    }

    pub fn write_own(
        &mut self,
        make: impl FnOnce(u64) -> AnyRecord,
    ) -> Result<(u64, Applied), StoreError> {
        self.write_own_with_trail(make, None)
    }

    /// Every record held from `owner` with a version above `version`, lowest version first.
    ///
    /// A stored record this build cannot parse, one a newer build left before a rollback, is
    /// an error: `since` never silently skips a stored row. Reading such rows after a
    /// rollback belongs to sync (task 12) and rollback (task 18).
    pub fn since(&self, owner: MachineId, version: u64) -> Result<Vec<AnyRecord>, StoreError> {
        #[cfg(test)]
        self.fault(Op::Since)?;
        self.since_limited(owner, version, usize::MAX)
    }

    /// The first `limit` records [`since`](Self::since) would give, read without the rest, so
    /// a long catch-up can be read one batch at a time. Only the rows it gives are parsed.
    pub fn since_limited(
        &self,
        owner: MachineId,
        version: u64,
        limit: usize,
    ) -> Result<Vec<AnyRecord>, StoreError> {
        // Nothing stored is above i64::MAX, so a larger `version` correctly finds nothing.
        let version = i64::try_from(version).unwrap_or(i64::MAX);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut query = self.db.read(
            "SELECT record FROM records WHERE owner = ?1 AND version > ?2 ORDER BY version \
             LIMIT ?3",
        )?;
        let rows = query.query_map(params![owner.to_string(), version, limit], |row| {
            row.get::<_, String>(0)
        })?;
        let mut records = Vec::new();
        for json in rows {
            records.push(serde_json::from_str(&json?)?);
        }
        Ok(records)
    }

    /// The workspace record with `id`, deleted or not, read by its key without the rest.
    pub fn workspace(&self, id: WorkspaceId) -> Result<Option<Record<Workspace>>, StoreError> {
        #[cfg(test)]
        self.fault(Op::Workspace)?;
        let mut query = self
            .db
            .read("SELECT record FROM records WHERE kind = 'workspace' AND id = ?1")?;
        let json: Option<String> = query
            .query_row(params![id.to_string()], |row| row.get(0))
            .optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        match serde_json::from_str(&json)? {
            AnyRecord::Workspace(record) => Ok(Some(record)),
            // Rows are stored under their own kind, so a workspace row holds a workspace.
            _ => Ok(None),
        }
    }

    pub fn machine_sample(
        &self,
        machine: MachineId,
    ) -> Result<Option<Record<MachineSample>>, StoreError> {
        let mut query = self
            .db
            .read("SELECT record FROM records WHERE kind = 'machine_sample' AND id = ?1")?;
        let json: Option<String> = query
            .query_row(params![machine.to_string()], |row| row.get(0))
            .optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        match serde_json::from_str(&json)? {
            AnyRecord::MachineSample(record) => Ok(Some(record)),
            _ => Ok(None),
        }
    }

    /// The terminal record with `id`, deleted or not, read by its key without the rest.
    pub fn terminal(&self, id: TerminalId) -> Result<Option<Record<Terminal>>, StoreError> {
        let mut query = self
            .db
            .read("SELECT record FROM records WHERE kind = 'terminal' AND id = ?1")?;
        let json: Option<String> = query
            .query_row(params![id.to_string()], |row| row.get(0))
            .optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        match serde_json::from_str(&json)? {
            AnyRecord::Terminal(record) => Ok(Some(record)),
            // Rows are stored under their own kind, so a terminal row holds a terminal.
            _ => Ok(None),
        }
    }

    /// The workspace records not deleted, from every owner, lowest version first. Only
    /// workspace rows are parsed, so a row of another kind this build cannot read does not stop
    /// it.
    pub fn live_workspaces(&self) -> Result<Vec<Record<Workspace>>, StoreError> {
        let mut query = self.db.read(LIVE_WORKSPACES)?;
        let rows = query.query_map([], |row| row.get::<_, String>(0))?;
        let mut records = Vec::new();
        for json in rows {
            if let AnyRecord::Workspace(record) = serde_json::from_str(&json?)?
                && !record.deleted
            {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// The terminal records held from `owner` in workspace `workspace`, deleted ones included,
    /// lowest version first. Only those rows are parsed.
    pub fn terminals_in(
        &self,
        owner: MachineId,
        workspace: WorkspaceId,
    ) -> Result<Vec<Record<Terminal>>, StoreError> {
        let mut query = self.db.read(
            "SELECT record FROM records WHERE owner = ?1 AND kind = 'terminal' \
             AND json_extract(record, '$.body.workspace') = ?2 ORDER BY version",
        )?;
        let rows = query.query_map(params![owner.to_string(), workspace.to_string()], |row| {
            row.get::<_, String>(0)
        })?;
        let mut records = Vec::new();
        for json in rows {
            if let AnyRecord::Terminal(record) = serde_json::from_str(&json?)? {
                records.push(record);
            }
        }
        Ok(records)
    }

    pub fn terminals_by_workspace(
        &self,
        owner: MachineId,
    ) -> Result<HashMap<WorkspaceId, Vec<Record<Terminal>>>, StoreError> {
        let mut query = self.db.read(
            "SELECT record FROM records WHERE owner = ?1 AND kind = 'terminal' ORDER BY version",
        )?;
        let rows = query.query_map(params![owner.to_string()], |row| row.get::<_, String>(0))?;
        let mut records: HashMap<WorkspaceId, Vec<Record<Terminal>>> = HashMap::new();
        for json in rows {
            if let AnyRecord::Terminal(record) = serde_json::from_str(&json?)? {
                records
                    .entry(record.body.workspace)
                    .or_default()
                    .push(record);
            }
        }
        Ok(records)
    }

    /// Live sessions owned by `owner`, as [`Record::is_live`] decides. Only the session rows
    /// of `owner` are read, by `records_by_owner_kind`.
    pub fn live_session_count(&self, owner: MachineId) -> Result<u32, StoreError> {
        let mut query = self.db.read(LIVE_SESSION_COUNT)?;
        let rows = query.query_map(params![owner.to_string()], |row| row.get::<_, String>(0))?;
        let mut live: usize = 0;
        for json in rows {
            if let AnyRecord::Session(r) = serde_json::from_str(&json?)?
                && r.is_live()
                && !r.body.resumes_a_gate()
            {
                live += 1;
            }
        }
        Ok(u32::try_from(live).unwrap_or(u32::MAX))
    }

    /// The session records `owner` wrote that are not deleted, lowest version first. Only
    /// session rows of `owner` are read, and one this build cannot parse, such as a newer
    /// build's, is left out with a warning, so it does not hide the rest.
    pub fn sessions_of(&self, owner: MachineId) -> Result<Vec<Record<Session>>, StoreError> {
        let mut records = self.sessions_and_deleted_of(owner)?;
        records.retain(|record| !record.deleted);
        Ok(records)
    }

    pub fn sessions_and_deleted_of(
        &self,
        owner: MachineId,
    ) -> Result<Vec<Record<Session>>, StoreError> {
        Ok(self.sessions_and_unreadable_of(owner)?.0)
    }

    pub(crate) fn sessions_and_unreadable_of(
        &self,
        owner: MachineId,
    ) -> Result<(Vec<Record<Session>>, Vec<SessionId>), StoreError> {
        let rows = self.session_rows_of(owner)?;
        let unreadable = rows
            .unreadable
            .iter()
            .filter_map(|row| uuid::Uuid::parse_str(&row.id).ok().map(SessionId))
            .collect();
        Ok((rows.records, unreadable))
    }

    pub(crate) fn session_rows_of(&self, owner: MachineId) -> Result<SessionRows, StoreError> {
        #[cfg(test)]
        self.fault(Op::SessionsOf)?;
        self.sessions_above(owner, -1)
    }

    pub(crate) fn sessions_since(
        &self,
        owner: MachineId,
        version: u64,
    ) -> Result<SessionRows, StoreError> {
        #[cfg(test)]
        self.fault(Op::Since)?;
        let version = i64::try_from(version).unwrap_or(i64::MAX);
        self.sessions_above(owner, version)
    }

    fn sessions_above(&self, owner: MachineId, version: i64) -> Result<SessionRows, StoreError> {
        let mut query = self.db.read(
            "SELECT id, version, record FROM records WHERE owner = ?1 AND kind = 'session' \
             AND version > ?2 ORDER BY version",
        )?;
        let rows = query.query_map(params![owner.to_string(), version], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut read = SessionRows::default();
        for row in rows {
            let (id, version, json) = row?;
            match serde_json::from_str(&json) {
                Ok(AnyRecord::Session(record)) => read.records.push(record),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%owner, version, %error, "a session record this build cannot read is left out");
                    read.unreadable.push(UnreadableSession {
                        id,
                        version: u64::try_from(version).unwrap_or(0),
                        text: json,
                    });
                }
            }
        }
        Ok(read)
    }

    /// The session record with `id`, deleted or not, with its owner, read by its key without the
    /// rest. A row this build cannot read is none, as [`sessions_of`](Self::sessions_of) leaves
    /// it out.
    pub fn session(&self, id: SessionId) -> Result<Option<Record<Session>>, StoreError> {
        self.first_session(SESSION_BY_ID, id.to_string(), |_| true)
    }

    /// The session record that runs in terminal `id`, deleted or not, with its owner, read
    /// through an index without the other sessions. Should two name the terminal, the one with
    /// the highest version. A row this build cannot read is left out.
    pub fn session_on(&self, id: TerminalId) -> Result<Option<Record<Session>>, StoreError> {
        self.first_session(SESSION_ON_TERMINAL, id.to_string(), |_| true)
    }

    /// The session record of workspace `id` with the highest version, deleted or not, with its
    /// owner, read through an index without the other sessions. A workspace may have had several
    /// sessions, as a start after an end makes, and only the newest is given. A row this build
    /// cannot read is left out, and the next newest answers.
    pub fn session_in(&self, id: WorkspaceId) -> Result<Option<Record<Session>>, StoreError> {
        self.first_session(SESSION_IN_WORKSPACE, id.to_string(), |_| true)
    }

    pub fn reviewed_head_in(&self, id: WorkspaceId) -> Result<Option<String>, StoreError> {
        let judging = self.first_session(SESSION_IN_WORKSPACE, id.to_string(), |record| {
            record.body.review.is_some() || record.body.gate.is_some()
        })?;
        Ok(judging.and_then(|record| {
            let Session { review, gate, .. } = record.body;
            review
                .map(|review| review.head)
                .or(gate.map(|gate| gate.head))
        }))
    }

    pub fn replacement_in(
        &self,
        workspace: WorkspaceId,
        from: SessionId,
        run: &RunId,
    ) -> Result<Option<Record<Session>>, StoreError> {
        self.first_session(SESSION_IN_WORKSPACE, workspace.to_string(), |record| {
            !record.deleted
                && record.body.resumed_from == Some(from)
                && record.body.run.as_ref() == Some(run)
        })
    }

    /// The first session record `sql` gives for `key` that this build can read. The rows after
    /// it are never read.
    fn first_session(
        &self,
        sql: &str,
        key: String,
        wanted: impl Fn(&Record<Session>) -> bool,
    ) -> Result<Option<Record<Session>>, StoreError> {
        let mut query = self.db.read(sql)?;
        let mut rows = query.query(params![key])?;
        while let Some(row) = rows.next()? {
            let (version, json): (i64, String) = (row.get(0)?, row.get(1)?);
            match serde_json::from_str(&json) {
                Ok(AnyRecord::Session(record)) if wanted(&record) => return Ok(Some(record)),
                // Rows are stored under their own kind, so a session row holds a session.
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(version, %error, "a session record this build cannot read is left out");
                }
            }
        }
        Ok(None)
    }

    /// The highest version held from each owner.
    pub fn versions(&self) -> Result<BTreeMap<MachineId, u64>, StoreError> {
        let mut query = self
            .db
            .read("SELECT owner, MAX(version) FROM records GROUP BY owner")?;
        let rows = query.query_map([], |row| {
            let owner: String = row.get(0)?;
            let owner = owner.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e))
            })?;
            Ok((MachineId(owner), from_sql(row.get(1)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `seq` of the held shared settings, or `0` before any arrive, without parsing JSON.
    pub fn settings_seq(&self) -> Result<u64, StoreError> {
        let mut query = self.db.read("SELECT seq FROM settings")?;
        let seq: Option<i64> = query.query_row([], |row| row.get(0)).optional()?;
        Ok(seq.map_or(0, from_sql))
    }

    /// The shared settings held, or empty settings with `seq` 0 before any arrive.
    pub fn settings(&self) -> Result<SharedSettings, StoreError> {
        let mut query = self.db.read("SELECT settings FROM settings")?;
        let json: Option<String> = query.query_row([], |row| row.get(0)).optional()?;
        match json {
            Some(json) => match serde_json::from_str(&json) {
                Ok(settings) => Ok(settings),
                Err(strict) => match SharedSettings::from_json_lenient(&json) {
                    Ok((settings, dropped)) => {
                        tracing::warn!(dropped, %strict, "held settings entries this build cannot read are left out");
                        Ok(settings)
                    }
                    Err(_) => Err(strict.into()),
                },
            },
            None => Ok(SharedSettings::default()),
        }
    }

    /// The shared settings held when their `seq` is not `seen`, else `None`, so a caller that
    /// keeps the last `seq` it read parses the settings only after they change.
    pub fn settings_since(&self, seen: Option<u64>) -> Result<Option<SharedSettings>, StoreError> {
        if seen == Some(self.settings_seq()?) {
            return Ok(None);
        }
        self.settings().map(Some)
    }

    /// Stores `settings` when their `seq` is higher than the held one's, and says whether it
    /// did. Settings with an equal or lower `seq` change nothing.
    pub fn apply_settings(&mut self, settings: SharedSettings) -> Result<bool, StoreError> {
        let seq = to_sql("settings seq", settings.seq)?;

        self.db.write(Touched::Settings, |tx| {
            let held: i64 = tx
                .prepare_cached("SELECT seq FROM settings")?
                .query_row([], |row| row.get(0))
                .optional()?
                .unwrap_or(0);
            if seq <= held {
                return Ok(false);
            }
            let json = serde_json::to_string(&settings)?;
            tx.prepare_cached(
                "INSERT INTO settings (only, seq, settings) VALUES (1, ?1, ?2)
                 ON CONFLICT (only) DO UPDATE SET seq = excluded.seq, settings = excluded.settings",
            )?
            .execute(params![seq, json])?;
            Ok(true)
        })
    }

    /// Stores this machine's utilisation for the minute `at`. A second row for the same
    /// minute is ignored.
    pub fn record_usage(&mut self, at: i64, cpu: f64, memory: f64) -> Result<(), StoreError> {
        let changed = self.db.write(Touched::Local, |tx| {
            Ok(tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO usage (at, cpu, memory) VALUES (?1, ?2, ?3)",
                )?
                .execute(params![at, cpu, memory])?)
        })?;
        let slot = self.usage_rollup.get_mut();
        if changed > 0
            && let Some(rollup) = slot
        {
            let key = rollup_slot(at);
            let minute = Sums::minute(cpu, memory);
            match rollup.sums.last_mut() {
                Some((last, sums)) if *last == key => sums.add(minute),
                Some((last, _)) if *last > key => *slot = None,
                _ => rollup.sums.push((key, minute)),
            }
        }
        Ok(())
    }

    /// This machine's utilisation rows at or after `from`, lowest `at` first.
    #[cfg(test)]
    pub fn usage_since(&self, from: i64) -> Result<Vec<UsageRow>, StoreError> {
        let mut query = self
            .db
            .read("SELECT at, cpu, memory FROM usage WHERE at >= ?1 ORDER BY at")?;
        let rows = query.query_map(params![from], |row| {
            Ok(UsageRow {
                at: row.get(0)?,
                cpu: row.get(1)?,
                memory: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn usage_rollup(&self, from: i64, to: i64) -> Result<Vec<(i64, Sums)>, StoreError> {
        if from > to {
            return Ok(Vec::new());
        }
        if from.rem_euclid(USAGE_ROLLUP_STEP) != 0 {
            return self.usage_sums(from, to);
        }
        let data_version: i64 = self.db.pragma("data_version")?;
        let mut slot = self.usage_rollup.borrow_mut();
        if slot
            .as_ref()
            .is_none_or(|rollup| rollup.data_version != data_version)
        {
            *slot = Some(UsageRollup {
                data_version,
                sums: self.usage_sums(i64::MIN, i64::MAX)?,
            });
        }
        let sums = slot.as_ref().map_or(&[][..], |rollup| &rollup.sums[..]);
        let tail = rollup_slot(to);
        let start = sums.partition_point(|(at, _)| *at < from);
        let end = sums.partition_point(|(at, _)| *at < tail);
        let mut out = sums[start..end].to_vec();
        drop(slot);
        out.extend(self.usage_sums(tail.max(from), to)?);
        Ok(out)
    }

    fn usage_sums(&self, from: i64, to: i64) -> Result<Vec<(i64, Sums)>, StoreError> {
        let mut query = self
            .db
            .read("SELECT at, cpu, memory FROM usage WHERE at >= ?1 AND at <= ?2 ORDER BY at")?;
        let mut rows = query.query(params![from, to])?;
        let mut out: Vec<(i64, Sums)> = Vec::new();
        while let Some(row) = rows.next()? {
            let at: i64 = row.get(0)?;
            let minute = Sums::minute(row.get(1)?, row.get(2)?);
            let key = rollup_slot(at);
            match out.last_mut() {
                Some((last, sums)) if *last == key => sums.add(minute),
                _ => out.push((key, minute)),
            }
        }
        Ok(out)
    }

    /// Deletes this machine's utilisation rows from before `before`.
    pub fn forget_usage_before(&mut self, before: i64) -> Result<(), StoreError> {
        let changed = self.db.write(Touched::Local, |tx| {
            Ok(tx
                .prepare_cached("DELETE FROM usage WHERE at < ?1")?
                .execute(params![before])?)
        })?;
        if changed == 0 || self.usage_rollup.get_mut().is_none() {
            return Ok(());
        }
        let step = rollup_slot(before);
        let split = if step < before {
            self.usage_sums(before, step + USAGE_ROLLUP_STEP - 1)
        } else {
            Ok(Vec::new())
        };
        let slot = self.usage_rollup.get_mut();
        match (slot.as_mut(), split) {
            (Some(rollup), Ok(split)) => {
                let end = rollup.sums.partition_point(|(at, _)| *at < before);
                rollup.sums.splice(..end, split);
            }
            _ => *slot = None,
        }
        Ok(())
    }

    /// How many steps of [`MIGRATIONS`] the file has had.
    #[cfg(test)]
    fn schema_version(&self) -> Result<usize, StoreError> {
        let version: i64 = self.db.pragma("user_version")?;
        Ok(usize::try_from(version).unwrap_or(0))
    }
}

fn next_own_version(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let version: i64 = tx
        .prepare_cached("UPDATE own_version SET version = version + 1 RETURNING version")?
        .query_row([], |row| row.get(0))?;
    Ok(from_sql(version))
}

fn apply_in_tx(
    tx: &Transaction<'_>,
    record: &AnyRecord,
    from: MachineId,
) -> Result<Applied, StoreError> {
    let owner = record.owner();
    if owner != from {
        return Ok(Applied::NotOwner);
    }
    let version = to_sql("version", record.version())?;
    let (kind, id) = key(record);
    let owner_str = owner.to_string();

    let held: Option<(String, i64)> = tx
        .prepare_cached("SELECT owner, version FROM records WHERE kind = ?1 AND id = ?2")?
        .query_row(params![kind, id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    match held {
        Some((held_owner, _)) if held_owner != owner_str => {
            return Ok(Applied::NotOwner);
        }
        Some((_, held_version)) if version <= held_version => return Ok(Applied::Stale),
        _ => {}
    }
    let json = serde_json::to_string(record)?;
    tx.prepare_cached(
        "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (kind, id) DO UPDATE SET version = excluded.version, record = excluded.record",
    )?
    .execute(params![kind, id, owner_str, version, json])?;
    Ok(Applied::Stored)
}

/// Runs the steps of [`MIGRATIONS`] the file has not had, up to step `to`, each in its own
/// transaction with the step count it brings the file to.
fn migrate(conn: &mut Connection, to: usize) -> Result<(), StoreError> {
    let done = user_version(conn)?;
    for (step, sql) in MIGRATIONS.iter().enumerate().take(to).skip(done) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", step as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

fn user_version(conn: &Connection) -> Result<usize, StoreError> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(usize::try_from(version).unwrap_or(0))
}

/// The kind and id a record is stored under. A machine sample is one per owner.
fn key(record: &AnyRecord) -> (&'static str, String) {
    match record {
        AnyRecord::Workspace(r) => ("workspace", r.body.id.to_string()),
        AnyRecord::Terminal(r) => ("terminal", r.body.id.to_string()),
        AnyRecord::Session(r) => ("session", r.body.id.to_string()),
        AnyRecord::MachineSample(r) => ("machine_sample", r.owner.to_string()),
    }
}

/// SQLite integers are signed, so a value above `i64::MAX` is refused rather than wrapped.
fn to_sql(what: &'static str, value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::TooLarge { what, value })
}

/// Every stored version went in through [`to_sql`] or counts up from 0, so it is not negative.
fn from_sql(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod shared_store {
    use super::*;

    fn shared() -> (tempfile::TempDir, SharedStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, SharedStore::new(store))
    }

    fn is_busy(error: &StoreError) -> bool {
        matches!(
            error,
            StoreError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::DatabaseBusy
        )
    }

    #[tokio::test]
    async fn run_returns_the_value_the_closure_computed_with_the_store() {
        let (_dir, shared) = shared();
        let owner = MachineId(uuid::Uuid::from_u128(1));
        let record = AnyRecord::Terminal(Record {
            owner,
            version: 1,
            deleted: false,
            body: Terminal {
                id: TerminalId(uuid::Uuid::from_u128(2)),
                workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
                state: foundry_proto::state::TerminalState::Running,
                exit_code: None,
            },
        });
        assert_eq!(
            shared.lock().apply(&record, owner).unwrap(),
            Applied::Stored
        );

        let records = shared.run(move |store| store.since(owner, 0)).await;

        assert_eq!(records.unwrap(), vec![record]);
    }

    #[tokio::test]
    async fn run_raises_a_panic_of_the_closure_in_the_awaiting_task() {
        let (_dir, shared) = shared();

        let joined = tokio::spawn(async move {
            shared
                .run(|_| -> () {
                    panic!("the closure panicked");
                })
                .await
        })
        .await;

        let error = joined.unwrap_err();
        assert!(error.is_panic());
        let payload = error.into_panic();
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"the closure panicked")
        );
    }

    #[tokio::test]
    async fn a_mutex_poisoned_by_a_panicking_holder_still_serves_lock_and_run() {
        let (_dir, shared) = shared();
        let holder = shared.clone();
        let poisoned = std::thread::spawn(move || {
            let _guard = holder.lock();
            panic!("a holder panicked");
        })
        .join();
        assert!(poisoned.is_err());
        assert!(shared.inner().is_poisoned());
        let owner = MachineId(uuid::Uuid::from_u128(1));

        assert!(shared.lock().since(owner, 0).unwrap().is_empty());
        assert!(shared.run(move |store| store.since(owner, 0)).await.is_ok());
    }

    #[test]
    fn the_shared_store_converts_from_and_exposes_the_arc_it_wraps() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        let arc = Arc::new(Mutex::new(store));

        let shared = SharedStore::from(Arc::clone(&arc));

        assert!(Arc::ptr_eq(shared.inner(), &arc));
    }

    #[test]
    fn a_counted_fault_fails_the_next_calls_of_one_op_and_then_lets_it_succeed() {
        let (_dir, shared) = shared();
        let owner = MachineId(uuid::Uuid::from_u128(1));
        let store = shared.lock();
        store.fail(Op::Since, 2);

        assert!(is_busy(&store.since(owner, 0).unwrap_err()));
        assert_eq!(store.failing(Op::Since), 1);
        assert!(store.sessions_of(owner).is_ok());
        assert!(is_busy(&store.since(owner, 0).unwrap_err()));
        assert_eq!(store.failing(Op::Since), 0);
        assert!(store.since(owner, 0).is_ok());
    }

    #[test]
    fn a_fault_of_zero_clears_the_count() {
        let (_dir, shared) = shared();
        let owner = MachineId(uuid::Uuid::from_u128(1));
        let store = shared.lock();
        store.fail(Op::Since, 5);

        store.fail(Op::Since, 0);

        assert!(store.since(owner, 0).is_ok());
    }

    #[test]
    fn clear_faults_zeroes_every_armed_op() {
        let (_dir, shared) = shared();
        let store = shared.lock();
        store.fail(Op::Since, 2);
        store.fail(Op::Workspace, 3);

        store.clear_faults();

        assert_eq!(store.failing(Op::Since), 0);
        assert_eq!(store.failing(Op::Workspace), 0);
    }

    #[test]
    fn a_fault_on_apply_names_the_kind_of_record_it_fails() {
        let (_dir, shared) = shared();
        let me = MachineId(uuid::Uuid::from_u128(1));
        let record = AnyRecord::Terminal(Record {
            owner: me,
            version: 1,
            deleted: false,
            body: Terminal {
                id: TerminalId(uuid::Uuid::from_u128(2)),
                workspace: WorkspaceId(uuid::Uuid::from_u128(1)),
                state: foundry_proto::state::TerminalState::Running,
                exit_code: None,
            },
        });
        let mut store = shared.lock();
        store.fail(Op::Apply("session"), 1);

        assert_eq!(store.apply(&record, me).unwrap(), Applied::Stored);
        assert_eq!(store.failing(Op::Apply("session")), 1);
        store.fail(Op::Apply("terminal"), 1);
        let again = match record {
            AnyRecord::Terminal(mut r) => {
                r.version = 2;
                AnyRecord::Terminal(r)
            }
            other => other,
        };
        assert!(is_busy(&store.apply(&again, me).unwrap_err()));
    }
}
