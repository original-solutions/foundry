//! This machine's CPU and memory utilisation, one row a minute, kept 90 days.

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
        let kept = TEN - KEEP + 60;
        let gone = TEN - KEEP - 60;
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
    fn a_range_with_no_bucket_size_has_no_buckets() {
        assert_eq!(buckets(8, &[], TEN), None);
    }

    #[test]
    fn a_minute_is_floored() {
        assert_eq!(minute(TEN + 59), TEN);
        assert_eq!(minute(TEN + 60), TEN + 60);
    }
}
