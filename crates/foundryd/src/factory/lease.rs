use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::hex;
use foundry_proto::ids::{MachineId, ProjectId};
use uuid::Uuid;

use crate::clock::Clock;
use crate::factory::worker::{Guard, LeaseLost};
use crate::git_auth::GitAuth;
use crate::lock::lock;

pub mod issues;
mod repo;

use issues::TrackerIssues;
pub use repo::AuthSource;
use repo::{Auth, Listing, Pushed, Repo, Written, remove_promisor_marks};

pub const REF: &str = "refs/factory/lease";

pub const LEASES: &str = "refs/factory/leases/";

pub const ISSUES_REF: &str = "refs/factory/issues";

pub const RENEW_AFTER: Duration = Duration::from_secs(60);

pub const ACT_WITHIN: Duration = Duration::from_secs(120);

pub const TAKE_OVER_AFTER: Duration = Duration::from_secs(180);

pub const PUSH_LIMIT: Duration = Duration::from_secs(30);

pub const MAX_COUNT: u64 = i64::MAX as u64;

const SUBJECT: &str = "foundry factory lease";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseRef {
    GitHub,
    Tracker(Uuid),
}

impl LeaseRef {
    pub fn name(self) -> String {
        match self {
            LeaseRef::GitHub => REF.to_owned(),
            LeaseRef::Tracker(connection) => format!("{LEASES}{connection}"),
        }
    }
}

#[derive(Clone, Debug)]
enum Side {
    GitHub,
    Tracker {
        connection: Uuid,
        issues: TrackerIssues,
    },
}

impl Side {
    fn on(&self) -> LeaseRef {
        match self {
            Side::GitHub => LeaseRef::GitHub,
            Side::Tracker { connection, .. } => LeaseRef::Tracker(*connection),
        }
    }
}

type Mark = [u8; 16];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseState {
    Held { generation: u64 },
    HeldBy { machine: MachineId, generation: u64 },
    NoToken,
    Unknown { reason: Cow<'static, str> },
}

#[derive(Clone, Copy, Debug)]
struct Parsed {
    holder: MachineId,
    generation: u64,
    renewals: u64,
    settled: Option<Mark>,
}

impl Parsed {
    fn from_message(message: &str) -> Option<Parsed> {
        let written = Written::under(SUBJECT, message)?;
        let generation: u64 = written.field("generation")?.parse().ok()?;
        let renewals: u64 = written.field("renewals")?.parse().ok()?;
        if generation > MAX_COUNT || renewals > MAX_COUNT {
            return None;
        }
        Some(Parsed {
            holder: MachineId(written.field("holder")?.parse::<Uuid>().ok()?),
            generation,
            renewals,
            settled: written
                .field("settled")
                .and_then(hex::decode)
                .and_then(|mark| mark.try_into().ok()),
        })
    }
}

#[derive(Debug, Default)]
struct Others(BTreeMap<String, (String, Duration)>);

impl Others {
    fn see(&mut self, refs: &[(String, String)], now: Duration) {
        let before = std::mem::take(&mut self.0);
        for (name, sha) in refs {
            let since = match before.get(name) {
                Some((seen, since)) if seen == sha => *since,
                _ => now,
            };
            self.0.insert(name.clone(), (sha.clone(), since));
        }
    }

    fn fresh(&self, at: Duration) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, (_, since))| at.saturating_sub(*since) < TAKE_OVER_AFTER)
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn mark(&self) -> Option<Mark> {
        if self.0.is_empty() {
            return None;
        }
        let listed: String = self
            .0
            .iter()
            .map(|(name, (sha, _))| format!("{name} {sha}\n"))
            .collect();
        let digest = ring::digest::digest(&ring::digest::SHA256, listed.as_bytes());
        digest.as_ref().first_chunk().copied()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Bar {
    TakenByATracker,
    TrackerLeasesFresh,
    IssuesGone,
    AnotherTracker(Option<TrackerIssues>),
    IssuesUnread,
    GitHubLeaseFresh,
}

impl Bar {
    fn reason(&self) -> Cow<'static, str> {
        match self {
            Bar::TakenByATracker => "this repo takes its issues from a tracker, because refs/factory/issues is there".into(),
            Bar::TrackerLeasesFresh => "waiting until every lease under refs/factory/leases/ has gone 3 minutes with no renewal".into(),
            Bar::IssuesGone => "refs/factory/issues is gone, so this project's tracker does not feed the repo".into(),
            Bar::AnotherTracker(Some(says)) => format!("refs/factory/issues names another tracker: {says}").into(),
            Bar::AnotherTracker(None) => "refs/factory/issues holds a commit foundryd did not write".into(),
            Bar::IssuesUnread => issues::NOT_READ.into(),
            Bar::GitHubLeaseFresh => "waiting until refs/factory/lease has gone 3 minutes with no renewal".into(),
        }
    }
}

#[derive(Clone, Debug)]
struct Hold {
    generation: u64,
    started: Duration,
    sha: String,
}

#[derive(Clone, Debug)]
struct Seen {
    sha: String,
    since: Duration,
    lease: Option<Parsed>,
    fetched: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Notes {
    read_failed: bool,
    push_failed: bool,
    wrote: bool,
}

#[derive(Debug)]
struct State {
    hold: Option<Hold>,
    seen: Option<Seen>,
    has_read: bool,
    note: Notes,
    highest: u64,
    released: bool,
    others: Others,
    says: Option<(String, Option<TrackerIssues>)>,
    bar: Option<Bar>,
}

struct Shared {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn check_at(&self, now: Duration) -> Result<u64, LeaseLost> {
        let state = self.state();
        let lost = |reason: String| Err(LeaseLost { reason });
        if state.released {
            return lost("the lease was released".into());
        }
        let Some(hold) = &state.hold else {
            return lost("this machine does not hold the lease".into());
        };
        let age = now.saturating_sub(hold.started);
        if age < ACT_WITHIN {
            Ok(hold.generation)
        } else {
            lost(format!(
                "the last successful lease push started {} s ago",
                age.as_secs()
            ))
        }
    }
}

enum Found {
    Missing,
    Present {
        sha: String,
        parsed: Option<Parsed>,
        fetched: bool,
    },
    Failed,
}

struct Read {
    listing: Option<Listing>,
    own: Found,
}

enum Plan {
    Nothing,
    Push {
        generation: u64,
        renewals: u64,
        expect: Option<String>,
        forget: bool,
    },
}

pub struct Lease {
    project: ProjectId,
    side: Side,
    repo: Repo,
    me: MachineId,
    shared: Arc<Shared>,
    ticking: Mutex<()>,
}

impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("project", &self.project)
            .field("me", &self.me)
            .field("on", &self.side.on())
            .field("dir", &self.repo.dir)
            .finish_non_exhaustive()
    }
}

impl Lease {
    pub fn new(
        project: ProjectId,
        remote_url: impl Into<String>,
        git_auth: Option<GitAuth>,
        clock: Arc<dyn Clock>,
        me: MachineId,
        lease_dir: impl Into<PathBuf>,
    ) -> Lease {
        Self::made(
            project,
            remote_url.into(),
            git_auth.map_or(Auth::None, Auth::Fixed),
            clock,
            me,
            lease_dir.into(),
        )
    }

    pub fn with_source(
        project: ProjectId,
        remote_url: impl Into<String>,
        source: AuthSource,
        clock: Arc<dyn Clock>,
        me: MachineId,
        lease_dir: impl Into<PathBuf>,
    ) -> Lease {
        Self::made(
            project,
            remote_url.into(),
            Auth::Source(source),
            clock,
            me,
            lease_dir.into(),
        )
    }

    fn made(
        project: ProjectId,
        url: String,
        auth: Auth,
        clock: Arc<dyn Clock>,
        me: MachineId,
        dir: PathBuf,
    ) -> Lease {
        Lease {
            project,
            side: Side::GitHub,
            repo: Repo::new(url, auth, dir, clock.clone()),
            me,
            shared: Arc::new(Shared {
                clock,
                state: Mutex::new(State {
                    hold: None,
                    seen: None,
                    has_read: false,
                    note: Notes::default(),
                    highest: 0,
                    released: false,
                    others: Others::default(),
                    says: None,
                    bar: None,
                }),
            }),
            ticking: Mutex::new(()),
        }
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    fn with_git(mut self, program: impl Into<PathBuf>) -> Self {
        self.repo.git = program.into();
        self
    }

    pub fn on_tracker(mut self, connection: Uuid, issues: TrackerIssues) -> Self {
        self.side = Side::Tracker { connection, issues };
        self
    }

    fn own(&self) -> String {
        self.side.on().name()
    }

    fn named(&self, reason: &'static str) -> Cow<'static, str> {
        match self.side {
            Side::GitHub => reason.into(),
            Side::Tracker { .. } => format!("{reason} ({})", self.own()).into(),
        }
    }

    pub fn guard(&self) -> LeaseGuard {
        LeaseGuard {
            shared: self.shared.clone(),
        }
    }

    pub fn release(&self) {
        let mut state = self.shared.state();
        state.released = true;
        state.hold = None;
    }

    pub fn tick(&self, highest_seen_generation: u64) -> LeaseState {
        let _ticking = lock(&self.ticking);
        {
            let mut state = self.shared.state();
            state.highest = state.highest.max(highest_seen_generation.min(MAX_COUNT));
            if !matches!(*self.repo.auth, Auth::None) && state.released {
                drop(state);
                return self.report();
            }
            state.note = Notes::default();
        }
        let held = match &*self.repo.auth {
            Auth::None => false,
            Auth::Fixed(_) => true,
            Auth::Source(source) => source().is_some(),
        };
        if !held {
            return LeaseState::NoToken;
        }
        let read = self.read();
        let now = self.shared.clock.now();
        if let Plan::Push {
            generation,
            renewals,
            expect,
            forget,
        } = self.decide(&read, now)
        {
            if forget {
                self.forget();
            }
            self.push(&read, generation, renewals, expect.as_deref());
        }
        self.collect();
        self.report()
    }

    fn collect(&self) {
        if !self.shared.state().note.wrote {
            return;
        }
        let own = self.own();
        let complete = self
            .repo
            .git(&["rev-parse", "--verify", "--quiet", &own], true)
            .ok_stdout()
            .is_none_or(|_| {
                self.repo
                    .git(&["cat-file", "-e", &format!("{own}^{{tree}}")], true)
                    .ok_stdout()
                    .is_some()
            });
        if complete {
            remove_promisor_marks(&self.repo.dir);
        }
        self.repo.git(
            &[
                "-c",
                "gc.autoDetach=false",
                "-c",
                "gc.pruneExpire=now",
                "gc",
                "--auto",
                "--quiet",
            ],
            true,
        );
    }

    fn report(&self) -> LeaseState {
        let now = self.shared.clock.now();
        if let Ok(generation) = self.shared.check_at(now) {
            return LeaseState::Held { generation };
        }
        let state = self.shared.state();
        if state.note.read_failed {
            return LeaseState::Unknown {
                reason: self.named("the lease ref could not be read"),
            };
        }
        if let Some(bar) = &state.bar {
            return LeaseState::Unknown {
                reason: bar.reason(),
            };
        }
        if let Some(Seen {
            lease: Some(lease), ..
        }) = &state.seen
        {
            return LeaseState::HeldBy {
                machine: lease.holder,
                generation: lease.generation,
            };
        }
        let reason = match &state.seen {
            Some(_) if state.note.push_failed => "the lease could not be pushed",
            Some(seen) if !seen.fetched => "the lease commit could not be fetched",
            Some(_) => "the lease ref holds a commit foundryd did not write",
            None if !state.has_read => "the lease ref has not been read",
            None => "the lease ref is missing and could not be taken",
        };
        LeaseState::Unknown {
            reason: self.named(reason),
        }
    }

    fn observe(&self, read: &Read, now: Duration) {
        let mut state = self.shared.state();
        if let Some(listing) = &read.listing {
            let around = self.around(listing);
            state.others.see(&around, now);
            state.bar = self.bar(&state, read, listing);
            if state.bar.is_some() {
                state.hold = None;
            }
        }
        match &read.own {
            Found::Failed => state.note.read_failed = true,
            Found::Missing => {
                state.has_read = true;
                state.seen = None;
            }
            Found::Present {
                sha,
                parsed,
                fetched,
            } => {
                state.has_read = true;
                let since = match &state.seen {
                    Some(seen) if seen.sha == *sha => seen.since,
                    _ => now,
                };
                if let Some(parsed) = parsed {
                    state.highest = state.highest.max(parsed.generation);
                }
                state.seen = Some(Seen {
                    sha: sha.clone(),
                    since,
                    lease: *parsed,
                    fetched: *fetched,
                });
            }
        }
    }

    fn around(&self, listing: &Listing) -> Vec<(String, String)> {
        match self.side {
            Side::GitHub => listing.under(LEASES),
            Side::Tracker { .. } => [ISSUES_REF, REF]
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), listing.sha(name)?.to_owned())))
                .collect(),
        }
    }

    fn bar(&self, state: &State, read: &Read, listing: &Listing) -> Option<Bar> {
        let there = listing.sha(ISSUES_REF);
        let waiting = match &self.side {
            Side::GitHub if there.is_some() => return Some(Bar::TakenByATracker),
            Side::GitHub => Bar::TrackerLeasesFresh,
            Side::Tracker { issues: ours, .. } => {
                let Some(sha) = there else {
                    return Some(Bar::IssuesGone);
                };
                match &state.says {
                    Some((read, says)) if read == sha => {
                        if says.as_ref() != Some(ours) {
                            return Some(Bar::AnotherTracker(says.clone()));
                        }
                    }
                    _ => return Some(Bar::IssuesUnread),
                }
                Bar::GitHubLeaseFresh
            }
        };
        let settled = match &read.own {
            Found::Present {
                parsed: Some(parsed),
                ..
            } => parsed.settled.is_some() && parsed.settled == state.others.mark(),
            _ => false,
        };
        (!settled && !state.others.fresh(listing.started).is_empty()).then_some(waiting)
    }

    fn decide(&self, read: &Read, now: Duration) -> Plan {
        self.observe(read, now);
        let mut state = self.shared.state();
        if state.bar.is_some() {
            return Plan::Nothing;
        }
        match &read.own {
            Found::Failed => Plan::Nothing,
            Found::Missing => {
                state.hold = None;
                match raised(state.highest) {
                    Some(generation) => Plan::Push {
                        generation,
                        renewals: 0,
                        expect: None,
                        forget: false,
                    },
                    None => Plan::Nothing,
                }
            }
            Found::Present {
                sha,
                parsed,
                fetched,
            } => {
                if !fetched {
                    state.hold = None;
                    return Plan::Nothing;
                }
                let mine = parsed.filter(|parsed| {
                    parsed.holder == self.me && parsed.generation >= state.highest
                });
                if let Some(parsed) = mine {
                    let fresh = state.hold.as_ref().is_some_and(|hold| {
                        hold.sha == *sha && now.saturating_sub(hold.started) < RENEW_AFTER
                    });
                    if fresh {
                        return Plan::Nothing;
                    }
                    return match raised(parsed.renewals) {
                        Some(renewals) => Plan::Push {
                            generation: parsed.generation,
                            renewals,
                            expect: Some(sha.clone()),
                            forget: false,
                        },
                        None => Plan::Nothing,
                    };
                }
                state.hold = None;
                let since = state.seen.as_ref().map_or(now, |seen| seen.since);
                if now.saturating_sub(since) < TAKE_OVER_AFTER {
                    return Plan::Nothing;
                }
                match raised(state.highest) {
                    Some(generation) => Plan::Push {
                        generation,
                        renewals: 0,
                        expect: Some(sha.clone()),
                        forget: true,
                    },
                    None => Plan::Nothing,
                }
            }
        }
    }

    fn push(&self, read: &Read, generation: u64, renewals: u64, expect: Option<&str>) {
        let own = self.own();
        let settled = self.shared.state().others.mark();
        let mut message = format!(
            "{SUBJECT}\n\nholder: {}\ngeneration: {generation}\nrenewals: {renewals}\n",
            self.me
        );
        if let Some(mark) = settled {
            message.push_str(&format!("settled: {}\n", hex::encode(&mark)));
        }
        let Some(commit) = self.repo.commit(&message) else {
            self.shared.state().note.push_failed = true;
            return;
        };
        self.shared.state().note.wrote = true;
        let (started, pushed) = self.repo.push(&own, Some(&commit), expect);
        match pushed {
            Pushed::Landed => {
                self.repo.git(&["update-ref", &own, &commit], true);
                let now = self.shared.clock.now();
                {
                    let mut state = self.shared.state();
                    state.highest = state.highest.max(generation);
                    state.has_read = true;
                    state.seen = Some(Seen {
                        sha: commit.clone(),
                        since: now,
                        lease: Some(Parsed {
                            holder: self.me,
                            generation,
                            renewals,
                            settled,
                        }),
                        fetched: true,
                    });
                }
                if !self.may_hold(read, &commit) {
                    return;
                }
                let mut state = self.shared.state();
                if !state.released {
                    state.hold = Some(Hold {
                        generation,
                        started,
                        sha: commit,
                    });
                }
            }
            Pushed::Refused => {
                let held = self.shared.state().hold.take();
                let read = self.read();
                self.observe(&read, self.shared.clock.now());
                let unchanged = match (&read.own, expect) {
                    (Found::Present { sha, .. }, Some(expect)) => sha == expect,
                    (Found::Missing, None) => true,
                    _ => false,
                };
                if unchanged {
                    let mut state = self.shared.state();
                    state.note.push_failed = true;
                    if !state.released && state.bar.is_none() {
                        state.hold = held;
                    }
                }
            }
            Pushed::Failed => self.shared.state().note.push_failed = true,
        }
    }

    fn may_hold(&self, read: &Read, commit: &str) -> bool {
        if matches!(self.side, Side::GitHub) {
            let now = self.shared.clock.now();
            let in_time = read
                .listing
                .as_ref()
                .is_some_and(|listing| now.saturating_sub(listing.started) < TAKE_OVER_AFTER);
            if !in_time {
                self.shared.state().hold = None;
            }
            return in_time;
        }
        let again = self.read();
        self.observe(&again, self.shared.clock.now());
        let mut state = self.shared.state();
        match &again.own {
            Found::Failed => false,
            Found::Present { sha, .. } if sha == commit => state.bar.is_none(),
            _ => {
                state.hold = None;
                false
            }
        }
    }

    fn read(&self) -> Read {
        let failed = Read {
            listing: None,
            own: Found::Failed,
        };
        if !self.repo.prepare() {
            return failed;
        }
        let own = self.own();
        let all = format!("{LEASES}*");
        let beside = match self.side {
            Side::GitHub => &all,
            Side::Tracker { .. } => REF,
        };
        let Some(listing) = self.repo.list(&[&own, ISSUES_REF, beside]) else {
            return failed;
        };
        if matches!(self.side, Side::Tracker { .. })
            && let Some(sha) = listing.sha(ISSUES_REF)
        {
            self.read_issues(sha);
        }
        let own = match listing.sha(&own) {
            Some(sha) => self.read_own(&own, sha),
            None => Found::Missing,
        };
        Read {
            listing: Some(listing),
            own,
        }
    }

    fn read_issues(&self, sha: &str) {
        if self
            .shared
            .state()
            .says
            .as_ref()
            .is_some_and(|(read, _)| read == sha)
        {
            return;
        }
        let says = self
            .repo
            .throwaway("issues", |repo| issues::read(repo, sha));
        self.shared.state().says = says.map(|says| (sha.to_owned(), says));
    }

    fn read_own(&self, own: &str, sha: &str) -> Found {
        let sha = sha.to_owned();
        let known = self
            .shared
            .state()
            .seen
            .as_ref()
            .filter(|seen| seen.sha == sha && seen.fetched)
            .map(|seen| seen.lease);
        if let Some(parsed) = known {
            return Found::Present {
                sha,
                parsed,
                fetched: true,
            };
        }
        let commit = format!("{sha}^{{commit}}");
        let have = self
            .repo
            .git(&["cat-file", "-e", &commit], true)
            .ok_stdout()
            .is_some();
        if !have {
            self.shared.state().note.wrote = true;
        }
        let message = (have || self.repo.fetch(own, &sha))
            .then(|| self.repo.message(&sha))
            .flatten();
        let parsed = message.as_deref().and_then(Parsed::from_message);
        let fetched = message.is_some();
        if fetched && parsed.is_none() {
            self.forget();
        }
        Found::Present {
            sha,
            parsed,
            fetched,
        }
    }

    fn forget(&self) {
        self.repo.git(&["update-ref", "-d", &self.own()], true);
        let _ = std::fs::remove_file(self.repo.dir.join("shallow"));
        remove_promisor_marks(&self.repo.dir);
        self.repo.git(
            &["-c", "gc.autoDetach=false", "gc", "--prune=now", "--quiet"],
            true,
        );
    }
}

fn raised(n: u64) -> Option<u64> {
    n.checked_add(1).filter(|raised| *raised <= MAX_COUNT)
}

#[derive(Clone)]
pub struct LeaseGuard {
    shared: Arc<Shared>,
}

impl Guard for LeaseGuard {
    fn check(&self) -> Result<u64, LeaseLost> {
        let now = self.shared.clock.now();
        self.shared.check_at(now)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};

    use foundry_proto::ids::{MachineId, ProjectId};
    use nix::unistd::Pid;

    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::{MemorySecrets, Secrets};

    const TOKEN: &str = "ghp_leaseTestToken0123456789abcdefABCDEF";
    const WAIT: Duration = Duration::from_secs(10);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn millis(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn git_out(git_dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .arg("--git-dir")
            .arg(git_dir)
            .args(args)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@localhost")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@localhost")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn git_text(git_dir: &Path, args: &[&str]) -> String {
        let out = git_out(git_dir, args);
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn wait_for(path: &Path) {
        let begun = Instant::now();
        while !path.exists() {
            assert!(begun.elapsed() < WAIT, "{} never appeared", path.display());
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed() < WAIT, "{what} never happened");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn git_stdin(git_dir: &Path, args: &[&str], input: &str) -> String {
        use std::io::Write;
        let mut child = Command::new("git")
            .arg("--git-dir")
            .arg(git_dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn unreachable_blobs_in_bucket_17(git_dir: &Path, count: usize) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for n in 0u64.. {
            if files.len() == count {
                break;
            }
            let content = format!("unreachable {n}");
            let object = format!("blob {}\0{content}", content.len());
            let id =
                ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, object.as_bytes());
            if id.as_ref()[0] != 0x17 {
                continue;
            }
            let written = git_stdin(git_dir, &["hash-object", "-w", "--stdin"], &content);
            assert!(written.starts_with("17"), "{written}");
            let file = git_dir
                .join("objects")
                .join(&written[..2])
                .join(&written[2..]);
            assert!(file.exists(), "{} was not written loose", file.display());
            files.push(file);
        }
        files
    }

    fn reason_of(state: &LeaseState) -> String {
        match state {
            LeaseState::Unknown { reason } => match OWN.get() {
                LeaseRef::GitHub => reason.to_string(),
                LeaseRef::Tracker(_) => reason
                    .strip_suffix(&format!(" ({})", own()))
                    .unwrap_or_else(|| panic!("{reason:?} does not name its ref"))
                    .to_string(),
            },
            other => panic!("not Unknown: {other:?}"),
        }
    }

    thread_local! {
        static OWN: Cell<LeaseRef> = const { Cell::new(LeaseRef::GitHub) };
    }

    fn own() -> String {
        OWN.get().name()
    }

    fn linear() -> TrackerIssues {
        TrackerIssues::new("https://roadmap.example.com", "FAC").unwrap()
    }

    #[derive(Clone, Copy)]
    struct Kind {
        on: LeaseRef,
        settled: bool,
    }

    const NOT_WRITTEN: &str = "the lease ref holds a commit foundryd did not write";
    const NOT_READ: &str = "the lease ref could not be read";
    const NOT_PUSHED: &str = "the lease could not be pushed";
    const NOT_FETCHED: &str = "the lease commit could not be fetched";
    const NOT_TAKEN: &str = "the lease ref is missing and could not be taken";
    const MAX_COUNT: &str = "9223372036854775807";
    const ABOVE_MAX_COUNT: &str = "9223372036854775808";

    fn lease_message(holder: impl std::fmt::Display, generation: &str, renewals: &str) -> String {
        format!(
            "foundry factory lease\n\nholder: {holder}\ngeneration: {generation}\nrenewals: {renewals}\n"
        )
    }

    fn goes_away(pid: i32) -> bool {
        let begun = Instant::now();
        while nix::sys::signal::kill(Pid::from_raw(pid), None).is_ok()
            && begun.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(10));
        }
        nix::sys::signal::kill(Pid::from_raw(pid), None).is_err()
    }

    struct Fields {
        subject: String,
        holder: String,
        generation: u64,
        renewals: u64,
    }

    struct Remote {
        _dir: tempfile::TempDir,
        path: PathBuf,
        main: String,
    }

    impl Remote {
        fn new() -> Remote {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("remote.git");
            let init = Command::new("git")
                .args(["init", "--bare", "--quiet"])
                .arg(&path)
                .status()
                .unwrap();
            assert!(init.success());
            git_text(&path, &["config", "uploadpack.allowFilter", "true"]);
            let tree = git_text(&path, &["hash-object", "-t", "tree", "-w", "--stdin"]);
            let main = git_text(&path, &["commit-tree", &tree, "-m", "main"]);
            git_text(&path, &["update-ref", "refs/heads/main", &main]);
            let remote = Remote {
                _dir: dir,
                path,
                main,
            };
            if OWN.get() != LeaseRef::GitHub {
                remote.put_issues(&linear());
            }
            remote
        }

        fn put_issues(&self, issues: &TrackerIssues) -> String {
            self.put(
                ISSUES_REF,
                &format!(
                    "foundry issues\n\ntracker: {}\nscope: {}\nmade: {}\n",
                    issues.address(),
                    issues.scope(),
                    Uuid::new_v4()
                ),
            )
        }

        fn put(&self, name: &str, message: &str) -> String {
            let tree = git_text(&self.path, &["hash-object", "-t", "tree", "-w", "--stdin"]);
            let sha = git_text(&self.path, &["commit-tree", &tree, "-m", message]);
            git_text(&self.path, &["update-ref", name, &sha]);
            sha
        }

        fn delete(&self, name: &str) {
            git_text(&self.path, &["update-ref", "-d", name]);
        }

        fn sha_at(&self, name: &str) -> Option<String> {
            let out = git_out(&self.path, &["rev-parse", "--verify", "--quiet", name]);
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        }

        fn url(&self) -> String {
            self.path.display().to_string()
        }

        fn lease_sha(&self) -> Option<String> {
            self.sha_at(&own())
        }

        fn sha(&self) -> String {
            self.lease_sha().expect("the remote holds a lease")
        }

        fn fields(&self) -> Fields {
            let message = git_text(&self.path, &["cat-file", "commit", &self.sha()]);
            let body = message.split_once("\n\n").expect("a message").1;
            let mut lines = body.lines();
            let subject = lines.next().unwrap().to_string();
            let field = |name: &str| -> String {
                body.lines()
                    .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                    .unwrap_or_else(|| panic!("no {name} in {body:?}"))
                    .to_string()
            };
            Fields {
                subject,
                holder: field("holder"),
                generation: field("generation").parse().unwrap(),
                renewals: field("renewals").parse().unwrap(),
            }
        }

        fn parents(&self, sha: &str) -> usize {
            git_text(&self.path, &["rev-list", "--parents", "-n", "1", sha])
                .split_whitespace()
                .count()
                - 1
        }

        fn write_foreign(&self, message: &str) -> String {
            self.write_foreign_with(message).0
        }

        fn write_foreign_with(&self, message: &str) -> (String, String, String) {
            let blob = git_stdin(
                &self.path,
                &["hash-object", "-w", "--stdin"],
                "content of the foreign commit's file\n",
            );
            let tree = git_stdin(
                &self.path,
                &["mktree"],
                &format!("100644 blob {blob}\tfile\n"),
            );
            let parent = git_text(
                &self.path,
                &["commit-tree", &tree, "-p", &self.main, "-m", "second"],
            );
            git_text(&self.path, &["update-ref", "refs/heads/main", &parent]);
            let sha = git_text(
                &self.path,
                &["commit-tree", &tree, "-p", &parent, "-m", message],
            );
            git_text(&self.path, &["update-ref", &own(), &sha]);
            (parent, tree, blob)
        }

        fn set_lease(&self, sha: &str) {
            git_text(&self.path, &["update-ref", &own(), sha]);
        }

        fn delete_lease(&self) {
            git_text(&self.path, &["update-ref", "-d", &own()]);
        }
    }

    struct Machine {
        me: MachineId,
        fake: Arc<FakeClock>,
        lease: Arc<Lease>,
        dir: PathBuf,
        marks: PathBuf,
    }

    impl Machine {
        fn tick(&self, highest: u64) -> LeaseState {
            self.lease.tick(highest)
        }

        fn check(&self) -> Result<u64, LeaseLost> {
            self.lease.guard().check()
        }

        fn advance(&self, by: Duration) {
            self.fake.advance(by);
        }

        fn mark(&self, name: &str) {
            fs::write(self.marks.join(name), "").unwrap();
        }

        fn unmark(&self, name: &str) {
            fs::remove_file(self.marks.join(name)).unwrap();
        }

        fn at(&self, name: &str) -> PathBuf {
            self.marks.join(name)
        }

        fn spawn_tick(&self, highest: u64) -> Receiver<LeaseState> {
            let (tx, rx) = mpsc::channel();
            let lease = self.lease.clone();
            thread::spawn(move || {
                let _ = tx.send(lease.tick(highest));
            });
            rx
        }

        fn pid(&self) -> i32 {
            fs::read_to_string(self.at("pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        }

        fn held_by(&self, generation: u64) -> LeaseState {
            LeaseState::HeldBy {
                machine: self.me,
                generation,
            }
        }
    }

    fn held(generation: u64) -> LeaseState {
        LeaseState::Held { generation }
    }

    fn answer(rx: &Receiver<LeaseState>) -> LeaseState {
        rx.recv_timeout(WAIT).expect("the tick returned")
    }

    struct Rig {
        remote: Remote,
        dir: tempfile::TempDir,
        next: Cell<usize>,
        source: std::cell::RefCell<Option<AuthSource>>,
        kind: Cell<Kind>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                remote: Remote::new(),
                dir: tempfile::tempdir().unwrap(),
                next: Cell::new(0),
                source: std::cell::RefCell::default(),
                kind: Cell::new(Kind {
                    on: OWN.get(),
                    settled: true,
                }),
            }
        }

        fn machine(&self) -> Machine {
            self.machine_as(MachineId::random())
        }

        fn machine_as(&self, me: MachineId) -> Machine {
            let fake = Arc::new(FakeClock::new());
            self.machine_with(me, fake.clone(), fake, true)
        }

        fn machine_with(
            &self,
            me: MachineId,
            fake: Arc<FakeClock>,
            clock: Arc<dyn Clock>,
            token: bool,
        ) -> Machine {
            self.build(me, fake, clock, token, None)
        }

        fn machine_in(&self, dir: PathBuf) -> Machine {
            let fake = Arc::new(FakeClock::new());
            self.build(MachineId::random(), fake.clone(), fake, true, Some(dir))
        }

        fn wrapped(&self) -> (PathBuf, PathBuf) {
            let n = self.next.get();
            self.next.set(n + 1);
            let root = self.dir.path();
            let marks = root.join(format!("marks-{n}"));
            fs::create_dir_all(&marks).unwrap();
            let wrapper = root.join(format!("git-{n}"));
            fs::write(marks.join("needfilter"), "").unwrap();
            fs::write(&wrapper, wrapper_script(&marks)).unwrap();
            fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            wait_until("the fake git can be started", || {
                Command::new(&wrapper).arg("--probe").status().is_ok()
            });
            (marks, wrapper)
        }

        fn build(
            &self,
            me: MachineId,
            fake: Arc<FakeClock>,
            clock: Arc<dyn Clock>,
            token: bool,
            reuse: Option<PathBuf>,
        ) -> Machine {
            let n = self.next.get();
            let (marks, wrapper) = self.wrapped();
            let root = self.dir.path();
            let data = root.join(format!("data-{n}"));
            fs::create_dir_all(&data).unwrap();
            let auth = token.then(|| {
                let secrets = MemorySecrets::default();
                secrets.set("github:tester", TOKEN).unwrap();
                GitAuth::for_login(&secrets, "tester", &data).unwrap()
            });
            let dir = reuse.unwrap_or_else(|| root.join(format!("lease-{n}")));
            let lease = match self.source.borrow_mut().take() {
                Some(source) => Lease::with_source(
                    ProjectId::random(),
                    self.remote.url(),
                    source,
                    clock,
                    me,
                    &dir,
                ),
                None => Lease::new(
                    ProjectId::random(),
                    self.remote.url(),
                    auth,
                    clock,
                    me,
                    &dir,
                ),
            }
            .with_git(wrapper);
            let Kind { on, settled } = self.kind.get();
            let lease = match on {
                LeaseRef::GitHub => lease,
                LeaseRef::Tracker(connection) => lease.on_tracker(connection, linear()),
            };
            if settled && let Some(sha) = self.remote.sha_at(ISSUES_REF) {
                let mut state = lease.shared.state();
                state
                    .others
                    .see(&[(ISSUES_REF.to_owned(), sha.clone())], fake.now());
                state.says = Some((sha, Some(linear())));
                fake.advance(TAKE_OVER_AFTER);
            }
            Machine {
                me,
                fake,
                lease: Arc::new(lease),
                dir,
                marks,
            }
        }
    }

    fn wrapper_script(marks: &Path) -> String {
        format!(
            r#"#!/bin/sh
M='{}'
if [ "$1" = --probe ]; then exit 0; fi
echo "$@" >> "$M/argv"
names=$(env | cut -d= -f1 | grep -E '^(GIT_ASKPASS|FOUNDRY_GIT_TOKEN|GIT_CONFIG_GLOBAL)$' | tr '\n' ' ')
args=$(printf '%s' "$*" | tr '\n' ' ')
printf '%s| %s\n' "$names" "$args" >> "$M/calls"
printf '%s\n' "$FOUNDRY_GIT_TOKEN" >> "$M/tokens"
case " $* " in
  *" cat-file commit "*)
    if [ -e "$M/catfail" ]; then rm "$M/catfail"; echo 'fatal: bad object' >&2; exit 128; fi;;
  *" config "*)
    if [ -e "$M/configfail" ]; then echo 'error: could not lock config file' >&2; exit 255; fi;;
  *" fetch "*)
    if [ -e "$M/needfilter" ]; then
      case " $* " in *" --filter=tree:0 "*) ;; *) echo 'fatal: fetch without --filter=tree:0' >&2; exit 128;; esac
    fi;;
esac
push=no
for a in "$@"; do
  if [ "$a" = push ]; then push=yes; fi
  if [ "$a" = fetch ] && [ -e "$M/fetchfail" ]; then echo 'fatal: unable to access' >&2; exit 128; fi
  if [ "$a" = fetch ] || [ "$a" = ls-remote ]; then
    if [ -e "$M/flood" ]; then
      yes "$(printf '%040d\trefs/heads/one-of-many' 0)" | head -c 1200000
      exit 0
    fi
    if [ -e "$M/readfail" ]; then echo 'fatal: unable to access' >&2; exit 128; fi
  fi
done
if [ $push = yes ]; then
  if [ -e "$M/hold" ]; then touch "$M/pushing"; while [ ! -e "$M/go" ]; do sleep 0.0119; done; fi
  if [ -e "$M/reject" ]; then
    for last; do :; done
    from=${{last%%:*}}
    to=${{last#*:}}
    printf '!\t%s:%s\t[remote rejected] (push declined due to repository rule violations)\n' "$from" "$to"
    exit 1
  fi
  if [ -e "$M/fail" ]; then echo 'fatal: unable to access' >&2; exit 128; fi
  if [ -e "$M/linger" ]; then sleep 47.3192 & echo $! > "$M/gpid"; exit 0; fi
  if [ -e "$M/landlinger" ]; then git "$@"; st=$?; sleep 47.3194 & echo $! > "$M/gpid"; exit $st; fi
  if [ -e "$M/hang" ]; then sleep 47.3191 & echo $! > "$M/gpid"; echo $$ > "$M/pid"; touch "$M/hung"; while :; do sleep 0.0173; done; fi
  if [ -e "$M/after" ]; then
    git "$@"; st=$?
    echo $$ > "$M/pid"; touch "$M/landed"
    while [ ! -e "$M/go" ]; do sleep 0.0119; done
    exit $st
  fi
fi
if [ -e "$M/autopack" ]; then exec git -c gc.autoPackLimit=3 "$@"; fi
exec git "$@"
"#,
            marks.display()
        )
    }

    struct Sleepy {
        inner: Arc<FakeClock>,
        state: Mutex<(bool, usize)>,
        wake: Condvar,
    }

    impl Sleepy {
        fn new(inner: Arc<FakeClock>) -> Self {
            Sleepy {
                inner,
                state: Mutex::new((false, 0)),
                wake: Condvar::new(),
            }
        }

        fn sleep(&self) {
            self.state.lock().unwrap().0 = true;
        }

        fn blocked(&self) -> usize {
            self.state.lock().unwrap().1
        }

        fn wake(&self) {
            self.state.lock().unwrap().0 = false;
            self.wake.notify_all();
        }
    }

    impl Clock for Sleepy {
        fn now(&self) -> Duration {
            let mut state = lock(&self.state);
            if state.0 {
                state.1 += 1;
                while state.0 {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                state.1 -= 1;
            }
            drop(state);
            self.inner.now()
        }
    }

    fn never_both(a: &Machine, b: &Machine) {
        assert!(
            a.check().is_err() || b.check().is_err(),
            "both machines may act"
        );
    }

    #[test]
    fn a_first_take_of_a_missing_ref_is_at_once_at_one_more_than_the_highest_generation_seen() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let fields = rig.remote.fields();
        assert_eq!(fields.subject, "foundry factory lease");
        assert_eq!(fields.holder, a.me.to_string());
        assert_eq!((fields.generation, fields.renewals), (1, 0));
        assert_eq!(rig.remote.parents(&rig.remote.sha()), 0);
        assert_eq!(a.check(), Ok(1));

        let other = Rig::new();
        let b = other.machine();
        assert_eq!(b.tick(5), held(6));
        assert_eq!(other.remote.fields().generation, 6);
    }

    #[test]
    fn a_holder_renews_after_60_seconds_keeping_the_generation_and_counting_the_renewal() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let first = rig.remote.sha();
        a.advance(millis(59_999));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(rig.remote.sha(), first);
        a.advance(millis(1));
        assert_eq!(a.tick(0), held(1));
        let second = rig.remote.sha();
        assert_ne!(second, first);
        let fields = rig.remote.fields();
        assert_eq!(fields.holder, a.me.to_string());
        assert_eq!((fields.generation, fields.renewals), (1, 1));
        assert_eq!(rig.remote.parents(&second), 0);
        assert_eq!(a.check(), Ok(1));
    }

    #[test]
    fn two_machines_racing_for_a_missing_ref_leave_one_holder_and_the_loser_stops_at_once() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        b.mark("hold");
        let loser = b.spawn_tick(0);
        wait_for(&b.at("pushing"));
        assert_eq!(a.tick(0), held(1));
        b.mark("go");
        assert_eq!(answer(&loser), a.held_by(1));
        assert!(b.check().is_err());
        assert_eq!(a.check(), Ok(1));
        assert_eq!(rig.remote.fields().holder, a.me.to_string());
    }

    #[test]
    fn a_takeover_comes_after_the_commit_is_seen_unchanged_for_180_seconds() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        a.advance(millis(179_999));
        b.advance(millis(179_999));
        assert_eq!(b.tick(0), a.held_by(1));
        never_both(&a, &b);
        a.advance(millis(1));
        b.advance(millis(1));
        assert_eq!(b.tick(0), held(2));
        assert_eq!(rig.remote.fields().holder, b.me.to_string());
        assert_eq!(rig.remote.fields().generation, 2);
        assert_eq!(rig.remote.fields().renewals, 0);
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(2));
        never_both(&a, &b);
    }

    #[test]
    fn a_ref_deleted_under_a_holder_is_taken_again_at_a_higher_generation() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        rig.remote.delete_lease();
        assert_eq!(b.tick(0), held(2));
        assert_eq!(rig.remote.fields().generation, 2);
        assert_eq!(rig.remote.fields().holder, b.me.to_string());
        assert_eq!(a.tick(0), b.held_by(2));
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(2));
    }

    #[test]
    fn a_machine_that_saw_a_generation_elsewhere_takes_a_deleted_ref_above_it() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        rig.remote.delete_lease();
        let c = rig.machine();
        assert_eq!(c.tick(1), held(2));
        assert_eq!(rig.remote.fields().generation, 2);
        assert_eq!(a.tick(0), c.held_by(2));
        assert!(a.check().is_err());
    }

    #[test]
    fn a_restart_finding_its_own_id_renews_the_lease_at_once() {
        let rig = Rig::new();
        let me = MachineId::random();
        let before = rig.machine_as(me);
        assert_eq!(before.tick(0), held(1));
        let after = rig.machine_as(me);
        assert_eq!(after.tick(0), held(1));
        let fields = rig.remote.fields();
        assert_eq!(fields.holder, me.to_string());
        assert_eq!((fields.generation, fields.renewals), (1, 1));
        assert_eq!(after.check(), Ok(1));
    }

    #[test]
    fn a_holder_that_lost_a_push_race_fails_its_check_at_once() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        a.advance(secs(60));
        b.advance(secs(180));
        let guard = a.lease.guard();
        a.mark("hold");
        let renewal = a.spawn_tick(0);
        wait_for(&a.at("pushing"));
        assert_eq!(guard.check(), Ok(1));
        assert_eq!(b.tick(0), held(2));
        assert_eq!(guard.check(), Ok(1));
        a.mark("go");
        assert_eq!(answer(&renewal), b.held_by(2));
        assert!(guard.check().is_err());
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(2));
        assert_eq!(rig.remote.fields().holder, b.me.to_string());
    }

    #[test]
    fn a_clock_that_jumps_20_minutes_fails_the_check_and_a_tick_renews() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.advance(secs(20 * 60));
        let lost = a.check().unwrap_err();
        assert!(lost.reason.contains("1200 s"), "{}", lost.reason);
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        assert_eq!(rig.remote.fields().renewals, 1);
    }

    #[test]
    fn a_push_whose_answer_comes_at_50_seconds_counts_its_age_from_its_start() {
        let rig = Rig::new();
        let fake = Arc::new(FakeClock::new());
        let sleepy = Arc::new(Sleepy::new(fake.clone()));
        let a = rig.machine_with(MachineId::random(), fake.clone(), sleepy.clone(), true);
        a.mark("after");
        let first = a.spawn_tick(0);
        wait_for(&a.at("landed"));
        sleepy.sleep();
        wait_until("a reader of the clock is blocked", || sleepy.blocked() > 0);
        a.mark("go");
        let pid = a.pid();
        wait_until("the wrapper has exited", || {
            let out = Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
        });
        fake.advance(secs(50));
        sleepy.wake();
        assert_eq!(answer(&first), held(1));
        assert_eq!(a.check(), Ok(1));
        fake.advance(millis(69_999));
        assert_eq!(a.check(), Ok(1));
        fake.advance(millis(1));
        assert!(a.check().is_err());
    }

    #[test]
    fn a_push_still_running_at_30_seconds_is_killed_and_counts_as_failed() {
        let rig = Rig::new();
        let a = rig.machine();
        a.mark("hang");
        let running = a.spawn_tick(0);
        wait_for(&a.at("hung"));
        a.advance(millis(29_999));
        assert_eq!(
            running.recv_timeout(millis(300)),
            Err(RecvTimeoutError::Timeout)
        );
        a.advance(millis(1));
        let state = answer(&running);
        assert!(!matches!(state, LeaseState::Held { .. }), "{state:?}");
        assert!(a.check().is_err());
        assert!(goes_away(a.pid()));
        let child: i32 = fs::read_to_string(a.at("gpid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(goes_away(child));
        assert!(rig.remote.lease_sha().is_none());
    }

    #[test]
    fn a_push_that_exits_but_leaves_a_child_on_the_pipes_is_answered_at_30_seconds() {
        let rig = Rig::new();
        let a = rig.machine();
        a.mark("linger");
        let running = a.spawn_tick(0);
        wait_for(&a.at("gpid"));
        wait_until("the child's id is written", || {
            fs::read_to_string(a.at("gpid")).is_ok_and(|id| id.trim().parse::<i32>().is_ok())
        });
        a.advance(millis(29_999));
        assert_eq!(
            running.recv_timeout(millis(300)),
            Err(RecvTimeoutError::Timeout)
        );
        a.advance(millis(1));
        let state = answer(&running);
        assert!(!matches!(state, LeaseState::Held { .. }), "{state:?}");
        let child: i32 = fs::read_to_string(a.at("gpid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(goes_away(child));
        assert!(rig.remote.lease_sha().is_none());
    }

    mod bounded_children {
        use super::*;

        #[test]
        pub(super) fn a_push_that_lands_but_leaves_a_child_on_the_pipes_holds_at_30_seconds() {
            let rig = Rig::new();
            let a = rig.machine();
            a.mark("landlinger");
            let running = a.spawn_tick(0);
            wait_until("the child's id is written", || {
                fs::read_to_string(a.at("gpid")).is_ok_and(|id| id.trim().parse::<i32>().is_ok())
            });
            a.advance(millis(29_999));
            assert_eq!(
                running.recv_timeout(millis(300)),
                Err(RecvTimeoutError::Timeout)
            );
            a.advance(millis(1));
            let state = answer(&running);
            assert_eq!(state, held(1));
            let child: i32 = fs::read_to_string(a.at("gpid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(goes_away(child));
            assert!(rig.remote.lease_sha().is_some());
        }
    }

    #[test]
    fn a_split_where_one_sides_pushes_fail_lets_only_the_other_side_act() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        a.mark("fail");
        a.advance(secs(60));
        b.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        never_both(&a, &b);
        a.advance(secs(60));
        b.advance(secs(60));
        assert!(a.check().is_err());
        assert_eq!(a.tick(0), a.held_by(1));
        assert_eq!(b.tick(0), a.held_by(1));
        never_both(&a, &b);
        a.advance(secs(60));
        b.advance(secs(60));
        assert_eq!(b.tick(0), held(2));
        never_both(&a, &b);
        a.unmark("fail");
        assert_eq!(a.tick(0), b.held_by(2));
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(2));
    }

    #[test]
    fn a_failed_renewal_keeps_the_hold_until_its_age_reaches_120_seconds() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.mark("fail");
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        a.advance(secs(60));
        assert!(a.check().is_err());
        assert_eq!(a.tick(0), a.held_by(1));
    }

    #[test]
    fn the_lease_directory_never_holds_a_branch_of_the_repo() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        for machine in [&a, &b] {
            let refs = git_text(&machine.dir, &["for-each-ref", "--format=%(refname)"]);
            assert!(refs.lines().all(|name| name == own()), "{refs}");
            let remotes = git_text(&machine.dir, &["config", "--get-regexp", r"^remote\."]);
            let mut keys: Vec<&str> = remotes
                .lines()
                .map(|line| line.split_once(' ').unwrap().0)
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["remote.lease.partialclonefilter", "remote.lease.promisor"]
            );
            let heads = git_text(&machine.dir, &["for-each-ref", "refs/heads"]);
            assert_eq!(heads, "");
            let main = git_out(&machine.dir, &["cat-file", "-e", &rig.remote.main]);
            assert!(!main.status.success(), "the lease directory holds main");
        }
    }

    #[test]
    fn a_lease_with_no_token_says_so_and_runs_no_git() {
        let rig = Rig::new();
        let fake = Arc::new(FakeClock::new());
        let a = rig.machine_with(MachineId::random(), fake.clone(), fake, false);
        assert_eq!(a.tick(0), LeaseState::NoToken);
        assert!(!a.dir.exists());
        assert!(!a.at("argv").exists());
        assert!(a.check().is_err());
        assert!(rig.remote.lease_sha().is_none());
    }

    #[test]
    fn each_git_call_of_a_tick_takes_the_token_current_at_that_call() {
        let rig = Rig::new();
        let data = tempfile::tempdir().unwrap();
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (path, count) = (data.path().to_owned(), asked.clone());
        *rig.source.borrow_mut() = Some(Arc::new(move || {
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            GitAuth::with_token("app:o", &format!("ghs_token{n}"), &path).ok()
        }));
        let fake = Arc::new(FakeClock::new());
        let a = rig.machine_with(MachineId::random(), fake.clone(), fake, false);
        assert_eq!(a.tick(0), held(1));
        let tokens = fs::read_to_string(a.at("tokens")).unwrap();
        let tokens: Vec<&str> = tokens.lines().collect();
        let calls = fs::read_to_string(a.at("calls")).unwrap();
        assert!(tokens.len() >= 4, "{tokens:?}");
        assert_eq!(tokens.len(), calls.lines().count());
        let numbers: Vec<usize> = tokens
            .iter()
            .map(|t| t.strip_prefix("ghs_token").unwrap().parse().unwrap())
            .collect();
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "{numbers:?}");
        assert!(asked.load(std::sync::atomic::Ordering::SeqCst) > tokens.len() - 1);
    }

    #[test]
    fn a_source_that_gives_no_token_is_no_token_and_runs_no_git() {
        let rig = Rig::new();
        *rig.source.borrow_mut() = Some(Arc::new(|| None));
        let fake = Arc::new(FakeClock::new());
        let a = rig.machine_with(MachineId::random(), fake.clone(), fake, false);
        assert_eq!(a.tick(0), LeaseState::NoToken);
        assert!(!a.dir.exists());
        assert!(!a.at("argv").exists());
        assert!(a.check().is_err());
        assert!(rig.remote.lease_sha().is_none());
    }

    #[test]
    fn a_released_lease_stops_acting_and_pushes_nothing() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let sha = rig.remote.sha();
        let guard = a.lease.guard();
        assert_eq!(guard.check(), Ok(1));
        a.lease.release();
        assert!(guard.check().is_err());
        let lost = a.check().unwrap_err();
        assert!(lost.reason.contains("released"), "{}", lost.reason);
        a.advance(secs(60));
        let state = a.tick(0);
        assert!(!matches!(state, LeaseState::Held { .. }), "{state:?}");
        assert_eq!(rig.remote.sha(), sha);
    }

    #[test]
    fn the_token_is_in_no_argument_reason_or_debug_form() {
        let rig = Rig::new();
        let a = rig.machine();
        let mut seen = Vec::new();
        a.mark("fail");
        let unknown = a.tick(0);
        assert_eq!(reason_of(&unknown), NOT_TAKEN);
        if let LeaseState::Unknown { reason } = &unknown {
            assert!(!reason.contains("unable to access"), "{reason}");
        }
        seen.push(format!("{unknown:?}"));
        a.unmark("fail");
        seen.push(format!("{:?}", a.tick(0)));
        a.mark("fail");
        a.advance(secs(60));
        seen.push(format!("{:?}", a.tick(0)));
        a.advance(secs(120));
        seen.push(format!("{:?}", a.check().unwrap_err()));
        let gone = Rig::new();
        let fake = Arc::new(FakeClock::new());
        let c = gone.machine_with(MachineId::random(), fake.clone(), fake, true);
        fs::remove_dir_all(&gone.remote.path).unwrap();
        let unread = c.tick(0);
        assert_eq!(reason_of(&unread), NOT_READ);
        seen.push(format!("{unread:?}"));
        for text in &seen {
            assert!(!text.contains(TOKEN), "{text}");
        }
        let argv = fs::read_to_string(a.at("argv")).unwrap();
        assert!(!argv.is_empty());
        assert!(!argv.contains(TOKEN));
        assert!(!fs::read_to_string(c.at("argv")).unwrap().contains(TOKEN));
        assert!(!format!("{:?}", a.lease.guard().check()).contains(TOKEN));
    }

    #[test]
    fn stale_lock_files_in_the_lease_directory_do_not_stop_the_next_read() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let locks = [
            a.dir.join(format!("{}.lock", own())),
            a.dir.join("shallow.lock"),
            a.dir.join("packed-refs.lock"),
            a.dir.join("objects/pack/tmp_pack_Abc123"),
        ];
        for lock in &locks {
            fs::create_dir_all(lock.parent().unwrap()).unwrap();
            fs::write(lock, "").unwrap();
        }
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(rig.remote.fields().renewals, 1);
        for lock in &locks {
            assert!(!lock.exists(), "{} is still there", lock.display());
        }
    }

    #[test]
    fn a_ref_pointed_at_a_commit_with_history_brings_none_of_it() {
        let rig = Rig::new();
        let b = rig.machine();
        let parent = rig.remote.write_foreign("not a lease");
        let state = b.tick(0);
        assert_eq!(reason_of(&state), NOT_WRITTEN);
        let has = git_out(&b.dir, &["cat-file", "-e", &parent]);
        assert!(
            !has.status.success(),
            "the lease directory holds the parent"
        );
        let has = git_out(&b.dir, &["cat-file", "-e", &rig.remote.main]);
        assert!(!has.status.success(), "the lease directory holds main");
    }

    #[test]
    fn a_generation_of_u64_max_in_a_foreign_message_reads_as_not_written_and_is_taken_above_highest()
     {
        let rig = Rig::new();
        let b = rig.machine();
        let other = MachineId::random();
        rig.remote
            .write_foreign(&lease_message(other, "18446744073709551615", "0"));
        let sha = rig.remote.sha();
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        b.advance(secs(180));
        assert_eq!(b.tick(0), held(1));
        assert_ne!(rig.remote.sha(), sha);
        assert_eq!(rig.remote.fields().generation, 1);
    }

    #[test]
    fn a_renewal_count_of_u64_max_naming_this_machine_is_not_renewed_at_once() {
        let rig = Rig::new();
        let a = rig.machine();
        rig.remote
            .write_foreign(&lease_message(a.me, "1", "18446744073709551615"));
        let sha = rig.remote.sha();
        let state = a.tick(0);
        assert_eq!(reason_of(&state), NOT_WRITTEN);
        assert_eq!(rig.remote.sha(), sha);
        assert!(a.check().is_err());
    }

    #[test]
    fn a_ref_rolled_back_to_an_older_commit_naming_this_machine_is_not_renewed_at_once() {
        let rig = Rig::new();
        let b = rig.machine();
        assert_eq!(b.tick(0), held(1));
        let old = rig.remote.sha();
        rig.remote.delete_lease();
        assert_eq!(b.tick(1), held(2));
        rig.remote.set_lease(&old);
        b.advance(secs(60));
        let state = b.tick(0);
        assert!(!matches!(state, LeaseState::Held { .. }), "{state:?}");
        assert_eq!(rig.remote.sha(), old);
        assert!(b.check().is_err());
        b.advance(millis(179_999));
        assert!(!matches!(b.tick(0), LeaseState::Held { .. }));
        assert_eq!(rig.remote.sha(), old);
        b.advance(millis(1));
        assert_eq!(b.tick(0), held(3));
        assert_eq!(rig.remote.fields().generation, 3);
    }

    #[test]
    fn reads_that_fail_keep_the_hold_until_its_age_and_then_say_the_ref_could_not_be_read() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.mark("readfail");
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        a.advance(millis(59_999));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        a.advance(millis(1));
        assert_eq!(reason_of(&a.tick(0)), NOT_READ);
        assert!(a.check().is_err());
        a.unmark("readfail");
        assert_eq!(a.tick(0), held(1));
        assert_eq!(rig.remote.fields().renewals, 1);
        assert_eq!(a.check(), Ok(1));
    }

    #[test]
    fn a_watcher_whose_takeover_push_fails_says_the_lease_could_not_be_pushed() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        let sha = rig.remote.sha();
        b.advance(secs(180));
        b.mark("fail");
        assert_eq!(b.tick(0), a.held_by(1));
        assert_eq!(rig.remote.sha(), sha);
        assert!(b.check().is_err());
    }

    #[test]
    fn a_takeover_of_a_commit_the_lease_did_not_write_that_fails_to_push_says_so() {
        let rig = Rig::new();
        let b = rig.machine();
        rig.remote.write_foreign("not a lease");
        let sha = rig.remote.sha();
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        b.advance(secs(180));
        b.mark("fail");
        assert_eq!(reason_of(&b.tick(0)), NOT_PUSHED);
        assert_eq!(rig.remote.sha(), sha);
    }

    #[test]
    fn a_live_holder_renewing_is_never_taken_over_by_a_watcher() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        let mut last = rig.remote.sha();
        for renewals in 1..=6 {
            a.advance(secs(60));
            b.advance(secs(60));
            assert_eq!(a.tick(0), held(1));
            assert_eq!(b.tick(0), a.held_by(1));
            never_both(&a, &b);
            let now = rig.remote.sha();
            assert_ne!(now, last);
            last = now;
            assert_eq!(rig.remote.fields().renewals, renewals);
            assert_eq!(rig.remote.fields().holder, a.me.to_string());
        }
    }

    #[test]
    fn a_watcher_told_a_higher_generation_takes_over_above_it() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(5), a.held_by(1));
        b.advance(secs(180));
        assert_eq!(b.tick(5), held(6));
        assert_eq!(rig.remote.fields().generation, 6);
    }

    #[test]
    fn a_commit_foundryd_did_not_write_is_taken_after_180_seconds_above_highest() {
        let rig = Rig::new();
        let b = rig.machine();
        rig.remote.write_foreign("not a lease");
        let sha = rig.remote.sha();
        assert_eq!(reason_of(&b.tick(3)), NOT_WRITTEN);
        b.advance(millis(179_999));
        assert_eq!(reason_of(&b.tick(3)), NOT_WRITTEN);
        assert_eq!(rig.remote.sha(), sha);
        b.advance(millis(1));
        assert_eq!(b.tick(3), held(4));
        assert_eq!(rig.remote.fields().renewals, 0);
        assert_eq!(rig.remote.parents(&rig.remote.sha()), 0);
    }

    #[test]
    fn every_git_call_carries_the_token_hardening_and_no_token_argument() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        for machine in [&a, &b] {
            let calls = fs::read_to_string(machine.at("calls")).unwrap();
            assert!(calls.lines().count() >= 4, "{calls}");
            for call in calls.lines() {
                let (names, args) = call.split_once('|').unwrap();
                for name in ["GIT_ASKPASS", "FOUNDRY_GIT_TOKEN", "GIT_CONFIG_GLOBAL"] {
                    assert!(names.split_whitespace().any(|n| n == name), "{call}");
                }
                assert!(args.contains("-c credential.helper="), "{call}");
                assert!(args.contains("-c core.hooksPath=/dev/null"), "{call}");
                assert!(!call.contains(TOKEN), "{call}");
            }
        }
    }

    #[test]
    fn a_remote_ref_that_only_ends_in_the_lease_name_reads_as_missing() {
        let rig = Rig::new();
        let a = rig.machine();
        git_text(
            &rig.remote.path,
            &["update-ref", &format!("refs/x/{}", own()), &rig.remote.main],
        );
        assert_eq!(a.tick(0), held(1));
        assert_eq!(rig.remote.fields().generation, 1);
    }

    #[test]
    fn a_generation_at_the_largest_valid_count_in_a_forged_commit_is_never_raised() {
        let rig = Rig::new();
        let b = rig.machine();
        let other = MachineId::random();
        rig.remote
            .write_foreign(&lease_message(other, MAX_COUNT, "0"));
        let sha = rig.remote.sha();
        let at = LeaseState::HeldBy {
            machine: other,
            generation: i64::MAX as u64,
        };
        assert_eq!(b.tick(0), at);
        b.advance(secs(180));
        assert_eq!(b.tick(0), at);
        assert_eq!(rig.remote.sha(), sha);
        assert!(b.check().is_err());
    }

    #[test]
    fn a_count_above_the_largest_valid_one_reads_as_not_written_and_the_taker_then_renews() {
        for forged in [ABOVE_MAX_COUNT, "18446744073709551615"] {
            let rig = Rig::new();
            let b = rig.machine();
            rig.remote
                .write_foreign(&lease_message(MachineId::random(), forged, "0"));
            assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
            b.advance(secs(180));
            assert_eq!(b.tick(0), held(1));
            b.advance(secs(60));
            assert_eq!(b.tick(0), held(1));
            let fields = rig.remote.fields();
            assert_eq!((fields.generation, fields.renewals), (1, 1));
            assert_eq!(b.check(), Ok(1));
        }
    }

    #[test]
    fn a_renewal_count_at_the_largest_valid_count_naming_this_machine_is_not_renewed() {
        let rig = Rig::new();
        let a = rig.machine();
        rig.remote
            .write_foreign(&lease_message(a.me, "1", MAX_COUNT));
        let sha = rig.remote.sha();
        let state = a.tick(0);
        assert!(!matches!(state, LeaseState::Held { .. }), "{state:?}");
        assert_eq!(rig.remote.sha(), sha);
        assert!(a.check().is_err());
    }

    #[test]
    fn a_caller_that_has_seen_u64_max_takes_nothing_and_says_so() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(reason_of(&a.tick(u64::MAX)), NOT_TAKEN);
        assert!(rig.remote.lease_sha().is_none());
    }

    #[test]
    fn a_branch_named_like_the_lease_ref_is_not_read_as_the_lease() {
        for namespace in ["heads", "tags"] {
            let rig = Rig::new();
            let a = rig.machine();
            git_text(
                &rig.remote.path,
                &[
                    "update-ref",
                    &format!("refs/{namespace}/{}", own()),
                    &rig.remote.main,
                ],
            );
            assert_eq!(reason_of(&a.tick(0)), NOT_TAKEN);
            let ref_name = format!("refs/{namespace}/{}", own());
            assert_eq!(
                git_text(&rig.remote.path, &["rev-parse", &ref_name]),
                rig.remote.main
            );
            let has = git_out(&a.dir, &["cat-file", "-e", &rig.remote.main]);
            assert!(!has.status.success(), "the lease directory holds main");
        }
    }

    #[test]
    fn a_commit_that_cannot_be_fetched_is_never_taken_over_until_it_is_read() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let sha = rig.remote.sha();
        b.mark("fetchfail");
        assert_eq!(reason_of(&b.tick(0)), NOT_FETCHED);
        for step in [millis(179_999), millis(1), secs(220)] {
            b.advance(step);
            assert_eq!(reason_of(&b.tick(0)), NOT_FETCHED);
            assert_eq!(rig.remote.sha(), sha);
        }
        b.unmark("fetchfail");
        assert_eq!(b.tick(0), held(2));
        assert_eq!(rig.remote.fields().holder, b.me.to_string());
        assert_eq!(rig.remote.fields().generation, 2);
    }

    #[test]
    fn a_commit_that_cannot_be_fetched_never_gets_a_generation_of_its_own_or_below() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(4), held(5));
        let sha = rig.remote.sha();
        b.mark("fetchfail");
        for step in [secs(0), secs(180), secs(220)] {
            b.advance(step);
            assert_eq!(reason_of(&b.tick(0)), NOT_FETCHED);
            assert_eq!(rig.remote.sha(), sha);
            assert_eq!(rig.remote.fields().generation, 5);
        }
        b.unmark("fetchfail");
        assert_eq!(b.tick(0), held(6));
    }

    #[test]
    fn a_foreign_commit_leaves_nothing_behind_and_is_not_fetched_again() {
        let rig = Rig::new();
        let b = rig.machine();
        let (parent, tree, blob) = rig.remote.write_foreign_with("not a lease");
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        for object in [&parent, &tree, &blob] {
            let has = git_out(&b.dir, &["cat-file", "-e", object]);
            assert!(!has.status.success(), "the lease directory holds {object}");
        }
        assert_eq!(
            git_text(&b.dir, &["for-each-ref", "--format=%(refname)"]),
            ""
        );
        b.advance(millis(179_999));
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        b.advance(millis(1));
        assert_eq!(b.tick(0), held(1));
        let calls = fs::read_to_string(b.at("calls")).unwrap();
        let fetches = calls
            .lines()
            .filter(|call| call.contains(" fetch "))
            .count();
        assert_eq!(fetches, 1, "{calls}");
    }

    #[test]
    fn the_lease_directory_is_cleaned_of_what_renewals_leave_behind() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        let left = unreachable_blobs_in_bucket_17(&a.dir, 40);
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        for file in &left {
            assert!(!file.exists(), "{} is still there", file.display());
        }
        assert_eq!(git_text(&a.dir, &["rev-parse", &own()]), rig.remote.sha());
        let has = git_out(&a.dir, &["cat-file", "-e", &rig.remote.sha()]);
        assert!(has.status.success());
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        let calls = fs::read_to_string(a.at("calls")).unwrap();
        assert!(
            !calls.lines().any(|call| call.contains(" fetch ")),
            "{calls}"
        );
    }

    #[test]
    fn a_renewing_holder_never_fetches_its_own_commit() {
        let rig = Rig::new();
        let a = rig.machine();
        for _ in 0..3 {
            assert_eq!(a.tick(0), held(1));
            a.advance(secs(60));
        }
        let calls = fs::read_to_string(a.at("calls")).unwrap();
        assert!(calls.lines().any(|call| call.contains(" ls-remote ")));
        assert!(
            !calls.lines().any(|call| call.contains(" fetch ")),
            "{calls}"
        );
    }

    #[test]
    fn a_push_the_remote_rejects_while_the_ref_is_unchanged_keeps_the_hold_until_its_age() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.mark("reject");
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        a.advance(millis(59_999));
        assert_eq!(a.check(), Ok(1));
        a.advance(millis(1));
        assert!(a.check().is_err());
    }

    #[test]
    fn a_takeover_the_remote_rejects_leaves_the_watcher_without_a_hold() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        let sha = rig.remote.sha();
        b.advance(secs(180));
        b.mark("reject");
        assert_eq!(b.tick(0), a.held_by(1));
        assert!(b.check().is_err());
        assert_eq!(rig.remote.sha(), sha);
    }

    #[test]
    fn reads_that_fail_do_not_restart_a_watchers_180_seconds() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        b.mark("readfail");
        for step in [60, 60, 30] {
            b.advance(secs(step));
            assert_eq!(reason_of(&b.tick(0)), NOT_READ);
        }
        b.unmark("readfail");
        b.advance(secs(30));
        assert_eq!(b.tick(0), held(2));
    }

    #[test]
    fn a_read_that_fails_is_not_a_foreign_commit_and_takes_nothing() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(4), held(5));
        let sha = rig.remote.sha();
        b.mark("catfail");
        assert_eq!(reason_of(&b.tick(0)), NOT_FETCHED);
        assert_eq!(rig.remote.sha(), sha);
        assert_eq!(b.tick(0), a.held_by(5));
        b.advance(millis(179_999));
        assert_eq!(b.tick(0), a.held_by(5));
        assert_eq!(rig.remote.sha(), sha);
        b.advance(millis(1));
        assert_eq!(b.tick(0), held(6));
    }

    #[test]
    fn a_foreign_commit_is_read_for_its_own_object_alone_and_still_taken_over() {
        let rig = Rig::new();
        let b = rig.machine();
        let other = MachineId::random();
        let (_, tree, blob) = rig
            .remote
            .write_foreign_with(&lease_message(other, "3", "0"));
        let sha = rig.remote.sha();
        let at = LeaseState::HeldBy {
            machine: other,
            generation: 3,
        };
        assert_eq!(b.tick(0), at);
        let has = git_out(&b.dir, &["cat-file", "-e", &sha]);
        assert!(has.status.success());
        for object in [&tree, &blob] {
            let has = git_out(&b.dir, &["cat-file", "-e", object]);
            assert!(!has.status.success(), "the lease directory holds {object}");
        }
        b.advance(millis(179_999));
        assert_eq!(b.tick(0), at);
        b.advance(millis(1));
        assert_eq!(b.tick(0), held(4));
    }

    #[test]
    fn a_holder_whose_fetch_fails_over_another_machines_commit_loses_its_hold() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        assert_eq!(a.tick(0), held(1));
        rig.remote.delete_lease();
        assert_eq!(b.tick(1), held(2));
        a.mark("fetchfail");
        a.advance(secs(30));
        assert_eq!(reason_of(&a.tick(0)), NOT_FETCHED);
        assert!(a.check().is_err());
        assert_eq!(b.check(), Ok(2));
        never_both(&a, &b);
    }

    #[test]
    fn a_lease_directory_reused_for_another_repo_url_reads_the_new_repo() {
        let old = Rig::new();
        let holder = old.machine();
        let watcher = old.machine();
        assert_eq!(holder.tick(0), held(1));
        assert_eq!(watcher.tick(0), holder.held_by(1));
        let new = Rig::new();
        let other = MachineId::random();
        new.remote.write_foreign(&lease_message(other, "3", "0"));
        let moved = new.machine_in(watcher.dir.clone());
        let at = LeaseState::HeldBy {
            machine: other,
            generation: 3,
        };
        assert_eq!(moved.tick(0), at);
        moved.advance(millis(179_999));
        assert_eq!(moved.tick(0), at);
        moved.advance(millis(1));
        assert_eq!(moved.tick(0), held(4));
    }

    #[test]
    fn superseded_lease_commits_a_watcher_fetched_are_pruned() {
        let rig = Rig::new();
        let a = rig.machine();
        let b = rig.machine();
        b.mark("autopack");
        assert_eq!(a.tick(0), held(1));
        assert_eq!(b.tick(0), a.held_by(1));
        let mut seen = vec![rig.remote.sha()];
        let packs = |machine: &Machine| {
            fs::read_dir(machine.dir.join("objects/pack"))
                .unwrap()
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
                .count()
        };
        for _ in 0..14 {
            a.advance(secs(60));
            b.advance(secs(60));
            assert_eq!(a.tick(0), held(1));
            assert_eq!(b.tick(0), a.held_by(1));
            seen.push(rig.remote.sha());
            if packs(&b) == 1 {
                break;
            }
        }
        assert_eq!(packs(&b), 1, "the packs were never put together");
        let current = seen.pop().unwrap();
        for sha in &seen {
            let has = git_out(&b.dir, &["cat-file", "-e", sha]);
            assert!(!has.status.success(), "{sha} was kept");
        }
        let has = git_out(&b.dir, &["cat-file", "-e", &current]);
        assert!(has.status.success());
        b.advance(secs(180));
        assert_eq!(b.tick(0), held(2));
    }

    #[test]
    fn a_commit_with_an_empty_message_reads_as_foreign_and_is_taken_after_180_seconds() {
        let rig = Rig::new();
        let b = rig.machine();
        let tree = git_text(
            &rig.remote.path,
            &["hash-object", "-t", "tree", "-w", "--stdin"],
        );
        let commit = git_stdin(
            &rig.remote.path,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            &format!("tree {tree}\nauthor t <t@l> 0 +0000\ncommitter t <t@l> 0 +0000\n\n"),
        );
        rig.remote.set_lease(&commit);
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        b.advance(secs(180));
        assert_eq!(b.tick(0), held(1));
    }

    #[test]
    fn a_commit_with_no_body_at_all_reads_as_foreign_and_is_taken_after_180_seconds() {
        let rig = Rig::new();
        let b = rig.machine();
        let tree = git_text(
            &rig.remote.path,
            &["hash-object", "-t", "tree", "-w", "--stdin"],
        );
        let commit = git_stdin(
            &rig.remote.path,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            &format!("tree {tree}\nauthor t <t@l> 0 +0000\ncommitter t <t@l> 0 +0000\n"),
        );
        rig.remote.set_lease(&commit);
        assert_eq!(reason_of(&b.tick(0)), NOT_WRITTEN);
        b.advance(secs(180));
        assert_eq!(b.tick(0), held(1));
    }

    #[test]
    fn a_holder_whose_deleted_ref_cannot_be_re_taken_loses_its_hold_at_once() {
        for marker in ["fail", "reject"] {
            let rig = Rig::new();
            let a = rig.machine();
            assert_eq!(a.tick(0), held(1));
            rig.remote.delete_lease();
            a.mark(marker);
            assert_eq!(reason_of(&a.tick(0)), NOT_TAKEN, "{marker}");
            assert!(a.check().is_err(), "{marker}");
            assert!(rig.remote.lease_sha().is_none(), "{marker}");
        }
    }

    #[test]
    fn a_lease_directory_left_half_made_by_a_failed_config_is_made_again_whole() {
        let rig = Rig::new();
        let a = rig.machine();
        a.mark("configfail");
        assert_eq!(reason_of(&a.tick(0)), NOT_READ);
        assert!(
            !a.dir.exists(),
            "the half-made lease directory is still there"
        );
        assert!(rig.remote.lease_sha().is_none());
        a.unmark("configfail");
        assert_eq!(a.tick(0), held(1));
        assert_eq!(
            git_text(&a.dir, &["config", "extensions.partialClone"]),
            "lease"
        );
    }

    #[test]
    fn a_holder_reads_its_own_unchanged_commit_from_what_it_pushed_and_keeps_its_hold() {
        let rig = Rig::new();
        let a = rig.machine();
        assert_eq!(a.tick(0), held(1));
        a.advance(secs(60));
        assert_eq!(a.tick(0), held(1));
        a.mark("catfail");
        fs::remove_file(a.at("calls")).unwrap();
        a.advance(secs(10));
        assert_eq!(a.tick(0), held(1));
        assert_eq!(a.check(), Ok(1));
        assert!(
            a.at("catfail").exists(),
            "the holder read its own commit again"
        );
        let calls = fs::read_to_string(a.at("calls")).unwrap();
        assert!(
            !calls.lines().any(|call| call.contains(" cat-file ")),
            "{calls}"
        );
    }

    use bounded_children::a_push_that_lands_but_leaves_a_child_on_the_pipes_holds_at_30_seconds;

    macro_rules! on_a_tracker {
        ($($name:ident)*) => {
            mod on_a_tracker {
                use super::*;

                $(
                    #[test]
                    fn $name() {
                        OWN.set(LeaseRef::Tracker(Uuid::new_v4()));
                        super::$name();
                    }
                )*
            }
        };
    }

    on_a_tracker! {
        a_first_take_of_a_missing_ref_is_at_once_at_one_more_than_the_highest_generation_seen
        a_holder_renews_after_60_seconds_keeping_the_generation_and_counting_the_renewal
        two_machines_racing_for_a_missing_ref_leave_one_holder_and_the_loser_stops_at_once
        a_takeover_comes_after_the_commit_is_seen_unchanged_for_180_seconds
        a_ref_deleted_under_a_holder_is_taken_again_at_a_higher_generation
        a_machine_that_saw_a_generation_elsewhere_takes_a_deleted_ref_above_it
        a_restart_finding_its_own_id_renews_the_lease_at_once
        a_holder_that_lost_a_push_race_fails_its_check_at_once
        a_clock_that_jumps_20_minutes_fails_the_check_and_a_tick_renews
        a_push_whose_answer_comes_at_50_seconds_counts_its_age_from_its_start
        a_push_still_running_at_30_seconds_is_killed_and_counts_as_failed
        a_push_that_exits_but_leaves_a_child_on_the_pipes_is_answered_at_30_seconds
        a_push_that_lands_but_leaves_a_child_on_the_pipes_holds_at_30_seconds
        a_split_where_one_sides_pushes_fail_lets_only_the_other_side_act
        a_failed_renewal_keeps_the_hold_until_its_age_reaches_120_seconds
        the_lease_directory_never_holds_a_branch_of_the_repo
        a_lease_with_no_token_says_so_and_runs_no_git
        each_git_call_of_a_tick_takes_the_token_current_at_that_call
        a_source_that_gives_no_token_is_no_token_and_runs_no_git
        a_released_lease_stops_acting_and_pushes_nothing
        the_token_is_in_no_argument_reason_or_debug_form
        stale_lock_files_in_the_lease_directory_do_not_stop_the_next_read
        a_ref_pointed_at_a_commit_with_history_brings_none_of_it
        a_generation_of_u64_max_in_a_foreign_message_reads_as_not_written_and_is_taken_above_highest
        a_renewal_count_of_u64_max_naming_this_machine_is_not_renewed_at_once
        a_ref_rolled_back_to_an_older_commit_naming_this_machine_is_not_renewed_at_once
        reads_that_fail_keep_the_hold_until_its_age_and_then_say_the_ref_could_not_be_read
        a_watcher_whose_takeover_push_fails_says_the_lease_could_not_be_pushed
        a_takeover_of_a_commit_the_lease_did_not_write_that_fails_to_push_says_so
        a_live_holder_renewing_is_never_taken_over_by_a_watcher
        a_watcher_told_a_higher_generation_takes_over_above_it
        a_commit_foundryd_did_not_write_is_taken_after_180_seconds_above_highest
        every_git_call_carries_the_token_hardening_and_no_token_argument
        a_remote_ref_that_only_ends_in_the_lease_name_reads_as_missing
        a_generation_at_the_largest_valid_count_in_a_forged_commit_is_never_raised
        a_count_above_the_largest_valid_one_reads_as_not_written_and_the_taker_then_renews
        a_renewal_count_at_the_largest_valid_count_naming_this_machine_is_not_renewed
        a_caller_that_has_seen_u64_max_takes_nothing_and_says_so
        a_branch_named_like_the_lease_ref_is_not_read_as_the_lease
        a_commit_that_cannot_be_fetched_is_never_taken_over_until_it_is_read
        a_commit_that_cannot_be_fetched_never_gets_a_generation_of_its_own_or_below
        a_foreign_commit_leaves_nothing_behind_and_is_not_fetched_again
        the_lease_directory_is_cleaned_of_what_renewals_leave_behind
        a_renewing_holder_never_fetches_its_own_commit
        a_push_the_remote_rejects_while_the_ref_is_unchanged_keeps_the_hold_until_its_age
        a_takeover_the_remote_rejects_leaves_the_watcher_without_a_hold
        reads_that_fail_do_not_restart_a_watchers_180_seconds
        a_read_that_fails_is_not_a_foreign_commit_and_takes_nothing
        a_foreign_commit_is_read_for_its_own_object_alone_and_still_taken_over
        a_holder_whose_fetch_fails_over_another_machines_commit_loses_its_hold
        a_lease_directory_reused_for_another_repo_url_reads_the_new_repo
        superseded_lease_commits_a_watcher_fetched_are_pruned
        a_commit_with_an_empty_message_reads_as_foreign_and_is_taken_after_180_seconds
        a_commit_with_no_body_at_all_reads_as_foreign_and_is_taken_after_180_seconds
        a_holder_whose_deleted_ref_cannot_be_re_taken_loses_its_hold_at_once
        a_lease_directory_left_half_made_by_a_failed_config_is_made_again_whole
        a_holder_reads_its_own_unchanged_commit_from_what_it_pushed_and_keeps_its_hold
    }

    mod several;
}
