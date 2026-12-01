#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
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

    use super::{CALL_LIMIT, CHUNK, Chunk, Chunks, Fetcher, TICK};
    use crate::attention::{Fleet, Item, Kind, Source as _};
    use crate::skills::bundle;
    use crate::store::Store;
    use crate::sync::lock;

    const WAIT: Duration = Duration::from_secs(30);

    #[derive(Clone)]
    enum Act {
        Serve(Vec<u8>),
        NotHeld,
        Fail,
        Stall,
        Endless,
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
            let (me, near, far) = (MachineId::random(), MachineId::random(), MachineId::random());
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
        let rig = Rig::new(&[weekly.clone()]).run();
        rig.fake.set(rig.near, &weekly.digest, Act::Serve(tar.clone()));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert_eq!(
            rig.fake.froms(rig.near, &weekly.digest),
            [0, CHUNK, 2 * CHUNK]
        );
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    #[tokio::test(start_paused = true)]
    async fn a_bundle_of_an_exact_multiple_of_the_chunk_ends_on_an_empty_chunk() {
        let tar = bytes(2, 2 * CHUNK as usize);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(&[weekly.clone()]).run();
        rig.fake.set(rig.near, &weekly.digest, Act::Serve(tar.clone()));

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
            let rig = Rig::new(&[weekly.clone()]).run();
            let first = tar[..CHUNK as usize].to_vec();
            let stalls = matches!(then, Act::Stall);
            rig.fake
                .set(rig.near, &weekly.digest, Act::After(first, Box::new(then)));
            rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
            let started = Instant::now();

            rig.wait(&[&weekly]).await;

            assert_eq!(rig.held(&weekly), Some(tar));
            assert_eq!(rig.fake.froms(rig.near, &weekly.digest), [0, CHUNK]);
            assert_eq!(rig.fake.froms(rig.far, &weekly.digest), [0, CHUNK]);
            assert!(rig.parts().is_empty(), "{:?}", rig.parts());
            if stalls {
                assert_eq!(started.elapsed(), CALL_LIMIT);
            } else {
                assert!(started.elapsed() < CALL_LIMIT, "{:?}", started.elapsed());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_mismatch_deletes_the_part_and_moves_to_the_next_peer() {
        let tar = bytes(4, 3000);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(&[weekly.clone()]).run();
        rig.fake
            .set(rig.near, &weekly.digest, Act::Serve(bytes(5, 3000)));

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), None);
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());

        rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_sends_more_than_the_bundle_can_be_is_stopped() {
        let tar = bytes(6, 5 * 1024 * 1024);
        let weekly = skill("weekly-deps", &tar);
        let rig = Rig::new(&[weekly.clone()]).run();
        rig.fake.set(rig.near, &weekly.digest, Act::Endless);

        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), None);
        assert!(rig.parts().is_empty(), "{:?}", rig.parts());
        let first = rig.fake.froms(rig.near, &weekly.digest);
        assert_eq!(first[..3], [0, CHUNK, 2 * CHUNK], "{first:?}");
        assert!(first.chunks(3).all(|tick| tick == [0, CHUNK, 2 * CHUNK]));

        rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar.clone()));
        rig.wait(&[&weekly]).await;

        assert_eq!(rig.held(&weekly), Some(tar));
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
        rig.fake
            .set(rig.near, &skills[left].digest, Act::Serve(tars[left].clone()));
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
        let rig = Arc::new(Rig::new(&[weekly.clone()]).run());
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
        let rig = Rig::new(&[weekly.clone()]).run();
        rig.until("the first tick asks both peers", |rig| {
            rig.fake.calls_of(&weekly.digest) == 2
        })
        .await;
        rig.fake.set(rig.far, &weekly.digest, Act::Serve(tar.clone()));

        sleep(TICK - Duration::from_secs(1)).await;
        assert_eq!(rig.fake.calls_of(&weekly.digest), 2);
        assert_eq!(rig.held(&weekly), None);

        sleep(Duration::from_secs(2)).await;
        rig.until("the next tick fetches it", |rig| rig.held(&weekly).is_some())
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
        let rig = Rig::new(&[weekly.clone()]).run();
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
