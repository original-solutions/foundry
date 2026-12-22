pub mod deliver;
pub mod hub;

use std::fs;
use std::path::Path;

pub(crate) use deliver::hub_not_reached;
pub use deliver::{
    HUB_NOT_REACHED, HubRefusal, HubSkillText, HubTar, TarLessons, end, folder,
    hub_has_factory_build, hub_tar, tar_folder, vims_exec,
};

pub fn sweep_library(data_dir: &Path) {
    let store = data_dir.join("skills");
    if real_dir(&store) {
        clear(&store.join("tmp"), unpacked_entry);
    }
    clear(&store, bundle_entry);
    clear(&data_dir.join("skills-cache"), cache_entry);
    let stage = data_dir.join("factory-skill");
    let config = stage.join(".claude");
    if real_dir(&stage) && real_dir(&config) {
        clear(&config.join("skills"), factory_link);
        remove_if_empty(&config);
    }
    remove_if_empty(&stage);
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_uuid(text: &str) -> bool {
    uuid::Uuid::try_parse(text).is_ok()
}

fn unpacked_entry(_: &Path, name: &str, kind: fs::FileType) -> bool {
    kind.is_dir()
        && name
            .split_once('.')
            .is_some_and(|(session, nonce)| is_uuid(session) && is_uuid(nonce))
}

fn bundle_entry(_: &Path, name: &str, kind: fs::FileType) -> bool {
    if !kind.is_file() {
        return false;
    }
    if let Some(digest) = name.strip_suffix(".tar") {
        return is_digest(digest);
    }
    name.strip_suffix(".part")
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(digest, _)| is_digest(digest))
}

fn cache_entry(path: &Path, name: &str, kind: fs::FileType) -> bool {
    if !kind.is_dir() {
        return false;
    }
    if let Some(nonce) = name.strip_prefix(".tmp-") {
        return is_uuid(nonce);
    }
    is_digest(name)
        && fs::symlink_metadata(
            deliver::plugin(path)
                .join(".claude-plugin")
                .join("plugin.json"),
        )
        .is_ok_and(|meta| meta.is_file())
}

fn factory_link(_: &Path, name: &str, kind: fs::FileType) -> bool {
    kind.is_symlink()
        && (name == "factory-build"
            || name.starts_with(".factory-build.") && name.ends_with(".tmp"))
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn clear(dir: &Path, wrote: fn(&Path, &str, fs::FileType) -> bool) {
    if !real_dir(dir) {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(path = %dir.display(), error = %e, "could not list the old skill library");
            return;
        }
    };
    for entry in entries.flatten() {
        let (Ok(kind), Some(name)) = (
            entry.file_type(),
            entry.file_name().to_str().map(str::to_owned),
        ) else {
            continue;
        };
        let path = entry.path();
        if !wrote(&path, &name, kind) {
            continue;
        }
        let removed = if kind.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(e) = removed {
            tracing::warn!(path = %path.display(), error = %e, "could not remove part of the old skill library");
        }
    }
    remove_if_empty(dir);
}

fn remove_if_empty(dir: &Path) {
    if !real_dir(dir) || fs::read_dir(dir).map_or(true, |mut entries| entries.next().is_some()) {
        return;
    }
    if let Err(e) = fs::remove_dir(dir) {
        tracing::warn!(path = %dir.display(), error = %e, "could not remove the old skill library's folder");
    }
}

#[cfg(test)]
mod library_removal {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use foundry_proto::ids::SessionId;

    use super::deliver::PLUGIN;
    use super::{folder, sweep_library};

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const SESSION: &str = "5f0c1a2e-3b4d-5e6f-8a9b-0c1d2e3f4a5b";
    const UUID: &str = "0123456789abcdef0123456789abcdef";

    fn plugin_json(root: &Path) -> std::path::PathBuf {
        root.join(PLUGIN).join(".claude-plugin").join("plugin.json")
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn old_library(data: &Path, outside: &Path) {
        let store = data.join("skills");
        write(&store.join(format!("{DIGEST}.tar")), "bundle");
        write(
            &store.join(format!("{DIGEST}.0123456789abcdef0123456789abcdef.part")),
            "half",
        );
        write(
            &plugin_json(&store.join("tmp").join(format!("{SESSION}.{UUID}"))),
            "{}",
        );
        let cache = data.join("skills-cache");
        write(&plugin_json(&cache.join(DIGEST)), "{}");
        write(&cache.join(format!(".tmp-{SESSION}")).join("half"), "x");
        let links = data.join("factory-skill").join(".claude").join("skills");
        fs::create_dir_all(&links).unwrap();
        write(&outside.join("factory-build").join("SKILL.md"), "the skill");
        symlink(outside.join("factory-build"), links.join("factory-build")).unwrap();
        symlink(
            outside.join("factory-build"),
            links.join(".factory-build.0123.tmp"),
        )
        .unwrap();
    }

    #[test]
    fn startup_removes_what_the_old_library_wrote_and_then_its_empty_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (data, outside) = (dir.path().join("data"), dir.path().join("outside"));
        old_library(&data, &outside);

        sweep_library(&data);

        for old in ["skills", "skills-cache", "factory-skill"] {
            assert!(!data.join(old).exists(), "{old}");
        }
        assert_eq!(
            fs::read_to_string(outside.join("factory-build").join("SKILL.md")).unwrap(),
            "the skill"
        );
    }

    #[test]
    fn startup_keeps_what_the_old_library_did_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let (data, outside) = (dir.path().join("data"), dir.path().join("outside"));
        old_library(&data, &outside);
        let mine = [
            data.join("skills").join("notes.md"),
            data.join("skills").join("triage").join("SKILL.md"),
            data.join("skills").join(format!("{DIGEST}.zip")),
            data.join("skills").join("backup.tar"),
            data.join("skills").join("notes.v1.part"),
            data.join("skills").join(format!("{}.tar", &DIGEST[1..])),
            data.join("skills").join(format!("{DIGEST}0.tar")),
            data.join("skills")
                .join(format!("{}.tar", DIGEST.replace('0', "e").to_uppercase())),
            data.join("skills")
                .join("tmp")
                .join("mine")
                .join("notes.md"),
            data.join("skills").join("tmp").join("notes.md"),
            data.join("skills")
                .join("tmp")
                .join(format!("{SESSION}.v2"))
                .join("notes.md"),
            data.join("skills-cache").join("notes.md"),
            data.join("skills-cache").join("by-hand").join("file"),
            data.join("skills-cache").join(&DIGEST[1..]).join("file"),
            data.join("skills-cache")
                .join(DIGEST.replace('0', "f"))
                .join("notes.md"),
            data.join("skills-cache").join(".tmp-mine").join("file"),
            data.join("factory-skill")
                .join(".claude")
                .join("settings.json"),
            data.join("factory-skill")
                .join(".claude")
                .join("skills")
                .join("mine")
                .join("SKILL.md"),
        ];
        for path in &mine {
            write(path, "mine");
        }

        sweep_library(&data);

        for path in &mine {
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                "mine",
                "{}",
                path.display()
            );
        }
        assert!(!data.join("skills").join(format!("{DIGEST}.tar")).exists());
        assert!(
            !data
                .join("skills")
                .join("tmp")
                .join(format!("{SESSION}.{UUID}"))
                .exists()
        );
        assert!(!data.join("skills-cache").join(DIGEST).exists());
        assert!(
            !data
                .join("skills-cache")
                .join(format!(".tmp-{SESSION}"))
                .exists()
        );
        assert!(
            !data
                .join("factory-skill/.claude/skills/factory-build")
                .exists()
        );
    }

    #[test]
    fn startup_keeps_a_real_factory_build_folder() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let skill = data
            .join("factory-skill")
            .join(".claude")
            .join("skills")
            .join("factory-build")
            .join("SKILL.md");
        write(&skill, "mine");

        sweep_library(&data);

        assert_eq!(fs::read_to_string(&skill).unwrap(), "mine");
    }

    #[test]
    fn startup_leaves_a_file_or_a_link_in_the_old_librarys_place() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let elsewhere = dir.path().join("elsewhere");
        write(&elsewhere.join(format!("{DIGEST}.tar")), "theirs");
        write(&elsewhere.join("factory-build").join("SKILL.md"), "theirs");
        write(&data.join("skills"), "a file, not the store");
        symlink(&elsewhere, data.join("skills-cache")).unwrap();
        fs::create_dir_all(data.join("factory-skill")).unwrap();
        symlink(&elsewhere, data.join("factory-skill").join(".claude")).unwrap();
        fs::create_dir_all(elsewhere.join("skills")).unwrap();
        symlink(
            elsewhere.join("factory-build"),
            elsewhere.join("skills").join("factory-build"),
        )
        .unwrap();

        sweep_library(&data);

        assert_eq!(
            fs::read_to_string(data.join("skills")).unwrap(),
            "a file, not the store"
        );
        assert!(data.join("skills-cache").is_symlink());
        assert!(elsewhere.join(format!("{DIGEST}.tar")).is_file());
        assert!(elsewhere.join("skills").join("factory-build").is_symlink());
    }

    #[test]
    fn startup_leaves_every_session_folder_for_its_exit_to_harvest() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let id = SessionId::random();
        let skills = folder(&data, id);
        write(&skills.join(PLUGIN).join("skills/x/SKILL.md"), "x");
        write(
            &crate::lessons::lessons_file(&skills, "x"),
            "# x field lessons\n\n- not harvested\n",
        );

        sweep_library(&data);

        assert!(skills.join(PLUGIN).is_dir());
        assert_eq!(
            fs::read_to_string(crate::lessons::lessons_file(&skills, "x")).unwrap(),
            "# x field lessons\n\n- not harvested\n"
        );
    }

    #[test]
    fn startup_with_nothing_left_over_deletes_nothing_and_does_not_fail() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        sweep_library(&data);
        assert!(!data.exists());
        fs::create_dir_all(data.join("sessions")).unwrap();
        sweep_library(&data);
        assert!(data.join("sessions").is_dir());
    }
}
