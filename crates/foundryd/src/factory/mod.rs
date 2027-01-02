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

pub(crate) mod acting;
pub mod arbiter;
pub mod config;
pub mod council;
pub mod receipt;

mod credential;
pub mod cutoff;
pub mod decision;
pub mod director;
pub mod director_comments;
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
    ActingAs, FactorySettings, HostKind, HostOptions, HostRun, IssueKey, ProjectHost,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::SharedSettings;

use crate::clock::Clock;
use crate::gateway::{Pool, PoolView};
pub use crate::git_auth::pull_url;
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

pub fn issue_url(repo: &str, issue: IssueKey) -> Option<String> {
    issue.plain().map(|number| github_issue_url(repo, number))
}

pub(crate) fn issue_comment_name(
    repo: &str,
    issue: IssueKey,
    comment: impl std::fmt::Display,
) -> String {
    match issue_url(repo, issue) {
        Some(page) => format!("{page}#issuecomment-{comment}"),
        None => format!("comment {comment} on {issue}"),
    }
}

pub(crate) fn github_issue_url(repo: &str, number: u64) -> String {
    format!("{GITHUB_WEB}{repo}/issues/{number}")
}

pub(crate) fn commit_url(repo: &str, sha: &str) -> String {
    format!("{GITHUB_WEB}{repo}/commit/{sha}")
}

pub(crate) fn on_github_https(repo: &str) -> bool {
    crate::git_auth::github_page(repo) && github_repo(repo).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnmetToBeOn {
    pub(crate) repo: bool,
    pub(crate) login: bool,
}

impl UnmetToBeOn {
    pub(crate) fn to_be_on(repo: &str, logins: &[String], was_on: bool) -> Self {
        Self {
            repo: !was_on && !on_github_https(repo),
            login: logins.is_empty(),
        }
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

pub(crate) fn named_repo(name: &str) -> Option<String> {
    github_repo(&format!("{GITHUB_WEB}{name}"))
}

pub(crate) fn github_path(url: &str) -> Option<&str> {
    url.strip_prefix(GITHUB_WEB)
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

pub fn watched_on(settings: &SharedSettings, repo: &str) -> Option<Watched> {
    watched(settings)
        .into_iter()
        .find(|watched| watched.repo.eq_ignore_ascii_case(repo))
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

pub type Holding = (Arc<dyn Guard>, u64);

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
    pub fn holding(&self) -> Option<Holding> {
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

    pub fn held_on(&self, repo: &str) -> Option<(ProjectId, Holding)> {
        let (project, leased) = self.of_repo(repo)?;
        Some((project, leased.holding()?))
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
    fn app_to_install(&self, watched: &Watched) -> Option<String>;
    fn app_lacks_actions(&self, watched: &Watched) -> bool;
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
    let left = runs.iter().any(|run| !run.vims().workspaces.is_empty());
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
        app_to_install: app_to_install(shared, watched, credential.as_ref()),
        app_lacks_actions: app_lacks_actions(shared, watched, credential.as_ref()),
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
    project_of(watched, settings, host.bot(repo_owner(&watched.repo)))
}

pub(crate) fn project_of(
    watched: &Watched,
    settings: &SharedSettings,
    bot: Option<String>,
) -> runs::RunProject {
    runs::RunProject {
        id: watched.project,
        repo: watched.repo.clone(),
        fleet_login: watched.login.clone(),
        logins: watched.logins.clone(),
        bot,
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

fn app_to_install<H: Host>(
    shared: &Shared<H>,
    watched: &Watched,
    credential: Option<&ActingAs>,
) -> Option<String> {
    match credential {
        Some(ActingAs::Login { .. }) => shared.host.app_to_install(watched),
        Some(ActingAs::App { .. }) | None => None,
    }
}

fn app_lacks_actions<H: Host>(
    shared: &Shared<H>,
    watched: &Watched,
    credential: Option<&ActingAs>,
) -> bool {
    match credential {
        Some(ActingAs::App { .. }) => shared.host.app_lacks_actions(watched),
        Some(ActingAs::Login { .. }) | None => false,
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
        app_to_install: app_to_install(shared, watched, credential.as_ref()),
        app_lacks_actions: app_lacks_actions(shared, watched, credential.as_ref()),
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

    fn app_to_install(&self, watched: &Watched) -> Option<String> {
        self.trackers.app_to_install(&watched.repo)
    }

    fn app_lacks_actions(&self, watched: &Watched) -> bool {
        self.trackers.app_lacks_actions(&watched.repo)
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
        crate::secrets::hiding(self.secrets.clone())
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
mod tests;

#[cfg(test)]
#[cfg(not(macos_check))]
mod issue_url_owner {
    use super::*;

    #[test]
    fn issue_url_is_the_issues_github_page() {
        assert_eq!(
            issue_url("rawphp/softfac", 12.into()),
            Some("https://github.com/rawphp/softfac/issues/12".to_owned())
        );
    }

    #[test]
    fn a_key_with_a_prefix_has_no_github_page() {
        assert_eq!(issue_url("rawphp/softfac", "ISS-12".parse().unwrap()), None);
    }
}
