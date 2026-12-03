#[cfg(test)]
pub(crate) mod fixture {
    use std::path::Path;
    use std::sync::Mutex;

    use foundry_proto::ids::{MachineId, SkillId};
    use foundry_proto::settings::{SettingKey, SharedSettings, Skill, Stamp, StampKey};

    use crate::skills::bundle::{self, Bundle};
    use crate::store::Store;
    use crate::sync::lock;

    pub fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_ustar();
            header.as_ustar_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    pub fn skill_md(name: &str, body: &str) -> Vec<u8> {
        format!("---\nname: {name}\ndescription: Checks the {name} chores.\n---\n{body}\n")
            .into_bytes()
    }

    pub fn bundle(name: &str, body: &str, more: &[(&str, &str)]) -> Bundle {
        let skill = skill_md(name, body);
        let mut files: Vec<(&str, &[u8])> = vec![("SKILL.md", &skill)];
        files.extend(more.iter().map(|(path, text)| (*path, text.as_bytes())));
        bundle::canonical(&archive(&files)).unwrap()
    }

    pub fn skill_of(made: &Bundle) -> Skill {
        Skill {
            id: SkillId::random(),
            name: made.name.clone(),
            description: made.description.clone(),
            digest: made.digest.clone(),
            size: made.size,
            files: made.files,
        }
    }

    pub fn hold(data_dir: &Path, made: &Bundle) -> Skill {
        bundle::store(data_dir, &made.digest, &made.tar).unwrap();
        skill_of(made)
    }

    pub fn settings(skills: &[(&Skill, u64)]) -> SharedSettings {
        let by = MachineId(uuid::Uuid::from_u128(1));
        SharedSettings {
            seq: 1,
            skills: skills.iter().map(|(s, _)| (s.id, (*s).clone())).collect(),
            stamps: skills
                .iter()
                .map(|(s, seq)| {
                    (
                        StampKey::Setting(SettingKey::Skill(s.id)),
                        Stamp { seq: *seq, by },
                    )
                })
                .collect(),
            ..SharedSettings::default()
        }
    }

    pub fn live(store: &Mutex<Store>, skills: &[&Skill]) {
        let mut store = lock(store);
        let held = store.settings().unwrap();
        let mut next = settings(&skills.iter().map(|s| (*s, 1)).collect::<Vec<_>>());
        next.seq = held.seq + 1;
        assert!(store.apply_settings(next).unwrap());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{MachineId, SessionId};
    use foundry_proto::settings::SharedSettings;
    use futures::future::BoxFuture;
    use tempfile::TempDir;
    use tokio::time::Instant;

    use super::fixture::{bundle, hold, settings, skill_of};
    use super::{Delivery, WAIT, deliver, deliver_now, end, folder};
    use crate::attention::{Fleet, Kind, Source as _};
    use crate::skills::bundle as stored;
    use crate::skills::fetch::{Chunk, Chunks, Fetcher};
    use crate::store::Store;

    struct NoPeer;

    impl Chunks for NoPeer {
        fn chunk(&self, _: MachineId, _: &str, _: u64, _: u64) -> BoxFuture<'_, Chunk> {
            Box::pin(async { Chunk::NotHeld })
        }
    }

    struct Rig {
        data: TempDir,
        me: MachineId,
        fetcher: Arc<Fetcher>,
    }

    impl Rig {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let fetcher = Arc::new(Fetcher::new(
                me,
                data.path().to_owned(),
                store,
                Arc::new(NoPeer),
            ));
            Self { data, me, fetcher }
        }

        fn data(&self) -> &Path {
            self.data.path()
        }

        fn target(&self) -> PathBuf {
            self.data.path().join("delivered")
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names(delivery: &Delivery) -> Vec<&str> {
        delivery
            .skills
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    fn listed(dir: &Path) -> BTreeSet<String> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn the_folder_is_the_sessions_own_skills_folder_under_the_data_dir() {
        let id = SessionId::random();
        assert_eq!(
            folder(Path::new("/d"), id),
            PathBuf::from(format!("/d/sessions/{id}/skills"))
        );
    }

    #[tokio::test]
    async fn the_plugin_holds_plugin_json_and_each_live_skill_unpacked_with_its_modes() {
        let rig = Rig::new();
        let weekly = bundle(
            "weekly-deps",
            "# Deps",
            &[
                ("references/notes.md", "the notes"),
                ("scripts/run.sh", "#!/bin/sh\necho run\n"),
            ],
        );
        let triage = bundle("triage", "# Triage", &[]);
        let (a, b) = (hold(rig.data(), &weekly), hold(rig.data(), &triage));

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&a, 1), (&b, 1)]),
            None,
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(delivery.folder, rig.target());
        assert_eq!(
            delivery.skills,
            vec![
                ("triage".to_owned(), triage.digest.clone()),
                ("weekly-deps".to_owned(), weekly.digest.clone()),
            ]
        );
        let plugin = rig.target().join("foundry");
        let json: serde_json::Value =
            serde_json::from_str(&read(&plugin.join(".claude-plugin/plugin.json"))).unwrap();
        assert_eq!(json, serde_json::json!({"name": "foundry"}));
        assert_eq!(
            listed(&rig.target()),
            BTreeSet::from(["foundry".to_owned()])
        );
        assert_eq!(
            listed(&plugin),
            BTreeSet::from([".claude-plugin".to_owned(), "skills".to_owned()])
        );
        let skills = plugin.join("skills");
        assert_eq!(
            listed(&skills),
            BTreeSet::from(["triage".to_owned(), "weekly-deps".to_owned()])
        );
        assert!(read(&skills.join("weekly-deps/SKILL.md")).contains("# Deps"));
        assert!(read(&skills.join("triage/SKILL.md")).contains("# Triage"));
        assert_eq!(
            read(&skills.join("weekly-deps/references/notes.md")),
            "the notes"
        );
        assert_eq!(mode(&skills.join("weekly-deps/scripts/run.sh")), 0o755);
        assert_eq!(mode(&skills.join("weekly-deps/references/notes.md")), 0o644);
    }

    #[tokio::test]
    async fn of_two_skills_with_one_name_the_higher_stamp_is_delivered() {
        let rig = Rig::new();
        let old = bundle("weekly-deps", "the old text", &[]);
        let new = bundle("weekly-deps", "the new text", &[]);
        let (old_skill, new_skill) = (hold(rig.data(), &old), hold(rig.data(), &new));

        for (old_seq, new_seq, kept, text) in
            [(2, 5, &new, "the new text"), (7, 5, &old, "the old text")]
        {
            let into = rig.data().join(format!("into-{old_seq}"));
            let delivery = deliver(
                rig.data(),
                &into,
                &settings(&[(&old_skill, old_seq), (&new_skill, new_seq)]),
                None,
                WAIT,
            )
            .await
            .unwrap()
            .unwrap();

            assert_eq!(
                delivery.skills,
                vec![("weekly-deps".to_owned(), kept.digest.clone())]
            );
            assert!(read(&into.join("foundry/skills/weekly-deps/SKILL.md")).contains(text));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_still_missing_after_the_wait_is_left_out_and_the_wait_ends_at_its_deadline() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(WAIT, Duration::from_secs(30));
        let waited = began.elapsed();
        assert!(
            waited >= WAIT && waited < WAIT + Duration::from_secs(2),
            "{waited:?}"
        );
        assert_eq!(names(&delivery), ["triage"]);
        assert!(!rig.target().join("foundry/skills/weekly-deps").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_that_lands_during_the_wait_is_delivered_without_waiting_out_the_deadline() {
        let rig = Rig::new();
        let late = bundle("weekly-deps", "# Deps", &[]);
        let skill = skill_of(&late);
        let landing = {
            let data = rig.data().to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                stored::store(&data, &late.digest, &late.tar).unwrap();
            })
        };
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&skill, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        landing.await.unwrap();
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(names(&delivery), ["weekly-deps"]);
        assert!(
            rig.target()
                .join("foundry/skills/weekly-deps/SKILL.md")
                .is_file()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_fetcher_what_is_held_is_delivered_at_once() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let began = Instant::now();

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            None,
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(began.elapsed(), Duration::ZERO);
        assert_eq!(names(&delivery), ["triage"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_replace_landing_during_the_wait_keeps_the_bundle_opened_before_it() {
        let rig = Rig::new();
        let first = bundle("triage", "the first text", &[]);
        let held = hold(rig.data(), &first);
        let late = bundle("weekly-deps", "# Deps", &[]);
        let missing = skill_of(&late);
        let replacing = {
            let data = rig.data().to_owned();
            let gone = stored::path(&data, &first.digest);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                std::fs::remove_file(gone).unwrap();
                stored::store(&data, &late.digest, &late.tar).unwrap();
            })
        };

        let delivery = deliver(
            rig.data(),
            &rig.target(),
            &settings(&[(&held, 1), (&missing, 1)]),
            Some(&rig.fetcher),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();

        replacing.await.unwrap();
        assert!(!stored::path(rig.data(), &first.digest).exists());
        assert_eq!(names(&delivery), ["triage", "weekly-deps"]);
        assert!(
            read(&rig.target().join("foundry/skills/triage/SKILL.md")).contains("the first text")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivery_that_does_not_wait_starts_with_what_is_held_and_wants_the_rest() {
        let rig = Rig::new();
        let held = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let missing = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        let now = settings(&[(&held, 1), (&missing, 1)]);
        let began = Instant::now();

        let delivery = deliver_now(rig.data(), &rig.target(), &now, Some(&rig.fetcher))
            .unwrap()
            .unwrap();

        assert_eq!(began.elapsed(), Duration::ZERO);
        assert_eq!(names(&delivery), ["triage"]);
        assert!(
            rig.target()
                .join("foundry/.claude-plugin/plugin.json")
                .is_file()
        );
        let fleet = Fleet {
            me: rig.me,
            records: Vec::new(),
            settings: now,
            online: BTreeSet::from([rig.me]),
        };
        let raised: Vec<String> = rig
            .fetcher
            .items(&fleet)
            .into_iter()
            .filter(|item| item.kind == Kind::SkillMissing)
            .map(|item| item.id)
            .collect();
        assert_eq!(raised, [format!("skill_missing:{}", missing.id)]);
    }

    #[tokio::test]
    async fn no_live_skills_make_no_folder() {
        let rig = Rig::new();
        let none = SharedSettings::default();

        let waited = deliver(rig.data(), &rig.target(), &none, Some(&rig.fetcher), WAIT)
            .await
            .unwrap();
        let now = deliver_now(rig.data(), &rig.target(), &none, Some(&rig.fetcher)).unwrap();

        assert!(waited.is_none() && now.is_none());
        assert!(!rig.target().exists());
    }

    #[tokio::test]
    async fn a_bundle_that_fails_the_recheck_is_left_out_and_writes_nothing_outside_the_folder() {
        let rig = Rig::new();
        let good = hold(rig.data(), &bundle("triage", "# Triage", &[]));
        let skill = super::fixture::skill_md("weekly-deps", "# Deps");
        let bad =
            super::fixture::archive(&[("SKILL.md", &skill), ("../escaped.md", b"out".as_slice())]);
        let digest =
            foundry_proto::hex::Hex::of(ring::digest::digest(&ring::digest::SHA256, &bad).as_ref())
                .to_string();
        stored::make_dir(rig.data()).unwrap();
        std::fs::write(stored::path(rig.data(), &digest), &bad).unwrap();
        let mut refused = skill_of(&bundle("weekly-deps", "# Deps", &[]));
        refused.digest = digest;

        let delivery = deliver_now(
            rig.data(),
            &rig.target(),
            &settings(&[(&good, 1), (&refused, 1)]),
            None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(names(&delivery), ["triage"]);
        assert!(!rig.target().join("foundry/skills/weekly-deps").exists());
        assert!(!rig.target().join("foundry/skills/escaped.md").exists());
        assert!(!rig.target().join("foundry/escaped.md").exists());
    }

    #[test]
    fn end_removes_the_folder_and_its_empty_parent() {
        let data = tempfile::tempdir().unwrap();
        let id = SessionId::random();
        std::fs::create_dir_all(folder(data.path(), id).join("foundry/skills/x")).unwrap();
        std::fs::write(
            folder(data.path(), id).join("foundry/skills/x/SKILL.md"),
            "x",
        )
        .unwrap();

        end(data.path(), id);

        assert!(!data.path().join("sessions").join(id.to_string()).exists());
        assert!(data.path().join("sessions").exists());
    }

    #[test]
    fn end_keeps_a_parent_that_holds_other_files() {
        let data = tempfile::tempdir().unwrap();
        let id = SessionId::random();
        std::fs::create_dir_all(folder(data.path(), id).join("foundry")).unwrap();
        let parent = data.path().join("sessions").join(id.to_string());
        std::fs::write(parent.join("factory"), "mark").unwrap();

        end(data.path(), id);

        assert!(!folder(data.path(), id).exists());
        assert_eq!(read(&parent.join("factory")), "mark");
    }

    #[test]
    fn end_with_no_folder_does_nothing() {
        let data = tempfile::tempdir().unwrap();

        end(data.path(), SessionId::random());

        assert!(listed(data.path()).is_empty());
    }
}
