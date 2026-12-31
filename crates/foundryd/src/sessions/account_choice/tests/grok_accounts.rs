use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AtLimit, FactoryBody, IdentityKey, Plan,
};
use foundry_proto::ids::{AccountId, MachineId, SessionId};

use super::*;
use crate::store::Store;

const EVERY_STATUS: [AccountStatus; 5] = [
    AccountStatus::Ready,
    AccountStatus::SignedOut,
    AccountStatus::AtLimit,
    AccountStatus::Failed,
    AccountStatus::Unknown,
];
const SIGNED_IN: &str = "a-token-only-grok-may-read";

struct Rig {
    root: tempfile::TempDir,
    me: MachineId,
    store: Arc<std::sync::Mutex<Store>>,
    login: Login,
}

impl Rig {
    fn new() -> Self {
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

    fn account(&self, status: AccountStatus, auth: Option<&str>) -> AccountRecord {
        let id = AccountId::random();
        let directory = self.root.path().join("accounts").join(id.to_string());
        std::fs::create_dir_all(&directory).unwrap();
        if let Some(auth) = auth {
            std::fs::write(directory.join("auth.json"), auth).unwrap();
        }
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: self.me,
            provider: Provider::Grok,
            identity: IdentityKey::new("grok", &id.to_string()),
            email: "Work".into(),
            plan: Plan::default(),
            directory: directory.display().to_string(),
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
        store.write_own_factory(self.me, body).unwrap();
    }

    fn record(&self, id: AccountId) -> AccountRecord {
        let records = self.store.lock().unwrap().accounts().unwrap();
        records.into_iter().find(|record| record.id == id).unwrap()
    }

    fn version(&self) -> Option<u64> {
        let store = self.store.lock().unwrap();
        store.highest_factory_version(self.me).unwrap()
    }

    async fn turn_ends(&self, record: &AccountRecord, end: TurnEnd) {
        let on = SessionAccount {
            identity: record.identity.clone(),
            directory: record.directory.clone(),
            past_gateway: false,
        };
        let by = by();
        let ended = self.login.turn_ended(Provider::Grok, &on, end, &by);
        ended.await.unwrap();
    }
}

fn by() -> AtLimit {
    AtLimit {
        session: SessionId::random(),
        name: "fix-login-redirect".into(),
    }
}

#[tokio::test]
async fn each_status_after_each_end_of_a_turn() {
    use AccountStatus::{AtLimit, Failed, Ready, SignedOut, Unknown};
    let table = [
        (Ready, TurnEnd::Refused, Failed),
        (SignedOut, TurnEnd::Refused, Failed),
        (AtLimit, TurnEnd::Refused, Failed),
        (Failed, TurnEnd::Refused, Failed),
        (Unknown, TurnEnd::Refused, Failed),
        (Ready, TurnEnd::Completed, Ready),
        (SignedOut, TurnEnd::Completed, SignedOut),
        (AtLimit, TurnEnd::Completed, Ready),
        (Failed, TurnEnd::Completed, Ready),
        (Unknown, TurnEnd::Completed, Unknown),
        (Ready, TurnEnd::RateLimited, Ready),
        (SignedOut, TurnEnd::RateLimited, SignedOut),
        (AtLimit, TurnEnd::RateLimited, AtLimit),
        (Failed, TurnEnd::RateLimited, Failed),
        (Unknown, TurnEnd::RateLimited, Unknown),
    ];
    let rig = Rig::new();
    for (before, end, wanted) in table {
        let record = rig.account(before, Some(SIGNED_IN));

        rig.turn_ends(&record, end).await;

        let after = AccountRecord {
            status: wanted,
            ..record
        };
        assert_eq!(rig.record(after.id), after, "{before:?} {end:?}");
    }
}

#[tokio::test]
async fn a_check_that_finds_no_sign_in_makes_every_status_signed_out() {
    for auth in [None, Some(""), Some("{}")] {
        for status in EVERY_STATUS {
            let rig = Rig::new();
            let record = rig.account(status, auth);

            rig.login.round().await;

            let after = AccountRecord {
                status: AccountStatus::SignedOut,
                ..record
            };
            assert_eq!(rig.record(after.id), after, "{status:?} {auth:?}");
        }
    }
}

#[tokio::test]
async fn a_check_that_finds_a_sign_in_changes_no_status_and_writes_nothing() {
    for auth in [SIGNED_IN, "{ }"] {
        for status in EVERY_STATUS {
            let rig = Rig::new();
            let record = rig.account(status, Some(auth));
            let written = rig.version();

            rig.login.round().await;

            assert_eq!(rig.record(record.id), record, "{status:?} {auth}");
            assert_eq!(rig.version(), written, "{status:?} {auth}");
        }
    }
}

#[tokio::test]
async fn a_check_that_cannot_look_changes_nothing() {
    let rig = Rig::new();
    let record = rig.account(AccountStatus::Ready, None);
    let directory = Path::new(&record.directory);
    std::fs::remove_dir(directory).unwrap();
    std::fs::write(directory, "not a folder").unwrap();
    let written = rig.version();

    rig.login.round().await;

    assert_eq!(rig.record(record.id), record);
    assert_eq!(rig.version(), written);
}

#[tokio::test]
async fn a_signed_out_account_is_written_once() {
    let rig = Rig::new();
    rig.account(AccountStatus::Ready, None);
    rig.login.round().await;
    let written = rig.version();

    rig.login.round().await;

    assert_eq!(rig.version(), written);
}

#[tokio::test]
async fn a_removed_account_and_another_providers_are_not_looked_at() {
    let rig = Rig::new();
    let removed = AccountRecord {
        removed: true,
        ..rig.account(AccountStatus::Ready, None)
    };
    rig.write(&removed);
    let antigravity = AccountRecord {
        provider: Provider::Antigravity,
        ..rig.account(AccountStatus::Ready, None)
    };
    rig.write(&antigravity);

    rig.login.round().await;

    assert_eq!(rig.record(removed.id), removed);
    assert_eq!(rig.record(antigravity.id), antigravity);
}

mod grok_seat {
    use super::*;

    fn picks(rig: &Rig) -> Result<AccountId, String> {
        let store = rig.store.lock().unwrap();
        let (records, settings) = (store.accounts().unwrap(), store.settings().unwrap());
        grok_seat_account(&records, &settings, rig.me, None)
            .map(|record| record.id)
            .map_err(|(refusal, email)| refusal.sentence(&email, "this machine"))
    }

    #[test]
    fn a_seat_that_names_an_account_takes_that_one_and_not_the_lowest() {
        let rig = Rig::new();
        let mut accounts: Vec<_> = (0..2)
            .map(|_| rig.account(AccountStatus::Ready, Some(SIGNED_IN)))
            .collect();
        accounts.sort_by(|a, b| a.identity.cmp(&b.identity));
        let store = rig.store.lock().unwrap();
        let (records, settings) = (store.accounts().unwrap(), store.settings().unwrap());

        let picked = |account| {
            grok_seat_account(&records, &settings, rig.me, Some(account)).map(|record| record.id)
        };

        assert_eq!(picked(&accounts[1].identity), Ok(accounts[1].id));
        assert!(
            picked(&foundry_proto::factory::IdentityKey::new(
                "xai",
                "elsewhere@example.com"
            ))
            .is_err()
        );
    }

    #[test]
    fn the_lowest_ready_identity_is_taken_and_every_other_status_is_passed_over() {
        let rig = Rig::new();
        let ready: Vec<_> = (0..4)
            .map(|_| rig.account(AccountStatus::Ready, Some(SIGNED_IN)))
            .collect();
        for status in EVERY_STATUS {
            for _ in 0..4 {
                if status != AccountStatus::Ready {
                    rig.account(status, Some(SIGNED_IN));
                }
            }
        }
        let lowest = ready.iter().min_by_key(|record| &record.identity).unwrap();
        assert_eq!(picks(&rig), Ok(lowest.id));
    }

    #[test]
    fn an_account_that_is_removed_or_another_providers_is_not_taken() {
        let rig = Rig::new();
        for change in [
            (|record: &mut AccountRecord| record.removed = true) as fn(&mut AccountRecord),
            |record| record.provider = Provider::Codex,
        ] {
            let mut record = rig.account(AccountStatus::Ready, Some(SIGNED_IN));
            change(&mut record);
            rig.write(&record);
        }
        assert_eq!(picks(&rig).unwrap_err(), "No Grok account on this machine.");
    }

    #[test]
    fn a_signed_out_account_is_not_taken_and_the_refusal_names_it() {
        let rig = Rig::new();
        rig.account(AccountStatus::SignedOut, Some(SIGNED_IN));
        assert_eq!(
            picks(&rig).unwrap_err(),
            "Work is signed out on this machine."
        );
    }
}
