//! The factory table, its versions and its reads.
//!
//! Factory records are kept apart from P1's `records`, under the same rules: one is taken only
//! from its owner and only when its version is higher than the copy held. The versions are the
//! owner's own factory counter, which is not P1's. A run's events are ordered by
//! the lease generation they were written under, then by version.
//!
//! Every row is written under [`FactoryRecord::key`], and the reads below spell out its kind
//! names and id layouts (`<run>/<owner>/<version>`, `<project>/<owner>`, the machine,
//! `<session>/<owner>`) in their queries. Each read's tests store records through
//! `apply_factory`, which keys them by `FactoryRecord::key`, and read them back here, so a
//! change to a kind name or an id layout in `foundry-proto` fails those tests rather than
//! leaving a read empty.

use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::away::{AwayPost, Posted, ScheduleEvent};
use foundry_proto::director_thread::{
    DirectorAct, DirectorAction, DirectorActionState, DirectorAnswer, DirectorEvent,
    DirectorEventKind, DirectorMessage, DirectorReply, DirectorSaved, DirectorSummary,
    in_thread_order, place_key,
};
use foundry_proto::factory::{
    AccountRecord, CouncilSettleRecord, DirectorRecord, FactoryBody, FactoryRecord, FactoryStatus,
    HostRun, HostSession, IssueKey, MachineHeld, ManualWorkspace, QueueRecord, ResumeAsk,
    RunAnswerRecord, RunEvent, RunId, SessionTurn,
};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId, WorkspaceId};
use foundry_proto::record::AnyRecord;
use foundry_proto::settings::Stamp;
use foundry_proto::units::EpochMs;
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

use super::db::{Db, Touched};

use super::{Applied, Store, StoreError, from_sql, to_sql};

/// The lowercase repo of `repo` (`owner/name`, in any case) and the keys, `[from, to)`, that
/// hold the ids of its runs, or `None` for a repo that is not a legal one. Normalised as a run
/// id does, so the argument folds exactly as stored repos did.
///
/// A record's id starts with its run's id, and every run of the repo starts with
/// `<owner>__<name>__`, so the keys lie in [prefix, prefix with its last `_` raised to the next
/// character, a backtick). The range is not exact (a repo name may hold `__`, so `a/b` also
/// reaches the runs of `a/b__c`), so the repo of each run is still checked.
fn run_key_range(repo: &str) -> Option<(String, String, String)> {
    let probe = RunId::new(repo, 0, 0).ok()?;
    let prefix = probe.to_string();
    let prefix = &prefix[..prefix.len() - "0__0".len()];
    let to = format!("{}`", &prefix[..prefix.len() - 1]);
    Some((probe.repo().to_owned(), prefix.to_owned(), to))
}

fn issue_key_range(repo: &str, issue: IssueKey) -> Option<(String, String, String)> {
    let probe = RunId::new(repo, issue, 0).ok()?;
    let prefix = probe.to_string();
    let prefix = &prefix[..prefix.len() - "0".len()];
    let to = format!("{}`", &prefix[..prefix.len() - 1]);
    Some((probe.repo().to_owned(), prefix.to_owned(), to))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredResumeAsk {
    pub owner: MachineId,
    pub version: u64,
    pub record: ResumeAsk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRunAnswer {
    pub owner: MachineId,
    pub version: u64,
    pub record: RunAnswerRecord,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredScheduleEvent {
    pub owner: MachineId,
    pub version: u64,
    pub body: ScheduleEvent,
}

#[derive(Debug, Default, PartialEq)]
pub struct ChangedSlots {
    pub slots: Vec<(ScheduleId, EpochMs)>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredDirector {
    pub owner: MachineId,
    pub version: u64,
    pub record: DirectorRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredQueue {
    pub owner: MachineId,
    pub version: u64,
    pub record: QueueRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAwayPost {
    pub owner: MachineId,
    pub version: u64,
    pub body: AwayPost,
}

/// The first key above every id that starts with `prefix/`: `0` is the character after `/`.
/// A run or project id is read as a range of the key, never with `LIKE`, whose `_` matches
/// any character.
fn range(prefix: &str) -> (String, String) {
    (format!("{prefix}/"), format!("{prefix}0"))
}

pub struct Arrived {
    record: FactoryRecord,
    json: String,
}

impl Arrived {
    pub fn read(json: serde_json::Value) -> Result<Self, serde_json::Error> {
        let record = FactoryRecord::deserialize(&json)?;
        Ok(Self {
            record,
            json: json.to_string(),
        })
    }
}

impl<'de> Deserialize<'de> for Arrived {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::read(serde_json::Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

pub trait ToStore {
    fn record(&self) -> &FactoryRecord;
    fn arrived_as(&self) -> Option<&str>;
}

impl ToStore for FactoryRecord {
    fn record(&self) -> &FactoryRecord {
        self
    }

    fn arrived_as(&self) -> Option<&str> {
        None
    }
}

impl ToStore for Arrived {
    fn record(&self) -> &FactoryRecord {
        &self.record
    }

    fn arrived_as(&self) -> Option<&str> {
        Some(&self.json)
    }
}

pub fn relay_read<T>(caller: &str, read: Result<T, StoreError>) -> Result<Option<T>, StoreError> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(error @ StoreError::Json(_)) => {
            tracing::warn!("{caller}: a relay record this build cannot read is left out: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn host_session_slot(id: &str) -> Option<(&str, u64)> {
    let mut parts = id.splitn(3, '/');
    let session = parts.next().unwrap_or_default();
    let generation = parts
        .next()
        .and_then(|generation| generation.parse().ok())
        .unwrap_or(u64::MAX);
    Some((session, generation))
}

fn host_session_rank(host: &HostSession) -> (u64, bool, std::cmp::Reverse<MachineId>) {
    (
        host.generation,
        host.failure.is_none(),
        std::cmp::Reverse(host.owner),
    )
}

fn host_session_columns(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

fn host_session_of(id: &str, json: &str) -> Result<HostSession, StoreError> {
    match decode_row("host_session", id, json)? {
        FactoryBody::HostSession(host) => Ok(host),
        other => Err(wrong_kind_of("host_session", id, &other)),
    }
}

fn host_session_writer(id: &str) -> &str {
    id.splitn(3, '/').nth(2).unwrap_or_default()
}

fn highest_generations<T>(
    rows: impl IntoIterator<Item = rusqlite::Result<(String, T)>>,
    key: impl Fn(&str) -> Option<(&str, u64)>,
) -> Result<Vec<(String, T)>, StoreError> {
    let mut picked: BTreeMap<String, (u64, Vec<(String, T)>)> = BTreeMap::new();
    for row in rows {
        let (id, rest) = row?;
        let Some((name, generation)) = key(&id) else {
            continue;
        };
        let held = picked
            .entry(name.to_owned())
            .or_insert((generation, Vec::new()));
        if generation > held.0 {
            *held = (generation, Vec::new());
        }
        if generation == held.0 {
            held.1.push((id, rest));
        }
    }
    Ok(picked.into_values().flat_map(|(_, rows)| rows).collect())
}

fn newest_per_run<T>(
    rows: impl IntoIterator<Item = rusqlite::Result<(String, T)>>,
    keep: impl Fn(&RunId) -> bool,
) -> Result<Vec<(String, T)>, StoreError> {
    highest_generations(rows, |id| {
        let (run, generation) = id
            .rsplit_once('/')
            .map_or((id, u64::MAX), |(run, generation)| {
                (run, generation.parse().unwrap_or(u64::MAX))
            });
        (!run.parse::<RunId>().is_ok_and(|run| !keep(&run))).then_some((run, generation))
    })
}

/// The error for a row stored under `kind` whose record is another kind. `apply_factory` never
/// writes one, since it keys each record by its own kind.
fn wrong_kind(kind: &str, body: &FactoryBody) -> StoreError {
    StoreError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        format!("a {kind} row holds a {} record", body.kind()).into(),
    ))
}

/// The record in `json`, a row of `kind` keyed by `key`. When it cannot be read the error names
/// `key`, the kind of fault and where it is, never the record or any value in it: the parse
/// error's own text can quote a value, so it is not used.
fn decode_row(kind: &str, key: &str, json: &str) -> Result<FactoryBody, StoreError> {
    use serde_json::error::Category;
    serde_json::from_str::<FactoryRecord>(json)
        .map(|record| record.body)
        .map_err(|e| {
            let fault = match e.classify() {
                Category::Io => "a read failed",
                Category::Syntax => "not valid JSON",
                Category::Data => "not a factory record this build reads",
                Category::Eof => "ends early",
            };
            StoreError::Json(<serde_json::Error as serde::de::Error>::custom(format!(
                "the {kind} row of {key}: {fault} at line {} column {}",
                e.line(),
                e.column()
            )))
        })
}

fn slot_of_key(key: &str) -> Option<(ScheduleId, EpochMs)> {
    let named = || {
        let mut parts = key.split('/');
        let schedule = ScheduleId(parts.next()?.parse().ok()?);
        Some((schedule, EpochMs(parts.next()?.parse().ok()?)))
    };
    let slot = named();
    if slot.is_none() {
        tracing::warn!(%key, "a schedule's trail holds a row whose key names no slot");
    }
    slot
}

/// [`wrong_kind`], naming the row's `key` as well.
fn wrong_kind_of(kind: &str, key: &str, body: &FactoryBody) -> StoreError {
    StoreError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        format!("the {kind} row of {key} holds a {} record", body.kind()).into(),
    ))
}

/// The machine id `text` spells, only in the spelling this build writes one. `apply_factory`
/// keys every record under its owner's id in that spelling, and the reads look an owner's rows
/// up by it, so an id spelt otherwise (a newer build's or a damaged file's) names rows those
/// reads would never find, and is an error rather than taken as the id it parses to.
fn parse_machine(index: usize, text: &str) -> rusqlite::Result<MachineId> {
    let unreadable = |e: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, e)
    };
    let id = text
        .parse()
        .map(MachineId)
        .map_err(|e| unreadable(Box::new(e)))?;
    if id.to_string() != text {
        return Err(unreadable(
            "a machine id not spelt as this build writes one".into(),
        ));
    }
    Ok(id)
}

fn link_protocol(value: i64) -> u16 {
    u16::try_from(value).unwrap_or(0)
}

/// Counts the run event rows the reads of this thread hand back, as events or as ids, for tests
/// that show a read is bounded. Counted by thread, since each test runs on a thread of its own.
#[cfg(test)]
mod counted {
    use std::cell::Cell;

    thread_local! {
        static READ: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn add(rows: usize) {
        READ.with(|read| read.set(read.get() + rows));
    }

    pub(super) fn read() -> usize {
        READ.with(Cell::get)
    }
}

#[cfg(not(test))]
mod counted {
    pub(super) fn add(_rows: usize) {}
}

/// Counts the factory reads that fleet reads make: one
/// for each SELECT of `session_turn`, `held`, `session_turns` and `helds`. Counted by thread,
/// since each test runs on a thread of its own. Only counts; nothing reads it outside tests.
#[cfg(test)]
mod queried {
    use std::cell::Cell;

    thread_local! {
        static SELECTS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn add() {
        SELECTS.with(|n| n.set(n.get() + 1));
    }

    pub(super) fn read() -> usize {
        SELECTS.with(Cell::get)
    }
}

#[cfg(not(test))]
mod queried {
    pub(super) fn add() {}
}

/// The lowest run event key in [`?1`, `?2`), or NULL with none: one seek of the primary key,
/// which finds the next writer of a run without visiting the rows of the writer before it.
const WRITER_PROBE: &str = "SELECT MIN(id) FROM factory_records WHERE kind = 'run_event' \
     AND id >= ?1 AND id < ?2";

/// The run events in [`?1`, `?2`), one writer's keys of one run, lowest version first.
const EVENTS_OF_WRITER: &str = "SELECT version, record FROM factory_records \
     WHERE kind = 'run_event' AND id >= ?1 AND id < ?2 ORDER BY version";

/// The run events in [`?1`, `?2`) that `?3` stored above version `?4`, lowest version first.
/// Read by the writer's index, so only the records `?3` stored above `?4`, of any run or kind,
/// are visited, never the rows of the run below it.
const EVENTS_OF_WRITER_ABOVE: &str = "SELECT id, version, record FROM factory_records \
     INDEXED BY factory_records_by_owner \
     WHERE owner = ?3 AND version > ?4 AND kind = 'run_event' AND id >= ?1 AND id < ?2 \
     ORDER BY version";

pub type VersionedGeneration = (u64, Result<u64, StoreError>);

pub(super) const RELAY_VERSIONS: &str = "SELECT owner, MAX(version) FROM factory_records \
     INDEXED BY factory_records_relay_by_owner \
     WHERE kind IN ('host_session', 'host_workspace') GROUP BY owner ORDER BY owner";

/// Whether a run event in [`?1`, `?2`) is named `?3`. `factory_records_run_event_name` holds
/// each run event's name, so SQLite seeks the rows of the range named `?3` and reads no other;
/// only the yes or no comes back. A row that is not JSON names no event, so the answer does not
/// depend on whether such a row comes before the one named `?3`.
pub(super) const HAS_EVENT: &str = "SELECT EXISTS (SELECT 1 FROM factory_records WHERE kind = 'run_event' \
     AND id >= ?1 AND id < ?2 \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS ?3)";

const RUNS_WITH_EVENT: &str = "SELECT id FROM factory_records \
     INDEXED BY factory_records_run_event_name WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS ?3 \
     AND id >= ?1 AND id < ?2";

const FINISHED: &str = "finished";
const ISSUE_CLOSED: &str = "issue-closed";

pub(super) const RUN_ENDED_BY_A_CLOSE: &str = "SELECT 1 FROM factory_records \
     INDEXED BY factory_records_run_event_name WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS ?3 \
     AND id >= ?1 AND id < ?2 AND owner = ?5 AND version > ?6 \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.cause.reason') END = ?4";

pub(super) const DIRECTOR_ACTIONS_ON: &str = "SELECT id, version, record FROM factory_records \
     INDEXED BY factory_records_director_act_issue WHERE kind = 'director_action' \
     AND CASE WHEN json_valid(record) THEN \
     lower(json_extract(record, '$.body.act.repo')) END = ?1 \
     AND CASE WHEN json_valid(record) THEN \
     CAST(json_extract(record, '$.body.act.issue') AS TEXT) END = ?2 \
     ORDER BY version, owner";

pub(super) const RUNS_THAT_JOINED_A_QUEUE: &str = "SELECT id FROM factory_records \
     INDEXED BY factory_records_queue_joined WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN \
     json_extract(record, '$.body.event') = 'step_changed' \
     AND substr(json_extract(record, '$.body.data.step'), 1, 13) = 'queue-joined ' END \
     AND id >= ?1 AND id < ?2";

pub(super) const RUNS_CHANGED: &str = "SELECT factory_records.id FROM json_each(?1) AS named \
     CROSS JOIN factory_records INDEXED BY factory_records_run_event_time \
     WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS named.value \
     AND CASE WHEN json_valid(record) THEN \
     CASE WHEN json_type(record, '$.body.ms') = 'integer' \
     AND json_extract(record, '$.body.ms') >= 0 \
     THEN json_extract(record, '$.body.ms') END END > ?2 \
     UNION ALL SELECT factory_records.id FROM json_each(?1) AS named \
     CROSS JOIN factory_records INDEXED BY factory_records_run_event_time \
     WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS named.value \
     AND CASE WHEN json_valid(record) THEN \
     CASE WHEN json_type(record, '$.body.ms') = 'integer' \
     AND json_extract(record, '$.body.ms') >= 0 \
     THEN json_extract(record, '$.body.ms') END END IS NULL";

const PAGE_OF_SLOTS: &str = "SELECT COUNT(*), MAX(id) FROM (SELECT id FROM factory_records \
     WHERE kind = 'schedule_event' AND id > ?1 ORDER BY id LIMIT ?2)";

const EVENTS_OF_RUN: &str = "SELECT id, record FROM factory_records \
     WHERE kind = 'run_event' AND id >= ?1 AND id < ?2 ORDER BY version, owner";

const AWAY_POSTS_FOR: &str = "SELECT id, owner, version, record FROM factory_records \
     INDEXED BY factory_records_away_by_post WHERE kind = 'away_post' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.slot') END IS ?1 \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.raised_at') END IS ?2 \
     UNION SELECT id, owner, version, record FROM factory_records \
     INDEXED BY factory_records_away_by_post WHERE kind = 'away_post' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.slot') END IS NULL \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.raised_at') END IS NULL";

const AWAY_DIGESTS: &str = "SELECT id, owner, version, record FROM factory_records \
     INDEXED BY factory_records_away_by_post WHERE kind = 'away_post' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.slot') END >= 0 \
     UNION ALL SELECT id, owner, version, record FROM factory_records \
     INDEXED BY factory_records_away_by_post WHERE kind = 'away_post' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.slot') END IS NULL \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.post.raised_at') END IS NULL";

const NEWEST_AWAY_POST: &str = "SELECT id, owner, version, record FROM factory_records \
     INDEXED BY factory_records_away_by_owner WHERE kind = 'away_post' AND owner = ?1 \
     AND version = (SELECT MAX(version) FROM factory_records \
     INDEXED BY factory_records_away_by_owner \
     WHERE kind = 'away_post' AND owner = ?1 AND version < ?2)";

pub(super) const OVER_LIMIT_SLOTS: &str = "SELECT id, version, \
     CASE WHEN NOT json_valid(record) THEN NULL \
     WHEN json_type(record, '$.body.schedule') = 'text' \
     THEN json_extract(record, '$.body.schedule') END, \
     CASE WHEN NOT json_valid(record) THEN NULL \
     WHEN typeof(json_extract(record, '$.body.slot')) = 'integer' \
     THEN json_extract(record, '$.body.slot') END \
     FROM factory_records INDEXED BY factory_records_schedule_event_name \
     WHERE kind = 'schedule_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event.event') END = 'over_limit' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.at') END > ?1";

const FIRST_TEXT: &str = "SELECT id, CASE WHEN json_type(record, '$.body.data.' || ?4) = 'text' \
     THEN json_extract(record, '$.body.data.' || ?4) END FROM factory_records \
     INDEXED BY factory_records_run_event_name WHERE kind = 'run_event' \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS ?3 \
     AND id >= ?1 AND id < ?2 \
     ORDER BY json_extract(record, '$.body.generation'), version, owner";

const HAS_EVENT_OF: &str = "SELECT CASE WHEN EXISTS (SELECT 1 FROM factory_records \
     WHERE kind = 'run_event' AND id >= ?1 AND id < ?2 \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.event') END IS ?3 \
     AND CASE WHEN json_valid(record) THEN json_extract(record, '$.body.data.thread_id') END IS ?4) \
     THEN 1 WHEN EXISTS (SELECT 1 FROM factory_records \
     WHERE kind = 'run_event' AND id >= ?1 AND id < ?2 AND NOT json_valid(record)) \
     THEN NULL ELSE 0 END";

/// The highest version held from owner `?1`, of any kind of record, or NULL with none: one seek
/// of the owner's index.
const HIGHEST_VERSION: &str = "SELECT MAX(version) FROM factory_records WHERE owner = ?1";

const OF_KINDS_SINCE: &str = "SELECT record FROM factory_records
     WHERE +owner = ?1 AND kind IN (SELECT value FROM json_each(?2))
       AND version > ?3 AND version <= ?4
     ORDER BY version LIMIT ?5";

/// The run event stored as `json`. A row that holds another kind of record is an error.
fn run_event(json: &str) -> Result<RunEvent, StoreError> {
    let record: FactoryRecord = serde_json::from_str(json)?;
    counted::add(1);
    run_event_of(record)
}

fn run_event_of(record: FactoryRecord) -> Result<RunEvent, StoreError> {
    match record.body {
        FactoryBody::RunEvent(event) => Ok(event),
        other => Err(wrong_kind("run_event", &other)),
    }
}

fn run_part(id: &str) -> &str {
    match id.find('/') {
        Some(slash) => &id[..slash],
        None => "",
    }
}

fn run_of_key(id: &str) -> Result<RunId, StoreError> {
    run_part(id).parse().map_err(|e: String| {
        StoreError::from(rusqlite::Error::FromSqlConversionFailure(
            0,
            Type::Text,
            e.into(),
        ))
    })
}

/// Where this machine stands with one peer in asking it for its factory records from zero
/// (`sync::factory`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatchUp {
    /// The protocol the last link to the peer spoke, of those noted; none before the first.
    pub spoke: Option<u16>,
    /// The highest protocol of a link on which a catch-up of the peer's factory records from
    /// zero ran to its end, if one has. It never goes down.
    pub done: Option<u16>,
}

fn runs_named(
    ids: impl Iterator<Item = rusqlite::Result<String>>,
    repo: &str,
) -> Result<BTreeSet<RunId>, StoreError> {
    let mut runs = BTreeSet::new();
    for id in ids {
        let id = id?;
        if let Some(Ok(run)) = id.split('/').next().map(str::parse::<RunId>)
            && run.repo() == repo
        {
            runs.insert(run);
        }
    }
    Ok(runs)
}

impl Store {
    /// Stores `record`, received from machine `from`, when `from` owns it, no other machine
    /// holds its key and its version is higher than the copy held. Same rules as
    /// [`apply`](Self::apply).
    pub fn apply_factory(
        &mut self,
        record: &FactoryRecord,
        from: MachineId,
    ) -> Result<Applied, StoreError> {
        let applied = std::cell::Cell::new(Applied::Stale);
        self.apply_factory_batch(
            std::slice::from_ref(record),
            from,
            |_| applied.set(Applied::Stored),
            |_| applied.set(Applied::NotOwner),
        )?;
        Ok(applied.get())
    }

    pub fn apply_factory_batch<R: ToStore>(
        &mut self,
        records: &[R],
        from: MachineId,
        mut on_stored: impl FnMut(&FactoryRecord),
        mut on_not_owner: impl FnMut(&FactoryRecord),
    ) -> Result<(), StoreError> {
        if records.is_empty() {
            return Ok(());
        }
        #[cfg(test)]
        let faults = &self.faults;
        let from_str = from.to_string();
        let touched = touched_by(records.iter().map(|record| &record.record().body));
        let (stored, outcome) = self.db.write(touched, |tx| {
            let mut stored = Vec::new();
            let mut covered = Covered::default();
            let mut buf = Vec::with_capacity(512);
            let outcome: Result<(), StoreError> = (|| {
                for (idx, arrived) in records.iter().enumerate() {
                    let record = arrived.record();
                    if record.owner != from {
                        on_not_owner(record);
                        continue;
                    }
                    #[cfg(test)]
                    super::fault_on(faults, super::Op::ApplyFactory)?;
                    match apply_factory_in_tx(
                        tx,
                        record,
                        arrived.arrived_as(),
                        &from_str,
                        &mut covered,
                        &mut buf,
                    )? {
                        Applied::Stored => stored.push(idx),
                        Applied::Stale => {}
                        Applied::NotOwner => on_not_owner(record),
                    }
                }
                Ok(())
            })();
            match outcome {
                Err(error) if stored.is_empty() => Err(error),
                outcome => {
                    covered.discard(tx)?;
                    Ok((stored, outcome))
                }
            }
        })?;
        for i in stored {
            on_stored(records[i].record());
        }
        outcome
    }

    /// Where this machine stands with `peer` in asking it for its factory records from zero:
    /// [`CatchUp::default`] for a peer it has noted nothing of.
    pub fn factory_catch_up(&self, peer: MachineId) -> Result<CatchUp, StoreError> {
        let held: Option<(i64, Option<i64>)> = self
            .db
            .read("SELECT spoke, done FROM factory_catch_up WHERE peer = ?1")?
            .query_row(params![peer.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        Ok(held.map_or_else(CatchUp::default, |(spoke, done)| CatchUp {
            spoke: Some(link_protocol(spoke)),
            done: done.map(link_protocol),
        }))
    }

    pub fn last_links(&self) -> Result<BTreeMap<MachineId, u16>, StoreError> {
        let mut query = self.db.read("SELECT peer, spoke FROM factory_catch_up")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut links = BTreeMap::new();
        for row in rows {
            let (peer, spoke) = row?;
            if let Ok(peer) = parse_machine(0, &peer) {
                links.insert(peer, link_protocol(spoke));
            }
        }
        Ok(links)
    }

    pub fn fleet_behind(
        &self,
        me: MachineId,
        needs: u16,
    ) -> Result<Option<(MachineId, Option<u16>)>, StoreError> {
        let held = self.settings()?;
        let mut protocols = BTreeMap::new();
        for machine in held.machines.iter().filter(|m| m.id != me) {
            if let Some(speaks) = self.factory_catch_up(machine.id)?.spoke {
                protocols.insert(machine.id, speaks);
            }
        }
        Ok(held.behind(me, &protocols, needs))
    }

    pub fn names_behind(&self, me: MachineId, needs: u16) -> Result<Vec<String>, StoreError> {
        let settings = self.settings()?;
        Ok(settings.names_behind(me, &self.last_links()?, needs))
    }

    /// Notes that the last link to `peer` spoke `protocol`.
    pub fn note_factory_link(&mut self, peer: MachineId, protocol: u16) -> Result<(), StoreError> {
        self.db.write(Touched::Fleet, |tx| {
            tx.prepare_cached(
                "INSERT INTO factory_catch_up (peer, spoke) VALUES (?1, ?2)
                 ON CONFLICT (peer) DO UPDATE SET spoke = excluded.spoke",
            )?
            .execute(params![peer.to_string(), protocol])?;
            Ok(())
        })
    }

    /// Notes that a catch-up of `peer`'s factory records from zero ran to its end on a link in
    /// `protocol`, which is then the last link noted. One already noted on a link as high
    /// stays.
    pub fn factory_caught_up(&mut self, peer: MachineId, protocol: u16) -> Result<(), StoreError> {
        self.db.write(Touched::Fleet, |tx| {
            tx.prepare_cached(
                "INSERT INTO factory_catch_up (peer, spoke, done) VALUES (?1, ?2, ?2)
                 ON CONFLICT (peer) DO UPDATE SET spoke = excluded.spoke,
                     done = MAX(COALESCE(done, 0), excluded.done)",
            )?
            .execute(params![peer.to_string(), protocol])?;
            Ok(())
        })
    }

    /// The version for this machine's next write of a factory record. Each call gives a
    /// higher number than the last, across restarts too, and the count is not P1's.
    pub fn own_next_factory_version(&mut self) -> Result<u64, StoreError> {
        self.db.write(Touched::Local, next_own_factory_version)
    }

    pub fn write_own_factory(
        &mut self,
        owner: MachineId,
        body: FactoryBody,
    ) -> Result<(u64, Applied), StoreError> {
        #[cfg(test)]
        self.fault(super::Op::ApplyFactory)?;
        let touched = touched_by(std::iter::once(&body));
        self.db
            .write(touched, |tx| write_own_in_tx(tx, owner, body))
    }

    pub fn write_trail(
        &mut self,
        owner: MachineId,
        event: ScheduleEvent,
    ) -> Result<(), StoreError> {
        self.write_own_factory(owner, FactoryBody::ScheduleEvent(event))
            .map(|_| ())
    }

    pub fn note_trail(&mut self, owner: MachineId, event: ScheduleEvent) -> bool {
        let (schedule, slot) = (event.schedule, event.slot);
        match self.write_trail(owner, event) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%schedule, slot = slot.0, "the trail of a scheduled run was not written: {error}");
                false
            }
        }
    }

    pub fn write_own_with_trail(
        &mut self,
        make: impl FnOnce(u64) -> AnyRecord,
        trail: Option<ScheduleEvent>,
    ) -> Result<(u64, Applied), StoreError> {
        #[cfg(test)]
        let faults = &self.faults;
        self.db.write(Touched::Fleet, |tx| {
            let version = super::next_own_version(tx)?;
            let record = make(version);
            #[cfg(test)]
            super::fault_on(faults, super::Op::Apply(super::key(&record).0))?;
            let applied = super::apply_in_tx(tx, &record, record.owner())?;
            if let Some(event) = trail {
                #[cfg(test)]
                super::fault_on(faults, super::Op::ApplyFactory)?;
                write_own_in_tx(tx, record.owner(), FactoryBody::ScheduleEvent(event))?;
            }
            Ok((version, applied))
        })
    }

    pub fn write_own_run_events(
        &mut self,
        owner: MachineId,
        events: Vec<RunEvent>,
    ) -> Result<Vec<(u64, Applied)>, StoreError> {
        #[cfg(test)]
        self.fault(super::Op::ApplyFactory)?;
        self.db.write(Touched::RunEvents, |tx| {
            events
                .into_iter()
                .map(|event| write_own_in_tx(tx, owner, FactoryBody::RunEvent(event)))
                .collect()
        })
    }

    pub fn write_thread_entry(
        &mut self,
        owner: MachineId,
        entry: impl FnOnce(Stamp) -> FactoryBody,
    ) -> Result<(Stamp, Applied), StoreError> {
        #[cfg(test)]
        self.fault(super::Op::ApplyFactory)?;
        self.db.write(Touched::Thread, |tx| {
            write_thread_entry_in_tx(tx, owner, entry)
        })
    }

    pub fn write_own_factory_telling(
        &mut self,
        owner: MachineId,
        body: FactoryBody,
        entry: impl FnOnce(Stamp) -> FactoryBody,
    ) -> Result<(u64, Applied), StoreError> {
        #[cfg(test)]
        self.fault(super::Op::ApplyFactory)?;
        #[cfg(test)]
        let faults = &self.faults;
        self.db.write(Touched::Thread, |tx| {
            let (version, applied) = write_own_in_tx(tx, owner, body)?;
            if applied == Applied::Stored {
                #[cfg(test)]
                super::fault_on(faults, super::Op::ThreadEntry)?;
                let (_, told) = write_thread_entry_in_tx(tx, owner, entry)?;
                if told != Applied::Stored {
                    return Err(StoreError::ThreadEntry(told));
                }
            }
            Ok((version, applied))
        })
    }

    pub fn director_thread(&self) -> Result<Vec<FactoryBody>, StoreError> {
        #[cfg(test)]
        self.fault(super::Op::DirectorThread)?;
        let mut query = self.db.read(
            "SELECT kind, id, version, record FROM factory_records
             WHERE kind IN ('director_event', 'director_message', 'director_reply',
                            'director_summary')",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut thread = Vec::new();
        for (kind, id, version, json) in rows {
            match decode_row(&kind, &id, &json) {
                Ok(body) if is_emptied(&body) => {}
                Ok(body) => match body.place() {
                    Some(place) if body.kind() == kind => thread.push((place, body)),
                    _ => return Err(wrong_kind_of(&kind, &id, &body)),
                },
                Err(error) => {
                    if first_warning(&self.db, &kind, &id, version) {
                        tracing::warn!(%kind, %id, %error, "a Director thread entry this build cannot read is left out");
                    }
                }
            }
        }
        thread.sort_by(|(a, _), (b, _)| in_thread_order(a, b));
        Ok(thread.into_iter().map(|(_, body)| body).collect())
    }

    pub fn newest_director_summary(&self) -> Result<Option<DirectorSummary>, StoreError> {
        let mut query = self.db.read(
            "SELECT MAX(id), record FROM factory_records
             WHERE kind = 'director_summary' AND id < ?1",
        )?;
        let mut below = "~".to_owned();
        loop {
            let (id, json): (Option<String>, Option<String>) =
                query.query_row([&below], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let Some((id, json)) = id.zip(json) else {
                return Ok(None);
            };
            match decode_row("director_summary", &id, &json) {
                Ok(FactoryBody::DirectorSummary(summary)) => return Ok(Some(summary)),
                Ok(body) => return Err(wrong_kind_of("director_summary", &id, &body)),
                Err(_) => below = id,
            }
        }
    }

    pub fn director_summary(&self, place: &Stamp) -> Result<Option<DirectorSummary>, StoreError> {
        let id = place_key(place);
        let mut query = self.db.read(
            "SELECT record FROM factory_records WHERE kind = 'director_summary' AND id = ?1",
        )?;
        let json: Option<String> = query.query_row([&id], |row| row.get(0)).optional()?;
        let body = json.and_then(|json| decode_row("director_summary", &id, &json).ok());
        Ok(match body {
            Some(FactoryBody::DirectorSummary(summary)) if summary.place == *place => Some(summary),
            _ => None,
        })
    }

    pub fn proposal_saved(&self, summary: &Stamp, proposal: u32) -> Result<bool, StoreError> {
        let of = format!("{}/{proposal}", place_key(summary));
        let mut query = self.db.read(
            "SELECT 1 FROM factory_records
             WHERE kind = 'director_saved' AND id > ?1 AND id < ?2",
        )?;
        Ok(query.exists(params![format!("{of}/"), format!("{of}0")])?)
    }

    pub fn director_actions(&self) -> Result<Vec<DirectorAction>, StoreError> {
        let rows = self
            .db
            .read(
                "SELECT id, version, record FROM factory_records
                 WHERE kind = 'director_action' ORDER BY version, owner",
            )?
            .query_map([], action_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.actions_read(rows)
    }

    pub fn director_actions_on(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<DirectorAction>, StoreError> {
        let rows = self
            .db
            .read(DIRECTOR_ACTIONS_ON)?
            .query_map(
                params![repo.to_ascii_lowercase(), issue.to_string()],
                action_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.actions_read(rows)
    }

    fn actions_read(&self, rows: Vec<ActionRow>) -> Result<Vec<DirectorAction>, StoreError> {
        let mut all = Vec::new();
        for (id, version, json) in rows {
            counted::add(1);
            match decode_row("director_action", &id, &json) {
                Ok(body) if is_emptied(&body) => {}
                Ok(FactoryBody::DirectorAction(action)) => all.push(action),
                Ok(other) => return Err(wrong_kind_of("director_action", &id, &other)),
                Err(error) => {
                    if first_warning(&self.db, "director_action", &id, version) {
                        tracing::warn!(%id, %error, "a Director action this build cannot read is left out");
                    }
                }
            }
        }
        Ok(all)
    }

    pub fn director_saved(&self) -> Result<Vec<DirectorSaved>, StoreError> {
        let mut query = self.db.read(
            "SELECT id, version, record FROM factory_records WHERE kind = 'director_saved'",
        )?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut all = Vec::new();
        for (id, version, json) in rows {
            match decode_row("director_saved", &id, &json) {
                Ok(FactoryBody::DirectorSaved(saved)) => all.push(saved),
                Ok(other) => return Err(wrong_kind_of("director_saved", &id, &other)),
                Err(error) => {
                    if first_warning(&self.db, "director_saved", &id, version) {
                        tracing::warn!(%id, %error, "a saved Director learning this build cannot read is left out");
                    }
                }
            }
        }
        Ok(all)
    }

    pub fn write_own_council_settles(
        &mut self,
        owner: MachineId,
        settles: Vec<CouncilSettleRecord>,
    ) -> Result<Vec<(u64, Applied)>, StoreError> {
        #[cfg(test)]
        self.fault(super::Op::ApplyFactory)?;
        self.db.write(Touched::Fleet, |tx| {
            settles
                .into_iter()
                .map(|settle| write_own_in_tx(tx, owner, FactoryBody::CouncilSettle(settle)))
                .collect()
        })
    }

    pub fn runs_with_event(&self, repo: &str, event: &str) -> Result<BTreeSet<RunId>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(BTreeSet::new());
        };
        let mut query = self.db.read(RUNS_WITH_EVENT)?;
        let rows = query.query_map(params![from, to, event], |row| row.get(0))?;
        runs_named(rows, &repo)
    }

    pub fn runs_that_joined_a_queue(&self, repo: &str) -> Result<BTreeSet<RunId>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(BTreeSet::new());
        };
        let mut query = self.db.read(RUNS_THAT_JOINED_A_QUEUE)?;
        let rows = query.query_map(params![from, to], |row| row.get(0))?;
        runs_named(rows.inspect(|_| counted::add(1)), &repo)
    }

    pub fn first_event_text(
        &self,
        repo: &str,
        event: &str,
        field: &str,
    ) -> Result<BTreeMap<RunId, Option<String>>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(BTreeMap::new());
        };
        let mut query = self.db.read(FIRST_TEXT)?;
        let rows = query.query_map(params![from, to, event, field], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let mut first = BTreeMap::new();
        for row in rows {
            let (id, text) = row?;
            counted::add(1);
            let Some(run) = id.split('/').next() else {
                continue;
            };
            if let Ok(run) = run.parse::<RunId>()
                && run.repo() == repo
            {
                first.entry(run).or_insert(text);
            }
        }
        Ok(first)
    }

    /// The first `limit` factory records held from `owner` with a version above `version`,
    /// lowest version first. A stored row this build cannot parse is an error, never skipped.
    pub fn factory_since(
        &self,
        owner: MachineId,
        version: u64,
        limit: usize,
    ) -> Result<Vec<FactoryRecord>, StoreError> {
        // Nothing stored is above i64::MAX, so a larger `version` correctly finds nothing.
        let version = i64::try_from(version).unwrap_or(i64::MAX);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut query = self.db.read(
            "SELECT record FROM factory_records WHERE owner = ?1 AND version > ?2 ORDER BY version \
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

    pub fn factory_of_kinds_since(
        &self,
        owner: MachineId,
        kinds: &[&str],
        version: u64,
        upto: u64,
        limit: usize,
    ) -> Result<Vec<FactoryRecord>, StoreError> {
        let [version, upto] = [version, upto].map(|at| i64::try_from(at).unwrap_or(i64::MAX));
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let kinds = serde_json::to_string(kinds)?;
        let mut query = self.db.read(OF_KINDS_SINCE)?;
        let rows = query.query_map(
            params![owner.to_string(), kinds, version, upto, limit],
            |row| row.get::<_, String>(0),
        )?;
        let mut records = Vec::new();
        for json in rows {
            records.push(serde_json::from_str(&json?)?);
        }
        Ok(records)
    }

    /// The highest factory version held from each owner.
    ///
    /// An owner is read only as this build writes it: text that is a machine id in the
    /// spelling `apply_factory` stores and `factory_since` looks it up by. Any other owner cell
    /// (a blob, text that is not UTF-8 or not a machine id, or a machine id spelt otherwise),
    /// which only a corrupt file or a newer build's id format leaves, is left out: one such row
    /// must not make the machine's hello say it holds no factory record, which would have every
    /// peer send it all of theirs again on every link, and it must not stand in for the version
    /// of an owner it may spell. Each such owner is warned of once while the store is open
    /// (`warn_unreadable_owner`).
    pub fn factory_versions(&self) -> Result<BTreeMap<MachineId, u64>, StoreError> {
        self.highest_versions(
            "SELECT owner, MAX(version) FROM factory_records GROUP BY owner ORDER BY owner",
        )
    }

    pub fn relay_versions(&self) -> Result<BTreeMap<MachineId, u64>, StoreError> {
        self.highest_versions(RELAY_VERSIONS)
    }

    fn highest_versions(&self, sql: &str) -> Result<BTreeMap<MachineId, u64>, StoreError> {
        let mut query = self.db.read(sql)?;
        // Read to the end before warning, so the warning's own writes never run inside the read.
        let rows = query
            .query_map([], |row| {
                let owner = row.get_ref(0)?;
                let id = owner.as_str().ok().and_then(|text| {
                    text.parse()
                        .ok()
                        .map(MachineId)
                        .filter(|id| id.to_string() == text)
                });
                // The column is TEXT and NOT NULL, so text and blobs are all a cell holds.
                let owner = id.ok_or_else(|| owner.as_bytes().unwrap_or_default().to_vec());
                Ok((owner, from_sql(row.get(1)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut versions = BTreeMap::new();
        for (owner, version) in rows {
            match owner {
                Ok(id) => {
                    versions.insert(id, version);
                }
                Err(cell) => warn_unreadable_owner(&self.db, &cell),
            }
        }
        Ok(versions)
    }

    /// The events of `run`, from every writer, by the lease generation they were written under,
    /// then by version, then by owner so that equal versions read the same everywhere.
    pub fn run_events(&self, run: &RunId) -> Result<Vec<RunEvent>, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut query = self.db.read(
            "SELECT record FROM factory_records WHERE kind = 'run_event' AND id >= ?1 AND id < ?2 \
             ORDER BY json_extract(record, '$.body.generation'), version, owner",
        )?;
        let rows = query.query_map(params![from, to], |row| row.get::<_, String>(0))?;
        let mut events = Vec::new();
        for json in rows {
            events.push(run_event(&json?)?);
        }
        Ok(events)
    }

    pub fn runs_changed(
        &self,
        named: &[&str],
        from: EpochMs,
    ) -> Result<BTreeSet<RunId>, StoreError> {
        let named: Vec<Option<&str>> = named.iter().copied().map(Some).chain([None]).collect();
        let named = serde_json::to_string(&named)?;
        let from = i64::try_from(from.0).unwrap_or(i64::MAX);
        let mut query = self.db.read(RUNS_CHANGED)?;
        let mut rows = query.query(params![named, from])?;
        let mut runs = BTreeSet::new();
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            counted::add(1);
            match run_of_key(&key) {
                Ok(run) => {
                    runs.insert(run);
                }
                Err(_) => tracing::warn!(%key, "a run event's key names no run"),
            }
        }
        Ok(runs)
    }

    pub fn run_events_unquoted(&self, run: &RunId) -> Result<Vec<RunEvent>, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut query = self.db.read(EVENTS_OF_RUN)?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut events = Vec::new();
        for row in rows {
            let (id, json) = row?;
            counted::add(1);
            match decode_row("run_event", &id, &json)? {
                FactoryBody::RunEvent(event) => events.push(event),
                other => {
                    let held = wrong_kind_of("run_event", &id, &other).to_string();
                    return Err(StoreError::Json(serde::de::Error::custom(held)));
                }
            }
        }
        events.sort_by_key(|event| event.generation);
        Ok(events)
    }

    /// The machines that wrote an event of `run`, each once, in the order of their ids. Read
    /// from the keys alone, one seek per writer, so a run's history is never visited and a row
    /// whose record cannot be read still names its writer. A key whose writer is not a machine
    /// id in the spelling this build writes is an error (`parse_machine`).
    pub fn run_writers(&self, run: &RunId) -> Result<Vec<MachineId>, StoreError> {
        let run = run.to_string();
        let (mut from, to) = range(&run);
        let mut query = self.db.read(WRITER_PROBE)?;
        let mut writers = Vec::new();
        while let Some(id) =
            query.query_row(params![from, to], |row| row.get::<_, Option<String>>(0))?
        {
            counted::add(1);
            // `<run>/<owner>/<version>`: the writer is the part after the run's `/`, up to the
            // next one. The next writer's keys start above `<run>/<owner>0`, since `0` is the
            // character after `/`.
            let rest = &id[run.len() + 1..];
            let owner = rest.split('/').next().unwrap_or(rest);
            writers.push(parse_machine(0, owner)?);
            from = format!("{run}/{owner}0");
        }
        Ok(writers)
    }

    /// The events of `run` that `writer` stored, each with its version, lowest version first:
    /// all of them when `above` is `None`, else only those above version `above`.
    ///
    /// Above a version, the read goes by the writer's index, so it visits only the records the
    /// writer stored since that version and never the run's history below it. A writer's
    /// records are stored in the order of their versions, on its own machine and on each one
    /// it syncs to, so none of this run's events can arrive later below `above`. A row this
    /// build cannot parse is an error, never skipped.
    pub fn run_events_by(
        &self,
        run: &RunId,
        writer: MachineId,
        above: Option<u64>,
    ) -> Result<Vec<(u64, RunEvent)>, StoreError> {
        let (from, to) = range(&format!("{run}/{writer}"));
        let row = |row: &rusqlite::Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?));
        let rows: Vec<(i64, String)> = match above {
            None => self
                .db
                .read(EVENTS_OF_WRITER)?
                .query_map(params![from, to], row)?
                .collect::<Result<_, _>>()?,
            Some(version) => {
                // Nothing stored is above i64::MAX, so a larger `version` correctly finds nothing.
                let version = i64::try_from(version).unwrap_or(i64::MAX);
                self.db
                    .read(EVENTS_OF_WRITER_ABOVE)?
                    .query_map(params![from, to, writer.to_string(), version], |row| {
                        Ok((row.get::<_, i64>(1)?, row.get::<_, String>(2)?))
                    })?
                    .collect::<Result<_, _>>()?
            }
        };
        rows.into_iter()
            .map(|(version, json)| Ok((from_sql(version), run_event(&json)?)))
            .collect()
    }

    pub fn run_event_generations_by(
        &self,
        repo: &str,
        writer: MachineId,
        above: u64,
    ) -> Result<Vec<VersionedGeneration>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(Vec::new());
        };
        let above = i64::try_from(above).unwrap_or(i64::MAX);
        let rows: Vec<(String, i64, String)> = self
            .db
            .read(EVENTS_OF_WRITER_ABOVE)?
            .query_map(params![from, to, writer.to_string(), above], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut generations = Vec::new();
        for (id, version, json) in rows {
            let generation = match run_of_key(&id) {
                Ok(run) if run.repo() != repo => continue,
                Ok(_) => serde_json::from_str::<FactoryRecord>(&json)
                    .map_err(StoreError::from)
                    .and_then(run_event_of)
                    .map(|event| event.generation),
                Err(error) => Err(error),
            };
            counted::add(1);
            generations.push((from_sql(version), generation));
        }
        Ok(generations)
    }

    /// Whether any writer has stored an event of `run` named `event`, whatever its data. The
    /// store answers yes or no and hands back no row of the run; it seeks the run's rows so
    /// named and reads no other ([`HAS_EVENT`]). A row this build cannot read as a run
    /// event, JSON or not, names no event.
    pub fn run_has_event(&self, run: &RunId, event: &str) -> Result<bool, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut query = self.db.read(HAS_EVENT)?;
        Ok(query.query_row(params![from, to, event], |row| row.get(0))?)
    }

    pub fn run_has_event_of(
        &self,
        run: &RunId,
        event: &str,
        thread: &str,
    ) -> Result<bool, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut query = self.db.read(HAS_EVENT_OF)?;
        let found: Option<bool> =
            query.query_row(params![from, to, event, thread], |row| row.get(0))?;
        found.ok_or_else(|| {
            StoreError::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                0,
                Type::Text,
                format!("a run_event row of {run} is not JSON").into(),
            ))
        })
    }

    /// The highest version of any factory record held from `owner`, or `None` with none. A
    /// writer's records are stored in the order of their versions, so none it wrote can arrive
    /// later below this.
    pub fn highest_factory_version(&self, owner: MachineId) -> Result<Option<u64>, StoreError> {
        let mut query = self.db.read(HIGHEST_VERSION)?;
        let highest: Option<i64> = query.query_row(params![owner.to_string()], |row| row.get(0))?;
        Ok(highest.map(from_sql))
    }

    pub fn highest_factory_version_but(
        &self,
        owner: MachineId,
        kinds: &[&str],
    ) -> Result<Option<u64>, StoreError> {
        let mut query = self.db.read(
            "SELECT MAX(version) FROM factory_records WHERE owner = ?1 \
             AND kind NOT IN (SELECT value FROM json_each(?2))",
        )?;
        let kinds = serde_json::to_string(kinds)?;
        let highest: Option<i64> =
            query.query_row(params![owner.to_string(), kinds], |row| row.get(0))?;
        Ok(highest.map(from_sql))
    }

    /// Every run of `repo` (`owner/name`, in any case) that has an event, once each, in order.
    /// A repo that is not a legal one has no runs.
    pub fn runs_of(&self, repo: &str) -> Result<Vec<RunId>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(Vec::new());
        };
        self.runs_in(from, &to, |run| run.repo() == repo)
    }

    pub fn runs_of_issue(&self, repo: &str, issue: IssueKey) -> Result<Vec<RunId>, StoreError> {
        let Some((repo, from, to)) = issue_key_range(repo, issue) else {
            return Ok(Vec::new());
        };
        self.runs_in(from, &to, |run| run.repo() == repo && run.issue() == issue)
    }

    fn runs_in(
        &self,
        mut from: String,
        to: &str,
        keep: impl Fn(&RunId) -> bool,
    ) -> Result<Vec<RunId>, StoreError> {
        let mut query = self.db.read(WRITER_PROBE)?;
        let mut runs = BTreeSet::new();
        while let Some(id) =
            query.query_row(params![from, to], |row| row.get::<_, Option<String>>(0))?
        {
            counted::add(1);
            let run = run_of_key(&id)?;
            if keep(&run) {
                runs.insert(run);
            }
            from = format!("{}0", run_part(&id));
        }
        Ok(runs.into_iter().collect())
    }

    /// The newest `host_run` record (the highest lease generation) of each run of `repo`
    /// (`owner/name`, in any case), from whichever machine wrote it, in run order. A repo that
    /// is not a legal one has none. A record is keyed `<run>/<generation>`, so the rows are
    /// found by the same key range as [`Store::runs_of`], and the repo of each run is still
    /// checked. Only the newest generation's rows of each run are decoded, picked by their
    /// keys: an older generation is never read again. A row so picked that this build cannot
    /// read is an error, never skipped: the record is the only note of what was sent to the
    /// host. Every run of the repo is read each pass, ended ones too, as the fleet's own view
    /// reads every record of the store each pass.
    pub fn host_runs(&self, repo: &str) -> Result<Vec<HostRun>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(Vec::new());
        };
        self.newest_host_runs(&from, &to, |run| run.repo() == repo, HostRunsRead::Own)
    }

    pub fn away_posts_for(&self, post: &Posted) -> Result<Vec<StoredAwayPost>, StoreError> {
        let (slot, raised_at) = match post {
            Posted::Digest { slot } => (Some(slot), None),
            Posted::Item { raised_at, .. } => (None, Some(raised_at)),
            Posted::Unknown => (None, None),
        };
        let mut tries = self.away_posts(
            AWAY_POSTS_FOR,
            params![
                slot.map(|at| to_sql("slot", at.0)).transpose()?,
                raised_at.map(|at| to_sql("raised_at", at.0)).transpose()?
            ],
        )?;
        tries.retain(|held| held.body.post == *post);
        tries.sort_by_key(|held| (held.owner, held.version));
        Ok(tries)
    }

    pub fn last_delivered_digest(&self) -> Result<Option<EpochMs>, StoreError> {
        let tries = self.away_posts(AWAY_DIGESTS, params![])?;
        let slots = tries.into_iter().filter_map(|held| match held.body.post {
            Posted::Digest { slot } if held.body.delivered => Some(slot),
            _ => None,
        });
        Ok(slots.max_by_key(|slot| slot.0))
    }

    pub fn away_posts_by(
        &self,
        writer: MachineId,
        limit: usize,
    ) -> Result<Vec<StoredAwayPost>, StoreError> {
        let mut below = i64::MAX;
        let mut tries = Vec::new();
        while tries.len() < limit {
            let newest = self.away_posts(NEWEST_AWAY_POST, params![writer.to_string(), below])?;
            let Some(newest) = newest.into_iter().next() else {
                break;
            };
            below = to_sql("version", newest.version)?;
            tries.push(newest);
        }
        Ok(tries)
    }

    fn away_posts(
        &self,
        sql: &str,
        with: impl rusqlite::Params,
    ) -> Result<Vec<StoredAwayPost>, StoreError> {
        let mut query = self.db.read(sql)?;
        let rows = query.query_map(with, |row| {
            Ok((
                row.get::<_, String>(0)?,
                parse_machine(1, &row.get::<_, String>(1)?)?,
                from_sql(row.get::<_, i64>(2)?),
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut tries = Vec::new();
        for row in rows {
            let (id, owner, version, json) = row?;
            let body = match decode_row("away_post", &id, &json)? {
                FactoryBody::AwayPost(body) => body,
                other => return Err(wrong_kind_of("away_post", &id, &other)),
            };
            tries.push(StoredAwayPost {
                owner,
                version,
                body,
            });
        }
        Ok(tries)
    }

    pub fn director_record(&self, run: &RunId) -> Result<Option<StoredDirector>, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut held = self.newest_directors(&from, &to, |held| held == run)?;
        Ok(held.pop())
    }

    pub fn director_records_of_issue(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<StoredDirector>, StoreError> {
        let Some((repo, from, to)) = issue_key_range(repo, issue) else {
            return Ok(Vec::new());
        };
        self.newest_directors(&from, &to, |run| run.repo() == repo && run.issue() == issue)
    }

    pub fn council_settles_of_issue(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<CouncilSettleRecord>, StoreError> {
        const KIND: &str = "council_settle";
        let Some((repo, from, to)) = issue_key_range(repo, issue) else {
            return Ok(Vec::new());
        };
        let mut query = self.db.read(
            "SELECT id, record FROM factory_records
             WHERE kind = 'council_settle' AND id >= ?1 AND id < ?2
             ORDER BY version, owner",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut settles = Vec::new();
        for row in rows {
            let (id, json) = row?;
            match decode_row(KIND, &id, &json)? {
                FactoryBody::CouncilSettle(settle)
                    if settle.run.repo() == repo && settle.run.issue() == issue =>
                {
                    settles.push(settle);
                }
                FactoryBody::CouncilSettle(_) => {}
                other => return Err(wrong_kind_of(KIND, &id, &other)),
            }
        }
        Ok(settles)
    }

    pub fn director_records(&self, repo: &str) -> Result<Vec<StoredDirector>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(Vec::new());
        };
        self.newest_directors(&from, &to, |run| run.repo() == repo)
    }

    fn newest_directors(
        &self,
        from: &str,
        to: &str,
        keep: impl Fn(&RunId) -> bool,
    ) -> Result<Vec<StoredDirector>, StoreError> {
        let mut query = self.db.read(
            "SELECT id, owner, version, record FROM factory_records
             WHERE kind = 'director' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    parse_machine(1, &row.get::<_, String>(1)?)?,
                    from_sql(row.get::<_, i64>(2)?),
                    row.get::<_, String>(3)?,
                ),
            ))
        })?;
        let picked = newest_per_run(rows, &keep)?;
        let mut held = Vec::new();
        for (id, (owner, version, json)) in picked {
            let record = match decode_row("director", &id, &json)? {
                FactoryBody::Director(record) => record,
                other => return Err(wrong_kind_of("director", &id, &other)),
            };
            if keep(&record.run) {
                held.push(StoredDirector {
                    owner,
                    version,
                    record,
                });
            }
        }
        held.sort_by_key(|held| (held.record.generation, held.version));
        Ok(held)
    }

    pub fn resume_ask(&self, run: &RunId) -> Result<Option<StoredResumeAsk>, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut held = self.newest_resume_asks(&from, &to, |held| held == run)?;
        Ok(held.pop())
    }

    pub fn run_answer(&self, run: &RunId) -> Result<Option<StoredRunAnswer>, StoreError> {
        let (from, to) = range(&run.to_string());
        let mut query = self.db.read(
            "SELECT id, owner, version, record FROM factory_records
             WHERE kind = 'run_answer' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                parse_machine(1, &row.get::<_, String>(1)?)?,
                from_sql(row.get::<_, i64>(2)?),
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut newest: Option<StoredRunAnswer> = None;
        for row in rows {
            let (id, owner, version, json) = row?;
            let record = match decode_row("run_answer", &id, &json)? {
                FactoryBody::RunAnswer(record) => record,
                other => return Err(wrong_kind_of("run_answer", &id, &other)),
            };
            if newest
                .as_ref()
                .is_none_or(|held| record.generation > held.record.generation)
            {
                newest = Some(StoredRunAnswer {
                    owner,
                    version,
                    record,
                });
            }
        }
        Ok(newest)
    }

    pub fn resume_asks(&self, repo: &str) -> Result<Vec<StoredResumeAsk>, StoreError> {
        let Some((repo, from, to)) = run_key_range(repo) else {
            return Ok(Vec::new());
        };
        self.newest_resume_asks(&from, &to, |run| run.repo() == repo)
    }

    fn newest_resume_asks(
        &self,
        from: &str,
        to: &str,
        keep: impl Fn(&RunId) -> bool,
    ) -> Result<Vec<StoredResumeAsk>, StoreError> {
        let mut query = self.db.read(
            "SELECT id, owner, version, record FROM factory_records
             WHERE kind = 'resume_ask' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    parse_machine(1, &row.get::<_, String>(1)?)?,
                    from_sql(row.get::<_, i64>(2)?),
                    row.get::<_, String>(3)?,
                ),
            ))
        })?;
        let picked = newest_per_run(rows, &keep)?;
        let mut held = Vec::new();
        for (id, (owner, version, json)) in picked {
            let record = match decode_row("resume_ask", &id, &json)? {
                FactoryBody::ResumeAsk(record) => record,
                other => return Err(wrong_kind_of("resume_ask", &id, &other)),
            };
            if keep(&record.run) {
                held.push(StoredResumeAsk {
                    owner,
                    version,
                    record,
                });
            }
        }
        held.sort_by_key(|held| (held.record.generation, held.version));
        Ok(held)
    }

    pub fn queue_record(&self, project: ProjectId) -> Result<Option<StoredQueue>, StoreError> {
        let (from, to) = range(&project.to_string());
        let mut query = self.db.read(
            "SELECT id, owner, version, record FROM factory_records
             WHERE kind = 'queue' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    parse_machine(1, &row.get::<_, String>(1)?)?,
                    from_sql(row.get::<_, i64>(2)?),
                    row.get::<_, String>(3)?,
                ),
            ))
        })?;
        let mut picked = highest_generations(rows, |id| {
            let (project, generation) = id.rsplit_once('/')?;
            Some((project, generation.parse().unwrap_or(u64::MAX)))
        })?;
        let Some((id, (owner, version, json))) = picked.pop() else {
            return Ok(None);
        };
        match decode_row("queue", &id, &json)? {
            FactoryBody::Queue(record) => Ok(Some(StoredQueue {
                owner,
                version,
                record,
            })),
            other => Err(wrong_kind_of("queue", &id, &other)),
        }
    }

    pub fn forget_away_records_before(&mut self, before: EpochMs) -> Result<usize, StoreError> {
        let before = i64::try_from(before.0).unwrap_or(i64::MAX);
        self.db.write(Touched::Fleet, |tx| {
            Ok(tx
                .prepare_cached(
                    "DELETE FROM factory_records
                     WHERE kind IN ('schedule_event', 'away_post')
                       AND CASE WHEN json_valid(record)
                                THEN json_extract(record, '$.body.at') END < ?1
                       AND version < (SELECT MAX(held.version) FROM factory_records AS held
                                      WHERE held.owner = factory_records.owner)",
                )?
                .execute(params![before])?)
        })
    }

    pub fn schedule_events(
        &self,
        schedule: ScheduleId,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        let (from, to) = range(&schedule.to_string());
        let mut held = self.schedule_events_in(&from, &to, Unreadable::Fail)?;
        held.sort_by_key(|e| (std::cmp::Reverse(e.body.slot), e.owner, e.version));
        Ok(held)
    }

    pub fn slot_events(
        &self,
        schedule: ScheduleId,
        slot: EpochMs,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        let (from, to) = range(&format!("{schedule}/{}", slot.0));
        let mut held = self.schedule_events_in(&from, &to, Unreadable::Fail)?;
        held.sort_by_key(|e| (e.owner, e.version));
        Ok(held)
    }

    pub fn readable_slot_events(
        &self,
        schedule: ScheduleId,
        slot: EpochMs,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        #[cfg(test)]
        self.fault(super::Op::SlotEvents)?;
        let (from, to) = range(&format!("{schedule}/{}", slot.0));
        let mut held = self.schedule_events_in(&from, &to, Unreadable::Skip)?;
        held.sort_by_key(|e| (e.owner, e.version));
        Ok(held)
    }

    pub fn over_limit_trails_since(
        &self,
        from: EpochMs,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        let mut query = self.db.read(OVER_LIMIT_SLOTS)?;
        let rows = query.query_map(params![to_sql("from", from.0)?], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })?;
        let mut slots = BTreeSet::new();
        for row in rows {
            let (id, version, schedule, slot) = row?;
            let read = match (schedule, slot) {
                (Some(schedule), Some(slot)) => uuid::Uuid::parse_str(&schedule)
                    .ok()
                    .zip(u64::try_from(slot).ok()),
                _ => None,
            };
            match read {
                Some((schedule, slot)) => {
                    slots.insert((ScheduleId(schedule), EpochMs(slot)));
                }
                None => {
                    if first_warning(&self.db, "over_limit_slot", &id, version) {
                        tracing::warn!(
                            %id,
                            "an over_limit schedule event this build cannot place is left out"
                        );
                    }
                }
            }
        }
        let mut held = Vec::new();
        for (schedule, slot) in slots {
            held.extend(self.readable_slot_events(schedule, slot)?);
        }
        Ok(held)
    }

    pub fn schedule_events_since(
        &self,
        from: EpochMs,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        let mut held = self.schedule_events_in("", &char::MAX.to_string(), Unreadable::Fail)?;
        held.retain(|e| e.body.at > from);
        held.sort_by_key(|e| (e.body.schedule, e.body.slot, e.owner, e.version));
        Ok(held)
    }

    fn schedule_events_in(
        &self,
        from: &str,
        to: &str,
        unreadable: Unreadable,
    ) -> Result<Vec<StoredScheduleEvent>, StoreError> {
        let mut query = self.db.read(
            "SELECT id, owner, version, record FROM factory_records
             WHERE kind = 'schedule_event' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut held = Vec::new();
        for row in rows {
            let (id, owner, raw_version, json) = row?;
            let version = from_sql(raw_version);
            let read = parse_machine(1, &owner)
                .map_err(StoreError::from)
                .and_then(|owner| match decode_row("schedule_event", &id, &json)? {
                    FactoryBody::ScheduleEvent(body) => Ok((owner, body)),
                    other => Err(wrong_kind_of("schedule_event", &id, &other)),
                });
            let (owner, body) = match (read, unreadable) {
                (Ok(read), _) => read,
                (Err(error), Unreadable::Fail) => return Err(error),
                (Err(error), Unreadable::Skip) => {
                    if first_warning(&self.db, "schedule_event", &id, raw_version) {
                        tracing::warn!(%id, version, %error, "a schedule event this build cannot read is left out");
                    }
                    continue;
                }
            };
            held.push(StoredScheduleEvent {
                owner,
                version,
                body,
            });
        }
        Ok(held)
    }

    pub fn slots_of(&self, schedule: ScheduleId) -> Result<BTreeSet<EpochMs>, StoreError> {
        let (from, to) = range(&schedule.to_string());
        let mut query = self.db.read(
            "SELECT id FROM factory_records
             WHERE kind = 'schedule_event' AND id >= ?1 AND id < ?2",
        )?;
        let keys = query.query_map(params![from, to], |row| row.get::<_, String>(0))?;
        let slots = keys.map(|key| Ok(slot_of_key(&key?).map(|(_, slot)| slot)));
        slots.filter_map(Result::transpose).collect()
    }

    pub fn slots_changed(
        &self,
        after: &str,
        from: EpochMs,
        page: u32,
    ) -> Result<ChangedSlots, StoreError> {
        let mut bound = self.db.read(PAGE_OF_SLOTS)?;
        let (read, last) = bound.query_row(params![after, page], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let Some(last) = last else {
            return Ok(ChangedSlots::default());
        };
        let mut query = self.db.read(
            "SELECT id FROM factory_records
             WHERE kind = 'schedule_event' AND id > ?1 AND id <= ?2
             AND CASE WHEN json_valid(record)
                 THEN COALESCE(json_extract(record, '$.body.at') > ?3, 1) ELSE 1 END",
        )?;
        let from = i64::try_from(from.0).unwrap_or(i64::MAX);
        let mut slots = Vec::new();
        let mut rows = query.query(params![after, last, from])?;
        while let Some(row) = rows.next()? {
            let slot = slot_of_key(&row.get::<_, String>(0)?);
            slots.extend(slot.filter(|slot| slots.last() != Some(slot)));
        }
        Ok(ChangedSlots {
            slots,
            next: (read == page).then_some(last),
        })
    }

    pub fn host_runs_beside(&self, repo: &str) -> Result<Vec<HostRun>, StoreError> {
        let repo = run_key_range(repo).map(|(repo, _, _)| repo);
        let every = char::MAX.to_string();
        self.newest_host_runs(
            "",
            &every,
            |run| Some(run.repo()) != repo.as_deref(),
            HostRunsRead::Beside,
        )
    }

    fn newest_host_runs(
        &self,
        from: &str,
        to: &str,
        keep: impl Fn(&RunId) -> bool,
        read: HostRunsRead,
    ) -> Result<Vec<HostRun>, StoreError> {
        let remembers = read == HostRunsRead::Beside && ended_host_runs_memo(&self.db);
        let mut query = if remembers {
            self.db.read(
                "SELECT f.id, CASE WHEN EXISTS (SELECT 1 FROM temp.factory_host_runs_ended e \
                 WHERE e.id = f.id AND e.version = f.version) THEN NULL ELSE f.record END, \
                 f.version FROM factory_records f \
                 WHERE f.kind = 'host_run' AND f.id >= ?1 AND f.id < ?2",
            )?
        } else {
            self.db.read(
                "SELECT id, record, version FROM factory_records
                 WHERE kind = 'host_run' AND id >= ?1 AND id < ?2",
            )?
        };
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, Option<String>>(1)?, row.get::<_, i64>(2)?),
            ))
        })?;
        let picked = newest_per_run(rows, &keep)?;
        let mut newest: BTreeMap<RunId, HostRun> = BTreeMap::new();
        for (id, (json, version)) in picked {
            let Some(json) = json else {
                continue;
            };
            let decoded = decode_row("host_run", &id, &json).and_then(|body| match body {
                FactoryBody::HostRun(host) => Ok(host),
                other => Err(wrong_kind_of("host_run", &id, &other)),
            });
            let host = match decoded {
                Ok(host) => host,
                Err(error) if read == HostRunsRead::Beside => {
                    if first_warning(&self.db, "host_run", &id, version) {
                        tracing::warn!(%id, %error, "a host_run record this build cannot read is left out of the count");
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if remembers && host.vims().workspaces.is_empty() {
                remember_ended_host_run(&self.db, &id, version);
            }
            if !keep(&host.run) {
                continue;
            }
            match newest.get(&host.run) {
                Some(held) if held.generation >= host.generation => {}
                _ => {
                    newest.insert(host.run.clone(), host);
                }
            }
        }
        Ok(newest.into_values().collect())
    }

    pub fn host_sessions(&self) -> Result<Vec<HostSession>, StoreError> {
        let every = char::MAX.to_string();
        self.newest_host_sessions("", &every)
    }

    pub fn newest_host_session(
        &self,
        session: SessionId,
    ) -> Result<Option<HostSession>, StoreError> {
        let (from, to) = range(&session.to_string());
        Ok(self
            .newest_host_sessions(&from, &to)?
            .into_iter()
            .find(|host| host.session == session))
    }

    pub fn newest_host_session_generation(
        &self,
        session: SessionId,
        skip: impl Fn(&HostSession) -> bool,
    ) -> Result<Vec<HostSession>, StoreError> {
        let (from, to) = range(&session.to_string());
        let mut query = self.host_session_query()?;
        let mut rows = query
            .query_map(params![from, to], host_session_columns)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        loop {
            let top = highest_generations(rows.iter().cloned().map(Ok), host_session_slot)?;
            if top.is_empty() {
                return Ok(Vec::new());
            }
            rows.retain(|(id, _)| !top.iter().any(|(picked, _)| picked == id));
            let mut kept = Vec::new();
            for (id, json) in top {
                let host = host_session_of(&id, &json)?;
                if host.session == session && !skip(&host) {
                    kept.push(host);
                }
            }
            if !kept.is_empty() {
                kept.sort_by_key(|host| std::cmp::Reverse(host_session_rank(host)));
                return Ok(kept);
            }
        }
    }

    fn newest_host_sessions(&self, from: &str, to: &str) -> Result<Vec<HostSession>, StoreError> {
        let mut query = self.host_session_query()?;
        let rows = query.query_map(params![from, to], host_session_columns)?;
        let picked = highest_generations(rows, host_session_slot)?;
        let mut newest: BTreeMap<SessionId, HostSession> = BTreeMap::new();
        for (id, json) in picked {
            let host = host_session_of(&id, &json)?;
            match newest.get(&host.session) {
                Some(held) if host_session_rank(held) >= host_session_rank(&host) => {}
                _ => {
                    newest.insert(host.session, host);
                }
            }
        }
        Ok(newest.into_values().collect())
    }

    fn host_session_query(&self) -> Result<rusqlite::CachedStatement<'_>, StoreError> {
        self.db.read(
            "SELECT id, record FROM factory_records
             WHERE kind = 'host_session' AND id >= ?1 AND id < ?2",
        )
    }

    pub fn live_manual_host_sessions(
        &self,
        owner: MachineId,
    ) -> Result<Vec<HostSession>, StoreError> {
        let mut query = self
            .db
            .read("SELECT id FROM factory_records WHERE kind = 'host_session'")?;
        let rows = query.query_map([], |row| Ok((row.get::<_, String>(0)?, ())))?;
        let mut newest: BTreeMap<String, String> = BTreeMap::new();
        for (id, ()) in highest_generations(rows, host_session_slot)? {
            let session = host_session_slot(&id).map_or("", |(session, _)| session);
            match newest.get(session) {
                Some(held) if host_session_writer(held) <= host_session_writer(&id) => {}
                _ => {
                    newest.insert(session.to_owned(), id);
                }
            }
        }
        let me = owner.to_string();
        let mut record = self.db.read(
            "SELECT CASE WHEN NOT json_valid(record) THEN record \
             WHEN json_extract(record, '$.body.task.kind') IS 'manual' \
             AND json_extract(record, '$.body.state') NOT IN ('finished', 'failed') \
             THEN record END FROM factory_records WHERE kind = 'host_session' AND id = ?1",
        )?;
        let mut live = Vec::new();
        for id in newest
            .into_values()
            .filter(|id| host_session_writer(id) == me)
        {
            let json = record
                .query_row(params![id], |row| row.get::<_, Option<String>>(0))
                .optional()?
                .flatten();
            let Some(json) = json else {
                continue;
            };
            match decode_row("host_session", &id, &json)? {
                FactoryBody::HostSession(host) => live.push(host),
                other => return Err(wrong_kind_of("host_session", &id, &other)),
            }
        }
        Ok(live)
    }

    pub fn manual_workspaces(&self) -> Result<Vec<ManualWorkspace>, StoreError> {
        let every = char::MAX.to_string();
        self.manual_workspaces_in("", &every)
    }

    pub fn manual_workspace(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Option<ManualWorkspace>, StoreError> {
        let (from, to) = range(&workspace.to_string());
        Ok(self
            .manual_workspaces_in(&from, &to)?
            .into_iter()
            .find(|held| held.workspace == workspace))
    }

    pub fn accounts(&self) -> Result<Vec<AccountRecord>, StoreError> {
        Ok(self.accounts_and_unreadable()?.0)
    }

    pub(crate) fn accounts_and_unreadable(
        &self,
    ) -> Result<(Vec<AccountRecord>, Vec<String>), StoreError> {
        let mut query = self
            .db
            .read("SELECT id, version, record FROM factory_records WHERE kind = 'account'")?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut accounts = Vec::new();
        let mut unreadable = Vec::new();
        for (id, version, json) in rows {
            match decode_row("account", &id, &json) {
                Ok(FactoryBody::Account(account)) => accounts.push(account),
                Ok(other) => return Err(wrong_kind_of("account", &id, &other)),
                Err(error) => {
                    if first_warning(&self.db, "account", &id, version) {
                        tracing::warn!(%id, %error, "an account record this build cannot read is left out");
                    }
                    unreadable.push(id);
                }
            }
        }
        accounts.sort_by_key(|account| (account.owner, account.id));
        Ok((accounts, unreadable))
    }

    fn manual_workspaces_in(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<ManualWorkspace>, StoreError> {
        let mut query = self.db.read(
            "SELECT id, record FROM factory_records
             WHERE kind = 'host_workspace' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut workspaces = Vec::new();
        for row in rows {
            let (id, json) = row?;
            match decode_row("host_workspace", &id, &json)? {
                FactoryBody::ManualWorkspace(workspace) => workspaces.push(workspace),
                other => return Err(wrong_kind_of("host_workspace", &id, &other)),
            }
        }
        workspaces.sort_by_key(|workspace| (workspace.workspace, workspace.owner));
        Ok(workspaces)
    }

    /// How many SELECTs the factory reads of this thread (`session_turn`, `held`,
    /// `session_turns`, `helds`) have run so far, for tests that show a read's query count
    /// does not grow with the fleet.
    #[cfg(test)]
    pub fn factory_queries() -> usize {
        queried::read()
    }

    /// How many run event rows the reads of this thread have handed back so far, as events
    /// or as ids. A yes or no, such as [`run_has_event`](Self::run_has_event), counts none.
    #[cfg(test)]
    pub fn run_rows_read() -> usize {
        counted::read()
    }

    /// Every writer's factory status for `project`, by machine.
    ///
    /// A status this build cannot read, one a newer build left before a rollback, is left out
    /// with a warning, as [`sessions_of`](Self::sessions_of) does, so one writer's status
    /// never hides the others'; so is a status row that holds another kind of record.
    /// [`highest_generation`](Self::highest_generation) still counts its generation. The other
    /// reads give an error for such a row instead: [`run_events`](Self::run_events) because a
    /// run with an event left out reads as another run, and [`held`](Self::held) and
    /// [`session_turn`](Self::session_turn) because they read one record, which would then
    /// read as absent.
    pub fn statuses(
        &self,
        project: ProjectId,
    ) -> Result<Vec<(MachineId, FactoryStatus)>, StoreError> {
        let (from, to) = range(&project.to_string());
        let mut query = self.db.read(
            "SELECT owner, version, record FROM factory_records WHERE kind = 'factory_status' \
             AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut statuses = Vec::new();
        for row in rows {
            let (owner, version, json) = row?;
            match serde_json::from_str::<FactoryRecord>(&json) {
                Ok(FactoryRecord {
                    owner,
                    body: FactoryBody::Status(status),
                    ..
                }) => statuses.push((owner, status)),
                Ok(record) => {
                    let kind = record.body.kind();
                    tracing::warn!(%project, %owner, version, kind, "a factory status row that holds another kind of record is left out");
                }
                Err(error) => {
                    tracing::warn!(%project, %owner, version, %error, "a factory status this build cannot read is left out");
                }
            }
        }
        statuses.sort_by_key(|(machine, _)| *machine);
        Ok(statuses)
    }

    /// The highest lease generation any writer's status for `project` holds, or `0` with none.
    ///
    /// Only the generation of each status row is read, so a status
    /// [`statuses`](Self::statuses) leaves out still counts: a lease checked against a lower
    /// generation could be taken from the writer that holds the higher one. A row whose
    /// generation is not a whole number from 0 up is an error, since the highest is then not
    /// known.
    pub fn highest_generation(&self, project: ProjectId) -> Result<u64, StoreError> {
        let (from, to) = range(&project.to_string());
        let mut query = self.db.read(
            "SELECT json_extract(record, '$.body.generation') FROM factory_records \
             WHERE kind = 'factory_status' AND id >= ?1 AND id < ?2",
        )?;
        let rows = query.query_map(params![from, to], |row| {
            let generation: i64 = row.get(0)?;
            u64::try_from(generation).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Integer, Box::new(e))
            })
        })?;
        let mut highest = 0;
        for generation in rows {
            highest = highest.max(generation?);
        }
        Ok(highest)
    }

    /// The logins `machine` holds a token for, read by its key.
    pub fn held(&self, machine: MachineId) -> Result<Option<MachineHeld>, StoreError> {
        match self.factory_by_key("machine_held", &machine.to_string())? {
            Some(FactoryBody::Held(held)) => Ok(Some(held)),
            Some(other) => Err(wrong_kind("machine_held", &other)),
            None => Ok(None),
        }
    }

    /// The newest turn of `session` written by the machine that owns P1's record of it, read
    /// by its key. A turn from any other machine is never the session's. A turn and P1's
    /// session record sync apart, so a turn held before the record is stored and reads as
    /// `None` until the record says whose session it is.
    pub fn session_turn(&self, session: SessionId) -> Result<Option<SessionTurn>, StoreError> {
        #[cfg(test)]
        self.fault(super::Op::SessionTurn)?;
        queried::add();
        let owner: Option<String> = self
            .db
            .read("SELECT owner FROM records WHERE kind = 'session' AND id = ?1")?
            .query_row(params![session.to_string()], |row| row.get(0))
            .optional()?;
        let Some(owner) = owner else {
            return Ok(None);
        };
        match self.factory_by_key("session_turn", &format!("{session}/{owner}"))? {
            Some(FactoryBody::Turn(turn)) => Ok(Some(turn)),
            Some(other) => Err(wrong_kind("session_turn", &other)),
            None => Ok(None),
        }
    }

    /// The turn of every session that is not deleted, each by the rule of
    /// [`session_turn`](Self::session_turn) (the turn written by the machine that owns P1's
    /// record of the session), in one query. A session whose P1 record is deleted is not looked
    /// at, so a turn of it that cannot be read fails nothing; a P1 record that is not JSON is
    /// not deleted. A session id not spelt as this build writes one is a key no `session_turn`
    /// lookup finds, so it is left out. A row whose record cannot be read, or that holds another
    /// kind of record, is an error that names the row's `<session>/<owner>` key and holds
    /// nothing of the record.
    pub fn session_turns(&self) -> Result<BTreeMap<SessionId, SessionTurn>, StoreError> {
        queried::add();
        let mut query = self.db.read(
            "SELECT r.id, f.id, f.record FROM records r \
             JOIN factory_records f ON f.kind = 'session_turn' AND f.id = r.id || '/' || r.owner \
             WHERE r.kind = 'session' AND NOT COALESCE( \
                 CASE WHEN json_valid(r.record) THEN json_extract(r.record, '$.deleted') END, 0)",
        )?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut turns = BTreeMap::new();
        for row in rows {
            let (text, key, json) = row?;
            let Some(session) = text
                .parse()
                .ok()
                .map(SessionId)
                .filter(|id| id.to_string() == text)
            else {
                continue;
            };
            match decode_row("session_turn", &key, &json)? {
                FactoryBody::Turn(turn) => {
                    turns.insert(session, turn);
                }
                other => return Err(wrong_kind_of("session_turn", &key, &other)),
            }
        }
        Ok(turns)
    }

    /// What every machine holds, in one query. A readable row reads as [`held`](Self::held)
    /// reads it. A row keyed by an id that is not a machine id in the spelling this build
    /// writes is a key no `held(machine)` can name, so it is left out, not an error (as
    /// [`factory_versions`](Self::factory_versions) leaves out an owner spelt otherwise, and
    /// warns of it once). Unlike `held`, which fails on it, a row whose record cannot be
    /// decoded, one a newer build wrote before a rollback, is left out, so that machine reads
    /// as one that has not said what it holds and the others are read as usual. It is warned
    /// of once per version of the row while the store is open, with a line that names the
    /// machine and holds nothing of the record (`warn_unreadable_held`). A row that holds
    /// another kind of record, or a query or a cell that fails, is an error.
    pub fn helds(&self) -> Result<BTreeMap<MachineId, MachineHeld>, StoreError> {
        queried::add();
        let mut query = self
            .db
            .read("SELECT id, version, record FROM factory_records WHERE kind = 'machine_held'")?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut helds = BTreeMap::new();
        for row in rows {
            let (text, version, json) = row?;
            let Ok(machine) = parse_machine(0, &text) else {
                continue;
            };
            match decode_row("machine_held", &text, &json) {
                Ok(FactoryBody::Held(held)) => {
                    helds.insert(machine, held);
                }
                Ok(other) => return Err(wrong_kind_of("machine_held", &text, &other)),
                Err(error) => warn_unreadable_held(&self.db, machine, version, &error),
            }
        }
        Ok(helds)
    }

    fn factory_by_key(&self, kind: &str, id: &str) -> Result<Option<FactoryBody>, StoreError> {
        queried::add();
        let mut query = self
            .db
            .read("SELECT record FROM factory_records WHERE kind = ?1 AND id = ?2")?;
        let json: Option<String> = query
            .query_row(params![kind, id], |row| row.get(0))
            .optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        let record: FactoryRecord = serde_json::from_str(&json)?;
        Ok(Some(record.body))
    }
}

/// Warns that a factory row whose owner this build cannot read is left out of the versions
/// held, once per owner cell (its bytes) while `conn` is open, which is once a start: the owners
/// warned of are kept in a table of the connection's own, which goes when it closes. That table
/// holds at most one row per unreadable owner the store holds, and no peer can add one, since a
/// record is stored under the machine id it came from, in this build's spelling. Should that
/// table fail, the warning goes anyway. The line holds nothing of the row: not the owner and not
/// its version.
fn warn_unreadable_owner(db: &Db, owner: &[u8]) {
    let inserted = db
        .memo(
            "CREATE TEMP TABLE IF NOT EXISTS factory_owners_warned (owner BLOB PRIMARY KEY)",
            [],
        )
        .and_then(|_| {
            db.memo(
                "INSERT OR IGNORE INTO temp.factory_owners_warned (owner) VALUES (?1)",
                params![owner],
            )
        });
    if !matches!(inserted, Ok(0)) {
        tracing::warn!(
            "a factory row whose owner this build cannot read is left out of the factory \
             versions held"
        );
    }
}

/// Warns that what `machine` holds is left out of [`Store::helds`], its row at `version` being
/// one this build cannot decode: once per machine and version while `conn` is open, so a read
/// every tick does not repeat it, and again when the row is written at another version. The
/// versions warned of are kept in a table of the connection's own, one row per machine, which
/// goes when it closes. Should that table fail, the warning goes anyway. `error` names the
/// machine, the fault and where it is, and nothing of the record ([`decode_row`]).
fn warn_unreadable_held(db: &Db, machine: MachineId, version: i64, error: &StoreError) {
    if first_warning(db, "machine_held", &machine.to_string(), version) {
        tracing::warn!("what {machine} holds is left out: {error}");
    }
}

fn first_warning(db: &Db, kind: &str, id: &str, version: i64) -> bool {
    let changed = db
        .memo(
            "CREATE TEMP TABLE IF NOT EXISTS factory_unreadable_warned \
             (kind TEXT NOT NULL, id TEXT NOT NULL, version INTEGER NOT NULL, \
             PRIMARY KEY (kind, id))",
            [],
        )
        .and_then(|_| {
            db.memo(
                "INSERT INTO temp.factory_unreadable_warned (kind, id, version) \
                 VALUES (?1, ?2, ?3) \
                 ON CONFLICT (kind, id) DO UPDATE SET version = excluded.version \
                 WHERE version <> excluded.version",
                params![kind, id, version],
            )
        });
    !matches!(changed, Ok(0))
}

#[derive(Clone, Copy)]
enum Unreadable {
    Fail,
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostRunsRead {
    Own,
    Beside,
}

fn ended_host_runs_memo(db: &Db) -> bool {
    let made = db.memo(
        "CREATE TEMP TABLE IF NOT EXISTS factory_host_runs_ended \
         (id TEXT PRIMARY KEY, version INTEGER NOT NULL)",
        [],
    );
    if let Err(error) = &made {
        tracing::debug!(%error, "every ended host_run record is read again this count");
    }
    made.is_ok()
}

fn remember_ended_host_run(db: &Db, id: &str, version: i64) {
    let remembered = db.memo(
        "INSERT INTO temp.factory_host_runs_ended (id, version) VALUES (?1, ?2) \
         ON CONFLICT (id) DO UPDATE SET version = excluded.version",
        params![id, version],
    );
    if let Err(error) = remembered {
        tracing::debug!(%id, %error, "an ended host_run record is read again next count");
    }
}

fn write_own_in_tx(
    tx: &rusqlite::Transaction<'_>,
    owner: MachineId,
    body: FactoryBody,
) -> Result<(u64, Applied), StoreError> {
    let version = next_own_factory_version(tx)?;
    let record = FactoryRecord {
        owner,
        version,
        body,
    };
    let mut covered = Covered::default();
    let applied = apply_factory_in_tx(
        tx,
        &record,
        None,
        &owner.to_string(),
        &mut covered,
        &mut Vec::new(),
    )?;
    covered.discard(tx)?;
    Ok((version, applied))
}

fn next_own_factory_version(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let version: i64 = tx
        .prepare_cached(
            "INSERT INTO own_factory_version (only, version) VALUES (1, 1)
             ON CONFLICT (only) DO UPDATE SET version = version + 1 RETURNING version",
        )?
        .query_row([], |row| row.get(0))?;
    Ok(from_sql(version))
}

pub(super) fn own_factory_version(db: &Db) -> Result<u64, StoreError> {
    let version: Option<i64> = db
        .read("SELECT version FROM own_factory_version")?
        .query_row([], |row| row.get(0))
        .optional()?;
    Ok(version.map_or(0, from_sql))
}

pub(super) fn raise_own_factory_version(
    tx: &Transaction<'_>,
    version: u64,
) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO own_factory_version (only, version) VALUES (1, ?1)
         ON CONFLICT (only) DO UPDATE SET version = MAX(version, excluded.version)",
    )?
    .execute([to_sql("version", version)?])?;
    Ok(())
}

fn touched_by<'a>(bodies: impl Iterator<Item = &'a FactoryBody>) -> Touched {
    let mut touched = Touched::RunEvents;
    for body in bodies {
        if body.place().is_some() || matches!(body, FactoryBody::DirectorAction(_)) {
            return Touched::Thread;
        }
        if !matches!(body, FactoryBody::RunEvent(_)) {
            touched = Touched::Fleet;
        }
    }
    touched
}

fn write_thread_entry_in_tx(
    tx: &Transaction<'_>,
    owner: MachineId,
    entry: impl FnOnce(Stamp) -> FactoryBody,
) -> Result<(Stamp, Applied), StoreError> {
    let place = Stamp {
        seq: own_thread_count(tx)?
            .max(highest_thread_count(tx)?)
            .saturating_add(1),
        by: owner,
    };
    let (_, applied) = write_own_in_tx(tx, owner, entry(place))?;
    tx.prepare_cached(
        "INSERT INTO own_thread_count (only, count) VALUES (1, ?1)
         ON CONFLICT (only) DO UPDATE SET count = excluded.count",
    )?
    .execute([to_sql("place", place.seq)?])?;
    Ok((place, applied))
}

fn own_thread_count(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let count: Option<i64> = tx
        .prepare_cached("SELECT count FROM own_thread_count")?
        .query_row([], |row| row.get(0))
        .optional()?;
    Ok(count.map_or(0, from_sql))
}

fn highest_thread_count(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let mut query = tx.prepare_cached("SELECT MAX(id) FROM factory_records WHERE kind = ?1")?;
    let mut highest = 0;
    for kind in [
        "director_event",
        "director_message",
        "director_reply",
        "director_summary",
        "director_saved",
    ] {
        let id: Option<String> = query.query_row([kind], |row| row.get(0))?;
        let count = id
            .as_deref()
            .and_then(|id| id.split('/').next())
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
        highest = highest.max(count);
    }
    Ok(highest)
}

#[derive(Default)]
struct Covered {
    read: bool,
    discard: bool,
}

impl Covered {
    fn names(&mut self, tx: &Transaction<'_>, record: &FactoryRecord) -> Result<bool, StoreError> {
        let (place, answers) = match &record.body {
            FactoryBody::DirectorAction(action)
                if outlives_its_summary(
                    tx,
                    action,
                    &record.owner.to_string(),
                    to_sql("version", record.version)?,
                )? =>
            {
                return Ok(false);
            }
            FactoryBody::DirectorEvent(event) => (&event.place, None),
            FactoryBody::DirectorMessage(message) => (&message.place, None),
            FactoryBody::DirectorReply(reply) => (&reply.place, Some(reply.message)),
            FactoryBody::DirectorAction(action) => (&action.reply, Some(action.message)),
            _ => return Ok(false),
        };
        self.read_unread(tx)?;
        if is_covered(tx, &place_key(place))? {
            return Ok(true);
        }
        answers.map_or(Ok(false), |message| is_covered(tx, &message.0.to_string()))
    }

    fn read_unread(&mut self, tx: &Transaction<'_>) -> Result<(), StoreError> {
        if std::mem::replace(&mut self.read, true) {
            return Ok(());
        }
        let unread = tx
            .prepare_cached(
                "SELECT id, version, record FROM factory_records AS held
                 WHERE kind = 'director_summary' AND NOT EXISTS (
                     SELECT 1 FROM director_covers_read
                     WHERE summary = held.id AND version = held.version)",
            )?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, version, json) in unread {
            if let Ok(FactoryBody::DirectorSummary(summary)) =
                decode_row("director_summary", &id, &json)
            {
                self.add(tx, &id, version, &summary)?;
            }
        }
        Ok(())
    }

    fn add(
        &mut self,
        tx: &Transaction<'_>,
        id: &str,
        version: i64,
        summary: &DirectorSummary,
    ) -> Result<(), StoreError> {
        for place in &summary.covers {
            let entry = place_key(place);
            cover(tx, &entry)?;
            let message: Option<String> = tx
                .prepare_cached(
                    "SELECT record FROM factory_records WHERE kind = 'director_message' AND id = ?1",
                )?
                .query_row([&entry], |row| row.get(0))
                .optional()?;
            if let Some(json) = message
                && let Ok(FactoryBody::DirectorMessage(message)) =
                    decode_row("director_message", &entry, &json)
            {
                cover(tx, &message.id.0.to_string())?;
            }
        }
        tx.prepare_cached(
            "INSERT INTO director_covers_read (summary, version) VALUES (?1, ?2)
             ON CONFLICT (summary) DO UPDATE SET version = excluded.version",
        )?
        .execute(params![id, version])?;
        self.discard = true;
        Ok(())
    }

    fn discard(self, tx: &Transaction<'_>) -> Result<(), StoreError> {
        if self.discard {
            discard_covered(tx)?;
        }
        Ok(())
    }
}

fn cover(tx: &Transaction<'_>, entry: &str) -> Result<(), StoreError> {
    tx.prepare_cached("INSERT INTO director_covered (entry) VALUES (?1) ON CONFLICT DO NOTHING")?
        .execute([entry])?;
    Ok(())
}

fn is_covered(tx: &Transaction<'_>, entry: &str) -> Result<bool, StoreError> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM director_covered WHERE entry = ?1")?
        .exists([entry])?)
}

type ActionRow = (String, i64, String);

fn action_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ActionRow> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn outlives_its_summary(
    tx: &Transaction<'_>,
    action: &DirectorAction,
    owner: &str,
    version: i64,
) -> Result<bool, StoreError> {
    let DirectorAct::Comment { repo, issue, .. } = &action.act else {
        return Ok(false);
    };
    Ok(!closed_by_the_director_after(tx, action, repo, *issue)?
        && !run_ended_by_a_close_after(tx, repo, *issue, owner, version)?)
}

fn closed_by_the_director_after(
    tx: &Transaction<'_>,
    comment: &DirectorAction,
    repo: &str,
    issue: IssueKey,
) -> Result<bool, StoreError> {
    let order = |action: &DirectorAction| (action.reply.seq, action.reply.by, action.index);
    let rows = tx
        .prepare_cached(DIRECTOR_ACTIONS_ON)?
        .query_map(
            params![repo.to_ascii_lowercase(), issue.to_string()],
            action_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().any(|(id, _, json)| {
        matches!(
            decode_row("director_action", id, json),
            Ok(FactoryBody::DirectorAction(action))
                if matches!(action.act, DirectorAct::Close { .. })
                    && action.state == DirectorActionState::Done
                    && order(&action) > order(comment)
        )
    }))
}

fn run_ended_by_a_close_after(
    tx: &Transaction<'_>,
    repo: &str,
    issue: IssueKey,
    owner: &str,
    version: i64,
) -> Result<bool, StoreError> {
    let Some((_, from, to)) = issue_key_range(repo, issue) else {
        return Ok(false);
    };
    Ok(tx.prepare_cached(RUN_ENDED_BY_A_CLOSE)?.exists(params![
        from,
        to,
        FINISHED,
        ISSUE_CLOSED,
        owner,
        version
    ])?)
}

fn emptied(body: FactoryBody) -> FactoryBody {
    match body {
        FactoryBody::DirectorEvent(event) => FactoryBody::DirectorEvent(DirectorEvent {
            place: event.place,
            at: String::new(),
            project: None,
            issue: None,
            run: None,
            event: DirectorEventKind::Unknown,
            text: String::new(),
            work: None,
        }),
        FactoryBody::DirectorMessage(message) => FactoryBody::DirectorMessage(DirectorMessage {
            at: String::new(),
            text: String::new(),
            ..message
        }),
        FactoryBody::DirectorReply(reply) => FactoryBody::DirectorReply(DirectorReply {
            at: String::new(),
            answer: DirectorAnswer::Unknown,
            work: None,
            actions: Vec::new(),
            left: 0,
            ..reply
        }),
        FactoryBody::DirectorAction(action) => FactoryBody::DirectorAction(DirectorAction {
            at: String::new(),
            act: DirectorAct::Unknown,
            before: None,
            releases: Vec::new(),
            state: DirectorActionState::Later,
            ..action
        }),
        other => other,
    }
}

fn is_emptied(body: &FactoryBody) -> bool {
    match body {
        FactoryBody::DirectorEvent(DirectorEvent { at, .. })
        | FactoryBody::DirectorMessage(DirectorMessage { at, .. })
        | FactoryBody::DirectorReply(DirectorReply { at, .. })
        | FactoryBody::DirectorAction(DirectorAction { at, .. }) => at.is_empty(),
        _ => false,
    }
}

fn discard_covered(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let mut rows = tx
        .prepare_cached(
            "SELECT kind, id, owner, version, record,
                    version = (SELECT MAX(version) FROM factory_records AS every
                               WHERE every.owner = held.owner)
             FROM factory_records AS held
             WHERE kind IN ('director_event', 'director_message', 'director_reply',
                            'director_action')
               AND (kind IN ('director_reply', 'director_action') OR EXISTS (
                   SELECT 1 FROM director_covered WHERE entry = held.id))",
        )?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.sort_by_key(|(kind, ..)| kind != "director_message");
    let mut held = Vec::new();
    for (kind, id, owner, version, json, newest) in rows {
        let Ok(body) = decode_row(&kind, &id, &json) else {
            continue;
        };
        let outlives = match &body {
            FactoryBody::DirectorAction(action) => {
                outlives_its_summary(tx, action, &owner, version)?
            }
            _ => false,
        };
        if !outlives {
            held.push((kind, id, owner, version, body, newest));
        }
    }
    for (kind, id, owner, version, body, newest) in held {
        match &body {
            FactoryBody::DirectorMessage(message) => cover(tx, &message.id.0.to_string())?,
            FactoryBody::DirectorReply(reply)
                if !is_covered(tx, &id)? && !is_covered(tx, &reply.message.0.to_string())? =>
            {
                continue;
            }
            FactoryBody::DirectorAction(action)
                if !is_covered(tx, &place_key(&action.reply))?
                    && !is_covered(tx, &action.message.0.to_string())? =>
            {
                continue;
            }
            _ => {}
        }
        if !newest && !matches!(body, FactoryBody::DirectorMessage(_)) {
            tx.prepare_cached("DELETE FROM factory_records WHERE kind = ?1 AND id = ?2")?
                .execute(params![kind, id])?;
        } else if !is_emptied(&body) {
            let record = FactoryRecord {
                owner: parse_machine(0, &owner)?,
                version: from_sql(version),
                body: emptied(body),
            };
            tx.prepare_cached(
                "UPDATE factory_records SET record = ?3 WHERE kind = ?1 AND id = ?2",
            )?
            .execute(params![kind, id, serde_json::to_string(&record)?])?;
        }
    }
    Ok(())
}

fn keep_refused(
    tx: &Transaction<'_>,
    record: &FactoryRecord,
    held: bool,
    covered: &mut Covered,
) -> Result<(), StoreError> {
    let owner = record.owner.to_string();
    let version = to_sql("version", record.version)?;
    let message = match &record.body {
        FactoryBody::DirectorMessage(message) => {
            cover(tx, &message.id.0.to_string())?;
            true
        }
        _ => false,
    };
    let newest: bool = tx
        .prepare_cached(
            "SELECT ?2 > COALESCE(MAX(version), 0) FROM factory_records WHERE owner = ?1",
        )?
        .query_row(params![owner, version], |row| row.get(0))?;
    if !(held || message || newest) {
        return Ok(());
    }
    let key = record.key();
    let kept = FactoryRecord {
        owner: record.owner,
        version: record.version,
        body: emptied(record.body.clone()),
    };
    tx.prepare_cached(UPSERT)?.execute(params![
        key.kind,
        key.id,
        owner,
        version,
        serde_json::to_string(&kept)?
    ])?;
    covered.discard = true;
    Ok(())
}

const UPSERT: &str = "INSERT INTO factory_records (kind, id, owner, version, record)
     VALUES (?1, ?2, ?3, ?4, ?5)
     ON CONFLICT (kind, id) DO UPDATE SET version = excluded.version, record = excluded.record";

fn apply_factory_in_tx(
    tx: &Transaction<'_>,
    record: &FactoryRecord,
    arrived_as: Option<&str>,
    owner: &str,
    covered: &mut Covered,
    buf: &mut Vec<u8>,
) -> Result<Applied, StoreError> {
    let version = to_sql("version", record.version)?;
    // A generation is read back from the stored JSON as a whole number SQLite holds (by
    // `highest_generation` and the order of `run_events`), so one it cannot hold is refused
    // here, as a version is. A host run's generation, which a new lease holder orders a run's
    // host runs by, is held to the same bound.
    match &record.body {
        FactoryBody::RunEvent(RunEvent { generation, .. })
        | FactoryBody::Status(FactoryStatus { generation, .. })
        | FactoryBody::HostRun(HostRun { generation, .. })
        | FactoryBody::HostSession(HostSession { generation, .. })
        | FactoryBody::Director(DirectorRecord { generation, .. })
        | FactoryBody::ResumeAsk(ResumeAsk { generation, .. })
        | FactoryBody::Queue(QueueRecord { generation, .. })
        | FactoryBody::RunAnswer(RunAnswerRecord { generation, .. }) => {
            to_sql("generation", *generation)?;
        }
        FactoryBody::DirectorEvent(DirectorEvent { place, .. })
        | FactoryBody::DirectorMessage(DirectorMessage { place, .. })
        | FactoryBody::DirectorReply(DirectorReply { place, .. })
        | FactoryBody::DirectorSummary(DirectorSummary { place, .. })
        | FactoryBody::DirectorSaved(DirectorSaved { summary: place, .. })
        | FactoryBody::DirectorAction(DirectorAction { reply: place, .. }) => {
            to_sql("place", place.seq)?;
        }
        FactoryBody::Held(_)
        | FactoryBody::Turn(_)
        | FactoryBody::ManualWorkspace(_)
        | FactoryBody::Account(_)
        | FactoryBody::ScheduleEvent(_)
        | FactoryBody::AwayPost(_)
        | FactoryBody::CouncilSettle(_) => {}
    }
    match &record.body {
        FactoryBody::HostSession(HostSession { owner, .. })
        | FactoryBody::ManualWorkspace(ManualWorkspace { owner, .. })
        | FactoryBody::Account(AccountRecord { owner, .. })
            if *owner != record.owner =>
        {
            return Ok(Applied::NotOwner);
        }
        body if body.place().is_some_and(|place| place.by != record.owner) => {
            return Ok(Applied::NotOwner);
        }
        _ => {}
    }
    let key = record.key();

    let held: Option<(String, i64)> = tx
        .prepare_cached("SELECT owner, version FROM factory_records WHERE kind = ?1 AND id = ?2")?
        .query_row(params![key.kind, key.id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    match &held {
        Some((held_owner, _)) if held_owner != owner => return Ok(Applied::NotOwner),
        Some((_, held_version)) if version <= *held_version => return Ok(Applied::Stale),
        _ => {}
    }
    if covered.names(tx, record)? {
        keep_refused(tx, record, held.is_some(), covered)?;
        return Ok(Applied::Stale);
    }
    let json = match arrived_as {
        Some(json) => json,
        None => {
            buf.clear();
            serde_json::to_writer(&mut *buf, record)?;
            std::str::from_utf8(buf).expect("serde_json emits valid utf-8")
        }
    };
    tx.prepare_cached(UPSERT)?
        .execute(params![key.kind, key.id, owner, version, json])?;
    if let FactoryBody::DirectorSummary(summary) = &record.body {
        covered.add(tx, &key.id, version, summary)?;
    }
    Ok(Applied::Stored)
}

#[cfg(test)]
mod run_read_tests {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent, RunId};
    use foundry_proto::ids::MachineId;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::{
        EVENTS_OF_WRITER, EVENTS_OF_WRITER_ABOVE, HAS_EVENT, HAS_EVENT_OF, HIGHEST_VERSION,
        WRITER_PROBE,
    };
    use crate::store::Store;

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn run(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(repo, issue, attempt).unwrap()
    }

    /// Stores the event `event` of `run` as `owner` left it at `version` and `generation`.
    fn put(
        store: &mut Store,
        owner: MachineId,
        version: u64,
        run: &RunId,
        generation: u64,
        event: &str,
        data: Value,
    ) {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: run.clone(),
                generation,
                ts: "2026-10-04T10:00:00.000Z".into(),
                ms: version,
                event: event.into(),
                data,
                cause: None,
            }),
        };
        store.apply_factory(&record, owner).unwrap();
    }

    /// A run event row of `run` that holds `record` as it is, as a newer build or a damaged
    /// file may leave one.
    fn put_raw(dir: &TempDir, run: &RunId, record: &str) {
        put_raw_by(dir, run, MachineId::random(), record);
    }

    /// [`put_raw`] as `owner`.
    fn put_raw_by(dir: &TempDir, run: &RunId, owner: MachineId, record: &str) {
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![format!("{run}/{owner}/1"), owner.to_string(), record],
        )
        .unwrap();
    }

    fn versions(events: &[(u64, RunEvent)]) -> Vec<u64> {
        events.iter().map(|(version, _)| *version).collect()
    }

    #[test]
    fn a_run_has_an_event_once_any_writer_stored_one_of_that_name() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let eight = run("rawphp/softfac", 8, 1);
        assert!(!store.run_has_event(&eight, "finished").unwrap());
        put(&mut store, a, 1, &eight, 1, "step_changed", json!({}));
        assert!(!store.run_has_event(&eight, "finished").unwrap());
        assert!(store.run_has_event(&eight, "step_changed").unwrap());
        // Another run whose id starts with this one's is not this run.
        let eighty = run("rawphp/softfac", 80, 1);
        put(&mut store, a, 2, &eighty, 1, "finished", json!({}));
        assert!(!store.run_has_event(&eight, "finished").unwrap());
        // A `finished` whose data this build cannot read is still a `finished`.
        put(
            &mut store,
            b,
            1,
            &eight,
            2,
            "finished",
            json!({"total_ms": "soon"}),
        );
        assert!(store.run_has_event(&eight, "finished").unwrap());
    }

    #[test]
    fn a_row_this_build_cannot_read_names_no_event_whether_or_not_it_is_json() {
        let (dir, mut store) = open();
        let eight = run("rawphp/softfac", 8, 1);
        put_raw(&dir, &eight, r#"{"kind":"run_event","later":true}"#);
        assert!(!store.run_has_event(&eight, "finished").unwrap());
        let nine = run("rawphp/softfac", 9, 1);
        put_raw(&dir, &nine, "not json");
        assert!(!store.run_has_event(&nine, "finished").unwrap());
        // A `finished` is found whether a row that is not JSON comes before it by key or after.
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(u128::MAX)),
        );
        for (issue, damaged, writer) in [(10, low, high), (11, high, low)] {
            let run = run("rawphp/softfac", issue, 1);
            put_raw_by(&dir, &run, damaged, "not json");
            put(&mut store, writer, issue, &run, 1, "finished", json!({}));
            assert!(store.run_has_event(&run, "finished").unwrap(), "{run}");
        }
    }

    #[test]
    fn a_run_has_an_event_of_a_thread_only_when_one_so_named_carries_that_thread_id() {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        let eight = run("rawphp/softfac", 8, 1);
        let launched = "session_launched";
        let read = Store::run_rows_read();
        assert!(!store.run_has_event_of(&eight, launched, "t1").unwrap());
        put(
            &mut store,
            a,
            1,
            &eight,
            1,
            launched,
            json!({"thread_id": "t2"}),
        );
        put(
            &mut store,
            a,
            2,
            &eight,
            1,
            "finished",
            json!({"thread_id": "t1"}),
        );
        assert!(!store.run_has_event_of(&eight, launched, "t1").unwrap());
        let eighty = run("rawphp/softfac", 80, 1);
        put(
            &mut store,
            a,
            3,
            &eighty,
            1,
            launched,
            json!({"thread_id": "t1"}),
        );
        assert!(!store.run_has_event_of(&eight, launched, "t1").unwrap());
        put(
            &mut store,
            a,
            4,
            &eight,
            1,
            launched,
            json!({"thread_id": "t1", "later": [1]}),
        );
        assert!(store.run_has_event_of(&eight, launched, "t1").unwrap());
        assert_eq!(Store::run_rows_read(), read);
    }

    #[test]
    fn a_row_another_build_wrote_is_read_by_its_json_and_one_that_is_not_json_is_an_error() {
        let (dir, mut store) = open();
        let eight = run("rawphp/softfac", 8, 1);
        let launched = "session_launched";
        put_raw(&dir, &eight, r#"{"kind":"run_event","later":true}"#);
        assert!(!store.run_has_event_of(&eight, launched, "t1").unwrap());
        let nine = run("rawphp/softfac", 9, 1);
        put_raw(&dir, &nine, "not json");
        assert!(store.run_has_event_of(&nine, launched, "t1").is_err());
        put(
            &mut store,
            MachineId::random(),
            1,
            &nine,
            1,
            launched,
            json!({"thread_id": "t1"}),
        );
        assert!(store.run_has_event_of(&nine, launched, "t1").unwrap());
    }

    #[test]
    fn a_writers_highest_version_is_its_highest_record_of_any_kind_or_run() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        assert_eq!(store.highest_factory_version(a).unwrap(), None);
        put(
            &mut store,
            a,
            3,
            &run("rawphp/softfac", 8, 1),
            1,
            "step_changed",
            json!({}),
        );
        put(
            &mut store,
            a,
            70,
            &run("rawphp/other", 1, 1),
            1,
            "step_changed",
            json!({}),
        );
        put(
            &mut store,
            b,
            900,
            &run("rawphp/softfac", 8, 1),
            1,
            "step_changed",
            json!({}),
        );
        assert_eq!(store.highest_factory_version(a).unwrap(), Some(70));
        assert_eq!(store.highest_factory_version(b).unwrap(), Some(900));
    }

    #[test]
    fn the_writers_of_a_run_are_read_from_its_keys_once_each_in_order() {
        let (dir, mut store) = open();
        let (a, b, c) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        let eight = run("rawphp/softfac", 8, 1);
        assert_eq!(store.run_writers(&eight).unwrap(), []);
        for version in 1..=3 {
            put(&mut store, a, version, &eight, 1, "step_changed", json!({}));
            put(&mut store, b, version, &eight, 2, "step_changed", json!({}));
        }
        put(
            &mut store,
            c,
            1,
            &run("rawphp/softfac", 80, 1),
            1,
            "step_changed",
            json!({}),
        );
        // A row whose record cannot be read still names its writer by its key.
        put_raw(&dir, &eight, "not json");
        let writers = store.run_writers(&eight).unwrap();
        assert_eq!(writers.len(), 3);
        assert!(writers.contains(&a) && writers.contains(&b));
        assert!(!writers.contains(&c));
        let texts: Vec<String> = writers.iter().map(ToString::to_string).collect();
        let mut sorted = texts.clone();
        sorted.sort();
        assert_eq!(texts, sorted);
    }

    #[test]
    fn a_writers_events_of_a_run_are_read_by_version_from_the_start_or_above_one() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let eight = run("rawphp/softfac", 8, 1);
        let eighty = run("rawphp/softfac", 80, 1);
        for version in [3, 1, 12, 2] {
            put(&mut store, a, version, &eight, 1, "step_changed", json!({}));
        }
        put(&mut store, a, 4, &eighty, 1, "step_changed", json!({}));
        put(&mut store, b, 5, &eight, 2, "step_changed", json!({}));
        let all = store.run_events_by(&eight, a, None).unwrap();
        assert_eq!(versions(&all), [1, 2, 3, 12]);
        assert!(all.iter().all(|(_, event)| event.run == eight));
        assert_eq!(
            versions(&store.run_events_by(&eight, a, Some(2)).unwrap()),
            [3, 12]
        );
        assert_eq!(
            versions(&store.run_events_by(&eight, a, Some(12)).unwrap()),
            Vec::<u64>::new()
        );
        assert_eq!(
            versions(&store.run_events_by(&eight, b, None).unwrap()),
            [5]
        );
        // A version 0 is read from the start, and not above 0.
        put(&mut store, b, 0, &eight, 2, "step_changed", json!({}));
        assert_eq!(
            versions(&store.run_events_by(&eight, b, None).unwrap()),
            [0, 5]
        );
        assert_eq!(
            versions(&store.run_events_by(&eight, b, Some(0)).unwrap()),
            [5]
        );
    }

    #[test]
    fn a_writers_row_this_build_cannot_read_is_an_error_never_skipped() {
        let (dir, store) = open();
        let eight = run("rawphp/softfac", 8, 1);
        put_raw(&dir, &eight, r#"{"kind":"run_event","later":true}"#);
        let writer = store.run_writers(&eight).unwrap()[0];
        assert!(store.run_events_by(&eight, writer, None).is_err());
    }

    #[test]
    fn a_writer_whose_key_spells_its_id_otherwise_than_this_build_writes_it_is_an_error() {
        let a = MachineId::random();
        let eight = run("rawphp/softfac", 8, 1);
        let finished = serde_json::to_string(&FactoryRecord {
            owner: a,
            version: 1,
            body: FactoryBody::RunEvent(RunEvent {
                run: eight.clone(),
                generation: 1,
                ts: "2026-10-04T10:00:00.000Z".into(),
                ms: 1,
                event: "finished".into(),
                data: json!({}),
                cause: None,
            }),
        })
        .unwrap();
        // Each spelling parses as a's id, but a's reads look its rows up under the spelling
        // this build writes, so taken as a, this row would never be read.
        for spelt in [
            a.to_string().to_uppercase(),
            format!("{{{a}}}"),
            a.0.simple().to_string(),
        ] {
            let (dir, store) = open();
            let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
            conn.execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', ?1, ?2, 1, ?3)",
                rusqlite::params![format!("{eight}/{spelt}/1"), a.to_string(), finished],
            )
            .unwrap();
            assert!(store.run_has_event(&eight, "finished").unwrap(), "{spelt}");
            assert!(store.run_writers(&eight).is_err(), "{spelt}");
        }
    }

    /// What SQLite says it does for `sql`, one line per step.
    fn plan(store: &Store, sql: &str) -> Vec<String> {
        let mut query = store
            .db
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let unbound = vec![rusqlite::types::Null; query.parameter_count()];
        let rows = query
            .query_map(rusqlite::params_from_iter(unbound), |row| {
                row.get::<_, String>(3)
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn the_reads_of_a_runs_rows_seek_an_index_and_never_scan_the_table() {
        let (_dir, store) = open();
        for sql in [
            WRITER_PROBE,
            EVENTS_OF_WRITER,
            EVENTS_OF_WRITER_ABOVE,
            HAS_EVENT,
            HAS_EVENT_OF,
            HIGHEST_VERSION,
        ] {
            let steps = plan(&store, sql);
            assert!(
                steps
                    .iter()
                    .any(|step| step.starts_with("SEARCH factory_records USING")),
                "{sql}: {steps:?}"
            );
            assert!(
                !steps
                    .iter()
                    .any(|step| step.starts_with("SCAN factory_records")),
                "{sql}: {steps:?}"
            );
        }
        // Above a version, only the writer's records stored since are visited, whatever the
        // run's history holds.
        let steps = plan(&store, EVENTS_OF_WRITER_ABOVE);
        assert!(
            steps
                .iter()
                .any(|step| step.contains("factory_records_by_owner (owner=? AND version>?)")),
            "{steps:?}"
        );
    }

    mod newer_kinds {
        use foundry_proto::factory::RunAnswerRecord;

        use super::super::OF_KINDS_SINCE;
        use super::*;

        fn answer(owner: MachineId, version: u64, number: u64) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::RunAnswer(RunAnswerRecord {
                    run: RunId::new("acme/app", number, 1).unwrap(),
                    generation: 1,
                    answers: Vec::new(),
                    logins: Vec::new(),
                    posted: None,
                    resumed: false,
                    failed: None,
                }),
            }
        }

        #[test]
        fn a_read_of_some_kinds_gives_one_owners_records_of_them_above_and_up_to_a_version() {
            let (_dir, mut store) = open();
            let (owner, other) = (MachineId::random(), MachineId::random());
            let run = run("acme/app", 7, 1);
            for version in [1, 3, 5] {
                put(&mut store, owner, version, &run, 1, "launched", json!({}));
            }
            for version in [2, 4, 6, 8] {
                store
                    .apply_factory(&answer(owner, version, version), owner)
                    .unwrap();
            }
            store.apply_factory(&answer(other, 3, 30), other).unwrap();
            let read = |kinds: &[&str], above, upto, limit| -> Vec<u64> {
                let records = store
                    .factory_of_kinds_since(owner, kinds, above, upto, limit)
                    .unwrap();
                assert!(records.iter().all(|record| record.owner == owner));
                records.iter().map(|record| record.version).collect()
            };

            assert_eq!(read(&["run_answer"], 0, 8, 10), [2, 4, 6, 8]);
            assert_eq!(read(&["run_answer"], 2, 6, 10), [4, 6]);
            assert_eq!(read(&["run_answer"], 0, 8, 2), [2, 4]);
            assert_eq!(read(&["run_answer", "run_event"], 1, 4, 10), [2, 3, 4]);
            assert_eq!(read(&["queue"], 0, 8, 10), [0; 0]);
            assert_eq!(read(&[], 0, 8, 10), [0; 0]);
        }

        #[test]
        fn a_read_of_some_kinds_seeks_the_kinds_and_not_the_owners_whole_history() {
            let (_dir, store) = open();
            let steps = plan(&store, OF_KINDS_SINCE);
            assert!(
                steps.iter().any(|step| step.starts_with(
                    "SEARCH factory_records USING INDEX sqlite_autoindex_factory_records_1 (kind=?"
                )),
                "{steps:?}"
            );
        }
    }

    mod away_posts {
        use super::super::{AWAY_DIGESTS, AWAY_POSTS_FOR, NEWEST_AWAY_POST};
        use super::*;

        #[test]
        fn a_read_of_the_tries_seeks_an_index_of_the_tries_alone() {
            let (_dir, store) = open();
            for (sql, index) in [
                (AWAY_POSTS_FOR, "factory_records_away_by_post"),
                (AWAY_DIGESTS, "factory_records_away_by_post"),
                (NEWEST_AWAY_POST, "factory_records_away_by_owner"),
            ] {
                let steps = plan(&store, sql);
                let reads: Vec<_> = steps
                    .iter()
                    .filter(|step| step.contains("factory_records"))
                    .collect();
                assert!(!reads.is_empty(), "{sql}: {steps:?}");
                for read in reads {
                    let read = read.replace("USING COVERING INDEX", "USING INDEX");
                    let seek = format!("SEARCH factory_records USING INDEX {index} (");
                    assert!(read.starts_with(&seek), "{sql}: {steps:?}");
                }
            }
        }
    }

    #[test]
    fn a_read_above_a_version_keeps_to_the_writers_index_where_the_planner_would_not() {
        // Statistics under which one writer holds every row and a run's key range looks
        // narrow: left to itself, SQLite would then read the run's rows by key, its whole
        // history below the version included.
        let (_dir, store) = open();
        store
            .db
            .conn()
            .execute_batch(
                "ANALYZE;
                 DELETE FROM sqlite_stat1;
                 INSERT INTO sqlite_stat1 (tbl, idx, stat) VALUES
                     ('factory_records', 'factory_records_by_owner', '1000000 1000000 1'),
                     ('factory_records', 'sqlite_autoindex_factory_records_1', '1000000 250000 1');
                 ANALYZE sqlite_schema;",
            )
            .unwrap();
        let unhinted = EVENTS_OF_WRITER_ABOVE.replace("INDEXED BY factory_records_by_owner", "");
        let steps = plan(&store, &unhinted);
        assert!(
            !steps
                .iter()
                .any(|step| step.contains("factory_records_by_owner")),
            "the statistics must turn the planner away from the writer's index: {steps:?}"
        );
        let steps = plan(&store, EVENTS_OF_WRITER_ABOVE);
        assert!(
            steps
                .iter()
                .any(|step| step.contains("factory_records_by_owner (owner=? AND version>?)")),
            "{steps:?}"
        );
    }

    #[test]
    fn the_reads_of_a_runs_rows_count_the_rows_they_hand_back() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let eight = run("rawphp/softfac", 8, 1);
        for version in 1..=3 {
            put(&mut store, a, version, &eight, 1, "gate_command", json!({}));
        }
        put(&mut store, b, 1, &eight, 2, "finished", json!({}));
        let read = Store::run_rows_read;
        let before = read();
        store.run_events(&eight).unwrap();
        assert_eq!(read() - before, 4);
        let before = read();
        store.run_writers(&eight).unwrap();
        assert_eq!(read() - before, 2);
        let before = read();
        store.run_events_by(&eight, a, Some(1)).unwrap();
        assert_eq!(read() - before, 2);
        let before = read();
        store.runs_of("rawphp/softfac").unwrap();
        assert_eq!(read() - before, 1);
        // A yes or no hands back no row of the run.
        let before = read();
        store.run_has_event(&eight, "finished").unwrap();
        assert_eq!(read() - before, 0);
    }

    mod run_event_generations {
        use foundry_proto::ids::MachineId;
        use serde_json::json;

        use super::{open, put, put_raw_by, run};
        use crate::store::Store;

        fn generations(
            store: &Store,
            repo: &str,
            writer: MachineId,
            above: u64,
        ) -> Vec<(u64, u64)> {
            store
                .run_event_generations_by(repo, writer, above)
                .unwrap()
                .into_iter()
                .map(|(version, generation)| (version, generation.unwrap()))
                .collect()
        }

        #[test]
        fn a_writers_run_events_of_the_repo_above_a_version_give_their_generations_lowest_version_first()
         {
            let (_dir, mut store) = open();
            let (a, b) = (MachineId::random(), MachineId::random());
            let eight = run("rawphp/softfac", 8, 1);
            let nine = run("rawphp/softfac", 9, 1);
            put(&mut store, a, 1, &eight, 4, "gate_command", json!({}));
            put(&mut store, a, 2, &nine, 6, "gate_command", json!({}));
            put(&mut store, a, 3, &eight, 5, "finished", json!({}));
            put(&mut store, b, 1, &nine, 9, "finished", json!({}));
            put(
                &mut store,
                a,
                4,
                &run("rawphp/other", 8, 1),
                8,
                "finished",
                json!({}),
            );
            assert_eq!(
                generations(&store, "rawphp/softfac", a, 0),
                vec![(1, 4), (2, 6), (3, 5)]
            );
            assert_eq!(
                generations(&store, "RawPHP/SoftFac", a, 1),
                vec![(2, 6), (3, 5)]
            );
            assert_eq!(
                generations(&store, "rawphp/softfac", a, 3),
                Vec::<(u64, u64)>::new()
            );
            assert_eq!(generations(&store, "rawphp/softfac", b, 0), vec![(1, 9)]);
            assert_eq!(
                generations(&store, "rawphp/softfac", a, u64::MAX),
                Vec::<(u64, u64)>::new()
            );
        }

        #[test]
        fn a_row_of_another_repo_inside_the_key_range_is_left_out_before_its_record_is_parsed() {
            let (dir, mut store) = open();
            let a = MachineId::random();
            put(
                &mut store,
                a,
                1,
                &run("rawphp/softfac", 8, 1),
                4,
                "finished",
                json!({}),
            );
            put(
                &mut store,
                a,
                2,
                &run("rawphp/softfac__x", 8, 1),
                20,
                "finished",
                json!({}),
            );
            put_raw_by(&dir, &run("rawphp/softfac__x", 9, 1), a, "not json");
            let read = Store::run_rows_read();
            assert_eq!(generations(&store, "rawphp/softfac", a, 0), vec![(1, 4)]);
            assert_eq!(Store::run_rows_read() - read, 1);
            let own = store
                .run_event_generations_by("rawphp/softfac__x", a, 0)
                .unwrap();
            assert_eq!(own.len(), 2);
            assert_eq!(own.iter().filter(|(_, row)| row.is_err()).count(), 1);
        }

        #[test]
        fn a_row_that_cannot_be_read_is_an_error_for_that_row_and_the_others_are_still_given() {
            let (dir, mut store) = open();
            let a = MachineId::random();
            put(
                &mut store,
                a,
                2,
                &run("rawphp/softfac", 8, 1),
                4,
                "finished",
                json!({}),
            );
            put_raw_by(
                &dir,
                &run("rawphp/softfac", 9, 1),
                a,
                r#"{"kind":"run_event","later":true}"#,
            );
            rusqlite::Connection::open(dir.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, 3, ?3)",
                    rusqlite::params![
                        format!("rawphp__softfac__x/{a}/3"),
                        a.to_string(),
                        r#"{"kind":"run_event"}"#
                    ],
                )
                .unwrap();
            let read = Store::run_rows_read();
            let rows = store
                .run_event_generations_by("rawphp/softfac", a, 0)
                .unwrap();
            assert_eq!(Store::run_rows_read() - read, 3);
            assert_eq!(rows.len(), 3);
            assert_eq!(
                rows.iter().map(|(version, _)| *version).collect::<Vec<_>>(),
                vec![1, 2, 3]
            );
            assert!(rows[0].1.is_err());
            assert_eq!(rows[1].1.as_ref().unwrap(), &4);
            assert!(rows[2].1.is_err());
        }

        #[test]
        fn a_repo_that_is_not_legal_gives_no_rows() {
            let (_dir, mut store) = open();
            let a = MachineId::random();
            put(
                &mut store,
                a,
                1,
                &run("rawphp/softfac", 8, 1),
                4,
                "finished",
                json!({}),
            );
            assert!(
                store
                    .run_event_generations_by("not a repo", a, 0)
                    .unwrap()
                    .is_empty()
            );
            assert!(store.run_event_generations_by("", a, 0).unwrap().is_empty());
        }
    }

    mod each_run_on_its_own_host {
        use std::collections::BTreeMap;

        use foundry_proto::ids::MachineId;
        use serde_json::json;

        use super::{open, put, run};

        #[test]
        fn a_runs_first_event_of_a_name_is_its_lowest_generation_then_version_and_other_repos_are_left_out()
         {
            let (_dir, mut store) = open();
            let (a, b) = (MachineId::random(), MachineId::random());
            let eight = run("rawphp/softfac", 8, 1);
            let nine = run("rawphp/softfac", 9, 1);
            let beside = run("rawphp/softfac-x", 8, 1);
            put(
                &mut store,
                b,
                1,
                &eight,
                2,
                "claimed",
                json!({"machine": "fleet"}),
            );
            put(
                &mut store,
                a,
                5,
                &eight,
                1,
                "claimed",
                json!({"machine": "vims"}),
            );
            put(
                &mut store,
                a,
                6,
                &eight,
                1,
                "claimed",
                json!({"machine": "later"}),
            );
            put(&mut store, a, 7, &nine, 1, "claimed", json!({"machine": 3}));
            put(
                &mut store,
                a,
                8,
                &beside,
                1,
                "claimed",
                json!({"machine": "vims"}),
            );
            let first = store
                .first_event_text("rawphp/softfac", "claimed", "machine")
                .unwrap();
            assert_eq!(
                first,
                BTreeMap::from([(eight, Some("vims".to_owned())), (nine, None)])
            );
        }
    }

    mod digest {
        use std::collections::BTreeSet;

        use foundry_proto::away::{ScheduleEvent, TrailEvent};
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::units::EpochMs;
        use rusqlite::params;

        use super::*;
        use crate::store::StoreError;
        use crate::store::factory::ChangedSlots;

        const NAMED: [&str; 2] = ["stuck", "finished"];

        fn put_trail(store: &mut Store, version: u64, schedule: ScheduleId, slot: u64, at: u64) {
            let me = MachineId::random();
            let record = FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot: EpochMs(slot),
                    at: EpochMs(at),
                    event: TrailEvent::Archived,
                }),
            };
            store.apply_factory(&record, me).unwrap();
        }

        fn put_raw_trail(dir: &TempDir, id: &str, record: &str) {
            let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
            conn.execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('schedule_event', ?1, 'someone', 1, ?2)",
                params![id, record],
            )
            .unwrap();
        }

        #[test]
        fn only_a_slot_with_an_event_after_from_has_changed() {
            let (_dir, mut store) = open();
            let nightly = ScheduleId::random();
            put_trail(&mut store, 1, nightly, 7, 100);
            put_trail(&mut store, 2, nightly, 7, 101);
            put_trail(&mut store, 3, nightly, 7, 102);
            put_trail(&mut store, 4, nightly, 8, 100);
            let changed = store.slots_changed("", EpochMs(100), 9).unwrap();
            assert_eq!(changed.slots, [(nightly, EpochMs(7))]);
            assert_eq!(changed.next, None);
            for from in [102, u64::MAX] {
                let held = store.slots_changed("", EpochMs(from), 9).unwrap();
                assert_eq!(held, ChangedSlots::default(), "{from}");
            }
        }

        #[test]
        fn a_trail_row_that_cannot_be_read_counts_its_slot_as_changed() {
            for record in ["not json", "{}", r#"{"kind":"schedule_event","body":{}}"#] {
                let (dir, mut store) = open();
                let nightly = ScheduleId::random();
                put_trail(&mut store, 1, nightly, 8, 100);
                put_raw_trail(&dir, &format!("{nightly}/7/someone/1"), record);
                let changed = store.slots_changed("", EpochMs(100), 9).unwrap().slots;
                assert_eq!(changed, [(nightly, EpochMs(7))], "{record}");
            }
        }

        #[test]
        fn a_trail_row_whose_key_names_no_slot_is_left_out() {
            let (dir, mut store) = open();
            let nightly = ScheduleId::random();
            put_trail(&mut store, 1, nightly, 7, 101);
            put_raw_trail(&dir, "nightly/7/someone/1", "{}");
            put_raw_trail(&dir, &format!("{nightly}/soon/someone/1"), "{}");
            let changed = store.slots_changed("", EpochMs(100), 9).unwrap().slots;
            assert_eq!(changed, [(nightly, EpochMs(7))]);
        }

        #[test]
        fn a_schedules_slots_are_named_once_from_the_keys_whatever_the_rows_hold() {
            let (_dir, mut store) = open();
            let (mine, other) = (ScheduleId::random(), ScheduleId::random());
            for (version, schedule, slot) in
                [(1, mine, 9), (2, mine, 10), (3, mine, 9), (4, other, 7)]
            {
                put_trail(&mut store, version, schedule, slot, 1);
            }
            let damage = "UPDATE factory_records SET record = '{}', owner = 'nobody'";
            store.db.conn().execute(damage, []).unwrap();
            let held = store.slots_of(mine).unwrap();
            assert_eq!(held, BTreeSet::from([EpochMs(9), EpochMs(10)]));
            assert_eq!(
                store.slots_of(ScheduleId::random()).unwrap(),
                BTreeSet::new()
            );
        }

        #[test]
        fn a_trail_is_read_a_page_at_a_time_and_every_changed_slot_is_found() {
            let (_dir, mut store) = open();
            let schedules = [ScheduleId::random(), ScheduleId::random()];
            let mut expected = BTreeSet::new();
            for (n, slot) in (1..=5).chain(1..=2).enumerate() {
                let schedule = schedules[n % 2];
                put_trail(&mut store, 1, schedule, slot, 101);
                put_trail(&mut store, 2, schedule, slot, 99);
                expected.insert((schedule, EpochMs(slot)));
            }
            for page in [1, 2, 3, 14, 15] {
                let mut found = BTreeSet::new();
                let mut after = String::new();
                let mut pages = 1;
                loop {
                    let changed = store.slots_changed(&after, EpochMs(100), page).unwrap();
                    assert!(changed.slots.len() <= page as usize);
                    found.extend(changed.slots);
                    let Some(next) = changed.next else { break };
                    assert!(next > after);
                    after = next;
                    pages += 1;
                }
                assert_eq!(found, expected, "{page}");
                assert_eq!(pages, 14 / page + 1, "{page}");
            }
        }

        fn put_at(store: &mut Store, version: u64, generation: u64, ms: u64, event: &str) {
            let me = MachineId::random();
            let body = RunEvent {
                run: run("rawphp/softfac", 8, 1),
                generation,
                ms,
                event: event.into(),
                ts: String::new(),
                data: json!({}),
                cause: None,
            };
            let record = FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::RunEvent(body),
            };
            store.apply_factory(&record, me).unwrap();
        }

        #[test]
        fn a_run_is_read_whole_in_the_order_of_its_generations() {
            let (_dir, mut store) = open();
            let eight = run("rawphp/softfac", 8, 1);
            put_at(&mut store, 1, 2, 100, "stuck");
            put_at(&mut store, 2, 1, 900, "gate_started");
            let held = store.run_events_unquoted(&eight).unwrap();
            assert_eq!(held, store.run_events(&eight).unwrap());
            assert_eq!(held[0].event, "gate_started");
            assert_eq!(held.len(), 2);
            let other = run("rawphp/softfac", 8, 11);
            assert_eq!(store.run_events_unquoted(&other).unwrap(), []);
        }

        #[test]
        fn a_row_that_cannot_be_read_is_a_json_error_that_never_quotes_it() {
            for record in [
                "{}",
                "not json hunter2",
                r#"{"kind":"run_event","body":{"event":"stuck","ms":"hunter2"}}"#,
                r#"{"kind":"run_event","owner":"hunter2"}"#,
            ] {
                let (dir, store) = open();
                let eight = run("rawphp/softfac", 8, 1);
                put_raw(&dir, &eight, record);
                let held = store.run_events_unquoted(&eight);
                let Err(StoreError::Json(error)) = held else {
                    panic!("{record}: {held:?}");
                };
                let said = StoreError::Json(error).to_string();
                assert!(!said.contains("hunter2"), "{said}");
            }
        }

        #[test]
        fn a_row_of_another_kind_is_a_json_error() {
            let (dir, mut store) = open();
            let me = MachineId::random();
            let record = FactoryRecord {
                owner: me,
                version: 1,
                body: FactoryBody::ScheduleEvent(foundry_proto::away::ScheduleEvent {
                    schedule: foundry_proto::ids::ScheduleId::random(),
                    slot: EpochMs(1),
                    at: EpochMs(1),
                    event: foundry_proto::away::TrailEvent::Archived,
                }),
            };
            store.apply_factory(&record, me).unwrap();
            put_at(&mut store, 1, 1, 9, "stuck");
            let eight = run("rawphp/softfac", 8, 1);
            put_raw(&dir, &eight, &serde_json::to_string(&record).unwrap());
            let held = store.run_events_unquoted(&eight);
            assert!(matches!(held, Err(StoreError::Json(_))), "{held:?}");
        }

        mod changed_runs {
            use super::*;

            fn put_of(store: &mut Store, of: &RunId, version: u64, ms: u64, event: &str) {
                let me = MachineId::random();
                let body = RunEvent {
                    run: of.clone(),
                    generation: 1,
                    ms,
                    event: event.into(),
                    ts: String::new(),
                    data: json!({}),
                    cause: None,
                };
                let record = FactoryRecord {
                    owner: me,
                    version,
                    body: FactoryBody::RunEvent(body),
                };
                store.apply_factory(&record, me).unwrap();
            }

            fn changed(store: &Store, from: u64) -> Vec<RunId> {
                let held = store.runs_changed(&NAMED, EpochMs(from)).unwrap();
                held.into_iter().collect()
            }

            #[test]
            fn a_run_is_named_once_and_only_for_a_named_event_after_from() {
                let (_dir, mut store) = open();
                let eight = run("rawphp/softfac", 8, 1);
                let nine = run("o/other", 9, 2);
                let quiet = run("rawphp/softfac", 10, 1);
                put_of(&mut store, &eight, 1, 100, "stuck");
                put_of(&mut store, &eight, 2, 101, "stuck");
                put_of(&mut store, &eight, 3, 102, "finished");
                put_of(&mut store, &nine, 4, 101, "finished");
                put_of(&mut store, &quiet, 5, 100, "stuck");
                put_of(&mut store, &quiet, 6, 900, "gate_started");
                assert_eq!(changed(&store, 100), [nine.clone(), eight.clone()]);
                assert_eq!(changed(&store, 101), std::slice::from_ref(&eight));
                assert_eq!(changed(&store, 0), [nine, eight, quiet]);
                let read = Store::run_rows_read();
                for from in [102, i64::MAX as u64, u64::MAX] {
                    assert_eq!(changed(&store, from), [], "{from}");
                }
                assert_eq!(Store::run_rows_read(), read);
                assert_eq!(store.runs_changed(&[], EpochMs(0)).unwrap().len(), 0);
            }

            #[test]
            fn a_time_past_the_integers_of_the_database_is_still_after_from() {
                let (_dir, mut store) = open();
                let eight = run("rawphp/softfac", 8, 1);
                put_of(&mut store, &eight, 1, u64::MAX, "stuck");
                assert_eq!(changed(&store, 100), [eight]);
            }

            #[test]
            fn a_row_that_cannot_be_read_counts_its_run_as_changed_whatever_from_is() {
                for record in [
                    "not json",
                    "",
                    "3",
                    "{}",
                    r#"{"body":{"event":"stuck"}}"#,
                    r#"{"body":{"event":"stuck","ms":null}}"#,
                    r#"{"body":{"event":"stuck","ms":"900"}}"#,
                    r#"{"body":{"event":"finished","ms":-1}}"#,
                    r#"{"body":{"event":"finished","ms":1.5}}"#,
                    r#"{"body":{"event":"finished","ms":true}}"#,
                    r#"{"body":{"event":"finished","ms":[900]}}"#,
                ] {
                    let (dir, mut store) = open();
                    let nine = run("rawphp/softfac", 9, 1);
                    put_of(&mut store, &nine, 1, 100, "stuck");
                    let eight = run("rawphp/softfac", 8, 1);
                    put_raw(&dir, &eight, record);
                    for from in [100, u64::MAX] {
                        assert_eq!(
                            changed(&store, from),
                            std::slice::from_ref(&eight),
                            "{record} {from}"
                        );
                    }
                }
            }

            #[test]
            fn a_row_whose_key_names_no_run_is_left_out() {
                let (_dir, mut store) = open();
                let eight = run("rawphp/softfac", 8, 1);
                put_of(&mut store, &eight, 1, 101, "stuck");
                let (kept, spoiled) = (eight.to_string(), "UPDATE factory_records SET id = ?1");
                store.db.conn().execute(spoiled, ["nowhere/1"]).unwrap();
                assert_eq!(changed(&store, 100), []);
                store
                    .db
                    .conn()
                    .execute(spoiled, [format!("{kept}/m/1")])
                    .unwrap();
                assert_eq!(changed(&store, 100), [eight]);
            }

            #[test]
            fn the_index_is_built_over_rows_that_are_not_json() {
                let (dir, mut store) = open();
                let (seven, eight) = (run("rawphp/softfac", 7, 1), run("rawphp/softfac", 8, 1));
                let index = "factory_records_run_event_time";
                let drop = format!("DROP INDEX {index}");
                store.db.conn().execute(&drop, []).unwrap();
                put_raw(&dir, &eight, "not json");
                put_of(&mut store, &seven, 1, 101, "stuck");
                let steps = crate::store::MIGRATIONS.iter();
                let mut adding = steps.filter(|step| step.contains(index));
                let step = adding.next().unwrap();
                assert!(adding.next().is_none() && !step.contains("UNIQUE"));
                store.db.conn().execute_batch(step).unwrap();
                assert_eq!(changed(&store, 100), [seven, eight]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent, RunId};
    use foundry_proto::ids::MachineId;
    use rusqlite::params;
    use tempfile::TempDir;

    use crate::store::{Applied, Store};
    use crate::test_log::Logged;

    /// An owner this build cannot read, as a newer build's id format or a corrupt file leaves.
    /// It sorts after every machine id, so the owners read before it.
    const UNREADABLE: &str = "owner-from-a-newer-build";

    /// Another, that sorts before every machine id, so the owners read after it.
    const UNREADABLE_FIRST: &str = "-owner-of-a-corrupt-file";

    /// The whole warning line, so a field added to it fails the test.
    const WARNING: &str = "foundryd::store::factory: a factory row whose owner this build cannot read \
                           is left out of the factory versions held";

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn store_event(store: &mut Store, owner: MachineId, version: u64, event: &str) {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: RunId::new("original-solutions/foundry", 192, 1).unwrap(),
                generation: 1,
                ts: "2026-11-24T05:16:30.000Z".into(),
                ms: 1_795_497_390_000,
                event: event.into(),
                data: serde_json::json!({ "step": event }),
                cause: None,
            }),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }

    /// Makes every factory row of `owner` one whose owner reads as `unreadable`.
    fn spoil_owner(store: &Store, owner: MachineId, unreadable: &str) {
        let changed = store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET owner = ?1 WHERE owner = ?2",
                params![unreadable, owner.to_string()],
            )
            .unwrap();
        assert!(changed > 0);
    }

    /// Makes the owner cell of `owner`'s row of `version` hold `cell`, an SQL expression in
    /// which `?1` is the owner as this build writes it, and gives the cell's SQL type.
    fn respell(store: &Store, owner: MachineId, version: u64, cell: &str) -> String {
        let changed = store
            .db
            .conn()
            .execute(
                &format!(
                    "UPDATE factory_records SET owner = {cell} WHERE owner = ?1 AND version = ?2"
                ),
                params![owner.to_string(), i64::try_from(version).unwrap()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        store
            .db
            .conn()
            .query_row(
                "SELECT typeof(owner) FROM factory_records WHERE version = ?1",
                params![i64::try_from(version).unwrap()],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn factory_versions_leaves_out_an_owner_stored_as_a_blob_or_as_text_that_is_not_utf_8() {
        let (_dir, mut store) = open();
        let (a, blob, not_utf_8) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        store_event(&mut store, a, 1, "a-1");
        store_event(&mut store, blob, 2, "blob-2");
        store_event(&mut store, not_utf_8, 3, "not-utf-8-3");
        assert_eq!(respell(&store, blob, 2, "x'00ff'"), "blob");
        assert_eq!(respell(&store, not_utf_8, 3, "CAST(x'ff' AS TEXT)"), "text");

        let logged = Logged::default();
        let _capture = logged.capture();
        assert_eq!(
            store.factory_versions().unwrap(),
            [(a, 1)].into(),
            "the readable owner's version, and no error"
        );
        assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
    }

    #[test]
    fn a_row_whose_owner_is_spelt_otherwise_than_this_build_writes_it_never_lowers_its_version() {
        let (_dir, mut store) = open();
        let a = MachineId::random();
        for version in 1..=3 {
            store_event(&mut store, a, version, &format!("a-{version}"));
        }
        // Two of a's rows, below its highest, with its id spelt as this build never writes it.
        // Both sort after a's own spelling, so a read that took either as a's would lower it.
        assert_eq!(respell(&store, a, 1, "CAST(?1 AS BLOB)"), "blob");
        assert_eq!(respell(&store, a, 2, "'{' || ?1 || '}'"), "text");

        let logged = Logged::default();
        let _capture = logged.capture();
        assert_eq!(store.factory_versions().unwrap(), [(a, 3)].into());
        assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
    }

    #[test]
    fn each_owner_that_cannot_be_read_is_warned_of_once_and_one_found_later_then() {
        let (_dir, mut store) = open();
        let (a, first, last, later) = (
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
            MachineId::random(),
        );
        store_event(&mut store, a, 1, "a-1");
        store_event(&mut store, first, 2, "first-2");
        store_event(&mut store, last, 3, "last-3");
        spoil_owner(&store, first, UNREADABLE_FIRST);
        spoil_owner(&store, last, UNREADABLE);

        let logged = Logged::default();
        let _capture = logged.capture();
        for _ in 0..3 {
            assert_eq!(store.factory_versions().unwrap(), [(a, 1)].into());
        }
        assert_eq!(
            logged.warnings().len(),
            2,
            "once for each owner: {:?}",
            logged.warnings()
        );

        // An owner first found unreadable while the store is open is warned of then, once.
        store_event(&mut store, later, 4, "later-4");
        spoil_owner(&store, later, "owner-found-later");
        for _ in 0..3 {
            assert_eq!(store.factory_versions().unwrap(), [(a, 1)].into());
        }
        assert_eq!(logged.warnings().len(), 3, "{:?}", logged.warnings());
    }

    #[test]
    fn factory_versions_leaves_out_an_owner_that_cannot_be_read_and_gives_the_others() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let (first, last) = (MachineId::random(), MachineId::random());
        store_event(&mut store, a, 1, "a-1");
        store_event(&mut store, a, 2, "a-2");
        store_event(&mut store, b, 3, "b-3");
        store_event(&mut store, first, 4, "first-4");
        store_event(&mut store, last, 5, "last-5");
        // The query reads owners in their order: one bad owner comes before both readable ones,
        // and one after, so a read that stops at a bad owner rather than going past it fails
        // here.
        spoil_owner(&store, first, UNREADABLE_FIRST);
        spoil_owner(&store, last, UNREADABLE);

        assert_eq!(
            store.factory_versions().unwrap(),
            [(a, 2), (b, 3)].into(),
            "the readable owners' versions, and no error"
        );
    }

    #[test]
    fn an_owner_that_cannot_be_read_is_warned_of_once_per_start_with_nothing_of_its_row() {
        let (dir, mut store) = open();
        let (a, spoiled) = (MachineId::random(), MachineId::random());
        store_event(&mut store, a, 1, "a-1");
        store_event(&mut store, spoiled, 4242, "a-step-only-the-row-holds");
        spoil_owner(&store, spoiled, UNREADABLE);

        let logged = Logged::default();
        let _capture = logged.capture();
        for _ in 0..3 {
            assert_eq!(store.factory_versions().unwrap(), [(a, 1)].into());
        }
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "once, not once per call: {warnings:?}");
        assert!(
            warnings[0].ends_with(WARNING),
            "the line holds only its message: {warnings:?}"
        );
        for row_data in [
            UNREADABLE,
            "4242",
            "a-step-only-the-row-holds",
            &spoiled.to_string(),
        ] {
            assert!(
                !warnings[0].contains(row_data),
                "the warning holds {row_data:?}: {warnings:?}"
            );
        }

        // The next start warns again, once.
        drop(store);
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        for _ in 0..3 {
            assert_eq!(store.factory_versions().unwrap(), [(a, 1)].into());
        }
        assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
    }
}

#[cfg(test)]
mod host_sessions {
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostSession, Keyboard, ManualWorkspace, Power, RunEvent, RunId,
        SessionSteps, SessionTask,
    };
    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use foundry_proto::state::SessionState;
    use tempfile::TempDir;

    use crate::store::{Applied, Store, StoreError};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn session(owner: MachineId, version: u64, generation: u64) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body: FactoryBody::HostSession(HostSession {
                session: SessionId::random(),
                generation,
                owner,
                workspace: WorkspaceId::random(),
                project: ProjectId::random(),
                task: SessionTask::Manual,
                state: SessionState::Starting,
                since: None,
                offset: 0,
                prompts: 0,
                steps: SessionSteps::default(),
                sent: None,
                acted: None,
                keyboard: Keyboard::Factory,
                open: None,
                power: Power::Running,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: Default::default(),
            }),
        }
    }

    fn workspace(owner: MachineId, version: u64) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body: FactoryBody::ManualWorkspace(ManualWorkspace {
                workspace: WorkspaceId::random(),
                owner,
                vims_id: None,
                name: "foundry-manual-ab12".into(),
                project: ProjectId::random(),
                branch: "tom/relay-check".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Unknown,
                created: None,
                setup_failed: false,
                removal_asked: false,
                removed: false,
            }),
        }
    }

    #[test]
    fn several_run_events_are_stored_together_or_not_at_all() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let run = RunId::new("o/r", 7, 2).unwrap();
        let event = |generation: u64, name: &str| RunEvent {
            run: run.clone(),
            generation,
            ts: "1970-01-01T00:00:00.000Z".into(),
            ms: 0,
            event: name.into(),
            data: serde_json::json!({}),
            cause: None,
        };
        assert!(matches!(
            store.write_own_run_events(owner, vec![event(1, "claimed"), event(1u64 << 63, "late")]),
            Err(StoreError::TooLarge { .. })
        ));
        assert_eq!(store.run_events(&run).unwrap(), Vec::new());

        let both = vec![event(1, "claimed"), event(1, "pr_opened")];
        let stored = store.write_own_run_events(owner, both.clone()).unwrap();
        assert!(
            stored
                .iter()
                .all(|(_, applied)| *applied == Applied::Stored)
        );
        assert!(stored[0].0 < stored[1].0, "{stored:?}");
        assert_eq!(store.run_events(&run).unwrap(), both);
    }

    #[test]
    fn a_host_session_whose_generation_the_store_cannot_hold_is_refused_as_a_host_runs_is() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let too_large = 1u64 << 63;
        assert!(matches!(
            store.apply_factory(&session(owner, 1, too_large), owner),
            Err(StoreError::TooLarge {
                what: "generation",
                ..
            })
        ));
        assert_eq!(
            store
                .apply_factory(&session(owner, 2, too_large - 1), owner)
                .unwrap(),
            Applied::Stored
        );
    }

    #[test]
    fn a_host_session_or_manual_workspace_whose_body_names_another_owner_is_refused() {
        let (_dir, mut store) = open();
        let (writer, named) = (MachineId::random(), MachineId::random());
        let mut naming_another = session(writer, 1, 1);
        if let FactoryBody::HostSession(body) = &mut naming_another.body {
            body.owner = named;
        }
        assert_eq!(
            store.apply_factory(&naming_another, writer).unwrap(),
            Applied::NotOwner
        );
        let mut workspace_naming_another = workspace(writer, 2);
        if let FactoryBody::ManualWorkspace(body) = &mut workspace_naming_another.body {
            body.owner = named;
        }
        assert_eq!(
            store
                .apply_factory(&workspace_naming_another, writer)
                .unwrap(),
            Applied::NotOwner
        );
        assert!(store.factory_versions().unwrap().is_empty());
    }

    #[test]
    fn a_manual_workspace_is_stored_from_its_owner() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        assert_eq!(
            store.apply_factory(&workspace(owner, 1), owner).unwrap(),
            Applied::Stored
        );
    }
}

#[cfg(test)]
mod accounts {
    use foundry_proto::factory::{
        AccountRecord, AccountStatus, FactoryBody, FactoryRecord, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::{AccountId, MachineId};
    use tempfile::TempDir;

    use crate::store::{Applied, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn account(owner: MachineId, id: AccountId, email: &str) -> AccountRecord {
        AccountRecord {
            kind: foundry_proto::factory::AccountKind::Subscription,
            id,
            owner,
            provider: Provider::Claude,
            identity: IdentityKey::new("org-1", email),
            email: email.into(),
            plan: Plan::default(),
            directory: "/home/tom/.foundry/accounts/a".into(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }
    }

    fn record(owner: MachineId, version: u64, account: AccountRecord) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body: FactoryBody::Account(account),
        }
    }

    #[test]
    fn a_newer_version_replaces_the_old_and_an_older_or_equal_one_is_stale() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let id = AccountId::random();
        let first = record(owner, 2, account(owner, id, "a@x.io"));
        assert_eq!(store.apply_factory(&first, owner).unwrap(), Applied::Stored);
        let newer = record(owner, 3, account(owner, id, "b@x.io"));
        assert_eq!(store.apply_factory(&newer, owner).unwrap(), Applied::Stored);
        assert_eq!(store.apply_factory(&newer, owner).unwrap(), Applied::Stale);
        assert_eq!(store.apply_factory(&first, owner).unwrap(), Applied::Stale);
        let held = store.accounts().unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].email, "b@x.io");
    }

    #[test]
    fn a_record_whose_body_names_another_owner_is_refused() {
        let (_dir, mut store) = open();
        let (writer, named) = (MachineId::random(), MachineId::random());
        let naming_another = record(writer, 1, account(named, AccountId::random(), "a@x.io"));
        assert_eq!(
            store.apply_factory(&naming_another, writer).unwrap(),
            Applied::NotOwner
        );
        assert!(store.accounts().unwrap().is_empty());
        assert!(store.factory_versions().unwrap().is_empty());
    }

    #[test]
    fn another_machines_record_under_a_held_key_is_refused() {
        let (_dir, mut store) = open();
        let (mine, theirs) = (MachineId::random(), MachineId::random());
        let id = AccountId::random();
        assert_eq!(
            store
                .apply_factory(&record(mine, 1, account(mine, id, "a@x.io")), mine)
                .unwrap(),
            Applied::Stored
        );
        assert_eq!(
            store
                .apply_factory(&record(theirs, 9, account(theirs, id, "z@x.io")), theirs)
                .unwrap(),
            Applied::NotOwner
        );
        assert_eq!(store.accounts().unwrap()[0].email, "a@x.io");
    }

    #[test]
    fn accounts_lists_every_machines_newest_records_by_owner_then_id() {
        let (_dir, mut store) = open();
        let (a, b) = (MachineId::random(), MachineId::random());
        let mut expected = Vec::new();
        for (owner, version) in [(a, 1), (b, 4), (a, 2)] {
            let mine = account(owner, AccountId::random(), "x@x.io");
            store
                .apply_factory(&record(owner, version, mine.clone()), owner)
                .unwrap();
            expected.push(mine);
        }
        let id = expected[0].id;
        store
            .apply_factory(&record(a, 5, account(a, id, "newest@x.io")), a)
            .unwrap();
        expected[0].email = "newest@x.io".into();
        expected[0].identity = IdentityKey::new("org-1", "newest@x.io");
        expected.sort_by_key(|account| (account.owner, account.id));
        assert_eq!(store.accounts().unwrap(), expected);
    }

    #[test]
    fn an_account_row_this_build_cannot_read_is_left_out_and_the_others_are_listed() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let (kept, spoiled) = (AccountId::random(), AccountId::random());
        let readable = account(owner, kept, "kept@x.io");
        store
            .apply_factory(&record(owner, 1, readable.clone()), owner)
            .unwrap();
        store
            .apply_factory(
                &record(owner, 2, account(owner, spoiled, "gone@x.io")),
                owner,
            )
            .unwrap();
        let changed = store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'account' AND id = ?1",
                rusqlite::params![spoiled.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(store.accounts().unwrap(), vec![readable.clone()]);
        assert_eq!(store.accounts().unwrap(), vec![readable]);
    }

    #[test]
    fn an_unreadable_account_row_read_before_the_others_is_warned_of_once_and_they_are_listed() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let mut ids = [
            AccountId::random(),
            AccountId::random(),
            AccountId::random(),
        ];
        ids.sort_by_key(ToString::to_string);
        let [spoiled, low, high] = ids;
        store
            .apply_factory(
                &record(owner, 1, account(owner, spoiled, "gone@x.io")),
                owner,
            )
            .unwrap();
        let mut readable = Vec::new();
        for (version, id, email) in [(2, high, "b@x.io"), (3, low, "a@x.io")] {
            let kept = account(owner, id, email);
            store
                .apply_factory(&record(owner, version, kept.clone()), owner)
                .unwrap();
            readable.push(kept);
        }
        readable.sort_by_key(|account| (account.owner, account.id));
        store
            .db
            .conn()
            .execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'account' AND id = ?1",
                rusqlite::params![spoiled.to_string()],
            )
            .unwrap();
        let first: String = store
            .db
            .conn()
            .query_row(
                "SELECT id FROM factory_records WHERE kind = 'account'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(first, spoiled.to_string());

        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        assert_eq!(store.accounts().unwrap(), readable);
        assert_eq!(store.accounts().unwrap(), readable);
        drop(_capture);

        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(&spoiled.to_string()), "{warnings:?}");
    }
}

#[cfg(test)]
mod away {
    use foundry_proto::away::{AwayPost, Posted, ScheduleEvent, TrailEvent};
    use foundry_proto::factory::{FactoryBody, FactoryRecord};
    use foundry_proto::ids::{MachineId, ScheduleId};
    use foundry_proto::units::EpochMs;
    use tempfile::TempDir;

    use crate::store::{Applied, Store, StoreError};

    const EARLY: EpochMs = EpochMs(9_000);
    const LATE: EpochMs = EpochMs(10_000);

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn machine(n: u128) -> MachineId {
        MachineId(uuid::Uuid::from_u128(n))
    }

    fn schedule(n: u128) -> ScheduleId {
        ScheduleId(uuid::Uuid::from_u128(n))
    }

    fn apply(store: &mut Store, owner: MachineId, version: u64, body: FactoryBody) {
        let record = FactoryRecord {
            owner,
            version,
            body,
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }

    fn event(
        store: &mut Store,
        (owner, version): (MachineId, u64),
        (of, slot): (ScheduleId, EpochMs),
        at: u64,
    ) {
        let body = ScheduleEvent {
            schedule: of,
            slot,
            at: EpochMs(at),
            event: TrailEvent::Prompted,
        };
        apply(store, owner, version, FactoryBody::ScheduleEvent(body));
    }

    fn post(store: &mut Store, owner: MachineId, version: u64, at: u64) {
        let body = AwayPost {
            at: EpochMs(at),
            post: Posted::Digest { slot: EARLY },
            delivered: true,
            retry_at: None,
        };
        apply(store, owner, version, FactoryBody::AwayPost(body));
    }

    fn ids(store: &Store) -> Vec<(MachineId, u64)> {
        let mut held: Vec<_> = [1, 2]
            .into_iter()
            .flat_map(|n| {
                store
                    .factory_since(machine(n), 0, 100)
                    .unwrap()
                    .into_iter()
                    .map(|record| (record.owner, record.version))
            })
            .collect();
        held.sort();
        held
    }

    fn spoil(store: &Store, version: u64, set: &str) {
        let changed = store
            .db
            .conn()
            .execute(
                &format!("UPDATE factory_records SET {set} WHERE version = ?1"),
                [i64::try_from(version).unwrap()],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    #[test]
    fn a_schedules_events_read_slot_newest_first_then_owner_then_version_whatever_their_times() {
        let (_dir, mut store) = open();
        let (one, two) = (machine(1), machine(2));
        let mine = schedule(7);
        event(&mut store, (one, 9), (mine, LATE), 5);
        event(&mut store, (one, 10), (mine, LATE), 1);
        event(&mut store, (two, 2), (mine, LATE), 900);
        event(&mut store, (one, 1), (mine, EARLY), 800);
        event(&mut store, (two, 1), (mine, EARLY), 2);
        event(&mut store, (one, 3), (schedule(8), LATE), 3);

        let read = store.schedule_events(mine).unwrap();

        let order: Vec<_> = read
            .iter()
            .map(|held| (held.body.slot, held.owner, held.version, held.body.at.0))
            .collect();
        assert_eq!(
            order,
            vec![
                (LATE, one, 9, 5),
                (LATE, one, 10, 1),
                (LATE, two, 2, 900),
                (EARLY, one, 1, 800),
                (EARLY, two, 1, 2),
            ]
        );
    }

    #[test]
    fn a_slots_events_are_its_own_by_owner_then_version_whatever_their_times() {
        let (_dir, mut store) = open();
        let (one, two) = (machine(1), machine(2));
        let mine = schedule(7);
        let slot = EpochMs(100);
        event(&mut store, (two, 1), (mine, slot), 1);
        event(&mut store, (one, 9), (mine, slot), 50);
        event(&mut store, (one, 10), (mine, slot), 40);
        event(&mut store, (one, 2), (mine, EpochMs(10)), 3);
        event(&mut store, (one, 3), (mine, EpochMs(1_000)), 4);
        event(&mut store, (one, 4), (schedule(8), slot), 5);

        let read = store.slot_events(mine, slot).unwrap();

        let order: Vec<_> = read.iter().map(|held| (held.owner, held.version)).collect();
        assert_eq!(order, vec![(one, 9), (one, 10), (two, 1)]);
    }

    #[test]
    fn events_since_a_time_leave_out_that_time_and_read_by_schedule_slot_owner_and_version() {
        let (_dir, mut store) = open();
        let (one, two) = (machine(1), machine(2));
        let (first, second) = (schedule(7), schedule(8));
        event(&mut store, (one, 1), (first, EARLY), 99);
        event(&mut store, (one, 2), (first, EARLY), 100);
        event(&mut store, (one, 3), (second, EARLY), 101);
        event(&mut store, (one, 4), (first, LATE), 102);
        event(&mut store, (two, 1), (first, EARLY), 103);
        event(&mut store, (one, 9), (first, EARLY), 900);
        event(&mut store, (one, 10), (first, EARLY), 104);

        let read = store.schedule_events_since(EpochMs(100)).unwrap();

        let order: Vec<_> = read
            .iter()
            .map(|held| (held.body.schedule, held.body.slot, held.owner, held.version))
            .collect();
        assert_eq!(
            order,
            vec![
                (first, EARLY, one, 9),
                (first, EARLY, one, 10),
                (first, EARLY, two, 1),
                (first, LATE, one, 4),
                (second, EARLY, one, 3),
            ]
        );
    }

    #[test]
    fn an_event_this_build_cannot_parse_is_an_error_from_every_reader() {
        let (_dir, mut store) = open();
        let mine = schedule(7);
        event(&mut store, (machine(1), 1), (mine, EARLY), 5);
        event(&mut store, (machine(1), 2), (mine, EARLY), 6);
        spoil(&store, 1, "record = '{}'");

        let reads: [Result<_, StoreError>; 3] = [
            store.schedule_events(mine),
            store.slot_events(mine, EARLY),
            store.schedule_events_since(EpochMs(0)),
        ];
        for read in reads {
            assert!(read.is_err(), "{read:?}");
        }
    }

    #[test]
    fn the_drop_takes_every_owners_older_trail_and_webhook_rows_and_no_newer_one() {
        let (_dir, mut store) = open();
        let (one, two) = (machine(1), machine(2));
        let slot = (schedule(7), EARLY);
        event(&mut store, (one, 1), slot, 999);
        post(&mut store, one, 2, 999);
        event(&mut store, (one, 3), slot, 1_000);
        post(&mut store, one, 4, 1_001);
        event(&mut store, (one, 5), slot, 2_000);
        event(&mut store, (two, 1), slot, 1);
        post(&mut store, two, 2, 1);
        event(&mut store, (two, 3), slot, 2_000);
        let versions = store.factory_versions().unwrap();

        assert_eq!(store.forget_away_records_before(EpochMs(1_000)).unwrap(), 4);

        assert_eq!(ids(&store), vec![(one, 3), (one, 4), (one, 5), (two, 3)]);
        assert_eq!(store.factory_versions().unwrap(), versions);
        assert_eq!(store.forget_away_records_before(EpochMs(1_000)).unwrap(), 0);
    }

    #[test]
    fn the_drop_keeps_the_row_that_holds_its_owners_highest_version_however_old() {
        let (_dir, mut store) = open();
        let (one, two) = (machine(1), machine(2));
        let slot = (schedule(7), EARLY);
        event(&mut store, (one, 8), slot, 1);
        event(&mut store, (one, 9), slot, 2);
        event(&mut store, (two, 3), slot, 1);
        post(&mut store, two, 4, 2);
        let versions = store.factory_versions().unwrap();

        assert_eq!(store.forget_away_records_before(EpochMs(1_000)).unwrap(), 2);

        assert_eq!(ids(&store), vec![(one, 9), (two, 4)]);
        assert_eq!(store.factory_versions().unwrap(), versions);
    }

    #[test]
    fn the_drop_takes_no_other_kind_of_record() {
        let (_dir, mut store) = open();
        let one = machine(1);
        event(&mut store, (one, 1), (schedule(7), EARLY), 1);
        spoil(&store, 1, "kind = 'run_event'");
        event(&mut store, (one, 2), (schedule(7), EARLY), 2_000);

        assert_eq!(store.forget_away_records_before(EpochMs(1_000)).unwrap(), 0);

        assert_eq!(ids(&store), vec![(one, 1), (one, 2)]);
    }

    #[test]
    fn a_row_that_is_not_json_does_not_stop_the_drop() {
        let (_dir, mut store) = open();
        let one = machine(1);
        let slot = (schedule(7), EARLY);
        for version in 1..=3 {
            event(&mut store, (one, version), slot, 1);
        }
        spoil(&store, 1, "record = 'spoiled'");

        assert_eq!(store.forget_away_records_before(EpochMs(1_000)).unwrap(), 1);
    }
}

#[cfg(test)]
mod queue_records {
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, QueuePlace, QueuePress, QueueRecord, RunId,
    };
    use foundry_proto::ids::{MachineId, ProjectId};
    use tempfile::TempDir;

    use crate::store::{Applied, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn queue(project: ProjectId, generation: u64) -> QueueRecord {
        let run = RunId::new("acme/app", 7, 1).unwrap();
        QueueRecord {
            order: vec![QueuePlace {
                run: run.clone(),
                head: "a".repeat(40),
                why: "it is the oldest".into(),
            }],
            next: vec![run.clone()],
            presses: vec![QueuePress {
                run,
                head: "a".repeat(40),
                waives: vec!["title".into()],
            }],
            try_again: true,
            stops: Vec::new(),
            ..QueueRecord::new(project, generation)
        }
    }

    fn apply(store: &mut Store, owner: MachineId, version: u64, record: QueueRecord) -> Applied {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::Queue(record),
        };
        store.apply_factory(&record, owner).unwrap()
    }

    #[test]
    fn a_projects_record_is_the_one_of_its_highest_generation() {
        let (_dir, mut store) = open();
        let (first, second) = (MachineId::random(), MachineId::random());
        let (project, other) = (ProjectId::random(), ProjectId::random());
        assert_eq!(store.queue_record(project).unwrap(), None);
        for (owner, version, record) in [
            (first, 40, queue(project, 9)),
            (second, 2, queue(project, 10)),
            (first, 41, queue(other, 11)),
        ] {
            assert_eq!(apply(&mut store, owner, version, record), Applied::Stored);
        }
        let held = store.queue_record(project).unwrap().unwrap();
        assert_eq!((held.owner, held.version), (second, 2));
        assert_eq!(held.record, queue(project, 10));
        assert_eq!(
            store.queue_record(other).unwrap().unwrap().record,
            queue(other, 11)
        );
    }

    #[test]
    fn a_record_is_taken_only_from_its_owner_and_only_when_its_version_is_newer() {
        let (_dir, mut store) = open();
        let (owner, other) = (MachineId::random(), MachineId::random());
        let project = ProjectId::random();
        let held = queue(project, 3);
        let changed = QueueRecord {
            presses: Vec::new(),
            ..held.clone()
        };
        assert_eq!(apply(&mut store, owner, 5, held.clone()), Applied::Stored);
        assert_eq!(
            apply(&mut store, other, 9, changed.clone()),
            Applied::NotOwner
        );
        for stale in [4, 5] {
            assert_eq!(
                apply(&mut store, owner, stale, changed.clone()),
                Applied::Stale
            );
        }
        assert_eq!(store.queue_record(project).unwrap().unwrap().record, held);
        assert_eq!(
            apply(&mut store, owner, 6, changed.clone()),
            Applied::Stored
        );
        assert_eq!(
            store.queue_record(project).unwrap().unwrap().record,
            changed
        );
    }

    #[test]
    fn a_generation_the_store_cannot_order_is_refused() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let project = ProjectId::random();
        let record = FactoryRecord {
            owner,
            version: 1,
            body: FactoryBody::Queue(queue(project, u64::MAX)),
        };
        assert!(store.apply_factory(&record, owner).is_err());
        assert_eq!(store.queue_record(project).unwrap(), None);
    }
}

#[cfg(test)]
mod director_records {
    use foundry_proto::factory::{
        DirectorRecord, DirectorState, DirectorStop, FactoryBody, FactoryRecord, IssueKey, RunId,
    };
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::NeedsInfoMode;
    use tempfile::TempDir;

    use crate::store::{Applied, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn run(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(repo, issue, attempt).unwrap()
    }

    fn record(run: RunId, generation: u64, state: DirectorState) -> DirectorRecord {
        DirectorRecord {
            run,
            generation,
            stop: DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            title_digest: "a".repeat(64),
            body_digest: "b".repeat(64),
            approved_at: "2026-12-18T09:00:00Z".into(),
            approved_by: "tomkaczocha".into(),
            state,
            reason: None,
            draft: None,
            comment: None,
            decision: None,
            decided: None,
            posted_by: None,
            apps: Vec::new(),
            refused_label: None,
        }
    }

    fn put(store: &mut Store, owner: MachineId, version: u64, record: DirectorRecord) {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::Director(record),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }

    fn held(stored: &[super::StoredDirector]) -> Vec<(String, u64, u64)> {
        stored
            .iter()
            .map(|held| {
                (
                    held.record.run.to_string(),
                    held.record.generation,
                    held.version,
                )
            })
            .collect()
    }

    #[test]
    fn a_runs_director_record_is_the_one_of_its_highest_generation_and_the_older_is_never_read() {
        let (_dir, mut store) = open();
        let first = MachineId::random();
        let second = MachineId::random();
        let stopped = run("acme/app", 7, 1);
        put(
            &mut store,
            first,
            9,
            record(stopped.clone(), 1, DirectorState::Drafted),
        );
        put(
            &mut store,
            second,
            2,
            record(stopped.clone(), 2, DirectorState::Sending),
        );
        let read = store.director_record(&stopped).unwrap().unwrap();
        assert_eq!(read.owner, second);
        assert_eq!(read.version, 2);
        assert_eq!(read.record.generation, 2);
        assert_eq!(read.record.state, DirectorState::Sending);
        let of_issue = store
            .director_records_of_issue("acme/app", 7.into())
            .unwrap();
        assert_eq!(held(&of_issue), vec![("acme__app__7__1".to_owned(), 2, 2)]);
        let of_project = store.director_records("acme/app").unwrap();
        assert_eq!(held(&of_project), held(&of_issue));
        assert!(
            store
                .director_record(&run("acme/app", 7, 2))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_issues_records_are_listed_across_its_attempts_and_no_other_issues_or_repos() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        let mut version = 0;
        for stopped in [
            run("acme/app", 7, 1),
            run("acme/app", 7, 2),
            run("acme/app", 7, 3),
            run("acme/app", 70, 1),
            run("acme/app", 8, 1),
            run("acme/app_", 7, 1),
            run("acme/apps", 7, 1),
            run("other/app", 7, 1),
        ] {
            version += 1;
            put(
                &mut store,
                me,
                version,
                record(stopped, 1, DirectorState::Waiting),
            );
        }
        assert_eq!(
            held(
                &store
                    .director_records_of_issue("acme/app", 7.into())
                    .unwrap()
            ),
            vec![
                ("acme__app__7__1".to_owned(), 1, 1),
                ("acme__app__7__2".to_owned(), 1, 2),
                ("acme__app__7__3".to_owned(), 1, 3),
            ]
        );
        assert_eq!(
            held(&store.director_records("acme/app").unwrap()),
            vec![
                ("acme__app__7__1".to_owned(), 1, 1),
                ("acme__app__7__2".to_owned(), 1, 2),
                ("acme__app__7__3".to_owned(), 1, 3),
                ("acme__app__70__1".to_owned(), 1, 4),
                ("acme__app__8__1".to_owned(), 1, 5),
            ]
        );
        assert!(
            store
                .director_records_of_issue("acme/app", 9.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn one_number_under_two_prefixes_and_under_none_is_three_issues() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        let key = |text: &str| text.parse::<IssueKey>().unwrap();
        let of = |text: &str, attempt| RunId::new("acme/app", key(text), attempt).unwrap();
        for (version, stopped) in [
            (1, of("ISS-1", 1)),
            (2, of("1", 1)),
            (3, of("ABC-1", 1)),
            (4, of("ISS-1", 2)),
            (5, of("ISS-10", 1)),
        ] {
            put(
                &mut store,
                me,
                version,
                record(stopped, 1, DirectorState::Waiting),
            );
        }
        let runs = |text: &str| {
            held(
                &store
                    .director_records_of_issue("acme/app", key(text))
                    .unwrap(),
            )
            .into_iter()
            .map(|(run, _, _)| run)
            .collect::<Vec<_>>()
        };
        assert_eq!(runs("1"), ["acme__app__1__1"]);
        assert_eq!(runs("ABC-1"), ["acme__app__ABC-1__1"]);
        assert_eq!(
            runs("ISS-1"),
            ["acme__app__ISS-1__1", "acme__app__ISS-1__2"]
        );
        assert_eq!(runs("ISS-10"), ["acme__app__ISS-10__1"]);
        assert!(runs("ISS-2").is_empty());
    }

    #[test]
    fn the_newest_records_are_ordered_by_generation_then_version_and_never_by_run() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        put(
            &mut store,
            me,
            5,
            record(run("acme/app", 1, 1), 2, DirectorState::Waiting),
        );
        put(
            &mut store,
            me,
            9,
            record(run("acme/app", 2, 1), 1, DirectorState::Waiting),
        );
        put(
            &mut store,
            me,
            3,
            record(run("acme/app", 3, 1), 2, DirectorState::Waiting),
        );
        put(
            &mut store,
            me,
            1,
            record(run("acme/app", 4, 1), 1, DirectorState::Waiting),
        );
        assert_eq!(
            held(&store.director_records("acme/app").unwrap()),
            vec![
                ("acme__app__4__1".to_owned(), 1, 1),
                ("acme__app__2__1".to_owned(), 1, 9),
                ("acme__app__3__1".to_owned(), 2, 3),
                ("acme__app__1__1".to_owned(), 2, 5),
            ]
        );
    }

    #[test]
    fn a_director_row_this_build_cannot_read_is_an_error() {
        let (_dir, store) = open();
        store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('director', 'acme__app__7__1/1', ?1, 1, '{\"kind\":\"director\"}')",
                [MachineId::random().to_string()],
            )
            .unwrap();
        assert!(store.director_record(&run("acme/app", 7, 1)).is_err());
        assert!(
            store
                .director_records_of_issue("acme/app", 7.into())
                .is_err()
        );
        assert!(store.director_records("acme/app").is_err());
    }
}

#[cfg(test)]
mod resume_asks {
    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState, RunId,
    };
    use foundry_proto::ids::{MachineId, SessionId};
    use tempfile::TempDir;

    use crate::store::{Applied, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn run(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(repo, issue, attempt).unwrap()
    }

    fn ask(run: RunId, generation: u64, state: ResumeState) -> ResumeAsk {
        ResumeAsk {
            run,
            generation,
            session: SessionId::random(),
            asked_by: ResumeAsker::Card {
                machine: MachineId::random(),
            },
            message: None,
            state,
            used: Vec::new(),
            public_reason: false,
        }
    }

    fn put(store: &mut Store, owner: MachineId, version: u64, ask: ResumeAsk) {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::ResumeAsk(ask),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }

    #[test]
    fn a_runs_resume_ask_is_the_one_of_its_highest_generation() {
        let (_dir, mut store) = open();
        let first = MachineId::random();
        let second = MachineId::random();
        let stuck = run("acme/app", 7, 1);
        assert_eq!(store.resume_ask(&stuck).unwrap(), None);
        put(
            &mut store,
            first,
            9,
            ask(stuck.clone(), 1, ResumeState::Starting),
        );
        let failed = ResumeState::Failed {
            cause: ResumeFailure::Gone,
            reason: None,
        };
        put(&mut store, second, 2, ask(stuck.clone(), 2, failed.clone()));
        let read = store.resume_ask(&stuck).unwrap().unwrap();
        assert_eq!(read.owner, second);
        assert_eq!(read.version, 2);
        assert_eq!(read.record.state, failed);
        assert_eq!(store.resume_ask(&run("acme/app", 7, 2)).unwrap(), None);
    }

    #[test]
    fn a_deleted_ask_is_read_as_written_and_its_state_says_so() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let stuck = run("acme/app", 7, 1);
        put(
            &mut store,
            owner,
            1,
            ask(stuck.clone(), 1, ResumeState::Starting),
        );
        put(
            &mut store,
            owner,
            2,
            ask(stuck.clone(), 1, ResumeState::Deleted),
        );
        let read = store.resume_ask(&stuck).unwrap().unwrap();
        assert_eq!(read.record.state, ResumeState::Deleted);
    }

    #[test]
    fn a_projects_asks_are_listed_by_run_and_no_other_repos() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        put(
            &mut store,
            owner,
            1,
            ask(run("acme/app", 7, 1), 1, ResumeState::Starting),
        );
        put(
            &mut store,
            owner,
            2,
            ask(run("acme/app", 12, 3), 4, ResumeState::Starting),
        );
        put(
            &mut store,
            owner,
            3,
            ask(run("acme/app-two", 7, 1), 1, ResumeState::Starting),
        );
        let mut runs: Vec<String> = store
            .resume_asks("acme/app")
            .unwrap()
            .iter()
            .map(|held| held.record.run.to_string())
            .collect();
        runs.sort();
        assert_eq!(
            runs,
            vec![
                run("acme/app", 12, 3).to_string(),
                run("acme/app", 7, 1).to_string()
            ]
        );
    }
}

#[cfg(test)]
mod perf_factory_batch {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent, RunId};
    use foundry_proto::ids::MachineId;
    use tempfile::TempDir;

    use crate::store::{Op, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn event(owner: MachineId, version: u64) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: RunId::new("acme/batch", 1, 1).unwrap(),
                generation: 1,
                ts: "2026-12-10T00:00:00Z".into(),
                ms: version,
                event: "step".into(),
                data: serde_json::json!({"v": version}),
                cause: None,
            }),
        }
    }

    #[test]
    fn apply_factory_batch_stores_filters_and_commits_prefix_on_fault() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let other = MachineId::random();
        let batch = vec![
            event(owner, 1),
            event(other, 2),
            event(owner, 1),
            event(owner, 3),
        ];
        let mut stored_versions = Vec::new();
        let mut refused_versions = Vec::new();
        store
            .apply_factory_batch(
                &batch,
                owner,
                |r| stored_versions.push(r.version),
                |r| refused_versions.push(r.version),
            )
            .unwrap();
        assert_eq!(stored_versions, vec![1, 3]);
        assert_eq!(refused_versions, vec![2]);
        assert_eq!(store.factory_versions().unwrap().get(&owner), Some(&3));

        let next = vec![event(owner, 4), event(owner, 5)];
        store.fail(Op::ApplyFactory, 1);
        let mut prefix_stored = Vec::new();
        let err =
            store.apply_factory_batch(&next, owner, |r| prefix_stored.push(r.version), |_| {});
        assert!(err.is_err());
        assert!(prefix_stored.is_empty());

        let too_large = vec![
            event(owner, 4),
            FactoryRecord {
                owner,
                version: u64::MAX,
                ..event(owner, 5)
            },
            event(owner, 6),
        ];
        let mut partial_stored = Vec::new();
        let err = store.apply_factory_batch(
            &too_large,
            owner,
            |r| partial_stored.push(r.version),
            |_| {},
        );
        assert!(err.is_err());
        assert_eq!(partial_stored, vec![4]);
        assert_eq!(store.factory_versions().unwrap().get(&owner), Some(&4));
    }

    #[test]
    fn write_own_factory_and_runs_with_event_work_in_single_tx_and_query() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let run1 = RunId::new("acme/fast", 1, 1).unwrap();
        let run2 = RunId::new("acme/fast", 2, 1).unwrap();
        let other = RunId::new("other/fast", 1, 1).unwrap();
        let make = |run: &RunId, name: &str| {
            FactoryBody::RunEvent(RunEvent {
                run: run.clone(),
                generation: 1,
                ts: "2026-12-10T00:00:00Z".into(),
                ms: 1,
                event: name.into(),
                data: serde_json::json!({}),
                cause: None,
            })
        };
        let (v1, a1) = store.write_own_factory(owner, make(&run1, "step")).unwrap();
        let (v2, a2) = store
            .write_own_factory(owner, make(&run1, "finished"))
            .unwrap();
        let (v3, a3) = store.write_own_factory(owner, make(&run2, "step")).unwrap();
        let (v4, a4) = store
            .write_own_factory(owner, make(&other, "finished"))
            .unwrap();
        assert_eq!((v1, v2, v3, v4), (1, 2, 3, 4));
        assert_eq!(
            (a1, a2, a3, a4),
            (
                crate::store::Applied::Stored,
                crate::store::Applied::Stored,
                crate::store::Applied::Stored,
                crate::store::Applied::Stored
            )
        );
        let finished = store.runs_with_event("acme/fast", "finished").unwrap();
        assert_eq!(finished, std::collections::BTreeSet::from([run1]));
    }

    #[test]
    fn the_runs_that_joined_a_queue_are_found_by_their_joined_steps_alone() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let mut write = |repo: &str, issue: u64, name: &str, data: serde_json::Value| {
            let run = RunId::new(repo, issue, 1).unwrap();
            let event = RunEvent {
                run: run.clone(),
                generation: 1,
                ts: "2026-12-10T00:00:00Z".into(),
                ms: 1,
                event: name.into(),
                data,
                cause: None,
            };
            store
                .write_own_factory(owner, FactoryBody::RunEvent(event))
                .unwrap();
            run
        };
        let step = |text: &str| serde_json::json!({ "step": text });
        let joined = write(
            "acme/fast",
            1,
            "step_changed",
            step("queue-joined abc itself"),
        );
        write("acme/fast", 1, "step_changed", step("queue-left abc"));
        write("acme/fast", 2, "step_changed", step("a queue-joined b"));
        write("acme/fast", 3, "other", step("queue-joined abc"));
        write("acme/fast", 4, "step_changed", serde_json::json!({}));
        write(
            "acme/fast",
            5,
            "step_changed",
            serde_json::json!({ "step": 7 }),
        );
        write("acme/fast", 6, "step_changed", step("QUEUE-JOINED abc"));
        write("other/fast", 1, "step_changed", step("queue-joined abc"));
        let read = Store::run_rows_read();
        let found = store.runs_that_joined_a_queue("acme/fast");
        assert_eq!(found.unwrap(), std::collections::BTreeSet::from([joined]));
        assert_eq!(Store::run_rows_read() - read, 1);
    }
}

#[cfg(test)]
mod arrived_as_sent {
    use foundry_proto::director_thread::{
        DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId,
        DirectorReply, DirectorSaved, DirectorSummary,
    };
    use foundry_proto::factory::{
        AccountRecord, AccountStatus, FactoryBody, FactoryRecord, FactoryStatus, HostRun,
        HostRunBody, HostSession, IdentityKey, Keyboard, MachineHeld, ManualWorkspace, Plan,
        PoolLine, PoolState, Power, Provider, RunEvent, RunId, SessionSteps, SessionTask,
        SessionTurn, VimsRun,
    };
    use foundry_proto::ids::{AccountId, MachineId, ProjectId, SessionId, WorkspaceId};
    use foundry_proto::settings::Stamp;
    use foundry_proto::state::SessionState;
    use serde::Deserialize;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::{Arrived, ToStore};
    use crate::store::Store;

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn account(owner: MachineId) -> FactoryBody {
        FactoryBody::Account(AccountRecord {
            kind: foundry_proto::factory::AccountKind::Subscription,
            id: AccountId::random(),
            owner,
            provider: Provider::Claude,
            identity: IdentityKey::new("org-1", "a@x.io"),
            email: "a@x.io".into(),
            plan: Plan::default(),
            directory: "/home/tom/.foundry/accounts/a".into(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        })
    }

    fn status() -> FactoryBody {
        FactoryBody::Status(FactoryStatus {
            project: ProjectId::random(),
            pass: 1,
            holds: true,
            generation: 1,
            not_holding: None,
            idle: None,
            owner_ignored: false,
            ready: vec![],
            feedback_waiting: vec![],
            runs: vec![],
            held_up: vec![],
            gate_infra: vec![],
            finished: vec![],
            foreign: vec![],
            to_remove: vec![],
            credential: None,
            pool: Some(PoolLine {
                state: PoolState::Free,
                horizon: None,
                reason: None,
            }),
            typical_minutes: None,
            typical_build_minutes: None,
            typical_ready_minutes: None,
            unreadable: vec![],
            gate_infra_detail: vec![],
            director_token_missing: vec![],
            app_to_install: None,
            council: None,
            config_unread: false,
            runs_unlisted: false,
            queue: None,
        })
    }

    fn host_session(owner: MachineId) -> FactoryBody {
        FactoryBody::HostSession(HostSession {
            session: SessionId::random(),
            generation: 1,
            owner,
            workspace: WorkspaceId::random(),
            project: ProjectId::random(),
            task: SessionTask::Manual,
            state: SessionState::Starting,
            since: None,
            offset: 0,
            prompts: 0,
            steps: SessionSteps::default(),
            sent: None,
            acted: None,
            keyboard: Keyboard::Factory,
            open: None,
            power: Power::Running,
            pane: None,
            stop_pending: false,
            prompt_unconfirmed: false,
            fresh_resume: false,
            failure: None,
            attempts: Default::default(),
        })
    }

    fn manual_workspace(owner: MachineId) -> FactoryBody {
        FactoryBody::ManualWorkspace(ManualWorkspace {
            workspace: WorkspaceId::random(),
            owner,
            vims_id: None,
            name: "foundry-manual-ab12".into(),
            project: ProjectId::random(),
            branch: "tom/relay-check".into(),
            source: "tpl_foundry@sha256:aa".into(),
            vcpu: Some(4),
            power: Power::Running,
            created: None,
            setup_failed: false,
            removal_asked: false,
            removed: false,
        })
    }

    fn every_kind(owner: MachineId) -> Vec<(FactoryBody, &'static str, Value)> {
        const AT: &str = "2026-12-22T09:00:00.000Z";
        let run = RunId::new("acme/later", 1, 1).unwrap();
        let place = |seq| Stamp { seq, by: owner };
        let message = DirectorMessageId(uuid::Uuid::from_u128(7));
        vec![
            (
                FactoryBody::RunEvent(RunEvent {
                    run: run.clone(),
                    generation: 1,
                    ts: "2026-12-14T00:00:00Z".into(),
                    ms: 1,
                    event: "step".into(),
                    data: json!({}),
                    cause: None,
                }),
                "/body/later",
                json!("kept"),
            ),
            (status(), "/body/pool/state", json!("draining")),
            (
                FactoryBody::Held(MachineHeld::default()),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::Turn(SessionTurn {
                    session: SessionId::random(),
                    workspace: WorkspaceId::random(),
                    project: ProjectId::random(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                }),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::HostRun(HostRun {
                    run,
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun::default()),
                }),
                "/body/turn_mode",
                json!("batch"),
            ),
            (host_session(owner), "/body/power", json!("hibernating")),
            (manual_workspace(owner), "/body/power", json!("hibernating")),
            (account(owner), "/body/status", json!("disabled")),
            (
                FactoryBody::DirectorEvent(DirectorEvent {
                    place: place(1),
                    at: AT.into(),
                    project: Some(ProjectId::random()),
                    issue: Some(1.into()),
                    run: None,
                    event: DirectorEventKind::DraftMade,
                    text: "Use the lease generation.".into(),
                    work: None,
                }),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::DirectorMessage(DirectorMessage {
                    id: message,
                    place: place(2),
                    at: AT.into(),
                    text: "Why?".into(),
                }),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::DirectorReply(DirectorReply {
                    message,
                    place: place(3),
                    at: AT.into(),
                    answer: DirectorAnswer::Answered {
                        text: "It cannot be clicked twice.".into(),
                    },
                    work: None,
                    actions: Vec::new(),
                    left: 0,
                    follow_up: false,
                }),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::DirectorSummary(DirectorSummary {
                    place: place(4),
                    at: AT.into(),
                    text: "One draft.".into(),
                    learnings: vec![],
                    covers: vec![place(99)],
                }),
                "/body/later",
                json!("kept"),
            ),
            (
                FactoryBody::DirectorSaved(DirectorSaved {
                    summary: place(4),
                    proposal: 0,
                }),
                "/body/later",
                json!("kept"),
            ),
        ]
    }

    fn sent(owner: MachineId, version: u64, body: FactoryBody, at: &str, value: Value) -> Value {
        let mut json = serde_json::to_value(FactoryRecord {
            owner,
            version,
            body,
        })
        .unwrap();
        let (parent, key) = at.rsplit_once('/').unwrap();
        json.pointer_mut(parent)
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert(key.to_owned(), value);
        json
    }

    fn stored(store: &Store, kind: &str) -> Value {
        let json: String = store
            .db
            .conn()
            .query_row(
                "SELECT record FROM factory_records WHERE kind = ?1",
                [kind],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&json).unwrap()
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum UpgradedStatus {
        Ready,
        SignedOut,
        AtLimit,
        Failed,
        Disabled,
    }

    #[derive(Deserialize)]
    struct UpgradedAccount {
        status: UpgradedStatus,
    }

    #[derive(Deserialize)]
    struct Upgraded {
        body: UpgradedAccount,
    }

    #[test]
    fn an_account_status_this_build_does_not_know_is_stored_as_it_arrived_and_read_as_unknown() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let json = sent(owner, 1, account(owner), "/body/status", json!("disabled"));
        let arrived = Arrived::read(json.clone()).unwrap();
        let mut stored_kinds = Vec::new();
        store
            .apply_factory_batch(
                std::slice::from_ref(&arrived),
                owner,
                |record| stored_kinds.push(record.body.kind()),
                |_| {},
            )
            .unwrap();
        assert_eq!(stored_kinds, vec!["account"]);

        let held = stored(&store, "account");
        assert_eq!(held["body"]["status"], "disabled");
        assert_eq!(held, json);
        let upgraded: Upgraded = serde_json::from_value(held).unwrap();
        assert_eq!(upgraded.body.status, UpgradedStatus::Disabled);

        let FactoryBody::Account(in_memory) = &arrived.record().body else {
            panic!("an account arrived as {:?}", arrived.record().body);
        };
        assert_eq!(in_memory.status, AccountStatus::Unknown);
        let accounts = store.accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].status, AccountStatus::Unknown);
    }

    #[test]
    fn every_kind_is_stored_as_it_arrived_and_read_as_this_build_reads_it() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let mut arrived = Vec::new();
        let mut sent_as = Vec::new();
        for (version, (body, at, value)) in (1..).zip(every_kind(owner)) {
            let kind = body.kind();
            let json = sent(owner, version, body, at, value);
            arrived.push(Arrived::read(json.clone()).unwrap());
            sent_as.push((kind, json));
        }
        let mut stored_versions = Vec::new();
        store
            .apply_factory_batch(
                &arrived,
                owner,
                |record| stored_versions.push(record.version),
                |record| panic!("refused {record:?}"),
            )
            .unwrap();
        assert_eq!(stored_versions, (1..=13).collect::<Vec<u64>>());

        for (kind, json) in &sent_as {
            assert_eq!(&stored(&store, kind), json, "{kind}");
        }
        let read_today: Vec<FactoryRecord> = sent_as
            .iter()
            .map(|(_, json)| serde_json::from_value(json.clone()).unwrap())
            .collect();
        assert_eq!(
            store.factory_since(owner, 0, usize::MAX).unwrap(),
            read_today
        );
        assert_eq!(
            arrived
                .iter()
                .map(|a| a.record().clone())
                .collect::<Vec<_>>(),
            read_today
        );
    }

    #[test]
    fn a_record_this_machine_wrote_is_stored_as_this_build_writes_it() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let record = FactoryRecord {
            owner,
            version: 1,
            body: account(owner),
        };
        store
            .apply_factory_batch(std::slice::from_ref(&record), owner, |_| {}, |_| {})
            .unwrap();
        assert_eq!(
            stored(&store, "account"),
            serde_json::to_value(&record).unwrap()
        );
        assert_eq!(ToStore::record(&record), &record);
    }
}

#[cfg(test)]
mod schedule_trail {
    use foundry_proto::away::{ScheduleEvent, TrailEvent};
    use foundry_proto::factory::{FactoryBody, FactoryRecord};
    use foundry_proto::ids::{MachineId, ScheduleId};
    use foundry_proto::settings::OnLimit;
    use foundry_proto::units::EpochMs;
    use rusqlite::params;
    use tempfile::TempDir;

    use crate::store::Store;

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn put(
        store: &mut Store,
        owner: MachineId,
        version: u64,
        (schedule, slot): (ScheduleId, u64),
        at: u64,
        event: TrailEvent,
    ) {
        let record = FactoryRecord {
            owner,
            version,
            body: FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule,
                slot: EpochMs(slot),
                at: EpochMs(at),
                event,
            }),
        };
        store.apply_factory(&record, owner).unwrap();
    }

    fn fired() -> TrailEvent {
        TrailEvent::Fired {
            name: "nightly-deps".into(),
        }
    }

    fn over() -> TrailEvent {
        TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        }
    }

    fn spoil(store: &Store, schedule: ScheduleId, slot: u64, owner: MachineId, record: &str) {
        let changed = store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('schedule_event', ?1, ?2, 1, ?3)",
                params![
                    format!("{schedule}/{slot}/{owner}/1"),
                    owner.to_string(),
                    record
                ],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    fn read(events: &[crate::store::factory::StoredScheduleEvent]) -> Vec<(ScheduleId, u64, u64)> {
        events
            .iter()
            .map(|e| (e.body.schedule, e.body.slot.0, e.version))
            .collect()
    }

    #[test]
    fn a_row_of_a_slot_this_build_cannot_read_is_left_out_by_the_limit_reads_and_fails_slot_events()
    {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let schedule = ScheduleId::random();
        put(&mut store, owner, 1, (schedule, 1_000), 2_000, fired());
        put(&mut store, owner, 2, (schedule, 1_000), 3_000, over());
        let later = format!(
            r#"{{"owner":"{owner}","version":1,"kind":"schedule_event","body":{{"schedule":"{schedule}","slot":1000,"at":"later","event":{{"event":"over_limit","action":"stop","limit_minutes":120}}}}}}"#
        );
        spoil(&store, schedule, 1_000, MachineId::random(), &later);
        spoil(&store, schedule, 1_000, MachineId::random(), "not a record");
        let want = [(schedule, 1_000, 1), (schedule, 1_000, 2)];
        assert_eq!(
            read(
                &store
                    .readable_slot_events(schedule, EpochMs(1_000))
                    .unwrap()
            ),
            want
        );
        assert!(store.slot_events(schedule, EpochMs(1_000)).is_err());
        assert_eq!(
            read(&store.over_limit_trails_since(EpochMs(0)).unwrap()),
            want
        );
    }

    #[test]
    fn an_over_limit_row_whose_schedule_or_slot_has_another_json_type_is_left_out_and_the_rest_read()
     {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let schedule = ScheduleId::random();
        put(&mut store, owner, 1, (schedule, 1_000), 2_000, fired());
        put(&mut store, owner, 2, (schedule, 1_000), 3_000, over());
        let event = r#"{"event":"over_limit","action":"stop","limit_minutes":120}"#;
        for (n, (schedule_json, slot_json)) in [
            (
                format!("\"{}\"", ScheduleId::random()),
                "\"1000\"".to_owned(),
            ),
            ("5".to_owned(), "1000".to_owned()),
            (format!("\"{}\"", ScheduleId::random()), "1e300".to_owned()),
            (format!("\"{}\"", ScheduleId::random()), "-5".to_owned()),
            ("null".to_owned(), "1000".to_owned()),
            (
                format!("\"{}\"", ScheduleId::random()),
                "9223372036854775808".to_owned(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let stranger = MachineId::random();
            let record = format!(
                r#"{{"owner":"{stranger}","version":1,"kind":"schedule_event","body":{{"schedule":{schedule_json},"slot":{slot_json},"at":4000,"event":{event}}}}}"#
            );
            spoil(&store, ScheduleId::random(), n as u64, stranger, &record);
        }
        assert_eq!(
            read(&store.over_limit_trails_since(EpochMs(0)).unwrap()),
            [(schedule, 1_000, 1), (schedule, 1_000, 2)]
        );
    }

    #[test]
    fn a_row_the_trail_reads_cannot_read_or_place_is_warned_of_once_with_its_id() {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let schedule = ScheduleId::random();
        put(&mut store, owner, 1, (schedule, 1_000), 2_000, fired());
        put(&mut store, owner, 2, (schedule, 1_000), 3_000, over());
        let (unreadable, misplaced) = (MachineId::random(), MachineId::random());
        spoil(&store, schedule, 1_000, unreadable, "not a record");
        let elsewhere = ScheduleId::random();
        let record = format!(
            r#"{{"owner":"{misplaced}","version":1,"kind":"schedule_event","body":{{"schedule":5,"slot":1000,"at":4000,"event":{{"event":"over_limit","action":"stop","limit_minutes":120}}}}}}"#
        );
        spoil(&store, elsewhere, 7, misplaced, &record);
        let want = [(schedule, 1_000, 1), (schedule, 1_000, 2)];

        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        for _ in 0..2 {
            assert_eq!(
                read(&store.over_limit_trails_since(EpochMs(0)).unwrap()),
                want
            );
            assert_eq!(
                read(
                    &store
                        .readable_slot_events(schedule, EpochMs(1_000))
                        .unwrap()
                ),
                want
            );
        }
        drop(_capture);

        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        let unreadable_id = format!("{schedule}/1000/{unreadable}/1");
        let misplaced_id = format!("{elsewhere}/7/{misplaced}/1");
        assert_eq!(
            warnings
                .iter()
                .filter(|line| line.contains(&unreadable_id))
                .count(),
            1,
            "{warnings:?}"
        );
        assert_eq!(
            warnings
                .iter()
                .filter(|line| line.contains(&misplaced_id))
                .count(),
            1,
            "{warnings:?}"
        );
    }

    #[test]
    fn over_limit_trails_since_reads_each_whole_slot_with_an_over_limit_after_from_and_no_other_slot()
     {
        let (_dir, mut store) = open();
        let owner = MachineId::random();
        let (x, y) = (ScheduleId::random(), ScheduleId::random());
        put(&mut store, owner, 1, (x, 1_000), 100, fired());
        put(&mut store, owner, 2, (x, 1_000), 6_000, over());
        put(&mut store, owner, 3, (x, 2_000), 200, fired());
        put(&mut store, owner, 4, (x, 2_000), 300, over());
        put(&mut store, owner, 5, (y, 1_000), 7_000, fired());
        put(
            &mut store,
            owner,
            6,
            (y, 1_000),
            8_000,
            TrailEvent::Prompted,
        );
        assert_eq!(
            read(&store.over_limit_trails_since(EpochMs(5_000)).unwrap()),
            [(x, 1_000, 1), (x, 1_000, 2)]
        );
        assert_eq!(
            read(&store.over_limit_trails_since(EpochMs(9_000)).unwrap()),
            []
        );
    }
}

#[cfg(test)]
mod director_thread {
    use foundry_proto::director_thread::{
        DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId, DirectorSaved,
    };
    use foundry_proto::factory::{FactoryBody, FactoryRecord};
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::Stamp;
    use tempfile::TempDir;
    use uuid::Uuid;

    use crate::store::{Applied, Op, Store, StoreError};

    fn machine(id: u128) -> MachineId {
        MachineId(Uuid::from_u128(id))
    }

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn event(place: Stamp, text: &str) -> FactoryBody {
        FactoryBody::DirectorEvent(DirectorEvent {
            place,
            at: "2026-12-22T09:00:00.000Z".into(),
            project: None,
            issue: None,
            run: None,
            event: DirectorEventKind::DraftMade,
            text: text.into(),
            work: None,
        })
    }

    fn message(place: Stamp) -> FactoryBody {
        FactoryBody::DirectorMessage(DirectorMessage {
            id: DirectorMessageId(Uuid::from_u128(u128::from(place.seq))),
            place,
            at: "2026-12-22T09:00:00.000Z".into(),
            text: "Why?".into(),
        })
    }

    fn record(owner: MachineId, version: u64, body: FactoryBody) -> FactoryRecord {
        FactoryRecord {
            owner,
            version,
            body,
        }
    }

    fn places(store: &Store) -> Vec<(u64, MachineId)> {
        store
            .director_thread()
            .unwrap()
            .iter()
            .map(|body| body.place().unwrap())
            .map(|place| (place.seq, place.by))
            .collect()
    }

    fn held(store: &Store) -> i64 {
        store
            .db
            .conn()
            .query_row("SELECT COUNT(*) FROM factory_records", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn the_learnings_saved_are_read_apart_from_the_thread() {
        let (_dir, mut store) = open();
        let (me, peer) = (machine(1), machine(2));
        let summary = Stamp { seq: 4, by: peer };
        let saved = |proposal| DirectorSaved { summary, proposal };
        assert_eq!(store.director_saved().unwrap(), []);
        store
            .write_thread_entry(me, |place| event(place, "one"))
            .unwrap();
        store
            .write_own_factory(me, FactoryBody::DirectorSaved(saved(1)))
            .unwrap();
        store
            .apply_factory(&record(peer, 1, FactoryBody::DirectorSaved(saved(0))), peer)
            .unwrap();
        let mut held = store.director_saved().unwrap();
        held.sort_by_key(|saved| saved.proposal);
        assert_eq!(held, [saved(0), saved(1)]);
        assert_eq!(places(&store).len(), 1);
    }

    #[test]
    fn a_saved_learning_this_build_cannot_read_is_left_out() {
        let (_dir, mut store) = open();
        let me = machine(1);
        let saved = DirectorSaved {
            summary: Stamp { seq: 4, by: me },
            proposal: 0,
        };
        store
            .write_own_factory(me, FactoryBody::DirectorSaved(saved))
            .unwrap();
        store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('director_saved', 'x', ?1, 9, '{\"kind\":\"director_saved\"}')",
                [me.to_string()],
            )
            .unwrap();
        assert_eq!(store.director_saved().unwrap(), [saved]);
    }

    #[test]
    fn an_entry_takes_a_count_one_past_every_stamp_held_of_any_kind_and_any_machine() {
        let (_dir, mut store) = open();
        let (me, peer) = (machine(1), machine(2));
        let (first, applied) = store
            .write_thread_entry(me, |place| event(place, "one"))
            .unwrap();
        assert_eq!(
            (first, applied),
            (Stamp { seq: 1, by: me }, Applied::Stored)
        );
        store
            .apply_factory(&record(peer, 1, message(Stamp { seq: 9, by: peer })), peer)
            .unwrap();
        let (second, _) = store
            .write_thread_entry(me, |place| event(place, "two"))
            .unwrap();
        assert_eq!(second, Stamp { seq: 10, by: me });
        let summary = Stamp { seq: 40, by: peer };
        let saved = FactoryBody::DirectorSaved(DirectorSaved {
            summary,
            proposal: 0,
        });
        store.apply_factory(&record(peer, 2, saved), peer).unwrap();
        let (third, _) = store.write_thread_entry(me, message).unwrap();
        assert_eq!(third, Stamp { seq: 41, by: me });
        assert_eq!(places(&store), [(1, me), (9, peer), (10, me), (41, me)]);
    }

    #[test]
    fn a_record_and_the_entry_that_reports_it_are_stored_together_or_not_at_all() {
        let (_dir, mut store) = open();
        let me = machine(1);
        let own = || {
            FactoryBody::DirectorSaved(DirectorSaved {
                summary: Stamp { seq: 3, by: me },
                proposal: 0,
            })
        };
        store.fail(Op::ThreadEntry, 1);
        store
            .write_own_factory_telling(me, own(), |place| event(place, "one"))
            .unwrap_err();
        assert_eq!(held(&store), 0);

        let (version, applied) = store
            .write_own_factory_telling(me, own(), |place| event(place, "one"))
            .unwrap();
        assert_eq!((version, applied), (1, Applied::Stored));
        assert_eq!(held(&store), 2);
        assert_eq!(places(&store), [(4, me)]);
    }

    #[test]
    fn a_record_whose_entry_is_refused_is_not_stored() {
        let (_dir, mut store) = open();
        let (me, peer) = (machine(1), machine(2));
        let own = FactoryBody::DirectorSaved(DirectorSaved {
            summary: Stamp { seq: 3, by: me },
            proposal: 0,
        });
        let refused = store.write_own_factory_telling(me, own, |place| {
            event(
                Stamp {
                    seq: place.seq,
                    by: peer,
                },
                "one",
            )
        });
        assert!(
            matches!(refused, Err(StoreError::ThreadEntry(Applied::NotOwner))),
            "{refused:?}"
        );
        assert_eq!(held(&store), 0);
    }

    #[test]
    fn a_count_used_before_the_thread_was_deleted_is_never_used_again() {
        let (dir, mut store) = open();
        let me = machine(1);
        let peer_dir = tempfile::tempdir().unwrap();
        let mut peer = Store::open(peer_dir.path().join("foundry.db")).unwrap();
        for text in ["one", "two"] {
            store
                .write_thread_entry(me, |place| event(place, text))
                .unwrap();
        }
        let synced = store.factory_since(me, 0, 10).unwrap();
        for record in &synced {
            peer.apply_factory(record, me).unwrap();
        }
        store
            .db
            .conn()
            .execute("DELETE FROM factory_records", [])
            .unwrap();
        drop(store);
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();

        let (third, applied) = store
            .write_thread_entry(me, |place| event(place, "three"))
            .unwrap();
        assert_eq!(
            (third, applied),
            (Stamp { seq: 3, by: me }, Applied::Stored)
        );
        let last = synced.last().unwrap().version;
        for record in store.factory_since(me, last, 10).unwrap() {
            peer.apply_factory(&record, me).unwrap();
        }
        assert_eq!(places(&peer), [(1, me), (2, me), (3, me)]);
    }

    #[test]
    fn a_thread_written_before_its_count_was_kept_goes_on_from_the_rows_held() {
        let (_dir, mut store) = open();
        let me = machine(1);
        store
            .apply_factory(&record(me, 1, event(Stamp { seq: 6, by: me }, "x")), me)
            .unwrap();
        store
            .db
            .conn()
            .execute("DELETE FROM own_thread_count", [])
            .unwrap();
        let (next, _) = store
            .write_thread_entry(me, |place| event(place, "two"))
            .unwrap();
        assert_eq!(next, Stamp { seq: 7, by: me });
    }

    #[test]
    fn the_thread_reads_by_count_and_then_by_machine() {
        let (_dir, mut store) = open();
        let (low, high) = (machine(1), machine(2));
        for (owner, version, seq) in [(high, 1, 2), (low, 1, 10), (low, 2, 2), (high, 2, 1)] {
            let body = event(Stamp { seq, by: owner }, "x");
            store
                .apply_factory(&record(owner, version, body), owner)
                .unwrap();
        }
        assert_eq!(places(&store), [(1, high), (2, low), (2, high), (10, low)]);
    }

    #[test]
    fn an_entry_whose_place_names_another_machine_is_refused() {
        let (_dir, mut store) = open();
        let peer = machine(2);
        let stolen = Stamp {
            seq: 1,
            by: machine(1),
        };
        assert_eq!(
            store
                .apply_factory(&record(peer, 1, event(stolen, "x")), peer)
                .unwrap(),
            Applied::NotOwner
        );
        assert_eq!(places(&store), []);
    }

    #[test]
    fn a_count_sqlite_cannot_hold_is_refused() {
        let (_dir, mut store) = open();
        let peer = machine(2);
        let place = Stamp {
            seq: u64::MAX,
            by: peer,
        };
        assert!(matches!(
            store.apply_factory(&record(peer, 1, event(place, "x")), peer),
            Err(StoreError::TooLarge { what: "place", .. })
        ));
    }

    #[test]
    fn an_entry_this_build_cannot_read_is_left_out_and_still_counted() {
        let (_dir, mut store) = open();
        let (me, peer) = (machine(1), machine(2));
        store
            .apply_factory(
                &record(peer, 1, event(Stamp { seq: 6, by: peer }, "x")),
                peer,
            )
            .unwrap();
        store
            .db
            .conn()
            .execute("UPDATE factory_records SET record = '{}'", [])
            .unwrap();
        assert_eq!(places(&store), []);
        let (next, _) = store
            .write_thread_entry(me, |place| event(place, "two"))
            .unwrap();
        assert_eq!(next.seq, 7);
        assert_eq!(places(&store), [(7, me)]);
    }
}

#[cfg(test)]
mod settle_from_foundry {
    use foundry_proto::factory::{CouncilSettleRecord, FactoryBody, FactoryRecord, RunId};
    use foundry_proto::ids::MachineId;
    use tempfile::TempDir;

    use crate::store::{Applied, Store};

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn settle(repo: &str, issue: u64, attempt: u32, finding: &str) -> CouncilSettleRecord {
        CouncilSettleRecord {
            run: RunId::new(repo, issue, attempt).unwrap(),
            repo: repo.to_owned(),
            pr: 41,
            finding: finding.to_owned(),
            reason: "out of scope".to_owned(),
            ms: 1,
        }
    }

    fn read(store: &Store, repo: &str, issue: u64) -> Vec<(String, String)> {
        store
            .council_settles_of_issue(repo, issue.into())
            .unwrap()
            .into_iter()
            .map(|settle| (settle.run.to_string(), settle.finding))
            .collect()
    }

    #[test]
    fn an_issues_settles_are_read_across_its_attempts_and_no_other_issues_or_repos() {
        let (_dir, mut store) = open();
        let me = MachineId::random();
        for settle in [
            settle("acme/app", 7, 2, "c2"),
            settle("acme/app", 7, 1, "c1"),
            settle("acme/app", 70, 1, "c3"),
            settle("acme/app", 8, 1, "c4"),
            settle("acme/apps", 7, 1, "c5"),
        ] {
            let (_, applied) = store
                .write_own_factory(me, FactoryBody::CouncilSettle(settle))
                .unwrap();
            assert_eq!(applied, Applied::Stored);
        }
        let expected = [("acme__app__7__2", "c2"), ("acme__app__7__1", "c1")]
            .map(|(run, finding)| (run.to_owned(), finding.to_owned()));
        assert_eq!(read(&store, "acme/app", 7), expected);
        assert_eq!(read(&store, "ACME/App", 7), expected);
        assert_eq!(read(&store, "acme/app", 9), []);
        assert_eq!(read(&store, "not a repo", 7), []);
    }

    #[test]
    fn two_machines_settles_of_one_finding_are_both_kept() {
        let (_dir, mut store) = open();
        for owner in [MachineId::random(), MachineId::random()] {
            let record = FactoryRecord {
                owner,
                version: 1,
                body: FactoryBody::CouncilSettle(settle("acme/app", 7, 1, "c1")),
            };
            assert_eq!(
                store.apply_factory(&record, owner).unwrap(),
                Applied::Stored
            );
        }
        assert_eq!(read(&store, "acme/app", 7).len(), 2);
    }
}

#[cfg(test)]
mod hand_off {
    use foundry_proto::director_thread::{
        CloseReason, DirectorAct, DirectorAction, DirectorActionState, DirectorAnswer,
        DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId, DirectorReply,
        DirectorSaved, DirectorSummary, DirectorWork,
    };
    use foundry_proto::factory::{FactoryBody, FactoryRecord, IssueKey, RunEvent, RunId};
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::Stamp;
    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::counted;
    use crate::store::{Applied, Store};

    const AT: &str = "2026-12-22T09:00:00.000Z";

    fn machine(id: u128) -> MachineId {
        MachineId(Uuid::from_u128(id))
    }

    fn place(seq: u64, by: u128) -> Stamp {
        Stamp {
            seq,
            by: machine(by),
        }
    }

    fn asked(id: u128) -> DirectorMessageId {
        DirectorMessageId(Uuid::from_u128(id))
    }

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    fn event(place: Stamp) -> FactoryBody {
        FactoryBody::DirectorEvent(DirectorEvent {
            place,
            at: AT.into(),
            project: None,
            issue: None,
            run: None,
            event: DirectorEventKind::DraftMade,
            text: "the secret of a draft".into(),
            work: Some(DirectorWork {
                machine: place.by,
                transcript: "/transcripts/draft.jsonl".into(),
                turn: None,
            }),
        })
    }

    fn message(place: Stamp, id: u128) -> FactoryBody {
        FactoryBody::DirectorMessage(DirectorMessage {
            id: asked(id),
            place,
            at: AT.into(),
            text: "the secret of a message".into(),
        })
    }

    fn reply(place: Stamp, id: u128) -> FactoryBody {
        FactoryBody::DirectorReply(DirectorReply {
            message: asked(id),
            place,
            at: AT.into(),
            answer: DirectorAnswer::Answered {
                text: "the secret of a reply".into(),
            },
            work: Some(DirectorWork {
                machine: place.by,
                transcript: "/transcripts/the secret of a reply.jsonl".into(),
                turn: Some(asked(id)),
            }),
            actions: Vec::new(),
            left: 0,
            follow_up: false,
        })
    }

    fn action(reply: Stamp, id: u128, state: DirectorActionState) -> FactoryBody {
        FactoryBody::DirectorAction(DirectorAction {
            message: asked(id),
            reply,
            index: 0,
            at: AT.into(),
            act: DirectorAct::NotTaken {
                name: "merge".into(),
                reason: "the secret of an action".into(),
            },
            before: Some("the secret before an action".into()),
            releases: vec!["the secret/released#3".into()],
            state,
        })
    }

    mod director_acts {
        use super::*;

        #[test]
        fn an_action_is_replaced_by_its_result_and_kept_apart_from_another_machines_copy() {
            let (_dir, mut store) = open();
            let at = place(3, 1);
            put(&mut store, 1, 1, action(at, 7, DirectorActionState::Asked));
            put(&mut store, 2, 1, action(at, 7, DirectorActionState::Asked));
            put(&mut store, 1, 2, action(at, 7, DirectorActionState::Done));
            let states: Vec<_> = store
                .director_actions()
                .unwrap()
                .into_iter()
                .map(|action| action.state)
                .collect();
            assert_eq!(
                states,
                [DirectorActionState::Asked, DirectorActionState::Done]
            );
        }

        #[test]
        fn an_action_goes_with_the_message_a_summary_lists_and_leaves_none_of_its_text() {
            let (_dir, mut store) = open();
            put(&mut store, 1, 1, message(place(1, 1), 7));
            put(&mut store, 1, 2, reply(place(2, 1), 7));
            put(
                &mut store,
                1,
                3,
                action(place(2, 1), 7, DirectorActionState::Done),
            );
            put(
                &mut store,
                1,
                4,
                action(place(9, 1), 8, DirectorActionState::Done),
            );
            put(
                &mut store,
                3,
                1,
                action(place(2, 1), 7, DirectorActionState::Asked),
            );
            put(
                &mut store,
                2,
                1,
                summary(place(3, 2), vec![place(1, 1), place(2, 1)]),
            );
            let kept: Vec<_> = store
                .director_actions()
                .unwrap()
                .into_iter()
                .map(|action| action.message)
                .collect();
            assert_eq!(kept, [asked(8)]);

            put(
                &mut store,
                3,
                2,
                action(place(2, 1), 7, DirectorActionState::Done),
            );
            assert_eq!(store.director_actions().unwrap().len(), 1);
        }

        #[test]
        fn the_install_guides_command_takes_the_actions_out_and_keeps_the_replies() {
            let guide = include_str!("../../../../docs/install.md");
            let command = guide
                .lines()
                .find(|line| line.contains("json_remove"))
                .and_then(|line| line.split('"').nth(1))
                .unwrap();
            let (_dir, mut store) = open();
            put(&mut store, 1, 1, message(place(1, 1), 7));
            let FactoryBody::DirectorReply(plain) = reply(place(2, 1), 7) else {
                unreachable!()
            };
            let acted = DirectorReply {
                actions: vec![DirectorAct::Unknown],
                left: 2,
                ..plain.clone()
            };
            put(&mut store, 1, 2, FactoryBody::DirectorReply(acted));
            put(
                &mut store,
                1,
                3,
                action(place(2, 1), 7, DirectorActionState::Done),
            );
            store.db.conn().execute_batch(command).unwrap();
            assert_eq!(store.director_actions().unwrap(), []);
            assert_eq!(
                store.director_thread().unwrap(),
                [message(place(1, 1), 7), FactoryBody::DirectorReply(plain)]
            );
        }

        fn comment(reply: Stamp, id: u128, state: DirectorActionState) -> FactoryBody {
            let FactoryBody::DirectorAction(plain) = action(reply, id, state) else {
                unreachable!()
            };
            FactoryBody::DirectorAction(DirectorAction {
                act: DirectorAct::Comment {
                    repo: "original-solutions/foundry".into(),
                    issue: 12.into(),
                    text: "Keep the old name.".into(),
                },
                ..plain
            })
        }

        #[test]
        fn a_comment_is_kept_when_a_summary_covers_its_message_so_a_later_build_still_reads_it() {
            let (_dir, mut store) = open();
            put(&mut store, 1, 1, message(place(1, 1), 7));
            put(&mut store, 1, 2, reply(place(2, 1), 7));
            let first = comment(place(2, 1), 7, DirectorActionState::Done);
            put(&mut store, 1, 3, first.clone());
            put(&mut store, 1, 4, message(place(9, 1), 9));
            put(
                &mut store,
                2,
                1,
                summary(place(3, 2), vec![place(1, 1), place(2, 1)]),
            );
            let late = comment(place(2, 1), 7, DirectorActionState::Asked);
            put(&mut store, 3, 1, late.clone());
            let kept: Vec<_> = store
                .director_actions()
                .unwrap()
                .into_iter()
                .map(FactoryBody::DirectorAction)
                .collect();
            assert_eq!(kept, [late, first]);
        }

        const FOUNDRY: &str = "original-solutions/foundry";

        fn acted(
            reply: Stamp,
            index: u32,
            act: DirectorAct,
            state: DirectorActionState,
        ) -> FactoryBody {
            let FactoryBody::DirectorAction(plain) = action(reply, 7, state) else {
                unreachable!()
            };
            FactoryBody::DirectorAction(DirectorAction {
                index,
                act,
                ..plain
            })
        }

        fn comment_on(repo: &str, issue: IssueKey) -> DirectorAct {
            DirectorAct::Comment {
                repo: repo.into(),
                issue,
                text: "Keep the old name.".into(),
            }
        }

        fn close_of(repo: &str, issue: IssueKey) -> DirectorAct {
            DirectorAct::Close {
                repo: repo.into(),
                issue,
                reason: CloseReason::NotNeeded,
                other: None,
                why: Some("It was built.".into()),
            }
        }

        fn ended(issue: u64, event: &str, reason: &str) -> FactoryBody {
            FactoryBody::RunEvent(RunEvent {
                run: RunId::new(FOUNDRY, issue, 1).unwrap(),
                generation: 1,
                ts: AT.into(),
                ms: 1,
                event: event.into(),
                data: json!({}),
                cause: Some(json!({ "step": "poll", "reason": reason })),
            })
        }

        fn texts(store: &Store) -> usize {
            stored_text(store).matches("Keep the old name.").count()
        }

        #[test]
        fn the_actions_on_an_issue_are_read_without_reading_any_other() {
            let (_dir, mut store) = open();
            let linear: IssueKey = "ENG-12".parse().unwrap();
            let done = DirectorActionState::Done;
            let mine = acted(
                place(1, 1),
                0,
                comment_on("Original-Solutions/Foundry", 12.into()),
                done.clone(),
            );
            let asked = acted(
                place(1, 1),
                0,
                comment_on(FOUNDRY, 12.into()),
                DirectorActionState::Asked,
            );
            let keyed = acted(place(2, 1), 0, comment_on(FOUNDRY, linear), done.clone());
            put(&mut store, 1, 1, mine.clone());
            put(&mut store, 2, 2, asked.clone());
            put(&mut store, 1, 3, keyed.clone());
            put(
                &mut store,
                1,
                4,
                acted(
                    place(3, 1),
                    0,
                    comment_on(FOUNDRY, 120.into()),
                    done.clone(),
                ),
            );
            put(
                &mut store,
                1,
                5,
                acted(
                    place(4, 1),
                    0,
                    comment_on("other/foundry", 12.into()),
                    done.clone(),
                ),
            );
            put(&mut store, 1, 6, action(place(5, 1), 8, done));
            store
                .db
                .conn()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record)
                     VALUES ('director_action', 'bad', ?1, 7, 'not json')",
                    [machine(1).to_string()],
                )
                .unwrap();
            let before = counted::read();
            let on = |repo: &str, issue| -> Vec<_> {
                store
                    .director_actions_on(repo, issue)
                    .unwrap()
                    .into_iter()
                    .map(FactoryBody::DirectorAction)
                    .collect()
            };
            assert_eq!(on("original-solutions/FOUNDRY", 12.into()), [mine, asked]);
            assert_eq!(counted::read() - before, 2);
            assert_eq!(on(FOUNDRY, linear), [keyed]);
            assert_eq!(on(FOUNDRY, 1.into()), []);
        }

        #[test]
        fn a_covered_comment_goes_once_a_later_close_of_its_issue_is_done() {
            let done = DirectorActionState::Done;
            let close = |at, index, repo: &str, issue: u64, state| {
                acted(at, index, close_of(repo, issue.into()), state)
            };
            for (name, record, kept) in [
                (
                    "closed",
                    close(
                        place(5, 1),
                        0,
                        "Original-Solutions/Foundry",
                        12,
                        done.clone(),
                    ),
                    0,
                ),
                (
                    "closed in the same reply",
                    close(place(2, 1), 2, FOUNDRY, 12, done.clone()),
                    0,
                ),
                (
                    "closed before in the same reply",
                    close(place(2, 1), 0, FOUNDRY, 12, done.clone()),
                    1,
                ),
                (
                    "closed before",
                    close(place(1, 1), 0, FOUNDRY, 12, done.clone()),
                    1,
                ),
                (
                    "not known closed",
                    close(place(5, 1), 0, FOUNDRY, 12, DirectorActionState::Asked),
                    1,
                ),
                (
                    "another issue",
                    close(place(5, 1), 0, FOUNDRY, 13, done.clone()),
                    1,
                ),
                (
                    "another repo",
                    close(place(5, 1), 0, "other/foundry", 12, done.clone()),
                    1,
                ),
            ] {
                let (_dir, mut store) = open();
                let said = acted(place(2, 1), 1, comment_on(FOUNDRY, 12.into()), done.clone());
                put(&mut store, 1, 1, said);
                put(&mut store, 1, 2, record);
                put(&mut store, 1, 3, message(place(9, 1), 9));
                assert_eq!(texts(&store), 1, "{name}, uncovered");
                put(
                    &mut store,
                    2,
                    1,
                    summary(place(10, 2), vec![place(2, 1), place(5, 1)]),
                );
                assert_eq!(texts(&store), kept, "{name}");
            }
        }

        #[test]
        fn a_covered_comment_goes_once_a_later_run_ended_because_its_issue_was_closed() {
            for (name, by, version, body, kept) in [
                ("closed", 1, 5, ended(12, "finished", "issue-closed"), 0),
                (
                    "closed before",
                    1,
                    1,
                    ended(12, "finished", "issue-closed"),
                    1,
                ),
                (
                    "another machine's count",
                    4,
                    5,
                    ended(12, "finished", "issue-closed"),
                    1,
                ),
                (
                    "another issue",
                    1,
                    5,
                    ended(120, "finished", "issue-closed"),
                    1,
                ),
                (
                    "merged",
                    1,
                    5,
                    ended(12, "finished", "pull-request-ended"),
                    1,
                ),
                ("not ended", 1, 5, ended(12, "stopping", "issue-closed"), 1),
            ] {
                let (_dir, mut store) = open();
                let said = acted(
                    place(2, 1),
                    0,
                    comment_on(FOUNDRY, 12.into()),
                    DirectorActionState::Done,
                );
                if version == 1 {
                    put(&mut store, by, version, body);
                    put(&mut store, 1, 3, said);
                } else {
                    put(&mut store, 1, 3, said);
                    put(&mut store, by, version, body);
                }
                put(&mut store, 1, 6, message(place(9, 1), 9));
                assert_eq!(texts(&store), 1, "{name}, uncovered");
                put(&mut store, 2, 1, summary(place(10, 2), vec![place(2, 1)]));
                assert_eq!(texts(&store), kept, "{name}");
            }
        }

        #[test]
        fn a_covered_comment_whose_issue_closes_later_goes_with_the_next_summary() {
            let (_dir, mut store) = open();
            let done = DirectorActionState::Done;
            put(
                &mut store,
                1,
                1,
                acted(place(2, 1), 0, comment_on(FOUNDRY, 12.into()), done.clone()),
            );
            put(&mut store, 2, 1, summary(place(3, 2), vec![place(2, 1)]));
            put(
                &mut store,
                1,
                2,
                acted(place(5, 1), 0, close_of(FOUNDRY, 12.into()), done),
            );
            put(&mut store, 1, 3, message(place(9, 1), 9));
            assert_eq!(texts(&store), 1);
            put(&mut store, 2, 2, summary(place(10, 2), vec![place(5, 1)]));
            assert_eq!(texts(&store), 0);
        }

        #[test]
        fn a_covered_comment_that_arrives_after_its_issue_closed_is_not_stored() {
            let (_dir, mut store) = open();
            let done = DirectorActionState::Done;
            put(
                &mut store,
                1,
                1,
                acted(place(5, 1), 0, close_of(FOUNDRY, 12.into()), done.clone()),
            );
            put(&mut store, 2, 1, summary(place(6, 2), vec![place(2, 1)]));
            put(&mut store, 3, 1, message(place(9, 3), 9));
            put(
                &mut store,
                3,
                2,
                acted(place(2, 1), 0, comment_on(FOUNDRY, 12.into()), done),
            );
            assert_eq!(texts(&store), 0);
        }

        #[test]
        fn the_store_and_the_ledger_name_an_issues_closing_alike() {
            use crate::factory::ledger::events::{causes, names};
            assert_eq!(super::super::FINISHED, names::FINISHED);
            assert_eq!(super::super::ISSUE_CLOSED, causes::ISSUE_CLOSED);
        }

        #[test]
        fn a_covered_actions_text_is_not_stored() {
            let (_dir, mut store) = open();
            put(&mut store, 1, 1, message(place(1, 1), 7));
            put(
                &mut store,
                3,
                1,
                action(place(2, 1), 7, DirectorActionState::Asked),
            );
            put(&mut store, 2, 1, summary(place(3, 2), vec![place(1, 1)]));
            put(
                &mut store,
                3,
                2,
                action(place(2, 1), 7, DirectorActionState::Done),
            );
            assert!(
                !stored_text(&store).contains("the secret"),
                "{}",
                stored_text(&store)
            );
        }
    }

    fn summary(place: Stamp, covers: Vec<Stamp>) -> FactoryBody {
        FactoryBody::DirectorSummary(DirectorSummary {
            place,
            at: AT.into(),
            text: "What happened.".into(),
            learnings: vec![],
            covers,
        })
    }

    fn put(store: &mut Store, by: u128, version: u64, body: FactoryBody) -> Applied {
        let owner = machine(by);
        let record = FactoryRecord {
            owner,
            version,
            body,
        };
        store.apply_factory(&record, owner).unwrap()
    }

    fn places(store: &Store) -> Vec<Stamp> {
        store
            .director_thread()
            .unwrap()
            .iter()
            .map(|body| body.place().unwrap())
            .collect()
    }

    fn stored_text(store: &Store) -> String {
        store
            .db
            .conn()
            .query_row(
                "SELECT GROUP_CONCAT(record, ' ') FROM factory_records",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn rows(store: &Store) -> i64 {
        store
            .db
            .conn()
            .query_row("SELECT COUNT(*) FROM factory_records", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn an_event_a_stored_summary_lists_is_discarded_and_every_other_is_kept() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, event(place(1, 1)));
        put(&mut store, 1, 2, event(place(2, 1)));
        put(&mut store, 1, 3, event(place(3, 1)));
        put(
            &mut store,
            1,
            4,
            summary(place(4, 1), vec![place(1, 1), place(3, 1)]),
        );

        assert_eq!(places(&store), [place(2, 1), place(4, 1)]);
        assert_eq!(rows(&store), 2);
    }

    #[test]
    fn nothing_is_discarded_before_a_stored_summary_lists_it() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, event(place(1, 1)));
        put(&mut store, 1, 2, summary(place(2, 1), vec![]));
        assert_eq!(places(&store), [place(1, 1), place(2, 1)]);
        assert!(stored_text(&store).contains("the secret of a draft"));
    }

    #[test]
    fn a_waiting_message_and_an_event_from_the_far_side_of_a_split_are_kept_whatever_their_count() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, message(place(1, 1), 7));
        put(&mut store, 1, 2, event(place(5, 1)));
        put(&mut store, 2, 1, event(place(2, 2)));
        put(&mut store, 1, 3, summary(place(6, 1), vec![place(5, 1)]));
        assert_eq!(places(&store), [place(1, 1), place(2, 2), place(6, 1)]);
        assert_eq!(put(&mut store, 3, 1, event(place(3, 3))), Applied::Stored);
        assert_eq!(
            places(&store),
            [place(1, 1), place(2, 2), place(3, 3), place(6, 1)]
        );
    }

    #[test]
    fn a_listed_event_that_arrives_later_is_refused_and_its_text_is_not_stored() {
        let (_dir, mut store) = open();
        put(
            &mut store,
            1,
            1,
            summary(place(9, 1), vec![place(1, 2), place(2, 2), place(3, 2)]),
        );
        assert_eq!(put(&mut store, 2, 1, event(place(1, 2))), Applied::Stale);
        assert_eq!(
            put(&mut store, 2, 2, message(place(2, 2), 7)),
            Applied::Stale
        );
        assert_eq!(put(&mut store, 2, 3, reply(place(3, 2), 7)), Applied::Stale);
        assert_eq!(places(&store), [place(9, 1)]);
        let text = stored_text(&store);
        assert!(!text.contains("the secret of"), "{text}");
    }

    #[test]
    fn a_batch_that_brings_a_summary_and_the_events_it_lists_leaves_only_the_summary() {
        let (_dir, mut store) = open();
        let owner = machine(1);
        let bodies = [
            event(place(1, 1)),
            summary(place(3, 1), vec![place(1, 1), place(2, 1)]),
            event(place(2, 1)),
            event(place(4, 1)),
        ];
        let records: Vec<FactoryRecord> = (1..)
            .zip(bodies)
            .map(|(version, body)| FactoryRecord {
                owner,
                version,
                body,
            })
            .collect();
        let mut stored = Vec::new();
        store
            .apply_factory_batch(
                &records,
                owner,
                |record| stored.push(record.version),
                |_| panic!("every record is its owner's"),
            )
            .unwrap();
        assert_eq!(stored, [1, 2, 4]);
        assert_eq!(places(&store), [place(3, 1), place(4, 1)]);
    }

    #[test]
    fn discarding_a_machines_newest_record_keeps_the_version_its_hello_names_and_none_of_its_text()
    {
        let (_dir, mut store) = open();
        put(&mut store, 2, 4, event(place(1, 2)));
        put(&mut store, 2, 5, event(place(2, 2)));
        put(
            &mut store,
            1,
            1,
            summary(place(3, 1), vec![place(1, 2), place(2, 2)]),
        );
        assert_eq!(
            store.factory_versions().unwrap(),
            [(machine(1), 1), (machine(2), 5)].into()
        );
        assert_eq!(
            store
                .factory_since(machine(2), 0, 10)
                .unwrap()
                .iter()
                .map(|record| record.version)
                .collect::<Vec<_>>(),
            [5]
        );
        assert_eq!(places(&store), [place(3, 1)]);
        let text = stored_text(&store);
        assert!(!text.contains("the secret of"), "{text}");
        assert!(!text.contains("draft.jsonl"), "{text}");

        put(&mut store, 2, 6, event(place(4, 2)));
        put(&mut store, 1, 2, summary(place(5, 1), vec![place(4, 2)]));
        assert_eq!(rows(&store), 3);
        assert_eq!(store.factory_versions().unwrap()[&machine(2)], 6);
    }

    #[test]
    fn a_reply_already_held_that_names_a_listed_message_is_dropped_with_it() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, message(place(1, 1), 7));
        put(&mut store, 1, 2, reply(place(2, 1), 7));
        put(&mut store, 2, 1, reply(place(3, 2), 7));
        put(&mut store, 2, 2, reply(place(4, 2), 8));
        put(
            &mut store,
            1,
            3,
            summary(place(5, 1), vec![place(1, 1), place(2, 1)]),
        );
        assert_eq!(places(&store), [place(4, 2), place(5, 1)]);
        assert!(!stored_text(&store).contains("the secret of a message"));
    }

    #[test]
    fn a_competing_reply_that_is_its_machines_newest_record_is_dropped_too() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, message(place(1, 1), 7));
        put(&mut store, 1, 2, reply(place(2, 1), 7));
        put(&mut store, 2, 1, reply(place(3, 2), 7));
        put(
            &mut store,
            1,
            3,
            summary(place(5, 1), vec![place(1, 1), place(2, 1)]),
        );
        assert_eq!(places(&store), [place(5, 1)]);
        assert_eq!(store.factory_versions().unwrap()[&machine(2)], 1);
        assert!(!stored_text(&store).contains("the secret of"));
    }

    #[test]
    fn a_reply_that_names_a_listed_message_and_arrives_later_is_dropped() {
        let covers = || vec![place(1, 1), place(2, 1)];
        let (_dir, mut held_it) = open();
        put(&mut held_it, 1, 1, message(place(1, 1), 7));
        put(&mut held_it, 1, 2, reply(place(2, 1), 7));
        put(&mut held_it, 1, 3, summary(place(3, 1), covers()));
        let (_dir, mut never_held_it) = open();
        put(&mut never_held_it, 1, 3, summary(place(3, 1), covers()));
        put(&mut never_held_it, 1, 1, message(place(1, 1), 7));

        for mut store in [held_it, never_held_it] {
            assert_eq!(put(&mut store, 2, 1, reply(place(9, 2), 7)), Applied::Stale);
            assert_eq!(
                put(&mut store, 2, 2, reply(place(10, 2), 8)),
                Applied::Stored
            );
            assert_eq!(places(&store), [place(3, 1), place(10, 2)]);
        }
    }

    #[test]
    fn a_message_that_arrives_after_the_competing_reply_and_the_summary_drops_that_reply() {
        let (_dir, mut store) = open();
        put(&mut store, 2, 1, reply(place(3, 2), 7));
        put(
            &mut store,
            1,
            3,
            summary(place(4, 1), vec![place(1, 1), place(2, 1)]),
        );
        assert_eq!(places(&store), [place(3, 2), place(4, 1)]);
        put(&mut store, 1, 1, message(place(1, 1), 7));
        assert_eq!(places(&store), [place(4, 1)]);
        assert!(!stored_text(&store).contains("the secret of"));
    }

    fn left_by_an_older_build(store: &Store, by: u128, version: u64, body: FactoryBody) {
        let record = FactoryRecord {
            owner: machine(by),
            version,
            body,
        };
        let key = record.key();
        store
            .db
            .conn()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (kind, id) DO UPDATE SET version = ?4, record = ?5",
                rusqlite::params![
                    key.kind,
                    key.id,
                    record.owner.to_string(),
                    i64::try_from(version).unwrap(),
                    serde_json::to_string(&record).unwrap()
                ],
            )
            .unwrap();
    }

    #[test]
    fn refusing_a_machines_newest_records_keeps_the_version_its_hello_names_and_none_of_their_text()
    {
        let (_dir, mut store) = open();
        put(
            &mut store,
            1,
            1,
            summary(
                place(9, 1),
                vec![place(1, 2), place(2, 2), place(3, 2), place(4, 2)],
            ),
        );
        let refused = [
            event(place(1, 2)),
            event(place(2, 2)),
            reply(place(3, 2), 7),
            event(place(4, 2)),
        ];
        for (version, body) in (4..).zip(refused) {
            assert_eq!(put(&mut store, 2, version, body), Applied::Stale);
            assert_eq!(store.factory_versions().unwrap()[&machine(2)], version);
            assert_eq!(rows(&store), 2);
        }
        assert_eq!(places(&store), [place(9, 1)]);
        let text = stored_text(&store);
        assert!(!text.contains("the secret of"), "{text}");

        assert_eq!(put(&mut store, 2, 8, event(place(5, 2))), Applied::Stored);
        assert_eq!(put(&mut store, 2, 7, event(place(4, 2))), Applied::Stale);
        assert_eq!(places(&store), [place(5, 2), place(9, 1)]);
    }

    #[test]
    fn a_refused_record_older_than_one_its_machine_already_has_here_leaves_no_row() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, summary(place(9, 1), vec![place(1, 2)]));
        put(&mut store, 2, 5, event(place(2, 2)));
        assert_eq!(put(&mut store, 2, 4, event(place(1, 2))), Applied::Stale);
        assert_eq!(rows(&store), 2);
        assert_eq!(store.factory_versions().unwrap()[&machine(2)], 5);
    }

    #[test]
    fn what_a_summary_an_older_build_stored_lists_goes_at_the_next_thread_record() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, event(place(1, 1)));
        put(&mut store, 1, 2, message(place(2, 1), 7));
        put(&mut store, 1, 3, reply(place(3, 1), 7));
        put(&mut store, 2, 1, reply(place(4, 2), 7));
        let covers = vec![place(1, 1), place(2, 1), place(3, 1)];
        left_by_an_older_build(&store, 1, 4, summary(place(5, 1), covers.clone()));

        assert_eq!(put(&mut store, 3, 1, event(place(6, 3))), Applied::Stored);
        assert_eq!(places(&store), [place(5, 1), place(6, 3)]);
        assert_eq!(put(&mut store, 3, 2, reply(place(7, 3), 7)), Applied::Stale);

        let more = [covers, vec![place(8, 3)]].concat();
        left_by_an_older_build(&store, 1, 5, summary(place(5, 1), more));
        assert_eq!(put(&mut store, 3, 3, event(place(8, 3))), Applied::Stale);
        assert_eq!(places(&store), [place(5, 1), place(6, 3)]);
    }

    #[test]
    fn a_listed_message_an_older_build_stored_goes_at_the_next_discard_with_its_replies() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, summary(place(5, 1), vec![place(1, 1)]));
        left_by_an_older_build(&store, 1, 2, message(place(1, 1), 7));
        put(&mut store, 2, 1, reply(place(2, 2), 7));
        put(&mut store, 1, 3, summary(place(6, 1), vec![]));
        assert_eq!(places(&store), [place(5, 1), place(6, 1)]);
        assert!(!stored_text(&store).contains("the secret of"));
    }

    #[test]
    fn a_summary_is_read_for_what_it_lists_once_and_not_again_at_each_thread_record() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, summary(place(1, 1), vec![place(2, 2)]));
        left_by_an_older_build(&store, 1, 1, summary(place(1, 1), vec![place(3, 2)]));
        assert_eq!(put(&mut store, 2, 1, event(place(2, 2))), Applied::Stale);
        assert_eq!(put(&mut store, 2, 2, event(place(3, 2))), Applied::Stored);
    }

    #[test]
    fn a_summary_another_summary_lists_is_never_discarded() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, summary(place(1, 1), vec![]));
        put(&mut store, 1, 2, summary(place(2, 1), vec![place(1, 1)]));
        assert_eq!(places(&store), [place(1, 1), place(2, 1)]);
    }

    #[test]
    fn the_newest_summary_is_the_last_by_place_and_none_when_there_is_no_summary() {
        let (_dir, mut store) = open();
        put(&mut store, 1, 1, event(place(90, 1)));
        assert_eq!(store.newest_director_summary().unwrap(), None);
        for (by, version, seq) in [(1, 2, 9), (2, 1, 10), (1, 3, 10)] {
            let stored = put(&mut store, by, version, summary(place(seq, by), vec![]));
            assert_eq!(stored, Applied::Stored);
        }
        let newest = store.newest_director_summary().unwrap().unwrap();
        assert_eq!(newest.place, place(10, 2));
        assert_eq!(
            places(&store),
            [place(9, 1), place(10, 1), place(10, 2), place(90, 1)]
        );
    }

    #[test]
    fn a_summary_this_build_cannot_read_is_passed_over_for_the_newest_it_can() {
        let (_dir, mut store) = open();
        for seq in 1..=4 {
            put(&mut store, 1, seq, summary(place(seq, 1), vec![]));
        }
        let unread = |seq: u64| {
            store
                .db
                .conn()
                .execute(
                    "UPDATE factory_records SET record = '{}' WHERE id LIKE ?1",
                    [format!("{seq:020}/%")],
                )
                .unwrap()
        };
        assert_eq!(unread(4) + unread(3), 2);
        let newest = store.newest_director_summary().unwrap().unwrap();
        assert_eq!(newest.place, place(2, 1));
        assert_eq!(unread(2) + unread(1), 2);
        assert_eq!(store.newest_director_summary().unwrap(), None);
    }

    #[test]
    fn a_batch_that_fails_after_a_summary_still_discards_what_it_lists() {
        let (_dir, mut store) = open();
        let owner = machine(1);
        let record = |version, body| FactoryRecord {
            owner,
            version,
            body,
        };
        let batch = [
            record(1, event(place(1, 1))),
            record(2, summary(place(2, 1), vec![place(1, 1)])),
            record(u64::MAX, event(place(3, 1))),
        ];
        let failed = store.apply_factory_batch(&batch, owner, |_| {}, |_| {});
        assert!(failed.is_err());
        assert_eq!(places(&store), [place(2, 1)]);
        assert!(!stored_text(&store).contains("the secret of"));
    }

    #[test]
    fn a_saved_proposal_is_found_by_its_summary_and_its_number() {
        let (_dir, mut store) = open();
        let summary = place(3, 1);
        put(
            &mut store,
            2,
            1,
            FactoryBody::DirectorSaved(DirectorSaved {
                summary,
                proposal: 1,
            }),
        );
        assert!(store.proposal_saved(&summary, 1).unwrap());
        assert!(!store.proposal_saved(&summary, 0).unwrap());
        assert!(!store.proposal_saved(&summary, 10).unwrap());
        assert!(!store.proposal_saved(&place(3, 2), 1).unwrap());
    }
}

#[cfg(test)]
mod run_answers {
    use foundry_proto::factory::{
        AnswerKind, FactoryBody, FactoryRecord, GivenAnswer, RunAnswerRecord, RunId,
    };
    use foundry_proto::ids::MachineId;

    use crate::store::{Applied, Store};

    fn answer(attempt: u32, generation: u64, text: &str) -> RunAnswerRecord {
        RunAnswerRecord {
            run: RunId::new("acme/app", 7, attempt).unwrap(),
            generation,
            answers: vec![GivenAnswer {
                id: "f1".into(),
                kind: AnswerKind::Settle,
                text: text.into(),
            }],
            logins: Vec::new(),
            posted: None,
            resumed: false,
            failed: None,
        }
    }

    #[test]
    fn a_runs_answer_is_the_one_of_its_highest_generation_and_no_other_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let stuck = RunId::new("acme/app", 7, 1).unwrap();
        assert_eq!(store.run_answer(&stuck).unwrap(), None);
        for (version, record) in [
            (3, answer(1, 10, "newest")),
            (9, answer(1, 9, "older")),
            (5, answer(11, 12, "another attempt")),
        ] {
            let owner = MachineId::random();
            let record = FactoryRecord {
                owner,
                version,
                body: FactoryBody::RunAnswer(record),
            };
            assert_eq!(
                store.apply_factory(&record, owner).unwrap(),
                Applied::Stored
            );
        }
        let read = store.run_answer(&stuck).unwrap().unwrap();
        assert_eq!((read.version, read.record), (3, answer(1, 10, "newest")));
    }

    #[test]
    fn an_answer_whose_generation_sqlite_cannot_hold_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let written = store.write_own_factory(
            MachineId::random(),
            FactoryBody::RunAnswer(answer(1, u64::MAX, "too high")),
        );
        assert!(written.is_err());
    }
}
