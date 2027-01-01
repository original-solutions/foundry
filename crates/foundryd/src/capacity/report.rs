use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use super::queue::{Line, Queue, Record};
use super::rules::GB;
use super::turn::millis;
use crate::clock::SystemClock;
use crate::home;

const SAMPLE_PATIENCE: Duration = Duration::from_millis(200);
const COMMAND_PATIENCE: Duration = Duration::from_secs(5);
const LONGEST_NAME: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub compiles: u32,
    pub longest_secs: u64,
}

pub(super) fn waiting(data: &Path) -> Waiting {
    read(data, SAMPLE_PATIENCE).map_or_else(
        |_| Waiting::default(),
        |line| count(&line, millis(&SystemClock)),
    )
}

fn read(home: &Path, patience: Duration) -> io::Result<Line> {
    Queue::open(home)?.hold(patience)?.line()
}

fn count(line: &Line, now: u64) -> Waiting {
    line.records
        .iter()
        .filter(|record| record.waits() && !record.is_silent(now))
        .fold(Waiting::default(), |sum, record| Waiting {
            compiles: sum.compiles + 1,
            longest_secs: sum.longest_secs.max(seconds(record, now)),
        })
}

fn seconds(record: &Record, now: u64) -> u64 {
    now.saturating_sub(record.began) / 1_000
}

pub(super) fn command() -> ExitCode {
    let Some(home) = home::for_command("capacity") else {
        return ExitCode::FAILURE;
    };
    match read(&home, COMMAND_PATIENCE) {
        Ok(line) => print!("{}", table(&line, millis(&SystemClock))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            print!("{}", table(&Line::default(), 0));
        }
        Err(error) => {
            eprintln!("foundryd capacity: the queue cannot be read: {error}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn table(line: &Line, now: u64) -> String {
    if line.records.is_empty() && line.unreadable.is_empty() {
        return "No compile runs or waits\n".to_owned();
    }
    let (waits, runs): (Vec<&Record>, Vec<&Record>) =
        line.records.iter().partition(|record| record.waits());
    let mut text = String::new();
    for record in runs.into_iter().chain(waits) {
        let _ = writeln!(
            text,
            "{} {}  {}  asked for {}, uses {}{}",
            if record.waits() { "waits" } else { "runs " },
            length(seconds(record, now)),
            called(&record.name, record.test),
            gigabytes(record.asked),
            gigabytes(record.used),
            if record.is_silent(now) {
                "  (suspended)"
            } else {
                ""
            },
        );
    }
    for name in &line.unreadable {
        let _ = writeln!(
            text,
            "{} cannot be read, and no compile starts until it ends",
            shown(name)
        );
    }
    text
}

pub(super) fn called(name: &str, test: bool) -> String {
    let name = shown(name);
    if test { format!("{name} (test)") } else { name }
}

fn shown(name: &str) -> String {
    name.chars()
        .filter(|letter| !letter.is_control())
        .take(LONGEST_NAME)
        .collect()
}

fn gigabytes(bytes: u64) -> String {
    let tenths = u128::from(bytes) * 10 / u128::from(GB);
    format!("{}.{} GB", tenths / 10, tenths % 10)
}

fn length(seconds: u64) -> String {
    format!("{:>3}m {:02}s", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capacity::queue::State;
    use crate::capacity::rules::Place;

    const NOW: u64 = 1_000_000;

    fn record(name: &str, state: State, secs: u64, silent: u64) -> Record {
        Record {
            ticket: 1,
            place: Place::Other,
            since: 0,
            name: name.to_owned(),
            test: false,
            state,
            asked: 16 * GB,
            used: GB * 3 / 2,
            lowest: 0,
            began: NOW - secs * 1_000,
            written: NOW - silent,
        }
    }

    #[test]
    fn what_runs_comes_first_then_what_waits_then_what_cannot_be_read() {
        let line = Line {
            records: vec![
                record("first", State::Waits, 61, 0),
                record("second", State::Waits, 5, 5_000),
                Record {
                    test: true,
                    ..record("third", State::Runs, 600, 4_999)
                },
            ],
            unreadable: vec!["7.json".to_owned()],
        };
        assert_eq!(
            table(&line, NOW),
            "runs   10m 00s  third (test)  asked for 16.0 GB, uses 1.5 GB\n\
             waits   1m 01s  first  asked for 16.0 GB, uses 1.5 GB\n\
             waits   0m 05s  second  asked for 16.0 GB, uses 1.5 GB  (suspended)\n\
             7.json cannot be read, and no compile starts until it ends\n"
        );
        assert_eq!(table(&Line::default(), NOW), "No compile runs or waits\n");
    }

    #[test]
    fn a_name_is_cut_to_80_characters_and_loses_its_control_characters() {
        assert_eq!(called("a\u{1b}[2J\nb\u{9b}", false), "a[2Jb");
        assert_eq!(called(&"é".repeat(90), true), "é".repeat(80) + " (test)");
    }

    #[test]
    fn only_live_awake_waiters_are_counted() {
        let line = Line {
            records: vec![
                record("a", State::Waits, 30, 0),
                record("b", State::Waits, 90, 4_999),
                record("c", State::Waits, 300, 5_000),
                record("d", State::Runs, 600, 0),
            ],
            unreadable: Vec::new(),
        };
        let expected = Waiting {
            compiles: 2,
            longest_secs: 90,
        };
        assert_eq!(count(&line, NOW), expected);
    }

    #[test]
    fn a_missing_folder_and_a_taken_lock_are_answered_with_zeros_in_time() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(waiting(home.path()), Waiting::default());
        assert!(!home.path().join("cache").exists());

        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(Duration::ZERO).unwrap();
        let (ticket, _life) = held.join().unwrap();
        let now = millis(&SystemClock);
        held.write(&Record {
            ticket,
            began: now,
            written: now,
            ..record("a", State::Waits, 0, 0)
        })
        .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(waiting(home.path()), Waiting::default());
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(held);
        assert_eq!(waiting(home.path()).compiles, 1);
    }

    mod sampled {
        use std::fs::File;
        use std::sync::Mutex;

        use foundry_proto::ids::MachineId;
        use foundry_proto::record::MachineSample;

        use super::*;
        use crate::store::Store;
        use crate::workspaces::tidy::ArchiveRefusals;

        struct Waits {
            home: tempfile::TempDir,
            queue: Queue,
            _life: File,
        }

        impl Waits {
            fn for_90_seconds() -> Self {
                let home = tempfile::tempdir().unwrap();
                let queue = Queue::make(home.path()).unwrap();
                let held = queue.hold(Duration::ZERO).unwrap();
                let (ticket, life) = held.join().unwrap();
                let now = millis(&SystemClock);
                held.write(&Record {
                    ticket,
                    began: now - 90_000,
                    written: now,
                    ..record("a", State::Waits, 0, 0)
                })
                .unwrap();
                drop(held);
                Self {
                    home,
                    queue,
                    _life: life,
                }
            }

            fn sample(&self) -> MachineSample {
                let store = Mutex::new(Store::open(&self.home.path().join("foundry.db")).unwrap());
                crate::machine::write_sample(
                    &store,
                    MachineId::random(),
                    self.home.path(),
                    &ArchiveRefusals::default(),
                )
                .unwrap()
                .body
            }
        }

        #[test]
        fn the_machines_sample_says_how_many_compiles_wait_and_the_longest_wait() {
            let sample = Waits::for_90_seconds().sample();
            assert_eq!(sample.compiles_waiting, 1);
            assert!((90..95).contains(&sample.longest_wait_secs));
        }

        #[test]
        fn a_queue_that_cannot_be_read_does_not_delay_the_sample() {
            let waits = Waits::for_90_seconds();
            let _held = waits.queue.hold(Duration::ZERO).unwrap();
            let started = std::time::Instant::now();
            let sample = waits.sample();
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_eq!((sample.compiles_waiting, sample.longest_wait_secs), (0, 0));
        }
    }
}
