pub mod ending;
pub mod hook;
pub mod journal;
pub mod keyboard;
pub mod keys;
pub mod manual;
pub mod owner;
pub mod schedule;
pub mod scripts;
pub mod sends;
pub mod terminal;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{FactorySettings, HostSession, Power, RunId};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};

use crate::clock::Clock;
use crate::factory::ledger::Hide;
use crate::factory::ledger::events::names;
use crate::factory::text::{for_comment, sanitize, tail};
use crate::factory::vims::Vims;
use crate::factory::vims::admission::Asker;
use crate::lock::lock;
use crate::secrets::Secrets;
use crate::store::{Store, StoreError};
use crate::sync::RelaySessions;
use crate::terminals::{Relayed, TerminalError, Terminals};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use owner::{Ctx, Owner, Plan, Standing};
use schedule::READ_EVERY;

const POLL: Duration = Duration::from_millis(100);
pub(crate) use super::admission::UNSIZED_VCPU;

const FAILURE_CHARS: usize = 2000;

fn failure_text(hide: &Hide, output: &str) -> String {
    let hidden = for_comment(&hide(&sanitize(output.trim(), true)));
    tail(&hidden, FAILURE_CHARS).to_owned()
}

pub type Client = Box<dyn Fn() -> Option<Arc<dyn Vims>> + Send + Sync>;

type Job = Box<dyn FnOnce() + Send + 'static>;

pub struct Busy<'a>(&'a AtomicBool);

impl<'a> Busy<'a> {
    pub fn take(flag: &'a AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::SeqCst)).then_some(Self(flag))
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            tracing::error!("relay: a tick panicked; the next round runs it again");
        }
        self.0.store(false, Ordering::SeqCst);
    }
}

struct Driven {
    generation: u64,
    owner: Mutex<Owner>,
    standing: Mutex<Standing>,
    busy: AtomicBool,
    applied: AtomicU64,
}

impl Driven {
    fn act<R>(&self, act: impl FnOnce(&mut Owner) -> R) -> R {
        let mut owner = lock(&self.owner);
        let answer = act(&mut owner);
        *lock(&self.standing) = owner.standing();
        answer
    }
}

#[derive(Default)]
struct Listing {
    seq: u64,
    powers: HashMap<String, Power>,
}

pub struct Relay {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    vims: Client,
    asker: Option<Asker>,
    hide: Hide,
    owners: Mutex<BTreeMap<SessionId, Arc<Driven>>>,
    starts: Mutex<BTreeSet<WorkspaceId>>,
    live_creates: Box<dyn Fn() -> Option<HashSet<String>> + Send + Sync>,
    listed: Mutex<Option<Duration>>,
    listing: Mutex<Listing>,
    listing_busy: AtomicBool,
}

impl fmt::Debug for Relay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Relay").field("me", &self.me).finish()
    }
}

impl RelaySessions for Relay {
    fn owns(&self, session: SessionId) -> bool {
        Relay::owns(self, session)
    }

    fn terminal(
        self: Arc<Self>,
        terminals: Arc<Terminals>,
        session: SessionId,
    ) -> BoxFuture<'static, Result<Relayed, TerminalError>> {
        terminal::open(self, terminals, session).boxed()
    }
}

impl Relay {
    pub fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        dir: PathBuf,
        clock: Arc<dyn Clock>,
        vims: Client,
        asker: Option<Asker>,
        hide: Hide,
    ) -> Self {
        Self {
            me,
            store,
            dir,
            clock,
            vims,
            asker,
            hide,
            owners: Mutex::new(BTreeMap::new()),
            starts: Mutex::new(BTreeSet::new()),
            live_creates: Box::new(manual::live_creates),
            listed: Mutex::new(None),
            listing: Mutex::new(Listing::default()),
            listing_busy: AtomicBool::new(false),
        }
    }

    pub fn signed_in(secrets: Arc<dyn Secrets>, clock: Arc<dyn Clock>) -> Client {
        Box::new(move || crate::factory::vims_client(&*secrets, clock.clone()))
    }

    pub fn own(&self, plan: Plan) {
        let seq = lock(&self.listing).seq;
        let mut owners = lock(&self.owners);
        let older = match owners.get(&plan.session) {
            Some(driven) if driven.generation >= plan.generation => {
                return;
            }
            Some(driven) => Some(driven.clone()),
            None => None,
        };
        owners.insert(
            plan.session,
            Arc::new(Driven {
                generation: plan.generation,
                owner: Mutex::new(Owner::new(plan)),
                standing: Mutex::new(Standing::Settling),
                busy: AtomicBool::new(false),
                applied: AtomicU64::new(seq),
            }),
        );
        drop(owners);
        if let Some(older) = older {
            older.act(Owner::retire);
        }
    }

    pub fn owns(&self, session: SessionId) -> bool {
        self.standing(session)
            .is_some_and(|standing| matches!(standing, Standing::Settling | Standing::Owned))
    }

    pub fn record_of(&self, session: SessionId) -> Result<Option<HostSession>, StoreError> {
        lock(&self.store).newest_host_session(session)
    }

    pub fn launched(&self, run: &RunId, session: SessionId) -> Result<bool, StoreError> {
        lock(&self.store).run_has_event_of(run, names::SESSION_LAUNCHED, &session.to_string())
    }

    pub fn standing(&self, session: SessionId) -> Option<Standing> {
        let driven = lock(&self.owners).get(&session).cloned()?;
        let standing = *lock(&driven.standing);
        Some(standing)
    }

    pub fn with<R>(
        &self,
        session: SessionId,
        act: impl FnOnce(&mut Owner, &Ctx) -> R,
    ) -> Option<R> {
        let driven = lock(&self.owners).get(&session).cloned()?;
        let ctx = self.ctx()?;
        Some(driven.act(|owner| act(owner, &ctx)))
    }

    pub fn adopt(&self) {
        self.finish_removals();
        let read = {
            let store = lock(&self.store);
            store
                .live_manual_host_sessions(self.me)
                .and_then(|sessions| {
                    sessions
                        .into_iter()
                        .map(|session| {
                            let workspace = store.manual_workspace(session.workspace)?;
                            Ok((session, workspace))
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
        };
        let owned = match read {
            Ok(owned) => owned,
            Err(error) => {
                tracing::warn!("relay: the sessions this machine owns could not be read: {error}");
                return;
            }
        };
        for (session, workspace) in owned {
            let Some(workspace) = workspace.filter(|workspace| {
                workspace.owner == self.me && !workspace.removed && !workspace.removal_asked
            }) else {
                continue;
            };
            let Some(vims) = workspace.vims_id.clone() else {
                continue;
            };
            let (launch, prompt) = owner::kept(&self.dir, session.session, session.generation);
            self.own(Plan {
                session: session.session,
                workspace: session.workspace,
                vims,
                project: session.project,
                task: session.task,
                generation: session.generation,
                vcpu: workspace.vcpu.unwrap_or(UNSIZED_VCPU),
                power: session.power,
                launch,
                prompt,
            });
        }
    }

    pub fn tick(self: &Arc<Self>) {
        self.round(&|job| job());
    }

    pub async fn run(self: Arc<Self>) {
        let relay = self.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || relay.adopt()).await {
            tracing::warn!("relay: taking up this machine's sessions failed: {error}");
        }
        let _settling = self.settle_cut_off_in_background();
        let runtime = tokio::runtime::Handle::current();
        loop {
            let began = self.clock.now();
            let relay = self.clone();
            let jobs = runtime.clone();
            let round = tokio::task::spawn_blocking(move || {
                relay.round(&|job| {
                    jobs.spawn_blocking(job);
                });
            });
            if let Err(error) = round.await {
                tracing::warn!("relay: a round failed: {error}");
            }
            while self.clock.now().saturating_sub(began) < READ_EVERY {
                tokio::time::sleep(POLL).await;
            }
        }
    }

    fn round(self: &Arc<Self>, run: &dyn Fn(Job)) {
        let Some(vims) = (self.vims)() else {
            return;
        };
        if !self.listing_busy.load(Ordering::SeqCst) && self.listing_due() {
            let relay = self.clone();
            let vims = vims.clone();
            run(Box::new(move || {
                if let Some(_busy) = Busy::take(&relay.listing_busy) {
                    relay.list(&*vims);
                }
            }));
        }
        for driven in self.driven() {
            if driven.busy.load(Ordering::SeqCst) {
                continue;
            }
            let relay = self.clone();
            let vims = vims.clone();
            run(Box::new(move || {
                if let Some(_busy) = Busy::take(&driven.busy) {
                    relay.drive(&driven, vims);
                }
            }));
        }
    }

    fn driven(&self) -> Vec<Arc<Driven>> {
        lock(&self.owners).values().cloned().collect()
    }

    fn drive(&self, driven: &Driven, vims: Arc<dyn Vims>) {
        let ctx = self.ctx_with(vims);
        driven.act(|owner| {
            let listed = {
                let listing = lock(&self.listing);
                let fresh = listing.seq > driven.applied.load(Ordering::SeqCst);
                fresh.then(|| {
                    let power = listing.powers.get(&owner.plan().vims).copied();
                    (listing.seq, power.unwrap_or(Power::Unknown))
                })
            };
            if let Some((seq, power)) = listed {
                owner.set_power(power, &ctx);
                driven.applied.store(seq, Ordering::SeqCst);
            }
            owner.tick(&ctx);
        });
    }

    fn list(&self, vims: &dyn Vims) {
        self.adopt();
        if lock(&self.owners).is_empty() {
            return;
        }
        match vims.list() {
            Ok(listed) => {
                let mut listing = lock(&self.listing);
                listing.seq += 1;
                listing.powers = listed
                    .into_iter()
                    .map(|entry| (entry.vims_id, entry.power))
                    .collect();
            }
            Err(error) => {
                tracing::warn!("relay: Vims could not be listed for power: {error}");
            }
        }
    }

    fn ctx(&self) -> Option<Ctx> {
        (self.vims)().map(|vims| self.ctx_with(vims))
    }

    fn ctx_with(&self, vims: Arc<dyn Vims>) -> Ctx {
        Ctx {
            me: self.me,
            vims,
            asker: self.asker.clone(),
            store: self.store.clone(),
            dir: self.dir.clone(),
            now: self.clock.now(),
            wall: crate::wall::system_ms(),
            hide: self.hide.clone(),
        }
    }

    fn listing_due(&self) -> bool {
        let now = self.clock.now();
        let every = lock(&self.store)
            .settings()
            .ok()
            .and_then(|settings| settings.factory)
            .map_or_else(
                || FactorySettings::default().poll_seconds,
                |factory| factory.poll_seconds,
            );
        let every = Duration::from_secs(u64::from(every));
        let mut listed = lock(&self.listed);
        let due = listed.is_none_or(|last| now.saturating_sub(last) >= every);
        if due {
            *listed = Some(now);
        }
        due
    }
}
