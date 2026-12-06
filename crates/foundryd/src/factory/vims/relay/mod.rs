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

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{FactorySettings, Power, SessionTask};
use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::state::SessionState;

use crate::clock::Clock;
use crate::factory::vims::admission::Asker;
use crate::factory::vims::{Vims, VimsCli};
use crate::secrets::{Secrets, VIMS};
use crate::store::Store;
use owner::{Ctx, Owner, Plan, Standing};
use schedule::READ_EVERY;

const POLL: Duration = Duration::from_millis(100);
const UNSIZED_VCPU: u32 = 4;

pub type Client = Box<dyn Fn() -> Option<Arc<dyn Vims>> + Send + Sync>;

pub struct Relay {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    vims: Client,
    asker: Option<Asker>,
    owners: Mutex<BTreeMap<SessionId, Owner>>,
    listed: Mutex<Option<Duration>>,
}

impl fmt::Debug for Relay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Relay").field("me", &self.me).finish()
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
    ) -> Self {
        Self {
            me,
            store,
            dir,
            clock,
            vims,
            asker,
            owners: Mutex::new(BTreeMap::new()),
            listed: Mutex::new(None),
        }
    }

    pub fn signed_in(secrets: Arc<dyn Secrets>, clock: Arc<dyn Clock>) -> Client {
        Box::new(move || match secrets.get(VIMS) {
            Ok(Some(token)) if !token.trim().is_empty() => {
                Some(Arc::new(VimsCli::new(token.trim(), clock.clone())) as Arc<dyn Vims>)
            }
            Ok(_) => None,
            Err(error) => {
                tracing::warn!("relay: the Vims token could not be read: {error}");
                None
            }
        })
    }

    pub fn own(&self, plan: Plan) {
        let mut owners = lock(&self.owners);
        let newer = owners
            .get(&plan.session)
            .is_none_or(|owner| owner.plan().generation < plan.generation);
        if newer {
            owners.insert(plan.session, Owner::new(plan));
        }
    }

    pub fn owns(&self, session: SessionId) -> bool {
        self.standing(session)
            .is_some_and(|standing| matches!(standing, Standing::Settling | Standing::Owned))
    }

    pub fn standing(&self, session: SessionId) -> Option<Standing> {
        lock(&self.owners).get(&session).map(Owner::standing)
    }

    pub fn with<R>(
        &self,
        session: SessionId,
        act: impl FnOnce(&mut Owner, &Ctx) -> R,
    ) -> Option<R> {
        let ctx = self.ctx()?;
        let mut owners = lock(&self.owners);
        owners.get_mut(&session).map(|owner| act(owner, &ctx))
    }

    pub fn adopt(&self) {
        let read = {
            let store = lock(&self.store);
            store
                .host_sessions()
                .and_then(|sessions| Ok((sessions, store.manual_workspaces()?)))
        };
        let (sessions, workspaces) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!("relay: the sessions this machine owns could not be read: {error}");
                return;
            }
        };
        for session in sessions {
            let live = !matches!(session.state, SessionState::Finished | SessionState::Failed);
            if session.owner != self.me || session.task != SessionTask::Manual || !live {
                continue;
            }
            let Some(workspace) = workspaces.iter().find(|workspace| {
                workspace.workspace == session.workspace
                    && workspace.owner == self.me
                    && !workspace.removed
                    && !workspace.removal_asked
            }) else {
                continue;
            };
            let Some(vims) = workspace.vims_id.clone() else {
                continue;
            };
            self.own(Plan {
                session: session.session,
                workspace: session.workspace,
                vims,
                project: session.project,
                task: session.task,
                generation: session.generation,
                vcpu: workspace.vcpu.unwrap_or(UNSIZED_VCPU),
                power: session.power,
                launch: None,
                prompt: None,
            });
        }
    }

    pub fn tick(&self) {
        let Some(ctx) = self.ctx() else {
            return;
        };
        let mut owners = lock(&self.owners);
        if owners.is_empty() {
            return;
        }
        if self.listing_due(ctx.now) {
            list_power(&ctx, &mut owners);
        }
        for owner in owners.values_mut() {
            owner.tick(&ctx);
        }
    }

    pub async fn run(self: Arc<Self>) {
        let relay = self.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || relay.adopt()).await {
            tracing::warn!("relay: taking up this machine's sessions failed: {error}");
        }
        loop {
            let began = self.clock.now();
            let relay = self.clone();
            if let Err(error) = tokio::task::spawn_blocking(move || relay.tick()).await {
                tracing::warn!("relay: a tick failed: {error}");
            }
            while self.clock.now().saturating_sub(began) < READ_EVERY {
                tokio::time::sleep(POLL).await;
            }
        }
    }

    fn ctx(&self) -> Option<Ctx> {
        Some(Ctx {
            me: self.me,
            vims: (self.vims)()?,
            asker: self.asker.clone(),
            store: self.store.clone(),
            dir: self.dir.clone(),
            now: self.clock.now(),
        })
    }

    fn listing_due(&self, now: Duration) -> bool {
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

fn list_power(ctx: &Ctx, owners: &mut BTreeMap<SessionId, Owner>) {
    let listed = match ctx.vims.list() {
        Ok(listed) => listed,
        Err(error) => {
            tracing::warn!("relay: Vims could not be listed for power: {error}");
            return;
        }
    };
    for owner in owners.values_mut() {
        let power = listed
            .iter()
            .find(|entry| entry.vims_id == owner.plan().vims)
            .map_or(Power::Unknown, |entry| entry.power);
        owner.set_power(power, ctx);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
