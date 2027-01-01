use std::os::unix::fs::PermissionsExt as _;

use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey};
use foundry_proto::ids::{AccountId, MachineId};

use super::*;
use crate::store::Store;

struct Rig {
    root: tempfile::TempDir,
    me: MachineId,
    store: Arc<std::sync::Mutex<Store>>,
    login: Login,
}

impl Rig {
    fn without_agy() -> Self {
        let root = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Store::open(root.path().join("foundry.db")).unwrap();
        let store = Arc::new(std::sync::Mutex::new(store));
        let login = Login::new(vec!["false".into()], Some("http://gateway".into()));
        login.hold(me, store.clone(), Some(root.path().join("default")));
        Self {
            root,
            me,
            store,
            login,
        }
    }

    fn new() -> Self {
        let rig = Self::without_agy();
        let agy = rig.root.path().join("agy");
        std::fs::write(
            &agy,
            "#!/bin/sh\n[ \"$*\" = 'login --status' ] && exit \"$(cat \"$HOME/code\")\"\nexit 9\n",
        )
        .unwrap();
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
        rig.login.set_agy(vec![agy.display().to_string()]);
        rig
    }

    fn account(&self, status: AccountStatus, code: &str, token: Option<&str>) -> AccountRecord {
        let id = AccountId::random();
        let home = self.root.path().join("accounts").join(id.to_string());
        let kept = home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(home.join("code"), code).unwrap();
        if let Some(token) = token {
            std::fs::write(kept.join("antigravity-oauth-token"), token).unwrap();
        }
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: self.me,
            provider: Provider::Antigravity,
            identity: IdentityKey::new("antigravity", &id.to_string()),
            email: "Work".into(),
            plan: Plan::default(),
            directory: home.display().to_string(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        };
        self.write(&record);
        record
    }

    fn write(&self, record: &AccountRecord) {
        let body = FactoryBody::Account(record.clone());
        let mut store = self.store.lock().unwrap();
        store.write_own_factory(record.owner, body).unwrap();
    }

    fn records(&self) -> Vec<AccountRecord> {
        self.store.lock().unwrap().accounts().unwrap()
    }

    fn version(&self) -> Option<u64> {
        let store = self.store.lock().unwrap();
        store.highest_factory_version(self.me).unwrap()
    }
}

#[tokio::test]
async fn the_round_sets_each_account_to_what_its_own_folder_says() {
    use AccountStatus::{Ready, SignedOut, Unknown};
    for (before, code, token, wanted) in [
        (SignedOut, "0", Some("a"), Ready),
        (Unknown, "0", Some("a"), Ready),
        (Ready, "0", Some(""), SignedOut),
        (Ready, "0", None, SignedOut),
        (Ready, "1", Some("a"), SignedOut),
    ] {
        let rig = Rig::new();
        let record = rig.account(before, code, token);

        rig.login.round().await;

        let after = AccountRecord {
            status: wanted,
            ..record
        };
        assert_eq!(rig.records(), [after], "{before:?} {code} {token:?}");
    }
}

#[tokio::test]
async fn two_accounts_are_checked_each_in_its_own_home() {
    let rig = Rig::new();
    let out = rig.account(AccountStatus::Ready, "1", None);
    let ready = rig.account(AccountStatus::SignedOut, "0", Some("a"));

    rig.login.round().await;

    let status = |id| {
        let records = rig.records();
        records
            .iter()
            .find(|record| record.id == id)
            .unwrap()
            .status
    };
    assert_eq!(status(out.id), AccountStatus::SignedOut);
    assert_eq!(status(ready.id), AccountStatus::Ready);
}

#[tokio::test]
async fn any_other_answer_changes_nothing() {
    for before in [AccountStatus::Ready, AccountStatus::SignedOut] {
        for token in [None, Some("a")] {
            let rig = Rig::new();
            let record = rig.account(before, "2", token);
            let version = rig.version();

            rig.login.round().await;

            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }
}

#[tokio::test]
async fn an_answer_that_says_the_same_writes_nothing() {
    let rig = Rig::new();
    rig.account(AccountStatus::Ready, "0", Some("a"));
    let version = rig.version();

    rig.login.round().await;

    assert_eq!(rig.version(), version);
}

#[tokio::test]
async fn a_removed_account_and_another_machines_are_not_checked() {
    let rig = Rig::new();
    let removed = AccountRecord {
        removed: true,
        ..rig.account(AccountStatus::Ready, "1", None)
    };
    rig.write(&removed);
    let there = AccountRecord {
        id: AccountId::random(),
        owner: MachineId::random(),
        removed: false,
        ..removed.clone()
    };
    rig.write(&there);

    rig.login.round().await;

    let records = rig.records();
    assert!(records.contains(&removed) && records.contains(&there));
}

#[tokio::test]
async fn a_daemon_given_no_agy_changes_nothing() {
    let rig = Rig::without_agy();
    let record = rig.account(AccountStatus::Ready, "1", None);

    rig.login.round().await;

    assert_eq!(rig.records(), [record]);
}
