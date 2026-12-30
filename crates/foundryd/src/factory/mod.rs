//! The factory: the `Factory` handle and its service, run by the acting coordinator for each
//! project whose lease it holds.
//!
//! [`Factory::run`] is the daemon's service. While this machine acts as coordinator, each project
//! whose factory is on gets two tasks of its own:
//!
//! - its lease task, which ticks the project's [`Lease`] every [`LEASE_TICK`] on a blocking
//!   thread, given the highest generation of the project's statuses and run events (a tick
//!   waits while either cannot be read), keeps what the tick said for the pass, and calls
//!   [`Freshness::held`] on the daemon's one freshness each time a tick answers that this
//!   machine holds the lease. The
//!   lease gives no word of its pushes, and it answers held only while less than
//!   [`lease::ACT_WITHIN`] has passed since the start of its last successful push, renewed every
//!   [`lease::RENEW_AFTER`]: so `held` is called on each successful push, and on the ticks that
//!   follow it while the hold lasts, which puts the cut-off's count at most two minutes behind
//!   the push, well inside the five minutes between the cut-off and a resume elsewhere;
//! - its pass task, which runs [`pass::run`] every `poll_seconds` on a blocking thread, with a
//!   fleet view read from the store, GitHub with the project's credential (the App's installation token where it reaches the repo, else the first login with a token)
//!   through `gh`, and the
//!   [`FleetWorker`](fleet::FleetWorker).
//!
//! The projects run apart, so a slow `gh` in one project holds up no other: each pass and each
//! tick waits only on its own project's calls. They share the fleet's slots through one
//! [`pass::Book`].
//!
//! Every [`SCAN`] the service looks again at whether this machine acts and which projects are
//! on. A project that is turned off, whose login or repo changed, or a machine that stops
//! acting has its tasks stopped and its lease released, so the next coordinator takes over
//! after the wait; a scan that cannot read either changes nothing. A project started again runs
//! no pass until its old pass has returned. A project whose repo is not a GitHub repo is not
//! run, and says so in the log.
//!
//! A project's factory has an ordered list of logins ([`Watched::logins`]). The login a run
//! acts as ([`Watched::login`]: the claim's assignee, the session's `GH_TOKEN`, placing and
//! messages) is the first of them this machine holds a usable token for. The credential a pass
//! calls GitHub with is chosen per pass by [`Trackers::credential`], which the tracker and the
//! lease's git calls share: the GitHub App held for the repo's owner when its installation
//! reaches the repo, else the first login with a usable token. A failed mint is logged once per
//! owner and the logins answer; an App whose budget is spent or paused does not fall back to a
//! login, since its limit is the project's. The App's calls count in a budget of their own,
//! `app:<owner>`. The lease takes its token at each git call, so an installation token is
//! never used past its expiry. A session keeps the acting login's token, since an installation
//! token lasts an hour and a session can run longer. A re-minted installation token is no
//! token change: a project restarts when its acting login or that login's token changes, never
//! for the App's token.
//!
//! [`Leases`] is the handle the factory routes read: each project this machine runs, with its
//! lease and what its newest tick said. A project is put in it when its tasks start and taken
//! out when its lease is released or its tasks are dropped, so a Stop carried here acts only
//! under a lease this machine still ticks ([`Leased::holding`]).
//!
//! [`Host`] is what the service needs of the daemon, so it is tested with fakes; [`Daemon`] is
//! the real one.

pub mod arbiter;
pub mod config;
pub mod council;
pub mod receipt;

mod credential;
pub mod cutoff;
pub mod decision;
pub mod director;
pub mod director_records;
pub mod director_thread;
pub mod file_read;
pub mod fleet;
pub mod gate;
pub mod gate_spend;
pub mod github;
pub mod held;
pub(crate) mod job_failure;
pub mod lease;
pub mod ledger;
pub mod lifecycle;
pub mod merged_hold;
pub mod messages;
pub mod pass;
pub mod placing;
pub mod pressure;
pub mod queue;
pub mod queue_records;
pub mod release_manager;
pub mod resume_asks;
pub mod run_answers;
pub mod runs;
pub mod status;
pub mod stuck_rounds;
pub mod text;
pub mod vims;
pub mod worker;

pub mod review;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{
    ActingAs, FactorySettings, HostKind, HostOptions, HostRun, HostRunBody, ProjectHost,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use crate::clock::Clock;
use crate::gateway::{Pool, PoolView};
use crate::git_auth::{GITHUB_WEB, first_login_with_token};
use crate::lock::lock;
use crate::secrets::Secrets;
use crate::store::{Store, StoreError};
pub use credential::Trackers;
use credential::token_mark_in;
use github::Commenting;
use lease::{Lease, LeaseState};
use ledger::Hide;
use status::Freshness;
use vims::Vims;
use vims::admission::{Asker, Grant, Reply, RoomAsk};
use vims::room::Ask;
use vims::worker::{Room, Scope, VimsState, VimsView, VimsWorker};
use worker::{Guard, HostSource, HostWorker, HostedView, Routed, Worker};

/// How often a project's lease ticks.
pub const LEASE_TICK: Duration = Duration::from_secs(10);

/// How often the service looks again at whether this machine acts and which projects are on.
pub const SCAN: Duration = Duration::from_secs(10);

/// How often a wait reads the clock. It only paces the reads: every wait is measured on the
/// clock that counts through sleep.
const POLL: Duration = Duration::from_millis(100);

/// One project whose factory is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watched {
    pub project: ProjectId,
    /// `owner/name`.
    pub repo: String,
    /// The login the factory acts as there: the first of `logins` this machine holds a usable
    /// token for, or the first of them when it holds none (the service sets it each scan, see
    /// [`Host::acting_login`]).
    pub login: String,
    /// The project's logins in order, those passing [`crate::secrets::is_login`]. They are
    /// the fallback of the project's credential: see [`Trackers::credential`].
    pub logins: Vec<String>,
    /// The host the project builds on, when its host setting is on and its factory is not: its
    /// `login` is then the one login of `logins`. `None` for a fleet project.
    pub host: Option<ProjectHost>,
    pub host_login: Option<String>,
    pub director: String,
}

impl Watched {
    /// The URL the lease fetches and pushes, over https so the project's credential (a login, or `app:<owner>`) answers for it.
    pub fn remote_url(&self) -> String {
        crate::git_auth::clone_url(&self.repo)
    }

    pub fn acting_on_host(&self) -> &str {
        self.host_login.as_deref().unwrap_or(&self.login)
    }
}

pub fn pull_url(repo: &str, number: u64) -> String {
    format!("{GITHUB_WEB}{repo}/pull/{number}")
}

pub fn issue_url(repo: &str, issue: u64) -> String {
    format!("{GITHUB_WEB}{repo}/issues/{issue}")
}

pub(crate) fn commit_url(repo: &str, sha: &str) -> String {
    format!("{GITHUB_WEB}{repo}/commit/{sha}")
}

pub(crate) fn on_github_https(repo: &str) -> bool {
    crate::git_auth::github_page(repo) && github_repo(repo).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Missing {
    pub(crate) repo: bool,
    pub(crate) login: bool,
}

impl Missing {
    pub(crate) fn to_be_on(repo: &str, logins: &[String], was_on: bool) -> Self {
        Self {
            repo: !was_on && !on_github_https(repo),
            login: logins.is_empty(),
        }
    }

    pub(crate) fn any(self) -> bool {
        self.repo || self.login
    }
}

/// The `owner/name` of a GitHub repo's clone URL: `https://github.com/o/r(.git)`,
/// `git@github.com:o/r(.git)` or `ssh://git@github.com/o/r(.git)`. `None` for any other.
pub fn github_repo(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix(GITHUB_WEB)
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['-', '.'])
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (plain(owner) && plain(name)).then(|| format!("{owner}/{name}"))
}

pub(crate) fn repo_owner(repo: &str) -> &str {
    repo.split_once('/').map_or(repo, |(owner, _)| owner)
}

/// The projects whose repo is on GitHub and whose factory is on with a login, or whose host is
/// on with a login and whose factory is off. A repo that more than one of them names is watched
/// from none of them: the lease is one ref of the repo, and two passes over the same runs would
/// claim the same issues twice. The service writes each of them a status that says so.
pub fn watched(settings: &SharedSettings) -> Vec<Watched> {
    watched_and_left_out(settings).0
}

/// [`watched`], with the projects left out, each with why the factory is idle for it: a switch
/// on with no valid login ([`no_login_reason`]), a repo not on GitHub, or a repo another project
/// names, naming those projects.
fn watched_and_left_out(settings: &SharedSettings) -> (Vec<Watched>, BTreeMap<ProjectId, String>) {
    let mut found = Vec::new();
    let mut naming: Vec<(ProjectId, String)> = Vec::new();
    let mut reasons = BTreeMap::new();
    for project in &settings.projects {
        let factory = settings.project_factory.get(&project.id);
        let logins: Vec<String> = factory
            .map(|factory| {
                factory
                    .logins
                    .iter()
                    .filter(|login| crate::secrets::is_login(login))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let factory_on = factory.is_some_and(|factory| factory.on);
        let director = factory
            .map(|factory| factory.director.clone())
            .unwrap_or_default();
        let fleet_on = factory_on && !logins.is_empty();
        let host_on = settings
            .project_host
            .get(&project.id)
            .filter(|host| host.on);
        let (logins, host) = if fleet_on {
            (logins, None)
        } else if factory_on {
            reasons.insert(
                project.id,
                no_login_reason("its fleet switch (factory:<project>)"),
            );
            continue;
        } else if let Some(host) = host_on.filter(|host| crate::secrets::is_login(&host.login)) {
            (vec![host.login.clone()], Some(host.clone()))
        } else {
            if let Some(host) = host_on {
                let switch = format!("its {} switch (host:<project>)", host.kind());
                reasons.insert(project.id, no_login_reason(&switch));
            }
            continue;
        };
        let Some(repo) = github_repo(&project.repo) else {
            tracing::warn!(project = %project.id, "factory: the project's repo is not a GitHub repo, so its factory does not run");
            reasons.insert(project.id, NOT_GITHUB_REASON.to_owned());
            continue;
        };
        naming.push((project.id, repo.to_ascii_lowercase()));
        found.push(Watched {
            project: project.id,
            repo,
            login: logins[0].clone(),
            logins,
            host,
            host_login: settings
                .project_host
                .get(&project.id)
                .map(|host| host.login.clone())
                .filter(|login| crate::secrets::is_login(login)),
            director,
        });
    }
    // Repos are compared as a run id folds them: GitHub names are case-insensitive.
    let name = |id: ProjectId| {
        settings
            .project(id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    };
    let mut alone = Vec::new();
    for watched in found {
        let folded = watched.repo.to_ascii_lowercase();
        let others: Vec<String> = naming
            .iter()
            .filter(|(id, repo)| *id != watched.project && *repo == folded)
            .map(|(id, _)| name(*id))
            .collect();
        if others.is_empty() {
            alone.push(watched);
        } else {
            reasons.insert(watched.project, shared_reason(&others));
        }
    }
    (alone, reasons)
}

fn no_login_reason(switch: &str) -> String {
    format!(
        "{switch} is on but it names no valid GitHub login, so the factory does not run; give it one"
    )
}

const NOT_GITHUB_REASON: &str =
    "its repo is not a GitHub repo, so the factory does not run; give it a GitHub clone URL";

/// Why the factory is idle for a project left out because the projects `others` name its repo.
fn shared_reason(others: &[String]) -> String {
    match others {
        [one] => format!(
            "the repo of this project is also named by {one}, a project whose factory is on, so the factory watches neither"
        ),
        _ => format!(
            "the repo of this project is also named by {}, projects whose factories are on, so the factory watches none of them",
            others.join(", ")
        ),
    }
}

/// Writes the status of a project the factory leaves out of its watch, with the `reason`, unless this
/// machine's own status for it already says `reason` and does not hold: not holding, with
/// `reason` as the idle text, in the shape a pass writes for a lease it cannot read. It carries
/// the pass and generation of this machine's stored status, so the count never falls.
fn write_left_out_status(
    store: &Mutex<Store>,
    me: MachineId,
    project: ProjectId,
    reason: String,
) -> Result<(), String> {
    let mut store = lock(store);
    let own = store
        .statuses(project)
        .map_err(|error| format!("the status could not be read: {error}"))?
        .into_iter()
        .find(|(writer, _)| *writer == me)
        .map(|(_, status)| status);
    if own
        .as_ref()
        .is_some_and(|s| !s.holds && s.not_holding.is_none() && s.idle.as_deref() == Some(&reason))
    {
        return Ok(());
    }
    let mut status = pass::idle_not_holding(project, reason);
    if let Some(own) = own {
        status.pass = own.pass;
        status.generation = own.generation;
    }
    pass::store_status(&mut store, me, status)
}

/// A project's lease, as the service uses it.
pub trait Leasing: Send + Sync {
    /// Ticks the lease: see [`Lease::tick`]. Blocking.
    fn tick(&self, highest_seen_generation: u64) -> LeaseState;
    /// The guard of the lease.
    fn guard(&self) -> Arc<dyn Guard>;
    /// Stops acting for good.
    fn release(&self);
}

impl Leasing for Lease {
    fn tick(&self, highest_seen_generation: u64) -> LeaseState {
        Lease::tick(self, highest_seen_generation)
    }

    fn guard(&self) -> Arc<dyn Guard> {
        Arc::new(Lease::guard(self))
    }

    fn release(&self) {
        Lease::release(self);
    }
}

/// One project's lease as [`Leases`] holds it.
#[derive(Clone)]
pub struct Leased {
    /// The project's repo, `owner/name`.
    pub repo: String,
    pub lease: Arc<dyn Leasing>,
    /// What the lease's newest tick said; `None` before its first.
    pub state: Arc<Mutex<Option<LeaseState>>>,
    pub issues: pass::IssuesRead,
}

impl Leased {
    /// The guard to act under and the generation it answers, while the newest tick held the
    /// lease and the guard passes now. `None` otherwise: a machine that does not hold the lease
    /// writes nothing of the project.
    pub fn holding(&self) -> Option<(Arc<dyn Guard>, u64)> {
        if !matches!(*lock(&self.state), Some(LeaseState::Held { .. })) {
            return None;
        }
        let guard = self.lease.guard();
        let generation = guard.check().ok()?;
        Some((guard, generation))
    }
}

/// The leases of the projects this machine runs, by project, shared by the service and the
/// factory routes. The daemon makes one for its life.
#[derive(Default)]
pub struct Leases {
    held: Mutex<BTreeMap<ProjectId, Leased>>,
    book: Arc<pass::Book>,
    unreachable: Mutex<BTreeMap<MachineId, Duration>>,
}

impl Leases {
    pub fn book(&self) -> Arc<pass::Book> {
        self.book.clone()
    }

    pub fn unreachable(&self) -> BTreeMap<MachineId, Duration> {
        lock(&self.unreachable).clone()
    }

    pub(crate) fn found_unreachable(&self, spans: BTreeMap<MachineId, Duration>) {
        *lock(&self.unreachable) = spans;
    }

    /// The lease of `project`, while this machine runs it.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn of(&self, project: ProjectId) -> Option<Leased> {
        lock(&self.held).get(&project).cloned()
    }

    /// The project this machine runs on `repo`, `owner/name` in any case, as a run id folds
    /// it, and its lease. Projects that name one repo are run from none of them, so there is at
    /// most one.
    pub fn of_repo(&self, repo: &str) -> Option<(ProjectId, Leased)> {
        lock(&self.held)
            .iter()
            .find(|(_, leased)| leased.repo.eq_ignore_ascii_case(repo))
            .map(|(project, leased)| (*project, leased.clone()))
    }

    pub fn issues(&self, repo: &str) -> Option<Arc<github::IssueSnapshot>> {
        let (_, leased) = self.of_repo(repo)?;
        lock(&leased.issues).clone()
    }

    /// The projects held.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn projects(&self) -> Vec<ProjectId> {
        lock(&self.held).keys().copied().collect()
    }

    /// Holds `leased` as `project`'s lease, in place of any before it. The service does this
    /// for each project it starts; the routes' tests do it for a lease of their own.
    pub(crate) fn put(&self, project: ProjectId, leased: Leased) {
        lock(&self.held).insert(project, leased);
    }

    /// Lets go of `project`'s lease when it is still `lease`: a lease made again since stays.
    fn clear(&self, project: ProjectId, lease: &Arc<dyn Leasing>) {
        let mut held = lock(&self.held);
        if held
            .get(&project)
            .is_some_and(|leased| Arc::ptr_eq(&leased.lease, lease))
        {
            held.remove(&project);
        }
    }
}

/// A future the host answers with.
pub type Answering<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait ActingCoordinator: Send + Sync {
    fn acting(&self) -> Answering<'_, Result<MachineId, StoreError>>;
    fn room_now(&self, ask: RoomAsk) -> Answering<'_, Result<Reply, StoreError>>;
    fn grant_room(
        &self,
        records: &[HostRun],
        vims: Option<&dyn Vims>,
        vcpu_limit: u32,
        now: Duration,
    ) -> Vec<Grant>;
    fn drop_room(&self);
}

/// What the service needs of the daemon.
pub trait Host: Send + Sync + 'static {
    /// Whether this machine acts as coordinator now; `None` when that cannot be read, which
    /// changes nothing.
    fn acting(&self) -> Answering<'_, Option<bool>>;
    /// GitHub for `watched`, with the machine's hider, as the credential chosen for its repo
    /// and logins ([`Trackers::credential`]), and that credential as a person reads it; `None`
    /// when it has none.
    fn tracker(&self, watched: &Watched) -> Option<(Arc<dyn Commenting>, ActingAs)>;
    /// The first of `logins` this machine holds a usable token for, which is the login a run
    /// acts as; `None` when it holds none; an error when the secret store cannot be read.
    fn acting_login(&self, logins: &[String]) -> Result<Option<String>, String>;
    /// A fingerprint of the token held for `login` now, never the token: a lease made with
    /// another one, or with none, is made again. `None` when none is held; an error when the
    /// secret store cannot be read, which changes nothing.
    fn token_mark(&self, login: &str) -> Result<Option<u64>, String>;
    /// The lease of `watched`.
    fn lease(&self, watched: &Watched) -> Arc<dyn Leasing>;
    /// The worker that calls the fleet.
    fn worker(&self) -> Arc<dyn Worker>;
    /// The `vims` command line, signed in with this machine's Vims token; `None` when it holds
    /// none or the secret store cannot be read, and then every call to Vims waits. Asked each
    /// pass of a project on Vims, so a token that changes is used from the next pass.
    fn vims(&self) -> Option<Arc<dyn Vims>> {
        None
    }
    fn asker(&self) -> Option<Asker> {
        None
    }
    fn grant_room(&self, _now: Duration) {}
    fn drop_room(&self) {}
    /// The machines heard from, this one with them.
    fn online(&self) -> BTreeSet<MachineId>;
    /// Hides the machine's known secrets in text the ledger keeps.
    fn hide(&self) -> Hide;
    /// The bot login (`<slug>[bot]`) of the GitHub App this machine holds for the repo owner
    /// `owner`, which counts as the factory on the owner's projects; `None` when no App is held
    /// for the owner or its slug cannot be read.
    fn bot(&self, owner: &str) -> Option<String>;
}

/// The factory's service.
pub struct Factory<H: Host> {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    host: Arc<H>,
    freshness: Arc<Freshness>,
    clock: Arc<dyn Clock>,
    book: Arc<pass::Book>,
    leases: Arc<Leases>,
    /// What the Vims projects' passes keep from one to the next, one for the daemon.
    vims: Arc<VimsState>,
    skills: Option<PathBuf>,
    pool: Arc<dyn PoolView>,
    lessons: Option<crate::lessons::Sender>,
    relay: Option<Arc<vims::relay::Relay>>,
}

impl<H: Host> Factory<H> {
    /// The service of machine `me` over `host`, read on `clock`, which `freshness` reads too.
    pub fn new(
        store: Arc<Mutex<Store>>,
        me: MachineId,
        host: Arc<H>,
        freshness: Arc<Freshness>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let leases = Arc::<Leases>::default();
        Self {
            store,
            me,
            host,
            freshness,
            clock,
            book: leases.book(),
            leases,
            vims: Arc::default(),
            skills: None,
            pool: Arc::new(Pool::NoGateway),
            lessons: None,
            relay: None,
        }
    }

    #[must_use]
    pub fn with_pool(mut self, pool: Arc<dyn PoolView>) -> Self {
        self.pool = pool;
        self
    }

    /// The same service, keeping each project it runs in `leases`.
    pub fn with_leases(mut self, leases: Arc<Leases>) -> Self {
        self.book = leases.book();
        self.leases = leases;
        self
    }

    #[must_use]
    pub fn with_skills(mut self, hub: PathBuf) -> Self {
        self.skills = Some(hub);
        self
    }

    #[must_use]
    pub fn with_lessons(mut self, sender: crate::lessons::Sender) -> Self {
        self.lessons = Some(sender);
        self
    }

    #[must_use]
    pub fn with_relay(mut self, relay: Arc<vims::relay::Relay>) -> Self {
        self.relay = Some(relay);
        self
    }

    /// Runs the service for ever.
    pub async fn serve(self) {
        let mut running: BTreeMap<ProjectId, Running> = BTreeMap::new();
        let offline = Arc::new(Mutex::new(Offline::default()));
        // What each project left out of the watch was last told, so the log line is
        // written when that changes, not every scan. The status is checked against the store
        // every scan.
        let mut said_left_out: BTreeMap<ProjectId, String> = BTreeMap::new();
        // One lock per project, held by its pass for the whole pass. It outlives the project's
        // tasks: stopping them does not stop a pass on its blocking thread, so a project
        // started again runs no pass until the old one has returned. One per project ever
        // watched, never more.
        let mut alone: BTreeMap<ProjectId, Arc<Mutex<()>>> = BTreeMap::new();
        let granting = Arc::new(AtomicBool::new(false));
        loop {
            let looked = self.clock.now();
            let acting = self.host.acting().await;
            match acting {
                Some(true) if !granting.swap(true, Ordering::SeqCst) => {
                    let (host, now) = (self.host.clone(), self.clock.now());
                    let done = Granting(granting.clone());
                    tokio::task::spawn_blocking(move || {
                        let _done = done;
                        host.grant_room(now);
                    });
                }
                Some(false) => self.host.drop_room(),
                _ => {}
            }
            let want = if acting == Some(true) {
                let store = self.store.clone();
                match tokio::task::spawn_blocking(move || lock(&store).settings()).await {
                    Ok(Ok(settings)) => {
                        let (watched, reasons) = watched_and_left_out(&settings);
                        if reasons != said_left_out && !reasons.is_empty() {
                            tracing::warn!(projects = ?reasons.keys().collect::<Vec<_>>(), "factory: projects are left out of the watch, and say why in their status");
                        }
                        // Every scan checks what the store holds, not what was said last: a
                        // pass still running on its blocking thread when its project became
                        // shared writes its own status after the shared one, and a failed
                        // write is tried again.
                        if !reasons.is_empty() {
                            // The hider reads the secret store, so it runs on the blocking
                            // thread with the writes.
                            let (store, me, hide) = (self.store.clone(), self.me, self.host.hide());
                            let reasons = reasons.clone();
                            let written = tokio::task::spawn_blocking(move || {
                                reasons
                                    .into_iter()
                                    .map(|(project, reason)| {
                                        let done = write_left_out_status(
                                            &store,
                                            me,
                                            project,
                                            hide(&reason),
                                        );
                                        (project, done)
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .await
                            .unwrap_or_default();
                            for (project, done) in written {
                                if let Err(error) = done {
                                    tracing::warn!(%project, "factory: {error}");
                                }
                            }
                        }
                        said_left_out = reasons;
                        Some(watched)
                    }
                    Ok(Err(error)) => {
                        tracing::warn!("factory: the settings could not be read: {error}");
                        None
                    }
                    Err(error) => {
                        tracing::warn!("factory: the settings read did not finish: {error}");
                        None
                    }
                }
            } else if acting == Some(false) {
                // A machine that does not act stops at once, whatever the store says.
                Some(Vec::new())
            } else {
                // Whether it acts could not be read: the projects go on as they are, as when
                // the settings cannot be read. A lease another machine takes stops them.
                None
            };
            let prepared = if let Some(want) = want {
                // The secret store is read on a blocking thread, as the settings are: the
                // login each wanted project acts as, and the token mark of each running one's.
                let running_now: Vec<(ProjectId, Watched)> = running
                    .iter()
                    .map(|(project, run)| (*project, run.watched.clone()))
                    .collect();
                let host = self.host.clone();
                match tokio::task::spawn_blocking(move || {
                    let want: Vec<Watched> = want
                        .into_iter()
                        .map(|mut watched| {
                            match host.acting_login(&watched.logins) {
                                Ok(Some(login)) => watched.login = login,
                                // None held: the first login stays, and the status names it.
                                // Where the App reaches the repo the project still runs: the
                                // session reads the login's token on its own machine, which
                                // placing picks among those that hold the login.
                                Ok(None) => {}
                                Err(error) => {
                                    tracing::warn!(project = %watched.project, "factory: the tokens could not be read: {error}");
                                    // A store that cannot be read says nothing of who acts:
                                    // a project goes on as it runs while its logins stand.
                                    if let Some((_, was)) = running_now
                                        .iter()
                                        .find(|(project, _)| *project == watched.project)
                                        .filter(|(_, was)| was.logins == watched.logins)
                                    {
                                        watched.login = was.login.clone();
                                    }
                                }
                            }
                            watched
                        })
                        .collect();
                    let marks = running_now
                        .into_iter()
                        .map(|(project, was)| (project, host.token_mark(&was.login)))
                        .collect::<BTreeMap<_, _>>();
                    (want, marks)
                })
                .await
                {
                    Ok(read) => Some(read),
                    Err(error) => {
                        tracing::warn!("factory: the logins could not be read: {error}");
                        None
                    }
                }
            } else {
                None
            };
            if let Some((want, marks)) = prepared {
                running.retain(|project, run| {
                    // A lease made with another token than the one held now, or with none, or
                    // whose token could not be given to git, is made again.
                    // A store that cannot be read says nothing of the token: the lease stays.
                    let same = match marks.get(project) {
                        Some(Ok(mark)) => {
                            *mark == run.mark
                                && !(mark.is_some()
                                    && matches!(*lock(&run.state), Some(LeaseState::NoToken)))
                        }
                        Some(Err(error)) => {
                            tracing::warn!(project = %project, "factory: the token could not be read: {error}");
                            true
                        }
                        None => true,
                    };
                    let keep = want.contains(&run.watched) && same;
                    if !keep {
                        run.lease.release();
                        self.leases.clear(*project, &run.lease);
                        // A project still watched (its token changed) starts again below,
                        // and its entry is seeded from its ledger there: its sessions go on,
                        // and so do its runs' Vims waits.
                        if !want.iter().any(|w| w.project == *project) {
                            self.book.forget(*project);
                            self.vims.forget_repo(&run.watched.repo);
                        }
                    }
                    keep
                });
                let starting: Vec<Watched> = want
                    .into_iter()
                    .filter(|watched| !running.contains_key(&watched.project))
                    .collect();
                for (watched, mark, lease) in self.prepare(starting).await {
                    let project = watched.project;
                    let alone = alone.entry(project).or_default().clone();
                    running.insert(
                        project,
                        self.start(watched, mark, lease, offline.clone(), alone),
                    );
                }
            }
            wait(&*self.clock, looked, SCAN).await;
        }
    }

    /// What the projects about to start need from the store and the secret store, on one
    /// blocking thread: each one's entry in the book, seeded from its ledger, so that every
    /// project about to start counts its runs before any pass of any project may claim; the
    /// fingerprint of its token; and its lease. A thread that fails starts none of them, and the
    /// next scan tries again.
    async fn prepare(
        &self,
        starting: Vec<Watched>,
    ) -> Vec<(Watched, Option<u64>, Arc<dyn Leasing>)> {
        if starting.is_empty() {
            return Vec::new();
        }
        let (store, me, host, book) = (
            self.store.clone(),
            self.me,
            self.host.clone(),
            self.book.clone(),
        );
        let prepared = tokio::task::spawn_blocking(move || {
            let ledger = ledger::Ledger::new(store, me, 0, host.hide());
            for watched in &starting {
                if let Err(error) = pass::seed(
                    &book,
                    &ledger,
                    watched.project,
                    &watched.repo,
                    &watched.login,
                ) {
                    tracing::warn!(project = %watched.project, "factory: the project's runs could not be counted: {error}");
                }
            }
            starting
                .into_iter()
                .map(|watched| {
                    let mark = host.token_mark(&watched.login).ok().flatten();
                    let lease = host.lease(&watched);
                    (watched, mark, lease)
                })
                .collect()
        })
        .await;
        prepared.unwrap_or_else(|error| {
            tracing::warn!("factory: the projects could not be prepared: {error}");
            Vec::new()
        })
    }

    /// Starts the lease task and the pass task of `watched`, whose token's fingerprint is `mark`
    /// and whose lease is `lease`. Each pass holds `alone` while it runs.
    fn start(
        &self,
        watched: Watched,
        mark: Option<u64>,
        lease: Arc<dyn Leasing>,
        offline: Arc<Mutex<Offline>>,
        alone: Arc<Mutex<()>>,
    ) -> Running {
        let state: Arc<Mutex<Option<LeaseState>>> = Arc::default();
        let issues = pass::IssuesRead::default();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(lease_task(
            self.store.clone(),
            watched.clone(),
            lease.clone(),
            state.clone(),
            self.freshness.clone(),
            self.clock.clone(),
        ));
        tasks.spawn(pass_task(
            Shared {
                store: self.store.clone(),
                me: self.me,
                host: self.host.clone(),
                book: self.book.clone(),
                clock: self.clock.clone(),
                offline,
                leases: self.leases.clone(),
                kept: Mutex::default(),
                vims: self.vims.clone(),
                skills: self.skills.clone(),
                pool: self.pool.clone(),
                lessons: self.lessons.clone(),
                relay: self.relay.clone(),
            },
            watched.clone(),
            lease.clone(),
            state.clone(),
            issues.clone(),
            alone,
        ));
        self.leases.put(
            watched.project,
            Leased {
                repo: watched.repo.clone(),
                lease: lease.clone(),
                state: state.clone(),
                issues,
            },
        );
        Running {
            watched,
            lease,
            mark,
            state,
            leases: self.leases.clone(),
            _tasks: tasks,
        }
    }
}

/// A project the service runs: dropping it stops its tasks and takes its lease out of
/// [`Leases`].
struct Running {
    watched: Watched,
    lease: Arc<dyn Leasing>,
    /// The fingerprint of the token the lease was made with.
    mark: Option<u64>,
    /// What the lease's newest tick said.
    state: Arc<Mutex<Option<LeaseState>>>,
    leases: Arc<Leases>,
    _tasks: tokio::task::JoinSet<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.leases.clear(self.watched.project, &self.lease);
    }
}

/// What a project's pass task shares with the service.
struct Shared<H: Host> {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    host: Arc<H>,
    book: Arc<pass::Book>,
    clock: Arc<dyn Clock>,
    offline: Arc<Mutex<Offline>>,
    leases: Arc<Leases>,
    kept: Mutex<worker::KeptView>,
    vims: Arc<VimsState>,
    skills: Option<PathBuf>,
    pool: Arc<dyn PoolView>,
    lessons: Option<crate::lessons::Sender>,
    relay: Option<Arc<vims::relay::Relay>>,
}

/// Since when, on the clock, each listed machine has been offline.
#[derive(Debug, Default)]
struct Offline {
    since: BTreeMap<MachineId, Duration>,
}

impl Offline {
    /// How long each listed machine that is not `online` has been unreachable, counted from the
    /// first look that found it so.
    fn update(
        &mut self,
        settings: &SharedSettings,
        online: &BTreeSet<MachineId>,
        now: Duration,
    ) -> BTreeMap<MachineId, Duration> {
        let listed: BTreeSet<MachineId> = settings.machines.iter().map(|m| m.id).collect();
        self.since
            .retain(|machine, _| listed.contains(machine) && !online.contains(machine));
        for machine in listed.iter().filter(|m| !online.contains(m)) {
            self.since.entry(*machine).or_insert(now);
        }
        self.since
            .iter()
            .map(|(machine, since)| (*machine, now.saturating_sub(*since)))
            .collect()
    }
}

/// Waits until `span` has passed on `clock` since `from`.
async fn wait(clock: &dyn Clock, from: Duration, span: Duration) {
    while clock.now().saturating_sub(from) < span {
        tokio::time::sleep(POLL).await;
    }
}

#[derive(Default)]
struct EventGenerations {
    highest: u64,
    read_once: bool,
    marks: BTreeMap<MachineId, u64>,
}

impl EventGenerations {
    fn read(&mut self, store: &Mutex<Store>, repo: &str) -> Result<u64, StoreError> {
        let began = self.reached(store);
        self.read_after(store, repo, began)
    }

    fn reached(&self, store: &Mutex<Store>) -> Result<BTreeMap<MachineId, u64>, StoreError> {
        lock(store).factory_versions()
    }

    fn read_after(
        &mut self,
        store: &Mutex<Store>,
        repo: &str,
        began: Result<BTreeMap<MachineId, u64>, StoreError>,
    ) -> Result<u64, StoreError> {
        let reached = began?;
        let mut failed = None;
        for (writer, version) in reached {
            let above = self.marks.get(&writer).copied().unwrap_or(0);
            let rows = match lock(store).run_event_generations_by(repo, writer, above) {
                Ok(rows) => rows,
                Err(error) => {
                    failed.get_or_insert(error);
                    continue;
                }
            };
            let mut lowest_unread = None;
            for (row_version, row) in rows {
                match row {
                    Ok(generation) => self.highest = self.highest.max(generation),
                    Err(error) => {
                        failed.get_or_insert(error);
                        lowest_unread.get_or_insert(row_version);
                    }
                }
            }
            let mark = match lowest_unread {
                Some(unread) => unread.saturating_sub(1).max(above),
                None => version,
            };
            self.marks.insert(writer, mark);
        }
        match failed {
            Some(error) => Err(error),
            None => {
                self.read_once = true;
                Ok(self.highest)
            }
        }
    }
}

/// What a project's lease says before its first tick, when the generations it must be given
/// could not be read.
const GENERATIONS_UNREAD: &str =
    "the lease waits: the generations of the project's statuses and run events could not be read";

/// Ticks `lease` every [`LEASE_TICK`], for ever.
async fn lease_task(
    store: Arc<Mutex<Store>>,
    watched: Watched,
    lease: Arc<dyn Leasing>,
    state: Arc<Mutex<Option<LeaseState>>>,
    freshness: Arc<Freshness>,
    clock: Arc<dyn Clock>,
) {
    let project = watched.project;
    let generations = Arc::new(Mutex::new(EventGenerations::default()));
    let mut unread = false;
    loop {
        let looked = clock.now();
        let (store2, lease2, repo, generations2) = (
            store.clone(),
            lease.clone(),
            watched.repo.clone(),
            generations.clone(),
        );
        let ticked = tokio::task::spawn_blocking(move || {
            let statuses = lock(&store2).highest_generation(project)?;
            let mut generations = lock(&generations2);
            let (events, error) = match generations.read(&store2, &repo) {
                Ok(highest) => (highest, None),
                Err(error) if generations.read_once => (generations.highest, Some(error)),
                Err(error) => return Err(error),
            };
            Ok::<_, StoreError>((lease2.tick(statuses.max(events)), error))
        })
        .await;
        match ticked {
            Ok(Err(error)) => {
                tracing::warn!(%project, "factory: the lease did not tick: the generations could not be read: {error}");
                // Before any tick, the pass is told why the lease waits.
                lock(&state).get_or_insert(LeaseState::Unknown {
                    reason: GENERATIONS_UNREAD,
                });
            }
            Ok(Ok((tick, error))) => {
                if let Some(error) = error.as_ref().filter(|_| !unread) {
                    tracing::warn!(%project, "factory: the lease ticks with the generations it last read: a run event could not be read: {error}");
                }
                unread = error.is_some();
                if matches!(tick, LeaseState::Held { .. }) && lease.guard().check().is_ok() {
                    freshness.held(project);
                }
                *lock(&state) = Some(tick);
            }
            Err(error) => tracing::warn!(%project, "factory: a lease tick did not finish: {error}"),
        }
        wait(&*clock, looked, LEASE_TICK).await;
    }
}

/// A tracker for a project none of whose logins this machine holds a token for: every call fails, and nothing is
/// called, since the pass reads such a project as holding no token.
struct NoTracker;

impl github::Gh for NoTracker {
    fn gh(&self, _: &[String]) -> Result<String, github::TrackerError> {
        Err(github::TrackerError::Other {
            kind: github::OtherKind::NotStarted,
            message: "this machine holds no token for the project's login".into(),
        })
    }
}

/// Runs the project's pass every `poll_seconds`, once its lease has ticked, for ever.
async fn pass_task<H: Host>(
    shared: Shared<H>,
    watched: Watched,
    lease: Arc<dyn Leasing>,
    state: Arc<Mutex<Option<LeaseState>>>,
    issues: pass::IssuesRead,
    alone: Arc<Mutex<()>>,
) {
    let shared = Arc::new(shared);
    while lock(&state).is_none() {
        tokio::time::sleep(POLL).await;
    }
    let ledger = ledger::Ledger::new(shared.store.clone(), shared.me, 0, shared.host.hide());
    // Shared with the blocking thread, so that a pass that dies outside `pass::run` (which
    // counts its own panics) still leaves the memo, and the failures it counts, as it was.
    let memo = Arc::new(Mutex::new(pass::Memo::telling(issues)));
    let said = Arc::new(Mutex::new(BTreeMap::new()));
    loop {
        let looked = shared.clock.now();
        let (shared2, watched2, lease2, state2, ledger2, memo2, alone2, said2) = (
            shared.clone(),
            watched.clone(),
            lease.clone(),
            state.clone(),
            ledger.clone(),
            memo.clone(),
            alone.clone(),
            said.clone(),
        );
        let ran = tokio::task::spawn_blocking(move || {
            let _alone = lock(&alone2);
            let mut memo = lock(&memo2);
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                one_pass(&shared2, &watched2, &*lease2, &state2, &ledger2, &mut memo)
            }));
            let ran = ran.map(|ran| {
                ran.map(|(poll, report)| {
                    log_run_notes(
                        watched2.project,
                        &report,
                        &mut lock(&said2),
                        &shared2.host.hide(),
                    );
                    poll
                })
            });
            // A pass that could not begin, or died outside `pass::run` (which counts its own
            // panics), is a failed pass too. The panic's own text is left out.
            let (poll, error) = match ran {
                Ok(Ok(poll)) => return poll,
                Ok(Err(why)) => why,
                Err(_) => (
                    Duration::from_secs(u64::from(FactorySettings::default().poll_seconds)),
                    "the pass did not finish".to_owned(),
                ),
            };
            not_begun(
                &shared2, &watched2, &*lease2, &state2, &ledger2, &mut memo, error,
            );
            poll
        })
        .await;
        let poll = match ran {
            Ok(poll) => poll,
            // The pass counted itself failed; a thread that could not even do that is logged.
            Err(error) => {
                tracing::warn!(project = %watched.project, "factory: a pass did not finish: {error}");
                Duration::from_secs(u64::from(FactorySettings::default().poll_seconds))
            }
        };
        wait(&*shared.clock, looked, poll).await;
    }
}

/// One pass of `watched`, on a blocking thread. Answers how long to wait for the next, or that
/// and why the pass could not begin.
fn one_pass<H: Host>(
    shared: &Shared<H>,
    watched: &Watched,
    lease: &dyn Leasing,
    state: &Mutex<Option<LeaseState>>,
    ledger: &ledger::Ledger,
    memo: &mut pass::Memo,
) -> Result<(Duration, pass::PassReport), (Duration, String)> {
    let default = Duration::from_secs(u64::from(FactorySettings::default().poll_seconds));
    let settings = match lock(&shared.store).settings() {
        Ok(settings) => settings,
        Err(error) => return Err((default, format!("the settings could not be read: {error}"))),
    };
    let poll = settings
        .factory
        .as_ref()
        .map_or(default, |f| Duration::from_secs(u64::from(f.poll_seconds)));
    let online = shared.host.online();
    let unreachable = lock(&shared.offline).update(&settings, &online, shared.clock.now());
    shared.leases.found_unreachable(unreachable.clone());
    let fleet = match worker::StoreView::read_kept(
        &mut lock(&shared.kept),
        &lock(&shared.store),
        shared.me,
        online,
        unreachable,
    ) {
        Ok(view) => view,
        Err(error) => return Err((poll, format!("the fleet could not be read: {error}"))),
    };
    let (tracker, lease_state, credential) = tracker_of(shared, watched, state);
    let guard = lease.guard();
    let fleet_worker = shared.host.worker();
    let mut project = run_project(&*shared.host, watched, &settings);
    // A pass reads which unfinished runs were claimed at a host and the project's host runs from
    // the store first, the lock let go before Vims is called: the store's lock is the whole
    // daemon's. A project with a run on a host then reads Vims once, and its worker calls it.
    let (claimed, read) = {
        let store = lock(&shared.store);
        let claimed = match pass::run_hosts(&store, &watched.repo) {
            Ok(claimed) => claimed,
            Err(error) => {
                return Err((
                    poll,
                    format!("the hosts the runs were claimed at could not be read: {error}"),
                ));
            }
        };
        (claimed, store.host_runs(&watched.repo))
    };
    let needs_runs = project.claims_on().is_some() || claimed.values().any(Option::is_some);
    let runs = match read {
        Ok(runs) => runs,
        Err(error) if !needs_runs => {
            tracing::warn!(project = %watched.project, "factory: the host runs could not be read, and no run of the project is on a host: {error}");
            Vec::new()
        }
        Err(error) => {
            return Err((
                poll,
                format!("the Vims host runs could not be read: {error}"),
            ));
        }
    };
    project.finishing = claimed
        .iter()
        .filter_map(|(run, host)| {
            let kind = host.or_else(|| {
                runs.iter()
                    .find(|host_run| &host_run.run == run)
                    .map(|host_run| host_run.body.kind())
            })?;
            Some((run.clone(), kind))
        })
        .collect();
    let left = runs.iter().any(|run| match &run.body {
        HostRunBody::Vims(vims) => !vims.workspaces.is_empty(),
    });
    let host_settings = watched.host.as_ref().or_else(|| {
        (!project.finishing.is_empty() || left || project.overflow.is_some())
            .then(|| settings.project_host.get(&watched.project))
            .flatten()
    });
    let vims: Option<Arc<dyn Vims>> = host_settings.and_then(|_| shared.host.vims());
    let scope = host_settings.map(|host| {
        let HostOptions::Vims(options) = &host.options;
        Scope {
            me: shared.me,
            repo: watched.repo.clone(),
            project: watched.project,
            login: watched.acting_on_host().to_owned(),
            options: options.clone(),
            hide: shared.host.hide(),
        }
    });
    // What a pass reads of Vims: `vims github`, once, which says whether Vims answers and
    // whether the sign-in works, then `templates show` for each template,
    // which give the conditions of P2c's "Claiming".
    let vims_view = scope.as_ref().map(|scope| {
        let ask = Ask {
            login: &scope.login,
            repo: &scope.repo,
            options: &scope.options,
        };
        VimsView::read_asked(
            vims.as_deref(),
            &shared.vims,
            &runs,
            watched.project,
            shared.me,
            shared.clock.now(),
            &ask,
        )
    });
    let vims_view = vims_view.map(|view| match shared.relay.as_deref() {
        Some(relay) => view.with_relay(relay, &runs, watched.project, shared.me),
        None => view,
    });
    let room = vims_view
        .as_ref()
        .and_then(VimsView::readiness)
        .map(|ready| vims_room(&settings, ready, shared.clock.now(), shared.host.asker()));
    let view = HostedView {
        fleet: &fleet,
        host: vims_view
            .as_ref()
            .map(|view| (HostKind::Vims, view as &dyn HostSource)),
    };
    let vims_worker = scope.map(|scope| {
        let worker = VimsWorker::new(
            vims,
            shared.vims.clone(),
            &shared.store,
            &*guard,
            &*tracker,
            scope,
            runs,
        );
        let worker = match &shared.skills {
            Some(hub) => worker.with_skills(hub.clone()),
            None => worker,
        };
        let worker = match &shared.lessons {
            Some(sender) => worker.with_lessons(sender.clone()),
            None => worker,
        };
        let worker = match &shared.relay {
            Some(relay) => worker.with_relay(relay.clone()),
            None => worker,
        };
        match room {
            Some(room) => worker.paced(room),
            None => worker,
        }
    });
    let worker = Routed {
        fleet: &*fleet_worker,
        host: vims_worker.as_ref().map(|w| w as &dyn HostWorker),
    };
    let world = pass::World {
        director: &watched.director,
        credential,
        project: &project,
        lease: &lease_state,
        guard: &*guard,
        tracker: &*tracker,
        worker: &worker,
        view: &view,
        ledger,
        store: &shared.store,
        me: shared.me,
        sending: runs::directing::Sending::process(),
        shared: &settings,
        book: &shared.book,
        clock: &*shared.clock,
        pool: &*shared.pool,
        zone: pressure::zone(),
    };
    Ok((poll, pass::run(&world, memo)))
}

fn log_run_notes(
    project: ProjectId,
    report: &pass::PassReport,
    said: &mut BTreeMap<foundry_proto::factory::RunId, Vec<String>>,
    hide: &Hide,
) {
    let mut notes: BTreeMap<foundry_proto::factory::RunId, Vec<String>> = BTreeMap::new();
    for (run, note) in &report.runs {
        notes.entry(run.clone()).or_default().push(note.clone());
    }
    for (run, notes) in &notes {
        if said.get(run) == Some(notes) {
            continue;
        }
        let shown = hide(&notes.join("; "));
        if notes.iter().any(|note| is_run_error(note)) {
            tracing::warn!(%project, %run, "factory: a run's step failed: {shown}");
        } else {
            tracing::info!(%project, %run, "factory: {shown}");
        }
    }
    if report.failed.is_none() && !report.lease_lost {
        said.retain(|run, _| notes.contains_key(run));
    }
    said.extend(notes);
}

const RUN_ERROR_STARTS: [&str; 2] = ["error:", "an orphan was not archived:"];

fn is_run_error(note: &str) -> bool {
    RUN_ERROR_STARTS
        .iter()
        .any(|start| note.starts_with(start) || note.contains(&format!("; {start}")))
}

fn vims_room(
    settings: &SharedSettings,
    ready: Result<vims::room::Sizes, vims::room::NotReady>,
    now: Duration,
    asker: Option<Asker>,
) -> Room {
    let defaults = FactorySettings::default();
    let factory = settings.factory.as_ref().unwrap_or(&defaults);
    Room {
        ready,
        vcpu_limit: vims::rules::vcpu_limit(settings),
        retry_after: Duration::from_secs(factory.feedback_seconds),
        now,
        poll: Duration::from_secs(u64::from(factory.poll_seconds)),
        asker,
    }
}

/// The project of a pass of `watched`: its repo, and who the factory is there, its login and
/// the bot of the GitHub App `host` holds for the repo's owner ([`Host::bot`]).
fn run_project<H: Host + ?Sized>(
    host: &H,
    watched: &Watched,
    settings: &SharedSettings,
) -> runs::RunProject {
    runs::RunProject {
        id: watched.project,
        repo: watched.repo.clone(),
        fleet_login: watched.login.clone(),
        logins: watched.logins.clone(),
        bot: host.bot(repo_owner(&watched.repo)),
        host: watched.host.as_ref().map(ProjectHost::kind),
        finishing: BTreeMap::new(),
        host_login: watched.host_login.clone(),
        overflow: settings
            .project_host
            .get(&watched.project)
            .filter(|host| host.on && watched.host.is_none())
            .filter(|_| placing::allowed_machines(settings, watched.project).is_none())
            .map(ProjectHost::kind),
    }
}

/// GitHub with the project's credential (the App's installation token where it reaches the repo, else the first login with a token),
/// and what the lease task's newest tick said: no token when none is held.
fn tracker_of<H: Host>(
    shared: &Shared<H>,
    watched: &Watched,
    state: &Mutex<Option<LeaseState>>,
) -> (Arc<dyn Commenting>, LeaseState, Option<ActingAs>) {
    match shared.host.tracker(watched) {
        Some((tracker, acting)) => (
            tracker,
            lock(state).clone().unwrap_or(LeaseState::Unknown {
                reason: "the lease ref has not been read",
            }),
            Some(acting),
        ),
        None => {
            let none: Arc<dyn Commenting> =
                Arc::new(github::Hiding::new(Arc::new(NoTracker), shared.host.hide()));
            (none, LeaseState::NoToken, None)
        }
    }
}

/// Counts and writes a pass of `watched` that could not begin, or died outside [`pass::run`],
/// as [`pass::fail`] does. It reads no fleet and calls no worker.
fn not_begun<H: Host>(
    shared: &Shared<H>,
    watched: &Watched,
    lease: &dyn Leasing,
    state: &Mutex<Option<LeaseState>>,
    ledger: &ledger::Ledger,
    memo: &mut pass::Memo,
    error: String,
) {
    let (tracker, lease_state, credential) = tracker_of(shared, watched, state);
    let guard = lease.guard();
    let (project, settings) = not_begun_project(&*shared.host, watched, &shared.store);
    let fleet = worker::StoreView::default();
    let view = HostedView {
        fleet: &fleet,
        host: None,
    };
    let world = pass::World {
        director: &watched.director,
        credential,
        project: &project,
        lease: &lease_state,
        guard: &*guard,
        tracker: &*tracker,
        worker: &NoWorker,
        view: &view,
        ledger,
        store: &shared.store,
        me: shared.me,
        sending: runs::directing::Sending::process(),
        shared: &settings,
        book: &shared.book,
        clock: &*shared.clock,
        pool: &*shared.pool,
        zone: pressure::zone(),
    };
    pass::fail(&world, memo, error);
}

fn not_begun_project<H: Host + ?Sized>(
    host: &H,
    watched: &Watched,
    store: &Mutex<Store>,
) -> (runs::RunProject, SharedSettings) {
    let settings = lock(store).settings().unwrap_or_else(|error| {
        tracing::warn!(
            project = %watched.project,
            "factory: a pass that did not begin read no settings, so it does not overflow: {error}"
        );
        SharedSettings::default()
    });
    (run_project(host, watched, &settings), settings)
}

/// The worker of a pass that did not begin: it is never called, and every call would fail.
struct NoWorker;

impl NoWorker {
    fn refused() -> worker::WorkerError {
        worker::WorkerError::Failed("the pass did not begin".into())
    }
}

impl Worker for NoWorker {
    fn create(
        &self,
        _: worker::Target,
        _: worker::CreateWorkspace,
    ) -> Result<foundry_proto::ids::WorkspaceId, worker::WorkerError> {
        Err(Self::refused())
    }
    fn start_session(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: crate::sessions::factory::FactoryStart,
        _: messages::Message,
    ) -> Result<foundry_proto::ids::SessionId, worker::WorkerError> {
        Err(Self::refused())
    }
    fn start_gate_session(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: crate::sessions::factory::GateStart,
        _: messages::Message,
    ) -> Result<foundry_proto::ids::SessionId, worker::WorkerError> {
        Err(Self::refused())
    }
    fn factory_file(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: worker::FactoryFile,
        _: &str,
    ) -> Result<worker::FileRead, worker::WorkerError> {
        Err(Self::refused())
    }
    fn start_review(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: worker::ReviewStart,
    ) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn review_state(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: &str,
    ) -> Result<worker::ReviewRead, worker::WorkerError> {
        Err(Self::refused())
    }
    fn start_arbiter(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: worker::RulingStart,
    ) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn arbiter_state(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: &str,
    ) -> Result<worker::RulingRead, worker::WorkerError> {
        Err(Self::refused())
    }
    fn stop_arbiter(
        &self,
        _: foundry_proto::ids::WorkspaceId,
    ) -> Result<worker::RulingStop, worker::WorkerError> {
        Err(Self::refused())
    }
    fn start_director(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: worker::DirectorStart,
    ) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn director_state(
        &self,
        _: foundry_proto::ids::WorkspaceId,
        _: &str,
        _: &str,
    ) -> Result<worker::DirectorRead, worker::WorkerError> {
        Err(Self::refused())
    }
    fn already_resumed(
        &self,
        _: foundry_proto::ids::SessionId,
        _: &foundry_proto::factory::RunId,
    ) -> Result<Option<worker::Resumed>, worker::ResumeRefused> {
        Err(worker::ResumeRefused::Failed(
            "the pass did not begin".into(),
        ))
    }

    fn resume_session(
        &self,
        _: foundry_proto::ids::SessionId,
        _: crate::sessions::factory::FactoryStart,
        _: messages::Message,
        _: Option<u64>,
    ) -> Result<worker::Resumed, worker::ResumeRefused> {
        Err(worker::ResumeRefused::Failed(
            "the pass did not begin".into(),
        ))
    }
    fn send(
        &self,
        _: foundry_proto::ids::SessionId,
        _: messages::Message,
        _: Option<u64>,
    ) -> Result<u64, crate::sessions::factory::SendRefused> {
        Err(crate::sessions::factory::SendRefused::Failed {
            reason: "the pass did not begin".into(),
            prompts: None,
        })
    }
    fn turn(
        &self,
        _: foundry_proto::ids::SessionId,
        _: u64,
    ) -> Result<crate::sessions::turns::TurnText, worker::WorkerError> {
        Err(Self::refused())
    }
    fn tail(&self, _: foundry_proto::ids::TerminalId) -> Result<String, worker::WorkerError> {
        Err(Self::refused())
    }
    fn end_sessions(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn archive(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn advance(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn rest(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn wake(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
    fn keep(&self, _: foundry_proto::ids::WorkspaceId) -> Result<(), worker::WorkerError> {
        Err(Self::refused())
    }
}

/// The lease's token source for a project over `repo` with `logins`: at each git call, the
/// label and token [`Trackers::git_token`] gives, made into the git auth written under `home`.
/// `None` when there is no token to give, so the lease holds nothing that call.
fn lease_source(
    trackers: Trackers,
    repo: String,
    logins: Vec<String>,
    home: PathBuf,
) -> lease::AuthSource {
    Arc::new(move || {
        let (label, token) = trackers.git_token(&repo, &logins)?;
        match crate::git_auth::GitAuth::with_token(&label, &token, &home) {
            Ok(auth) => Some(auth),
            Err(error @ crate::git_auth::NoToken::Askpass { .. }) => {
                tracing::warn!(%repo, "factory: the lease has no token: {error}");
                None
            }
            Err(_) => None,
        }
    })
}

/// The `vims` command line signed in with the `vims` secret of `secrets`, timing each call on
/// `clock`; `None` when no token is held, or a blank one, or the store cannot be read. The
/// warning for a store that cannot be read names no secret: the error never holds a value.
fn vims_client(secrets: &dyn Secrets, clock: Arc<dyn Clock>) -> Option<Arc<dyn Vims>> {
    match secrets.get(crate::secrets::VIMS) {
        Ok(Some(token)) if !token.trim().is_empty() => {
            Some(Arc::new(vims::VimsCli::new(token.trim(), clock)))
        }
        Ok(_) => None,
        Err(error) => {
            tracing::warn!("factory: the Vims token could not be read: {error}");
            None
        }
    }
}

/// The daemon's [`Host`].
pub struct Daemon {
    reach: fleet::Reach,
    asker: Asker,
    coordinator: Arc<dyn ActingCoordinator>,
    secrets: Arc<dyn Secrets>,
    clock: Arc<dyn Clock>,
    trackers: Trackers,
    home: PathBuf,
    runtime: tokio::runtime::Handle,
}

impl Host for Daemon {
    fn acting(&self) -> Answering<'_, Option<bool>> {
        Box::pin(async move {
            match self.coordinator.acting().await {
                Ok(acting) => Some(acting == self.reach.peers.me()),
                Err(error) => {
                    tracing::warn!("factory: the acting coordinator could not be read: {error}");
                    None
                }
            }
        })
    }

    fn tracker(&self, watched: &Watched) -> Option<(Arc<dyn Commenting>, ActingAs)> {
        let (gh, acting) = self.trackers.tracker(&watched.repo, &watched.logins)?;
        let (trackers, repo, logins) = (
            self.trackers.clone(),
            watched.repo.clone(),
            watched.logins.clone(),
        );
        let poster: github::Posting = Arc::new(move || trackers.review_poster(&repo, &logins));
        let arbiter =
            self.trackers
                .arbiter_posting(&watched.director, &watched.repo, &watched.logins);
        let director = self
            .trackers
            .director_posting(&watched.repo, &watched.logins);
        Some((
            Arc::new(
                github::Hiding::new(Arc::new(gh), self.hide())
                    .with_poster(poster)
                    .with_arbiter_poster(arbiter)
                    .with_ruling_poster(self.trackers.ruling_posting())
                    .with_director_poster(director)
                    .with_council_poster(self.trackers.council_posting()),
            ),
            acting,
        ))
    }

    fn acting_login(&self, logins: &[String]) -> Result<Option<String>, String> {
        first_login_with_token(&*self.secrets, logins).map_err(|error| error.to_string())
    }

    fn token_mark(&self, login: &str) -> Result<Option<u64>, String> {
        token_mark_in(&*self.secrets, login)
    }

    fn lease(&self, watched: &Watched) -> Arc<dyn Leasing> {
        // Each git call asks for its token: an installation token is never used past its
        // expiry, and a login's token that was changed or removed is not kept.
        let source = lease_source(
            self.trackers.clone(),
            watched.repo.clone(),
            watched.logins.clone(),
            self.home.clone(),
        );
        let dir = self
            .home
            .join("factory")
            .join("leases")
            .join(watched.project.to_string());
        Arc::new(Lease::with_source(
            watched.project,
            watched.remote_url(),
            source,
            self.clock.clone(),
            self.reach.peers.me(),
            dir,
        ))
    }

    fn worker(&self) -> Arc<dyn Worker> {
        Arc::new(fleet::FleetWorker::new(
            self.reach.clone(),
            self.runtime.clone(),
        ))
    }

    fn vims(&self) -> Option<Arc<dyn Vims>> {
        vims_client(&*self.secrets, self.clock.clone())
    }

    fn asker(&self) -> Option<Asker> {
        Some(self.asker.clone())
    }

    fn grant_room(&self, now: Duration) {
        grant_room(
            &self.reach.store,
            &*self.coordinator,
            self.vims().as_deref(),
            now,
        );
    }

    fn drop_room(&self) {
        self.coordinator.drop_room();
    }

    fn online(&self) -> BTreeSet<MachineId> {
        self.reach.peers.online()
    }

    fn hide(&self) -> Hide {
        let secrets = self.secrets.clone();
        Arc::new(move |text: &str| crate::secrets::hide_known(text, &*secrets))
    }

    fn bot(&self, owner: &str) -> Option<String> {
        self.trackers.bot(owner)
    }
}

struct Granting(Arc<AtomicBool>);

impl Drop for Granting {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub fn grant_room(
    store: &Mutex<Store>,
    coordinator: &dyn ActingCoordinator,
    vims: Option<&dyn Vims>,
    now: Duration,
) {
    let read = {
        let store = lock(store);
        store
            .settings()
            .and_then(|settings| Ok((settings, store.host_runs_beside("")?)))
    };
    match read {
        Ok((settings, records)) => {
            coordinator.grant_room(&records, vims, vims::rules::vcpu_limit(&settings), now);
        }
        Err(error) => {
            tracing::warn!("factory: no Vims room was granted this pass: {error}");
        }
    }
}

impl Factory<Daemon> {
    /// The daemon's factory service, for ever, keeping each project it runs in `leases` and
    /// reading tokens from the secret store `trackers` holds: see the module's words.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        reach: fleet::Reach,
        asker: Asker,
        coordinator: Arc<dyn ActingCoordinator>,
        trackers: Trackers,
        freshness: Arc<Freshness>,
        clock: Arc<dyn Clock>,
        home: PathBuf,
        leases: Arc<Leases>,
        pool: Arc<dyn PoolView>,
        lessons: crate::lessons::Sender,
        relay: Arc<vims::relay::Relay>,
    ) {
        let (store, me) = (reach.store.clone(), reach.peers.me());
        let host = Arc::new(Daemon {
            reach,
            asker,
            coordinator,
            secrets: trackers.secrets.clone(),
            clock: clock.clone(),
            trackers,
            home: home.clone(),
            runtime: tokio::runtime::Handle::current(),
        });
        let factory = Factory::new(store, me, host, freshness, clock).with_leases(leases);
        let factory = match crate::skills::hub::path(std::env::var_os("HOME")) {
            Some(hub) => factory.with_skills(hub),
            None => factory,
        };
        factory
            .with_pool(pool)
            .with_lessons(lessons)
            .with_relay(relay)
            .serve()
            .await;
    }
}

/// Test doubles of the leases handle, shared by its tests and the factory routes' tests.
#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod testing {
    use std::sync::Arc;

    use super::Leasing;
    use super::lease::LeaseState;
    use super::worker::Guard;

    /// A lease whose every tick says `state` and whose guard is `guard`.
    pub(crate) struct Fixed {
        pub(crate) state: LeaseState,
        pub(crate) guard: Arc<dyn Guard>,
    }

    impl Leasing for Fixed {
        fn tick(&self, _: u64) -> LeaseState {
            self.state.clone()
        }
        fn guard(&self) -> Arc<dyn Guard> {
            self.guard.clone()
        }
        fn release(&self) {}
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, FactoryStatus, NotHolding, ProjectFactory,
    };
    use foundry_proto::settings::Project;

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::credential::{Bots, MINT_BACKOFF, REACH_KEPT};
    use crate::factory::github::{Gh, Hiding, TrackerError};
    use crate::factory::ledger::testing::open_store;
    use crate::factory::pass::testing::{Hub, LOGIN};
    use crate::factory::worker::{AlwaysHeld, FakeWorker};
    use crate::git_auth::usable_token;
    use crate::store::Applied;
    use foundry_proto::hex::Hex;

    fn me() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x1))
    }

    fn project(n: u128) -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x7000 + n))
    }

    #[derive(serde::Deserialize)]
    struct RepoCase {
        url: String,
        repo: Option<String>,
    }

    #[derive(serde::Deserialize)]
    struct RepoCases {
        cases: Vec<RepoCase>,
    }

    #[test]
    fn every_shared_clone_url_names_the_repo_it_says() {
        let RepoCases { cases } =
            serde_json::from_str(include_str!("../../../../web/src/github_repo_cases.json"))
                .unwrap();
        assert!(!cases.is_empty());
        for RepoCase { url, repo } in cases {
            assert_eq!(github_repo(&url), repo, "{url:?}");
        }
    }

    #[test]
    fn only_projects_whose_factory_is_on_with_a_login_and_a_github_repo_are_watched() {
        let mut settings = SharedSettings::default();
        for (n, repo) in [
            (1, "https://github.com/o/one"),
            (2, "https://github.com/o/two"),
            (3, "https://gitlab.com/o/three"),
            (4, "https://github.com/o/four"),
        ] {
            settings.projects.push(Project {
                id: project(n),
                name: format!("p{n}"),
                repo: repo.into(),
            });
        }
        let on = |login: &str| ProjectFactory {
            on: true,
            logins: vec![login.into()],
            paused: false,
            ..Default::default()
        };
        settings.project_factory.insert(project(1), on("bot"));
        settings.project_factory.insert(
            project(2),
            ProjectFactory {
                on: false,
                ..on("bot")
            },
        );
        settings.project_factory.insert(project(3), on("bot"));
        settings.project_factory.insert(project(4), on(""));
        assert_eq!(
            watched(&settings),
            vec![Watched {
                project: project(1),
                repo: "o/one".into(),
                login: "bot".into(),
                logins: vec!["bot".into()],
                host: None,
                host_login: None,
                director: String::new(),
            }]
        );
    }

    fn vims_host(login: &str) -> foundry_proto::factory::ProjectHost {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
        ProjectHost {
            on: true,
            paused: false,
            login: login.into(),
            options: HostOptions::Vims(VimsOptions {
                template: "widgets".into(),
                gate_template: String::new(),
            }),
        }
    }

    fn settings_of(repo: &str) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings.projects.push(Project {
            id: project(1),
            name: "p1".into(),
            repo: repo.into(),
        });
        settings
    }

    /// A project whose host is on and whose factory is off is watched at its host, acting as
    /// the host's login and no other.
    #[test]
    fn a_project_on_vims_with_its_factory_off_is_watched_as_the_hosts_login() {
        for factory in [
            None,
            Some(ProjectFactory {
                on: false,
                logins: vec!["fleet".into()],
                ..Default::default()
            }),
        ] {
            let mut settings = settings_of("https://github.com/o/one");
            settings.project_host.insert(project(1), vims_host("tom"));
            if let Some(factory) = factory {
                settings.project_factory.insert(project(1), factory);
            }
            assert_eq!(
                watched(&settings),
                vec![Watched {
                    project: project(1),
                    repo: "o/one".into(),
                    login: "tom".into(),
                    logins: vec!["tom".into()],
                    host: Some(vims_host("tom")),
                    host_login: Some("tom".into()),
                    director: String::new(),
                }]
            );
        }
    }

    #[test]
    fn a_project_with_both_its_factory_and_its_host_on_is_watched_on_the_fleet() {
        let mut settings = settings_of("https://github.com/o/one");
        settings.project_host.insert(project(1), vims_host("tom"));
        settings.project_factory.insert(
            project(1),
            ProjectFactory {
                on: true,
                logins: vec!["fleet".into()],
                ..Default::default()
            },
        );
        assert_eq!(
            watched(&settings),
            vec![Watched {
                project: project(1),
                repo: "o/one".into(),
                login: "fleet".into(),
                logins: vec!["fleet".into()],
                host: None,
                host_login: Some("tom".into()),
                director: String::new(),
            }]
        );
    }

    #[test]
    fn a_host_that_is_off_or_has_no_usable_login_or_a_repo_off_github_is_not_watched() {
        let mut off = vims_host("tom");
        off.on = false;
        for (repo, host) in [
            ("https://github.com/o/one", off),
            ("https://github.com/o/one", vims_host("")),
            ("https://github.com/o/one", vims_host("bad/login")),
            ("https://gitlab.com/o/one", vims_host("tom")),
        ] {
            let mut settings = settings_of(repo);
            settings.project_host.insert(project(1), host);
            assert_eq!(watched(&settings), vec![], "{repo}");
        }
    }

    /// A pass's project knows the host it is on, by kind.
    #[test]
    fn a_passs_project_names_the_kind_of_its_host() {
        let watched = Watched {
            project: project(1),
            repo: "o/one".into(),
            login: "tom".into(),
            logins: vec!["tom".into()],
            host: Some(vims_host("tom")),
            host_login: Some("tom".into()),
            director: String::new(),
        };
        let host = fake_host();
        assert_eq!(
            run_project(&*host, &watched, &SharedSettings::default()).host,
            Some(foundry_proto::factory::HostKind::Vims)
        );
        let fleet = Watched {
            host: None,
            ..watched
        };
        assert_eq!(
            run_project(&*host, &fleet, &SharedSettings::default()).host,
            None
        );
    }

    mod each_run_as_its_own_hosts_login {
        use super::*;

        fn fleet_on_and_host_off(host_login: &str) -> SharedSettings {
            let mut settings = settings_of("https://github.com/o/one");
            let mut host = vims_host(host_login);
            host.on = false;
            settings.project_host.insert(project(1), host);
            settings.project_factory.insert(
                project(1),
                ProjectFactory {
                    on: true,
                    logins: vec!["fleet".into(), "spare".into()],
                    ..Default::default()
                },
            );
            settings
        }

        #[test]
        fn a_fleet_project_keeps_its_hosts_login_while_the_host_is_off() {
            let found = watched(&fleet_on_and_host_off("tom"));
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].login, "fleet");
            assert_eq!(
                found[0].logins,
                vec!["fleet".to_owned(), "spare".to_owned()]
            );
            assert_eq!(found[0].host, None);
            assert_eq!(found[0].host_login.as_deref(), Some("tom"));
        }

        #[test]
        fn an_edit_of_the_fleets_logins_leaves_the_hosts_login() {
            let mut settings = fleet_on_and_host_off("tom");
            settings
                .project_factory
                .get_mut(&project(1))
                .unwrap()
                .logins = vec!["other".into()];
            let found = watched(&settings);
            assert_eq!(found[0].login, "other");
            assert_eq!(found[0].host_login.as_deref(), Some("tom"));
        }

        #[test]
        fn a_host_login_that_is_no_login_is_not_read() {
            let found = watched(&fleet_on_and_host_off("bad/login"));
            assert_eq!(found[0].host_login, None);
        }

        #[test]
        fn a_passs_project_carries_the_hosts_login() {
            let settings = fleet_on_and_host_off("tom");
            let found = watched(&settings);
            let host = fake_host();
            let project = run_project(&*host, &found[0], &settings);
            assert_eq!(project.fleet_login, "fleet");
            assert_eq!(project.host_login.as_deref(), Some("tom"));
        }

        #[test]
        fn what_the_host_is_asked_for_is_the_hosts_login_and_else_the_fleets() {
            let found = watched(&fleet_on_and_host_off("tom"));
            assert_eq!(found[0].acting_on_host(), "tom");
            let none = Watched {
                host_login: None,
                ..found[0].clone()
            };
            assert_eq!(none.acting_on_host(), "fleet");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_with_two_logins_acts_as_the_one_with_a_token_whatever_the_hosts_login() {
            let (_dir, store) = open_store();
            let mut settings = settings_with(&[(1, "a")]);
            settings
                .project_factory
                .get_mut(&project(1))
                .unwrap()
                .logins = vec!["a".into(), "b".into()];
            let mut host = vims_host("vims-login");
            host.on = false;
            settings.project_host.insert(project(1), host);
            store.lock().unwrap().apply_settings(settings).unwrap();
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("the project runs as b", || {
                    *host2.made_as.lock().unwrap() == ["b"]
                })
            })
            .await
            .unwrap();
            assert_eq!(*host.made_as.lock().unwrap(), ["b"]);
            running.abort();
        }
    }

    /// A secret store that cannot be read.
    struct Unreadable;

    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
            Err(crate::secrets::SecretsError::Unreadable {
                path: "/secrets".into(),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
            unreachable!("nothing is written")
        }
        fn update(
            &self,
            _: &str,
            _: crate::secrets::Edit<'_>,
        ) -> Result<(), crate::secrets::SecretsError> {
            unreachable!("nothing is written")
        }
    }

    /// The daemon's Vims client is made from the machine's `vims` secret: a set one gives a
    /// client, an unset or blank one none, and a store that cannot be read none, with a warning
    /// that holds no value.
    #[test]
    fn a_vims_client_is_made_from_the_machines_token_and_from_nothing_else() {
        let secrets = crate::secrets::MemorySecrets::default();
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
        assert!(vims_client(&secrets, clock.clone()).is_none());
        secrets.set(crate::secrets::VIMS, " \n").unwrap();
        assert!(vims_client(&secrets, clock.clone()).is_none());
        secrets
            .set(crate::secrets::VIMS, "vims-token-0123456789\n")
            .unwrap();
        assert!(vims_client(&secrets, clock.clone()).is_some());
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        assert!(vims_client(&Unreadable, clock).is_none());
        let text = logged.text();
        assert!(text.contains("Vims token could not be read"), "{text}");
        assert!(!text.contains("vims-token"), "{text}");
    }

    #[test]
    fn a_host_gives_no_vims_client_unless_it_holds_a_token() {
        let host = fake_host();
        assert!(host.vims().is_none());
    }

    #[test]
    fn a_watched_project_keeps_its_valid_logins_in_order_and_starts_with_the_first() {
        let mut settings = SharedSettings::default();
        settings.projects.push(Project {
            id: project(1),
            name: "p1".into(),
            repo: "https://github.com/o/one".into(),
        });
        let mut factory = ProjectFactory {
            on: true,
            logins: vec!["bad/name".into(), "first".into(), "second".into()],
            ..Default::default()
        };
        settings.project_factory.insert(project(1), factory.clone());
        let found = watched(&settings);
        assert_eq!(found[0].login, "first");
        assert_eq!(found[0].logins, ["first", "second"]);
        // A changed list is a changed project, which the service restarts.
        factory.logins = vec!["second".into(), "first".into()];
        settings.project_factory.insert(project(1), factory.clone());
        assert_ne!(watched(&settings), found);
        factory.logins = vec!["bad/name".into()];
        settings.project_factory.insert(project(1), factory);
        assert!(watched(&settings).is_empty());
    }

    mod the_arbiter_login {
        use super::*;

        fn one(arbiter: &str) -> SharedSettings {
            let mut settings = SharedSettings::default();
            settings.projects.push(Project {
                id: project(1),
                name: "p1".into(),
                repo: "https://github.com/o/one".into(),
            });
            settings.project_factory.insert(
                project(1),
                ProjectFactory {
                    on: true,
                    logins: vec!["bot".into()],
                    arbiter: arbiter.into(),
                    director: "foundry-director".into(),
                    ..Default::default()
                },
            );
            settings
        }

        #[test]
        fn a_stored_arbiter_login_is_not_read_into_the_watched_project() {
            assert_eq!(watched(&one("foundry-arbiter")), watched(&one("")));
            assert_eq!(watched(&one("foundry-arbiter")), watched(&one("other-bot")));
            assert_eq!(
                watched(&one("foundry-arbiter"))[0].director,
                "foundry-director"
            );
        }
    }

    mod the_director_login {
        use super::*;

        fn one(director: &str) -> SharedSettings {
            let mut settings = SharedSettings::default();
            settings.projects.push(Project {
                id: project(1),
                name: "p1".into(),
                repo: "https://github.com/o/one".into(),
            });
            settings.project_factory.insert(
                project(1),
                ProjectFactory {
                    on: true,
                    logins: vec!["bot".into()],
                    director: director.into(),
                    ..Default::default()
                },
            );
            settings
        }

        #[test]
        fn a_watched_project_carries_the_director_login_its_setting_names() {
            assert_eq!(
                watched(&one("foundry-director"))[0].director,
                "foundry-director"
            );
            assert_eq!(watched(&one(""))[0].director, "");
        }

        #[test]
        fn a_changed_director_login_is_a_changed_project_the_service_restarts() {
            assert_ne!(
                watched(&one("foundry-director")),
                watched(&one("other-director"))
            );
        }
    }

    // ----- the service over fakes -----

    /// A lease that always holds, or holds no token, and counts its releases.
    struct FakeLease {
        state: LeaseState,
        released: AtomicBool,
        ticks: AtomicUsize,
        given: Mutex<Vec<u64>>,
    }

    impl Leasing for FakeLease {
        fn tick(&self, highest: u64) -> LeaseState {
            self.given.lock().unwrap().push(highest);
            self.ticks.fetch_add(1, Ordering::SeqCst);
            self.state.clone()
        }
        fn guard(&self) -> Arc<dyn Guard> {
            Arc::new(AlwaysHeld(1))
        }
        fn release(&self) {
            self.released.store(true, Ordering::SeqCst);
        }
    }

    /// A tracker whose every call waits until it is let go.
    struct Slow {
        inner: Arc<Hub>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        entered: AtomicBool,
    }

    impl crate::factory::github::Gh for Slow {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.entered.store(true, Ordering::SeqCst);
            let (open, turned) = &*self.gate;
            let mut open = open.lock().unwrap();
            while !*open {
                open = turned.wait(open).unwrap();
            }
            self.inner.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.inner, repo)
        }
    }

    struct FakeHost {
        acting: AtomicBool,
        /// Whether this machine acts cannot be read.
        acting_unread: AtomicBool,
        /// What every lease made from now on ticks, in place of the token's rule.
        ticks_as: Mutex<Option<LeaseState>>,
        trackers: Mutex<BTreeMap<String, Arc<dyn Commenting>>>,
        /// The token mark of each login; a login with a tracker and none here is marked 1.
        marks: Mutex<BTreeMap<String, u64>>,
        /// The secret store cannot be read.
        unreadable: AtomicBool,
        /// Every lease made, in order.
        made: Mutex<Vec<(ProjectId, Arc<FakeLease>)>>,
        /// The acting login of each lease made, in order.
        made_as: Mutex<Vec<String>>,
        leases: Mutex<BTreeMap<ProjectId, Arc<FakeLease>>>,
        worker: Arc<FakeWorker>,
        /// The App bot held for each owner; an owner not here has none.
        bots: Mutex<BTreeMap<String, String>>,
        /// The Vims the machine's token signs in to; `None` when it holds none.
        vims: Mutex<Option<Arc<crate::factory::vims::FakeVims>>>,
        passes: Mutex<BTreeMap<String, usize>>,
        worker_dies_once: AtomicBool,
        worker_dies_always: AtomicBool,
        worker_died: AtomicBool,
        hider: Mutex<Option<Hide>>,
        probing: AtomicBool,
        async_calls: AtomicUsize,
        blocking_hides: AtomicUsize,
        async_hidings: Arc<AtomicUsize>,
        grants: Mutex<Vec<Duration>>,
        drops: AtomicUsize,
        peers: Mutex<BTreeSet<MachineId>>,
    }

    impl FakeHost {
        fn mark(&self, login: &str) -> Result<Option<u64>, String> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err("the secret store cannot be read".into());
            }
            let held = self.trackers.lock().unwrap().contains_key(login);
            Ok(held.then(|| self.marks.lock().unwrap().get(login).copied().unwrap_or(1)))
        }
        fn probe_async_call(&self) {
            if self.probing.load(Ordering::SeqCst) && !may_block() {
                self.async_calls.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn passes(&self, login: &str) -> usize {
            self.passes.lock().unwrap().get(login).copied().unwrap_or(0)
        }
        fn ticks(&self, project: ProjectId) -> usize {
            self.leases
                .lock()
                .unwrap()
                .get(&project)
                .map_or(0, |lease| lease.ticks.load(Ordering::SeqCst))
        }
        fn given(&self, project: ProjectId) -> Vec<u64> {
            self.leases
                .lock()
                .unwrap()
                .get(&project)
                .map(|lease| lease.given.lock().unwrap().clone())
                .unwrap_or_default()
        }
    }

    impl Host for FakeHost {
        fn acting(&self) -> Answering<'_, Option<bool>> {
            let acting = self.acting.load(Ordering::SeqCst);
            let unread = self.acting_unread.load(Ordering::SeqCst);
            Box::pin(async move { (!unread).then_some(acting) })
        }
        fn tracker(&self, watched: &Watched) -> Option<(Arc<dyn Commenting>, ActingAs)> {
            *self
                .passes
                .lock()
                .unwrap()
                .entry(watched.login.clone())
                .or_default() += 1;
            let tracker = self.trackers.lock().unwrap().get(&watched.login).cloned()?;
            Some((
                tracker,
                ActingAs::Login {
                    login: watched.login.clone(),
                },
            ))
        }
        fn acting_login(&self, logins: &[String]) -> Result<Option<String>, String> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err("the secret store cannot be read".into());
            }
            let trackers = self.trackers.lock().unwrap();
            Ok(logins.iter().find(|l| trackers.contains_key(*l)).cloned())
        }
        fn token_mark(&self, login: &str) -> Result<Option<u64>, String> {
            self.probe_async_call();
            self.mark(login)
        }
        fn lease(&self, watched: &Watched) -> Arc<dyn Leasing> {
            self.probe_async_call();
            let held = self.mark(&watched.login).ok().flatten().is_some();
            let lease = Arc::new(FakeLease {
                state: self.ticks_as.lock().unwrap().clone().unwrap_or(if held {
                    LeaseState::Held { generation: 1 }
                } else {
                    LeaseState::NoToken
                }),
                released: AtomicBool::new(false),
                ticks: AtomicUsize::new(0),
                given: Mutex::new(Vec::new()),
            });
            self.made
                .lock()
                .unwrap()
                .push((watched.project, lease.clone()));
            self.made_as.lock().unwrap().push(watched.login.clone());
            self.leases
                .lock()
                .unwrap()
                .insert(watched.project, lease.clone());
            lease
        }
        fn worker(&self) -> Arc<dyn Worker> {
            if self.worker_dies_once.swap(false, Ordering::SeqCst)
                || self.worker_dies_always.load(Ordering::SeqCst)
            {
                self.worker_died.store(true, Ordering::SeqCst);
                panic!("the host could not make a worker");
            }
            self.worker.clone()
        }
        fn vims(&self) -> Option<Arc<dyn Vims>> {
            let vims = self.vims.lock().unwrap().clone()?;
            Some(vims)
        }
        fn grant_room(&self, now: Duration) {
            self.grants.lock().unwrap().push(now);
        }
        fn drop_room(&self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
        fn online(&self) -> BTreeSet<MachineId> {
            let mut online = self.peers.lock().unwrap().clone();
            online.insert(me());
            online
        }
        fn bot(&self, owner: &str) -> Option<String> {
            self.bots.lock().unwrap().get(owner).cloned()
        }
        fn hide(&self) -> Hide {
            let hider = self
                .hider
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| Arc::new(|text: &str| text.to_owned()));
            if !self.probing.load(Ordering::SeqCst) {
                return hider;
            }
            if may_block() {
                self.blocking_hides.fetch_add(1, Ordering::SeqCst);
            }
            let async_hidings = self.async_hidings.clone();
            Arc::new(move |text: &str| {
                if !may_block() {
                    async_hidings.fetch_add(1, Ordering::SeqCst);
                }
                hider(text)
            })
        }
    }

    fn shown() -> github::Hider {
        Arc::new(|text: &str| text.to_owned())
    }

    /// Settings with a project per `(n, login)`, each on.
    fn settings_with(projects: &[(u128, &str)]) -> SharedSettings {
        let mut settings = SharedSettings {
            seq: 1,
            factory: Some(FactorySettings::default()),
            ..SharedSettings::default()
        };
        for (n, login) in projects {
            settings.projects.push(Project {
                id: project(*n),
                name: format!("p{n}"),
                // One repo each, as the fake GitHub's own for its login: projects that name
                // one repo are watched from none.
                repo: if *login == LOGIN {
                    "https://github.com/rawphp/softfac".into()
                } else {
                    format!("https://github.com/rawphp/softfac{n}")
                },
            });
            settings.project_factory.insert(
                project(*n),
                ProjectFactory {
                    on: true,
                    logins: vec![(*login).into()],
                    paused: false,
                    ..Default::default()
                },
            );
        }
        settings
    }

    fn status_of(store: &Arc<Mutex<Store>>, project: ProjectId) -> Option<FactoryStatus> {
        store
            .lock()
            .unwrap()
            .statuses(project)
            .unwrap()
            .into_iter()
            .find(|(writer, _)| *writer == me())
            .map(|(_, status)| status)
    }

    /// Whether `done` came true within 20 seconds.
    fn came(mut done: impl FnMut() -> bool) -> bool {
        let started = Instant::now();
        while !done() {
            if started.elapsed() > Duration::from_secs(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    fn wait_for(what: &str, done: impl FnMut() -> bool) {
        assert!(came(done), "{what}");
    }

    /// A tracker that panics on every call.
    struct Panics;

    impl crate::factory::github::Gh for Panics {
        fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
            panic!("an answer of a shape nobody expected");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn passes_that_panic_are_counted_and_the_third_makes_the_status_idle() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            LOGIN.into(),
            Arc::new(Hiding::new(Arc::new(Panics), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("three passes that panicked in a row leave the status idle");
        assert!(said.contains("3 passes in a row failed"), "{said}");
    }

    /// A run of issue 3 that holds a slot: approved and claimed.
    fn a_run_holding_a_slot(store: &Arc<Mutex<Store>>) {
        use crate::factory::ledger::events::{Cause, CauseStep, Event};
        let ledger = ledger::Ledger::new(
            store.clone(),
            me(),
            1,
            Arc::new(|text: &str| text.to_owned()),
        );
        let run = foundry_proto::factory::RunId::new("rawphp/softfac1", 3, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = Event::StepChanged {
            step: "approved 2026-10-04T10:00:00Z".into(),
        };
        ledger.write(&run, &step, &cause).unwrap();
        let claimed = Event::Claimed {
            machine: me().to_string(),
            github_user: LOGIN.into(),
        };
        ledger.write(&run, &claimed, &cause).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_whose_pass_has_not_begun_still_counts_its_runs_and_a_restart_keeps_them() {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, "slow-bot")]);
        settings.factory.as_mut().unwrap().max_runs = 1;
        store.lock().unwrap().apply_settings(settings).unwrap();
        a_run_holding_a_slot(&store);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let book = service.book.clone();
        let running = tokio::spawn(service.serve());
        let (slow2, book2) = (slow.clone(), book.clone());
        let before_restart = tokio::task::spawn_blocking(move || {
            // The pass is parked in its first read of GitHub: it has not reached its begin.
            came(|| slow2.entered.load(Ordering::SeqCst)).then(|| book2.runs_free(1))
        })
        .await
        .unwrap();
        // The token is replaced: the project starts again, its old pass still parked.
        host.marks.lock().unwrap().insert("slow-bot".into(), 2);
        clock.advance(SCAN);
        let (host2, book2) = (host.clone(), book.clone());
        let after_restart = tokio::task::spawn_blocking(move || {
            came(|| host2.made.lock().unwrap().len() == 2).then(|| book2.runs_free(1))
        })
        .await
        .unwrap();
        {
            let (open, turned) = &*gate;
            *open.lock().unwrap() = true;
            turned.notify_all();
        }
        running.abort();
        assert_eq!(
            before_restart,
            Some(0),
            "the run its ledger holds is counted"
        );
        assert_eq!(after_restart, Some(0), "a restart does not drop it");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_gh_in_one_project_does_not_hold_up_the_next() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, "slow-bot"), (2, LOGIN)]))
            .unwrap();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let quick = Hub::new();
        quick.ready(5);
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(quick.clone(), shown())));
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock);
        let running = tokio::spawn(service.serve());
        let (store2, slow2) = (store.clone(), slow.clone());
        let (entered, quick_done) = tokio::task::spawn_blocking(move || {
            let entered = came(|| slow2.entered.load(Ordering::SeqCst));
            let done = came(|| status_of(&store2, project(2)).is_some_and(|status| status.holds));
            (entered, done)
        })
        .await
        .unwrap();
        let slow_done = status_of(&store, project(1)).is_some();
        // Let the slow project go before anything is asserted, so a failure cannot leave its
        // thread waiting for ever.
        {
            let (open, turned) = &*gate;
            *open.lock().unwrap() = true;
            turned.notify_all();
        }
        assert!(entered, "the slow project's gh is called");
        assert!(
            quick_done,
            "the other project's pass ends while the slow one waits"
        );
        assert!(!slow_done, "the slow project's pass waited for its gh");
        // The quick project read GitHub: its ready issue is in its queue.
        let quick_status = status_of(&store, project(2)).unwrap();
        assert_eq!(
            quick_status
                .ready
                .iter()
                .map(|w| w.issue)
                .collect::<Vec<_>>(),
            vec![5]
        );
        let store3 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the slow project's pass ends once gh answers", || {
                status_of(&store3, project(1)).is_some()
            });
        })
        .await
        .unwrap();
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_with_no_token_writes_no_token_and_a_machine_that_stops_acting_releases_its_leases()
     {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, "nobody")]))
            .unwrap();
        let host = fake_host();
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(
            store.clone(),
            me(),
            host.clone(),
            freshness.clone(),
            clock.clone(),
        );
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a no-token status", || {
                status_of(&store2, project(1)).is_some()
            });
        })
        .await
        .unwrap();
        let status = status_of(&store, project(1)).unwrap();
        assert!(!status.holds);
        assert_eq!(
            status.not_holding,
            Some(NotHolding::NoToken {
                login: "nobody".into()
            })
        );
        host.acting.store(false, Ordering::SeqCst);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease is released", || {
                host2.leases.lock().unwrap()[&project(1)]
                    .released
                    .load(Ordering::SeqCst)
            });
        })
        .await
        .unwrap();
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_machine_that_stops_acting_drops_its_snapshot_and_its_first_pass_on_acting_again_searches()
     {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        let hub = Hub::new();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(hub.clone(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let searches = |hub: &Hub| {
            hub.calls()
                .iter()
                .filter(|args| crate::factory::pass::testing::is_search(args))
                .count()
        };
        let hub2 = hub.clone();
        tokio::task::spawn_blocking(move || wait_for("a first search", || searches(&hub2) == 1))
            .await
            .unwrap();
        host.acting.store(false, Ordering::SeqCst);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease is released", || {
                host2.leases.lock().unwrap()[&project(1)]
                    .released
                    .load(Ordering::SeqCst)
            });
        })
        .await
        .unwrap();
        // Well inside a minute of the first search: only a pass with no snapshot searches.
        assert!(clock.now() < pass::SNAPSHOT_EVERY);
        host.acting.store(true, Ordering::SeqCst);
        clock.advance(SCAN);
        let hub2 = hub.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a search on acting again", || searches(&hub2) == 2)
        })
        .await
        .unwrap();
        running.abort();
    }

    mod the_issues_the_director_is_told {
        use foundry_proto::director_thread::DirectorMessageId;
        use foundry_proto::factory::{
            DirectorRecord, DirectorState, DirectorStop, FactoryBody, FactoryRecord,
        };
        use foundry_proto::settings::NeedsInfoMode;

        use super::*;
        use crate::factory::director_thread::DirectorThread;
        use crate::factory::director_thread::conversation::{Conversation, Issues};
        use crate::factory::director_thread::sessions::{FakeThreads, ThreadCall};

        const REPO: &str = "rawphp/softfac";

        async fn until(what: &'static str, done: impl FnMut() -> bool + Send + 'static) {
            tokio::task::spawn_blocking(move || wait_for(what, done))
                .await
                .unwrap();
        }

        fn left_for_a_person(version: u64, issue: u64) -> FactoryRecord {
            FactoryRecord {
                owner: MachineId::random(),
                version,
                body: FactoryBody::Director(DirectorRecord {
                    run: foundry_proto::factory::RunId::new(REPO, issue, 1).unwrap(),
                    generation: 1,
                    stop: DirectorStop::NeedsInfo {
                        mode: NeedsInfoMode::Draft,
                    },
                    title_digest: "a".repeat(64),
                    body_digest: "b".repeat(64),
                    approved_at: ledger::format_ts(0),
                    approved_by: "tom".into(),
                    state: DirectorState::LeftForPerson,
                    reason: None,
                    draft: None,
                    comment: None,
                    decision: None,
                    decided: None,
                    posted_by: None,
                    apps: vec![],
                    refused_label: None,
                }),
            }
        }

        fn turn(store: &Arc<Mutex<Store>>, issues: Issues) -> String {
            let wall: ledger::WallClock = Arc::new(|| 1_000);
            DirectorThread::new(store.clone(), me(), shown(), wall.clone())
                .message(DirectorMessageId(uuid::Uuid::from_u128(1)), "What waits?")
                .unwrap();
            let sessions = FakeThreads::default();
            let online = Arc::new(|| BTreeSet::from([me()]));
            Conversation::new(store.clone(), me(), shown(), wall, issues, online).tick(&sessions);
            sessions
                .calls()
                .into_iter()
                .find_map(|call| match call {
                    ThreadCall::Start(_, start) => start
                        .files
                        .into_iter()
                        .find(|file| file.name == "projects.md"),
                    _ => None,
                })
                .expect("a conversation that started")
                .text
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_turn_reads_the_last_passs_snapshot_and_calls_gh_no_more_than_before() {
            let (_dir, store) = open_store();
            {
                let mut store = store.lock().unwrap();
                store.apply_settings(settings_with(&[(1, LOGIN)])).unwrap();
                for issue in [4, 5] {
                    let record = left_for_a_person(1, issue);
                    store.apply_factory(&record, record.owner).unwrap();
                }
            }
            let host = fake_host();
            let hub = Hub::new();
            hub.issue(4, &["factory:needs-info"]);
            hub.issue(5, &["postponed"]);
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(hub.clone(), shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let leases = Arc::new(Leases::default());
            let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
                .with_leases(leases.clone());
            assert_eq!(leases.issues(REPO), None);
            let running = tokio::spawn(service.serve());
            let (told, passed) = (leases.clone(), store.clone());
            until("a first pass that ended", move || {
                told.issues(REPO).is_some()
                    && status_of(&passed, project(1)).is_some_and(|status| status.pass >= 1)
            })
            .await;

            let before = hub.calls().len();
            assert!(before > 0);
            let told = leases.clone();
            let read = store.clone();
            let projects = tokio::task::spawn_blocking(move || {
                turn(&read, Arc::new(move |repo| told.issues(repo)))
            })
            .await
            .unwrap();
            assert_eq!(hub.calls().len(), before);
            assert!(projects.contains("#4, attempt 1"), "{projects}");
            assert!(!projects.contains("#5, attempt 1"), "{projects}");
            assert!(!projects.contains("could not be checked"), "{projects}");

            host.acting.store(false, Ordering::SeqCst);
            clock.advance(SCAN);
            let told = leases.clone();
            until("a machine that stops acting tells none", move || {
                told.issues(REPO).is_none()
            })
            .await;
            running.abort();
        }

        #[test]
        fn are_found_by_the_repo_in_any_case_and_none_before_a_read() {
            let leases = Leases::default();
            let held = leased(None, Arc::new(AlwaysHeld(1)));
            let issues = held.issues.clone();
            leases.put(project(1), held);
            assert_eq!(leases.issues(REPO), None);
            let read = Arc::new(github::IssueSnapshot {
                read_at: Duration::ZERO,
                label_writes: 0,
                issues: vec![],
                cut: false,
            });
            *issues.lock().unwrap() = Some(read.clone());
            assert_eq!(leases.issues("RawPHP/SoftFac"), Some(read));
            assert_eq!(leases.issues("rawphp/other"), None);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lease_tick_that_holds_counts_as_held_for_the_cut_off() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        clock.advance(Duration::from_secs(300));
        assert_eq!(
            freshness.since_holding(project(1)),
            Duration::from_secs(300)
        );
        let service = Factory::new(
            store.clone(),
            me(),
            host.clone(),
            freshness.clone(),
            clock.clone(),
        );
        let running = tokio::spawn(service.serve());
        let fresh = freshness.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the tick that holds is counted", || {
                fresh.since_holding(project(1)) == Duration::ZERO
            });
        })
        .await
        .unwrap();
        running.abort();
    }
    fn fake_host() -> Arc<FakeHost> {
        Arc::new(FakeHost {
            acting: AtomicBool::new(true),
            acting_unread: AtomicBool::new(false),
            ticks_as: Mutex::new(None),
            trackers: Mutex::new(BTreeMap::new()),
            marks: Mutex::new(BTreeMap::new()),
            unreadable: AtomicBool::new(false),
            made: Mutex::new(Vec::new()),
            made_as: Mutex::new(Vec::new()),
            leases: Mutex::new(BTreeMap::new()),
            worker: Arc::new(FakeWorker::new()),
            bots: Mutex::new(BTreeMap::new()),
            vims: Mutex::new(None),
            passes: Mutex::new(BTreeMap::new()),
            worker_dies_once: AtomicBool::new(false),
            worker_dies_always: AtomicBool::new(false),
            worker_died: AtomicBool::new(false),
            hider: Mutex::new(None),
            probing: AtomicBool::new(false),
            async_calls: AtomicUsize::new(0),
            blocking_hides: AtomicUsize::new(0),
            async_hidings: Arc::default(),
            grants: Mutex::new(Vec::new()),
            drops: AtomicUsize::new(0),
            peers: Mutex::new(BTreeSet::new()),
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lease_is_made_again_when_its_token_is_replaced_or_removed() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let made = |host: &Arc<FakeHost>| host.made.lock().unwrap().len();
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || wait_for("the first lease", || made(&host2) == 1))
            .await
            .unwrap();
        // The token is replaced: the old lease is released and a new one made.
        host.marks.lock().unwrap().insert(LOGIN.into(), 2);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || wait_for("a second lease", || made(&host2) == 2))
            .await
            .unwrap();
        assert!(
            host.made.lock().unwrap()[0]
                .1
                .released
                .load(Ordering::SeqCst)
        );
        // The token is removed: the lease is released and the new one runs no git.
        host.trackers.lock().unwrap().remove(LOGIN);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || wait_for("a third lease", || made(&host2) == 3))
            .await
            .unwrap();
        let leases = host.made.lock().unwrap();
        assert!(leases[1].1.released.load(Ordering::SeqCst));
        assert_eq!(leases[2].1.state, LeaseState::NoToken);
        drop(leases);
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tracker_error_in_one_project_ends_its_pass_and_the_next_project_still_runs() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, "failing-bot"), (2, LOGIN)]))
            .unwrap();
        let failing = Hub::new();
        failing.fail("repos/", 1000);
        let quick = Hub::new();
        quick.ready(5);
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "failing-bot".into(),
            Arc::new(Hiding::new(failing, shown())),
        );
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(quick, shown())));
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock);
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("both projects wrote a status", || {
                status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
            });
        })
        .await
        .unwrap();
        let quick_status = status_of(&store, project(2)).unwrap();
        assert!(quick_status.holds);
        assert_eq!(
            quick_status
                .ready
                .iter()
                .map(|w| w.issue)
                .collect::<Vec<_>>(),
            vec![5]
        );
        running.abort();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_secret_store_that_cannot_be_read_leaves_the_lease_as_it_is() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        host.unreadable.store(true, Ordering::SeqCst);
        for _ in 0..3 {
            clock.advance(SCAN);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let leases = host.made.lock().unwrap();
        assert_eq!(leases.len(), 1, "no lease was made again");
        assert!(!leases[0].1.released.load(Ordering::SeqCst));
        drop(leases);
        running.abort();
    }

    /// The secret store cannot be read while a project with two logins runs as its second: it
    /// goes on as the second, with no restart.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreadable_secret_store_leaves_a_project_running_as_its_second_login() {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, "a")]);
        settings
            .project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins = vec!["a".into(), "b".into()];
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project runs as b", || {
                *host2.made_as.lock().unwrap() == ["b"]
            })
        })
        .await
        .unwrap();
        host.unreadable.store(true, Ordering::SeqCst);
        for _ in 0..3 {
            clock.advance(SCAN);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        assert_eq!(*host.made_as.lock().unwrap(), ["b"], "no restart");
        let leases = host.made.lock().unwrap();
        assert!(!leases[0].1.released.load(Ordering::SeqCst));
        drop(leases);
        running.abort();
    }

    /// A tracker made anew for a project, as when an installation token is re-minted, is no
    /// change of the project while its acting login's token mark is the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_trackers_new_token_with_the_acting_logins_mark_unchanged_restarts_nothing() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        let remade = |host: &FakeHost| {
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        };
        remade(&host);
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        for _ in 0..3 {
            remade(&host);
            clock.advance(SCAN);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        assert_eq!(host.made.lock().unwrap().len(), 1, "leases made stays 1");
        // The mark changing is what restarts it.
        host.marks.lock().unwrap().insert(LOGIN.into(), 2);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a second lease", || host2.made.lock().unwrap().len() == 2)
        })
        .await
        .unwrap();
        running.abort();
    }

    #[test]
    fn every_gh_of_a_login_shares_the_hosts_budget_for_it() {
        use std::os::unix::fs::PermissionsExt;

        let secrets = crate::secrets::MemorySecrets::default();
        secrets.set("github:tomkaczocha", "ghp_one").unwrap();
        secrets.set("github:rawphp", "ghp_two").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("gh");
        std::fs::write(&program, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let clock = Arc::new(FakeClock::new());
        let trackers = Trackers::new(Arc::new(secrets), clock.clone());
        let call: Vec<String> = ["issue", "view", "1"].map(String::from).to_vec();
        let started = clock.now();
        let first = trackers.gh("tomkaczocha").unwrap().with_program(&program);
        first.gh(&call).unwrap();
        clock.advance(Duration::from_secs(60));
        let second = trackers.gh("tomkaczocha").unwrap().with_program(&program);
        second.gh(&call).unwrap();

        let hosts = trackers.budgets.of("tomkaczocha");
        assert!(Arc::ptr_eq(first.budget(), &hosts));
        assert!(Arc::ptr_eq(second.budget(), &hosts));
        {
            let held = hosts.lock().unwrap();
            assert_eq!(held.counts.values().sum::<u64>(), 2);
            assert_eq!(held.since, Some(started));
        }
        let other = trackers.gh("rawphp").unwrap();
        assert!(!Arc::ptr_eq(other.budget(), &hosts));
        assert!(Arc::ptr_eq(other.budget(), &trackers.budgets.of("rawphp")));
        assert!(trackers.gh("nobody").is_none());
    }

    /// The daemon hands a clone to the attention list, which retries stuck runs: its calls count
    /// in the factory's budget for the login, not a second one the hourly line never sees.
    #[test]
    fn a_clone_of_the_trackers_counts_in_the_same_budget() {
        let secrets = crate::secrets::MemorySecrets::default();
        secrets.set("github:rawphp", "ghp_two").unwrap();
        let trackers = Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()));
        let clone = trackers.clone();
        assert!(Arc::ptr_eq(
            trackers.gh("rawphp").unwrap().budget(),
            clone.gh("rawphp").unwrap().budget()
        ));
    }

    /// The App token minter is made once with the trackers: every clone, the attention list's
    /// included, reads one cache of tokens, so a token minted for an owner serves every caller
    /// until it is renewed.
    #[test]
    fn every_clone_of_the_trackers_shares_one_app_token_minter() {
        let trackers = Trackers::new(
            Arc::new(crate::secrets::MemorySecrets::default()),
            Arc::new(FakeClock::new()),
        );
        let clone = trackers.clone();
        assert!(Arc::ptr_eq(trackers.app_tokens(), clone.app_tokens()));
        let other = Trackers::new(
            Arc::new(crate::secrets::MemorySecrets::default()),
            Arc::new(FakeClock::new()),
        );
        assert!(!Arc::ptr_eq(trackers.app_tokens(), other.app_tokens()));
    }

    /// Trackers can be given their minter, so a test can put one over a scripted GitHub; every
    /// clone shares the one given.
    #[test]
    fn trackers_given_a_minter_share_that_one() {
        let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::MemorySecrets::default());
        let given = Arc::new(github::app::AppTokens::for_daemon(secrets.clone()));
        let trackers =
            Trackers::with_app_tokens(secrets, Arc::new(FakeClock::new()), given.clone());
        assert!(Arc::ptr_eq(trackers.app_tokens(), &given));
        assert!(Arc::ptr_eq(trackers.clone().app_tokens(), &given));
    }

    fn refused(owner: &str) -> github::app::MintError {
        github::app::MintError::Refused {
            owner: owner.into(),
            call: "reading the App",
            status: 401,
        }
    }

    /// The factory's bot for an owner is the minter's answer, and a failure to read it leaves
    /// the identity the login alone, logged once for the owner, not once for each pass.
    #[test]
    fn a_bot_that_cannot_be_read_is_none_and_logged_once_per_owner() {
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let bots = Bots::default();
        let bot = "original-solutions-foundry[bot]".to_string();
        assert_eq!(
            bots.of("original-solutions", Ok(bot.clone())),
            Some(bot.clone())
        );
        assert!(logged.warnings().is_empty(), "{}", logged.text());

        for _ in 0..3 {
            assert_eq!(bots.of("acme", Err(refused("acme"))), None);
        }
        assert_eq!(bots.of("rawphp", Err(refused("rawphp"))), None);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("acme"), "{warnings:?}");
        assert!(warnings[0].contains("HTTP 401"), "{warnings:?}");
        assert!(warnings[1].contains("rawphp"), "{warnings:?}");

        // Read again, the owner's next failure is logged again.
        assert_eq!(bots.of("acme", Ok(bot.clone())), Some(bot));
        assert_eq!(bots.of("acme", Err(refused("acme"))), None);
        assert_eq!(logged.warnings().len(), 3, "{}", logged.text());
    }

    /// An owner whose App is no longer held is read clear: a failure after it is logged again,
    /// as after a read that succeeded.
    #[test]
    fn an_owner_found_to_hold_no_app_is_logged_again_when_it_fails_after() {
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let bots = Bots::default();
        assert_eq!(bots.of("acme", Err(refused("acme"))), None);
        let none = github::app::MintError::NoApp {
            owner: "acme".into(),
        };
        assert_eq!(bots.of("acme", Err(none)), None);
        assert_eq!(bots.of("acme", Err(refused("acme"))), None);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    /// The daemon's trackers read the bot of an owner through the minter over GitHub: the App
    /// held for `original-solutions` has its slug from `GET /app`, and an owner with no App
    /// held has none.
    #[test]
    fn the_trackers_bot_is_the_slug_of_the_app_held_for_the_owner() {
        struct Github;
        impl crate::github_http::Http for Github {
            fn send(
                &self,
                request: &crate::github_http::Request,
            ) -> Result<crate::github_http::Reply, String> {
                assert_eq!(request.path, "/app", "{request:?}");
                Ok(crate::github_http::Reply {
                    status: 200,
                    body: r#"{"id":5972789,"slug":"original-solutions-foundry"}"#.into(),
                })
            }

            fn api(&self) -> &str {
                "fake"
            }
        }
        let secrets = crate::secrets::MemorySecrets::default();
        secrets
            .set(
                "github-app:original-solutions",
                &format!("5972789\n{}", crate::secrets::test_app_pem()),
            )
            .unwrap();
        let secrets: Arc<dyn Secrets> = Arc::new(secrets);
        let wall: crate::factory::ledger::WallClock = Arc::new(|| 1_795_688_592_000);
        let minter = Arc::new(github::app::AppTokens::new(
            secrets.clone(),
            Arc::new(Github),
            wall,
        ));
        let trackers = Trackers::with_app_tokens(secrets, Arc::new(FakeClock::new()), minter);
        assert_eq!(
            trackers.bot("original-solutions"),
            Some("original-solutions-foundry[bot]".to_string())
        );
        assert_eq!(trackers.bot("acme"), None);
    }

    /// An owner with no App held is the factory's login alone, as on base: nothing to log.
    #[test]
    fn an_owner_with_no_app_held_has_no_bot_and_logs_nothing() {
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let bots = Bots::default();
        for _ in 0..2 {
            let none = github::app::MintError::NoApp {
                owner: "acme".into(),
            };
            assert_eq!(bots.of("acme", Err(none)), None);
        }
        assert!(logged.warnings().is_empty(), "{}", logged.text());
    }

    /// A pass's project, the one both a pass and a pass that could not begin run with, carries
    /// the host's bot for its repo's owner.
    #[test]
    fn a_passs_project_is_the_watched_login_with_the_hosts_bot_for_its_repos_owner() {
        let watched = Watched {
            project: ProjectId(uuid::Uuid::from_u128(7)),
            repo: "original-solutions/foundry".into(),
            login: "tomkaczocha".into(),
            logins: vec!["tomkaczocha".into()],
            host: None,
            host_login: None,
            director: String::new(),
        };
        let host = fake_host();
        host.bots.lock().unwrap().insert(
            "original-solutions".into(),
            "original-solutions-foundry[bot]".into(),
        );
        host.bots
            .lock()
            .unwrap()
            .insert("foundry".into(), "not-the-owner[bot]".into());
        assert_eq!(
            run_project(&*host, &watched, &SharedSettings::default()),
            runs::RunProject {
                id: watched.project,
                repo: "original-solutions/foundry".into(),
                fleet_login: "tomkaczocha".into(),
                logins: vec!["tomkaczocha".into()],
                bot: Some("original-solutions-foundry[bot]".into()),
                host: None,
                finishing: BTreeMap::new(),
                host_login: None,
                overflow: None,
            }
        );
        let elsewhere = Watched {
            repo: "acme/foundry".into(),
            ..watched
        };
        assert_eq!(
            run_project(&*host, &elsewhere, &SharedSettings::default()).bot,
            None
        );
    }

    #[test]
    fn a_token_git_would_refuse_has_no_mark_so_its_lease_is_not_remade_every_scan() {
        let secrets = crate::secrets::MemorySecrets::default();
        secrets.set("github:bot", " ghp_ok ").unwrap();
        secrets.set("github:blank", "  ").unwrap();
        secrets.set("github:pasted", "ghp_a\rb").unwrap();
        let mark = |login: &str| token_mark_in(&secrets, login).unwrap();
        assert!(mark("bot").is_some());
        assert_eq!(mark("blank"), None);
        assert_eq!(mark("pasted"), None);
        assert_eq!(mark("nobody"), None);
        // The mark follows the token as git would take it: the trimmed text.
        secrets.set("github:other", "ghp_ok").unwrap();
        assert_eq!(mark("other"), mark("bot"));
    }

    #[test]
    fn the_token_the_tracker_uses_is_the_token_git_is_given_for_every_kind_of_token() {
        let secrets = crate::secrets::MemorySecrets::default();
        let tokens = [
            ("good", "ghp_good"),
            ("padded", "  ghp_padded \n"),
            ("blank", ""),
            ("spaces", "   "),
            ("tab", "ghp_a\tb"),
            ("newline", "ghp_a\nb"),
            ("cr", "ghp_a\rb"),
            ("nul", "ghp_a\0b"),
            ("del", "ghp_a\u{7f}b"),
            ("nel", "ghp_a\u{85}b"),
            ("unicode", "ghp_\u{e9}t\u{e9}"),
        ];
        for (login, token) in tokens {
            secrets.set(&format!("github:{login}"), token).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        for login in tokens.iter().map(|(login, _)| *login).chain(["nobody"]) {
            let ours = usable_token(&secrets, login).unwrap();
            let gits = match crate::git_auth::GitAuth::for_login(&secrets, login, dir.path()) {
                Ok(auth) => {
                    let mut command = std::process::Command::new("git");
                    auth.apply(&mut command);
                    command
                        .get_envs()
                        .find(|(name, _)| *name == crate::git_auth::TOKEN_VAR)
                        .and_then(|(_, value)| value)
                        .map(|value| value.to_string_lossy().into_owned())
                }
                Err(crate::git_auth::NoToken::Unset { .. }) => None,
                Err(other) => panic!("{login}: {other}"),
            };
            assert_eq!(ours, gits, "{login}");
        }
    }

    #[test]
    fn projects_that_name_one_repo_are_watched_from_none_and_another_repo_still_is() {
        let mut settings = SharedSettings::default();
        for (n, repo) in [
            (1, "https://github.com/o/r"),
            (2, "git@github.com:O/R.git"),
            (3, "https://github.com/o/other"),
        ] {
            settings.projects.push(Project {
                id: project(n),
                name: format!("p{n}"),
                repo: repo.into(),
            });
            settings.project_factory.insert(
                project(n),
                ProjectFactory {
                    on: true,
                    logins: vec!["bot".into()],
                    paused: false,
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            watched(&settings),
            vec![Watched {
                project: project(3),
                repo: "o/other".into(),
                login: "bot".into(),
                logins: vec!["bot".into()],
                host: None,
                host_login: None,
                director: String::new(),
            }]
        );
        // A project that is off does not make its repo shared.
        settings.project_factory.get_mut(&project(2)).unwrap().on = false;
        assert_eq!(
            watched(&settings)
                .iter()
                .map(|w| w.project)
                .collect::<Vec<_>>(),
            vec![project(1), project(3)]
        );
    }

    /// Lets the service run a little, so a thing that should not happen has had its chance.
    async fn a_while() {
        tokio::time::sleep(Duration::from_millis(400)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_turned_off_releases_its_lease_and_another_projects_is_kept() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN), (2, "other-bot")]))
            .unwrap();
        let host = fake_host();
        for login in [LOGIN, "other-bot"] {
            host.trackers
                .lock()
                .unwrap()
                .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        }
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        // A Vims wait of each project's, which the daemon keeps for the life of the service.
        let vims = service.vims.clone();
        for repo in ["rawphp/softfac", "rawphp/softfac2"] {
            vims.wait_for_test(&foundry_proto::factory::RunId::new(repo, 5, 1).unwrap());
        }
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("both leases", || host2.made.lock().unwrap().len() == 2)
        })
        .await
        .unwrap();
        let mut off = settings_with(&[(1, LOGIN), (2, "other-bot")]);
        off.seq = 2;
        off.project_factory.get_mut(&project(2)).unwrap().on = false;
        store.lock().unwrap().apply_settings(off).unwrap();
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the turned-off project's lease is released", || {
                host2.leases.lock().unwrap()[&project(2)]
                    .released
                    .load(Ordering::SeqCst)
            })
        })
        .await
        .unwrap();
        a_while().await;
        let leases = host.leases.lock().unwrap();
        assert!(!leases[&project(1)].released.load(Ordering::SeqCst));
        drop(leases);
        assert_eq!(host.made.lock().unwrap().len(), 2, "no lease was remade");
        // The daemon forgets the waits of the project it stopped, and keeps the other's.
        assert!(!vims.keeps_waits_of("rawphp/softfac2"));
        assert!(vims.keeps_waits_of("rawphp/softfac"));
        running.abort();
    }

    /// A project the service starts again at once (its logins changed) keeps its runs' Vims
    /// waits: only a project it stops running for good is forgotten.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_started_again_keeps_its_vims_waits() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let vims = service.vims.clone();
        vims.wait_for_test(&foundry_proto::factory::RunId::new("rawphp/softfac", 5, 1).unwrap());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        let mut more = settings_with(&[(1, LOGIN)]);
        more.seq = 2;
        more.project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins
            .push("second-bot".into());
        store.lock().unwrap().apply_settings(more).unwrap();
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project started again", || {
                host2.made.lock().unwrap().len() == 2
            })
        })
        .await
        .unwrap();
        assert!(vims.keeps_waits_of("rawphp/softfac"));
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_lease_ticks_once_every_lease_tick() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first tick", || host2.ticks(project(1)) == 1)
        })
        .await
        .unwrap();
        clock.advance(LEASE_TICK - Duration::from_secs(1));
        a_while().await;
        assert_eq!(host.ticks(project(1)), 1, "no tick before LEASE_TICK");
        clock.advance(Duration::from_secs(1));
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a tick after LEASE_TICK", || host2.ticks(project(1)) == 2)
        })
        .await
        .unwrap();
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_pass_runs_every_configured_poll_seconds() {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN)]);
        // Not the default 30, so a pass that ignores the setting is seen.
        settings.factory.as_mut().unwrap().poll_seconds = 45;
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let (host2, store2) = (host.clone(), store.clone());
        tokio::task::spawn_blocking(move || {
            wait_for("the first pass", || {
                host2.passes(LOGIN) == 1 && status_of(&store2, project(1)).is_some()
            })
        })
        .await
        .unwrap();
        // The status the pass wrote carries the credential the host's tracker came with.
        assert_eq!(
            status_of(&store, project(1)).unwrap().credential,
            Some(ActingAs::Login {
                login: LOGIN.into()
            })
        );
        clock.advance(Duration::from_secs(44));
        a_while().await;
        assert_eq!(host.passes(LOGIN), 1, "no pass before poll_seconds");
        clock.advance(Duration::from_secs(1));
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a pass after poll_seconds", || host2.passes(LOGIN) == 2)
        })
        .await
        .unwrap();
        running.abort();
    }

    /// A status of `project` by another machine, at `generation`, as its `version`.
    fn a_status_of_another_machine(
        store: &Arc<Mutex<Store>>,
        project: ProjectId,
        generation: u64,
        version: u64,
    ) {
        let other = MachineId(uuid::Uuid::from_u128(0x2));
        let mut status = status::not_holding(
            project,
            NotHolding::HeldBy {
                machine: other,
                generation,
            },
        );
        status.generation = generation;
        let record = FactoryRecord {
            owner: other,
            version,
            body: FactoryBody::Status(status),
        };
        assert_eq!(
            store.lock().unwrap().apply_factory(&record, other).unwrap(),
            Applied::Stored
        );
    }

    /// The run events in the store are at generation 7 and the statuses at 5: the first tick is
    /// given 7. A status at generation 9 comes in: a later tick is given 9.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_lease_is_given_the_highest_generation_of_the_statuses_and_the_run_events() {
        use crate::factory::ledger::events::{Cause, CauseStep, Event};
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let run = foundry_proto::factory::RunId::new("rawphp/softfac", 3, 1).unwrap();
        ledger::Ledger::new(store.clone(), me(), 7, Arc::new(|t: &str| t.to_owned()))
            .write(
                &run,
                &Event::StepChanged {
                    step: "a step".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        a_status_of_another_machine(&store, project(1), 5, 1);
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the first tick", || host2.ticks(project(1)) == 1)
        })
        .await
        .unwrap();
        let first = host.given(project(1));
        a_status_of_another_machine(&store, project(1), 9, 2);
        clock.advance(LEASE_TICK);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a second tick", || host2.ticks(project(1)) == 2)
        })
        .await
        .unwrap();
        running.abort();
        assert_eq!(
            first,
            vec![7],
            "the run events' generation is above the statuses'"
        );
        assert_eq!(host.given(project(1)), vec![7, 9]);
    }

    /// A run event row this build cannot read is in the project's repo: its generation is not
    /// known, so the lease is not ticked, and the pass runs on what the lease says, which is why
    /// it waits (the real lease's guard then fails, so the pass writes that as its idle text).
    /// Once the row is gone, the next tick is given the generation of the events it can read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_lease_waits_while_a_generation_of_the_run_events_cannot_be_read() {
        use crate::factory::ledger::events::{Cause, CauseStep, Event};
        let (dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let run = foundry_proto::factory::RunId::new("rawphp/softfac", 3, 1).unwrap();
        ledger::Ledger::new(store.clone(), me(), 7, Arc::new(|t: &str| t.to_owned()))
            .write(
                &run,
                &Event::StepChanged {
                    step: "a step".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        let newer = foundry_proto::factory::RunId::new("rawphp/softfac", 4, 1).unwrap();
        let other = MachineId(uuid::Uuid::from_u128(0x2));
        let db = dir.path().join("foundry.db");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('run_event', ?1, ?2, 1, ?3)",
                rusqlite::params![
                    format!("{newer}/{other}/1"),
                    other.to_string(),
                    r#"{"kind":"run_event","later":true}"#
                ],
            )
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        for _ in 0..3 {
            clock.advance(LEASE_TICK);
            a_while().await;
        }
        let while_unread = host.ticks(project(1));
        let host2 = host.clone();
        let passed = tokio::task::spawn_blocking(move || came(|| host2.passes(LOGIN) >= 1))
            .await
            .unwrap();
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "DELETE FROM factory_records WHERE owner = ?1",
                [other.to_string()],
            )
            .unwrap();
        clock.advance(LEASE_TICK);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("a tick once the row is gone", || {
                host2.ticks(project(1)) == 1
            })
        })
        .await
        .unwrap();
        running.abort();
        assert_eq!(while_unread, 0, "no tick while a generation is unread");
        assert!(passed, "the pass does not wait for a first tick for ever");
        assert_eq!(host.given(project(1)), vec![7]);
    }

    /// A lease that ticks as held by another machine, or as holding no token, while its guard
    /// still answers: the cut-off's count since this machine held the lease is never reset.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lease_tick_that_does_not_hold_never_counts_as_held_for_the_cut_off() {
        let other = MachineId(uuid::Uuid::from_u128(0x2));
        for ticks_as in [
            LeaseState::HeldBy {
                machine: other,
                generation: 2,
            },
            LeaseState::NoToken,
        ] {
            let (_dir, store) = open_store();
            store
                .lock()
                .unwrap()
                .apply_settings(settings_with(&[(1, LOGIN)]))
                .unwrap();
            let host = fake_host();
            // A login with no token ticks as holding none; one with a token, as held elsewhere.
            if ticks_as != LeaseState::NoToken {
                host.trackers
                    .lock()
                    .unwrap()
                    .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            }
            *host.ticks_as.lock().unwrap() = Some(ticks_as.clone());
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            clock.advance(Duration::from_secs(300));
            let service = Factory::new(
                store.clone(),
                me(),
                host.clone(),
                freshness.clone(),
                clock.clone(),
            );
            let running = tokio::spawn(service.serve());
            for ticks in 1..=3 {
                let host2 = host.clone();
                tokio::task::spawn_blocking(move || {
                    wait_for("a tick", || host2.ticks(project(1)) >= ticks)
                })
                .await
                .unwrap();
                clock.advance(LEASE_TICK);
            }
            running.abort();
            assert!(
                freshness.since_holding(project(1)) >= Duration::from_secs(300),
                "{ticks_as:?}: {:?}",
                freshness.since_holding(project(1))
            );
        }
    }

    /// One scan cannot read whether this machine acts: nothing is stopped, no lease released
    /// and none made again, as when the settings cannot be read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_read_of_whether_this_machine_acts_keeps_its_projects_running() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        host.acting_unread.store(true, Ordering::SeqCst);
        for _ in 0..3 {
            clock.advance(SCAN);
            a_while().await;
        }
        host.acting_unread.store(false, Ordering::SeqCst);
        clock.advance(SCAN);
        a_while().await;
        running.abort();
        let made = host.made.lock().unwrap();
        assert_eq!(made.len(), 1, "no lease is made again");
        assert!(
            !made[0].1.released.load(Ordering::SeqCst),
            "the lease is kept"
        );
    }

    fn listed(machines: &[MachineId]) -> SharedSettings {
        SharedSettings {
            machines: machines
                .iter()
                .map(|id| foundry_proto::settings::Machine {
                    id: *id,
                    name: id.to_string(),
                    address: String::new(),
                    key: Hex::default(),
                })
                .collect(),
            ..SharedSettings::default()
        }
    }

    #[test]
    fn a_listed_machine_is_unreachable_from_the_first_look_that_finds_it_offline() {
        let (a, b) = (
            MachineId(uuid::Uuid::from_u128(0xa)),
            MachineId(uuid::Uuid::from_u128(0xb)),
        );
        let settings = listed(&[a, b]);
        let mut offline = Offline::default();
        let secs = Duration::from_secs;
        let both = BTreeSet::from([a, b]);
        assert!(offline.update(&settings, &both, secs(100)).is_empty());
        // b goes offline at 200: it counts from 200, and the span grows on the clock.
        let only_a = BTreeSet::from([a]);
        assert_eq!(
            offline.update(&settings, &only_a, secs(200)),
            BTreeMap::from([(b, secs(0))])
        );
        assert_eq!(
            offline.update(&settings, &only_a, secs(500)),
            BTreeMap::from([(b, secs(300))])
        );
        // b is heard from again: its count is gone, and a later drop counts from that drop.
        assert!(offline.update(&settings, &both, secs(600)).is_empty());
        assert_eq!(
            offline.update(&settings, &only_a, secs(700)),
            BTreeMap::from([(b, secs(0))])
        );
        assert_eq!(
            offline.update(&settings, &only_a, secs(1600)),
            BTreeMap::from([(b, secs(900))])
        );
        // A machine no longer listed is dropped, and one never listed is never counted.
        let c = MachineId(uuid::Uuid::from_u128(0xc));
        assert!(
            offline
                .update(&listed(&[a]), &BTreeSet::from([a]), secs(1700))
                .is_empty()
        );
        assert_eq!(
            offline.update(&listed(&[a, b]), &BTreeSet::from([a, c]), secs(1800)),
            BTreeMap::from([(b, secs(0))]),
            "b listed again counts from now"
        );
    }

    /// Settings of projects 1 and 2 on one repo (written two ways) and 3 on another, all on.
    fn two_projects_on_one_repo_and_a_third() -> SharedSettings {
        let mut settings = settings_with(&[(1, "a-bot"), (2, "b-bot"), (3, "c-bot")]);
        settings.projects[0].repo = "https://github.com/rawphp/shared".into();
        settings.projects[1].repo = "git@github.com:RawPHP/shared.git".into();
        settings
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn projects_that_share_a_repo_each_get_a_status_that_names_the_other() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(two_projects_on_one_repo_and_a_third())
            .unwrap();
        let host = fake_host();
        for login in ["a-bot", "b-bot", "c-bot"] {
            host.trackers
                .lock()
                .unwrap()
                .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        }
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let (store2, host2) = (store.clone(), host.clone());
        let said = tokio::task::spawn_blocking(move || {
            // The third project is watched: its pass writes its status.
            let third = came(|| status_of(&store2, project(3)).is_some());
            let both = came(|| {
                status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
            });
            (third && both, host2.made.lock().unwrap().len())
        })
        .await
        .unwrap();
        running.abort();
        assert!(said.0, "each project has a status");
        assert_eq!(said.1, 1, "only the third project has a lease");
        for (mine, other) in [(1, "p2"), (2, "p1")] {
            let status = status_of(&store, project(mine)).unwrap();
            assert!(!status.holds, "{status:?}");
            assert_eq!(status.not_holding, None, "{status:?}");
            let idle = status.idle.clone().unwrap_or_default();
            assert!(idle.contains(other), "the other project is named: {idle}");
            assert!(idle.contains("neither"), "{idle}");
            assert!(!idle.contains(&format!("p{mine}")), "{idle}");
        }
        let third = status_of(&store, project(3)).unwrap();
        assert!(!third.idle.unwrap_or_default().contains("neither"));
    }

    fn project_two_on_both_switches(shared: bool) -> SharedSettings {
        let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
        if shared {
            settings.projects[1].repo = settings.projects[0].repo.clone();
        }
        settings.project_host.insert(
            project(2),
            foundry_proto::factory::ProjectHost {
                on: true,
                paused: false,
                login: "tomkaczocha".into(),
                options: foundry_proto::factory::HostOptions::Vims(
                    foundry_proto::factory::VimsOptions::default(),
                ),
            },
        );
        settings
    }

    mod overflow {
        use super::*;

        #[test]
        fn a_project_with_both_switches_on_is_watched_on_the_fleet_with_its_vims_login() {
            let mut settings = project_two_on_both_switches(false);
            let (watched, left_out) = watched_and_left_out(&settings);
            let two = watched
                .iter()
                .find(|w| w.project == project(2))
                .expect("project 2 is watched");
            assert_eq!(two.login, "b-bot");
            assert_eq!(two.host, None);
            assert_eq!(two.host_login.as_deref(), Some("tomkaczocha"));
            assert!(!left_out.contains_key(&project(2)), "{left_out:?}");
            settings
                .project_factory
                .get_mut(&project(2))
                .unwrap()
                .logins
                .clear();
            let (watched, left_out) = watched_and_left_out(&settings);
            assert_eq!(
                watched.iter().map(|w| w.project).collect::<Vec<_>>(),
                [project(1)]
            );
            assert_eq!(
                left_out.get(&project(2)),
                Some(&no_login_reason("its fleet switch (factory:<project>)")),
                "{left_out:?}"
            );
            settings.project_factory.get_mut(&project(2)).unwrap().on = false;
            let two = watched_and_left_out(&settings)
                .0
                .into_iter()
                .find(|w| w.project == project(2))
                .expect("only its host on is watched");
            assert_eq!(two.login, "tomkaczocha");
            assert!(two.host.is_some());
        }

        #[test]
        fn a_flip_of_a_fleet_projects_vims_switch_is_no_changed_project_the_service_restarts() {
            let on = project_two_on_both_switches(false);
            let mut off = on.clone();
            off.project_host.get_mut(&project(2)).unwrap().on = false;
            assert_eq!(watched(&on), watched(&off));
        }

        #[test]
        fn a_project_with_both_switches_on_overflows_in_every_pass_it_runs() {
            let settings = project_two_on_both_switches(false);
            let (watched, _) = watched_and_left_out(&settings);
            let two = watched
                .iter()
                .find(|w| w.project == project(2))
                .expect("project 2 is watched");
            let made = run_project(&*fake_host(), two, &settings);
            assert_eq!(made.host, None);
            assert_eq!(made.overflow, Some(foundry_proto::factory::HostKind::Vims));
            assert!(
                made.identity()
                    .logins
                    .iter()
                    .any(|login| login == "tomkaczocha"),
                "{:?}",
                made.identity()
            );
            let one = watched
                .iter()
                .find(|w| w.project == project(1))
                .expect("project 1 is watched");
            assert_eq!(run_project(&*fake_host(), one, &settings).overflow, None);
            let mut off = settings.clone();
            off.project_host.get_mut(&project(2)).unwrap().on = false;
            assert_eq!(run_project(&*fake_host(), two, &off).overflow, None);
        }

        mod allowed_machines {
            use super::*;

            #[test]
            fn a_project_that_names_its_machines_does_not_overflow() {
                let mut settings = project_two_on_both_switches(false);
                let two = |settings: &SharedSettings| {
                    let (watched, _) = watched_and_left_out(settings);
                    let two = watched
                        .iter()
                        .find(|w| w.project == project(2))
                        .expect("project 2 is watched");
                    run_project(&*fake_host(), two, settings).overflow
                };
                assert_eq!(two(&settings), Some(foundry_proto::factory::HostKind::Vims));
                settings
                    .project_factory
                    .get_mut(&project(2))
                    .unwrap()
                    .machines
                    .insert(MachineId::random());
                assert_eq!(two(&settings), None);
            }
        }

        #[test]
        fn a_pass_that_has_not_begun_overflows_from_the_one_settings_read_its_world_shares() {
            let (_dir, store) = open_store();
            let settings = project_two_on_both_switches(false);
            store
                .lock()
                .unwrap()
                .apply_settings(settings.clone())
                .unwrap();
            let (watched, _) = watched_and_left_out(&settings);
            let two = watched
                .iter()
                .find(|w| w.project == project(2))
                .expect("project 2 is watched");
            let (made, read) = not_begun_project(&*fake_host(), two, &store);
            assert_eq!(made.overflow, Some(foundry_proto::factory::HostKind::Vims));
            assert!(
                made.identity()
                    .logins
                    .iter()
                    .any(|login| login == "tomkaczocha"),
                "{:?}",
                made.identity()
            );
            assert_eq!(
                read.project_host.get(&project(2)),
                settings.project_host.get(&project(2))
            );
        }

        #[test]
        fn a_project_with_both_switches_on_shares_its_repo_as_any_watched_project() {
            let settings = project_two_on_both_switches(true);
            let (watched, left_out) = watched_and_left_out(&settings);
            assert!(watched.is_empty(), "{watched:?}");
            assert!(left_out[&project(1)].contains("p2"), "{left_out:?}");
            assert!(left_out[&project(2)].contains("p1"), "{left_out:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_project_with_both_switches_on_gets_its_own_lease_and_pass() {
            let (_dir, store) = open_store();
            store
                .lock()
                .unwrap()
                .apply_settings(project_two_on_both_switches(false))
                .unwrap();
            let host = fake_host();
            for login in [LOGIN, "b-bot"] {
                host.trackers
                    .lock()
                    .unwrap()
                    .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            }
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let host2 = host.clone();
            let both =
                tokio::task::spawn_blocking(move || came(|| host2.made.lock().unwrap().len() == 2))
                    .await
                    .unwrap();
            running.abort();
            assert!(both, "each project has a lease");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_status_of_a_shared_repo_is_written_once_and_not_every_scan() {
        let (_dir, store) = open_store();
        let mut settings = two_projects_on_one_repo_and_a_third();
        settings.projects.truncate(2);
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("both statuses", || {
                status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
            })
        })
        .await
        .unwrap();
        let next =
            |store: &Arc<Mutex<Store>>| store.lock().unwrap().own_next_factory_version().unwrap();
        let before = next(&store);
        for _ in 0..3 {
            clock.advance(SCAN);
            a_while().await;
        }
        let after = next(&store);
        running.abort();
        assert_eq!(after, before + 1, "no write in three scans");
    }

    /// A run of issue 3 in `repo` that holds a slot, as `a_run_holding_a_slot` writes for project 1.
    fn a_run_holding_a_slot_in(store: &Arc<Mutex<Store>>, repo: &str, login: &str) {
        use crate::factory::ledger::events::{Cause, CauseStep, Event};
        let ledger = ledger::Ledger::new(
            store.clone(),
            me(),
            1,
            Arc::new(|text: &str| text.to_owned()),
        );
        let run = foundry_proto::factory::RunId::new(repo, 3, 1).unwrap();
        let cause = Cause::new(CauseStep::Start, "test");
        let step = Event::StepChanged {
            step: "approved 2026-10-04T10:00:00Z".into(),
        };
        ledger.write(&run, &step, &cause).unwrap();
        let claimed = Event::Claimed {
            machine: me().to_string(),
            github_user: login.into(),
        };
        ledger.write(&run, &claimed, &cause).unwrap();
    }

    /// Lets a parked tracker go.
    fn let_go(gate: &Arc<(Mutex<bool>, Condvar)>) {
        let (open, turned) = &**gate;
        *open.lock().unwrap() = true;
        turned.notify_all();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_turned_off_gives_the_slots_its_runs_held_back_to_the_book() {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN), (2, "slow-bot")]);
        settings.factory.as_mut().unwrap().max_runs = 1;
        store.lock().unwrap().apply_settings(settings).unwrap();
        // Project 2's repo is softfac2.
        a_run_holding_a_slot_in(&store, "rawphp/softfac2", "slow-bot");
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let book = service.book.clone();
        let running = tokio::spawn(service.serve());
        let (slow2, book2) = (slow.clone(), book.clone());
        // Project 2's pass is parked in its first read of GitHub: only its seed counts its run.
        let held = tokio::task::spawn_blocking(move || {
            came(|| slow2.entered.load(Ordering::SeqCst)).then(|| book2.runs_free(1))
        })
        .await
        .unwrap();
        let mut off = settings_with(&[(1, LOGIN), (2, "slow-bot")]);
        off.seq = 2;
        off.factory.as_mut().unwrap().max_runs = 1;
        off.project_factory.get_mut(&project(2)).unwrap().on = false;
        store.lock().unwrap().apply_settings(off).unwrap();
        clock.advance(SCAN);
        let (host2, book2) = (host.clone(), book.clone());
        let freed = tokio::task::spawn_blocking(move || {
            let released = came(|| {
                host2.leases.lock().unwrap()[&project(2)]
                    .released
                    .load(Ordering::SeqCst)
            });
            released && came(|| book2.runs_free(1) == 1)
        })
        .await
        .unwrap();
        let_go(&gate);
        running.abort();
        assert_eq!(held, Some(0), "the run its ledger holds is counted");
        assert!(freed, "the slot comes back once the project is turned off");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restart_whose_seed_fails_keeps_what_the_book_held() {
        let (dir, store) = open_store();
        let mut settings = settings_with(&[(1, "slow-bot")]);
        settings.factory.as_mut().unwrap().max_runs = 1;
        store.lock().unwrap().apply_settings(settings).unwrap();
        a_run_holding_a_slot(&store);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let book = service.book.clone();
        let running = tokio::spawn(service.serve());
        let slow2 = slow.clone();
        let entered =
            tokio::task::spawn_blocking(move || came(|| slow2.entered.load(Ordering::SeqCst)))
                .await
                .unwrap();
        // A row no run id parses in the project's repo: the next count of its runs fails.
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', 'rawphp__softfac1__bad/x/1', 'x', 1, '{}')",
                [],
            )
            .unwrap();
        host.marks.lock().unwrap().insert("slow-bot".into(), 2);
        clock.advance(SCAN);
        let (host2, book2) = (host.clone(), book.clone());
        let after_restart = tokio::task::spawn_blocking(move || {
            came(|| host2.made.lock().unwrap().len() == 2).then(|| book2.runs_free(1))
        })
        .await
        .unwrap();
        let_go(&gate);
        running.abort();
        assert!(entered, "the first pass is under way");
        assert_eq!(
            after_restart,
            Some(0),
            "the old entry still counts when the new count fails"
        );
    }

    /// A tracker that refuses every call while it is down, and otherwise answers as `inner`.
    struct Flaky {
        inner: Arc<Hub>,
        down: AtomicBool,
        refused: AtomicUsize,
    }

    impl crate::factory::github::Gh for Flaky {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if self.down.load(Ordering::SeqCst) {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return Err(TrackerError::Other {
                    kind: github::OtherKind::NotStarted,
                    message: "down".into(),
                });
            }
            self.inner.gh(args)
        }

        fn label_writes(&self, repo: &str) -> u64 {
            crate::factory::github::Gh::label_writes(&*self.inner, repo)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_that_dies_outside_the_pass_keeps_the_memo_for_the_next() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let hub = Hub::new();
        hub.ready(5);
        let flaky = Arc::new(Flaky {
            inner: hub,
            down: AtomicBool::new(false),
            refused: AtomicUsize::new(0),
        });
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(flaky.clone(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let (store2, host2, flaky2, clock2) =
            (store.clone(), host.clone(), flaky.clone(), clock.clone());
        let ready_after = tokio::task::spawn_blocking(move || {
            let first = came(|| {
                status_of(&store2, project(1)).is_some_and(|status| !status.ready.is_empty())
            });
            // A good pass is in the memo. The next pass dies outside `pass::run`.
            host2.worker_dies_once.store(true, Ordering::SeqCst);
            let died = came(|| {
                clock2.advance(Duration::from_secs(3600));
                host2.worker_died.load(Ordering::SeqCst)
            });
            // Then GitHub fails: such a pass writes the last good results again.
            flaky2.down.store(true, Ordering::SeqCst);
            let failed = came(|| {
                clock2.advance(Duration::from_secs(3600));
                flaky2.refused.load(Ordering::SeqCst) >= 2
            });
            let ready = status_of(&store2, project(1)).map(|status| status.ready.len());
            let credential = status_of(&store2, project(1)).and_then(|status| status.credential);
            (first, died, failed, ready, credential)
        })
        .await
        .unwrap();
        running.abort();
        assert!(ready_after.0, "the first pass queued the ready issue");
        assert!(ready_after.1, "a pass died outside the pass");
        assert!(ready_after.2, "the passes after it ran");
        assert_eq!(
            ready_after.3,
            Some(1),
            "the failed pass wrote the last good results, which the dead pass did not drop"
        );
        assert_eq!(
            ready_after.4,
            Some(ActingAs::Login {
                login: LOGIN.into()
            }),
            "the failed pass names the credential too"
        );
    }

    /// Waits until this machine's status of project 1 is idle, moving the clock an hour at a
    /// time so the passes run, and answers what the first idle status says. The next pass
    /// waits an interval from the time the last one began, and the clock moves only once the
    /// status the last pass wrote has been read, so each move lets one more pass run, never
    /// two. No pass runs between the one that made the status idle and the read.
    async fn idle_said(store: &Arc<Mutex<Store>>, clock: &Arc<FakeClock>) -> Option<String> {
        let (store, clock) = (store.clone(), clock.clone());
        tokio::task::spawn_blocking(move || {
            let mut said = None;
            let mut moved_after = 0;
            came(|| {
                let Some(status) = status_of(&store, project(1)) else {
                    return false;
                };
                said = status.idle;
                if said.is_none() && status.pass > moved_after {
                    moved_after = status.pass;
                    clock.advance(Duration::from_secs(3600));
                }
                said.is_some()
            });
            said
        })
        .await
        .unwrap()
    }

    /// The fleet cannot be read, as when a newer build left a record: every pass fails before
    /// `pass::run` begins, and the third in a row makes the status idle.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn passes_that_cannot_read_the_fleet_are_counted_and_the_third_makes_the_status_idle() {
        let (dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "printer",
                    "unreadable",
                    me().to_string(),
                    1000,
                    r#"{"kind":"printer"}"#
                ],
            )
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("three passes that could not read the fleet leave it idle");
        assert!(said.contains("3 passes in a row failed"), "{said}");
        assert!(said.contains("the fleet could not be read"), "{said}");
    }

    /// A project on Vims whose `host_run` records include one this build cannot read: every
    /// pass fails before Vims is called, saying so, and the third in a row makes the status
    /// idle. The record is the only note of what was sent to Vims, so no pass goes on without it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn passes_of_a_vims_project_that_cannot_read_its_host_runs_fail_and_call_no_vims() {
        let (dir, store) = open_store();
        let mut settings = settings_with(&[(1, LOGIN)]);
        settings.project_factory.get_mut(&project(1)).unwrap().on = false;
        settings.project_host.insert(project(1), vims_host(LOGIN));
        store.lock().unwrap().apply_settings(settings).unwrap();
        let run = foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap();
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "host_run",
                    format!("{run}/1"),
                    me().to_string(),
                    1,
                    r#"{"kind":"host_run"}"#
                ],
            )
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let vims = Arc::new(crate::factory::vims::FakeVims::new());
        *host.vims.lock().unwrap() = Some(vims.clone());
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("three passes that could not read the host runs leave it idle");
        assert!(said.contains("3 passes in a row failed"), "{said}");
        assert!(
            said.contains("the Vims host runs could not be read"),
            "{said}"
        );
        assert!(said.contains(&format!("{run}/1")), "{said}");
        assert_eq!(vims.calls(), vec![]);
    }

    mod clock_resume_and_daemon_visibility {
        use foundry_proto::factory::{ProjectHost, RunId};

        use super::*;
        use crate::factory::ledger::events::{Cause, CauseStep, Event};
        use crate::test_log::Logged;

        fn a_run_event_at(store: &Arc<Mutex<Store>>, issue: u64, generation: u64) {
            let run = RunId::new("rawphp/softfac", issue, 1).unwrap();
            ledger::Ledger::new(
                store.clone(),
                me(),
                generation,
                Arc::new(|t: &str| t.to_owned()),
            )
            .write(
                &run,
                &Event::StepChanged {
                    step: "a step".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_run_event_written_after_the_first_tick_raises_the_generation_a_later_tick_is_given()
         {
            let (_dir, store) = open_store();
            store
                .lock()
                .unwrap()
                .apply_settings(settings_with(&[(1, LOGIN)]))
                .unwrap();
            a_run_event_at(&store, 3, 7);
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("the first tick", || host2.ticks(project(1)) == 1)
            })
            .await
            .unwrap();
            a_run_event_at(&store, 4, 11);
            clock.advance(LEASE_TICK);
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a second tick", || host2.ticks(project(1)) == 2)
            })
            .await
            .unwrap();
            running.abort();
            assert_eq!(host.given(project(1)), vec![7, 11]);
        }

        fn unreadable_run_event(db: &std::path::Path, issue: u64) {
            let other = MachineId(uuid::Uuid::from_u128(0x2));
            rusqlite::Connection::open(db)
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, 1, ?3)",
                    rusqlite::params![
                        format!("{}/{other}/1", run(issue)),
                        other.to_string(),
                        r#"{"kind":"run_event","later":true}"#
                    ],
                )
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_unreadable_run_event_after_the_first_tick_leaves_the_lease_ticking_with_what_it_read()
         {
            let (dir, store) = open_store();
            store
                .lock()
                .unwrap()
                .apply_settings(settings_with(&[(1, LOGIN)]))
                .unwrap();
            a_run_event_at(&store, 3, 7);
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("the first tick", || host2.ticks(project(1)) == 1)
            })
            .await
            .unwrap();
            unreadable_run_event(&dir.path().join("foundry.db"), 4);
            clock.advance(LEASE_TICK);
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a tick past the unreadable row", || {
                    host2.ticks(project(1)) == 2
                })
            })
            .await
            .unwrap();
            a_run_event_at(&store, 5, 11);
            clock.advance(LEASE_TICK);
            let host2 = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a tick that reads the later event", || {
                    host2.ticks(project(1)) == 3
                })
            })
            .await
            .unwrap();
            running.abort();
            assert_eq!(host.given(project(1)), vec![7, 7, 11]);
        }

        #[test]
        fn the_run_events_are_read_again_only_above_what_each_writer_was_read_to() {
            let (dir, store) = open_store();
            a_run_event_at(&store, 3, 7);
            let mut generations = EventGenerations::default();
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
            rusqlite::Connection::open(dir.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "UPDATE factory_records SET record = '{\"kind\":\"run_event\"}' \
                     WHERE kind = 'run_event'",
                    [],
                )
                .unwrap();
            a_run_event_at(&store, 5, 11);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
            assert!(store.lock().unwrap().run_events(&run(3)).is_err());
        }

        #[test]
        fn a_run_event_that_cannot_be_read_fails_the_read_and_the_rest_are_still_read() {
            let (dir, store) = open_store();
            a_run_event_at(&store, 3, 7);
            unreadable_run_event(&dir.path().join("foundry.db"), 4);
            a_run_event_at(&store, 5, 11);
            let mut generations = EventGenerations::default();
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            assert_eq!(generations.highest, 11);
            assert!(!generations.read_once);
        }

        fn stored_by(store: &Arc<Mutex<Store>>, writer: MachineId) -> u64 {
            store
                .lock()
                .unwrap()
                .highest_factory_version(writer)
                .unwrap()
                .unwrap()
        }

        #[test]
        fn each_writer_is_read_again_only_above_what_it_had_stored_when_a_read_began() {
            let (_dir, store) = open_store();
            a_run_event_at(&store, 3, 7);
            let mut generations = EventGenerations::default();
            generations.read(&store, "rawphp/softfac").unwrap();
            generations.read(&store, "rawphp/softfac").unwrap();
            let first = stored_by(&store, me());
            assert_eq!(generations.marks, BTreeMap::from([(me(), first)]));
            a_run_event_at(&store, 5, 11);
            let later = stored_by(&store, me());
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
            assert_eq!(generations.marks, BTreeMap::from([(me(), later)]));
            a_run_event_at(&store, 6, 13);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 13);
        }

        fn unreadable_run_event_by(
            db: &std::path::Path,
            writer: MachineId,
            issue: u64,
            version: u64,
        ) {
            rusqlite::Connection::open(db)
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        format!("{}/{writer}/{version}", run(issue)),
                        writer.to_string(),
                        i64::try_from(version).unwrap(),
                        r#"{"kind":"run_event","later":true}"#
                    ],
                )
                .unwrap();
        }

        fn without_unreadable_rows(db: &std::path::Path) {
            rusqlite::Connection::open(db)
                .unwrap()
                .execute(
                    "DELETE FROM factory_records WHERE record LIKE '%\"later\":true%'",
                    [],
                )
                .unwrap();
        }

        #[test]
        fn a_writer_with_a_run_event_that_cannot_be_read_is_marked_just_below_it_and_its_other_events_still_count()
         {
            let (dir, store) = open_store();
            let db = dir.path().join("foundry.db");
            a_run_event_at(&store, 3, 7);
            let mut generations = EventGenerations::default();
            generations.read(&store, "rawphp/softfac").unwrap();
            a_run_event_at(&store, 4, 12);
            a_run_event_at(&store, 5, 9);
            let unreadable = stored_by(&store, me()) + 1;
            unreadable_run_event_by(&db, me(), 4, unreadable);
            for _ in 0..3 {
                assert!(generations.read(&store, "rawphp/softfac").is_err());
                assert_eq!(generations.highest, 12);
                assert_eq!(generations.marks.get(&me()), Some(&(unreadable - 1)));
            }
            without_unreadable_rows(&db);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 12);
            assert_eq!(generations.marks.get(&me()), Some(&stored_by(&store, me())));
        }

        #[test]
        fn a_run_event_stored_while_a_read_runs_is_below_no_mark_that_read_takes() {
            let (_dir, store) = open_store();
            a_run_event_at(&store, 3, 7);
            let mut generations = EventGenerations::default();
            generations.read(&store, "rawphp/softfac").unwrap();
            generations.read(&store, "rawphp/softfac").unwrap();
            let before = stored_by(&store, me());
            let began = generations.reached(&store);
            a_run_event_at(&store, 5, 11);
            generations
                .read_after(&store, "rawphp/softfac", began)
                .unwrap();
            assert_eq!(generations.marks.get(&me()), Some(&before));
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 11);
        }

        #[test]
        fn a_repo_with_no_runs_reads_no_run_event_rows_of_other_repos() {
            let (_dir, store) = open_store();
            a_run_event_at(&store, 3, 7);
            let mut generations = EventGenerations::default();
            assert_eq!(generations.read(&store, "rawphp/other").unwrap(), 0);
            let before = Store::run_rows_read();
            assert_eq!(generations.read(&store, "rawphp/other").unwrap(), 0);
            assert_eq!(Store::run_rows_read(), before);
        }

        fn a_machine_that_takes_runs(store: &Arc<Mutex<Store>>) {
            let mut settings = settings_with(&[(1, LOGIN)]);
            settings.machines.push(foundry_proto::settings::Machine {
                id: me(),
                name: "builder".into(),
                address: String::new(),
                key: Hex::default(),
            });
            settings.limits.insert(
                me(),
                foundry_proto::settings::Limits {
                    max_sessions: 8,
                    max_load_per_core: 1.0,
                    min_free_disk: foundry_proto::units::Bytes(10_000_000_000),
                },
            );
            let mut store = store.lock().unwrap();
            store.apply_settings(settings).unwrap();
            let version = store.own_next_version().unwrap();
            let sample =
                foundry_proto::record::AnyRecord::MachineSample(foundry_proto::record::Record {
                    version,
                    ..crate::factory::runs::testing::sample(me(), 0)
                });
            store.apply(&sample, me()).unwrap();
            let held = foundry_proto::factory::MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            };
            store
                .write_own_factory(me(), foundry_proto::factory::FactoryBody::Held(held))
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_claim_that_failed_in_a_served_pass_is_warned_through_the_hosts_hider() {
            let logged = Logged::everywhere();
            let (_dir, store) = open_store();
            a_machine_that_takes_runs(&store);
            let fake = fake_host();
            let hub = Hub::new();
            hub.ready(5);
            fake.worker.on_create(Err(worker::WorkerError::Failed(
                "refused ghp_secret123".into(),
            )));
            fake.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(hub, shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            *fake.hider.lock().unwrap() = Some(hiding());
            let service = Factory::new(store.clone(), me(), fake, freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let failed = format!("{}", run(5));
            let warned = || {
                logged.warnings().iter().any(|warning| {
                    warning.contains(&failed)
                        && warning.contains("error: the call failed: refused [hidden]")
                })
            };
            for _ in 0..4 {
                if warned() {
                    break;
                }
                clock.advance(Duration::from_secs(600));
                a_while().await;
            }
            running.abort();
            assert!(warned(), "{}", logged.text());
            assert!(
                !logged.text().contains("ghp_secret123"),
                "{}",
                logged.text()
            );
        }

        fn run(issue: u64) -> RunId {
            RunId::new("rawphp/softfac", issue, 1).unwrap()
        }

        fn report(runs: &[(u64, &str)]) -> pass::PassReport {
            pass::PassReport {
                runs: runs
                    .iter()
                    .map(|(issue, said)| (run(*issue), (*said).to_owned()))
                    .collect(),
                ..pass::PassReport::default()
            }
        }

        fn hiding() -> Hide {
            Arc::new(|text: &str| text.replace("ghp_secret123", "[hidden]"))
        }

        #[test]
        fn a_run_error_is_warned_once_while_it_says_the_same_with_its_secrets_hidden() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                let failing = report(&[(5, "error: the push was refused: ghp_secret123")]);
                for _ in 0..3 {
                    log_run_notes(project(1), &failing, &mut said, &hiding());
                }
            }
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains("[hidden]"), "{warnings:?}");
            assert!(warnings[0].contains(&run(5).to_string()), "{warnings:?}");
            assert!(
                !logged.text().contains("ghp_secret123"),
                "{}",
                logged.text()
            );
        }

        #[test]
        fn a_run_note_is_logged_when_it_changes_and_not_while_it_stays() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI"), (6, "claimed")]),
                    &mut said,
                    &hiding(),
                );
                log_run_notes(
                    project(1),
                    &report(&[(5, "the pull request is open"), (6, "claimed")]),
                    &mut said,
                    &hiding(),
                );
            }
            let text = logged.text();
            assert_eq!(text.matches("it waits for CI").count(), 1, "{text}");
            assert_eq!(text.matches("claimed").count(), 1, "{text}");
            assert_eq!(
                text.matches("the pull request is open").count(),
                1,
                "{text}"
            );
            assert!(logged.warnings().is_empty(), "{text}");
        }

        #[test]
        fn a_run_a_whole_pass_no_longer_names_is_forgotten_and_one_that_ended_early_forgets_none() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
                let ended = pass::PassReport {
                    failed: Some("GitHub did not answer".into()),
                    ..report(&[])
                };
                log_run_notes(project(1), &ended, &mut said, &hiding());
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
                log_run_notes(project(1), &report(&[]), &mut said, &hiding());
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
            }
            let text = logged.text();
            assert_eq!(text.matches("it waits for CI").count(), 2, "{text}");
        }

        #[test]
        fn a_pass_that_lost_the_lease_forgets_none_of_the_runs_it_said() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
                let lost = pass::PassReport {
                    lease_lost: true,
                    ..report(&[])
                };
                log_run_notes(project(1), &lost, &mut said, &hiding());
                log_run_notes(
                    project(1),
                    &report(&[(5, "it waits for CI")]),
                    &mut said,
                    &hiding(),
                );
            }
            let text = logged.text();
            assert_eq!(text.matches("it waits for CI").count(), 1, "{text}");
        }

        #[test]
        fn a_claim_that_failed_is_warned_with_its_secrets_hidden() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                let failing = report(&[(
                    5,
                    "claimed on a-host; error: the worker refused: ghp_secret123",
                )]);
                log_run_notes(project(1), &failing, &mut said, &hiding());
            }
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("claimed on a-host; error: the worker refused: [hidden]"),
                "{warnings:?}"
            );
            assert!(
                !logged.text().contains("ghp_secret123"),
                "{}",
                logged.text()
            );
        }

        #[test]
        fn an_orphan_that_was_not_archived_is_warned_with_its_secrets_hidden() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                let failing = report(&[(
                    5,
                    "an orphan was not archived: the store refused: ghp_secret123",
                )]);
                log_run_notes(project(1), &failing, &mut said, &hiding());
            }
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("an orphan was not archived: the store refused: [hidden]"),
                "{warnings:?}"
            );
        }

        #[test]
        fn a_run_with_an_error_among_its_notes_is_warned_once_with_all_of_them() {
            let logged = Logged::default();
            let mut said = BTreeMap::new();
            {
                let _capture = logged.capture();
                let notes = report(&[
                    (5, "it waits for CI"),
                    (5, "error: the push was refused: ghp_secret123"),
                ]);
                log_run_notes(project(1), &notes, &mut said, &hiding());
            }
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].contains("it waits for CI; error: the push was refused: [hidden]"),
                "{warnings:?}"
            );
            assert_eq!(logged.text().matches("it waits for CI").count(), 1);
        }

        #[test]
        fn a_project_whose_fleet_switch_is_on_with_no_valid_login_is_told_so() {
            for logins in [vec![], vec!["not a login!".to_owned()]] {
                let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
                settings
                    .project_factory
                    .get_mut(&project(2))
                    .unwrap()
                    .logins = logins;
                let (watched, left_out) = watched_and_left_out(&settings);
                assert_eq!(
                    watched.iter().map(|w| w.project).collect::<Vec<_>>(),
                    [project(1)]
                );
                let reason = left_out.get(&project(2)).expect("a reason");
                for words in ["factory:<project>", "login"] {
                    assert!(reason.contains(words), "{words} in {reason}");
                }
                assert!(!reason.contains("not a login!"), "{reason}");
            }
        }

        #[test]
        fn a_project_whose_host_switch_is_on_with_no_valid_login_is_told_so() {
            let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
            settings.project_factory.get_mut(&project(2)).unwrap().on = false;
            settings.project_host.insert(
                project(2),
                ProjectHost {
                    on: true,
                    paused: false,
                    login: "not a login!".into(),
                    options: foundry_proto::factory::HostOptions::Vims(
                        foundry_proto::factory::VimsOptions::default(),
                    ),
                },
            );
            let (watched, left_out) = watched_and_left_out(&settings);
            assert_eq!(
                watched.iter().map(|w| w.project).collect::<Vec<_>>(),
                [project(1)]
            );
            let reason = left_out.get(&project(2)).expect("a reason");
            for words in ["host:<project>", "vims", "login"] {
                assert!(reason.contains(words), "{words} in {reason}");
            }
            assert!(!reason.contains("not a login!"), "{reason}");
        }

        #[test]
        fn a_project_on_with_a_repo_that_is_not_on_github_is_told_so() {
            let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
            settings.projects[1].repo = "https://gitlab.com/rawphp/softfac2".into();
            let (watched, left_out) = watched_and_left_out(&settings);
            assert_eq!(
                watched.iter().map(|w| w.project).collect::<Vec<_>>(),
                [project(1)]
            );
            let reason = left_out.get(&project(2)).expect("a reason");
            assert!(reason.contains("GitHub"), "{reason}");
        }

        #[test]
        fn a_project_with_neither_switch_on_is_not_left_out() {
            let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
            let factory = settings.project_factory.get_mut(&project(2)).unwrap();
            factory.on = false;
            factory.logins.clear();
            settings.projects[1].repo = "https://gitlab.com/rawphp/softfac2".into();
            let (_, left_out) = watched_and_left_out(&settings);
            assert!(left_out.is_empty(), "{left_out:?}");
        }
    }

    mod lease_tick_reads {
        use foundry_proto::factory::RunId;

        use super::*;
        use crate::factory::ledger::events::{Cause, CauseStep, Event};

        fn a_run_event_of(store: &Arc<Mutex<Store>>, repo: &str, issue: u64, generation: u64) {
            let run = RunId::new(repo, issue, 1).unwrap();
            ledger::Ledger::new(
                store.clone(),
                me(),
                generation,
                Arc::new(|t: &str| t.to_owned()),
            )
            .write(
                &run,
                &Event::StepChanged {
                    step: "a step".into(),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        }

        #[test]
        fn a_tick_with_nothing_new_hands_back_no_run_event_row_however_many_runs_the_repo_has() {
            let (_dir, store) = open_store();
            for issue in 1..=50 {
                a_run_event_of(&store, "rawphp/softfac", issue, issue + 3);
            }
            let mut generations = EventGenerations::default();
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 53);
            let before = Store::run_rows_read();
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 53);
            assert_eq!(Store::run_rows_read(), before);
        }

        #[test]
        fn a_run_event_of_a_repo_whose_keys_fall_inside_the_repos_range_does_not_raise_its_generation()
         {
            let (_dir, store) = open_store();
            a_run_event_of(&store, "rawphp/softfac", 3, 7);
            a_run_event_of(&store, "rawphp/softfac__x", 4, 20);
            let mut generations = EventGenerations::default();
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
            a_run_event_of(&store, "rawphp/softfac__x", 5, 30);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 7);
        }

        fn other() -> MachineId {
            MachineId(uuid::Uuid::from_u128(0x2))
        }

        fn third() -> MachineId {
            MachineId(uuid::Uuid::from_u128(0x3))
        }

        fn a_run_event_by(
            store: &Arc<Mutex<Store>>,
            writer: MachineId,
            version: u64,
            issue: u64,
            generation: u64,
        ) {
            ledger::testing::put(
                store,
                writer,
                version,
                &RunId::new("rawphp/softfac", issue, 1).unwrap(),
                generation,
                1_000,
                "step_changed",
                serde_json::json!({"step": "a step"}),
                None,
            );
        }

        fn an_unreadable_run_event_by(
            db: &std::path::Path,
            writer: MachineId,
            issue: u64,
            version: u64,
        ) {
            rusqlite::Connection::open(db)
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('run_event', ?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        format!(
                            "{}/{writer}/{version}",
                            RunId::new("rawphp/softfac", issue, 1).unwrap()
                        ),
                        writer.to_string(),
                        i64::try_from(version).unwrap(),
                        r#"{"kind":"run_event","later":true}"#
                    ],
                )
                .unwrap();
        }

        fn stored_by(store: &Arc<Mutex<Store>>, writer: MachineId) -> u64 {
            store
                .lock()
                .unwrap()
                .highest_factory_version(writer)
                .unwrap()
                .unwrap()
        }

        fn without_unreadable_rows(db: &std::path::Path) {
            rusqlite::Connection::open(db)
                .unwrap()
                .execute(
                    "DELETE FROM factory_records WHERE record LIKE '%\"later\":true%'",
                    [],
                )
                .unwrap();
        }

        #[test]
        fn a_writer_with_a_run_event_that_cannot_be_read_keeps_its_mark_while_another_writers_mark_rises()
         {
            let (dir, store) = open_store();
            let db = dir.path().join("foundry.db");
            a_run_event_of(&store, "rawphp/softfac", 3, 7);
            a_run_event_by(&store, other(), 1, 4, 8);
            a_run_event_by(&store, third(), 1, 8, 6);
            let mut generations = EventGenerations::default();
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 8);
            assert_eq!(generations.marks.get(&other()), Some(&1));
            an_unreadable_run_event_by(&db, other(), 5, 2);
            a_run_event_by(&store, other(), 3, 6, 15);
            a_run_event_of(&store, "rawphp/softfac", 7, 11);
            a_run_event_by(&store, third(), 2, 9, 12);
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            assert_eq!(generations.marks.get(&other()), Some(&(2 - 1)));
            assert_eq!(generations.marks.get(&me()), Some(&stored_by(&store, me())));
            assert_eq!(generations.marks.get(&third()), Some(&2));
            assert_eq!(generations.highest, 15);
            without_unreadable_rows(&db);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 15);
            assert_eq!(generations.marks.get(&other()), Some(&3));
        }

        #[test]
        fn a_writer_with_a_run_event_that_cannot_be_read_hands_back_only_that_row_on_the_next_tick()
        {
            let (dir, store) = open_store();
            let db = dir.path().join("foundry.db");
            for issue in 1..=50 {
                a_run_event_of(&store, "rawphp/softfac", issue, issue + 3);
            }
            an_unreadable_run_event_by(&db, me(), 51, stored_by(&store, me()) + 1);
            let mut generations = EventGenerations::default();
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            let before = Store::run_rows_read();
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            assert_eq!(Store::run_rows_read() - before, 1);
        }

        fn repaired_with_generation(
            db: &std::path::Path,
            writer: MachineId,
            from: u64,
            version: u64,
            generation: u64,
        ) {
            let conn = rusqlite::Connection::open(db).unwrap();
            let json: String = conn
                .query_row(
                    "SELECT record FROM factory_records WHERE owner = ?1 AND version = ?2",
                    rusqlite::params![writer.to_string(), i64::try_from(from).unwrap()],
                    |row| row.get(0),
                )
                .unwrap();
            let mut record: FactoryRecord = serde_json::from_str(&json).unwrap();
            record.version = version;
            let FactoryBody::RunEvent(event) = &mut record.body else {
                panic!("not a run event: {json}");
            };
            event.generation = generation;
            conn.execute(
                "UPDATE factory_records SET record = ?1 WHERE owner = ?2 AND version = ?3",
                rusqlite::params![
                    serde_json::to_string(&record).unwrap(),
                    writer.to_string(),
                    i64::try_from(version).unwrap()
                ],
            )
            .unwrap();
        }

        #[test]
        fn a_writer_with_two_run_events_that_cannot_be_read_is_marked_just_below_the_lower_one() {
            let (dir, store) = open_store();
            let db = dir.path().join("foundry.db");
            a_run_event_by(&store, other(), 1, 4, 8);
            an_unreadable_run_event_by(&db, other(), 5, 2);
            a_run_event_by(&store, other(), 3, 6, 9);
            an_unreadable_run_event_by(&db, other(), 7, 4);
            let mut generations = EventGenerations::default();
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            assert_eq!(generations.highest, 9);
            assert_eq!(generations.marks.get(&other()), Some(&(2 - 1)));
            repaired_with_generation(&db, other(), 1, 2, 20);
            assert!(generations.read(&store, "rawphp/softfac").is_err());
            assert_eq!(generations.highest, 20);
            assert_eq!(generations.marks.get(&other()), Some(&(4 - 1)));
            without_unreadable_rows(&db);
            assert_eq!(generations.read(&store, "rawphp/softfac").unwrap(), 20);
            assert_eq!(generations.marks.get(&other()), Some(&3));
        }
    }

    mod login_underscore {
        use super::*;

        #[test]
        fn a_fleet_project_whose_login_has_an_underscore_is_watched_as_that_login() {
            let settings = settings_with(&[(1, LOGIN), (2, "octo_acme")]);
            let (watched, left_out) = watched_and_left_out(&settings);
            assert!(left_out.is_empty(), "{left_out:?}");
            let two = watched
                .iter()
                .find(|w| w.project == project(2))
                .expect("project 2 watched");
            assert_eq!(two.login, "octo_acme");
            assert_eq!(two.logins, ["octo_acme"]);
            assert_eq!(two.host, None);
        }

        #[test]
        fn a_host_project_whose_login_has_an_underscore_is_watched_as_that_login() {
            let mut settings = settings_with(&[(1, LOGIN), (2, "b-bot")]);
            settings.project_factory.get_mut(&project(2)).unwrap().on = false;
            settings.project_host.insert(
                project(2),
                foundry_proto::factory::ProjectHost {
                    on: true,
                    paused: false,
                    login: "octo_acme".into(),
                    options: foundry_proto::factory::HostOptions::Vims(
                        foundry_proto::factory::VimsOptions::default(),
                    ),
                },
            );
            let (watched, left_out) = watched_and_left_out(&settings);
            assert!(left_out.is_empty(), "{left_out:?}");
            let two = watched
                .iter()
                .find(|w| w.project == project(2))
                .expect("project 2 watched");
            assert_eq!(two.login, "octo_acme");
            assert_eq!(two.logins, ["octo_acme"]);
            assert_eq!(
                two.host.as_ref().map(|host| host.login.as_str()),
                Some("octo_acme")
            );
        }
    }

    mod skills {
        use foundry_proto::factory::{HostRun, HostRunBody, RunId, VimsRun, WorkspaceRole};
        use serde_json::json;

        use super::*;
        use crate::factory::vims::{FakeVims, Reply};

        const KEY: &str = "foundry:rawphp__softfac__8__1:build:skills:1";

        fn launched_build(store: &Mutex<Store>) {
            let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
            let entry = serde_json::from_value(json!({
                "role": WorkspaceRole::Build,
                "source": "golden:abc",
                "commit": "1111111111111111111111111111111111111111",
                "vims_id": "wsp_1",
                "model": "opus",
                "effort": "high",
                "launch": {"turn": 1, "line": "go"},
                "attempts": {"skills": 1, "turn:1": 1},
            }))
            .unwrap();
            let mut store = store.lock().unwrap();
            let record = FactoryRecord {
                owner: me(),
                version: store.own_next_factory_version().unwrap(),
                body: FactoryBody::HostRun(HostRun {
                    run,
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: vec![entry],
                        excused: Vec::new(),
                        turn_mode: Default::default(),
                        placed_by: None,
                    }),
                }),
            };
            store.apply_factory(&record, me()).unwrap();
        }

        fn refused_lines(logged: &crate::test_log::Logged) -> usize {
            logged
                .warnings()
                .iter()
                .filter(|line| line.contains("this machine has no skills hub"))
                .count()
        }

        async fn sent_skills(with_skills: bool) -> bool {
            let (_dir, store) = open_store();
            let data = tempfile::tempdir().unwrap();
            let hub = data.path().join(".claude").join("skills");
            std::fs::create_dir_all(hub.join("factory-build")).unwrap();
            std::fs::write(
                hub.join("factory-build").join("SKILL.md"),
                "---\nname: factory-build\ndescription: Build one issue.\n---\nbody\n",
            )
            .unwrap();
            let mut settings = settings_with(&[(1, LOGIN)]);
            settings.project_factory.get_mut(&project(1)).unwrap().on = false;
            settings.project_host.insert(project(1), vims_host(LOGIN));
            store.lock().unwrap().apply_settings(settings).unwrap();
            launched_build(&store);
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let vims = Arc::new(FakeVims::new());
            for _ in 0..50 {
                vims.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
            }
            vims.when(
                "exec",
                "foundry:skills",
                Reply::ok(r#"{"id":"op_skills","status":"running"}"#),
            );
            *host.vims.lock().unwrap() = Some(vims.clone());
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
            if with_skills {
                service = service.with_skills(hub);
            }
            let logged = crate::test_log::Logged::everywhere();
            let running = tokio::spawn(service.serve());
            let watched = vims.clone();
            let sent = tokio::task::spawn_blocking(move || {
                let sent = || watched.calls().iter().any(|call| call.key() == Some(KEY));
                let dropped = || {
                    store
                        .lock()
                        .unwrap()
                        .host_runs("rawphp/softfac")
                        .unwrap()
                        .iter()
                        .all(|host| {
                            let HostRunBody::Vims(vims) = &host.body;
                            vims.workspaces
                                .iter()
                                .all(|w| !w.attempts.contains_key("skills"))
                        })
                };
                if with_skills {
                    assert!(
                        came(|| sent() || dropped()),
                        "the pass carried the launch on"
                    );
                } else {
                    assert!(
                        came(|| refused_lines(&logged) > 0),
                        "the pass stopped at the missing skills hub"
                    );
                }
                sent()
            })
            .await
            .unwrap();
            running.abort();
            sent
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_skills_sends_them() {
            assert!(sent_skills(true).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_no_skills_sends_none() {
            assert!(!sent_skills(false).await);
        }
    }

    mod lessons {
        use foundry_proto::factory::{HostRun, HostRunBody, RunId, VimsRun, WorkspaceRole};
        use serde_json::json;

        use super::*;
        use crate::factory::vims::{Exec, FakeVims, Reply};
        use crate::lessons::Queue;

        const TURN_KEY: &str = "foundry:rawphp__softfac__8__1:build:turn:1:1";

        fn ended_build(store: &Mutex<Store>) {
            let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
            let entry = serde_json::from_value(json!({
                "role": WorkspaceRole::Build,
                "source": "golden:abc",
                "commit": "1111111111111111111111111111111111111111",
                "vims_id": "wsp_1",
                "model": "opus",
                "effort": "high",
                "attempts": {"turn:1": 1},
            }))
            .unwrap();
            let mut store = store.lock().unwrap();
            let record = FactoryRecord {
                owner: me(),
                version: store.own_next_factory_version().unwrap(),
                body: FactoryBody::HostRun(HostRun {
                    run,
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: vec![entry],
                        excused: Vec::new(),
                        turn_mode: Default::default(),
                        placed_by: None,
                    }),
                }),
            };
            store.apply_factory(&record, me()).unwrap();
        }

        fn calls_with(vims: &FakeVims, marker: &str) -> usize {
            vims.calls()
                .iter()
                .filter(|call| call.argv().iter().any(|arg| arg.contains(marker)))
                .count()
        }

        async fn harvested(with_lessons: bool) -> bool {
            let (_dir, store) = open_store();
            let mut settings = settings_with(&[(1, LOGIN)]);
            settings.project_factory.get_mut(&project(1)).unwrap().on = false;
            settings.project_host.insert(project(1), vims_host(LOGIN));
            store.lock().unwrap().apply_settings(settings).unwrap();
            ended_build(&store);
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let vims = Arc::new(FakeVims::new());
            let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"c1"}"#;
            vims.when(
                "exec",
                "foundry:turn",
                Reply::ok(r#"{"id":"op_turn1","status":"running"}"#),
            );
            vims.exec(
                "wsp_1",
                &Exec {
                    cwd: None,
                    timeout_seconds: None,
                    no_wait: true,
                    argv: vec!["bash".into(), "-lc".into(), "# foundry:turn".into()],
                    stdin: Vec::new(),
                },
                TURN_KEY,
            )
            .unwrap();
            let lessons = concat!(
                "FOUNDRY-LESSONS-BEGIN\nreview 21\n# review\n- from vims\n\nFOUNDRY-LESSONS-END\n",
                "FOUNDRY-DELIVERED-BEGIN\nreview 9\n# review\n\nFOUNDRY-DELIVERED-END\n"
            );
            for _ in 0..200 {
                vims.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
                vims.on(
                    "github",
                    Reply::ok(crate::factory::vims::fake::real::github(&[(
                        "rawphp", LOGIN,
                    )])),
                );
                vims.when(
                    "operation show",
                    "op_turn1",
                    Reply::ok(r#"{"id":"op_turn1","status":"succeeded","exitCode":0}"#),
                );
                vims.when(
                    "exec",
                    "foundry:probe",
                    Reply::ok(r#"{"id":"op_probe","status":"running"}"#),
                );
                vims.when(
                    "operation show",
                    "op_probe",
                    Reply::ok(r#"{"id":"op_probe","status":"succeeded","exitCode":0}"#),
                );
                vims.when(
                    "operation logs",
                    "op_probe",
                    Reply::ok(format!("gone published\n{result}\n")),
                );
                vims.when(
                    "exec",
                    "foundry:harvest",
                    Reply::ok(r#"{"id":"op_h","status":"running"}"#),
                );
                vims.when(
                    "operation show",
                    "op_h",
                    Reply::ok(r#"{"id":"op_h","status":"succeeded","exitCode":0}"#),
                );
                vims.when("operation logs", "op_h", Reply::ok(lessons));
            }
            *host.vims.lock().unwrap() = Some(vims.clone());
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let queue = Queue::new();
            let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
            if with_lessons {
                service = service.with_lessons(queue.sender());
            }
            let running = tokio::spawn(service.serve());
            let watched = vims.clone();
            let sent = tokio::task::spawn_blocking(move || {
                assert!(
                    came(|| calls_with(&watched, "foundry:probe") > 0),
                    "the pass read the turn"
                );
                if with_lessons {
                    assert!(
                        came(|| calls_with(&watched, "foundry:harvest") > 0),
                        "the pass harvested"
                    );
                } else {
                    std::thread::sleep(Duration::from_millis(500));
                }
                calls_with(&watched, "foundry:harvest") > 0
            })
            .await
            .unwrap();
            running.abort();
            sent
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_lessons_harvests_an_ended_turn() {
            assert!(harvested(true).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_no_lessons_harvests_nothing() {
            assert!(!harvested(false).await);
        }
    }

    mod each_run_on_its_own_host {
        use foundry_proto::factory::{
            HostRun, HostRunBody, RunEvent, RunId, TurnMode, VimsRun, VimsWorkspace, WorkspaceRole,
        };
        use serde_json::json;

        use super::*;
        use crate::factory::ledger::events::names::FINISHED;
        use crate::factory::vims::FakeVims;

        fn put(store: &Mutex<Store>, body: FactoryBody) {
            let mut store = store.lock().unwrap();
            let record = FactoryRecord {
                owner: me(),
                version: store.own_next_factory_version().unwrap(),
                body,
            };
            store.apply_factory(&record, me()).unwrap();
        }

        fn run() -> RunId {
            RunId::new("rawphp/softfac", 8, 1).unwrap()
        }

        fn host_run(workspaces: Vec<VimsWorkspace>) -> FactoryBody {
            FactoryBody::HostRun(HostRun {
                run: run(),
                generation: 1,
                body: HostRunBody::Vims(VimsRun {
                    workspaces,
                    excused: Vec::new(),
                    turn_mode: TurnMode::Headless,
                    placed_by: None,
                }),
            })
        }

        fn build_workspace() -> VimsWorkspace {
            serde_json::from_value(json!({
                "role": WorkspaceRole::Build,
                "source": "golden:abc",
                "commit": "1111111111111111111111111111111111111111",
                "vims_id": "wsp_1",
            }))
            .unwrap()
        }

        fn finished() -> FactoryBody {
            FactoryBody::RunEvent(RunEvent {
                run: run(),
                generation: 1,
                ts: "2026-12-16T00:00:00Z".into(),
                ms: 0,
                event: FINISHED.into(),
                data: json!({}),
                cause: None,
            })
        }

        async fn vims_read(records: Vec<FactoryBody>) -> bool {
            let (_dir, store) = open_store();
            let mut settings = settings_with(&[(1, LOGIN)]);
            let mut off = vims_host(LOGIN);
            off.on = false;
            settings.project_host.insert(project(1), off);
            store.lock().unwrap().apply_settings(settings).unwrap();
            for body in records {
                put(&store, body);
            }
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let vims = Arc::new(FakeVims::new());
            *host.vims.lock().unwrap() = Some(vims.clone());
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let watched = vims.clone();
            let read = tokio::task::spawn_blocking(move || {
                let mut moved_after = 0;
                came(|| {
                    if !watched.calls().is_empty() {
                        return true;
                    }
                    let Some(status) = status_of(&store, project(1)) else {
                        return false;
                    };
                    if status.pass > moved_after {
                        moved_after = status.pass;
                        clock.advance(Duration::from_secs(3600));
                    }
                    status.pass >= 3
                });
                !watched.calls().is_empty()
            })
            .await
            .unwrap();
            running.abort();
            read
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_while_a_vims_run_has_not_ended()
         {
            assert!(vims_read(vec![host_run(Vec::new()), stepped()]).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_while_a_vims_workspace_is_left()
         {
            assert!(vims_read(vec![host_run(vec![build_workspace()]), finished()]).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_with_no_vims_run_left_builds_no_vims_worker() {
            assert!(!vims_read(Vec::new()).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_whose_vims_runs_ended_with_no_workspace_builds_no_vims_worker() {
            assert!(!vims_read(vec![host_run(Vec::new()), finished()]).await);
        }

        fn stepped() -> FactoryBody {
            FactoryBody::RunEvent(RunEvent {
                run: run(),
                generation: 1,
                ts: "2026-12-16T00:00:00Z".into(),
                ms: 0,
                event: crate::factory::ledger::events::names::STEP_CHANGED.into(),
                data: json!({ "step": "build-session-launched" }),
                cause: None,
            })
        }

        fn claimed_at_vims() -> FactoryBody {
            FactoryBody::RunEvent(RunEvent {
                run: run(),
                generation: 1,
                ts: "2026-12-16T00:00:00Z".into(),
                ms: 0,
                event: crate::factory::ledger::events::names::CLAIMED.into(),
                data: json!({
                    "machine": foundry_proto::factory::Target::Host(foundry_proto::factory::HostKind::Vims).to_string(),
                    "github_user": LOGIN,
                }),
                cause: None,
            })
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_whose_vims_switch_is_off_reads_vims_for_a_run_claimed_there_with_no_host_run()
         {
            assert!(vims_read(vec![claimed_at_vims()]).await);
        }

        mod each_run_as_its_own_hosts_login {
            use super::*;

            async fn asked_past_the_login(named: &str) -> bool {
                let (_dir, store) = open_store();
                let mut settings = settings_with(&[(1, LOGIN)]);
                settings
                    .project_factory
                    .get_mut(&project(1))
                    .unwrap()
                    .logins = vec!["edited".into()];
                let mut off = vims_host("vims-login");
                off.on = false;
                settings.project_host.insert(project(1), off);
                store.lock().unwrap().apply_settings(settings).unwrap();
                put(&store, host_run(Vec::new()));
                put(&store, stepped());
                let host = fake_host();
                host.trackers
                    .lock()
                    .unwrap()
                    .insert("edited".into(), Arc::new(Hiding::new(Hub::new(), shown())));
                let vims = Arc::new(FakeVims::new());
                for _ in 0..200 {
                    vims.on(
                        "github",
                        crate::factory::vims::fake::Reply::ok(
                            crate::factory::vims::fake::real::github(&[("rawphp", named)]),
                        ),
                    );
                }
                *host.vims.lock().unwrap() = Some(vims.clone());
                let clock = Arc::new(FakeClock::new());
                let freshness = Arc::new(Freshness::new(clock.clone()));
                let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
                let running = tokio::spawn(service.serve());
                let watched = vims.clone();
                let asked = tokio::task::spawn_blocking(move || {
                    let templates = || {
                        watched
                            .calls()
                            .iter()
                            .any(|call| call.command() == "templates show")
                    };
                    let mut moved_after = 0;
                    came(|| {
                        if templates() {
                            return true;
                        }
                        let Some(status) = status_of(&store, project(1)) else {
                            return false;
                        };
                        if status.pass > moved_after {
                            moved_after = status.pass;
                            clock.advance(Duration::from_secs(3600));
                        }
                        status.pass >= 3
                    });
                    templates()
                })
                .await
                .unwrap();
                running.abort();
                asked
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_finishing_vims_run_has_vims_asked_as_the_hosts_login_after_a_logins_edit() {
                assert!(asked_past_the_login("vims-login").await);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_finishing_vims_run_has_vims_asked_as_no_fleet_login() {
                assert!(!asked_past_the_login("edited").await);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_fleet_project_s_passes_go_on_past_a_host_run_this_build_cannot_read() {
            let (dir, store) = open_store();
            store
                .lock()
                .unwrap()
                .apply_settings(settings_with(&[(1, LOGIN)]))
                .unwrap();
            let mut body = serde_json::to_value(match host_run(Vec::new()) {
                FactoryBody::HostRun(host_run) => host_run,
                _ => unreachable!(),
            })
            .unwrap();
            body["generation"] = json!("from a newer build");
            let record = json!({
                "owner": me().to_string(),
                "version": 1,
                "kind": "host_run",
                "body": body,
            });
            rusqlite::Connection::open(dir.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        "host_run",
                        format!("{}/1", run()),
                        me().to_string(),
                        1,
                        record.to_string()
                    ],
                )
                .unwrap();
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let status = tokio::task::spawn_blocking(move || {
                let mut moved_after = 0;
                let mut last = None;
                came(|| {
                    let Some(status) = status_of(&store, project(1)) else {
                        return false;
                    };
                    if status.pass > moved_after {
                        moved_after = status.pass;
                        clock.advance(Duration::from_secs(3600));
                    }
                    let done = status.pass >= 4;
                    last = Some(status);
                    done
                });
                last
            })
            .await
            .unwrap();
            running.abort();
            let status = status.expect("a status");
            assert!(status.pass >= 4, "{status:?}");
            assert_eq!(status.idle, None, "{status:?}");
        }
    }

    mod relay {
        use foundry_proto::factory::{
            HostRun, HostRunBody, HostSession, Power, RunId, SessionTask, TurnMode, VimsRun,
            WorkspaceRole,
        };
        use foundry_proto::ids::SessionId;
        use foundry_proto::state::SessionState;
        use serde_json::json;

        use super::*;
        use crate::factory::vims::FakeVims;
        use crate::factory::vims::ids::{session_id, workspace_id};
        use crate::factory::vims::relay::Relay;

        fn relay_build(store: &Mutex<Store>) -> SessionId {
            let run = RunId::new("rawphp/softfac", 8, 1).unwrap();
            let entry = serde_json::from_value(json!({
                "role": WorkspaceRole::Build,
                "source": "golden:abc",
                "commit": "1111111111111111111111111111111111111111",
                "vims_id": "wsp_1",
                "model": "opus",
                "effort": "high",
            }))
            .unwrap();
            let session = session_id(&run, WorkspaceRole::Build);
            let mut store = store.lock().unwrap();
            let bodies = [
                FactoryBody::HostRun(HostRun {
                    run: run.clone(),
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: vec![entry],
                        excused: Vec::new(),
                        turn_mode: TurnMode::Relay,
                        placed_by: None,
                    }),
                }),
                FactoryBody::HostSession(HostSession {
                    session,
                    generation: 1,
                    owner: me(),
                    workspace: workspace_id(&run, WorkspaceRole::Build),
                    project: project(1),
                    task: SessionTask::Factory { run },
                    state: SessionState::Idle,
                    since: None,
                    offset: 0,
                    prompts: 1,
                    steps: Default::default(),
                    sent: Some(1),
                    acted: None,
                    keyboard: Default::default(),
                    open: None,
                    power: Power::Running,
                    pane: None,
                    stop_pending: false,
                    prompt_unconfirmed: false,
                    fresh_resume: false,
                    failure: None,
                    attempts: Default::default(),
                }),
            ];
            for body in bodies {
                let record = FactoryRecord {
                    owner: me(),
                    version: store.own_next_factory_version().unwrap(),
                    body,
                };
                store.apply_factory(&record, me()).unwrap();
            }
            session
        }

        async fn owned(with_relay: bool) -> bool {
            let (dir, store) = open_store();
            let mut settings = settings_with(&[(1, LOGIN)]);
            settings.project_factory.get_mut(&project(1)).unwrap().on = false;
            settings.project_host.insert(project(1), vims_host(LOGIN));
            store.lock().unwrap().apply_settings(settings).unwrap();
            let session = relay_build(&store);
            let host = fake_host();
            host.trackers
                .lock()
                .unwrap()
                .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
            let vims = Arc::new(FakeVims::new());
            *host.vims.lock().unwrap() = Some(vims.clone());
            let clock = Arc::new(FakeClock::new());
            let client = vims.clone();
            let relay = Arc::new(Relay::new(
                me(),
                store.clone(),
                dir.path().join("relay"),
                clock.clone(),
                Box::new(move || Some(client.clone() as Arc<dyn Vims>)),
                None,
                Arc::new(|text: &str| text.to_owned()),
            ));
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let mut service = Factory::new(store.clone(), me(), host, freshness, clock);
            if with_relay {
                service = service.with_relay(relay.clone());
            }
            let running = tokio::spawn(service.serve());
            let watched = vims.clone();
            let held = relay.clone();
            let owned = tokio::task::spawn_blocking(move || {
                assert!(came(|| !watched.calls().is_empty()), "the pass read Vims");
                if with_relay {
                    assert!(came(|| held.owns(session)), "the pass owned the session");
                } else {
                    std::thread::sleep(Duration::from_millis(500));
                }
                held.owns(session)
            })
            .await
            .unwrap();
            running.abort();
            owned
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_a_relay_owns_the_runs_relay_session() {
            assert!(owned(true).await);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_vims_pass_of_a_service_given_no_relay_owns_nothing() {
            assert!(!owned(false).await);
        }
    }

    /// Every pass dies outside `pass::run`: each is a failed pass, and the third in a row makes
    /// the status idle.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn passes_that_die_outside_the_pass_are_counted_and_the_third_makes_the_status_idle() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        host.worker_dies_always.store(true, Ordering::SeqCst);
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let said = idle_said(&store, &clock).await;
        running.abort();
        let said = said.expect("three passes that died leave it idle");
        assert!(said.contains("3 passes in a row failed"), "{said}");
    }

    /// The pass is parked in a slow `gh` when its project starts again (the token was
    /// replaced). The new pass does not begin until the old one has returned, so two passes
    /// never act on the project at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_started_again_runs_no_pass_while_its_old_pass_is_still_going() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, "slow-bot")]))
            .unwrap();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let slow2 = slow.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the old pass parks in gh", || {
                slow2.entered.load(Ordering::SeqCst)
            })
        })
        .await
        .unwrap();
        host.marks.lock().unwrap().insert("slow-bot".into(), 2);
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project starts again", || {
                host2.made.lock().unwrap().len() == 2
            })
        })
        .await
        .unwrap();
        for _ in 0..3 {
            clock.advance(Duration::from_secs(60));
            a_while().await;
        }
        let while_parked = host.passes("slow-bot");
        let_go(&gate);
        let host2 = host.clone();
        let next = tokio::task::spawn_blocking(move || {
            came(|| {
                clock.advance(Duration::from_secs(60));
                host2.passes("slow-bot") >= 2
            })
        })
        .await
        .unwrap();
        running.abort();
        assert_eq!(
            while_parked, 1,
            "no new pass begins while the old one is in gh"
        );
        assert!(next, "the new pass runs once the old one returned");
    }

    /// Whether the caller runs on a thread that may block: a blocking thread of the runtime does,
    /// an async worker thread panics when asked to wait on a future.
    fn may_block() -> bool {
        let handle = tokio::runtime::Handle::current();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle.block_on(async {}))).is_ok()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_seed_and_the_secret_reads_of_a_scan_do_not_run_on_the_async_task() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        host.probing.store(true, Ordering::SeqCst);
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the lease", || host2.made.lock().unwrap().len() == 1)
        })
        .await
        .unwrap();
        // A second scan reads the token mark of the running project.
        clock.advance(SCAN);
        a_while().await;
        running.abort();
        assert_eq!(
            host.async_calls.load(Ordering::SeqCst),
            0,
            "token_mark and lease run on a blocking thread"
        );
        assert!(
            host.blocking_hides.load(Ordering::SeqCst) >= 1,
            "the seed runs on a blocking thread"
        );
        assert_eq!(host.async_hidings.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_idle_text_of_projects_that_share_a_repo_is_hidden_on_a_blocking_thread() {
        let (_dir, store) = open_store();
        let mut settings = two_projects_on_one_repo_and_a_third();
        settings.projects.truncate(2);
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.probing.store(true, Ordering::SeqCst);
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("both statuses", || {
                status_of(&store2, project(1)).is_some() && status_of(&store2, project(2)).is_some()
            })
        })
        .await
        .unwrap();
        // The next scans hide the texts again before they check the store.
        for _ in 0..2 {
            clock.advance(SCAN);
            a_while().await;
        }
        running.abort();
        assert_eq!(
            host.async_hidings.load(Ordering::SeqCst),
            0,
            "the hider reads the secret store, so it runs on a blocking thread"
        );
    }

    /// Turns on a second project naming project 1's repo, as `seq`.
    fn share_repo(store: &Arc<Mutex<Store>>, seq: u64, shared: bool, logins: [&str; 2]) {
        let mut settings = settings_with(&[(1, logins[0]), (2, logins[1])]);
        settings.seq = seq;
        if shared {
            settings.projects[1].repo = settings.projects[0].repo.clone();
        }
        store.lock().unwrap().apply_settings(settings).unwrap();
    }

    fn says_shared(status: &Option<FactoryStatus>) -> bool {
        status
            .as_ref()
            .and_then(|s| s.idle.as_deref())
            .is_some_and(|idle| idle.contains("also named"))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_that_was_shared_and_is_watched_again_resumes_its_pass_count() {
        let (_dir, store) = open_store();
        share_repo(&store, 1, false, [LOGIN, "b-bot"]);
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let store2 = store.clone();
        let reached = tokio::task::spawn_blocking(move || {
            wait_for("a pass", || {
                status_of(&store2, project(1)).is_some_and(|s| s.pass >= 1)
            });
            status_of(&store2, project(1)).unwrap().pass
        })
        .await
        .unwrap();
        share_repo(&store, 2, true, [LOGIN, "b-bot"]);
        clock.advance(SCAN);
        let store2 = store.clone();
        let shared = tokio::task::spawn_blocking(move || {
            wait_for("the shared status", || {
                says_shared(&status_of(&store2, project(1)))
            });
            status_of(&store2, project(1)).unwrap()
        })
        .await
        .unwrap();
        share_repo(&store, 3, false, [LOGIN, "b-bot"]);
        clock.advance(SCAN);
        let store2 = store.clone();
        let resumed = tokio::task::spawn_blocking(move || {
            came(|| {
                status_of(&store2, project(1))
                    .is_some_and(|s| !says_shared(&Some(s.clone())) && s.pass > reached)
            })
        })
        .await
        .unwrap();
        running.abort();
        assert!(
            shared.pass >= reached,
            "the shared status keeps the count: {} < {reached}",
            shared.pass
        );
        assert!(resumed, "the count goes on above {reached}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_in_flight_when_its_project_becomes_shared_does_not_leave_its_own_status() {
        let (_dir, store) = open_store();
        share_repo(&store, 1, false, ["slow-bot", "b-bot"]);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let slow = Arc::new(Slow {
            inner: Hub::new(),
            gate: gate.clone(),
            entered: AtomicBool::new(false),
        });
        let host = fake_host();
        host.trackers.lock().unwrap().insert(
            "slow-bot".into(),
            Arc::new(Hiding::new(slow.clone(), shown())),
        );
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host, freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let slow2 = slow.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the pass in flight", || {
                slow2.entered.load(Ordering::SeqCst)
            })
        })
        .await
        .unwrap();
        share_repo(&store, 2, true, ["slow-bot", "b-bot"]);
        clock.advance(SCAN);
        let store2 = store.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the shared status", || {
                says_shared(&status_of(&store2, project(1)))
            })
        })
        .await
        .unwrap();
        let_go(&gate);
        let store2 = store.clone();
        let overwritten = tokio::task::spawn_blocking(move || {
            came(|| !says_shared(&status_of(&store2, project(1))))
        })
        .await
        .unwrap();
        let in_flight = status_of(&store, project(1)).map_or(0, |s| s.pass);
        clock.advance(SCAN);
        let store2 = store.clone();
        let again = tokio::task::spawn_blocking(move || {
            came(|| says_shared(&status_of(&store2, project(1))))
        })
        .await
        .unwrap();
        let last = status_of(&store, project(1));
        running.abort();
        assert!(overwritten, "the pass in flight writes its own status");
        assert!(
            again,
            "the next scan writes the shared status again: {last:?}"
        );
        let last = last.unwrap();
        assert!(!last.holds, "{last:?}");
        assert!(last.pass >= in_flight, "{} < {in_flight}", last.pass);
    }

    // ----- the leases handle the factory routes read -----

    use super::testing::Fixed;

    fn leased(state: Option<LeaseState>, guard: Arc<dyn Guard>) -> Leased {
        let lease: Arc<dyn Leasing> = Arc::new(Fixed {
            state: state.clone().unwrap_or(LeaseState::NoToken),
            guard,
        });
        Leased {
            repo: "rawphp/softfac".into(),
            lease,
            state: Arc::new(Mutex::new(state)),
            issues: pass::IssuesRead::default(),
        }
    }

    #[test]
    fn a_lease_holds_for_a_stop_only_when_its_newest_tick_held_and_its_guard_passes() {
        let held = Some(LeaseState::Held { generation: 4 });
        let (guard, generation) = leased(held.clone(), Arc::new(AlwaysHeld(4)))
            .holding()
            .expect("a tick that held and a guard that passes");
        assert_eq!(generation, 4);
        assert_eq!(guard.check().unwrap(), 4);
        // The guard's generation is the one acted at.
        let (_, generation) = leased(held.clone(), Arc::new(AlwaysHeld(5)))
            .holding()
            .unwrap();
        assert_eq!(generation, 5);
        let other = MachineId(uuid::Uuid::from_u128(0x2));
        for state in [
            None,
            Some(LeaseState::NoToken),
            Some(LeaseState::HeldBy {
                machine: other,
                generation: 4,
            }),
            Some(LeaseState::Unknown {
                reason: "the lease ref could not be read",
            }),
        ] {
            assert!(
                leased(state.clone(), Arc::new(AlwaysHeld(4)))
                    .holding()
                    .is_none(),
                "{state:?}"
            );
        }
        assert!(
            leased(held, Arc::new(crate::factory::worker::Lost))
                .holding()
                .is_none(),
            "a guard that fails holds nothing"
        );
    }

    #[test]
    fn the_handle_finds_a_lease_by_its_project_or_its_repo_and_clears_only_its_own() {
        let leases = Leases::default();
        let first = leased(None, Arc::new(AlwaysHeld(1)));
        leases.put(project(1), first.clone());
        assert!(leases.of(project(1)).is_some());
        assert!(leases.of(project(2)).is_none());
        let (found, _) = leases.of_repo("rawphp/softfac").unwrap();
        assert_eq!(found, project(1));
        assert!(leases.of_repo("rawphp/other").is_none());
        // A run id folds its repo as GitHub does; the URL a project names need not.
        let capitals = Leased {
            repo: "RawPHP/Capitals".into(),
            ..leased(None, Arc::new(AlwaysHeld(1)))
        };
        leases.put(project(3), capitals.clone());
        assert_eq!(leases.of_repo("rawphp/capitals").unwrap().0, project(3));
        leases.clear(project(3), &capitals.lease);
        // A lease made again for the project replaces the first, and the first's clear leaves
        // the new one in place.
        let second = leased(None, Arc::new(AlwaysHeld(2)));
        leases.put(project(1), second.clone());
        leases.clear(project(1), &first.lease);
        let kept = leases.of(project(1)).expect("the new lease is kept");
        assert!(Arc::ptr_eq(&kept.lease, &second.lease));
        leases.clear(project(1), &second.lease);
        assert!(leases.of(project(1)).is_none());
        assert!(leases.projects().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_handle_shows_how_long_each_listed_machine_has_been_offline() {
        let (_dir, store) = open_store();
        let gone = MachineId(uuid::Uuid::from_u128(0x90e));
        let settings = SharedSettings {
            machines: listed(&[me(), gone]).machines,
            ..settings_with(&[(1, LOGIN)])
        };
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let leases = Arc::new(Leases::default());
        let service = Factory::new(store, me(), host.clone(), freshness, clock.clone())
            .with_leases(leases.clone());
        let running = tokio::spawn(service.serve());
        let shows = |what: &'static str, spans: BTreeMap<MachineId, Duration>| {
            let leases = leases.clone();
            async move {
                tokio::task::spawn_blocking(move || {
                    wait_for(what, || leases.unreachable() == spans);
                })
                .await
                .unwrap();
            }
        };
        shows(
            "the first look counts from itself",
            BTreeMap::from([(gone, Duration::ZERO)]),
        )
        .await;
        let span = gate::MACHINE_GONE_AFTER;
        clock.advance(span);
        shows("the span grows", BTreeMap::from([(gone, span)])).await;
        host.peers.lock().unwrap().insert(gone);
        clock.advance(span);
        shows("a machine back online leaves the handle", BTreeMap::new()).await;
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_handle_holds_each_project_the_service_runs_and_lets_go_as_each_stops() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN), (2, "other-bot")]))
            .unwrap();
        let host = fake_host();
        for login in [LOGIN, "other-bot"] {
            host.trackers
                .lock()
                .unwrap()
                .insert(login.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        }
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let leases = Arc::new(Leases::default());
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
            .with_leases(leases.clone());
        let running = tokio::spawn(service.serve());
        let leases2 = leases.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("both projects' leases hold in the handle", || {
                [project(1), project(2)].iter().all(|project| {
                    leases2
                        .of(*project)
                        .and_then(|leased| leased.holding())
                        .is_some_and(|(_, generation)| generation == 1)
                })
            })
        })
        .await
        .unwrap();
        let (found, leased) = leases.of_repo("rawphp/softfac").unwrap();
        assert_eq!(found, project(1));
        let made = host.leases.lock().unwrap()[&project(1)].clone();
        let made: Arc<dyn Leasing> = made;
        assert!(
            Arc::ptr_eq(&leased.lease, &made),
            "the lease the service ticks"
        );

        let mut off = settings_with(&[(1, LOGIN), (2, "other-bot")]);
        off.seq = 2;
        off.project_factory.get_mut(&project(2)).unwrap().on = false;
        store.lock().unwrap().apply_settings(off).unwrap();
        clock.advance(SCAN);
        let leases2 = leases.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the turned-off project leaves the handle", || {
                leases2.of(project(2)).is_none()
            })
        })
        .await
        .unwrap();
        assert!(leases.of(project(1)).is_some(), "the other project stays");

        host.acting.store(false, Ordering::SeqCst);
        clock.advance(SCAN);
        let leases2 = leases.clone();
        tokio::task::spawn_blocking(move || {
            wait_for(
                "a machine that stops acting holds no lease in the handle",
                || leases2.projects().is_empty(),
            )
        })
        .await
        .unwrap();
        running.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_service_that_ends_leaves_no_lease_in_the_handle() {
        let (_dir, store) = open_store();
        store
            .lock()
            .unwrap()
            .apply_settings(settings_with(&[(1, LOGIN)]))
            .unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert(LOGIN.into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let leases = Arc::new(Leases::default());
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone())
            .with_leases(leases.clone());
        let running = tokio::spawn(service.serve());
        let leases2 = leases.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project's lease is in the handle", || {
                leases2.of(project(1)).is_some()
            })
        })
        .await
        .unwrap();
        running.abort();
        let _ = running.await;
        assert!(
            leases.projects().is_empty(),
            "a dropped Running clears its lease"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_project_acts_as_the_first_login_with_a_token_and_restarts_when_an_earlier_one_gains_one()
     {
        let (_dir, store) = open_store();
        let mut settings = settings_with(&[(1, "a")]);
        settings
            .project_factory
            .get_mut(&project(1))
            .unwrap()
            .logins = vec!["a".into(), "b".into()];
        store.lock().unwrap().apply_settings(settings).unwrap();
        let host = fake_host();
        host.trackers
            .lock()
            .unwrap()
            .insert("b".into(), Arc::new(Hiding::new(Hub::new(), shown())));
        let clock = Arc::new(FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let service = Factory::new(store.clone(), me(), host.clone(), freshness, clock.clone());
        let running = tokio::spawn(service.serve());
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project runs as b", || {
                *host2.made_as.lock().unwrap() == ["b"]
            });
        })
        .await
        .unwrap();
        assert_eq!(
            host.made.lock().unwrap()[0].1.state,
            LeaseState::Held { generation: 1 }
        );
        // The first login gains a token: the project is restarted and acts as it.
        host.trackers
            .lock()
            .unwrap()
            .insert("a".into(), Arc::new(Hiding::new(Hub::new(), shown())));
        clock.advance(SCAN);
        let host2 = host.clone();
        tokio::task::spawn_blocking(move || {
            wait_for("the project runs as a", || {
                *host2.made_as.lock().unwrap() == ["b", "a"]
            });
        })
        .await
        .unwrap();
        assert!(
            host.made.lock().unwrap()[0]
                .1
                .released
                .load(Ordering::SeqCst)
        );
        running.abort();
    }

    /// The credential a project's calls use, over a scripted GitHub and a fake `gh`.
    mod credentials {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64};

        use super::*;
        use crate::factory::github::{Budget, Spent};
        use crate::factory::ledger::format_ts;
        use crate::github_http::{Http, Method, Reply, Request};
        use crate::secrets::MemorySecrets;
        use crate::test_log::Logged;

        const OWNER: &str = "original-solutions";
        const REPO: &str = "original-solutions/foundry";
        const NOW: u64 = 1_795_688_592_000;
        const HOUR: u64 = 3_600_000;
        const LOGIN_TOKEN: &str = "ghp_loginToken1234567890";

        /// GitHub, with the App installed on `original-solutions`.
        struct Github {
            wall: Arc<AtomicU64>,
            /// Whether the installation is on all repos, else on `original-solutions/other` only.
            all: bool,
            /// What a mint answers: 201 for a token.
            mint: AtomicU16,
            minted: AtomicU64,
            /// The mint requests made, whatever they were answered.
            mints: AtomicU64,
            /// What the installation's repository listing answers: 200 for the listing.
            listing: AtomicU16,
            /// The body a listing that is not 200 answers with.
            listing_body: Mutex<String>,
            /// Whether the listing names the project's repo, else only `original-solutions/other`.
            includes: AtomicBool,
            /// The listing requests made.
            listed: AtomicU64,
        }

        impl Http for Github {
            fn send(&self, request: &Request) -> Result<Reply, String> {
                let method = match request.method {
                    Method::Get => "GET",
                    Method::Post => "POST",
                };
                let reply = |status: u16, body: String| Ok(Reply { status, body });
                match format!("{method} {}", request.path).as_str() {
                    "GET /app" => reply(
                        200,
                        r#"{"id":5972789,"slug":"original-solutions-foundry"}"#.into(),
                    ),
                    "GET /app/installations?per_page=100&page=1" => reply(
                        200,
                        format!(
                            r#"[{{"id":11,"account":{{"login":"{OWNER}"}},"repository_selection":"{}"}}]"#,
                            if self.all { "all" } else { "selected" }
                        ),
                    ),
                    "POST /app/installations/11/access_tokens" => {
                        self.mints.fetch_add(1, Ordering::SeqCst);
                        let status = self.mint.load(Ordering::SeqCst);
                        if status != 201 {
                            return reply(status, "{}".into());
                        }
                        let n = self.minted.fetch_add(1, Ordering::SeqCst) + 1;
                        let expires = format_ts(self.wall.load(Ordering::SeqCst) + HOUR);
                        reply(
                            201,
                            format!(r#"{{"token":"ghs_{n}","expires_at":"{expires}"}}"#),
                        )
                    }
                    "GET /installation/repositories?per_page=100&page=1" => {
                        self.listed.fetch_add(1, Ordering::SeqCst);
                        let status = self.listing.load(Ordering::SeqCst);
                        if status != 200 {
                            return reply(status, self.listing_body.lock().unwrap().clone());
                        }
                        let name = if self.includes.load(Ordering::SeqCst) {
                            REPO
                        } else {
                            "original-solutions/other"
                        };
                        reply(
                            200,
                            format!(
                                r#"{{"total_count":1,"repositories":[{{"full_name":"{name}"}}]}}"#
                            ),
                        )
                    }
                    other => panic!("unexpected call {other}"),
                }
            }

            fn api(&self) -> &str {
                "fake"
            }
        }

        struct Rig {
            dir: tempfile::TempDir,
            secrets: Arc<MemorySecrets>,
            github: Arc<Github>,
            wall: Arc<AtomicU64>,
            /// The factory clock the trackers read.
            clock: Arc<FakeClock>,
            trackers: Trackers,
        }

        impl Rig {
            /// Trackers with the App held for the owner when `app`, whose installation is on all
            /// repos when `all`, and the login `rawphp` holding a token.
            fn new(app: bool, all: bool) -> Rig {
                let dir = tempfile::tempdir().unwrap();
                let secrets = Arc::new(MemorySecrets::default());
                secrets.set("github:rawphp", LOGIN_TOKEN).unwrap();
                if app {
                    secrets
                        .set(
                            &format!("github-app:{OWNER}"),
                            &format!("5972789\n{}", crate::secrets::test_app_pem()),
                        )
                        .unwrap();
                }
                let wall = Arc::new(AtomicU64::new(NOW));
                let github = Arc::new(Github {
                    wall: wall.clone(),
                    all,
                    mint: AtomicU16::new(201),
                    minted: AtomicU64::new(0),
                    mints: AtomicU64::new(0),
                    listing: AtomicU16::new(200),
                    listing_body: Mutex::new("{}".into()),
                    includes: AtomicBool::new(false),
                    listed: AtomicU64::new(0),
                });
                let clock_of = wall.clone();
                let minter = Arc::new(github::app::AppTokens::new(
                    secrets.clone(),
                    github.clone(),
                    Arc::new(move || clock_of.load(Ordering::SeqCst)),
                ));
                let program = dir.path().join("gh");
                std::fs::write(
                    &program,
                    "#!/bin/sh\necho \"$GH_TOKEN\" >> \"$(dirname \"$0\")/tokens.log\"\necho '{}'\n",
                )
                .unwrap();
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
                let held: Arc<dyn Secrets> = secrets.clone();
                let clock = Arc::new(FakeClock::new());
                let wall_of = wall.clone();
                let trackers = Trackers::with_app_tokens(held, clock.clone(), minter)
                    .with_wall(Arc::new(move || wall_of.load(Ordering::SeqCst)))
                    .with_program(program);
                Rig {
                    dir,
                    secrets,
                    github,
                    wall,
                    clock,
                    trackers,
                }
            }

            /// The tokens the fake `gh` has run with, in order.
            fn ran_with(&self) -> Vec<String> {
                std::fs::read_to_string(self.dir.path().join("tokens.log"))
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect()
            }

            /// One call of a pass over `repo` with `logins`.
            fn call(&self, repo: &str, logins: &[&str]) -> Result<String, TrackerError> {
                let logins: Vec<String> = logins.iter().map(|l| (*l).to_owned()).collect();
                let (gh, _) = self.trackers.tracker(repo, &logins).expect("a credential");
                gh.gh(&["api".into(), format!("repos/{repo}")])
            }
        }

        fn names(logins: &[&str]) -> Vec<String> {
            logins.iter().map(|l| (*l).to_owned()).collect()
        }

        fn counted(rig: &Rig, label: &str) -> usize {
            rig.trackers
                .budget(label)
                .lock()
                .unwrap()
                .counts
                .values()
                .map(|n| usize::try_from(*n).unwrap())
                .sum()
        }

        mod project_connection {
            use super::*;

            fn posted_as(rig: &Rig, logins: &[&str]) -> String {
                let posting = rig.trackers.director_posting(REPO, &names(logins));
                posting.could_post().unwrap();
                let poster = posting.poster().unwrap();
                poster.post_comment(REPO, 6, "x").unwrap();
                poster.login().to_owned()
            }

            #[test]
            fn an_app_that_reaches_the_repo_posts_the_directors_text_as_its_bot() {
                let rig = Rig::new(true, true);
                rig.secrets
                    .set("github:foundry-director", "ghp_directorTokenValue01234567")
                    .unwrap();
                for logins in [&["rawphp"][..], &["tomkaczocha"], &[]] {
                    assert_eq!(posted_as(&rig, logins), "original-solutions-foundry[bot]");
                }
                assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1", "ghs_1"]);
                assert_eq!(counted(&rig, "app:original-solutions"), 3);
                assert_eq!(counted(&rig, "rawphp"), 0);
            }

            #[test]
            fn an_app_that_does_not_reach_the_repo_leaves_the_projects_login() {
                let rig = Rig::new(true, false);
                assert_eq!(posted_as(&rig, &["rawphp"]), "rawphp");
                assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
                assert_eq!(counted(&rig, "rawphp"), 1);
            }

            #[test]
            fn an_app_that_cannot_mint_now_leaves_the_login_and_with_none_waits() {
                let rig = Rig::new(true, true);
                rig.github.mint.store(500, Ordering::SeqCst);
                assert_eq!(posted_as(&rig, &["rawphp"]), "rawphp");
                let posting = rig
                    .trackers
                    .director_posting(REPO, &names(&["tomkaczocha"]));
                let Err(github::NoPoster::Later(error)) = posting.could_post() else {
                    panic!("an App that may mint again is no reason to give up");
                };
                assert!(error.to_string().contains("original-solutions"), "{error}");
                assert!(matches!(posting.poster(), Err(github::NoPoster::Later(_))));
            }

            #[test]
            fn an_app_that_does_not_reach_the_repo_beside_no_login_token_never_posts() {
                let rig = Rig::new(true, false);
                let posting = rig
                    .trackers
                    .director_posting(REPO, &names(&["tomkaczocha"]));
                assert!(matches!(
                    posting.could_post(),
                    Err(github::NoPoster::Never(_))
                ));
            }
        }

        #[test]
        fn an_app_that_reaches_the_repo_is_the_credential_and_counts_in_its_own_budget() {
            let rig = Rig::new(true, true);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), ["ghs_1"]);
            assert_eq!(counted(&rig, "app:original-solutions"), 1);
            assert_eq!(counted(&rig, "rawphp"), 0);
            let credential = rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
            assert_eq!(credential.label(), "app:original-solutions");
            let (_, acting) = rig.trackers.tracker(REPO, &names(&["rawphp"])).unwrap();
            assert_eq!(acting.to_string(), "app original-solutions-foundry");
            let shown = format!("{credential:?}");
            assert!(!shown.contains("ghs_"), "{shown}");
            assert!(!shown.contains(LOGIN_TOKEN), "{shown}");
        }

        /// The coordinator need not hold a token for any of the project's logins where the App
        /// reaches the repo: the pass and the lease run as the App, and the run's session reads
        /// the acting login's token on the machine it is placed on, which placing picks among
        /// the machines that hold that login.
        #[test]
        fn an_app_that_reaches_the_repo_serves_a_project_none_of_whose_logins_holds_a_token_here() {
            let rig = Rig::new(true, true);
            let logins = names(&["tomkaczocha"]);
            assert_eq!(
                first_login_with_token(&*rig.secrets, &logins).unwrap(),
                None
            );
            rig.call(REPO, &["tomkaczocha"]).unwrap();
            assert_eq!(rig.ran_with(), ["ghs_1"]);
            assert_eq!(counted(&rig, "app:original-solutions"), 1);
            let (label, token) = rig.trackers.git_token(REPO, &logins).unwrap();
            assert_eq!(label, "app:original-solutions");
            assert_eq!(token, "ghs_1");
        }

        #[test]
        fn an_app_whose_installation_does_not_list_the_repo_leaves_the_first_login() {
            let rig = Rig::new(true, false);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
            assert_eq!(counted(&rig, "rawphp"), 1);
            assert_eq!(counted(&rig, "app:original-solutions"), 0);
        }

        #[test]
        fn with_no_app_the_first_login_holding_a_token_is_the_credential() {
            let rig = Rig::new(false, true);
            rig.call(REPO, &["nobody", "rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
            assert_eq!(counted(&rig, "rawphp"), 1);
            let (_, acting) = rig
                .trackers
                .tracker(REPO, &names(&["nobody", "rawphp"]))
                .unwrap();
            assert_eq!(acting.to_string(), "login rawphp");
            assert!(rig.trackers.credential(REPO, &names(&["nobody"])).is_none());
            assert!(rig.trackers.tracker(REPO, &[]).is_none());
        }

        #[test]
        fn a_failed_mint_uses_the_logins_and_is_logged_once_until_a_mint_succeeds_again() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let rig = Rig::new(true, true);
            rig.github.mint.store(401, Ordering::SeqCst);
            for _ in 0..3 {
                rig.call(REPO, &["rawphp"]).unwrap();
                rig.clock.advance(MINT_BACKOFF);
            }
            assert_eq!(count(&rig.github.mints), 3);
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 3]);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains(OWNER), "{warnings:?}");
            assert!(!logged.text().contains(LOGIN_TOKEN), "{}", logged.text());
            // A mint that succeeds, then a failure later: logged again.
            rig.github.mint.store(201, Ordering::SeqCst);
            rig.clock.advance(MINT_BACKOFF);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with().last().unwrap(), "ghs_1");
            rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
            rig.github.mint.store(401, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(logged.warnings().len(), 2, "{}", logged.text());
        }

        #[test]
        fn an_owner_with_no_app_is_not_a_failed_mint_and_logs_nothing() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let rig = Rig::new(false, true);
            for _ in 0..2 {
                rig.call(REPO, &["rawphp"]).unwrap();
            }
            assert!(logged.warnings().is_empty(), "{}", logged.text());
        }

        #[test]
        fn a_spent_app_budget_makes_no_call_as_a_login_that_holds_a_token() {
            let rig = Rig::new(true, true);
            rig.trackers
                .budget("app:original-solutions")
                .lock()
                .unwrap()
                .spent_until
                .insert(
                    Budget::Rest,
                    Spent {
                        until: Duration::from_secs(3600),
                        until_text: "2026-11-26T11:23:12Z".into(),
                        read_at: None,
                    },
                );
            for _ in 0..2 {
                match rig.call(REPO, &["rawphp"]) {
                    Err(TrackerError::Paused { login, .. }) => {
                        assert_eq!(login, "app:original-solutions");
                    }
                    other => panic!("expected the App's pause, got {other:?}"),
                }
            }
            assert!(rig.ran_with().is_empty(), "{:?}", rig.ran_with());
            assert_eq!(counted(&rig, "rawphp"), 0);
        }

        #[test]
        fn two_projects_of_one_owner_share_one_app_budget_and_a_logins_is_apart() {
            let rig = Rig::new(true, true);
            let logins = names(&["rawphp"]);
            let one = rig
                .trackers
                .tracker("original-solutions/one", &logins)
                .unwrap()
                .0;
            let two = rig
                .trackers
                .tracker("original-solutions/two", &logins)
                .unwrap()
                .0;
            assert!(Arc::ptr_eq(one.budget(), two.budget()));
            assert!(Arc::ptr_eq(
                one.budget(),
                &rig.trackers.budget("app:original-solutions")
            ));
            assert!(!Arc::ptr_eq(one.budget(), &rig.trackers.budget("rawphp")));
            one.gh(&["api".into(), "repos/original-solutions/one".into()])
                .unwrap();
            two.gh(&["api".into(), "repos/original-solutions/two".into()])
                .unwrap();
            assert_eq!(counted(&rig, "app:original-solutions"), 2);
            assert_eq!(counted(&rig, "rawphp"), 0);
        }

        fn count(counter: &AtomicU64) -> u64 {
            counter.load(Ordering::SeqCst)
        }

        /// A pause of the App's REST budget that lasts well past the test.
        fn pause_the_app(rig: &Rig) {
            rig.trackers
                .budget("app:original-solutions")
                .lock()
                .unwrap()
                .spent_until
                .insert(
                    Budget::Rest,
                    Spent {
                        until: Duration::from_secs(3 * 3600),
                        until_text: "2026-11-26T11:23:12Z".into(),
                        read_at: None,
                    },
                );
        }

        #[test]
        fn the_first_login_with_a_token_is_found_once_for_every_reader() {
            let secrets = MemorySecrets::default();
            secrets.set("github:blank", "  ").unwrap();
            secrets.set("github:rawphp", "ghp_a").unwrap();
            secrets.set("github:other", "ghp_b").unwrap();
            let found = |logins: &[&str]| first_login_with_token(&secrets, &names(logins)).unwrap();
            assert_eq!(
                found(&["nobody", "blank", "rawphp", "other"]).as_deref(),
                Some("rawphp")
            );
            assert_eq!(found(&["nobody", "blank"]), None);
            assert_eq!(found(&[]), None);
        }

        /// A refused listing (`status`) after the kept answer expired, for a repo the
        /// installation `reaches` when first asked. Returns the rig after one more pass.
        fn refused_listing_after_a_kept_answer(reaches: bool, status: u16) -> Rig {
            let rig = Rig::new(true, false);
            rig.github.includes.store(reaches, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.listed), 1);
            listing_answers(&rig, status, RATE_LIMITED);
            rig.clock.advance(REACH_KEPT);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.listed), 2);
            rig
        }

        fn no_pause_was_recorded(rig: &Rig) {
            let budget = rig.trackers.budget("app:original-solutions");
            assert!(budget.lock().unwrap().spent_until.is_empty());
        }

        #[test]
        fn a_refused_listing_for_a_repo_last_known_not_reached_leaves_the_login() {
            for status in [403, 429] {
                let rig = refused_listing_after_a_kept_answer(false, status);
                assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 2], "{status}");
                assert_eq!(counted(&rig, "app:original-solutions"), 0);
                no_pause_was_recorded(&rig);
            }
        }

        #[test]
        fn a_listing_refused_with_403_for_a_repo_last_known_reached_keeps_the_app() {
            let rig = refused_listing_after_a_kept_answer(true, 403);
            assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
            assert_eq!(counted(&rig, "rawphp"), 0);
            no_pause_was_recorded(&rig);
        }

        #[test]
        fn a_listing_refused_with_429_for_a_repo_last_known_reached_keeps_the_app() {
            let rig = refused_listing_after_a_kept_answer(true, 429);
            assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
            assert_eq!(counted(&rig, "rawphp"), 0);
            no_pause_was_recorded(&rig);
        }

        const RATE_LIMITED: &str =
            r#"{"message":"API rate limit exceeded for installation ID 11."}"#;
        const SUSPENDED: &str = r#"{"message":"This installation has been suspended"}"#;

        fn listing_answers(rig: &Rig, status: u16, body: &str) {
            rig.github.listing.store(status, Ordering::SeqCst);
            *rig.github.listing_body.lock().unwrap() = body.into();
        }

        #[test]
        fn a_rate_limited_listing_for_a_repo_never_known_is_the_app_and_no_call_as_a_login() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let rig = Rig::new(true, false);
            listing_answers(&rig, 429, "{}");
            for _ in 0..3 {
                rig.call(REPO, &["rawphp"]).unwrap();
                rig.clock.advance(MINT_BACKOFF);
            }
            assert_eq!(rig.ran_with(), ["ghs_1"; 3]);
            assert_eq!(counted(&rig, "rawphp"), 0);
            assert_eq!(count(&rig.github.listed), 1);
            let warnings = logged.warnings();
            assert!(warnings.is_empty(), "{warnings:?}");
            no_pause_was_recorded(&rig);
        }

        #[test]
        fn a_listing_refused_otherwise_for_a_repo_never_known_is_a_failed_mint() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let rig = Rig::new(true, false);
            listing_answers(&rig, 403, SUSPENDED);
            for _ in 0..3 {
                rig.call(REPO, &["rawphp"]).unwrap();
                rig.clock.advance(MINT_BACKOFF);
            }
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 3]);
            assert_eq!(count(&rig.github.listed), 3);
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(warnings[0].contains(OWNER), "{warnings:?}");
            no_pause_was_recorded(&rig);
        }

        #[test]
        fn a_suspended_installation_after_a_kept_answer_goes_to_the_logins() {
            let rig = Rig::new(true, false);
            rig.github.includes.store(true, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            listing_answers(&rig, 403, SUSPENDED);
            rig.clock.advance(REACH_KEPT);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), ["ghs_1", LOGIN_TOKEN]);
            assert_eq!(counted(&rig, "rawphp"), 1);
        }

        #[test]
        fn a_rate_limited_listing_for_one_repo_does_not_back_the_owner_off_for_another() {
            let rig = Rig::new(true, false);
            let a = "original-solutions/a";
            let b = "original-solutions/b";
            // The kept answer for A is fresh and true.
            rig.trackers
                .reached
                .lock()
                .unwrap()
                .insert(a.into(), (true, rig.clock.now()));
            listing_answers(&rig, 429, "{}");
            rig.call(b, &["rawphp"]).unwrap();
            rig.call(a, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
            assert_eq!(counted(&rig, "rawphp"), 0);
        }

        #[test]
        fn a_rate_limited_listing_is_tried_again_only_after_the_kept_time() {
            let rig = Rig::new(true, false);
            rig.github.includes.store(true, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.listed), 1);
            listing_answers(&rig, 403, RATE_LIMITED);
            for round in 2..=4 {
                rig.clock.advance(REACH_KEPT);
                for _ in 0..3 {
                    rig.call(REPO, &["rawphp"]).unwrap();
                    rig.clock.advance(Duration::from_secs(10));
                }
                assert_eq!(count(&rig.github.listed), round);
            }
            assert_eq!(counted(&rig, "rawphp"), 0);
            // While the App is paused no listing is made at all, whatever the age.
            pause_the_app(&rig);
            for _ in 0..3 {
                rig.clock.advance(REACH_KEPT);
                assert!(matches!(
                    rig.call(REPO, &["rawphp"]),
                    Err(TrackerError::Paused { .. })
                ));
                rig.trackers
                    .credential("original-solutions/other", &names(&["rawphp"]))
                    .unwrap();
            }
            assert_eq!(count(&rig.github.listed), 4);
        }

        /// A repo the installation was last seen not to reach stays on its logins while the
        /// App's budget is paused, with no listing: the App's limit is not that repo's.
        #[test]
        fn a_paused_app_leaves_a_repo_it_was_seen_not_to_reach_on_its_login() {
            let rig = Rig::new(true, false);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
            assert_eq!(count(&rig.github.listed), 1);
            pause_the_app(&rig);
            rig.clock.advance(REACH_KEPT);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 2]);
            assert_eq!(count(&rig.github.listed), 1);
            assert_eq!(counted(&rig, "app:original-solutions"), 0);
        }

        #[test]
        fn a_paused_app_with_a_rate_limited_listing_keeps_every_repo_of_the_owner_on_it() {
            let logged = Logged::default();
            let _capture = logged.capture();
            let rig = Rig::new(true, false);
            rig.github.includes.store(true, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            pause_the_app(&rig);
            listing_answers(&rig, 403, RATE_LIMITED);
            rig.clock.advance(REACH_KEPT);
            let other = rig
                .trackers
                .credential("original-solutions/other", &names(&["rawphp"]))
                .unwrap();
            assert_eq!(other.label(), "app:original-solutions");
            assert!(matches!(
                rig.call(REPO, &["rawphp"]),
                Err(TrackerError::Paused { ref login, .. }) if login == "app:original-solutions"
            ));
            assert_eq!(counted(&rig, "rawphp"), 0);
            let (label, _) = rig.trackers.git_token(REPO, &names(&["rawphp"])).unwrap();
            assert_ne!(label, "rawphp");
            let warnings = logged.warnings();
            assert!(
                warnings
                    .iter()
                    .all(|w| !w.contains("no token could be minted")),
                "{warnings:?}"
            );
        }

        #[test]
        fn the_first_login_with_a_token_is_the_stores_error_when_the_store_cannot_be_read() {
            struct Unreadable;
            impl Secrets for Unreadable {
                fn get(&self, _: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
                    Err(crate::secrets::SecretsError::Unreadable {
                        path: PathBuf::from("secrets.json"),
                    })
                }
                fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
                    unreachable!()
                }
                fn update(
                    &self,
                    _: &str,
                    _: crate::secrets::Edit<'_>,
                ) -> Result<(), crate::secrets::SecretsError> {
                    unreachable!()
                }
            }
            let error = first_login_with_token(&Unreadable, &names(&["rawphp"])).unwrap_err();
            assert!(
                matches!(error, crate::secrets::SecretsError::Unreadable { .. }),
                "{error}"
            );
        }

        #[test]
        fn a_spent_app_the_repo_was_reached_through_is_not_asked_again_to_reach_it() {
            let rig = Rig::new(true, false);
            rig.github.includes.store(true, Ordering::SeqCst);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.listed), 1);
            pause_the_app(&rig);
            rig.github.listing.store(403, Ordering::SeqCst);
            // Past the five minutes the answer is kept: no listing is made while paused.
            rig.clock.advance(REACH_KEPT + Duration::from_secs(1));
            for _ in 0..2 {
                assert!(matches!(
                    rig.call(REPO, &["rawphp"]),
                    Err(TrackerError::Paused { .. })
                ));
            }
            assert_eq!(count(&rig.github.listed), 1);
            assert_eq!(rig.ran_with(), ["ghs_1"]);
        }

        #[test]
        fn whether_the_installation_reaches_a_repo_is_kept_five_minutes_per_repo() {
            let rig = Rig::new(true, false);
            rig.github.includes.store(true, Ordering::SeqCst);
            for _ in 0..3 {
                rig.call(REPO, &["rawphp"]).unwrap();
                rig.trackers.git_token(REPO, &names(&["rawphp"])).unwrap();
                rig.clock.advance(Duration::from_secs(60));
            }
            assert_eq!(count(&rig.github.listed), 1);
            // Another repo, listed on its own.
            rig.trackers
                .credential("original-solutions/Other", &names(&["rawphp"]))
                .unwrap();
            assert_eq!(count(&rig.github.listed), 2);
            rig.clock.advance(REACH_KEPT);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.listed), 3);
        }

        #[test]
        fn a_repo_with_no_credential_is_not_listed_again_every_lease_tick() {
            let rig = Rig::new(true, false);
            let logins = names(&["nobody"]);
            for _ in 0..3 {
                assert_eq!(rig.trackers.git_token(REPO, &logins), None);
                rig.clock.advance(Duration::from_secs(10));
            }
            assert_eq!(count(&rig.github.listed), 1);
        }

        #[test]
        fn a_failed_mint_is_not_tried_again_for_a_minute() {
            let rig = Rig::new(true, true);
            rig.github.mint.store(401, Ordering::SeqCst);
            let logins = names(&["rawphp"]);
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.mints), 1);
            for _ in 0..3 {
                rig.clock.advance(Duration::from_secs(15));
                rig.call(REPO, &["rawphp"]).unwrap();
                assert_eq!(
                    rig.trackers.git_token(REPO, &logins),
                    Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
                );
            }
            assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 4]);
            assert_eq!(count(&rig.github.mints), 1);
            rig.clock.advance(Duration::from_secs(15));
            rig.call(REPO, &["rawphp"]).unwrap();
            assert_eq!(count(&rig.github.mints), 2);
        }

        #[test]
        fn a_remembered_login_is_served_only_while_the_projects_logins_hold_it() {
            let rig = Rig::new(false, true);
            rig.secrets.set("github:bob", "ghp_bob").unwrap();
            rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
            assert_eq!(
                rig.trackers.git_token(REPO, &names(&["rawphp"])),
                Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
            );
            assert_eq!(
                rig.trackers.git_token(REPO, &names(&["bob"])),
                Some(("bob".to_owned(), "ghp_bob".to_owned()))
            );
            // Its case is no matter, as a login's is not on GitHub.
            rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
            assert_eq!(
                rig.trackers.git_token(REPO, &names(&["RawPhp", "bob"])),
                Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
            );
        }

        #[test]
        fn a_remembered_app_that_can_no_longer_mint_falls_to_the_logins_for_the_lease() {
            let rig = Rig::new(true, true);
            let logins = names(&["rawphp"]);
            assert_eq!(
                rig.trackers.credential(REPO, &logins).unwrap().label(),
                "app:original-solutions"
            );
            rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
            rig.github.mint.store(401, Ordering::SeqCst);
            assert_eq!(
                rig.trackers.git_token(REPO, &logins),
                Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
            );
        }

        /// The lease's token source, as the daemon makes it: the App's token where it reaches the
        /// repo, the first login's otherwise, asked at each git call.
        #[test]
        fn the_lease_source_gives_git_the_apps_token_where_it_reaches_the_repo_else_the_logins() {
            fn token_of(auth: &crate::git_auth::GitAuth) -> String {
                let mut command = std::process::Command::new("git");
                auth.apply(&mut command);
                let var = command
                    .get_envs()
                    .find(|(key, _)| *key == crate::git_auth::TOKEN_VAR)
                    .and_then(|(_, value)| value)
                    .expect("the token variable");
                var.to_string_lossy().into_owned()
            }
            let app = Rig::new(true, true);
            let source = lease_source(
                app.trackers.clone(),
                REPO.to_owned(),
                names(&["rawphp"]),
                app.dir.path().to_owned(),
            );
            app.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
            let auth = source().expect("an auth");
            assert_eq!(auth.login(), "app:original-solutions");
            assert_eq!(token_of(&auth), "ghs_1");

            let none = Rig::new(true, false);
            let source = lease_source(
                none.trackers.clone(),
                REPO.to_owned(),
                names(&["rawphp"]),
                none.dir.path().to_owned(),
            );
            let auth = source().expect("an auth");
            assert_eq!(auth.login(), "rawphp");
            assert_eq!(token_of(&auth), LOGIN_TOKEN);
            none.secrets.set("github:rawphp", "  ").unwrap();
            assert!(source().is_none());
        }

        #[test]
        fn the_lease_takes_the_choice_of_the_tracker_and_a_new_token_when_one_is_minted() {
            let rig = Rig::new(true, true);
            let logins = names(&["rawphp"]);
            rig.trackers.credential(REPO, &logins).unwrap();
            let held = |rig: &Rig| rig.trackers.git_token(REPO, &logins).unwrap();
            assert_eq!(
                held(&rig),
                ("app:original-solutions".to_owned(), "ghs_1".to_owned())
            );
            // The same token while it has time to run, the login's token marked as before.
            let mark = token_mark_in(&*rig.secrets, "rawphp").unwrap();
            assert_eq!(held(&rig).1, "ghs_1");
            rig.wall.fetch_add(HOUR - 60_000, Ordering::SeqCst);
            assert_eq!(held(&rig).1, "ghs_2");
            assert_eq!(token_mark_in(&*rig.secrets, "rawphp").unwrap(), mark);
            assert!(mark.is_some());
        }

        #[test]
        fn without_an_app_the_lease_takes_the_first_login_with_a_token() {
            let rig = Rig::new(false, true);
            let logins = names(&["nobody", "rawphp"]);
            // Before any pass has chosen, and after one has.
            for _ in 0..2 {
                assert_eq!(
                    rig.trackers.git_token(REPO, &logins),
                    Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
                );
                rig.trackers.credential(REPO, &logins).unwrap();
            }
            // The login's token is gone: the next login that holds one.
            rig.secrets.set("github:nobody", "ghp_second").unwrap();
            rig.secrets.set("github:rawphp", "  ").unwrap();
            assert_eq!(
                rig.trackers.git_token(REPO, &logins),
                Some(("nobody".to_owned(), "ghp_second".to_owned()))
            );
        }
    }
    mod vims_room {
        use super::*;
        use crate::factory::vims::room::Sizes;

        #[test]
        fn a_vims_pass_is_paced_by_the_fleets_poll_and_feedback_seconds() {
            let mut settings = SharedSettings::default();
            let ready = Ok(Sizes { build: 4, gate: 2 });
            let room = vims_room(&settings, ready.clone(), Duration::from_secs(7), None);
            let defaults = FactorySettings::default();
            assert_eq!(
                room.poll,
                Duration::from_secs(u64::from(defaults.poll_seconds))
            );
            assert_eq!(
                room.retry_after,
                Duration::from_secs(defaults.feedback_seconds)
            );
            assert_eq!(room.now, Duration::from_secs(7));
            settings.factory = Some(FactorySettings {
                poll_seconds: 45,
                feedback_seconds: 90,
                ..defaults
            });
            let room = vims_room(&settings, ready, Duration::from_secs(7), None);
            assert_eq!(room.poll, Duration::from_secs(45));
            assert_eq!(room.retry_after, Duration::from_secs(90));
        }
    }

    mod room_grants {
        use super::*;
        use crate::coordinator::Coordinator;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_acting_coordinator_grants_room_each_scan_and_drops_its_asks_when_it_stops_acting()
         {
            let (_dir, store) = open_store();
            let host = fake_host();
            let clock = Arc::new(FakeClock::new());
            let freshness = Arc::new(Freshness::new(clock.clone()));
            let service = Factory::new(store, me(), host.clone(), freshness, clock.clone());
            let running = tokio::spawn(service.serve());
            let seen = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a grant pass", || !seen.grants.lock().unwrap().is_empty());
            })
            .await
            .unwrap();
            assert_eq!(host.drops.load(Ordering::SeqCst), 0);
            clock.advance(SCAN);
            let seen = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("a grant pass on the next scan", || {
                    seen.grants.lock().unwrap().len() >= 2
                });
            })
            .await
            .unwrap();
            assert_eq!(
                host.grants.lock().unwrap()[1],
                SCAN,
                "on the sleep-counting clock"
            );
            host.acting.store(false, Ordering::SeqCst);
            clock.advance(SCAN);
            let seen = host.clone();
            tokio::task::spawn_blocking(move || {
                wait_for("the asks are dropped", || {
                    seen.drops.load(Ordering::SeqCst) > 0
                });
            })
            .await
            .unwrap();
            let granted = host.grants.lock().unwrap().len();
            clock.advance(SCAN);
            a_while().await;
            assert_eq!(
                host.grants.lock().unwrap().len(),
                granted,
                "a machine that does not act grants nothing"
            );
            running.abort();
        }

        struct NoDial;

        impl crate::sync::Dialer for NoDial {
            fn dial(
                &self,
                _: &foundry_proto::settings::Machine,
            ) -> futures::future::BoxFuture<'static, std::io::Result<crate::sync::Conn>>
            {
                Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
            }
        }

        fn daemon(data: &std::path::Path) -> Daemon {
            let me = me();
            let store = Arc::new(Mutex::new(Store::open(data.join("foundry.db")).unwrap()));
            let peers = crate::sync::Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            let terminals = Arc::new(crate::terminals::Terminals::new(
                me,
                store.clone(),
                data,
                "foundry-holder".into(),
            ));
            let workspaces = Arc::new(crate::workspaces::Workspaces::new(
                me,
                store.clone(),
                data,
                terminals.clone(),
            ));
            let sessions = Arc::new(crate::sessions::Sessions::new(
                me,
                store.clone(),
                terminals.clone(),
                data,
                crate::sessions::Config {
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: data.join(".claude.json"),
                    hook_port: 9,
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                    sandbox: None,
                },
            ));
            let coordinator: Arc<dyn ActingCoordinator> = coordinator;
            let asker = crate::api::factory::room_asker(
                peers.clone(),
                coordinator.clone(),
                tokio::runtime::Handle::current(),
            );
            let api =
                crate::api::Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
            let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::MemorySecrets::default());
            let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
            Daemon {
                reach: crate::api::factory::reach(&api),
                asker,
                coordinator,
                secrets: secrets.clone(),
                clock: clock.clone(),
                trackers: Trackers::new(secrets, clock),
                home: data.to_path_buf(),
                runtime: tokio::runtime::Handle::current(),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_daemons_tracker_names_the_projects_login_to_post_a_review() {
            let dir = tempfile::tempdir().unwrap();
            let host = daemon(dir.path());
            host.secrets
                .set("github:softfac-bot", "ghp_loginTokenValue0123456789")
                .unwrap();
            let watched = Watched {
                project: project(1),
                repo: "rawphp/softfac".into(),
                login: "softfac-bot".into(),
                logins: vec!["softfac-bot".into()],
                host: None,
                host_login: None,
                director: String::new(),
            };
            tokio::task::spawn_blocking(move || {
                let (tracker, _) = host
                    .tracker(&watched)
                    .expect("a tracker for the held login");
                let poster = tracker.review_poster().unwrap();
                assert_eq!(poster.login, "softfac-bot");
                assert_eq!(poster.token, "ghp_loginTokenValue0123456789");
            })
            .await
            .unwrap();
        }

        fn director_watched(director: &str) -> Watched {
            Watched {
                project: project(1),
                repo: "rawphp/softfac".into(),
                login: "softfac-bot".into(),
                logins: vec!["softfac-bot".into()],
                host: None,
                host_login: None,
                director: director.into(),
            }
        }

        fn holding_three_logins(data: &std::path::Path) -> Daemon {
            let host = daemon(data);
            for (login, token) in [
                ("softfac-bot", "ghp_loginTokenValue0123456789"),
                ("foundry-arbiter", "ghp_arbiterTokenValue012345678"),
                ("other-bot", "ghp_otherTokenValue0123456789a"),
            ] {
                host.secrets.set(&format!("github:{login}"), token).unwrap();
            }
            host
        }

        mod a_ruling_under_the_director_login {
            use super::*;

            fn posts_as_the_director(watched: Watched) {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                host.secrets
                    .set("github:foundry-director", "ghp_directorTokenValue01234567")
                    .unwrap();
                let (tracker, _) = host
                    .tracker(&watched)
                    .expect("a tracker for the held login");
                let poster = tracker.arbiter_poster().unwrap();
                assert_eq!(poster.login, "foundry-director");
                assert_eq!(poster.token, "ghp_directorTokenValue01234567");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_fleet_projects_tracker_posts_a_ruling_as_the_director_with_its_token() {
                tokio::task::spawn_blocking(|| {
                    posts_as_the_director(director_watched("foundry-director"));
                })
                .await
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_host_projects_tracker_posts_a_ruling_as_the_director_with_its_token() {
                tokio::task::spawn_blocking(|| {
                    posts_as_the_director(Watched {
                        host: Some(vims_host("softfac-bot")),
                        host_login: Some("softfac-bot".into()),
                        ..director_watched("foundry-director")
                    });
                })
                .await
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_project_naming_no_director_posts_a_ruling_as_its_own_login() {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                tokio::task::spawn_blocking(move || {
                    let (tracker, _) = host
                        .tracker(&director_watched(""))
                        .expect("a tracker for the held login");
                    let poster = tracker.arbiter_poster().unwrap();
                    assert_eq!(
                        (poster.login.as_str(), poster.token.as_str()),
                        ("softfac-bot", "ghp_loginTokenValue0123456789")
                    );
                })
                .await
                .unwrap();
            }
        }

        mod the_director_poster {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn the_daemons_tracker_posts_as_the_projects_login_and_shows_no_token() {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                host.secrets
                    .set("github:foundry-director", "ghp_directorTokenValue01234567")
                    .unwrap();
                tokio::task::spawn_blocking(move || {
                    let (tracker, _) = host
                        .tracker(&director_watched("foundry-director"))
                        .expect("a tracker for the held login");
                    let poster = tracker.director_poster().unwrap();
                    assert_eq!(poster.login(), "softfac-bot");
                    let shown = format!("{poster:?}");
                    assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
                })
                .await
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn the_daemons_tracker_posts_a_kept_ruling_as_the_director_login() {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                host.secrets
                    .set("github:foundry-director", "ghp_directorTokenValue01234567")
                    .unwrap();
                tokio::task::spawn_blocking(move || {
                    let (tracker, _) = host
                        .tracker(&director_watched("foundry-director"))
                        .expect("a tracker for the held login");
                    let poster = tracker.ruling_poster().unwrap();
                    assert_eq!(poster.login(), "foundry-director");
                    let shown = format!("{poster:?}");
                    assert!(!shown.contains("ghp_directorTokenValue01234567"), "{shown}");
                    let (tracker, _) = host
                        .tracker(&director_watched(""))
                        .expect("a tracker for the held login");
                    let poster = tracker.ruling_poster().unwrap();
                    assert_eq!(poster.login(), "softfac-bot");
                    let shown = format!("{poster:?}");
                    assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
                })
                .await
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn the_daemons_tracker_posts_a_council_record_as_the_review_poster() {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                tokio::task::spawn_blocking(move || {
                    let (tracker, _) = host
                        .tracker(&director_watched(""))
                        .expect("a tracker for the held login");
                    let poster = tracker.council_poster().unwrap();
                    assert_eq!(poster.login(), tracker.review_poster().unwrap().login);
                    let shown = format!("{poster:?}");
                    assert!(!shown.contains("ghp_loginTokenValue0123456789"), "{shown}");
                })
                .await
                .unwrap();
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn the_daemons_tracker_for_a_project_naming_no_director_posts_as_its_login() {
                let dir = tempfile::tempdir().unwrap();
                let host = holding_three_logins(dir.path());
                tokio::task::spawn_blocking(move || {
                    let (tracker, _) = host
                        .tracker(&director_watched(""))
                        .expect("a tracker for the held login");
                    assert_eq!(tracker.director_poster().unwrap().login(), "softfac-bot");
                })
                .await
                .unwrap();
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_daemon_asks_its_acting_coordinator_for_room_and_grants_and_drops_it_there() {
            use vims::admission::{Admitted, AskKind, RoomAsk};
            let dir = tempfile::tempdir().unwrap();
            let host = daemon(dir.path());
            tokio::task::spawn_blocking(move || {
                let asker = host
                    .asker()
                    .expect("the daemon asks the acting coordinator");
                let wake = || RoomAsk {
                    key: "foundry:rawphp__softfac__8__1:build:start:1:1".into(),
                    kind: AskKind::Wake,
                    vcpu: 4,
                };
                assert!(matches!(asker.ask(wake()), Admitted::Waiting(_)));
                host.grant_room(Duration::from_secs(10));
                assert!(matches!(asker.ask(wake()), Admitted::Granted));
                host.drop_room();
                assert!(matches!(asker.ask(wake()), Admitted::Waiting(_)));
            })
            .await
            .unwrap();
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod issue_url_owner {
    use super::*;

    #[test]
    fn issue_url_is_the_issues_github_page() {
        assert_eq!(
            issue_url("rawphp/softfac", 12),
            "https://github.com/rawphp/softfac/issues/12"
        );
    }
}
