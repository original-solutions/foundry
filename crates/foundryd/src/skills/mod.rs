pub mod deliver;
pub mod hub;

use std::path::Path;
use std::sync::Mutex;
use std::{fs, io};

use foundry_proto::ids::MachineId;

use crate::lock::lock;
use crate::store::Store;

pub(crate) use deliver::hub_not_reached;
pub use deliver::{
    HUB_NOT_REACHED, HubRefusal, HubSkillText, HubTar, TarLessons, end, folder,
    hub_has_factory_build, hub_tar, tar_folder, vims_exec,
};

const LIBRARY: [&str; 3] = ["skills", "skills-cache", "factory-skill"];

pub fn sweep_library(data_dir: &Path, me: MachineId, store: &Mutex<Store>) {
    for name in LIBRARY {
        let path = data_dir.join(name);
        let removed = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(e) => Err(e),
        };
        match removed {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not remove the old skill library")
            }
        }
    }
    let sessions = match lock(store).sessions_of(me) {
        Ok(sessions) => sessions,
        Err(e) => {
            tracing::warn!(error = %e, "could not read sessions to sweep old skill folders");
            return;
        }
    };
    for record in sessions {
        let id = record.body.id;
        if record.body.state.is_ended() && deliver::plugin(&folder(data_dir, id)).exists() {
            end(data_dir, id);
        }
    }
}

#[cfg(test)]
mod library_removal {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;

    use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::{AnyRecord, Record, Session};
    use foundry_proto::state::SessionState;

    use super::deliver::PLUGIN;
    use super::{folder, sweep_library};
    use crate::lock::lock;
    use crate::store::Store;

    fn put(store: &Mutex<Store>, me: MachineId, state: SessionState) -> SessionId {
        let id = SessionId::random();
        let mut store = lock(store);
        let version = store.own_next_version().unwrap();
        let body = Session {
            id,
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "a-model".into(),
            state,
            name: None,
            since: None,
            folder: None,
            conversation: None,
            transcript: None,
            resumed_from: None,
            account: None,
            run: None,
        };
        let record = Record {
            owner: me,
            version,
            deleted: false,
            body,
        };
        store.apply(&AnyRecord::Session(record), me).unwrap();
        id
    }

    fn with_plugin(data: &Path, id: SessionId) {
        let plugin = folder(data, id).join(PLUGIN).join("skills").join("x");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("SKILL.md"), "---\nname: x\n---\n").unwrap();
    }

    fn filled(path: &Path) {
        fs::create_dir_all(path.join("inner")).unwrap();
        fs::write(path.join("inner").join("file"), "bytes").unwrap();
    }

    #[test]
    fn startup_deletes_the_bundle_store_the_caches_and_an_ended_sessions_leftover_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let me = MachineId::random();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        for old in ["skills", "skills-cache", "factory-skill"] {
            filled(&data.join(old));
        }
        let finished = put(&store, me, SessionState::Finished);
        let failed = put(&store, me, SessionState::Failed);
        let working = put(&store, me, SessionState::Working);
        let idle = put(&store, me, SessionState::Idle);
        for id in [finished, failed, working, idle] {
            with_plugin(&data, id);
        }
        let hub_only = put(&store, me, SessionState::Finished);
        fs::create_dir_all(folder(&data, hub_only).join("lessons")).unwrap();
        let kept = data.join("sessions").join("not-a-session");
        fs::create_dir_all(kept.join("skills").join(PLUGIN)).unwrap();

        sweep_library(&data, me, &store);

        for old in ["skills", "skills-cache", "factory-skill"] {
            assert!(!data.join(old).exists(), "{old}");
        }
        for id in [finished, failed] {
            assert!(!folder(&data, id).exists(), "{id}");
        }
        for id in [working, idle] {
            assert!(folder(&data, id).join(PLUGIN).is_dir(), "{id}");
        }
        assert!(folder(&data, hub_only).join("lessons").is_dir());
        assert!(kept.join("skills").join(PLUGIN).is_dir());
    }

    #[test]
    fn startup_with_nothing_left_over_deletes_nothing_and_does_not_fail() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        sweep_library(&data, MachineId::random(), &store);
        assert!(!data.exists());
        fs::create_dir_all(data.join("sessions")).unwrap();
        fs::write(data.join("skills"), "a file, not the store").unwrap();
        sweep_library(&data, MachineId::random(), &store);
        assert!(!data.join("skills").exists());
        assert!(data.join("sessions").is_dir());
    }

    #[test]
    fn startup_keeps_the_rest_of_an_ended_sessions_folder() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let me = MachineId::random();
        let store = Mutex::new(Store::open(dir.path().join("foundry.db")).unwrap());
        let finished = put(&store, me, SessionState::Finished);
        with_plugin(&data, finished);
        let session = data.join("sessions").join(finished.to_string());
        fs::write(session.join("factory"), "mark").unwrap();

        sweep_library(&data, me, &store);

        assert!(!folder(&data, finished).exists());
        assert_eq!(fs::read_to_string(session.join("factory")).unwrap(), "mark");
    }
}
