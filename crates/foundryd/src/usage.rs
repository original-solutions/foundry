//! This machine's CPU and memory utilisation, one row a minute, kept 90 days.
//!
//! Every [`USAGE_EVERY`] the daemon reads this machine's CPU and memory as percentages and
//! stores one row for the minute ([`Store::record_usage`]). CPU is the busy share of all cores
//! since the tick before, so a row is the minute's average, not a snapshot; the first good
//! reading only primes it and writes nothing. Memory is the share in use when the tick reads
//! it. Rows and away records past [`KEEP`] go on the first tick and every [`FORGET_EVERY`]th.
//!
//! Each machine keeps only its own history. The rows are not records and never sync: a peer
//! asks for them with `POST /api/machines/{id}/usage`, which [`from_rollup`] answers from the
//! store's 15-minute sums. Their `at` is this machine's wall clock, which orders no record.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use foundry_proto::units::EpochMs;
use serde::Serialize;
use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tokio::time::MissedTickBehavior;

use crate::store::{Store, Sums};

/// How often this machine records its utilisation.
pub const USAGE_EVERY: Duration = Duration::from_secs(60);

/// Seconds a usage row is kept, and an away record unless it holds its owner's highest version.
pub const KEEP: i64 = 90 * 86_400;

/// What is past [`KEEP`] is deleted on the first tick and then on every this many ticks.
pub const FORGET_EVERY: u64 = 60;

/// One reading of this machine, in percent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub cpu: f64,
    pub memory: f64,
}

/// What reads this machine's utilisation. Each read is one tick's: CPU is measured since the
/// read before.
pub trait Reader: Send {
    fn read(&mut self) -> Result<Reading, String>;
}

/// The reader of this machine, with a `System` of its own, built on the first read.
#[derive(Default)]
pub struct SystemReader {
    system: Option<System>,
}

impl Reader for SystemReader {
    fn read(&mut self) -> Result<Reading, String> {
        let system = match &mut self.system {
            Some(system) => system,
            None => self.system.insert(
                System::new_with_specifics(RefreshKind::nothing())
                    .map_err(|error| format!("the system could not be read: {error}"))?,
            ),
        };
        system.refresh_cpu_usage();
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let memory = memory_percent(system.total_memory(), system.available_memory())
            .ok_or("the total memory reads as 0")?;
        Ok(Reading {
            cpu: f64::from(system.global_cpu_usage()),
            memory,
        })
    }
}

/// The share of `total` memory in use when `available` is free, in percent. `None` when no
/// total was read.
fn memory_percent(total: u64, available: u64) -> Option<f64> {
    (total > 0).then(|| total.saturating_sub(available) as f64 / total as f64 * 100.0)
}

/// Records one row a minute from `reader`, at the time `now` gives in Unix seconds.
pub struct Recorder<R, C> {
    reader: R,
    now: C,
    ticks: u64,
    /// Whether a reading has been taken, so the next one measures CPU over a whole tick.
    primed: bool,
}

impl<R: Reader, C: Fn() -> i64> Recorder<R, C> {
    pub fn new(reader: R, now: C) -> Self {
        Self {
            reader,
            now,
            ticks: 0,
            primed: false,
        }
    }

    /// One tick: reads the machine, deletes what is past [`KEEP`] when it is due, and
    /// stores the reading for this minute. A reading that fails, or one only priming, writes
    /// nothing. Blocks on the store.
    pub fn tick(&mut self, store: &Mutex<Store>) {
        let reading = self.reader.read();
        let now = (self.now)();
        let forget = self.ticks.is_multiple_of(FORGET_EVERY);
        self.ticks = self.ticks.wrapping_add(1);
        let primed = self.primed;
        self.primed |= reading.is_ok();
        let row = match reading {
            Ok(Reading { cpu, memory }) if cpu.is_finite() && memory.is_finite() => {
                primed.then(|| (cpu.clamp(0.0, 100.0), memory.clamp(0.0, 100.0)))
            }
            Ok(reading) => {
                tracing::warn!(?reading, "usage not recorded: the reading is not a number");
                None
            }
            Err(error) => {
                tracing::warn!(%error, "usage not recorded");
                None
            }
        };
        if !forget && row.is_none() {
            return;
        }
        // A task that panicked while holding the store leaves it consistent: SQLite rolls back
        // what it did not commit.
        let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
        if forget && let Err(error) = store.forget_usage_before(now.saturating_sub(KEEP)) {
            tracing::warn!(%error, "old usage not deleted");
        }
        let before = EpochMs(u64::try_from(now.saturating_sub(KEEP)).unwrap_or(0) * 1000);
        if forget && let Err(error) = store.forget_away_records_before(before) {
            tracing::warn!(%error, "old trail and webhook records not deleted");
        }
        if let Some((cpu, memory)) = row
            && let Err(error) = store.record_usage(minute(now), cpu, memory)
        {
            tracing::warn!(%error, "usage not recorded");
        }
    }
}

/// Records this machine's utilisation every [`USAGE_EVERY`], the first tick at once, each on
/// the blocking pool so a busy store never stalls an async worker. Never returns.
pub async fn run(store: Arc<Mutex<Store>>) {
    run_with(store, Recorder::new(SystemReader::default(), unix_now)).await;
}

/// [`run`] with `recorder`, kept from tick to tick.
async fn run_with<R, C>(store: Arc<Mutex<Store>>, recorder: Recorder<R, C>)
where
    R: Reader + 'static,
    C: Fn() -> i64 + Send + 'static,
{
    let mut every = tokio::time::interval(USAGE_EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let recorder = Arc::new(Mutex::new(recorder));
    loop {
        every.tick().await;
        let (store, recorder) = (store.clone(), recorder.clone());
        if let Err(error) = tokio::task::spawn_blocking(move || {
            recorder
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .tick(&store);
        })
        .await
        {
            tracing::warn!(%error, "usage not recorded");
        }
    }
}

/// Now, in Unix seconds from this machine's clock. A clock before 1970 reads as 0.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// The start of the minute `at` falls in.
fn minute(at: i64) -> i64 {
    at.div_euclid(60) * 60
}

/// A machine's utilisation over a range, in buckets: what `POST /api/machines/{id}/usage`
/// answers.
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "UsageAnswer"))]
pub struct Usage {
    pub bucket_seconds: i64,
    /// The start of the bucket the range's first second falls in.
    pub from: i64,
    /// Now.
    pub to: i64,
    /// Each bucket with at least one row, lowest `at` first.
    pub points: Vec<Point>,
}

/// The rows of one bucket.
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "UsagePoint"))]
pub struct Point {
    /// The bucket's start, a multiple of the bucket size since the Unix epoch.
    pub at: i64,
    /// How many rows the bucket holds.
    pub minutes: u32,
    pub cpu_mean: f64,
    pub cpu_max: f64,
    pub memory_mean: f64,
    pub memory_max: f64,
}

/// The bucket size, in seconds, for a range of `days`: one of 1, 7, 30 or 90.
pub fn bucket_seconds(days: u32) -> Option<i64> {
    match days {
        1 => Some(900),
        7 => Some(3_600),
        30 => Some(14_400),
        90 => Some(43_200),
        _ => None,
    }
}

/// The first second a range of `days` ending `now` asks for, its bucket's start. `None` for
/// a range with no bucket size.
pub fn range_from(days: u32, now: i64) -> Option<i64> {
    let size = bucket_seconds(days)?;
    Some(
        now.saturating_sub(i64::from(days) * 86_400)
            .div_euclid(size)
            * size,
    )
}

/// `rows` from the range of `days` ending `now`, in that range's buckets. Rows outside the
/// range are left out. `None` for a range with no bucket size.
#[cfg(test)]
pub fn buckets(days: u32, rows: &[crate::store::UsageRow], now: i64) -> Option<Usage> {
    let from = range_from(days, now)?;
    in_buckets(
        days,
        rows.iter()
            .filter(|row| (from..=now).contains(&row.at))
            .map(|row| (row.at, Sums::minute(row.cpu, row.memory))),
        now,
    )
}

pub fn from_rollup(days: u32, rollup: Vec<(i64, Sums)>, now: i64) -> Option<Usage> {
    in_buckets(days, rollup, now)
}

fn in_buckets(days: u32, sums: impl IntoIterator<Item = (i64, Sums)>, now: i64) -> Option<Usage> {
    let size = bucket_seconds(days)?;
    let from = range_from(days, now)?;
    let mut buckets: BTreeMap<i64, Sums> = BTreeMap::new();
    for (at, part) in sums {
        buckets
            .entry(at.div_euclid(size) * size)
            .or_default()
            .add(part);
    }
    Some(Usage {
        bucket_seconds: size,
        from,
        to: now,
        points: buckets
            .into_iter()
            .map(|(at, sums)| point(at, sums))
            .collect(),
    })
}

fn point(at: i64, sums: Sums) -> Point {
    let minutes = f64::from(sums.minutes);
    Point {
        at,
        minutes: sums.minutes,
        cpu_mean: sums.cpu / minutes,
        cpu_max: sums.cpu_max,
        memory_mean: sums.memory / minutes,
        memory_max: sums.memory_max,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;
    use crate::store::{Store, UsageRow};

    /// 2025-12-01 10:00:00 UTC.
    const TEN: i64 = 1_764_583_200;

    /// A reader that gives each of `readings` in turn, then fails.
    struct Given(std::vec::IntoIter<Result<Reading, String>>);

    impl Given {
        fn new(readings: Vec<Result<Reading, String>>) -> Self {
            Self(readings.into_iter())
        }
    }

    impl Reader for Given {
        fn read(&mut self) -> Result<Reading, String> {
            self.0
                .next()
                .unwrap_or_else(|| Err("no more readings".into()))
        }
    }

    fn ok(cpu: f64, memory: f64) -> Result<Reading, String> {
        Ok(Reading { cpu, memory })
    }

    fn open() -> (tempfile::TempDir, Mutex<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, Mutex::new(store))
    }

    fn rows(store: &Mutex<Store>) -> Vec<UsageRow> {
        store.lock().unwrap().usage_since(i64::MIN).unwrap()
    }

    /// A clock that reads `at`, which the test moves.
    fn clock(at: &Arc<AtomicI64>) -> impl Fn() -> i64 + Send + 'static {
        let at = at.clone();
        move || at.load(Ordering::SeqCst)
    }

    #[test]
    fn the_first_tick_only_primes_and_writes_nothing() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let mut recorder = Recorder::new(
            Given::new(vec![ok(10.0, 20.0), ok(30.0, 40.0)]),
            clock(&now),
        );

        recorder.tick(&store);
        assert_eq!(rows(&store), vec![]);

        now.store(TEN + 75, Ordering::SeqCst);
        recorder.tick(&store);
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN + 60,
                cpu: 30.0,
                memory: 40.0
            }],
            "the second tick writes its reading, at the minute it falls in"
        );
    }

    #[test]
    fn a_failed_reading_writes_nothing_and_the_next_tick_tries_again() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let readings = vec![ok(1.0, 1.0), Err("unreadable".into()), ok(5.0, 6.0)];
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));

        recorder.tick(&store);
        now.store(TEN + 60, Ordering::SeqCst);
        recorder.tick(&store);
        assert_eq!(rows(&store), vec![]);

        now.store(TEN + 120, Ordering::SeqCst);
        recorder.tick(&store);
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN + 120,
                cpu: 5.0,
                memory: 6.0
            }]
        );
    }

    #[test]
    fn a_reading_that_is_not_a_number_writes_nothing() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let readings = vec![ok(1.0, 1.0), ok(f64::NAN, 50.0), ok(50.0, f64::INFINITY)];
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));
        for minute in 0..3 {
            now.store(TEN + minute * 60, Ordering::SeqCst);
            recorder.tick(&store);
        }
        assert_eq!(rows(&store), vec![]);
    }

    #[test]
    fn a_first_reading_that_fails_leaves_the_next_good_one_to_prime() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let readings = vec![Err("no system yet".into()), ok(1.0, 2.0), ok(3.0, 4.0)];
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));
        for minute in 0..3 {
            now.store(TEN + minute * 60, Ordering::SeqCst);
            recorder.tick(&store);
        }
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN + 120,
                cpu: 3.0,
                memory: 4.0
            }]
        );
    }

    #[test]
    fn values_are_clamped_to_0_and_100() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let readings = vec![ok(0.0, 0.0), ok(100.5, -3.0)];
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));
        recorder.tick(&store);
        now.store(TEN + 60, Ordering::SeqCst);
        recorder.tick(&store);
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN + 60,
                cpu: 100.0,
                memory: 0.0
            }]
        );
    }

    #[test]
    fn a_second_reading_in_the_same_minute_is_ignored() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let readings = vec![ok(0.0, 0.0), ok(10.0, 10.0), ok(20.0, 20.0)];
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));
        for at in [TEN, TEN + 61, TEN + 119] {
            now.store(at, Ordering::SeqCst);
            recorder.tick(&store);
        }
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN + 60,
                cpu: 10.0,
                memory: 10.0
            }]
        );
    }

    #[test]
    fn rows_older_than_90_days_go_on_the_first_tick_and_every_60th() {
        let (_dir, store) = open();
        let now = Arc::new(AtomicI64::new(TEN));
        let ninety_days = 90 * 86_400;
        let kept = TEN - ninety_days + 60;
        let gone = TEN - ninety_days - 60;
        {
            let mut store = store.lock().unwrap();
            store.record_usage(kept, 1.0, 1.0).unwrap();
            store.record_usage(gone, 2.0, 2.0).unwrap();
        }
        let readings = (0..61).map(|_| ok(0.0, 0.0)).collect();
        let mut recorder = Recorder::new(Given::new(readings), clock(&now));

        recorder.tick(&store);
        let at: Vec<i64> = rows(&store).iter().map(|row| row.at).collect();
        assert_eq!(at, vec![kept], "90 days less a minute is kept");

        // A row the 59 ticks after the first would delete stays until the 60th.
        now.store(TEN + 600, Ordering::SeqCst);
        for _ in 1..60 {
            recorder.tick(&store);
        }
        assert_eq!(rows(&store)[0].at, kept);
        recorder.tick(&store);
        assert_ne!(rows(&store)[0].at, kept, "the 60th tick deletes it");
    }

    mod away {
        use foundry_proto::away::{AwayPost, Posted, ScheduleEvent, TrailEvent};
        use foundry_proto::factory::{FactoryBody, FactoryRecord};
        use foundry_proto::ids::{MachineId, ScheduleId};
        use foundry_proto::units::EpochMs;

        use super::*;

        const OWNER: MachineId = MachineId(uuid::Uuid::from_u128(1));

        fn days_back(days: i64) -> EpochMs {
            EpochMs(u64::try_from(TEN - days * 86_400).unwrap() * 1_000)
        }

        fn hold(store: &Mutex<Store>, version: u64, body: FactoryBody) {
            let record = FactoryRecord {
                owner: OWNER,
                version,
                body,
            };
            store.lock().unwrap().apply_factory(&record, OWNER).unwrap();
        }

        fn event(at: EpochMs) -> FactoryBody {
            FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule: ScheduleId(uuid::Uuid::from_u128(7)),
                slot: at,
                at,
                event: TrailEvent::Prompted,
            })
        }

        fn post(at: EpochMs) -> FactoryBody {
            FactoryBody::AwayPost(AwayPost {
                at,
                post: Posted::Digest { slot: at },
                delivered: true,
                retry_at: None,
            })
        }

        fn versions(store: &Mutex<Store>) -> Vec<u64> {
            store
                .lock()
                .unwrap()
                .factory_since(OWNER, 0, 100)
                .unwrap()
                .iter()
                .map(|record| record.version)
                .collect()
        }

        #[test]
        fn trail_and_webhook_records_go_after_90_days_on_the_first_tick_and_every_60th() {
            let (_dir, store) = open();
            hold(&store, 1, event(days_back(91)));
            hold(&store, 2, post(days_back(91)));
            hold(&store, 3, event(days_back(89)));
            hold(&store, 4, post(days_back(89)));
            hold(&store, 9, event(days_back(0)));
            let now = Arc::new(AtomicI64::new(TEN));
            let mut recorder = Recorder::new(
                Given::new((0..61).map(|_| ok(10.0, 20.0)).collect()),
                clock(&now),
            );

            recorder.tick(&store);
            assert_eq!(versions(&store), vec![3, 4, 9]);

            now.store(TEN + 2 * 86_400, Ordering::SeqCst);
            for _ in 1..60 {
                recorder.tick(&store);
            }
            assert_eq!(versions(&store), vec![3, 4, 9]);
            recorder.tick(&store);
            assert_eq!(versions(&store), vec![9]);
        }

        #[test]
        fn a_clock_before_the_first_90_days_of_1970_drops_nothing() {
            let (_dir, store) = open();
            hold(&store, 1, event(EpochMs(0)));
            hold(&store, 2, event(EpochMs(1)));
            let now = Arc::new(AtomicI64::new(0));

            Recorder::new(Given::new(Vec::new()), clock(&now)).tick(&store);

            assert_eq!(versions(&store), vec![1, 2]);
        }
    }

    /// A reader that counts its reads and always reads cpu 10, memory 20.
    struct Counting(Arc<std::sync::atomic::AtomicUsize>);

    impl Reader for Counting {
        fn read(&mut self) -> Result<Reading, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            ok(10.0, 20.0)
        }
    }

    /// Each tick runs on the blocking pool, so wait in real time, up to 5 s, for `reads` to
    /// reach `n`, and give what it is then.
    async fn reads_reach(reads: &std::sync::atomic::AtomicUsize, n: usize) -> usize {
        for _ in 0..1_000 {
            if reads.load(Ordering::SeqCst) >= n {
                break;
            }
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(5));
        }
        reads.load(Ordering::SeqCst)
    }

    /// Lets a tick that is due start, then gives its read and write on the blocking pool
    /// 100 ms of real time to land, so a check that nothing happened is not early.
    async fn quiet() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    #[tokio::test(start_paused = true)]
    async fn run_primes_at_once_and_records_a_row_a_minute_later() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let recorder = Recorder::new(Counting(reads.clone()), || TEN + 30);
        let task = tokio::spawn(run_with(store.clone(), recorder));

        assert_eq!(reads_reach(&reads, 1).await, 1, "a first tick at once");
        quiet().await;
        assert_eq!(rows(&store), vec![], "the first tick only primes");

        tokio::time::advance(Duration::from_secs(60) - Duration::from_millis(100)).await;
        quiet().await;
        assert_eq!(reads.load(Ordering::SeqCst), 1, "no tick before the minute");

        tokio::time::advance(Duration::from_millis(100)).await;
        assert_eq!(reads_reach(&reads, 2).await, 2);
        for _ in 0..1_000 {
            if !rows(&store).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            rows(&store),
            vec![UsageRow {
                at: TEN,
                cpu: 10.0,
                memory: 20.0
            }],
            "one recorder keeps its priming from tick to tick"
        );

        task.abort();
    }

    #[test]
    fn this_machine_reads_as_percentages() {
        let mut reader = SystemReader::default();
        for _ in 0..2 {
            let Reading { cpu, memory } = reader.read().unwrap();
            assert!((0.0..=100.0).contains(&cpu), "{cpu}");
            assert!(memory > 0.0 && memory <= 100.0, "{memory}");
        }
    }

    #[test]
    fn memory_in_use_is_total_less_available() {
        assert_eq!(memory_percent(16_000_000_000, 4_000_000_000), Some(75.0));
        assert_eq!(memory_percent(8, 8), Some(0.0));
        assert_eq!(memory_percent(0, 0), None, "no memory read is no reading");
        assert_eq!(memory_percent(4, 8), Some(0.0), "more available than total");
    }

    fn row(at: i64, cpu: f64, memory: f64) -> UsageRow {
        UsageRow { at, cpu, memory }
    }

    #[test]
    fn each_range_has_its_own_bucket_size_and_others_none() {
        assert_eq!(bucket_seconds(1), Some(900));
        assert_eq!(bucket_seconds(7), Some(3600));
        assert_eq!(bucket_seconds(30), Some(14_400));
        assert_eq!(bucket_seconds(90), Some(43_200));
        for days in [0, 2, 8, 31, 91, u32::MAX] {
            assert_eq!(bucket_seconds(days), None, "{days}");
        }
    }

    #[test]
    fn rows_in_one_hour_make_one_point_over_7_days() {
        let now = TEN + 3 * 3600 + 17;
        let rows = [
            row(TEN, 20.0, 50.0),
            row(TEN + 60, 40.0, 55.0),
            row(TEN + 120, 90.0, 60.0),
        ];
        let usage = buckets(7, &rows, now).unwrap();
        assert_eq!(usage.bucket_seconds, 3600);
        assert_eq!(usage.to, now);
        assert_eq!(usage.from, (now - 7 * 86_400) / 3600 * 3600);
        assert_eq!(
            usage.points,
            vec![Point {
                at: TEN,
                minutes: 3,
                cpu_mean: 50.0,
                cpu_max: 90.0,
                memory_mean: 55.0,
                memory_max: 60.0,
            }]
        );
    }

    #[test]
    fn rows_either_side_of_a_quarter_hour_make_two_points_over_1_day() {
        let now = TEN + 3600;
        let rows = [
            row(TEN + 14 * 60, 10.0, 20.0),
            row(TEN + 15 * 60, 30.0, 40.0),
        ];
        let usage = buckets(1, &rows, now).unwrap();
        assert_eq!(usage.bucket_seconds, 900);
        let at: Vec<i64> = usage.points.iter().map(|p| p.at).collect();
        assert_eq!(at, vec![TEN, TEN + 900]);
        assert_eq!(usage.points[0].minutes, 1);
        assert_eq!(usage.points[1].cpu_max, 30.0);
    }

    #[test]
    fn points_are_sorted_empty_buckets_left_out_and_rows_outside_the_range_ignored() {
        let now = TEN;
        let from = (now - 86_400) / 900 * 900;
        let rows = [
            row(TEN - 900, 1.0, 1.0),
            row(from - 60, 9.0, 9.0),
            row(TEN - 3 * 900, 2.0, 2.0),
            row(TEN + 60, 9.0, 9.0),
        ];
        let usage = buckets(1, &rows, now).unwrap();
        assert_eq!(usage.from, from);
        let at: Vec<i64> = usage.points.iter().map(|p| p.at).collect();
        assert_eq!(at, vec![TEN - 3 * 900, TEN - 900]);
    }

    #[test]
    fn every_bucket_size_is_whole_rollup_steps() {
        let sizes: Vec<i64> = (0..=u32::from(u16::MAX))
            .filter_map(bucket_seconds)
            .collect();
        assert_eq!(sizes.len(), 4);
        for size in sizes {
            assert_eq!(size % crate::store::USAGE_ROLLUP_STEP, 0, "{size}");
        }
    }

    #[test]
    fn a_range_with_no_bucket_size_has_no_buckets() {
        assert_eq!(buckets(8, &[], TEN), None);
    }

    #[test]
    fn a_minute_is_floored() {
        assert_eq!(minute(TEN + 59), TEN);
        assert_eq!(minute(TEN + 60), TEN + 60);
    }
}
