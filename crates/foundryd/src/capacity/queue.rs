use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use nix::sys::signal::{SigSet, SigmaskHow, Signal};
use serde::{Deserialize, Serialize};

use super::request::Kind;
use super::rules::{Peak, Place, RECENT_MS};
use crate::plain_file::Folder;
use crate::private_folder;

const CACHE: &str = "cache";
const INNER: [&str; 2] = ["capacity", "v1"];
const PEAKS: &str = "peaks";
const LOCK: &str = "lock";
const NEXT: &str = "next";
const RAN: &str = "ran";
const LIFE: &str = "life";
const RECORD: &str = "json";
const LAST_TICKET: u64 = 1 << 53;
const LOOK_AGAIN: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Waits,
    Runs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) ticket: u64,
    pub(crate) place: Place,
    pub(crate) since: u64,
    #[serde(rename = "crate")]
    pub(crate) name: String,
    pub(crate) test: bool,
    pub(crate) state: State,
    pub(crate) asked: u64,
    pub(crate) used: u64,
    pub(crate) lowest: u64,
    pub(crate) began: u64,
    pub(crate) written: u64,
}

impl Record {
    pub(crate) fn order(&self) -> (Place, u64, u64) {
        (self.place, self.since, self.ticket)
    }

    pub(crate) fn is_silent(&self, now: u64) -> bool {
        now.saturating_sub(self.written) >= RECENT_MS
    }

    pub(crate) fn waits(&self) -> bool {
        self.state == State::Waits
    }
}

#[derive(Debug, Default)]
pub(crate) struct Line {
    pub(crate) records: Vec<Record>,
    pub(crate) unreadable: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Queue {
    folder: Folder,
    peaks: Option<Folder>,
    lock: File,
}

impl Queue {
    pub(crate) fn make(home: &Path) -> io::Result<Self> {
        let cache = home.join(CACHE);
        private_folder::make(&cache)?;
        let folder = Folder::make(&cache, &INNER)?;
        let peaks = Folder::make(&cache, &[INNER[0], INNER[1], PEAKS])?;
        let lock = folder.existing_or_new(LOCK)?;
        Ok(Self {
            folder,
            peaks: Some(peaks),
            lock,
        })
    }

    pub(crate) fn open(home: &Path) -> io::Result<Self> {
        let folder = Folder::open(&home.join(CACHE), &INNER)?;
        let lock = folder.existing(LOCK)?;
        Ok(Self {
            folder,
            peaks: None,
            lock,
        })
    }

    pub(crate) fn hold(&self, patience: Duration) -> io::Result<Held<'_>> {
        let until = Instant::now() + patience;
        loop {
            let stops = NoStops::start()?;
            match Flock::lock(self.lock.try_clone()?, FlockArg::LockExclusiveNonblock) {
                Ok(lock) => {
                    return Ok(Held {
                        queue: self,
                        _lock: lock,
                        _stops: stops,
                    });
                }
                Err((_, Errno::EWOULDBLOCK)) => drop(stops),
                Err((_, error)) => return Err(error.into()),
            }
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }
}

#[derive(Debug)]
pub(crate) struct NoStops(SigSet);

impl NoStops {
    pub(crate) fn start() -> io::Result<Self> {
        let stops: SigSet = [Signal::SIGTSTP, Signal::SIGTTIN, Signal::SIGTTOU]
            .into_iter()
            .collect();
        Ok(Self(stops.thread_swap_mask(SigmaskHow::SIG_BLOCK)?))
    }
}

impl Drop for NoStops {
    fn drop(&mut self) {
        let _ = self.0.thread_set_mask();
    }
}

#[derive(Debug)]
pub(crate) struct Held<'queue> {
    queue: &'queue Queue,
    _lock: Flock<File>,
    _stops: NoStops,
}

impl Held<'_> {
    pub(crate) fn join(&self) -> io::Result<(u64, File)> {
        let folder = &self.queue.folder;
        let held = self.tickets()?.last().copied().unwrap_or(0);
        let ticket = number(folder, NEXT).unwrap_or(0).max(held + 1);
        if ticket >= LAST_TICKET {
            return Err(io::Error::other("no ticket is left"));
        }
        let life = folder.new_file(&file(ticket, LIFE))?;
        life.lock()?;
        folder.replace(NEXT, (ticket + 1).to_string().as_bytes())?;
        Ok((ticket, life))
    }

    fn tickets(&self) -> io::Result<BTreeSet<u64>> {
        Ok(self
            .queue
            .folder
            .names()?
            .iter()
            .filter_map(|name| {
                let (ticket, kind) = name.split_once('.')?;
                let number = ticket.parse().ok()?;
                (matches!(kind, LIFE | RECORD)
                    && number < LAST_TICKET
                    && file(number, kind) == *name)
                    .then_some(number)
            })
            .collect())
    }

    pub(crate) fn write(&self, record: &Record) -> io::Result<()> {
        let text = serde_json::to_vec(record)?;
        self.queue
            .folder
            .replace(&file(record.ticket, RECORD), &text)
    }

    pub(crate) fn line(&self) -> io::Result<Line> {
        let mut line = Line::default();
        for ticket in self.tickets()? {
            if self.remove_ended(ticket) {
                continue;
            }
            match self.record(ticket) {
                Some(record) => line.records.push(record),
                None => line.unreadable.push(file(ticket, RECORD)),
            }
        }
        line.records.sort_by_key(Record::order);
        Ok(line)
    }

    fn record(&self, ticket: u64) -> Option<Record> {
        let text = self.queue.folder.read(&file(ticket, RECORD)).ok()?;
        serde_json::from_slice::<Record>(&text)
            .ok()
            .filter(|record| record.ticket == ticket)
    }

    pub(crate) fn remove_ended(&self, ticket: u64) -> bool {
        let folder = &self.queue.folder;
        let life = match folder.existing(&file(ticket, LIFE)) {
            Ok(life) => Some(life),
            Err(error) if is_no_life(&error) => None,
            Err(_) => return false,
        };
        let ended = life
            .map(|life| Flock::lock(life, FlockArg::LockExclusiveNonblock))
            .transpose();
        if ended.is_err() {
            return false;
        }
        let _ = folder.remove(&file(ticket, RECORD));
        let _ = folder.remove(&file(ticket, LIFE));
        true
    }

    pub(crate) fn peak(&self, kind: &Kind, today: u64) -> Option<u64> {
        self.kept(kind).highest(today)
    }

    fn kept(&self, kind: &Kind) -> Peak {
        self.queue
            .peaks
            .as_ref()
            .and_then(|peaks| peaks.read(&peak_file(kind)).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn raise_peak(&self, kind: &Kind, today: u64, used: u64) -> io::Result<()> {
        let mut peak = self.kept(kind);
        match &self.queue.peaks {
            Some(peaks) if peak.raise(today, used) => {
                peaks.replace(&peak_file(kind), &serde_json::to_vec(&peak)?)
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn last_ran(&self, now: u64) -> Option<u64> {
        number(&self.queue.folder, RAN).filter(|ran| *ran <= now)
    }

    pub(crate) fn ran(&self, now: u64) -> io::Result<()> {
        self.queue.folder.replace(RAN, now.to_string().as_bytes())
    }
}

fn is_no_life(error: &io::Error) -> bool {
    crate::plain_file::is_missing_or_a_link(error)
        || matches!(
            error.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::IsADirectory
        )
}

fn file(ticket: u64, kind: &str) -> String {
    format!("{ticket}.{kind}")
}

fn number(folder: &Folder, name: &str) -> Option<u64> {
    String::from_utf8(folder.read(name).ok()?)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn peak_file(kind: &Kind) -> String {
    let key = serde_json::to_vec(kind).unwrap_or_default();
    let digest = ring::digest::digest(&ring::digest::SHA256, &key);
    format!("{}.{RECORD}", foundry_proto::hex::encode(digest.as_ref()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::*;

    const SOON: Duration = Duration::from_millis(50);

    fn record(ticket: u64) -> Record {
        Record {
            ticket,
            place: Place::Other,
            since: 1,
            name: "acme".to_owned(),
            test: false,
            state: State::Waits,
            asked: 1,
            used: 0,
            lowest: 0,
            began: 0,
            written: 0,
        }
    }

    fn kind(name: &str) -> Kind {
        Kind {
            project: "project-1".to_owned(),
            name: name.to_owned(),
            source: "src/lib.rs".to_owned(),
            test: false,
            code: true,
            level: "0".to_owned(),
            compiler: "rustc".to_owned(),
        }
    }

    fn folder(home: &Path) -> PathBuf {
        home.join("cache/capacity/v1")
    }

    #[test]
    fn tickets_go_up_and_are_not_given_again() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        let (one, life) = held.join().unwrap();
        drop(life);
        assert!(held.remove_ended(one));
        let (two, _two) = held.join().unwrap();
        assert!(two > one);
        std::fs::write(folder(home.path()).join("next"), "nonsense").unwrap();
        let (three, _three) = held.join().unwrap();
        assert!(three > two);
    }

    #[test]
    fn one_holds_the_lock_at_a_time_and_a_try_ends_in_time() {
        let home = tempfile::tempdir().unwrap();
        let (one, other) = (
            Queue::make(home.path()).unwrap(),
            Queue::make(home.path()).unwrap(),
        );
        let held = one.hold(SOON).unwrap();
        let error = other.hold(SOON).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        drop(held);
        other.hold(SOON).unwrap();
    }

    #[test]
    fn a_ctrl_z_waits_while_the_lock_is_held_and_no_longer() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let blocked = || SigSet::thread_get_mask().unwrap().contains(Signal::SIGTSTP);
        let held = queue.hold(SOON).unwrap();
        assert!(blocked());
        let other = Queue::make(home.path()).unwrap();
        other.hold(Duration::ZERO).unwrap_err();
        assert!(blocked());
        drop(held);
        assert!(!blocked());
    }

    #[test]
    fn a_record_lasts_as_long_as_its_life_is_locked() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        let (ticket, life) = held.join().unwrap();
        held.write(&record(ticket)).unwrap();
        let inherited = life.try_clone().unwrap();
        drop(life);
        assert_eq!(held.line().unwrap().records, [record(ticket)]);
        drop(inherited);
        assert_eq!(held.line().unwrap().records, []);
        assert!(!folder(home.path()).join(format!("{ticket}.json")).exists());
        assert!(!folder(home.path()).join(format!("{ticket}.life")).exists());
    }

    #[test]
    fn a_live_record_that_cannot_be_read_is_named_and_a_dead_one_is_removed() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        let (ticket, life) = held.join().unwrap();
        let name = format!("{ticket}.json");
        let path = folder(home.path()).join(&name);
        let other = serde_json::to_vec(&record(ticket + 1)).unwrap();
        for text in [&b"{"[..], b"{}", &[b' '; 70_000], &other] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(held.line().unwrap().unreadable, std::slice::from_ref(&name));
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(held.line().unwrap().unreadable, std::slice::from_ref(&name));
        drop(life);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(held.line().unwrap().unreadable, Vec::<String>::new());
        assert!(!path.exists());
    }

    #[test]
    fn a_field_of_a_later_release_is_ignored() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        let (ticket, _life) = held.join().unwrap();
        let mut later = serde_json::to_value(record(ticket)).unwrap();
        later["later"] = serde_json::json!({"a": 1});
        let path = folder(home.path()).join(format!("{ticket}.json"));
        std::fs::write(path, later.to_string()).unwrap();
        assert_eq!(held.line().unwrap().records, [record(ticket)]);
    }

    #[test]
    fn a_link_is_never_followed() {
        let (home, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        let (ticket, _life) = held.join().unwrap();
        let secret = outside.path().join("secret");
        let text = serde_json::to_vec(&record(ticket)).unwrap();
        std::fs::write(&secret, &text).unwrap();
        let path = folder(home.path()).join(format!("{ticket}.json"));
        symlink(&secret, &path).unwrap();
        assert_eq!(held.line().unwrap().unreadable.len(), 1);
        held.write(&record(ticket)).unwrap();
        assert!(!path.is_symlink());

        let planted = folder(home.path()).join("900.life");
        symlink(&secret, &planted).unwrap();
        assert_eq!(held.line().unwrap().records.len(), 1);
        assert!(!planted.is_symlink());
        assert_eq!(std::fs::read(&secret).unwrap(), text);
        drop(held);

        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("cache/capacity")).unwrap();
        symlink(outside.path(), folder(other.path())).unwrap();
        Queue::make(other.path()).unwrap_err();
    }

    #[test]
    fn names_that_are_no_ticket_are_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        for name in ["01.life", "+1.life", "1.txt", "99999999999999999.life"] {
            std::fs::write(folder(home.path()).join(name), "").unwrap();
            assert!(held.line().unwrap().unreadable.is_empty());
            assert!(folder(home.path()).join(name).exists(), "{name}");
        }
        assert_eq!(held.join().unwrap().0, 1);
    }

    #[test]
    fn a_peak_is_kept_by_kind_and_an_unreadable_one_is_none() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        held.raise_peak(&kind("one"), 10, 700).unwrap();
        held.raise_peak(&kind("one"), 10, 300).unwrap();
        assert_eq!(held.peak(&kind("one"), 10), Some(700));
        assert_eq!(held.peak(&kind("two"), 10), None);
        let peaks = folder(home.path()).join("peaks");
        let file = std::fs::read_dir(&peaks).unwrap().next().unwrap().unwrap();
        std::fs::write(file.path(), "nonsense").unwrap();
        assert_eq!(held.peak(&kind("one"), 10), None);
        held.raise_peak(&kind("one"), 10, 300).unwrap();
        assert_eq!(held.peak(&kind("one"), 10), Some(300));
    }

    #[test]
    fn a_time_still_to_come_is_no_time_a_compile_ran() {
        let home = tempfile::tempdir().unwrap();
        let queue = Queue::make(home.path()).unwrap();
        let held = queue.hold(SOON).unwrap();
        assert_eq!(held.last_ran(50), None);
        held.ran(40).unwrap();
        assert_eq!(held.last_ran(50), Some(40));
        assert_eq!(held.last_ran(39), None);
    }
}
