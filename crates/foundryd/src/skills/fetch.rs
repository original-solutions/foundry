use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use foundry_proto::ids::MachineId;
use foundry_proto::settings::{SharedSettings, Skill};
use futures::future::BoxFuture;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::attention::{Fleet, Item, Kind, Source};
use crate::lock::lock;
use crate::skills::bundle;
use crate::store::Store;
use crate::sync::{Peers, on_store};

pub const TICK: Duration = Duration::from_secs(15);
pub const CALL_LIMIT: Duration = Duration::from_secs(20);
pub const CHUNK: u64 = 2 * 1024 * 1024;
pub const BACKGROUND: usize = 4;
pub const LOOK: Duration = Duration::from_secs(1);

const PATH: &str = "/api/skills/bundle";

#[derive(Debug, PartialEq, Eq)]
pub enum Chunk {
    Bytes(Vec<u8>),
    NotHeld,
    Failed(String),
}

pub trait Chunks: Send + Sync + 'static {
    fn chunk(&self, peer: MachineId, digest: &str, from: u64, len: u64) -> BoxFuture<'_, Chunk>;
}

impl Chunks for Peers {
    fn chunk(&self, peer: MachineId, digest: &str, from: u64, len: u64) -> BoxFuture<'_, Chunk> {
        let asked = serde_json::json!({ "digest": digest, "from": from, "len": len }).to_string();
        Box::pin(async move {
            match self
                .call(peer, PATH, Some("application/json"), asked.as_bytes())
                .await
            {
                Ok(answer) if answer.status == 200 => Chunk::Bytes(answer.body.to_vec()),
                Ok(answer) if answer.status == 404 => Chunk::NotHeld,
                Ok(answer) => Chunk::Failed(format!("it answered {}", answer.status)),
                Err(e) => Chunk::Failed(e.to_string()),
            }
        })
    }
}

enum Miss {
    Peer(String),
    Local(String),
}

#[derive(Default)]
struct State {
    waiting: BTreeMap<String, usize>,
    wanted: BTreeSet<String>,
    given_up: BTreeSet<String>,
    running: BTreeMap<String, bool>,
    warned: BTreeMap<String, String>,
    tried: BTreeMap<String, Instant>,
}

impl State {
    fn first(&self, digest: &str) -> bool {
        self.waiting.contains_key(digest) || self.wanted.contains(digest)
    }

    fn background(&self) -> usize {
        self.running
            .values()
            .filter(|background| **background)
            .count()
    }
}

pub struct Fetcher {
    me: MachineId,
    data_dir: PathBuf,
    store: Arc<Mutex<Store>>,
    chunks: Arc<dyn Chunks>,
    state: Mutex<State>,
    wake: Notify,
    landed: watch::Sender<u64>,
}

struct Waiting<'a> {
    state: &'a Mutex<State>,
    digests: Vec<String>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = lock(self.state);
        for digest in &self.digests {
            if let Some(count) = state.waiting.get_mut(digest) {
                *count -= 1;
                if *count == 0 {
                    state.waiting.remove(digest);
                }
            }
        }
    }
}

struct Running {
    fetcher: Arc<Fetcher>,
    digest: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        lock(&self.fetcher.state).running.remove(&self.digest);
    }
}

impl Fetcher {
    pub fn new(
        me: MachineId,
        data_dir: PathBuf,
        store: Arc<Mutex<Store>>,
        chunks: Arc<dyn Chunks>,
    ) -> Self {
        Self {
            me,
            data_dir,
            store,
            chunks,
            state: Mutex::default(),
            wake: Notify::new(),
            landed: watch::Sender::new(0),
        }
    }

    pub async fn run(self: Arc<Self>) {
        loop {
            self.tick().await;
            tokio::select! {
                () = sleep(TICK) => {}
                () = self.wake.notified() => {}
            }
        }
    }

    pub async fn wait(&self, digests: &[String], deadline: Instant) {
        let mut landed = self.landed.subscribe();
        let missing = self.unheld(digests.to_vec()).await;
        if missing.is_empty() {
            return;
        }
        let _waiting = {
            let mut state = lock(&self.state);
            for digest in &missing {
                *state.waiting.entry(digest.clone()).or_default() += 1;
            }
            Waiting {
                state: &self.state,
                digests: missing.clone(),
            }
        };
        self.wake.notify_one();
        loop {
            if self.unheld(missing.clone()).await.is_empty() {
                return;
            }
            tokio::select! {
                changed = landed.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                () = sleep(LOOK) => {}
                () = sleep_until(deadline) => break,
            }
        }
        let gone = self.unheld(missing).await;
        lock(&self.state).given_up.extend(gone);
    }

    async fn unheld(&self, digests: Vec<String>) -> Vec<String> {
        let (data_dir, asked) = (self.data_dir.clone(), digests.clone());
        tokio::task::spawn_blocking(move || {
            asked
                .into_iter()
                .filter(|digest| !held(&data_dir, digest))
                .collect()
        })
        .await
        .unwrap_or(digests)
    }

    pub fn want(&self, digests: &[String]) {
        {
            let mut state = lock(&self.state);
            for digest in digests {
                state.wanted.insert(digest.clone());
                state.given_up.insert(digest.clone());
            }
        }
        self.wake.notify_one();
    }

    fn holds(&self, digest: &str) -> bool {
        held(&self.data_dir, digest)
    }

    async fn tick(self: &Arc<Self>) {
        let settings = match on_store(&self.store, |store| store.settings()).await {
            Ok(settings) => settings,
            Err(e) => {
                tracing::warn!("skills: cannot read the settings to fetch bundles: {e}");
                return;
            }
        };
        let asked: BTreeSet<String> = {
            let state = lock(&self.state);
            state.given_up.union(&state.wanted).cloned().collect()
        };
        let scan = {
            let (data_dir, settings) = (self.data_dir.clone(), settings.clone());
            tokio::task::spawn_blocking(move || tidy(&data_dir, &settings, asked)).await
        };
        let (missing, held) = match scan {
            Ok(scan) => scan,
            Err(e) => {
                tracing::warn!("skills: the scan for missing bundles failed: {e}");
                return;
            }
        };
        let peers = peers(&settings, self.me);
        let mut state = lock(&self.state);
        state.given_up.retain(|digest| !held.contains(digest));
        state
            .warned
            .retain(|digest, _| missing.contains_key(digest));
        state.tried.retain(|digest, _| missing.contains_key(digest));
        let promoted: Vec<String> = state
            .running
            .iter()
            .filter(|(digest, background)| **background && state.first(digest))
            .map(|(digest, _)| digest.clone())
            .collect();
        for digest in promoted {
            state.running.insert(digest, false);
        }
        let (first, mut rest): (Vec<&Skill>, Vec<&Skill>) = missing
            .values()
            .filter(|skill| !state.running.contains_key(&skill.digest))
            .partition(|skill| state.first(&skill.digest));
        for skill in first {
            self.start(&mut state, skill.clone(), peers.clone(), false);
        }
        rest.sort_by_key(|skill| state.tried.get(&skill.digest).copied());
        for skill in rest {
            if state.background() >= BACKGROUND {
                break;
            }
            self.start(&mut state, skill.clone(), peers.clone(), true);
        }
        state
            .wanted
            .retain(|digest| !missing.contains_key(digest) && !held.contains(digest));
    }

    fn start(
        self: &Arc<Self>,
        state: &mut State,
        skill: Skill,
        peers: Vec<MachineId>,
        background: bool,
    ) {
        state.running.insert(skill.digest.clone(), background);
        state.tried.insert(skill.digest.clone(), Instant::now());
        let running = Running {
            fetcher: Arc::clone(self),
            digest: skill.digest.clone(),
        };
        tokio::spawn(async move {
            let fetcher = Arc::clone(&running.fetcher);
            let landed = fetcher.fetch(&skill, &peers).await;
            drop(running);
            if landed {
                fetcher.landed.send_modify(|count| *count += 1);
                fetcher.wake.notify_one();
            }
        });
    }

    async fn fetch(&self, skill: &Skill, peers: &[MachineId]) -> bool {
        let (data_dir, digest) = (self.data_dir.clone(), skill.digest.clone());
        let ready = tokio::task::spawn_blocking(move || {
            if held(&data_dir, &digest) {
                return Ok(true);
            }
            bundle::make_dir(&data_dir).map(|()| false)
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match ready {
            Ok(true) => return true,
            Ok(false) => {}
            Err(e) => {
                let dir = bundle::dir(&self.data_dir);
                self.warn(skill, format!("cannot make {}: {e}", dir.display()));
                return false;
            }
        }
        let mut reasons = Vec::new();
        for &peer in peers {
            match self.fetch_from(peer, skill).await {
                Ok(()) => {
                    tracing::info!(
                        "skills: fetched {} ({}) from {peer}",
                        skill.name,
                        skill.digest
                    );
                    lock(&self.state).warned.remove(&skill.digest);
                    return true;
                }
                Err(Miss::Local(why)) => {
                    self.warn(skill, why);
                    return false;
                }
                Err(Miss::Peer(why)) => {
                    tracing::debug!(
                        "skills: {} ({}) not fetched from {peer}: {why}",
                        skill.name,
                        skill.digest
                    );
                    reasons.push(format!("{peer}: {why}"));
                }
            }
        }
        let why = if reasons.is_empty() {
            "no other machine is listed".to_owned()
        } else {
            reasons.join("; ")
        };
        self.warn(skill, format!("no peer gave it ({why})"));
        false
    }

    fn warn(&self, skill: &Skill, why: String) {
        let last = lock(&self.state)
            .warned
            .insert(skill.digest.clone(), why.clone());
        if last.as_ref() != Some(&why) {
            tracing::warn!(
                "skills: cannot fetch {} ({}): {why}",
                skill.name,
                skill.digest
            );
        }
    }

    async fn fetch_from(&self, peer: MachineId, skill: &Skill) -> Result<(), Miss> {
        let data_dir = self.data_dir.clone();
        let part = bundle::part(&data_dir, &skill.digest);
        let settled = match self.download(peer, skill, &part).await {
            Ok(()) => {
                let (part, digest) = (part.clone(), skill.digest.clone());
                tokio::task::spawn_blocking(move || bundle::settle(&data_dir, &part, &digest))
                    .await
                    .map_err(|e| Miss::Local(format!("cannot store the bundle: {e}")))
                    .and_then(|settled| {
                        settled.map_err(|e| match e.kind() {
                            std::io::ErrorKind::InvalidData => Miss::Peer(e.to_string()),
                            _ => Miss::Local(format!(
                                "cannot store the bundle in {}: {}",
                                bundle::dir(&self.data_dir).display(),
                                e
                            )),
                        })
                    })
            }
            Err(miss) => Err(miss),
        };
        if settled.is_err() {
            if let Err(e) = tokio::fs::remove_file(&part).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("skills: cannot remove {}: {e}", part.display());
            }
            if self.unheld(vec![skill.digest.clone()]).await.is_empty() {
                return Ok(());
            }
        }
        settled
    }

    async fn download(&self, peer: MachineId, skill: &Skill, part: &Path) -> Result<(), Miss> {
        let most = skill
            .size
            .saturating_add(1024u64.saturating_mul(u64::from(skill.files) + 1));
        let dir = bundle::dir(&self.data_dir);
        let local =
            |e: std::io::Error| Miss::Local(format!("cannot write in {}: {e}", dir.display()));
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(part)
            .await
            .map_err(local)?;
        let mut from = 0u64;
        loop {
            let answer = timeout(
                CALL_LIMIT,
                self.chunks.chunk(peer, &skill.digest, from, CHUNK),
            )
            .await
            .map_err(|_| {
                Miss::Peer(format!("no answer within {} seconds", CALL_LIMIT.as_secs()))
            })?;
            let bytes = match answer {
                Chunk::Bytes(bytes) => bytes,
                Chunk::NotHeld => return Err(Miss::Peer("it does not hold the bundle".to_owned())),
                Chunk::Failed(why) => return Err(Miss::Peer(why)),
            };
            let len = bytes.len() as u64;
            if len > CHUNK {
                return Err(Miss::Peer(format!(
                    "it sent {len} bytes when asked for {CHUNK}"
                )));
            }
            from = from.saturating_add(len);
            if from > most {
                return Err(Miss::Peer(format!(
                    "it sent more than {most} bytes, more than the bundle can be"
                )));
            }
            file.write_all(&bytes).await.map_err(local)?;
            if len < CHUNK {
                break;
            }
        }
        file.sync_all().await.map_err(local)
    }
}

impl Source for Fetcher {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        let given_up = lock(&self.state).given_up.clone();
        if given_up.is_empty() {
            return Vec::new();
        }
        let machine = fleet.name(fleet.me);
        fleet
            .settings
            .skills
            .values()
            .filter(|skill| given_up.contains(&skill.digest) && !self.holds(&skill.digest))
            .map(|skill| {
                fleet.item(
                    Kind::SkillMissing,
                    skill.id,
                    fleet.me,
                    format!(
                        "{} isn't on {machine} yet; a session started without it.",
                        skill.name
                    ),
                    "Wake a machine that has it, or upload it again.".to_owned(),
                )
            })
            .collect()
    }
}

fn held(data_dir: &Path, digest: &str) -> bool {
    bundle::is_digest(digest) && bundle::path(data_dir, digest).is_file()
}

fn tidy(
    data_dir: &Path,
    settings: &SharedSettings,
    asked: BTreeSet<String>,
) -> (BTreeMap<String, Skill>, BTreeSet<String>) {
    if settings.seq > 0
        && let Err(e) = bundle::cleanup(data_dir, settings, SystemTime::now())
    {
        tracing::warn!("skills: cannot clean up the bundles: {e}");
    }
    let mut missing = BTreeMap::new();
    for skill in settings.skills.values() {
        if bundle::is_digest(&skill.digest) && !held(data_dir, &skill.digest) {
            missing
                .entry(skill.digest.clone())
                .or_insert_with(|| skill.clone());
        }
    }
    let held = asked
        .into_iter()
        .filter(|digest| held(data_dir, digest))
        .collect();
    (missing, held)
}

fn peers(settings: &SharedSettings, me: MachineId) -> Vec<MachineId> {
    let mut order: Vec<MachineId> = Vec::new();
    let listed = settings.machines.iter().map(|machine| machine.id);
    for id in settings.priority.iter().copied().chain(listed) {
        if id != me && !order.contains(&id) {
            order.push(id);
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, SkillId};
    use foundry_proto::settings::{Machine, SharedSettings, Skill};
    use futures::future::BoxFuture;
    use tempfile::TempDir;
    use tokio::task::JoinHandle;
    use tokio::time::{Instant, sleep};

    use super::{BACKGROUND, CALL_LIMIT, CHUNK, Chunk, Chunks, Fetcher, TICK};
    use crate::attention::{Fleet, Item, Kind, Source as _};
    use crate::lock::lock;
    use crate::skills::bundle;
    use crate::store::Store;
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(30);

    #[derive(Clone)]
    enum Act {
        Serve(Vec<u8>),
        NotHeld,
        Fail,
        Stall,
        Endless,
        Oversize,
        Lands(PathBuf, Vec<u8>),
        After(Vec<u8>, Box<Act>),
    }

    #[derive(Default)]
    struct Fake {
        acts: Mutex<BTreeMap<(MachineId, String), Act>>,
        calls: Mutex<Vec<(MachineId, String, u64)>>,
    }

    impl Fake {
        fn set(&self, peer: MachineId, digest: &str, act: Act) {
            lock(&self.acts).insert((peer, digest.to_owned()), act);
        }

        fn froms(&self, peer: MachineId, digest: &str) -> Vec<u64> {
            lock(&self.calls)
                .iter()
                .filter(|(p, d, _)| *p == peer && d == digest)
                .map(|(_, _, from)| *from)
                .collect()
        }

        fn calls_of(&self, digest: &str) -> usize {
            lock(&self.calls)
                .iter()
                .filter(|(_, d, _)| d == digest)
                .count()
        }

        fn asked(&self) -> BTreeSet<String> {
            lock(&self.calls)
                .iter()
                .map(|(_, d, _)| d.clone())
                .collect()
        }
    }

    fn answer(act: Act, from: u64, len: u64) -> BoxFuture<'static, Chunk> {
        Box::pin(async move {
            match act {
                Act::Serve(bytes) => {
                    let start = usize::try_from(from).unwrap().min(bytes.len());
                    let end = (start + usize::try_from(len).unwrap()).min(bytes.len());
                    Chunk::Bytes(bytes[start..end].to_vec())
                }
                Act::NotHeld => Chunk::NotHeld,
                Act::Fail => Chunk::Failed("the link went down".to_owned()),
                Act::Stall => std::future::pending().await,
                Act::Endless => Chunk::Bytes(vec![7; usize::try_from(len).unwrap()]),
                Act::Oversize => Chunk::Bytes(vec![7; usize::try_from(len).unwrap() + 1]),
                Act::Lands(data_dir, tar) => {
                    bundle::store(&data_dir, &sha256(&tar), &tar).unwrap();
                    Chunk::Bytes(b"not the bundle".to_vec())
                }
                Act::After(bytes, _) if from == 0 => answer(Act::Serve(bytes), from, len).await,
                Act::After(_, then) => answer(*then, from, len).await,
            }
        })
    }

    impl Chunks for Fake {
        fn chunk(
            &self,
            peer: MachineId,
            digest: &str,
            from: u64,
            len: u64,
        ) -> BoxFuture<'_, Chunk> {
            lock(&self.calls).push((peer, digest.to_owned(), from));
            let act = lock(&self.acts)
                .get(&(peer, digest.to_owned()))
                .cloned()
                .unwrap_or(Act::NotHeld);
            answer(act, from, len)
        }
    }

    fn sha256(bytes: &[u8]) -> String {
        Hex::of(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref()).to_string()
    }

    fn bytes(seed: u8, len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| seed.wrapping_add(u8::try_from(i % 251).unwrap()))
            .collect()
    }

    fn skill(name: &str, tar: &[u8]) -> Skill {
        Skill {
            id: SkillId::random(),
            name: name.to_owned(),
            description: "Checks the weekly dependency bumps.".to_owned(),
            digest: sha256(tar),
            size: tar.len() as u64,
            files: 1,
        }
    }

    struct Rig {
        me: MachineId,
        near: MachineId,
        far: MachineId,
        data: TempDir,
        store: Arc<Mutex<Store>>,
        fake: Arc<Fake>,
        fetcher: Arc<Fetcher>,
        running: Option<JoinHandle<()>>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            if let Some(running) = self.running.take() {
                running.abort();
            }
        }
    }

    impl Rig {
        fn new(skills: &[Skill]) -> Self {
            let (me, near, far) = (
                MachineId::random(),
                MachineId::random(),
                MachineId::random(),
            );
            let settings = SharedSettings {
                seq: 1,
                machines: [(me, "mac"), (near, "vps"), (far, "box")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (id, name))| Machine {
                        id,
                        name: name.to_owned(),
                        address: format!("100.64.0.{}", i + 1),
                        key: Hex::default(),
                    })
                    .collect(),
                priority: vec![me, near, far],
                skills: skills.iter().map(|s| (s.id, s.clone())).collect(),
                ..SharedSettings::default()
            };
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            assert!(store.apply_settings(settings).unwrap());
            let store = Arc::new(Mutex::new(store));
            let fake = Arc::new(Fake::default());
            let fetcher = Arc::new(Fetcher::new(
                me,
                data.path().to_owned(),
                store.clone(),
                fake.clone(),
            ));
            Self {
                me,
                near,
                far,
                data,
                store,
                fake,
                fetcher,
                running: None,
            }
        }

        fn run(mut self) -> Self {
            self.running = Some(tokio::spawn(Arc::clone(&self.fetcher).run()));
            self
        }

        fn held(&self, skill: &Skill) -> Option<Vec<u8>> {
            std::fs::read(bundle::path(self.data.path(), &skill.digest)).ok()
        }

        fn parts(&self) -> Vec<PathBuf> {
            let Ok(entries) = std::fs::read_dir(bundle::dir(self.data.path())) else {
                return Vec::new();
            };
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|e| e == "part"))
                .collect()
        }

        fn settings(&self) -> SharedSettings {
            lock(&self.store).settings().unwrap()
        }

        fn remove(&self, id: SkillId) {
            let mut settings = self.settings();
            settings.skills.remove(&id);
            settings.seq += 1;
            assert!(lock(&self.store).apply_settings(settings).unwrap());
        }

        fn items(&self) -> Vec<Item> {
            let fleet = Fleet {
                me: self.me,
                records: Vec::new(),
                settings: self.settings(),
                online: BTreeSet::from([self.me]),
            };
            self.fetcher.items(&fleet)
        }

        async fn wait(&self, skills: &[&Skill]) {
            let digests: Vec<String> = skills.iter().map(|s| s.digest.clone()).collect();
            self.fetcher.wait(&digests, Instant::now() + WAIT).await;
        }

        async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + WAIT;
            while !done(self) {
                assert!(Instant::now() < deadline, "{what}");
                sleep(Duration::from_millis(10)).await;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn chunks_are_put_together_in_order_and_a_short_chunk_ends_the_bundle() {
        let tar = bytes(1, 2 * CHUNK as usize + 100);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(tar.clone()));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(
            rig.fake.froms(rig.near, &weekly.digest),
            [0, CHUNK, 2 * CHUNK]
        );
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
        let mode = std::fs::metadata(bundle::path(rig.data.path(), &weekly.digest))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_of_an_exact_multiple_of_the_chunk_ends_on_an_empty_chunk() {
        let tar = bytes(2, 2 * CHUNK as usize);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(tar.clone()));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(
            rig.fake.froms(rig.near, &weekly.digest),
            [0, CHUNK, 2 * CHUNK]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_404_a_failed_call_or_a_call_past_20_seconds_moves_to_the_next_peer_from_offset_0() {
        for then in [Act::NotHeld, Act::Fail, Act::Stall] {
            let tar = bytes(3, CHUNK as usize + 10);
            let weekly = skill("weekly-deps", &tar);
            let rig = Rig::new(std::slice::from_ref(&weekly)).run();
            let first = tar[..CHUNK as usize].to_vec();
            let stalls = matches!(then, Act::Stall);
            rig.fake
                .set(rig.near, &weekly.digest, Act::After(first, Box::new(then)));
            rig.fake
                .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
            let started = Instant::now();

            rig.wait(&[&weekly]).await;

            assert_eq!(rig.held(&weekly), Some(tar));
            assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0, CHUNK]);
            assert_eq!(rig.fake.froms(rig.far, &weekly.digest), [0, CHUNK]);
            assert!(rig.parts().is_empty(), "{:?}", rig.parts());
            if stalls {
                assert_eq!(started.elapsed(), Duration::from_secs(20));
            } else {
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "{:?}",
                    started.elapsed()
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_mismatch_deletes_the_part_and_moves_to_the_next_peer() {
        let tar = bytes(4, 3000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(bytes(5, 3000)));

        rig.wait(&[&weekly]).await;
        rig.until("the last try's part to be removed", |rig| {
            rig.parts().is_empty()
        })
        .await;

        assert_eq!(rig.held(&weekly), None);

        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_sends_more_than_the_bundle_can_be_is_stopped() {
        let tar = bytes(6, 5 * 1024 * 1024);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake.set(rig.near, &weekly.digest, Act::Endless);

        rig.wait(&[&weekly]).await;
        rig.until("the last try's part to be removed", |rig| {
            rig.parts().is_empty()
        })
        .await;

        assert_eq!(rig.held(&weekly), None);
        let first = rig.fake.froms(rig.near, &weekly.digest);
        assert_eq!(first[..3], [0, CHUNK, 2 * CHUNK], "{first:?}");
        assert!(first.chunks(3).all(|tick| tick == [0, CHUNK, 2 * CHUNK]));

        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_sends_more_than_it_was_asked_for_is_passed_over_for_the_next() {
        let tar = bytes(19, 5 * 1024 * 1024);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake.set(rig.near, &weekly.digest, Act::Oversize);
        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0]);
        assert_eq!(
            rig.fake.froms(rig.far, &weekly.digest),
            [0, CHUNK, 2 * CHUNK]
        );
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_listed_but_not_in_the_priority_is_asked_after_those_in_it_and_this_one_never()
     {
        let tar = bytes(22, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        let mut settings = rig.settings();
        settings.priority = vec![rig.near];
        settings.seq += 1;
        assert!(lock(&rig.store).apply_settings(settings).unwrap());
        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        rig.fake
            .set(rig.me, &weekly.digest, Act::Serve(tar.clone()));
        let rig = rig.run();

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0]);
        assert_eq!(rig.fake.froms(rig.far, &weekly.digest), [0]);
        assert_eq!(rig.fake.froms(rig.me, &weekly.digest), Vec::<u64>::new());
        let order: Vec<MachineId> = lock(&rig.fake.calls).iter().map(|(p, _, _)| *p).collect();
        assert_eq!(order, [rig.near, rig.far]);
    }

    #[tokio::test(start_paused = true)]
    async fn bundles_no_peer_gives_do_not_keep_the_background_slots_from_the_rest() {
        let tars: Vec<Vec<u8>> = (0..6).map(|n| bytes(30 + n, 1000)).collect();
        let mut skills: Vec<(Skill, Vec<u8>)> = tars
            .into_iter()
            .enumerate()
            .map(|(n, tar)| (skill(&format!("skill-{n}"), &tar), tar))
            .collect();
        skills.sort_by(|(a, _), (b, _)| a.digest.cmp(&b.digest));
        let live: Vec<Skill> = skills.iter().map(|(skill, _)| skill.clone()).collect();
        let rig = Rig::new(&live);
        for (skill, tar) in &skills[BACKGROUND..] {
            rig.fake
                .set(rig.near, &skill.digest, Act::Serve(tar.clone()));
        }
        let rig = rig.run();

        rig.until("the bundles a peer gives arrive", |rig| {
            skills[BACKGROUND..]
                .iter()
                .all(|(skill, _)| rig.held(skill).is_some())
        })
        .await;
        for (skill, tar) in &skills[BACKGROUND..] {
            assert_eq!(rig.held(skill).as_ref(), Some(tar));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiter_returns_soon_after_its_bundle_is_stored_by_an_upload() {
        let tar = bytes(23, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        let upload = {
            let (data, digest, tar) = (
                rig.data.path().to_owned(),
                weekly.digest.clone(),
                tar.clone(),
            );
            tokio::spawn(async move {
                sleep(Duration::from_secs(5)).await;
                bundle::store(&data, &digest, &tar).unwrap();
            })
        };
        let started = Instant::now();

        rig.wait(&[&weekly]).await;

        let took = started.elapsed();
        assert!(took < Duration::from_secs(7), "{took:?}");
        assert_eq!(rig.held(&weekly), Some(tar));
        upload.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_stored_by_an_upload_while_a_peer_failed_asks_no_other_peer() {
        let tar = bytes(25, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        rig.fake.set(
            rig.near,
            &weekly.digest,
            Act::Lands(rig.data.path().to_owned(), tar.clone()),
        );
        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        let rig = rig.run();

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0]);
        assert_eq!(rig.fake.froms(rig.far, &weekly.digest), Vec::<u64>::new());
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    fn five() -> (Vec<Skill>, Vec<Vec<u8>>) {
        let tars: Vec<Vec<u8>> = (0..5).map(|n| bytes(10 + n, 1000)).collect();
        let skills = tars
            .iter()
            .enumerate()
            .map(|(n, tar)| skill(&format!("skill-{n}"), tar))
            .collect();
        (skills, tars)
    }

    fn stall(rig: &Rig, skill: &Skill) {
        rig.fake.set(rig.near, &skill.digest, Act::Stall);
        rig.fake.set(rig.far, &skill.digest, Act::Stall);
    }

    async fn four_stalled(rig: &Rig, skills: &[Skill], tars: &[Vec<u8>]) -> usize {
        for skill in skills {
            stall(rig, skill);
        }
        rig.until("four background fetches start", |rig| {
            rig.fake.asked().len() == 4
        })
        .await;
        sleep(TICK + Duration::from_secs(1)).await;
        assert_eq!(rig.fake.asked().len(), 4, "the limit is four");
        let left = skills
            .iter()
            .position(|s| !rig.fake.asked().contains(&s.digest))
            .unwrap();
        rig.fake.set(
            rig.near,
            &skills[left].digest,
            Act::Serve(tars[left].clone()),
        );
        left
    }

    #[tokio::test(start_paused = true)]
    async fn a_launch_requested_digest_arrives_while_four_background_fetches_stall() {
        let (skills, tars) = five();
        let rig = Rig::new(&skills).run();
        let left = four_stalled(&rig, &skills, &tars).await;
        let started = Instant::now();

        rig.wait(&[&skills[left]]).await;

        assert_eq!(rig.held(&skills[left]), Some(tars[left].clone()));
        assert!(started.elapsed() < Duration::from_secs(1));
        for (n, skill) in skills.iter().enumerate() {
            if n != left {
                assert_eq!(rig.fake.calls_of(&skill.digest), 1, "{}", skill.name);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_launch_waiting_on_a_digest_a_stalled_background_fetch_holds_frees_that_slot() {
        let (skills, tars) = five();
        let rig = Rig::new(&skills).run();
        let left = four_stalled(&rig, &skills, &tars).await;
        let stalled = (0..skills.len()).find(|n| *n != left).unwrap();
        let target = [skills[stalled].digest.clone()];
        let started = Instant::now();

        let ((), freed) = tokio::join!(rig.fetcher.wait(&target, started + CALL_LIMIT), async {
            rig.until("the fifth digest starts in the freed slot", |rig| {
                rig.held(&skills[left]).is_some()
            })
            .await;
            started.elapsed()
        });

        assert!(freed < Duration::from_secs(1), "{freed:?}");
        assert_eq!(rig.held(&skills[left]), Some(tars[left].clone()));
        assert!(
            lock(&rig.fetcher.state)
                .running
                .contains_key(&skills[stalled].digest)
        );
        assert_eq!(rig.fake.calls_of(&skills[stalled].digest), 2);
        assert_eq!(rig.held(&skills[stalled]), None);
        let ids: Vec<String> = rig.items().into_iter().map(|item| item.id).collect();
        assert_eq!(ids, [format!("skill_missing:{}", skills[stalled].id)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_whose_waiter_gave_up_goes_back_under_the_background_limit() {
        let (skills, _) = five();
        let rig = Rig::new(&skills).run();
        for skill in &skills {
            stall(&rig, skill);
        }
        rig.until("four background fetches start", |rig| {
            rig.fake.asked().len() == 4
        })
        .await;
        let left = skills
            .iter()
            .find(|s| !rig.fake.asked().contains(&s.digest))
            .unwrap();
        let running = |rig: &Rig| lock(&rig.fetcher.state).running.len();

        rig.fetcher
            .wait(
                std::slice::from_ref(&left.digest),
                Instant::now() + Duration::from_secs(5),
            )
            .await;
        sleep(2 * CALL_LIMIT).await;
        assert!(!lock(&rig.fetcher.state).running.contains_key(&left.digest));

        let mut most = 0;
        for _ in 0..(8 * TICK.as_millis() / 100) {
            most = most.max(running(&rig));
            sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(most, BACKGROUND);
        assert!(rig.fake.calls_of(&left.digest) > 2);
    }

    #[tokio::test(start_paused = true)]
    async fn want_returns_at_once_puts_its_digest_first_and_counts_it_as_given_up() {
        let (skills, tars) = five();
        let rig = Rig::new(&skills).run();
        let left = four_stalled(&rig, &skills, &tars).await;
        stall(&rig, &skills[left]);
        let started = Instant::now();

        rig.fetcher.want(&[skills[left].digest.clone()]);

        assert_eq!(started.elapsed(), Duration::ZERO);
        let ids: Vec<String> = rig.items().into_iter().map(|item| item.id).collect();
        assert_eq!(ids, [format!("skill_missing:{}", skills[left].id)]);
        rig.until("the wanted digest starts", |rig| {
            rig.fake.calls_of(&skills[left].digest) == 1
        })
        .await;
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn two_waiters_share_one_fetch_and_each_returns_at_its_own_deadline() {
        let tar = bytes(7, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Arc::new(Rig::new(std::slice::from_ref(&weekly)).run());
        rig.fake.set(rig.near, &weekly.digest, Act::Stall);
        rig.fake.set(rig.far, &weekly.digest, Act::Stall);
        let started = Instant::now();
        let waiter = |after: u64| {
            let (rig, digest) = (rig.clone(), weekly.digest.clone());
            tokio::spawn(async move {
                rig.fetcher
                    .wait(&[digest], started + Duration::from_secs(after))
                    .await;
                started.elapsed()
            })
        };
        let (short, long) = (waiter(5), waiter(10));

        assert_eq!(short.await.unwrap(), Duration::from_secs(5));
        assert_eq!(long.await.unwrap(), Duration::from_secs(10));
        assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0]);
        assert_eq!(rig.fake.calls_of(&weekly.digest), 1);
        assert_eq!(rig.held(&weekly), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_digest_is_tried_again_on_the_next_tick() {
        let tar = bytes(8, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.until("the first tick asks both peers", |rig| {
            rig.fake.calls_of(&weekly.digest) == 2
        })
        .await;
        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));

        sleep(TICK - Duration::from_secs(1)).await;
        assert_eq!(rig.fake.calls_of(&weekly.digest), 2);
        assert_eq!(rig.held(&weekly), None);

        sleep(Duration::from_secs(2)).await;
        rig.until("the next tick fetches it", |rig| {
            rig.held(&weekly).is_some()
        })
        .await;
        assert_eq!(rig.held(&weekly), Some(tar));
    }

    #[tokio::test(start_paused = true)]
    async fn each_tick_cleans_up_the_bundles_no_skill_names() {
        let rig = Rig::new(&[]).run();
        sleep(Duration::from_secs(1)).await;
        let unnamed = bundle::path(rig.data.path(), &sha256(b"gone"));
        bundle::make_dir(rig.data.path()).unwrap();
        std::fs::write(&unnamed, b"gone").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&unnamed)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();

        sleep(TICK - Duration::from_secs(2)).await;
        assert!(unnamed.exists());

        sleep(Duration::from_secs(2)).await;
        rig.until("the next tick removes it", |_| !unnamed.exists())
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_bundle_is_cleaned_up_before_the_first_settings_arrive() {
        let data = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        assert_eq!(lock(&store).settings().unwrap().seq, 0);
        let fetcher = Arc::new(Fetcher::new(
            MachineId::random(),
            data.path().to_owned(),
            store.clone(),
            Arc::new(Fake::default()),
        ));
        bundle::make_dir(data.path()).unwrap();
        let old = bundle::path(data.path(), &sha256(b"old"));
        std::fs::write(&old, b"old").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
        let running = tokio::spawn(Arc::clone(&fetcher).run());

        sleep(2 * TICK + Duration::from_secs(1)).await;
        assert!(old.exists());

        assert!(
            lock(&store)
                .apply_settings(SharedSettings {
                    seq: 1,
                    ..SharedSettings::default()
                })
                .unwrap()
        );
        let deadline = Instant::now() + WAIT;
        while old.exists() {
            assert!(
                Instant::now() < deadline,
                "the first tick with settings removes it"
            );
            sleep(Duration::from_millis(10)).await;
        }
        running.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_whose_digest_is_not_hex_is_never_asked_for_or_written() {
        let tar = bytes(24, 1000);
        let mut odd = skill("weekly-deps", &tar);
        odd.digest = format!("../{}", "a".repeat(61));
        let rig = Rig::new(std::slice::from_ref(&odd));
        rig.fake.set(rig.near, &odd.digest, Act::Serve(tar.clone()));
        rig.fake.set(rig.far, &odd.digest, Act::Serve(tar));
        let rig = rig.run();

        rig.fetcher.want(std::slice::from_ref(&odd.digest));
        sleep(TICK + Duration::from_secs(1)).await;

        assert_eq!(rig.fake.asked(), BTreeSet::new());
        let mut written: Vec<String> = std::fs::read_dir(rig.data.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with("foundry.db"))
            .collect();
        written.sort();
        assert!(written.is_empty() || written == ["skills"], "{written:?}");
    }

    fn warned_of(logged: &Logged, skill: &Skill) -> Vec<String> {
        logged
            .warnings()
            .into_iter()
            .filter(|line| line.contains(&skill.name))
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_folder_this_machine_cannot_write_asks_no_peer_and_warns_once() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let tar = bytes(13, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        std::fs::write(bundle::dir(rig.data.path()), b"not a folder").unwrap();
        rig.fake.set(rig.near, &weekly.digest, Act::Serve(tar));
        let rig = rig.run();

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), None);
        assert_eq!(rig.fake.calls_of(&weekly.digest), 0);
        let warned = warned_of(&logged, &weekly);
        assert_eq!(warned.len(), 1, "{}", logged.text());
        assert!(
            warned[0].contains(&format!(
                "cannot make {}",
                bundle::dir(rig.data.path()).display()
            )),
            "{warned:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_no_peer_gives_is_warned_of_once_with_each_peers_reason() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let weekly = skill("weekly-deps", &bytes(14, 1000));
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake.set(rig.far, &weekly.digest, Act::Fail);

        rig.wait(&[&weekly]).await;

        assert!(rig.fake.calls_of(&weekly.digest) >= 4);
        let warned = warned_of(&logged, &weekly);
        assert_eq!(warned.len(), 1, "{}", logged.text());
        assert!(warned[0].contains(&rig.near.to_string()), "{warned:?}");
        assert!(warned[0].contains("does not hold"), "{warned:?}");
        assert!(warned[0].contains(&rig.far.to_string()), "{warned:?}");
        assert!(warned[0].contains("the link went down"), "{warned:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_answers_an_empty_bundle_is_passed_over_for_the_next() {
        let tar = bytes(15, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(Vec::new()));
        rig.fake
            .set(rig.far, &weekly.digest, Act::Serve(tar.clone()));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0]);
        assert_eq!(rig.fake.froms(rig.far, &weekly.digest), [0]);
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_folder_this_machine_cannot_write_into_asks_no_peer_and_warns_once() {
        use std::os::unix::fs::PermissionsExt as _;

        let logged = Logged::default();
        let _capture = logged.capture();
        let tar = bytes(16, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        let dir = bundle::dir(rig.data.path());
        bundle::make_dir(rig.data.path()).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(dir.join("probe"), b"").is_ok() {
            return;
        }
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(tar.clone()));
        rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar));
        let rig = rig.run();

        rig.wait(&[&weekly]).await;

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(rig.held(&weekly), None);
        assert_eq!(rig.fake.calls_of(&weekly.digest), 0);
        let warned = warned_of(&logged, &weekly);
        assert_eq!(warned.len(), 1, "{}", logged.text());
        assert!(
            warned[0].contains(&format!("cannot write in {}", dir.display())),
            "{warned:?}"
        );
        assert!(!warned[0].contains("no peer gave it"), "{warned:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_want_made_before_the_skill_is_held_in_the_settings_still_goes_first_and_is_raised() {
        let (mut skills, tars) = five();
        skills.sort_by(|a, b| a.digest.cmp(&b.digest));
        let weekly = skills[4].clone();
        let rig = Rig::new(&[]).run();
        for skill in &skills {
            stall(&rig, skill);
        }
        drop(tars);

        rig.fetcher.want(std::slice::from_ref(&weekly.digest));
        sleep(TICK + Duration::from_secs(1)).await;
        let mut settings = rig.settings();
        settings.skills = skills.iter().map(|s| (s.id, s.clone())).collect();
        settings.seq += 1;
        assert!(lock(&rig.store).apply_settings(settings).unwrap());
        sleep(TICK).await;

        assert_eq!(rig.fake.asked().len(), 5, "{:?}", rig.fake.asked());
        assert_eq!(rig.fake.calls_of(&weekly.digest), 1);
        assert_eq!(rig.items(), [missing(&rig, &weekly)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_this_machine_cannot_store_after_a_full_download_asks_no_other_peer() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let tar = bytes(17, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        let blocked = bundle::path(rig.data.path(), &weekly.digest);
        std::fs::create_dir_all(blocked.join("in-the-way")).unwrap();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(tar.clone()));
        rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar));
        let rig = rig.run();

        rig.wait(&[&weekly]).await;
        rig.until("the last try's part to be removed", |rig| {
            rig.parts().is_empty()
        })
        .await;

        assert_eq!(rig.held(&weekly), None);
        assert!(!rig.fake.froms(rig.near, &weekly.digest).is_empty());
        assert_eq!(rig.fake.froms(rig.far, &weekly.digest), Vec::<u64>::new());
        let warned = warned_of(&logged, &weekly);
        assert_eq!(warned.len(), 1, "{}", logged.text());
        let dir = bundle::dir(rig.data.path());
        assert!(
            warned[0].contains(&format!("cannot store the bundle in {}", dir.display())),
            "{warned:?}"
        );
        assert!(!warned[0].contains("no peer gave it"), "{warned:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_given_up_on_clears_as_soon_as_its_bundle_is_held() {
        let tar = bytes(18, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly));
        rig.fetcher.want(std::slice::from_ref(&weekly.digest));
        assert_eq!(rig.items(), [missing(&rig, &weekly)]);

        bundle::store(rig.data.path(), &weekly.digest, &tar).unwrap();

        assert_eq!(rig.items(), []);
    }

    fn missing(rig: &Rig, skill: &Skill) -> Item {
        Fleet {
            me: rig.me,
            records: Vec::new(),
            settings: rig.settings(),
            online: BTreeSet::from([rig.me]),
        }
        .item(
            Kind::SkillMissing,
            skill.id,
            rig.me,
            format!(
                "{} isn't on mac yet; a session started without it.",
                skill.name
            ),
            "Wake a machine that has it, or upload it again.".to_owned(),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_a_launch_gave_up_on_is_raised_until_its_bundle_arrives() {
        let tar = bytes(9, 1000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(std::slice::from_ref(&weekly)).run();
        rig.until("the first tick asks both peers", |rig| {
            rig.fake.calls_of(&weekly.digest) == 2
        })
        .await;
        assert_eq!(rig.items(), []);

        rig.wait(&[&weekly]).await;

        let item = missing(&rig, &weekly);
        assert_eq!(item.id, format!("skill_missing:{}", weekly.id));
        assert_eq!(item.machine_name, "mac");
        assert_eq!(rig.items(), [item]);

        rig.fake.set(rig.near, &weekly.digest, Act::Serve(tar));
        sleep(TICK).await;
        rig.until("the bundle arrives", |rig| rig.held(&weekly).is_some())
            .await;
        assert_eq!(rig.items(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_a_launch_gave_up_on_clears_when_the_skill_is_removed() {
        let weekly = skill("weekly-deps", &bytes(11, 1000));
        let other = skill("other", &bytes(12, 1000));
        let rig = Rig::new(&[weekly.clone(), other.clone()]).run();

        rig.wait(&[&weekly, &other]).await;
        let mut both = vec![missing(&rig, &weekly), missing(&rig, &other)];
        both.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(rig.items(), both);

        rig.remove(weekly.id);

        assert_eq!(rig.items(), [missing(&rig, &other)]);
    }
}
