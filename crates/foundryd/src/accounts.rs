use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use foundry_proto::factory::Plan;
use foundry_proto::ids::{AccountId, MachineId, TerminalId};
use serde::Serialize;

use crate::coordinator::Coordinator;
use crate::store::Store;
use crate::terminals::{TerminalError, Terminals};

pub const WHICH_ACCOUNT: &str = "Anthropic signs in the account your browser is signed in to. To add a different account, open the sign-in link in a private window.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    SignedIn { email: String, plan: Plan },
    Duplicate { email: String },
    Failed { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("the sign-in's folder could not be made: {0}")]
    Folder(io::ErrorKind),
    #[error(transparent)]
    Terminal(#[from] TerminalError),
}

#[derive(Clone)]
pub struct SignIns {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    dir: PathBuf,
    claude: Vec<String>,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    coordinator: Arc<Coordinator>,
    outcomes: Mutex<HashMap<AccountId, Outcome>>,
}

impl SignIns {
    pub fn new(
        me: MachineId,
        home: &Path,
        claude: Vec<String>,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        coordinator: Arc<Coordinator>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                dir: home.join("accounts"),
                claude,
                store,
                terminals,
                coordinator,
                outcomes: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn me(&self) -> MachineId {
        self.inner.me
    }

    pub async fn start(&self) -> Result<(AccountId, TerminalId), SignInError> {
        let _ = (
            &self.inner.dir,
            &self.inner.claude,
            &self.inner.store,
            &self.inner.terminals,
            &self.inner.coordinator,
            &self.inner.outcomes,
        );
        Err(SignInError::Folder(io::ErrorKind::Unsupported))
    }

    pub fn outcome(&self, _id: AccountId) -> Option<Outcome> {
        None
    }
}

pub fn sweep(_accounts: &Path, _me: MachineId, _store: &Arc<Mutex<Store>>) {}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use foundry_proto::factory::{
        AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
    };
    use foundry_proto::settings::{Edit, Machine, SharedSettings};
    use futures::future::BoxFuture;
    use tempfile::TempDir;

    use super::*;
    use crate::sessions::claude::LoggedOut;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);

    const TOKEN: &str = "sk-ant-oat01-SignInFixtureToken0123456789abcdefABCDEF";

    const CODE: &str = "ONE-TIME-CODE-7f3e9a";

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    fn holder() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.parent()
            .and_then(Path::parent)
            .unwrap()
            .join("foundry-holder")
    }

    fn signed_in(email: &str) -> String {
        serde_json::json!({
            "loggedIn": true,
            "authMethod": "claude.ai",
            "apiProvider": "firstParty",
            "email": email,
            "orgId": "ORG",
            "orgName": "Org",
            "subscriptionType": "max",
            "planTier": "default_claude_max_5x",
            "accessToken": TOKEN,
        })
        .to_string()
    }

    fn identity(email: &str) -> IdentityKey {
        IdentityKey::new("ORG", email)
    }

    fn plan() -> Plan {
        Plan {
            subscription: Some("max".into()),
            tier: Some("default_claude_max_5x".into()),
        }
    }

    struct Rig {
        data: TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        _peers: Peers,
        coordinator: Arc<Coordinator>,
        terminals: Arc<Terminals>,
        sign_ins: SignIns,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            use std::io::Write as _;
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals").join("held"))
            else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }

    impl Rig {
        fn new() -> Self {
            let data = tempfile::Builder::new()
                .prefix("fa")
                .tempdir_in("/tmp")
                .unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held: SharedSettings = store.settings().unwrap();
            held.seq += 1;
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder()));
            let bin = data.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let claude = bin.join("claude");
            std::fs::write(
                &claude,
                format!(
                    "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     case \"$1 $2\" in\n\
                     \"auth login\")\n\
                       printf '%s\\n%s\\n' \"$*\" \"$CLAUDE_CONFIG_DIR\" > \"$here/login-seen\"\n\
                       printf 'login started\\n'\n\
                       printf 'Paste this code: {CODE}\\n'\n\
                       while [ ! -f \"$here/go\" ]; do sleep 0.05; done\n\
                       if [ -f \"$here/answer\" ]; then cp \"$here/answer\" \"$CLAUDE_CONFIG_DIR/status.json\"; fi\n\
                       exit 0 ;;\n\
                     \"auth status\")\n\
                       if [ -f \"$CLAUDE_CONFIG_DIR/status.json\" ]; then cat \"$CLAUDE_CONFIG_DIR/status.json\"; exit 0; fi\n\
                       printf '{{\"loggedIn\": false}}'\n\
                       exit 1 ;;\n\
                     esac\n\
                     exit 2\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sign_ins = SignIns::new(
                me,
                &data.path().join("home"),
                vec![claude.display().to_string()],
                store.clone(),
                terminals.clone(),
                coordinator.clone(),
            );
            Self {
                data,
                me,
                store,
                _peers: peers,
                coordinator,
                terminals,
                sign_ins,
            }
        }

        fn bin(&self) -> PathBuf {
            self.data.path().join("bin")
        }

        fn accounts(&self) -> PathBuf {
            self.data.path().join("home").join("accounts")
        }

        fn answer(&self, text: &str) {
            std::fs::write(self.bin().join("answer"), text).unwrap();
        }

        fn go(&self) {
            std::fs::write(self.bin().join("go"), "").unwrap();
        }

        async fn ended(&self, id: AccountId) -> Outcome {
            tokio::time::timeout(WAIT, async {
                loop {
                    match self.sign_ins.outcome(id) {
                        Some(Outcome::Pending) => {}
                        Some(outcome) => return outcome,
                        None => panic!("the sign-in is not known"),
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }

        async fn shown(&self, terminal: TerminalId, wanted: &str) -> String {
            tokio::time::timeout(WAIT, async {
                loop {
                    let text = self
                        .terminals
                        .tail(terminal, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    if text.contains(wanted) {
                        return text;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{wanted:?} is shown within the wait"))
        }

        fn records(&self) -> Vec<AccountRecord> {
            self.store.lock().unwrap().accounts().unwrap()
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        fn order(&self) -> Vec<IdentityKey> {
            self.settings()
                .accounts
                .providers
                .get(&Provider::Claude)
                .map(|held| held.order.clone())
                .unwrap_or_default()
        }

        fn removed(&self) -> Vec<IdentityKey> {
            self.settings()
                .accounts
                .providers
                .get(&Provider::Claude)
                .map(|held| held.removed.iter().cloned().collect())
                .unwrap_or_default()
        }

        fn write(&self, record: AccountRecord) -> u64 {
            let mut store = self.store.lock().unwrap();
            store
                .write_own_factory(self.me, FactoryBody::Account(record))
                .unwrap()
                .0
        }

        fn kept(&self, id: AccountId, email: &str, removed: bool) -> AccountRecord {
            let directory = self.accounts().join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            AccountRecord {
                id,
                owner: self.me,
                provider: Provider::Claude,
                identity: identity(email),
                email: email.into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed,
            }
        }

        async fn signed_in_as(&self, email: &str) -> (AccountId, Outcome) {
            self.answer(&signed_in(email));
            self.go();
            let (id, _) = self.sign_ins.start().await.unwrap();
            (id, self.ended(id).await)
        }
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        tokio::time::timeout(WAIT, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} within the wait"));
    }

    #[test]
    fn each_outcome_answers_in_the_shape_the_web_reads() {
        let json = |outcome: Outcome| serde_json::to_value(outcome).unwrap();
        assert_eq!(
            json(Outcome::Pending),
            serde_json::json!({"state": "pending"})
        );
        assert_eq!(
            json(Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }),
            serde_json::json!({
                "state": "signed_in",
                "email": "a@example.com",
                "plan": {"subscription": "max", "tier": "default_claude_max_5x"},
            })
        );
        assert_eq!(
            json(Outcome::Duplicate {
                email: "a@example.com".into()
            }),
            serde_json::json!({"state": "duplicate", "email": "a@example.com"})
        );
        assert_eq!(
            json(Outcome::Failed {
                reason: "why".into()
            }),
            serde_json::json!({"state": "failed", "reason": "why"})
        );
    }

    #[tokio::test]
    async fn a_sign_in_makes_a_private_folder_and_holds_claude_auth_login_under_it() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        let dir = rig.accounts().join(id.to_string());
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        let seen = rig.bin().join("login-seen");
        until("the login runs", || seen.exists()).await;
        let seen = std::fs::read_to_string(&seen).unwrap();
        assert_eq!(seen, format!("auth login\n{}\n", dir.display()));
        assert!(rig.terminals.attach(terminal).await.is_ok());
        assert_eq!(rig.sign_ins.outcome(AccountId::random()), None);
        rig.go();
        rig.ended(id).await;
    }

    #[tokio::test]
    async fn the_terminal_says_which_account_is_signed_in_before_the_login_runs() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        let text = rig.shown(terminal, "login started").await;
        let said = text.find(WHICH_ACCOUNT).expect("the line is shown");
        assert!(said < text.find("login started").unwrap(), "{text}");
        rig.go();
        rig.ended(id).await;
    }

    #[tokio::test]
    async fn a_sign_in_that_ends_logged_in_writes_its_record_and_appends_the_identity() {
        let rig = Rig::new();
        let (id, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }
        );
        let dir = rig.accounts().join(id.to_string());
        assert!(dir.is_dir());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        let record = &records[0];
        assert_eq!(record.id, id);
        assert_eq!(record.owner, rig.me);
        assert_eq!(record.provider, Provider::Claude);
        assert_eq!(record.identity, identity("a@example.com"));
        assert_eq!(record.email, "a@example.com");
        assert_eq!(record.plan, plan());
        assert_eq!(record.directory, dir.display().to_string());
        assert_eq!(record.status, AccountStatus::Ready);
        assert!(!record.removed && !record.default_login);
        assert_eq!(rig.order(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn a_sign_in_that_ends_logged_out_writes_nothing_and_its_folder_goes() {
        let rig = Rig::new();
        rig.go();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        assert_eq!(
            rig.ended(id).await,
            Outcome::Failed {
                reason: LoggedOut::NotLoggedIn.said().into()
            }
        );
        assert!(!rig.accounts().join(id.to_string()).exists());
        assert!(rig.records().is_empty());
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn an_answer_with_no_identity_or_none_at_all_fails_with_the_unchecked_sentence() {
        for answer in [
            r#"{"loggedIn": true, "authMethod": "oauth_token", "orgId": "ORG"}"#.to_owned(),
            "not json".to_owned(),
        ] {
            let rig = Rig::new();
            rig.answer(&answer);
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            assert_eq!(
                rig.ended(id).await,
                Outcome::Failed {
                    reason: LoggedOut::Unchecked.said().into()
                },
                "{answer}"
            );
            assert!(!rig.accounts().join(id.to_string()).exists(), "{answer}");
            assert!(rig.records().is_empty(), "{answer}");
        }
    }

    #[tokio::test]
    async fn a_second_sign_in_of_an_identity_held_here_is_a_duplicate_and_its_folder_goes() {
        let rig = Rig::new();
        let (first, _) = rig.signed_in_as("a@example.com").await;
        let version = rig
            .store
            .lock()
            .unwrap()
            .highest_factory_version(rig.me)
            .unwrap();
        let (second, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::Duplicate {
                email: "a@example.com".into()
            }
        );
        assert!(rig.accounts().join(first.to_string()).is_dir());
        assert!(!rig.accounts().join(second.to_string()).exists());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, first);
        assert_eq!(
            rig.store
                .lock()
                .unwrap()
                .highest_factory_version(rig.me)
                .unwrap(),
            version
        );
    }

    #[tokio::test]
    async fn another_identity_signed_in_here_is_a_second_record_after_the_first_in_order() {
        let rig = Rig::new();
        rig.signed_in_as("a@example.com").await;
        let (_, outcome) = rig.signed_in_as("b@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert_eq!(rig.records().len(), 2);
        assert_eq!(
            rig.order(),
            vec![identity("a@example.com"), identity("b@example.com")]
        );
    }

    #[tokio::test]
    async fn a_re_added_identity_reuses_its_removed_folder_and_leaves_the_removed_set() {
        let rig = Rig::new();
        let old = AccountId::random();
        let kept = rig.kept(old, "a@example.com", true);
        let before = rig.write(kept.clone());
        for edit in [
            Edit::AppendAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
            },
            Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
                removed: true,
            },
        ] {
            rig.coordinator.edit(edit).await.unwrap();
        }
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;
        assert_eq!(
            outcome,
            Outcome::SignedIn {
                email: "a@example.com".into(),
                plan: plan(),
            }
        );
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert!(rig.accounts().join(old.to_string()).is_dir());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, old);
        assert!(!records[0].removed);
        assert_eq!(records[0].directory, kept.directory);
        assert_eq!(records[0].plan, plan());
        assert!(
            rig.store
                .lock()
                .unwrap()
                .highest_factory_version(rig.me)
                .unwrap()
                > Some(before)
        );
        assert!(rig.removed().is_empty());
        assert_eq!(rig.order(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn the_sweep_deletes_only_the_folders_no_record_of_this_machine_names() {
        let rig = Rig::new();
        let (named, removed, stray) = (
            AccountId::random(),
            AccountId::random(),
            AccountId::random(),
        );
        rig.write(rig.kept(named, "a@example.com", false));
        rig.write(rig.kept(removed, "b@example.com", true));
        let stray = rig.accounts().join(stray.to_string());
        std::fs::create_dir_all(stray.join("inside")).unwrap();
        std::fs::write(stray.join("inside").join("file"), "x").unwrap();

        sweep(&rig.accounts(), rig.me, &rig.store);

        assert!(rig.accounts().join(named.to_string()).is_dir());
        assert!(rig.accounts().join(removed.to_string()).is_dir());
        assert!(!stray.exists());
    }

    #[tokio::test]
    async fn the_sweep_of_a_machine_with_no_accounts_folder_does_nothing() {
        let rig = Rig::new();
        sweep(&rig.accounts(), rig.me, &rig.store);
        assert!(!rig.accounts().exists());
    }

    #[tokio::test]
    async fn the_sign_in_terminal_is_dropped_when_it_ends_and_neither_its_output_nor_the_token_is_kept()
     {
        let logged = Logged::everywhere();
        let rig = Rig::new();
        rig.answer(&signed_in("a@example.com"));
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, CODE).await;
        rig.go();
        let outcome = rig.ended(id).await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(matches!(
            rig.terminals.attach(terminal).await,
            Err(TerminalError::Unknown(_))
        ));
        let mut kept = Vec::new();
        let mut walk = vec![rig.data.path().join("terminals")];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    kept.push((path, bytes));
                }
            }
        }
        for (path, bytes) in kept {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(CODE), "{} keeps the code", path.display());
            assert!(!text.contains(TOKEN), "{} keeps the token", path.display());
        }
        for record in rig.records() {
            let text = serde_json::to_string(&record).unwrap();
            assert!(!text.contains(TOKEN), "{text}");
        }
        assert!(!serde_json::to_string(&outcome).unwrap().contains(TOKEN));
        let log = logged.text();
        assert!(!log.contains(CODE), "the log holds the code");
        assert!(!log.contains(TOKEN), "the log holds the token");
    }
}
