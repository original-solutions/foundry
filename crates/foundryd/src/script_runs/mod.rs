pub(crate) mod items;
pub(crate) mod looks;
pub(crate) mod shown;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use foundry_proto::factory::{FactoryBody, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::script::{
    FleetScript, SCRIPT_CONTRACT, ScriptDrop, ScriptManifest, ScriptPlace, ScriptProject, ScriptRun,
};
use foundry_proto::settings::SharedSettings;
use foundry_proto::units::EpochMs;
use uuid::Uuid;

use crate::checks::kept::{SCRIPTS, kept_on};
use crate::coordinator::Coordinator;
use crate::digest::webhook::host;
use crate::factory::Leases;
use crate::factory::ledger::public::{Place, PublicLine, payloads};
use crate::lock::lock;
use crate::scripts::input::Input;
use crate::scripts::keeper::{Ask, Keeper, lock_of};
use crate::scripts::listed::values_for;
use crate::scripts::run::{Failure, Machine, Ran};
use crate::scripts::standing::{self, Standing};
use crate::scripts::starts::{self, CUT_OFF, Ended, Outcome, Start};
use crate::secrets::{Secrets, plugin_secret};
use crate::store::{Store, StoreError};
use crate::wall::WallClock;
use items::Items;

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
const WAITS: [u64; 4] = [MINUTE, 2 * MINUTE, 4 * MINUTE, 8 * MINUTE];
const TRIES: u32 = 5;
const AT_ONCE: usize = 2;
const WAITED: &str = "it waited 24 hours";

pub(crate) trait Starter: Send + Sync {
    fn start(&self, ask: &Ask, stop: &AtomicBool) -> Ran;
}

impl Starter for Keeper {
    fn start(&self, ask: &Ask, stop: &AtomicBool) -> Ran {
        Keeper::start(self, ask, stop)
    }
}

pub(crate) type Holds = Arc<dyn Fn(&str) -> Option<ProjectId> + Send + Sync>;

pub(crate) struct Parts {
    pub(crate) me: MachineId,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) home: PathBuf,
    pub(crate) secrets: Arc<dyn Secrets>,
    pub(crate) holds: Holds,
    pub(crate) starter: Arc<dyn Starter>,
    pub(crate) port: u16,
}

pub struct Service {
    pub me: MachineId,
    pub store: Arc<Mutex<Store>>,
    pub home: PathBuf,
    pub secrets: Arc<dyn Secrets>,
    pub leases: Arc<Leases>,
    pub program: PathBuf,
    pub port: u16,
    pub coordinator: Arc<Coordinator>,
    pub wall: Arc<dyn WallClock>,
}

impl Service {
    pub async fn serve(self) {
        self.serve_with(Arc::default(), Arc::default()).await;
    }

    pub(crate) async fn serve_with(self, items: Arc<Items>, stopped_here: Arc<AtomicBool>) {
        let leases = self.leases;
        let parts = Parts {
            me: self.me,
            store: self.store,
            home: self.home,
            secrets: self.secrets,
            holds: Arc::new(move |repo| {
                let (project, leased) = leases.of_repo(repo)?;
                leased.holding().map(|_| project)
            }),
            starter: Arc::new(Keeper {
                program: self.program,
            }),
            port: self.port,
        };
        let turn = looks::Turn::new(parts, items, stopped_here);
        looks::run(turn, self.coordinator, self.wall).await;
    }
}

#[derive(Clone, Debug)]
struct Asked {
    script: String,
    project: ProjectId,
    entry: Uuid,
    digest: String,
    run: RunId,
    event: String,
    id: String,
    place: ScriptPlace,
}

struct Started {
    asked: Asked,
    start: Start,
    kept: Option<PathBuf>,
}

struct Going {
    started: Started,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Ran>,
}

struct Ready {
    folder: PathBuf,
    manifest: ScriptManifest,
    secrets: Vec<(String, String)>,
}

type On = BTreeSet<(String, ProjectId, Uuid)>;

pub(crate) struct Runner {
    parts: Parts,
    over: Option<On>,
    cursor: i64,
    pending: BTreeSet<RunId>,
    going: Vec<Going>,
}

fn on(settings: &SharedSettings) -> impl Iterator<Item = (&String, &FleetScript)> {
    settings.scripts.iter().filter(|(_, script)| script.on)
}

pub(crate) fn due<'a>(
    lines: &'a [PublicLine],
    script: &'a FleetScript,
    project: &'a ScriptProject,
) -> impl Iterator<Item = &'a PublicLine> {
    lines.iter().filter(move |line| {
        let name = line.payload.event.name();
        script.manifest.events.iter().any(|event| event == name)
            && project
                .since
                .get(name)
                .is_some_and(|since| line.ms >= *since)
    })
}

pub(crate) fn of_script(
    store: &Store,
    script: &str,
    run: &RunId,
) -> Result<Vec<(MachineId, ScriptRun)>, StoreError> {
    Ok(store
        .script_runs(run)?
        .into_iter()
        .filter(|held| held.record.script == script)
        .map(|held| (held.owner, held.record))
        .collect())
}

fn lines(
    store: &Store,
    run: &RunId,
    project: &str,
    address: &str,
) -> Result<Vec<PublicLine>, StoreError> {
    Ok(payloads(&store.run_lines(run)?, Place { project, address }))
}

impl Runner {
    pub(crate) fn new(parts: Parts) -> Self {
        Self {
            parts,
            over: None,
            cursor: 0,
            pending: BTreeSet::new(),
            going: Vec::new(),
        }
    }

    pub(crate) fn idle(&self) -> bool {
        self.going.is_empty()
    }

    pub(crate) fn cut_off(&self, now: EpochMs) -> Result<(), StoreError> {
        if let Err(error) = starts::cut_off(&self.parts.home, now) {
            tracing::warn!(%error, "the starts of scripts that were cut off cannot be marked");
        }
        let mut store = lock(&self.parts.store);
        for record in store.script_runs_running(self.parts.me)? {
            let running = record
                .entry
                .as_ref()
                .and_then(|entry| Some((entry.running.as_ref()?.event.clone(), entry.id)));
            let Some((event, entry)) = running else {
                continue;
            };
            let records = of_script(&store, &record.script, &record.run)?;
            let count = Standing(&records)
                .tries(entry, &event)
                .map_or(1, |tries| tries.count);
            let mut record = record;
            standing::failed(&mut record, &event, retry_at(now, count));
            drop(records);
            self.write(&mut store, record)?;
        }
        Ok(())
    }

    pub(crate) fn look(
        &mut self,
        now: EpochMs,
        acting: bool,
        stopped: bool,
    ) -> Result<(), StoreError> {
        let settings = lock(&self.parts.store).settings_shared()?;
        self.stop_unwanted(&settings, acting && !stopped);
        self.gather(now)?;
        if !acting {
            self.over = None;
            self.pending.clear();
            return Ok(());
        }
        self.find(&settings)?;
        if stopped {
            return Ok(());
        }
        let mut ready = BTreeMap::new();
        for run in self.pending.clone() {
            if let Some(project) = (self.parts.holds)(run.repo())
                && self.examine(&settings, &run, project, now, &mut ready)?
            {
                self.pending.remove(&run);
            }
        }
        Ok(())
    }

    pub(crate) fn halt(&self) {
        for going in &self.going {
            going.stop.store(true, Ordering::SeqCst);
        }
    }

    fn kept(&self, asked: &Asked) -> bool {
        let shelf = self.parts.home.join("scripts").join(&asked.script);
        shelf.join(&asked.digest).is_dir()
    }

    fn stop_unwanted(&self, settings: &SharedSettings, may_run: bool) {
        for going in &self.going {
            let asked = &going.started.asked;
            let wanted = may_run
                && (self.parts.holds)(asked.run.repo()) == Some(asked.project)
                && self.kept(asked)
                && settings.scripts.get(&asked.script).is_some_and(|script| {
                    script.on
                        && script.digest == asked.digest
                        && script
                            .projects
                            .get(&asked.project)
                            .is_some_and(|project| project.id == asked.entry)
                });
            if !wanted {
                going.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    fn gather(&mut self, now: EpochMs) -> Result<(), StoreError> {
        let mut index = 0;
        while index < self.going.len() {
            if self.going[index].thread.is_finished() {
                let going = self.going.swap_remove(index);
                self.ended(going, now)?;
            } else {
                index += 1;
            }
        }
        Ok(())
    }

    fn ended(&self, going: Going, now: EpochMs) -> Result<(), StoreError> {
        let ran = going.thread.join().unwrap_or_else(|_| not_started());
        self.concluded(&going.started, ran, going.stop.load(Ordering::SeqCst), now)
    }

    fn concluded(
        &self,
        started: &Started,
        ran: Ran,
        stopped: bool,
        now: EpochMs,
    ) -> Result<(), StoreError> {
        let Started { asked, start, kept } = started;
        let outcome = match &ran.answer {
            Ok(answer) => {
                Outcome::Answered(serde_json::to_value(answer).expect("an answer is JSON"))
            }
            Err(_) if stopped => Outcome::Stopped,
            Err(why) => Outcome::Failed(why.to_string()),
        };
        if let Some(path) = kept {
            let ended = Ended {
                at: now,
                outcome,
                log: ran.log,
            };
            if let Err(error) = starts::end(path, start, ended) {
                tracing::warn!(script = asked.script, %error, "how a script ended cannot be kept");
            }
        }
        let mut store = lock(&self.parts.store);
        let records = of_script(&store, &asked.script, &asked.run)?;
        let mut record = self.own(&records, asked);
        match ran.answer {
            Ok(answer) => standing::answers(&mut record, &asked.id, asked.place, answer),
            Err(_) if stopped => standing::did_not_count(&mut record, &asked.id),
            Err(why) => {
                let count = Standing(&records)
                    .tries(asked.entry, &asked.id)
                    .map_or(1, |tries| tries.count);
                if count >= TRIES {
                    standing::drops(&mut record, asked.dropped(why.to_string(), now));
                } else {
                    standing::failed(&mut record, &asked.id, retry_at(now, count));
                }
            }
        }
        self.write(&mut store, record)
    }

    fn own(&self, records: &[(MachineId, ScriptRun)], asked: &Asked) -> ScriptRun {
        records
            .iter()
            .find(|(owner, _)| *owner == self.parts.me)
            .map_or_else(
                || standing::blank(&asked.script, &asked.run),
                |(_, record)| record.clone(),
            )
    }

    fn write(&self, store: &mut Store, record: ScriptRun) -> Result<(), StoreError> {
        store
            .write_own_factory(self.parts.me, FactoryBody::ScriptRun(record))
            .map(drop)
    }

    fn find(&mut self, settings: &SharedSettings) -> Result<(), StoreError> {
        let now_on: On = on(settings)
            .flat_map(|(name, script)| {
                script
                    .projects
                    .iter()
                    .map(|(project, entry)| (name.clone(), *project, entry.id))
            })
            .collect();
        let store = lock(&self.parts.store);
        if self.over.as_ref() == Some(&now_on) {
            let (cursor, runs) = store.runs_with_a_line_after(self.cursor)?;
            self.cursor = cursor;
            self.pending.extend(runs);
            return Ok(());
        }
        let since = on(settings)
            .flat_map(|(_, script)| script.projects.values())
            .flat_map(|project| project.since.values())
            .min();
        let cursor = store.last_run_line()?;
        self.pending = match since {
            Some(since) => store.runs_with_a_line_from(EpochMs(*since))?,
            None => BTreeSet::new(),
        };
        self.cursor = cursor;
        self.over = Some(now_on);
        Ok(())
    }

    fn examine(
        &mut self,
        settings: &SharedSettings,
        run: &RunId,
        project: ProjectId,
        now: EpochMs,
        ready: &mut BTreeMap<String, Option<Arc<Ready>>>,
    ) -> Result<bool, StoreError> {
        let mut scripts = on(settings)
            .filter_map(|(name, script)| Some((name, script, script.projects.get(&project)?)))
            .peekable();
        if scripts.peek().is_none() {
            return Ok(true);
        }
        let named = settings.project(project).map_or("", |held| &held.name);
        let root = root(settings, self.parts.me, self.parts.port);
        let lines = lines(&lock(&self.parts.store), run, named, &root)?;
        let mut over = true;
        for (name, script, entry) in scripts {
            let Some(line) = self.next(&lines, name, script, entry, run, now)? else {
                continue;
            };
            over = false;
            if self.may_start(name, run) {
                let held = ready
                    .entry(name.clone())
                    .or_insert_with(|| self.ready(name, script).map(Arc::new))
                    .clone();
                if let Some(held) = held {
                    let asked = Asked {
                        script: name.clone(),
                        project,
                        entry: entry.id,
                        digest: script.digest.clone(),
                        run: run.clone(),
                        event: line.payload.event.name().to_owned(),
                        id: line.payload.id.clone(),
                        place: line.place,
                    };
                    self.start(asked, &held, script, line, now)?;
                }
            }
        }
        Ok(over)
    }

    fn next<'a>(
        &self,
        lines: &'a [PublicLine],
        name: &str,
        script: &FleetScript,
        entry: &ScriptProject,
        run: &RunId,
        now: EpochMs,
    ) -> Result<Option<&'a PublicLine>, StoreError> {
        let mut store = lock(&self.parts.store);
        let mut records = of_script(&store, name, run)?;
        let going = self
            .going
            .iter()
            .find(|going| going.started.asked.script == name && going.started.asked.run == *run)
            .map(|going| going.started.asked.id.as_str());
        for line in lines.iter().filter(|line| {
            due(std::slice::from_ref(line), script, entry)
                .next()
                .is_some()
        }) {
            let id = &line.payload.id;
            if Standing(&records).settled(id) {
                continue;
            }
            if going.is_some() {
                return Ok(Some(line));
            }
            let tries = Standing(&records).tries(entry.id, id);
            let reason = if tries.is_some_and(|tries| tries.count >= TRIES) {
                CUT_OFF
            } else if line.ms.saturating_add(DAY) <= now.0 {
                WAITED
            } else {
                return Ok(Some(line));
            };
            let mut record = records
                .iter()
                .find(|(owner, _)| *owner == self.parts.me)
                .map_or_else(|| standing::blank(name, run), |(_, held)| held.clone());
            standing::drops(
                &mut record,
                ScriptDrop {
                    id: id.clone(),
                    event: line.payload.event.name().to_owned(),
                    reason: reason.to_owned(),
                    at: now,
                },
            );
            self.write(&mut store, record)?;
            records = of_script(&store, name, run)?;
        }
        Ok(None)
    }

    fn may_start(&self, name: &str, run: &RunId) -> bool {
        let mut of_this = self
            .going
            .iter()
            .filter(|going| going.started.asked.script == name);
        of_this.clone().count() < AT_ONCE && !of_this.any(|going| going.started.asked.run == *run)
    }

    fn ready(&self, name: &str, script: &FleetScript) -> Option<Ready> {
        let copy = kept_on(&self.parts.home, &SCRIPTS)
            .ok()?
            .copies
            .into_iter()
            .find(|copy| copy.name == name && copy.digest == script.digest)?;
        let manifest: ScriptManifest = copy.read().ok()?;
        let secrets = manifest
            .secrets
            .iter()
            .map(|secret| {
                let value = self
                    .parts
                    .secrets
                    .get(&plugin_secret(name, secret))
                    .ok()??;
                Some((secret.clone(), value))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Ready {
            folder: copy.folder,
            manifest,
            secrets,
        })
    }

    fn start(
        &mut self,
        asked: Asked,
        ready: &Ready,
        script: &FleetScript,
        line: &PublicLine,
        now: EpochMs,
    ) -> Result<(), StoreError> {
        {
            let mut store = lock(&self.parts.store);
            let records = of_script(&store, &asked.script, &asked.run)?;
            let tries = Standing(&records).tries(asked.entry, &asked.id);
            if tries
                .and_then(|tries| tries.retry_at)
                .is_some_and(|at| at > now)
            {
                return Ok(());
            }
            let count = tries.map_or(0, |tries| tries.count) + 1;
            let mut record = self.own(&records, &asked);
            standing::starts(&mut record, asked.entry, &asked.id, count, now);
            self.write(&mut store, record)?;
        }
        let start = Start {
            version: ready.manifest.version.clone(),
            digest: asked.digest.clone(),
            run: asked.run.clone(),
            event: asked.event.clone(),
            event_id: asked.id.clone(),
            at: now,
            ended: None,
        };
        let kept = starts::begin(&self.parts.home, &asked.script, &start)
            .inspect_err(|error| {
                tracing::warn!(script = asked.script, %error, "a script's start cannot be kept");
            })
            .ok();
        let input = Input::Event {
            contract: SCRIPT_CONTRACT,
            event: line.payload.clone(),
            settings: values_for(script, &asked.project),
        };
        let ask = Ask {
            folder: ready.folder.clone(),
            manifest: ready.manifest.clone(),
            input: input.bytes(),
            secrets: ready.secrets.clone(),
            machine: Machine::here(),
            lock: lock_of(&self.parts.home, &asked.script, &asked.run),
        };
        let started = Started { asked, start, kept };
        let stop = Arc::new(AtomicBool::new(false));
        match self.spawn(ask, Arc::clone(&stop)) {
            Ok(thread) => {
                self.going.push(Going {
                    started,
                    stop,
                    thread,
                });
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "a script's thread cannot be started");
                self.concluded(&started, not_started(), false, now)
            }
        }
    }

    fn spawn(&self, ask: Ask, stop: Arc<AtomicBool>) -> io::Result<JoinHandle<Ran>> {
        let starter = Arc::clone(&self.parts.starter);
        thread::Builder::new()
            .name("a script".to_owned())
            .spawn(move || starter.start(&ask, &stop))
    }
}

impl Asked {
    fn dropped(&self, reason: String, at: EpochMs) -> ScriptDrop {
        ScriptDrop {
            id: self.id.clone(),
            event: self.event.clone(),
            reason,
            at,
        }
    }
}

fn not_started() -> Ran {
    Ran {
        answer: Err(Failure::NotStarted),
        log: String::new(),
    }
}

fn retry_at(now: EpochMs, count: u32) -> EpochMs {
    let wait = usize::try_from(count.saturating_sub(1))
        .ok()
        .and_then(|at| WAITS.get(at))
        .unwrap_or(&WAITS[WAITS.len() - 1]);
    EpochMs(now.0.saturating_add(*wait))
}

pub(crate) fn root(settings: &SharedSettings, me: MachineId, port: u16) -> String {
    settings.machine(me).map_or_else(
        || format!("http://localhost:{port}/"),
        |machine| format!("http://{}:{port}/", host(&machine.address)),
    )
}

#[cfg(test)]
mod tests;
