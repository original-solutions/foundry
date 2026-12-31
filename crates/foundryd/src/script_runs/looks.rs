use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::MachineId;
use foundry_proto::settings::{Edit, SettingKey, SharedSettings, Stamp, StampKey};
use foundry_proto::units::EpochMs;
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::Instant;
use uuid::Uuid;

use super::items::Items;
use super::{Parts, Runner};
use crate::coordinator::Coordinator;
use crate::lock::lock;
use crate::scripts::safe_mode::{self, Told, Wish};
use crate::store::{Store, StoreError};
use crate::wall::WallClock;

const TICK: Duration = Duration::from_millis(200);
const LOOK_EVERY: Duration = Duration::from_secs(1);
const SEND_AGAIN: Duration = Duration::from_secs(5);

pub(crate) struct Turn {
    runner: Runner,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    home: PathBuf,
    items: Arc<Items>,
    stopped_here: Arc<AtomicBool>,
    told: Told,
    agreed: Option<Stamp>,
    read: Option<((u64, i64), bool)>,
    marked: bool,
}

pub(crate) fn unconfirmed(
    store: &Store,
    settings: &SharedSettings,
    besides: MachineId,
    stopped: bool,
) -> Result<Vec<String>, StoreError> {
    let helds = store.helds()?;
    let confirmed =
        |machine: MachineId| helds.get(&machine).is_some_and(|held| held.scripts_stopped);
    Ok(settings
        .machines
        .iter()
        .filter(|machine| machine.id != besides && confirmed(machine.id) != stopped)
        .map(|machine| settings.machine_name(machine.id))
        .collect())
}

impl Turn {
    pub(crate) fn new(parts: Parts, items: Arc<Items>, stopped_here: Arc<AtomicBool>) -> Self {
        Self {
            me: parts.me,
            store: Arc::clone(&parts.store),
            home: parts.home.clone(),
            told: safe_mode::told(&parts.home),
            runner: Runner::new(parts),
            items,
            stopped_here,
            agreed: None,
            read: None,
            marked: false,
        }
    }

    pub(crate) fn look(&mut self, now: EpochMs, acting: bool) -> Result<Option<Wish>, StoreError> {
        let wish = safe_mode::wish(&self.home);
        let known = self.told.wish == wish.map(|wish| wish.id);
        if wish.is_some_and(|wish| wish.on) && !(known && self.told.accepted) {
            self.runner.halt();
        }
        if !self.marked {
            self.runner.cut_off(now)?;
            self.marked = true;
        }
        let mut told = if known {
            self.told.clone()
        } else {
            self.agreed = None;
            Told {
                wish: wish.map(|wish| wish.id),
                ..Told::default()
            }
        };
        let settings = lock(&self.store).settings_shared()?;
        if let (Some(wish), Some(agreed)) = (wish, self.agreed) {
            let held = settings
                .stamps
                .get(&StampKey::Setting(SettingKey::ScriptsStopped));
            if settings.scripts_stopped == wish.on
                || held.is_some_and(|held| held.seq >= agreed.seq)
            {
                told.accepted = true;
                told.refused = None;
            }
        }
        let pending = wish.filter(|_| !told.accepted);
        let stopped = settings.scripts_stopped || pending.is_some_and(|wish| wish.on);
        self.runner.look(now, acting, stopped)?;
        let here = stopped && self.runner.idle();
        self.stopped_here.store(here, Ordering::SeqCst);
        if let Some(wish) = wish {
            told.here = if wish.on { here } else { !stopped };
            let wanted = pending.map_or(settings.scripts_stopped, |wish| wish.on);
            told.unconfirmed = unconfirmed(&lock(&self.store), &settings, self.me, wanted)?;
            self.tell(told);
        }
        let revision = lock(&self.store).revision()?;
        if self.read != Some((revision, acting)) {
            self.items
                .read(&self.store, &self.home, &settings, acting)?;
            self.read = Some((revision, acting));
        }
        Ok(pending.filter(|_| self.agreed.is_none()))
    }

    fn tell(&mut self, told: Told) {
        if self.told != told {
            if let Err(error) = safe_mode::tell(&self.home, &told) {
                tracing::warn!(%error, "what the safe mode of scripts has done cannot be written");
            }
            self.told = told;
        }
    }

    pub(crate) fn answered(&mut self, wish: Uuid, answer: Result<Stamp, String>) {
        if self.told.wish != Some(wish) {
            return;
        }
        match answer {
            Ok(stamp) => self.agreed = Some(stamp),
            Err(why) => self.tell(Told {
                refused: Some(why),
                ..self.told.clone()
            }),
        }
    }
}

struct Sending {
    wish: Uuid,
    answer: JoinHandle<Result<Stamp, String>>,
}

pub(crate) async fn run(turn: Turn, coordinator: Arc<Coordinator>, wall: Arc<dyn WallClock>) {
    let (me, home) = (turn.me, turn.home.clone());
    let turn = Arc::new(Mutex::new(turn));
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut looked: Option<Instant> = None;
    let mut seen: Option<Wish> = None;
    let mut sending: Option<Sending> = None;
    let mut again = Instant::now();
    loop {
        ticks.tick().await;
        let mut at_once = false;
        if sending
            .as_ref()
            .is_some_and(|sending| sending.answer.is_finished())
            && let Some(Sending { wish, answer }) = sending.take()
        {
            let answer = answer
                .await
                .unwrap_or_else(|_| Err("the edit did not end".to_owned()));
            again = Instant::now() + SEND_AGAIN;
            lock(&turn).answered(wish, answer);
            at_once = true;
        }
        let wish = {
            let home = home.clone();
            spawn_blocking(move || safe_mode::wish(&home))
                .await
                .unwrap_or(seen)
        };
        if wish != seen {
            seen = wish;
            again = Instant::now();
            if let Some(sending) = sending.take() {
                sending.answer.abort();
            }
            at_once = true;
        }
        if !at_once && looked.is_some_and(|looked| looked.elapsed() < LOOK_EVERY) {
            continue;
        }
        let acting = coordinator
            .acting()
            .await
            .is_ok_and(|machine| machine == me);
        let (of, now) = (Arc::clone(&turn), EpochMs(wall.now()));
        let done = spawn_blocking(move || lock(&of).look(now, acting)).await;
        looked = Some(Instant::now());
        let pending = match done {
            Ok(Ok(pending)) => pending,
            Ok(Err(error)) => {
                tracing::warn!(%error, "the scripts cannot be looked at");
                None
            }
            Err(error) => {
                tracing::error!(%error, "a look at the scripts ended early");
                None
            }
        };
        if let Some(wish) = pending
            && sending.is_none()
            && Instant::now() >= again
        {
            let coordinator = Arc::clone(&coordinator);
            sending = Some(Sending {
                wish: wish.id,
                answer: tokio::spawn(async move {
                    coordinator
                        .edit(Edit::SetScriptsStopped { stopped: wish.on })
                        .await
                        .map_err(|error| error.to_string())
                }),
            });
        }
    }
}
