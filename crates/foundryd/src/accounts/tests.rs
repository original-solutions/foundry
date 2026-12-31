use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use foundry_proto::factory::{AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider};
use foundry_proto::settings::{Edit, Machine, SharedSettings};
use futures::future::BoxFuture;
use tempfile::TempDir;

use super::*;
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::sync::{Conn, Dialer, Peers};
use crate::test_log::Logged;

const WAIT: Duration = Duration::from_secs(20);

fn classified<'a>(
    sent: impl Future<Output = Result<(), CoordinatorError>> + Send + 'a,
) -> BoxFuture<'a, Result<(), NotOrdered>> {
    Box::pin(async move { sent.await.map_err(NotOrdered::from) })
}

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
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals").join("held")) else {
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
            .tempdir_in(crate::test_temp::test_temp_root())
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
                       touch \"$here/checked\"\n\
                       while [ -f \"$here/checking\" ]; do sleep 0.02; done\n\
                       case \"$CLAUDE_CONFIG_DIR\" in */accounts/*) at=\"$CLAUDE_CONFIG_DIR\" ;; *) at=\"$here/default\" ;; esac\n\
                       if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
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
        )
        .with_installers(Installers::stand_in(&data.path().join("install.sh")))
        .with_default_dir(Some(bin.join("default")));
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

    fn rebuilt(&mut self, orders: Arc<dyn Orders>, timing: Timing) {
        self.sign_ins = SignIns::build(
            self.me,
            &self.data.path().join("home"),
            vec![self.bin().join("claude").display().to_string()],
            self.store.clone(),
            self.terminals.clone(),
            orders,
            timing,
        )
        .with_installers(Installers::stand_in(&self.data.path().join("install.sh")));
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
            kind: foundry_proto::factory::AccountKind::Subscription,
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
            reason: NOT_SIGNED_IN.into()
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
                reason: NOT_CHECKED.into()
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

mod a_lapsed_default_login {
    use foundry_proto::factory::AtLimit;
    use foundry_proto::ids::SessionId;

    use super::*;

    fn default_login(rig: &Rig, status: AccountStatus) -> AccountRecord {
        let directory = rig.bin().join("default");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("transcript"), "kept").unwrap();
        let at_limit = (status == AccountStatus::AtLimit).then(|| AtLimit {
            session: SessionId::random(),
            name: "work".into(),
        });
        let record = AccountRecord {
            directory: directory.display().to_string(),
            default_login: true,
            status,
            at_limit,
            ..rig.kept(AccountId::random(), "a@example.com", false)
        };
        rig.write(record.clone());
        record
    }

    fn default_answers(rig: &Rig, answer: &str) {
        std::fs::write(rig.bin().join("default").join("status.json"), answer).unwrap();
    }

    #[tokio::test]
    async fn signed_in_again_moves_its_record_to_the_new_folder() {
        for (before, after) in [
            (AccountStatus::SignedOut, AccountStatus::Ready),
            (AccountStatus::Ready, AccountStatus::Ready),
            (AccountStatus::AtLimit, AccountStatus::AtLimit),
        ] {
            let rig = Rig::new();
            let held = default_login(&rig, before);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(
                matches!(&outcome, Outcome::SignedIn { email, .. } if email == "a@example.com"),
                "{before:?}: {outcome:?}"
            );
            let folder = rig.accounts().join(new.to_string());
            let expected = AccountRecord {
                directory: folder.display().to_string(),
                default_login: false,
                status: after,
                plan: plan(),
                ..held.clone()
            };
            assert_eq!(rig.records(), vec![expected], "{before:?}");
            assert_eq!(
                std::fs::read_to_string(folder.join("status.json")).unwrap(),
                signed_in("a@example.com")
            );
            assert!(!folder.join(SIGNING_IN).exists());
            assert_eq!(rig.order(), vec![identity("a@example.com")]);
            let old = Path::new(&held.directory);
            assert_eq!(
                std::fs::read_to_string(old.join("transcript")).unwrap(),
                "kept"
            );
            assert!(!old.join("status.json").exists());
        }
    }

    #[tokio::test]
    async fn its_new_folder_outlives_the_sweep() {
        let rig = Rig::new();
        default_login(&rig, AccountStatus::SignedOut);
        let (new, _) = rig.signed_in_as("a@example.com").await;

        sweep(&rig.accounts(), &rig.store);

        assert!(rig.accounts().join(new.to_string()).is_dir());
    }

    #[tokio::test]
    async fn that_still_works_or_cannot_be_read_keeps_its_record() {
        for answer in [signed_in("a@example.com"), "not json".to_owned()] {
            let rig = Rig::new();
            let held = default_login(&rig, AccountStatus::Ready);
            default_answers(&rig, &answer);

            let (new, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(
                matches!(&outcome, Outcome::Duplicate { email } if email == "a@example.com"),
                "{answer}: {outcome:?}"
            );
            assert_eq!(rig.records(), vec![held], "{answer}");
            assert!(!rig.accounts().join(new.to_string()).exists());
        }
    }

    #[tokio::test]
    async fn listed_as_signed_out_moves_even_when_it_cannot_be_read() {
        let rig = Rig::new();
        default_login(&rig, AccountStatus::SignedOut);
        default_answers(&rig, "not json");

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert_eq!(rig.records()[0].status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn recorded_in_a_folder_that_is_no_longer_the_default_location_keeps_its_record() {
        for status in [AccountStatus::Ready, AccountStatus::SignedOut] {
            let rig = Rig::new();
            let held = AccountRecord {
                default_login: true,
                status,
                ..rig.kept(AccountId::random(), "a@example.com", false)
            };
            rig.write(held.clone());

            let (_, outcome) = rig.signed_in_as("a@example.com").await;

            assert!(matches!(outcome, Outcome::Duplicate { .. }), "{outcome:?}");
            assert_eq!(rig.records(), vec![held], "{status:?}");
        }
    }

    #[tokio::test]
    async fn is_the_only_signed_out_account_that_moves() {
        let rig = Rig::new();
        let held = AccountRecord {
            status: AccountStatus::SignedOut,
            ..rig.kept(AccountId::random(), "a@example.com", false)
        };
        rig.write(held.clone());

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::Duplicate { .. }), "{outcome:?}");
        assert_eq!(rig.records(), vec![held]);
    }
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
            re_add: None,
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
    std::fs::write(stray.join(SIGNING_IN), "").unwrap();

    sweep(&rig.accounts(), &rig.store);

    assert!(rig.accounts().join(named.to_string()).is_dir());
    assert!(rig.accounts().join(removed.to_string()).is_dir());
    assert!(!stray.exists());
}

#[tokio::test]
async fn the_sweep_of_a_machine_with_no_accounts_folder_does_nothing() {
    let rig = Rig::new();
    sweep(&rig.accounts(), &rig.store);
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

mod a_machine_without_claude {
    use std::io::{Read as _, Write as _};

    use super::*;

    const FAILED: &str = "Claude could not be installed on this machine, so no account was added. Its terminal says why.";

    fn without_claude() -> Rig {
        let rig = Rig::new();
        std::fs::rename(rig.bin().join("claude"), rig.bin().join("away")).unwrap();
        rig
    }

    impl Rig {
        fn installs(&self, script: &str) {
            let bin = self.bin();
            std::fs::write(
                self.data.path().join("install.sh"),
                format!("bin='{}'\n{script}\n", bin.display()),
            )
            .unwrap();
        }

        fn installs_from(&mut self, url: &str) {
            self.sign_ins = SignIns::new(
                self.me,
                &self.data.path().join("home"),
                vec![self.bin().join("claude").display().to_string()],
                self.store.clone(),
                self.terminals.clone(),
                self.coordinator.clone(),
            )
            .with_installers(Installers::from(url));
        }

        fn folders(&self) -> Vec<PathBuf> {
            std::fs::read_dir(self.accounts())
                .map(|found| found.map(|entry| entry.unwrap().path()).collect())
                .unwrap_or_default()
        }

        fn assert_nothing_kept(&self) {
            assert_eq!(self.folders(), [] as [PathBuf; 0]);
            assert!(self.records().is_empty());
            assert!(self.order().is_empty());
            assert!(!self.bin().join("login-seen").exists());
        }

        async fn explains(&self, said: &str) {
            let (id, terminal) = self.sign_ins.start().await.unwrap();
            let text = self.shown(terminal, "Press Enter to close.").await;
            assert!(text.contains(said), "{text}");
            assert!(
                text.contains("Claude could not be installed. Press Enter to close."),
                "{text}"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(self.sign_ins.outcome(id), Some(Outcome::Pending));

            self.terminals
                .input(terminal, bytes::Bytes::from_static(b"\r"))
                .await
                .unwrap();

            let reason = FAILED.to_owned();
            assert_eq!(self.ended(id).await, Outcome::Failed { reason });
            self.assert_nothing_kept();
        }
    }

    #[tokio::test]
    async fn installs_it_in_the_same_terminal_and_then_signs_in() {
        let rig = without_claude();
        rig.installs(
            "[ -t 0 ] || echo 'nothing to answer with'\n\
                 env > \"$bin/installer-env\"\n\
                 echo 'the installer ran'\n\
                 mv \"$bin/away\" \"$bin/claude\"",
        );
        rig.answer(&signed_in("a@example.com"));

        let (id, terminal) = rig.sign_ins.start().await.unwrap();

        let text = rig.shown(terminal, "login started").await;
        let script = rig.data.path().join("install.sh");
        let first = format!(
            "Claude is not installed on this machine. Installing it from file://{}.",
            script.display()
        );
        let at: Vec<_> = [
            first.as_str(),
            "nothing to answer with",
            "the installer ran",
            WHICH_ACCOUNT,
            "login started",
        ]
        .map(|said| text.find(said).unwrap_or_else(|| panic!("{said}: {text}")))
        .into();
        assert!(at.is_sorted(), "{text}");
        let dir = rig.accounts().join(id.to_string());
        assert_eq!(
            std::fs::read_to_string(rig.bin().join("login-seen")).unwrap(),
            format!("auth login\n{}\n", dir.display())
        );
        let env = std::fs::read_to_string(rig.bin().join("installer-env")).unwrap();
        assert!(!env.contains("CLAUDE_CONFIG_DIR"), "{env}");
        rig.go();
        assert!(matches!(rig.ended(id).await, Outcome::SignedIn { .. }));
        assert_eq!(rig.folders(), [dir]);
    }

    #[tokio::test]
    async fn downloads_nothing_once_claude_is_there() {
        let rig = Rig::new();
        rig.installs("touch \"$bin/downloaded\"");

        let (id, terminal) = rig.sign_ins.start().await.unwrap();

        let text = rig.shown(terminal, "login started").await;
        assert!(text.starts_with(WHICH_ACCOUNT), "{text}");
        assert!(!rig.bin().join("downloaded").exists());
        rig.go();
        rig.ended(id).await;
    }

    #[tokio::test]
    async fn explains_an_installer_that_fails() {
        let rig = without_claude();
        rig.installs("echo 'no space left'\nmv \"$bin/away\" \"$bin/claude\"\nexit 7");
        rig.explains("no space left").await;
    }

    #[tokio::test]
    async fn explains_an_installer_that_installs_nothing() {
        let rig = without_claude();
        rig.installs("echo 'all done'");
        rig.explains("all done").await;
    }

    #[tokio::test]
    async fn explains_a_download_that_is_not_there() {
        without_claude().explains("curl: ").await;
    }

    #[tokio::test]
    async fn runs_nothing_of_a_download_that_is_cut_short() {
        let mut rig = without_claude();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/install.sh", listener.local_addr().unwrap());
        let ran = rig.bin().join("ran");
        let script = format!("touch '{}'\n", ran.display());
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]).unwrap();
            let length = script.len() + 100;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{script}"
            )
            .unwrap();
        });
        rig.installs_from(&url);

        rig.explains("curl: ").await;

        served.join().unwrap();
        assert!(!ran.exists());
    }

    #[tokio::test]
    async fn runs_nothing_that_a_redirect_to_plain_http_leads_to() {
        let mut rig = without_claude();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/install.sh", listener.local_addr().unwrap());
        let ran = rig.bin().join("ran");
        let script = format!("touch '{}'\n", ran.display());
        let moved = format!(
            "HTTP/1.1 302 Found\r\nLocation: {url}?moved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let served = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}",
            script.len()
        );
        std::thread::spawn(move || {
            for answer in [moved, served] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        rig.installs_from(&url);

        rig.explains("curl: ").await;

        assert!(!ran.exists());
    }

    #[tokio::test]
    async fn enter_pressed_during_the_install_does_not_close_the_explanation() {
        let rig = without_claude();
        rig.installs(
                "echo installing\nuntil [ -e \"$bin/typed\" ]; do sleep 0.1; done\necho 'no space left'\nexit 7",
            );
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "\ninstalling").await;
        let enter = || bytes::Bytes::from_static(b"\r");
        rig.terminals.input(terminal, enter()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::fs::write(rig.bin().join("typed"), "").unwrap();

        rig.shown(terminal, "Press Enter to close.").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));

        rig.terminals.input(terminal, enter()).await.unwrap();
        let reason = FAILED.to_owned();
        assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_cancel_during_the_install_closes_the_terminal_and_leaves_nothing() {
        let rig = without_claude();
        rig.installs("echo installing\nsleep 600");
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "\ninstalling").await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert!(rig.terminals.tail(terminal, 1024).await.is_err());
        let reason = NOT_SIGNED_IN.to_owned();
        assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn an_install_stopped_in_its_terminal_is_a_sign_in_that_ended() {
        let rig = without_claude();
        rig.installs("echo installing\nsleep 600");
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "\ninstalling").await;

        rig.terminals
            .input(terminal, bytes::Bytes::from_static(b"\x03"))
            .await
            .unwrap();

        let reason = NOT_SIGNED_IN.to_owned();
        assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn a_cancel_after_a_failed_install_leaves_nothing() {
        let rig = without_claude();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "Press Enter to close.").await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        let reason = NOT_SIGNED_IN.to_owned();
        assert_eq!(rig.ended(id).await, Outcome::Failed { reason });
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn the_limit_covers_the_install_and_the_sign_in_together() {
        for (script, reason) in [
            ("echo installing; sleep 600", TOO_LATE),
            ("sleep 1; mv \"$bin/away\" \"$bin/claude\"", TOO_LATE),
            ("exit 1", FAILED),
        ] {
            let mut rig = without_claude();
            rig.installs(script);
            rig.rebuilt(
                rig.coordinator.clone(),
                Timing {
                    deadline: Duration::from_secs(2),
                    ..Timing::DAEMON
                },
            );

            let started = std::time::Instant::now();
            let (id, terminal) = rig.sign_ins.start().await.unwrap();

            let reason = reason.to_owned();
            assert_eq!(rig.ended(id).await, Outcome::Failed { reason }, "{script}");
            assert!(started.elapsed() < Duration::from_millis(2900), "{script}");
            assert!(rig.terminals.tail(terminal, 1024).await.is_err());
            assert_eq!(rig.folders(), [] as [PathBuf; 0], "{script}");
            assert!(rig.records().is_empty());
        }
    }
}

mod cancelled_sign_in {
    use super::*;

    fn not_signed_in() -> Outcome {
        Outcome::Failed {
            reason: NOT_SIGNED_IN.into(),
        }
    }

    #[tokio::test]
    async fn a_cancel_ends_the_terminal_and_leaves_no_folder_and_no_account() {
        let rig = Rig::new();
        rig.answer(&signed_in("me@example.com"));
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "login started").await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert!(rig.terminals.tail(terminal, 1024).await.is_err());
        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.ended(id).await, not_signed_in());
        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert!(!rig.accounts().join(id.to_string()).exists());
        assert!(rig.records().is_empty());
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn a_cancel_while_the_login_is_checked_adds_no_account() {
        let rig = Rig::new();
        rig.answer(&signed_in("me@example.com"));
        std::fs::write(rig.bin().join("checking"), "").unwrap();
        rig.go();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        until("the login is checked", || {
            rig.bin().join("checked").exists()
        })
        .await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        std::fs::remove_file(rig.bin().join("checking")).unwrap();

        assert_eq!(rig.ended(id).await, not_signed_in());
        assert!(!rig.accounts().join(id.to_string()).exists());
        assert!(rig.records().is_empty());
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn a_cancel_of_a_finished_sign_in_changes_nothing() {
        let rig = Rig::new();
        let (first, signed) = rig.signed_in_as("me@example.com").await;
        let (second, duplicate) = rig.signed_in_as("me@example.com").await;
        assert!(matches!(signed, Outcome::SignedIn { .. }), "{signed:?}");
        assert!(
            matches!(duplicate, Outcome::Duplicate { .. }),
            "{duplicate:?}"
        );
        let (records, order) = (rig.records(), rig.order());
        assert_eq!(records.len(), 1, "{records:?}");

        assert_eq!(rig.sign_ins.cancel(first).await, Cancelled::TooLate);
        assert_eq!(rig.sign_ins.cancel(second).await, Cancelled::TooLate);

        assert_eq!(rig.sign_ins.outcome(first), Some(signed));
        assert_eq!(rig.sign_ins.outcome(second), Some(duplicate));
        assert_eq!(rig.records(), records);
        assert_eq!(rig.order(), order);
        assert!(rig.accounts().join(first.to_string()).is_dir());
    }

    #[tokio::test]
    async fn a_cancel_of_a_failed_sign_in_keeps_its_reason() {
        let rig = Rig::new();
        let (id, failed) = {
            rig.answer("not json");
            rig.go();
            let (id, _) = rig.sign_ins.start().await.unwrap();
            (id, rig.ended(id).await)
        };
        assert_eq!(
            failed,
            Outcome::Failed {
                reason: NOT_CHECKED.into()
            }
        );

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert_eq!(rig.sign_ins.outcome(id), Some(failed));
    }

    #[tokio::test]
    async fn a_cancel_of_an_unknown_sign_in_leaves_the_running_one_alone() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start().await.unwrap();
        rig.shown(terminal, "login started").await;

        let unknown = rig.sign_ins.cancel(AccountId::random()).await;

        assert_eq!(unknown, Cancelled::Unknown);
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        assert!(rig.terminals.tail(terminal, 1024).await.is_ok());
    }
}

mod sign_in_hardening;

mod sign_in_round_two {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use foundry_proto::factory::AtLimit;
    use foundry_proto::ids::SessionId;

    use super::sign_in_hardening::{Shut, quick};
    use super::*;

    struct Refusing {
        tries: AtomicUsize,
    }

    impl Orders for Refusing {
        fn edit(&self, _: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                self.tries.fetch_add(1, Ordering::SeqCst);
                Err(CoordinatorError::Refused {
                    reason: "refused in this test".into(),
                    field: None,
                })
            })
        }
    }

    fn mark(folder: &Path) {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join(SIGNING_IN), "").unwrap();
    }

    pub(super) fn shut(rig: &Rig) -> Arc<Shut> {
        Arc::new(Shut {
            coordinator: rig.coordinator.clone(),
            open: AtomicBool::new(false),
            tries: AtomicUsize::new(0),
        })
    }

    pub(super) async fn listed_then_removed(rig: &Rig, email: &str) {
        for edit in [
            Edit::AppendAccount {
                provider: Provider::Claude,
                identity: identity(email),
            },
            Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity(email),
                removed: true,
                re_add: None,
            },
        ] {
            rig.coordinator.edit(edit).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_sign_in_folder_is_marked_while_the_login_runs_and_unmarked_once_its_record_is_written()
     {
        let rig = Rig::new();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        let dir = rig.accounts().join(id.to_string());
        assert!(dir.join(SIGNING_IN).is_file());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let outcome = rig.ended(id).await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(dir.is_dir());
        assert!(!dir.join(SIGNING_IN).exists());
    }

    #[tokio::test]
    async fn the_sweep_keeps_every_folder_no_sign_in_marked_even_with_no_records() {
        let rig = Rig::new();
        let (first, second) = (AccountId::random(), AccountId::random());
        for id in [first, second] {
            let folder = rig.accounts().join(id.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(".credentials.json"), "kept").unwrap();
        }
        assert!(rig.records().is_empty());

        sweep(&rig.accounts(), &rig.store);

        for id in [first, second] {
            let folder = rig.accounts().join(id.to_string());
            assert_eq!(
                std::fs::read_to_string(folder.join(".credentials.json")).unwrap(),
                "kept"
            );
        }
    }

    #[tokio::test]
    async fn the_sweep_keeps_a_marked_folder_a_record_of_another_machine_names() {
        let rig = Rig::new();
        let (other, id) = (MachineId::random(), AccountId::random());
        let record = AccountRecord {
            owner: other,
            ..rig.kept(id, "a@example.com", false)
        };
        mark(&PathBuf::from(&record.directory));
        rig.store
            .lock()
            .unwrap()
            .write_own_factory(other, FactoryBody::Account(record))
            .unwrap();

        sweep(&rig.accounts(), &rig.store);

        assert!(rig.accounts().join(id.to_string()).is_dir());
    }

    #[tokio::test]
    async fn the_sweep_keeps_every_marked_folder_when_the_records_cannot_be_read() {
        let rig = Rig::new();
        let (first, second) = (AccountId::random(), AccountId::random());
        for id in [first, second] {
            mark(&rig.accounts().join(id.to_string()));
        }
        rusqlite::Connection::open(rig.data.path().join("foundry.db"))
            .unwrap()
            .execute_batch("ALTER TABLE factory_records RENAME TO factory_records_gone")
            .unwrap();
        assert!(rig.store.lock().unwrap().accounts().is_err());

        sweep(&rig.accounts(), &rig.store);

        for id in [first, second] {
            assert!(rig.accounts().join(id.to_string()).is_dir());
        }
    }

    #[tokio::test]
    async fn an_order_edit_refused_for_good_is_not_tried_again_and_the_sign_in_ends_signed_in() {
        let mut rig = Rig::new();
        let refusing = Arc::new(Refusing {
            tries: AtomicUsize::new(0),
        });
        let orders: Arc<dyn Orders> = refusing.clone();
        rig.rebuilt(orders, quick());
        let (id, outcome) = rig.signed_in_as("a@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert_eq!(rig.records().len(), 1);
        tokio::time::sleep(quick().again * 6).await;
        assert_eq!(refusing.tries.load(Ordering::SeqCst), 1);
        assert!(!rig.accounts().join(id.to_string()).join(ADDING).exists());
    }

    #[tokio::test]
    async fn a_sign_in_whose_order_edits_never_land_ends_signed_in_once_it_has_waited_to_settle() {
        let mut rig = Rig::new();
        let shut = shut(&rig);
        let orders: Arc<dyn Orders> = shut.clone();
        rig.rebuilt(
            orders,
            Timing {
                settle: Duration::from_millis(400),
                ..quick()
            },
        );
        let (_, outcome) = rig.signed_in_as("a@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(shut.tries.load(Ordering::SeqCst) >= 2);
        assert_eq!(rig.records().len(), 1);
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn a_re_added_identity_whose_record_names_a_moved_home_takes_the_login_into_the_folder_here()
     {
        let rig = Rig::new();
        let old = AccountId::random();
        let stale = PathBuf::from("/elsewhere/home/accounts").join(old.to_string());
        let kept = AccountRecord {
            directory: stale.display().to_string(),
            ..rig.kept(old, "a@example.com", true)
        };
        let folder = rig.accounts().join(old.to_string());
        std::fs::write(folder.join("transcript"), "kept").unwrap();
        rig.write(kept);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert!(!Path::new("/elsewhere").exists());
        assert_eq!(
            std::fs::read_to_string(folder.join("status.json")).unwrap(),
            signed_in("a@example.com")
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("transcript")).unwrap(),
            "kept"
        );
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].directory, folder.display().to_string());
        assert!(!records[0].removed);
    }

    #[tokio::test]
    async fn a_re_add_whose_kept_folder_cannot_take_the_login_fails_and_the_account_stays_removed()
    {
        let rig = Rig::new();
        let old = AccountId::random();
        let kept = rig.kept(old, "a@example.com", true);
        let folder = PathBuf::from(&kept.directory);
        std::fs::remove_dir(&folder).unwrap();
        std::fs::write(&folder, "not a folder").unwrap();
        rig.write(kept);
        listed_then_removed(&rig, "a@example.com").await;

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(
            outcome,
            Outcome::Failed {
                reason: NOT_KEPT.into()
            }
        );
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert_eq!(std::fs::read_to_string(&folder).unwrap(), "not a folder");
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].removed);
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn a_re_add_whose_kept_folder_is_gone_puts_the_login_back_in_a_private_folder_in_its_place()
     {
        let rig = Rig::new();
        let old = AccountId::random();
        let kept = rig.kept(old, "a@example.com", true);
        let folder = PathBuf::from(&kept.directory);
        std::fs::remove_dir(&folder).unwrap();
        rig.write(kept);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert_eq!(
            std::fs::read_to_string(folder.join("status.json")).unwrap(),
            signed_in("a@example.com")
        );
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(!folder.join(SIGNING_IN).exists());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].directory, folder.display().to_string());
        assert!(!records[0].removed);
    }

    #[tokio::test]
    async fn a_re_added_identity_at_its_limit_stays_at_its_limit() {
        let rig = Rig::new();
        let old = AccountId::random();
        let limit = AtLimit {
            session: SessionId::random(),
            name: "session".into(),
        };
        rig.write(AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(limit.clone()),
            ..rig.kept(old, "a@example.com", true)
        });

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].status, AccountStatus::AtLimit);
        assert_eq!(records[0].at_limit, Some(limit));
        assert!(!records[0].removed);
    }
}

mod order_keeper {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::sign_in_hardening::quick;
    use super::sign_in_round_two::{listed_then_removed, shut};
    use super::*;

    struct Refuses {
        coordinator: Arc<Coordinator>,
        refused: IdentityKey,
        tries: AtomicUsize,
    }

    impl Orders for Refuses {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                let (Edit::AppendAccount { identity, .. } | Edit::RemoveAccount { identity, .. }) =
                    &edit
                else {
                    panic!("{edit:?} is not an edit a sign-in sends");
                };
                if *identity == self.refused {
                    self.tries.fetch_add(1, Ordering::SeqCst);
                    return Err(CoordinatorError::Refused {
                        reason: "refused in this test".into(),
                        field: None,
                    });
                }
                self.coordinator.edit(edit).await.map(|_| ())
            })
        }
    }

    fn refuses(rig: &Rig, email: &str) -> Arc<Refuses> {
        Arc::new(Refuses {
            coordinator: rig.coordinator.clone(),
            refused: identity(email),
            tries: AtomicUsize::new(0),
        })
    }

    #[tokio::test]
    async fn a_removal_made_after_a_re_add_that_could_not_leave_the_removed_set_is_kept_when_the_link_opens()
     {
        let mut rig = Rig::new();
        let old = AccountId::random();
        rig.write(rig.kept(old, "a@example.com", true));
        listed_then_removed(&rig, "a@example.com").await;
        let shut = shut(&rig);
        let orders: Arc<dyn Orders> = shut.clone();
        rig.rebuilt(
            orders,
            Timing {
                settle: Duration::from_millis(300),
                ..quick()
            },
        );

        let (new, outcome) = rig.signed_in_as("a@example.com").await;
        rig.coordinator
            .edit(Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
                removed: true,
                re_add: None,
            })
            .await
            .unwrap();
        opened(&mut rig, quick());
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        tokio::time::sleep(quick().recheck * 6).await;
        keeper.abort();

        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        assert_eq!(
            outcome,
            Outcome::Failed {
                reason: NOT_KEPT.into()
            }
        );
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].removed);
    }

    #[tokio::test]
    async fn a_re_add_refused_its_way_out_of_the_removed_set_fails_once_and_the_account_stays_removed()
     {
        let mut rig = Rig::new();
        let old = AccountId::random();
        rig.write(rig.kept(old, "a@example.com", true));
        listed_then_removed(&rig, "a@example.com").await;
        let refuses = refuses(&rig, "a@example.com");
        let orders: Arc<dyn Orders> = refuses.clone();
        rig.rebuilt(orders, quick());

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(
            outcome,
            Outcome::Failed {
                reason: NOT_KEPT.into()
            }
        );
        assert!(!rig.accounts().join(new.to_string()).exists());
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        tokio::time::sleep(quick().recheck * 6).await;
        keeper.abort();

        assert_eq!(refuses.tries.load(Ordering::SeqCst), 1);
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].removed);
    }

    #[tokio::test]
    async fn the_order_keeper_drops_an_edit_the_coordinator_refuses_and_still_sends_the_next() {
        let mut rig = Rig::new();
        let mut folders = Vec::new();
        for email in ["a@example.com", "b@example.com"] {
            let record = rig.kept(AccountId::random(), email, false);
            let folder = PathBuf::from(&record.directory);
            std::fs::write(folder.join(ADDING), "").unwrap();
            rig.write(record);
            folders.push(folder);
        }
        let refuses = refuses(&rig, "a@example.com");
        let orders: Arc<dyn Orders> = refuses.clone();
        rig.rebuilt(orders, quick());

        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        until("the keeper appends the account that is not refused", || {
            rig.order() == vec![identity("b@example.com")]
        })
        .await;
        until("the keeper clears both folders", || {
            folders.iter().all(|folder| pending(folder).is_empty())
        })
        .await;
        tokio::time::sleep(quick().recheck * 6).await;
        keeper.abort();

        assert_eq!(refuses.tries.load(Ordering::SeqCst), 1);
        assert_eq!(rig.order(), vec![identity("b@example.com")]);
    }

    fn opened(rig: &mut Rig, timing: Timing) {
        let orders: Arc<dyn Orders> = rig.coordinator.clone();
        rig.rebuilt(orders, timing);
    }

    fn pending(folder: &Path) -> Vec<&'static str> {
        [ADDING]
            .into_iter()
            .filter(|name| folder.join(name).exists())
            .collect()
    }

    #[tokio::test]
    async fn the_order_keeper_leaves_a_person_s_removal_and_order_as_they_set_them() {
        let mut rig = Rig::new();
        for email in ["a@example.com", "b@example.com"] {
            rig.coordinator
                .edit(Edit::AppendAccount {
                    provider: Provider::Claude,
                    identity: identity(email),
                })
                .await
                .unwrap();
        }
        rig.write(rig.kept(AccountId::random(), "a@example.com", false));
        rig.write(rig.kept(AccountId::random(), "b@example.com", false));
        rig.coordinator
            .edit(Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity("a@example.com"),
                removed: true,
                re_add: None,
            })
            .await
            .unwrap();
        rig.coordinator
            .edit(Edit::SetAccountOrder {
                provider: Provider::Claude,
                order: vec![identity("a@example.com")],
            })
            .await
            .unwrap();
        opened(&mut rig, quick());

        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        tokio::time::sleep(quick().recheck * 6).await;
        keeper.abort();

        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        assert_eq!(rig.order(), vec![identity("a@example.com")]);
    }

    #[tokio::test]
    async fn a_sign_in_whose_order_edits_landed_leaves_nothing_for_the_order_keeper() {
        let mut rig = Rig::new();
        opened(&mut rig, quick());
        let old = AccountId::random();
        rig.write(rig.kept(old, "b@example.com", true));
        listed_then_removed(&rig, "b@example.com").await;

        let (new, outcome) = rig.signed_in_as("a@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        let (_, outcome) = rig.signed_in_as("b@example.com").await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");

        assert!(pending(&rig.accounts().join(new.to_string())).is_empty());
        assert!(pending(&rig.accounts().join(old.to_string())).is_empty());
        assert!(rig.removed().is_empty());
    }

    #[tokio::test]
    async fn edits_a_sign_in_could_not_send_are_sent_by_the_order_keeper_after_a_restart() {
        let mut rig = Rig::new();
        let shut = shut(&rig);
        let orders: Arc<dyn Orders> = shut.clone();
        rig.rebuilt(
            orders,
            Timing {
                settle: Duration::from_millis(300),
                ..quick()
            },
        );
        let mut folders = Vec::new();
        for email in ["a@example.com", "b@example.com"] {
            let (id, outcome) = rig.signed_in_as(email).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            folders.push(rig.accounts().join(id.to_string()));
        }
        for folder in &folders {
            assert_eq!(pending(folder), vec![ADDING]);
        }
        assert!(rig.order().is_empty());

        opened(&mut rig, quick());
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        until("the keeper sends the edits the sign-ins left", || {
            rig.order().len() == 2
        })
        .await;
        until("the keeper clears what it sent", || {
            folders.iter().all(|folder| pending(folder).is_empty())
        })
        .await;
        keeper.abort();

        let mut order = rig.order();
        order.sort();
        assert_eq!(
            order,
            vec![identity("a@example.com"), identity("b@example.com")]
        );
        assert!(rig.removed().is_empty());
    }
}

mod re_add_off_the_lock;

mod un_remove_retried {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::re_add_off_the_lock::{not_kept, re_removal, removed_here, still_removed};
    use super::sign_in_hardening::quick;
    use super::*;

    struct LandedThenOlder {
        coordinator: Arc<Coordinator>,
        tries: AtomicUsize,
    }

    impl Orders for LandedThenOlder {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                    if self.tries.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.coordinator.edit(edit).await.unwrap();
                        return Err(CoordinatorError::NoAnswer {
                            acting: MachineId::random(),
                        });
                    }
                    return Err(CoordinatorError::Older {
                        acting: MachineId::random(),
                        speaks: 1,
                    });
                }
                self.coordinator.edit(edit).await.map(|_| ())
            })
        }
    }

    #[tokio::test]
    async fn an_un_remove_that_landed_unanswered_then_was_answered_older_leaves_a_re_removal_owed()
    {
        let mut rig = Rig::new();
        let old = removed_here(&rig, "a@example.com").await;
        let answers = Arc::new(LandedThenOlder {
            coordinator: rig.coordinator.clone(),
            tries: AtomicUsize::new(0),
        });
        let orders: Arc<dyn Orders> = answers.clone();
        rig.rebuilt(orders, quick());

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(answers.tries.load(Ordering::SeqCst), 2);
        assert!(rig.removed().is_empty());
        let owed = re_removal(&rig, old);
        assert!(owed.exists());
        let orders: Arc<dyn Orders> = rig.coordinator.clone();
        rig.rebuilt(orders, quick());
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        until(
            "the keeper puts the identity back in the removed set",
            || rig.removed() == vec![identity("a@example.com")],
        )
        .await;
        until("the keeper clears what it sent", || !owed.exists()).await;
        keeper.abort();
        still_removed(&rig, old);
    }

    struct Counted {
        coordinator: Arc<Coordinator>,
        removals: AtomicUsize,
    }

    impl Orders for Counted {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                if matches!(edit, Edit::RemoveAccount { .. }) {
                    self.removals.fetch_add(1, Ordering::SeqCst);
                }
                self.coordinator.edit(edit).await.map(|_| ())
            })
        }
    }

    #[tokio::test]
    async fn a_re_add_whose_re_removal_cannot_be_recorded_sends_nothing_and_stays_removed() {
        let mut rig = Rig::new();
        let old = removed_here(&rig, "a@example.com").await;
        std::fs::create_dir(re_removal(&rig, old)).unwrap();
        let counted = Arc::new(Counted {
            coordinator: rig.coordinator.clone(),
            removals: AtomicUsize::new(0),
        });
        let orders: Arc<dyn Orders> = counted.clone();
        rig.rebuilt(orders, quick());

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(counted.removals.load(Ordering::SeqCst), 0);
        still_removed(&rig, old);
    }
}

mod re_add_after_the_local_copy {
    use super::re_add_off_the_lock::{not_kept, removed_here, still_removed};
    use super::sign_in_hardening::quick;
    use super::sign_in_round_two::listed_then_removed;
    use super::*;

    pub(super) struct HeldBack {
        coordinator: Arc<Coordinator>,
        pub(super) held: Mutex<Option<Edit>>,
    }

    impl Orders for HeldBack {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                    *lock(&self.held) = Some(edit);
                    return Ok(());
                }
                self.coordinator.edit(edit).await.map(|_| ())
            })
        }
    }

    pub(super) fn held_back(rig: &mut Rig, timing: Timing) -> Arc<HeldBack> {
        let held = Arc::new(HeldBack {
            coordinator: rig.coordinator.clone(),
            held: Mutex::new(None),
        });
        let orders: Arc<dyn Orders> = held.clone();
        rig.rebuilt(orders, timing);
        held
    }

    #[tokio::test]
    async fn a_re_add_writes_its_live_record_only_once_the_local_copy_has_left_the_removed_set() {
        let mut rig = Rig::new();
        let old = removed_here(&rig, "a@example.com").await;
        let held = held_back(&mut rig, quick());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let (new, _) = rig.sign_ins.start().await.unwrap();
        until("the un-remove is answered", || lock(&held.held).is_some()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        assert_eq!(rig.sign_ins.outcome(new), Some(Outcome::Pending));
        assert!(rig.records().iter().all(|record| record.removed));

        let edit = lock(&held.held).take().unwrap();
        rig.coordinator.edit(edit).await.unwrap();

        assert!(matches!(rig.ended(new).await, Outcome::SignedIn { .. }));
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, old);
        assert!(!records[0].removed);
    }

    #[tokio::test]
    async fn a_re_add_whose_local_copy_never_leaves_the_removed_set_puts_it_back() {
        let mut rig = Rig::new();
        let old = removed_here(&rig, "a@example.com").await;
        let timing = Timing {
            settle: Duration::from_millis(300),
            ..quick()
        };
        held_back(&mut rig, timing);

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        still_removed(&rig, old);
    }

    #[tokio::test]
    async fn a_re_added_default_login_is_an_account_folder_and_no_longer_the_default_login() {
        let rig = Rig::new();
        let old = AccountId::random();
        let kept = AccountRecord {
            directory: rig.data.path().join("dot-claude").display().to_string(),
            default_login: true,
            ..rig.kept(old, "a@example.com", true)
        };
        rig.write(kept);
        listed_then_removed(&rig, "a@example.com").await;

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
        assert!(!records[0].default_login);
        assert_eq!(
            records[0].directory,
            rig.accounts().join("dot-claude").display().to_string()
        );
    }
}

mod fresh_sign_in_of_a_removed_identity {
    use super::re_add_after_the_local_copy::held_back;
    use super::re_add_off_the_lock::not_kept;
    use super::sign_in_hardening::quick;
    use super::sign_in_round_two::listed_then_removed;
    use super::*;

    #[tokio::test]
    async fn a_fresh_sign_in_of_an_identity_removed_elsewhere_takes_it_out_of_the_removed_set() {
        let rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(rig.removed().is_empty());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_of_a_removed_identity_writes_its_record_only_once_the_local_copy_has_left_the_removed_set()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let held = held_back(&mut rig, quick());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let (new, _) = rig.sign_ins.start().await.unwrap();
        until("the un-remove is answered", || lock(&held.held).is_some()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        assert_eq!(rig.sign_ins.outcome(new), Some(Outcome::Pending));
        assert!(rig.records().iter().all(|record| record.removed));

        let edit = lock(&held.held).take().unwrap();
        rig.coordinator.edit(edit).await.unwrap();

        assert!(matches!(rig.ended(new).await, Outcome::SignedIn { .. }));
        assert!(rig.removed().is_empty());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_of_a_removed_identity_whose_local_copy_never_leaves_the_set_fails_and_keeps_it_removed()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let timing = Timing {
            settle: Duration::from_millis(300),
            ..quick()
        };
        held_back(&mut rig, timing);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        kept_removed(&rig, new);
    }

    pub(super) fn kept_removed(rig: &Rig, new: AccountId) {
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(records[0].removed);
        assert_eq!(records[0].id, new);
        let folder = rig.accounts().join(new.to_string());
        assert_eq!(records[0].directory, folder.display().to_string());
        assert!(folder.join("status.json").is_file());
        assert!(!folder.join(ADDING).exists());
        assert!(!folder.join(REMOVING).exists());
    }
}

mod fresh_sign_in_round_three {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::fresh_sign_in_of_a_removed_identity::kept_removed;
    use super::re_add_off_the_lock::{not_kept, stalls};
    use super::sign_in_hardening::quick;
    use super::sign_in_round_two::listed_then_removed;
    use super::*;
    use crate::store::Op;

    enum After {
        Hangs,
        FailsTheWrite(Arc<Mutex<Store>>),
        Unanswered,
    }

    struct UnRemoved {
        coordinator: Arc<Coordinator>,
        after: After,
        sent: Mutex<usize>,
    }

    impl Orders for UnRemoved {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                if !matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                    return self.coordinator.edit(edit).await.map(|_| ());
                }
                let first = {
                    let mut sent = lock(&self.sent);
                    *sent += 1;
                    *sent == 1
                };
                if !first {
                    return Err(CoordinatorError::Refused {
                        reason: "refused in this test".into(),
                        field: None,
                    });
                }
                self.coordinator.edit(edit).await.unwrap();
                match &self.after {
                    After::Hangs => std::future::pending().await,
                    After::FailsTheWrite(store) => {
                        lock(store).fail(Op::ApplyFactory, 1);
                        Ok(())
                    }
                    After::Unanswered => Err(CoordinatorError::NoAnswer {
                        acting: MachineId::random(),
                    }),
                }
            })
        }
    }

    fn un_removed(rig: &mut Rig, after: After, timing: Timing) -> Arc<UnRemoved> {
        let orders = Arc::new(UnRemoved {
            coordinator: rig.coordinator.clone(),
            after,
            sent: Mutex::new(0),
        });
        let dyn_orders: Arc<dyn Orders> = orders.clone();
        rig.rebuilt(dyn_orders, timing);
        orders
    }

    fn short() -> Timing {
        Timing {
            settle: Duration::from_millis(300),
            ..quick()
        }
    }

    fn none_live(rig: &Rig) {
        let records = rig.records();
        assert!(records.iter().all(|record| record.removed), "{records:?}");
    }

    #[tokio::test]
    async fn a_fresh_sign_in_whose_un_remove_landed_but_never_finished_puts_the_identity_back_and_fails()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        un_removed(&mut rig, After::Hangs, short());

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        none_live(&rig);
        kept_removed(&rig, new);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_whose_record_cannot_be_written_after_its_un_remove_puts_the_identity_back()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let store = rig.store.clone();
        un_removed(&mut rig, After::FailsTheWrite(store), quick());

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        none_live(&rig);
        kept_removed(&rig, new);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_whose_un_remove_is_refused_fails_and_the_identity_stays_removed() {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let orders = un_removed(&mut rig, After::Hangs, quick());
        *lock(&orders.sent) = 1;

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        none_live(&rig);
        kept_removed(&rig, new);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_refused_after_an_unanswered_un_remove_leaves_a_return_the_keeper_sends()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        un_removed(&mut rig, After::Unanswered, quick());

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        none_live(&rig);
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        until(
            "the keeper puts the identity back in the removed set",
            || rig.removed() == vec![identity("a@example.com")],
        )
        .await;
        until("the keeper clears what it sent", || {
            !rig.accounts().join(new.to_string()).join(REMOVING).exists()
        })
        .await;
        keeper.abort();
        kept_removed(&rig, new);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_cut_off_after_its_un_remove_landed_leaves_a_return_the_keeper_sends() {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        un_removed(&mut rig, After::Hangs, quick());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let (new, _) = rig.sign_ins.start().await.unwrap();
        until("the un-remove lands", || rig.removed().is_empty()).await;

        let orders: Arc<dyn Orders> = rig.coordinator.clone();
        rig.rebuilt(orders, quick());
        let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
        until(
            "the keeper puts the identity back in the removed set",
            || rig.removed() == vec![identity("a@example.com")],
        )
        .await;
        keeper.abort();
        none_live(&rig);
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0].id, new);
    }

    #[tokio::test]
    async fn another_sign_in_ends_while_a_fresh_sign_in_of_a_removed_identity_waits_on_its_un_remove()
     {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let stalls = stalls(&rig, "a@example.com");
        let orders: Arc<dyn Orders> = stalls.clone();
        rig.rebuilt(orders, quick());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let (fresh, _) = rig.sign_ins.start().await.unwrap();
        until("the fresh sign-in sends its un-remove", || {
            stalls.tries.load(Ordering::SeqCst) >= 1
        })
        .await;

        let (other, outcome) = rig.signed_in_as("b@example.com").await;

        assert!(
            matches!(&outcome, Outcome::SignedIn { email, .. } if email == "b@example.com"),
            "{outcome:?}"
        );
        assert!(rig.accounts().join(other.to_string()).is_dir());
        assert_eq!(rig.sign_ins.outcome(fresh), Some(Outcome::Pending));
        stalls.open.store(true, Ordering::SeqCst);
        let outcome = rig.ended(fresh).await;
        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(rig.removed().is_empty());
        let live: Vec<_> = rig.records().into_iter().filter(|r| !r.removed).collect();
        assert_eq!(live.len(), 2, "{live:?}");
    }

    #[tokio::test]
    async fn a_second_fresh_sign_in_of_a_removed_identity_being_brought_back_is_a_duplicate() {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let stalls = stalls(&rig, "a@example.com");
        let orders: Arc<dyn Orders> = stalls.clone();
        rig.rebuilt(orders, quick());
        rig.answer(&signed_in("a@example.com"));
        rig.go();
        let (first, _) = rig.sign_ins.start().await.unwrap();
        until("the fresh sign-in sends its un-remove", || {
            stalls.tries.load(Ordering::SeqCst) >= 1
        })
        .await;

        let (second, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(
            matches!(&outcome, Outcome::Duplicate { email } if email == "a@example.com"),
            "{outcome:?}"
        );
        assert!(!rig.accounts().join(second.to_string()).exists());
        stalls.open.store(true, Ordering::SeqCst);
        assert!(matches!(rig.ended(first).await, Outcome::SignedIn { .. }));
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
        assert_eq!(records[0].id, first);
    }

    struct Counted {
        coordinator: Arc<Coordinator>,
        un_removes: AtomicUsize,
    }

    impl Orders for Counted {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            classified(async move {
                if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                    self.un_removes.fetch_add(1, Ordering::SeqCst);
                }
                self.coordinator.edit(edit).await.map(|_| ())
            })
        }
    }

    #[tokio::test]
    async fn a_fresh_sign_in_whose_removed_record_cannot_be_written_stops_before_its_un_remove() {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let counted = Arc::new(Counted {
            coordinator: rig.coordinator.clone(),
            un_removes: AtomicUsize::new(0),
        });
        let orders: Arc<dyn Orders> = counted.clone();
        rig.rebuilt(orders, quick());
        rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);

        let (new, outcome) = rig.signed_in_as("a@example.com").await;

        assert_eq!(outcome, not_kept());
        assert_eq!(rig.removed(), vec![identity("a@example.com")]);
        assert!(rig.records().is_empty());
        assert!(!rig.accounts().join(new.to_string()).exists());
        assert_eq!(counted.un_removes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_fresh_sign_in_that_failed_is_re_added_by_the_next_sign_in() {
        let mut rig = Rig::new();
        listed_then_removed(&rig, "a@example.com").await;
        let orders = un_removed(&mut rig, After::Hangs, quick());
        *lock(&orders.sent) = 1;
        let (failed, _) = rig.signed_in_as("a@example.com").await;
        let orders: Arc<dyn Orders> = rig.coordinator.clone();
        rig.rebuilt(orders, quick());

        let (_, outcome) = rig.signed_in_as("a@example.com").await;

        assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        assert!(rig.removed().is_empty());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
        assert_eq!(records[0].id, failed);
    }
}

mod sign_in_failure_words {
    use super::*;

    #[test]
    fn each_sign_in_failure_reads_as_the_spec_quotes_it() {
        assert_eq!(
            NOT_SIGNED_IN,
            "The sign-in ended before Claude Code was logged in, so no account was added. Start it again and finish the login in its terminal."
        );
        assert_eq!(
            NOT_CHECKED,
            "The sign-in could not be checked, so no account was added. Start it again; if it fails again, this machine's daemon log says why."
        );
        assert_eq!(
            NOT_KEPT,
            "The login worked, but the account could not be kept on this machine, so it was not added. Start the sign-in again; if it fails again, this machine's daemon log says why."
        );
        assert_eq!(
            TOO_LATE,
            "The sign-in was not finished within 15 minutes, so it was ended. Start it again."
        );
    }

    #[tokio::test]
    async fn a_login_whose_folder_cannot_be_unmarked_says_it_was_not_kept() {
        let rig = Rig::new();
        rig.answer(&signed_in("a@example.com"));
        let (id, _) = rig.sign_ins.start().await.unwrap();
        let dir = rig.accounts().join(id.to_string());
        std::fs::create_dir_all(dir.join(ADDING).join("in-the-way")).unwrap();
        rig.go();
        assert_eq!(
            rig.ended(id).await,
            Outcome::Failed {
                reason: NOT_KEPT.into()
            }
        );
        assert!(!dir.exists());
        assert!(rig.records().is_empty());
        assert!(rig.order().is_empty());
    }

    #[tokio::test]
    async fn a_failed_sign_in_says_what_happened_to_the_sign_in_not_that_sessions_cannot_start() {
        let rig = Rig::new();
        rig.go();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        let not_signed_in = rig.ended(id).await;
        assert_eq!(
            not_signed_in,
            Outcome::Failed {
                reason: NOT_SIGNED_IN.into()
            }
        );

        let rig = Rig::new();
        rig.answer("not json");
        rig.go();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        let not_checked = rig.ended(id).await;
        assert_eq!(
            not_checked,
            Outcome::Failed {
                reason: NOT_CHECKED.into()
            }
        );

        for reason in [NOT_SIGNED_IN, NOT_CHECKED, NOT_KEPT, TOO_LATE] {
            assert!(!reason.contains("sessions cannot start"), "{reason}");
        }
    }
}
