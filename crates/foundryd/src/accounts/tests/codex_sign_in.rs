use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bytes::Bytes;
use foundry_proto::factory::{AccountKind, AtLimit};
use foundry_proto::ids::SessionId;
use futures::stream;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::*;
use crate::test_log::Logged;

const WAIT: Duration = Duration::from_secs(20);

const SECRET: &str = "a-token-only-codex-may-read";

const SAID: &str = "a-status-text-nobody-keeps";

const STUCK: &str = "a-reason-only-the-log-gives";

pub(crate) const REFUSAL: &str = "vps runs an older Foundry, which cannot run Codex. Update it, or remove it from the fleet, then try again.";

pub(crate) struct Opened {
    pub(crate) argv: Vec<String>,
    env: Vec<(String, String)>,
    home: PathBuf,
    config: Option<String>,
    marked: bool,
    mode: u32,
}

#[derive(Default)]
pub(crate) struct Plain {
    pub(crate) opened: Mutex<Vec<Opened>>,
    running: Mutex<HashMap<TerminalId, tokio::process::Child>>,
    groups: Mutex<HashMap<TerminalId, i32>>,
    refuses: AtomicBool,
    stuck: AtomicBool,
}

impl Plain {
    fn shut(&self, terminal: TerminalId) {
        let group = lock(&self.groups)[&terminal];
        killpg(Pid::from_raw(group), Signal::SIGKILL).unwrap();
    }

    pub(crate) fn sticks(&self, stuck: bool) {
        self.stuck.store(stuck, Ordering::SeqCst);
    }

    pub(crate) fn holds_open(&self, terminal: TerminalId) -> bool {
        lock(&self.groups).contains_key(&terminal)
    }
}

impl Holds for Plain {
    fn hold<'a>(
        &'a self,
        argv: &'a [String],
        env: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
        Box::pin(async move {
            let id = TerminalId::random();
            if self.refuses.load(Ordering::SeqCst) {
                return Err(TerminalError::Refused {
                    id,
                    reason: "no room".into(),
                });
            }
            let home = env
                .iter()
                .find(|(name, _)| name == "CODEX_HOME")
                .map(|(_, value)| PathBuf::from(value))
                .expect("a Codex terminal has a CODEX_HOME");
            lock(&self.opened).push(Opened {
                argv: argv.to_vec(),
                env: env.to_vec(),
                config: std::fs::read_to_string(home.join("config.toml")).ok(),
                marked: home.join(SIGNING_IN).exists(),
                mode: std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                home,
            });
            let child = tokio::process::Command::new(&argv[0])
                .args(&argv[1..])
                .envs(env.iter().cloned())
                .stdin(std::process::Stdio::null())
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let group = i32::try_from(child.id().unwrap()).unwrap();
            lock(&self.groups).insert(id, group);
            lock(&self.running).insert(id, child);
            Ok(id)
        })
    }
}

impl Watched for Plain {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
        Box::pin(async move {
            let mut child = lock(&self.running)
                .remove(&terminal)
                .ok_or(TerminalError::Unknown(terminal))?;
            let output: Output = stream::once(async move {
                let _ = child.wait().await;
                Ok(Bytes::new())
            })
            .boxed();
            Ok(output)
        })
    }

    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
        Box::pin(async move {
            if self.stuck.load(Ordering::SeqCst) {
                return Err(TerminalError::Refused {
                    id: terminal,
                    reason: STUCK.into(),
                });
            }
            if let Some(group) = lock(&self.groups).remove(&terminal) {
                let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
            }
            Ok(())
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Takes,
    Refuses,
    Older,
    Passes,
    Hangs,
    HoldsReAdds,
    LosesReAdds,
}

pub(crate) struct Fleet {
    store: Arc<Mutex<Store>>,
    answer: Mutex<Answer>,
    asked: Mutex<Vec<Edit>>,
    opened_when_asked: Mutex<Vec<usize>>,
    plain: Arc<Plain>,
}

impl Fleet {
    fn takes(&self, edit: &Edit) {
        let mut store = lock(&self.store);
        let mut held = store.settings().unwrap();
        held.seq += 1;
        match edit.clone() {
            Edit::AppendAccount { provider, identity } => {
                let order = &mut held.accounts.providers.entry(provider).or_default().order;
                if !order.contains(&identity) {
                    order.push(identity);
                }
            }
            Edit::RemoveAccount {
                provider,
                identity,
                removed,
                ..
            } => {
                let entry = held.accounts.providers.entry(provider).or_default();
                if removed {
                    entry.removed.insert(identity);
                } else {
                    entry.removed.remove(&identity);
                    entry.disabled.remove(&identity);
                }
            }
            other => panic!("a sign-in sent {other:?}"),
        }
        store.apply_settings(held).unwrap();
    }
}

impl Orders for Fleet {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        Box::pin(async move {
            lock(&self.asked).push(edit.clone());
            let opened = lock(&self.plain.opened).len();
            lock(&self.opened_when_asked).push(opened);
            let answer = *lock(&self.answer);
            let re_adds = matches!(edit, Edit::RemoveAccount { removed: false, .. });
            match answer {
                Answer::HoldsReAdds if re_adds => {
                    while *lock(&self.answer) == Answer::HoldsReAdds {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    self.takes(&edit);
                    Ok(())
                }
                Answer::LosesReAdds if re_adds => {
                    self.takes(&edit);
                    Err(NotOrdered::Passing("the answer was lost".into()))
                }
                Answer::Takes | Answer::HoldsReAdds | Answer::LosesReAdds => {
                    self.takes(&edit);
                    Ok(())
                }
                Answer::Refuses => Err(NotOrdered::Refused(REFUSAL.into())),
                Answer::Older => Err(NotOrdered::Older("the hub is older".into())),
                Answer::Passes => Err(NotOrdered::Passing("not linked".into())),
                Answer::Hangs => std::future::pending().await,
            }
        })
    }
}

pub(crate) struct Rig {
    data: tempfile::TempDir,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    pub(crate) plain: Arc<Plain>,
    fleet: Arc<Fleet>,
    pub(crate) sign_ins: SignIns,
}

fn quick() -> Timing {
    Timing {
        deadline: Duration::from_secs(60),
        kept: Duration::from_secs(3600),
        again: Duration::from_millis(50),
        settle: Duration::from_secs(60),
        recheck: Duration::from_millis(100),
        status: Duration::from_secs(10),
    }
}

fn work() -> IdentityKey {
    IdentityKey::new("chatgpt", "Work")
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self::timed(quick())
    }

    fn timed(timing: Timing) -> Self {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let bin = data.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let codex = bin.join("codex");
        std::fs::write(
            &codex,
            format!(
                "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     printf '%s|%s\\n' \"$*\" \"$CODEX_HOME\" >> \"$here/ran\"\n\
                     case \"$*\" in\n\
                     'login status')\n\
                       while [ -f \"$here/checking\" ]; do sleep 0.02; done\n\
                       echo '{SAID}'\n\
                       if [ -f \"$here/exit\" ]; then exit \"$(cat \"$here/exit\")\"; fi\n\
                       [ -f \"$CODEX_HOME/auth.json\" ] && exit 0\n\
                       exit 1 ;;\n\
                     'login'|'login --device-auth')\n\
                       while [ ! -f \"$here/go\" ]; do sleep 0.02; done\n\
                       if [ -f \"$here/finishes\" ]; then\n\
                         rm -f \"$CODEX_HOME/auth.json\"\n\
                         printf '{SECRET}' > \"$CODEX_HOME/auth.json\"\n\
                         chmod 000 \"$CODEX_HOME/auth.json\"\n\
                       fi\n\
                       while [ -f \"$here/lingers\" ]; do sleep 0.02; done\n\
                       exit 0 ;;\n\
                     esac\n\
                     exit 9\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plain = Arc::new(Plain::default());
        let fleet = Arc::new(Fleet {
            store: store.clone(),
            answer: Mutex::new(Answer::Takes),
            asked: Mutex::new(Vec::new()),
            opened_when_asked: Mutex::new(Vec::new()),
            plain: plain.clone(),
        });
        let sign_ins = SignIns::build(
            me,
            &data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            store.clone(),
            plain.clone(),
            fleet.clone(),
            timing,
        )
        .with_installers(Installers::stand_in(&bin.join("install.sh")))
        .with_codex(vec![codex.display().to_string()]);
        Self {
            data,
            me,
            store,
            plain,
            fleet,
            sign_ins,
        }
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.data.path().join("bin").join(name)
    }

    fn accounts(&self) -> PathBuf {
        self.data.path().join("home").join("accounts")
    }

    fn folders(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.accounts())
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn answers(&self, answer: Answer) {
        *lock(&self.fleet.answer) = answer;
    }

    pub(crate) fn finishes(&self) {
        std::fs::write(self.bin("finishes"), "").unwrap();
        self.go();
    }

    pub(crate) fn go(&self) {
        std::fs::write(self.bin("go"), "").unwrap();
    }

    pub(crate) fn uninstalls_codex(&self) {
        std::fs::rename(self.bin("codex"), self.bin("away")).unwrap();
    }

    pub(crate) fn installs(&self, script: &str) {
        let bin = self.data.path().join("bin");
        std::fs::write(
            self.bin("install.sh"),
            format!("bin='{}'\n{script}\n", bin.display()),
        )
        .unwrap();
    }

    pub(crate) fn opens_no_terminal(&self) {
        self.plain.refuses.store(true, Ordering::SeqCst);
    }

    fn running(&self, codex: &str) -> SignIns {
        SignIns::build(
            self.me,
            &self.data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            self.store.clone(),
            self.plain.clone(),
            self.fleet.clone(),
            quick(),
        )
        .with_installers(Installers::stand_in(&self.bin("install.sh")))
        .with_codex(vec![codex.to_owned()])
    }

    fn exits(&self, code: i32) {
        std::fs::write(self.bin("exit"), code.to_string()).unwrap();
    }

    fn ran(&self) -> Vec<(String, PathBuf)> {
        std::fs::read_to_string(self.bin("ran"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let (argv, home) = line.split_once('|').unwrap();
                (argv.to_owned(), PathBuf::from(home))
            })
            .collect()
    }

    pub(crate) async fn outcome(&self, id: AccountId) -> Outcome {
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

    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        tokio::time::timeout(WAIT, async {
            while !done(self) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} within the wait"));
    }

    async fn signed(&self) -> (AccountId, Outcome) {
        let (id, _) = self.sign_ins.start_codex("Work", false).await.unwrap();
        (id, self.outcome(id).await)
    }

    pub(crate) fn records(&self) -> Vec<AccountRecord> {
        lock(&self.store).accounts().unwrap()
    }

    fn version(&self) -> Option<u64> {
        lock(&self.store).highest_factory_version(self.me).unwrap()
    }

    fn codex_settings(&self) -> foundry_proto::settings::ProviderAccounts {
        lock(&self.store)
            .settings()
            .unwrap()
            .accounts
            .providers
            .get(&Provider::Codex)
            .cloned()
            .unwrap_or_default()
    }

    fn write(&self, record: &AccountRecord) {
        lock(&self.store)
            .write_own_factory(self.me, FactoryBody::Account(record.clone()))
            .unwrap();
    }

    fn has(&self, status: AccountStatus, signed_in: bool) -> AccountRecord {
        let id = AccountId::random();
        let directory = self.accounts().join(id.to_string());
        private_folder(&directory).unwrap();
        std::fs::write(directory.join("config.toml"), "kept = true\n").unwrap();
        std::fs::create_dir(directory.join("sessions")).unwrap();
        std::fs::write(directory.join("sessions").join("one.jsonl"), "a talk").unwrap();
        if signed_in {
            std::fs::write(directory.join("auth.json"), SECRET).unwrap();
        }
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: self.me,
            provider: Provider::Codex,
            identity: work(),
            email: "Work".into(),
            plan: Plan::default(),
            directory: directory.display().to_string(),
            default_login: false,
            status,
            at_limit: (status == AccountStatus::AtLimit).then(|| AtLimit {
                session: SessionId::random(),
                name: "a session".into(),
            }),
            removed: false,
        };
        self.write(&record);
        record
    }

    fn had(&self, status: AccountStatus) -> AccountRecord {
        let record = AccountRecord {
            removed: true,
            ..self.has(status, true)
        };
        self.write(&record);
        self.fleet.takes(&Edit::RemoveAccount {
            provider: Provider::Codex,
            identity: work(),
            removed: true,
            re_add: None,
        });
        record
    }

    async fn re_adds(&self) {
        tokio::time::timeout(WAIT, async {
            while !lock(&self.fleet.asked)
                .iter()
                .any(|edit| matches!(edit, Edit::RemoveAccount { removed: false, .. }))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the re-add is asked for within the wait");
    }
}

mod not_installed {
    use super::*;

    const FAILED: &str = "Codex could not be installed on this machine, so no account was added. Its terminal says why.";

    const FAILED_AGAIN: &str =
        "Codex could not be installed on this machine, so nothing changed. Its terminal says why.";

    #[tokio::test]
    async fn it_is_installed_without_the_accounts_folder_and_then_signed_in_to() {
        for (device_auth, login) in [(false, "login"), (true, "login --device-auth")] {
            let rig = Rig::new();
            rig.uninstalls_codex();
            rig.installs("env > \"$bin/installer-env\"\nmv \"$bin/away\" \"$bin/codex\"");
            rig.finishes();

            let (id, _) = rig.sign_ins.start_codex("Work", device_auth).await.unwrap();

            assert_eq!(rig.outcome(id).await, signed_in());
            let folder = rig.accounts().join(id.to_string());
            assert_eq!(rig.ran()[0], (login.to_owned(), folder.clone()));
            assert_eq!(rig.folders(), std::slice::from_ref(&folder));
            assert_eq!(rig.records().len(), 1);
            let opened = &lock(&rig.plain.opened)[0];
            let home = ("CODEX_HOME".to_owned(), folder.display().to_string());
            assert!(opened.env.contains(&home), "{:?}", opened.env);
            let env = std::fs::read_to_string(rig.bin("installer-env")).unwrap();
            let set = |name: &str| {
                env.lines()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            };
            assert_eq!(set("CODEX_HOME"), None);
            assert_eq!(set("CLAUDE_CONFIG_DIR"), None);
            assert_eq!(set("CODEX_NON_INTERACTIVE"), Some("1"));
        }
    }

    #[tokio::test]
    async fn a_first_sign_in_says_the_install_failed_and_leaves_no_folder_and_no_record() {
        for script in ["exit 5", "true"] {
            let rig = Rig::new();
            rig.uninstalls_codex();
            rig.installs(script);

            let (_, outcome) = rig.signed().await;

            assert_eq!(outcome, failed(FAILED));
            assert!(rig.folders().is_empty());
            assert!(rig.records().is_empty());
            assert!(rig.ran().is_empty());
            assert_eq!(rig.codex_settings().order, [work()]);
        }
    }

    #[tokio::test]
    async fn an_account_already_on_the_machine_is_untouched() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, true);
        let folder = PathBuf::from(&record.directory);
        let (before, version) = (contents(&folder), rig.version());
        rig.uninstalls_codex();

        let (_, outcome) = rig.signed().await;

        assert_eq!(outcome, failed(FAILED_AGAIN));
        assert_eq!(contents(&folder), before);
        assert_eq!(rig.folders(), [folder]);
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }

    #[tokio::test]
    async fn an_account_already_on_the_machine_is_untouched_by_a_cancel_during_the_install() {
        for signed_in_before in [false, true] {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, signed_in_before);
            let folder = PathBuf::from(&record.directory);
            let (before, version) = (contents(&folder), rig.version());
            rig.uninstalls_codex();
            rig.installs("touch \"$bin/installing\"\nexec sleep 600");
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.until("the installer runs", |rig| rig.bin("installing").exists())
                .await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
            assert_eq!(contents(&folder), before);
            assert_eq!(rig.folders(), [folder]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }

    #[tokio::test]
    async fn an_account_removed_from_the_machine_stays_removed() {
        let rig = Rig::new();
        let record = rig.had(AccountStatus::Ready);
        let folders = rig.folders();
        rig.uninstalls_codex();

        let (_, outcome) = rig.signed().await;

        assert_eq!(outcome, failed(FAILED));
        assert_eq!(rig.folders(), folders);
        assert_eq!(rig.records(), [record]);
        assert!(rig.codex_settings().removed.contains(&work()));
    }

    #[tokio::test]
    async fn a_terminal_that_does_not_open_leaves_no_folder() {
        let rig = Rig::new();
        rig.uninstalls_codex();
        rig.opens_no_terminal();

        let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert!(matches!(error, SignInError::Terminal(_)), "{error}");
        assert!(rig.folders().is_empty());
    }

    #[tokio::test]
    async fn a_bare_name_is_looked_up_on_the_daemons_path() {
        let rig = Rig::new();

        rig.running("a-codex-nobody-installed")
            .start_codex("Work", false)
            .await
            .unwrap();

        let argv = lock(&rig.plain.opened)[0].argv.clone();
        assert_eq!(argv[..2], ["sh", "-c"]);
        assert_eq!(
            argv[argv.len() - 2..],
            ["a-codex-nobody-installed", "login"]
        );

        rig.running("true")
            .start_codex("Work", false)
            .await
            .unwrap();

        assert_eq!(lock(&rig.plain.opened)[1].argv, ["true", "login"]);
    }

    #[tokio::test]
    async fn a_program_that_is_there_but_does_not_start_is_not_called_missing() {
        let rig = Rig::new();
        rig.opens_no_terminal();
        std::fs::set_permissions(rig.bin("codex"), std::fs::Permissions::from_mode(0o644)).unwrap();

        let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert!(matches!(error, SignInError::Terminal(_)), "{error}");
    }

    #[test]
    fn a_program_is_looked_for_in_every_folder_of_the_search_path() {
        let root = tempfile::tempdir().unwrap();
        let [empty, folder, dangling, holds] =
            ["empty", "folder", "dangling", "holds"].map(|name| root.path().join(name));
        for dir in [&empty, &folder, &dangling, &holds] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::create_dir(folder.join("codex")).unwrap();
        std::os::unix::fs::symlink(root.path().join("gone"), dangling.join("codex")).unwrap();
        std::fs::write(holds.join("codex"), "").unwrap();
        let lacks = |dirs: &[&Path]| {
            let search = std::env::join_paths(dirs).unwrap();
            lacks_program(&["codex".to_owned()], Some(&search))
        };

        assert!(lacks(&[&empty, &folder, &dangling]));
        assert!(!lacks(&[&empty, &folder, &dangling, &holds]));
        assert!(!lacks_program(&["codex".to_owned()], None));
        assert!(!lacks_program(&[], Some(holds.as_os_str())));
    }

    #[test]
    fn a_program_in_a_folder_the_daemon_may_not_read_is_not_called_missing() {
        let root = tempfile::tempdir().unwrap();
        let shut = root.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::write(shut.join("codex"), "").unwrap();
        let mode = |bits| {
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(bits)).unwrap();
        };

        mode(0o000);
        let lacks = lacks_program(&["codex".to_owned()], Some(shut.as_os_str()));
        mode(0o700);

        assert!(!lacks);
    }
}

fn contents(dir: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            found.extend(
                contents(&entry.path())
                    .into_iter()
                    .map(|(inner, size)| (format!("{name}/{inner}"), size)),
            );
        } else {
            found.push((name, entry.metadata().unwrap().len()));
        }
    }
    found.sort();
    found
}

fn signed_in() -> Outcome {
    Outcome::SignedIn {
        email: "Work".into(),
        plan: Plan::default(),
    }
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed {
        reason: reason.into(),
    }
}

mod cancelled_codex_sign_in {
    use super::*;

    impl Rig {
        fn holds_the_check(&self) {
            std::fs::write(self.bin("checking"), "").unwrap();
        }

        fn lets_the_check_go(&self) {
            std::fs::remove_file(self.bin("checking")).unwrap();
        }

        async fn stands(&self, id: AccountId, was: AccountRecord) {
            assert_eq!(self.outcome(id).await, signed_in());
            let [now] = <[_; 1]>::try_from(self.records()).unwrap();
            assert_eq!(now.status, AccountStatus::Ready);
            assert_eq!((now.id, now.directory), (was.id, was.directory));
        }

        fn checks(&self) -> usize {
            let ran = self.ran();
            ran.iter()
                .filter(|(argv, _)| argv == "login status")
                .count()
        }
    }

    #[tokio::test]
    async fn a_cancelled_first_sign_in_leaves_no_folder_and_no_record() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert!(!rig.plain.holds_open(terminal));
        assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
        assert_eq!(rig.checks(), 0);
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
    }

    #[tokio::test]
    async fn a_first_sign_in_cancelled_while_its_login_is_checked_leaves_nothing() {
        let rig = Rig::new();
        rig.holds_the_check();
        rig.finishes();
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.until("the login is checked", |rig| rig.checks() == 1)
            .await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        rig.lets_the_check_go();

        assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_again_keeps_the_account_its_folder_and_its_status() {
        for status in [AccountStatus::SignedOut, AccountStatus::Ready] {
            let rig = Rig::new();
            let record = rig.has(status, true);
            let folder = PathBuf::from(&record.directory);
            let (before, version) = (contents(&folder), rig.version());
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
            assert_eq!(contents(&folder), before);
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_cancelled_while_its_new_login_is_checked_stands() {
        for signed_in_before in [false, true] {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, signed_in_before);
            rig.holds_the_check();
            rig.finishes();
            let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.until("the login is checked", |rig| rig.checks() == 1)
                .await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            rig.lets_the_check_go();

            rig.stands(id, record).await;
        }
    }

    #[tokio::test]
    async fn a_sign_in_again_cancelled_once_codex_wrote_its_new_login_stands() {
        for signed_in_before in [false, true] {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, signed_in_before);
            let folder = PathBuf::from(&record.directory);
            let before = codex_auth::login_file(&folder);
            assert_eq!(before.is_some(), signed_in_before);
            std::fs::write(rig.bin("lingers"), "").unwrap();
            rig.finishes();
            let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            rig.until("the new login is written", |_| {
                let now = codex_auth::login_file(&folder);
                now.is_some() && now != before
            })
            .await;
            assert!(rig.plain.holds_open(terminal));

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);

            assert!(!rig.plain.holds_open(terminal));
            rig.stands(id, record).await;
        }
    }

    #[tokio::test]
    async fn a_cancel_whose_terminal_stays_open_says_so_and_the_next_one_ends_it() {
        let rig = Rig::new();
        let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.plain.sticks(true);

        for _ in 0..2 {
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::StillOpen);
            assert!(rig.plain.holds_open(terminal));
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        }
        rig.plain.sticks(false);

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert!(!rig.plain.holds_open(terminal));
        assert_eq!(rig.outcome(id).await, failed(CODEX_NOT_SIGNED_IN));
        assert!(rig.folders().is_empty());
    }

    #[tokio::test]
    async fn a_terminal_that_stays_open_after_the_new_login_is_told_before_the_login_is() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        let folder = PathBuf::from(&record.directory);
        std::fs::write(rig.bin("lingers"), "").unwrap();
        rig.finishes();
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.until("the new login is written", |_| {
            codex_auth::login_file(&folder).is_some()
        })
        .await;
        rig.plain.sticks(true);

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::StillOpen);
        rig.plain.sticks(false);

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
        rig.stands(id, record).await;
    }

    #[tokio::test]
    async fn a_sign_in_again_cancelled_with_no_login_in_its_folder_is_ended() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::Ready, true);
        let folder = PathBuf::from(&record.directory);
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        std::fs::remove_file(folder.join("auth.json")).unwrap();
        assert_eq!(codex_auth::login_file(&folder), None);

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
        assert!(folder.is_dir());
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn a_cancel_with_no_login_file_holds_when_the_check_passes() {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        let folder = PathBuf::from(&record.directory);
        rig.exits(0);
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(AGAIN_NOT_SIGNED_IN));
        assert_eq!(rig.checks(), 1);
        assert_eq!(codex_auth::login_file(&folder), None);
        assert_eq!(rig.records(), [record]);
    }

    #[tokio::test]
    async fn a_new_login_that_fails_its_check_is_never_told_as_nothing_changed() {
        for (exit, reason) in [(1, NEW_LOGIN_REFUSED), (2, NEW_LOGIN_UNCHECKED)] {
            for signed_in_before in [false, true] {
                for cancels in [false, true] {
                    let rig = Rig::new();
                    let record = rig.has(AccountStatus::SignedOut, signed_in_before);
                    rig.exits(exit);
                    rig.holds_the_check();
                    rig.finishes();
                    let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
                    rig.until("the login is checked", |rig| rig.checks() == 1)
                        .await;

                    if cancels {
                        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
                    }
                    rig.lets_the_check_go();

                    assert_eq!(
                        rig.outcome(id).await,
                        failed(reason),
                        "{exit} {signed_in_before} {cancels}"
                    );
                    assert_eq!(rig.records(), [record]);
                }
            }
        }
    }

    #[tokio::test]
    async fn a_check_that_fails_with_no_new_login_says_nothing_changed() {
        for (exit, reason) in [(1, NOTHING_CHANGED), (2, UNCHECKED_AND_UNCHANGED)] {
            let rig = Rig::new();
            let record = rig.has(AccountStatus::SignedOut, false);
            rig.exits(exit);
            rig.go();

            assert_eq!(rig.signed().await.1, failed(reason), "{exit}");
            assert_eq!(rig.records(), [record]);
        }
    }

    #[tokio::test]
    async fn a_terminal_another_close_ended_first_counts_as_closed() {
        struct Gone;

        impl Watched for Gone {
            fn attach(&self, id: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
                Box::pin(async move { Err(TerminalError::Unknown(id)) })
            }

            fn close(&self, id: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
                Box::pin(async move { Err(TerminalError::Unknown(id)) })
            }
        }

        assert_eq!(close(&Gone, TerminalId::random()).await, Cancelled::Ended);
    }

    #[tokio::test]
    async fn a_cancel_once_the_account_is_being_added_is_too_late() {
        let rig = Rig::new();
        rig.had(AccountStatus::Ready);
        rig.answers(Answer::HoldsReAdds);
        rig.finishes();
        let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
        rig.re_adds().await;
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
        rig.answers(Answer::Takes);

        assert_eq!(rig.outcome(id).await, signed_in());
        let records = rig.records();
        assert_eq!(records.len(), 1, "{records:?}");
        assert!(!records[0].removed);
    }
}

const NOT_FINISHED: &str = "The sign-in ended before Codex was signed in, so no account was added. Start it again and finish the sign-in in its terminal.";

const NOTHING_CHANGED: &str = "The sign-in ended before Codex was signed in, so nothing changed.";

const UNCHECKED_AND_UNCHANGED: &str = "The sign-in could not be checked, so nothing changed. Start it again; if it fails again, this machine's daemon log says why.";

const NEW_LOGIN_REFUSED: &str = "Codex wrote a new login for this account, but reports that it is not signed in. Start the sign-in again and finish it in its terminal.";

const NEW_LOGIN_UNCHECKED: &str = "Codex wrote a new login for this account, but the login could not be checked, so the account's status did not change. Start the sign-in again; if it fails again, this machine's daemon log says why.";

#[tokio::test]
async fn a_first_sign_in_keeps_a_private_folder_a_record_and_a_place_in_the_order() {
    let logged = Logged::everywhere();
    let rig = Rig::new();
    rig.finishes();

    let (id, outcome) = rig.signed().await;

    assert_eq!(outcome, signed_in());
    let folder = rig.accounts().join(id.to_string());
    {
        let opened = lock(&rig.plain.opened);
        assert_eq!(opened.len(), 1);
        assert_eq!(
            opened[0].argv,
            [rig.bin("codex").display().to_string(), "login".to_owned()]
        );
        assert_eq!(
            opened[0].env,
            [("CODEX_HOME".to_owned(), folder.display().to_string())]
        );
        assert_eq!(opened[0].home, folder);
        assert_eq!(opened[0].mode, 0o700);
        assert!(opened[0].marked);
        assert_eq!(
            opened[0].config.as_deref(),
            Some("cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n")
        );
    }
    let records = rig.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, id);
    assert_eq!(records[0].provider, Provider::Codex);
    assert_eq!(records[0].kind, AccountKind::Subscription);
    assert_eq!(records[0].identity.to_string(), "chatgpt/Work");
    assert_eq!(records[0].email, "Work");
    assert_eq!(records[0].directory, folder.display().to_string());
    assert_eq!(records[0].status, AccountStatus::Ready);
    assert!(!records[0].default_login);
    assert_eq!(rig.codex_settings().order, [work()]);
    assert!(!folder.join(SIGNING_IN).exists());
    assert!(!folder.join(ADDING).exists());
    assert_eq!(
        serde_json::to_value(&outcome).unwrap(),
        serde_json::json!({ "state": "signed_in", "email": "Work", "plan": {} })
    );
    let kept = serde_json::to_string(&records).unwrap();
    for text in [logged.text(), kept] {
        assert!(!text.contains(SECRET));
        assert!(!text.contains(SAID));
    }
}

#[tokio::test]
async fn device_auth_is_passed_only_when_it_is_asked_for() {
    let rig = Rig::new();
    rig.go();

    let (id, _) = rig.sign_ins.start_codex("Work", true).await.unwrap();
    rig.outcome(id).await;

    assert_eq!(
        lock(&rig.plain.opened)[0].argv[1..],
        ["login", "--device-auth"]
    );
}

#[tokio::test]
async fn the_append_is_answered_before_a_first_sign_in_opens_its_terminal() {
    let rig = Rig::new();
    rig.go();

    rig.signed().await;

    let appended = Edit::AppendAccount {
        provider: Provider::Codex,
        identity: work(),
    };
    assert_eq!(*lock(&rig.fleet.asked), [appended]);
    assert_eq!(*lock(&rig.fleet.opened_when_asked), [0]);
}

#[tokio::test]
async fn a_refused_append_opens_nothing_makes_nothing_and_says_the_refusal() {
    for (answer, said) in [
        (Answer::Refuses, REFUSAL),
        (Answer::Older, "the hub is older"),
    ] {
        let rig = Rig::new();
        rig.answers(answer);

        let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert_eq!(error.to_string(), said);
        assert!(matches!(error, SignInError::Order(_)));
        assert!(lock(&rig.plain.opened).is_empty());
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
        assert!(rig.ran().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_append_unanswered_for_ten_seconds_opens_nothing_and_makes_nothing() {
    for answer in [Answer::Hangs, Answer::Passes] {
        let rig = Rig::new();
        rig.answers(answer);
        let began = tokio::time::Instant::now();

        let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

        assert_eq!(
            error.to_string(),
            "Foundry could not reach the rest of the fleet. Try again."
        );
        assert!(matches!(error, SignInError::Unreached));
        let waited = began.elapsed();
        assert!(waited >= Duration::from_secs(10), "{waited:?}");
        assert!(waited < Duration::from_secs(11), "{waited:?}");
        assert!(lock(&rig.plain.opened).is_empty());
        assert!(rig.folders().is_empty());
        assert!(rig.records().is_empty());
    }
}

#[tokio::test]
async fn a_first_sign_in_that_is_not_finished_leaves_no_folder_and_no_record() {
    let rig = Rig::new();
    rig.go();

    assert_eq!(rig.signed().await.1, failed(NOT_FINISHED));
    assert!(rig.folders().is_empty());
    assert!(rig.records().is_empty());

    let rig = Rig::new();
    let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    rig.plain.shut(terminal);

    assert_eq!(rig.outcome(id).await, failed(NOT_FINISHED));
    assert!(rig.folders().is_empty());
    assert!(rig.records().is_empty());

    let rig = Rig::timed(Timing {
        deadline: Duration::from_millis(100),
        ..quick()
    });

    assert_eq!(rig.signed().await.1, failed(TOO_LATE));
    assert!(rig.folders().is_empty());
    assert!(rig.records().is_empty());
}

#[tokio::test]
async fn a_first_sign_in_that_cannot_be_checked_leaves_no_folder_and_no_record() {
    let rig = Rig::new();
    rig.exits(2);
    rig.finishes();

    assert_eq!(rig.signed().await.1, failed(NOT_CHECKED));
    assert!(rig.folders().is_empty());
    assert!(rig.records().is_empty());
}

#[tokio::test]
async fn a_terminal_that_does_not_open_leaves_a_new_folder_nowhere_and_an_account_untouched() {
    let rig = Rig::new();
    rig.plain.refuses.store(true, Ordering::SeqCst);

    let error = rig.sign_ins.start_codex("Work", false).await.unwrap_err();

    assert!(matches!(error, SignInError::Terminal(_)));
    assert!(rig.folders().is_empty());

    let record = rig.has(AccountStatus::SignedOut, false);
    let before = contents(Path::new(&record.directory));

    rig.sign_ins.start_codex("Work", false).await.unwrap_err();

    assert_eq!(contents(Path::new(&record.directory)), before);
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn signing_in_again_makes_a_signed_out_account_ready_in_its_own_folder() {
    let rig = Rig::new();
    let record = rig.has(AccountStatus::SignedOut, false);
    rig.answers(Answer::Refuses);
    rig.finishes();

    let (_, outcome) = rig.signed().await;

    assert_eq!(outcome, signed_in());
    let ready = AccountRecord {
        status: AccountStatus::Ready,
        ..record.clone()
    };
    assert_eq!(rig.records(), [ready]);
    let folder = PathBuf::from(&record.directory);
    assert_eq!(rig.folders(), std::slice::from_ref(&folder));
    assert_eq!(
        contents(&folder),
        [
            ("auth.json".to_owned(), SECRET.len() as u64),
            ("config.toml".to_owned(), 12),
            ("sessions/one.jsonl".to_owned(), 6),
        ]
    );
    let opened = lock(&rig.plain.opened);
    assert_eq!(opened[0].home, folder);
    assert!(!opened[0].marked);
    assert!(lock(&rig.fleet.asked).is_empty());
}

#[tokio::test]
async fn signing_in_again_without_finishing_changes_nothing() {
    for status in [
        AccountStatus::SignedOut,
        AccountStatus::Ready,
        AccountStatus::Failed,
        AccountStatus::AtLimit,
    ] {
        for (ends, signed_in) in [
            ("cancelled", false),
            ("cancelled", true),
            ("closed", false),
            ("closed", true),
            ("late", false),
            ("late", true),
        ] {
            let rig = Rig::timed(Timing {
                deadline: if ends == "late" {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(60)
                },
                ..quick()
            });
            let record = rig.has(status, signed_in);
            let before = contents(Path::new(&record.directory));
            let version = rig.version();
            if ends == "cancelled" {
                rig.go();
            }
            let (id, terminal) = rig.sign_ins.start_codex("Work", false).await.unwrap();
            if ends == "closed" {
                rig.plain.shut(terminal);
            }

            let wanted = if ends == "late" {
                TOO_LATE
            } else {
                NOTHING_CHANGED
            };
            assert_eq!(
                rig.outcome(id).await,
                failed(wanted),
                "{status:?} {ends} {signed_in}"
            );
            assert_eq!(rig.records(), std::slice::from_ref(&record), "{ends}");
            assert_eq!(rig.version(), version, "{status:?} {ends}");
            assert_eq!(contents(Path::new(&record.directory)), before, "{ends}");
            assert!(!lock(&rig.plain.opened)[0].marked, "{ends}");
        }
    }
}

#[tokio::test]
async fn signing_in_again_that_cannot_be_checked_says_so_and_changes_nothing() {
    let rig = Rig::new();
    let record = rig.has(AccountStatus::SignedOut, false);
    rig.exits(2);
    rig.finishes();

    assert_eq!(rig.signed().await.1, failed(AGAIN_NOT_CHECKED));
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn signing_in_again_takes_no_account_off_failed_or_at_limit() {
    for status in [AccountStatus::Failed, AccountStatus::AtLimit] {
        for held in [false, true] {
            let rig = Rig::new();
            let record = rig.has(status, held);
            rig.finishes();

            assert_eq!(rig.signed().await.1, signed_in(), "{status:?} {held}");
            assert_eq!(rig.records(), [record]);
        }
    }
}

#[tokio::test]
async fn an_account_removed_while_it_is_signed_in_again_stays_removed() {
    let rig = Rig::new();
    let record = rig.has(AccountStatus::SignedOut, false);
    let (id, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    let removed = AccountRecord {
        removed: true,
        ..record
    };
    rig.write(&removed);
    let version = rig.version();
    rig.finishes();

    assert_eq!(rig.outcome(id).await, failed(NOT_KEPT));
    assert_eq!(rig.records(), [removed]);
    assert_eq!(rig.version(), version);
}

#[tokio::test]
async fn signing_in_again_makes_what_is_missing_of_the_folder_before_the_terminal() {
    for gone in ["the folder", "config.toml"] {
        let rig = Rig::new();
        let record = rig.has(AccountStatus::SignedOut, false);
        let folder = PathBuf::from(&record.directory);
        if gone == "the folder" {
            std::fs::remove_dir_all(&folder).unwrap();
        } else {
            std::fs::remove_file(folder.join(gone)).unwrap();
        }
        rig.finishes();

        assert_eq!(rig.signed().await.1, signed_in(), "{gone}");

        let opened = lock(&rig.plain.opened);
        assert_eq!(opened[0].home, folder, "{gone}");
        assert_eq!(opened[0].mode, 0o700, "{gone}");
        assert!(!opened[0].marked, "{gone}");
        assert_eq!(
            opened[0].config.as_deref(),
            Some("cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n"),
            "{gone}"
        );
        assert_eq!(rig.records()[0].status, AccountStatus::Ready, "{gone}");
    }
}

#[tokio::test]
async fn two_first_sign_ins_with_one_label_keep_one_account_and_neither_is_a_duplicate() {
    let rig = Rig::new();
    let (one, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    let (two, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    for id in [one, two] {
        let folder = rig.accounts().join(id.to_string());
        std::fs::write(folder.join("config.toml"), id.to_string()).unwrap();
    }
    rig.finishes();

    assert_eq!(rig.outcome(one).await, signed_in());
    assert_eq!(rig.outcome(two).await, signed_in());
    let records = rig.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, AccountStatus::Ready);
    let folder = PathBuf::from(&records[0].directory);
    assert_eq!(rig.folders(), std::slice::from_ref(&folder));
    assert!(folder.join("auth.json").exists());
    assert!(!folder.join(SIGNING_IN).exists());
    assert_eq!(
        std::fs::read_to_string(folder.join("config.toml")).unwrap(),
        records[0].id.to_string()
    );
}

#[tokio::test]
async fn two_sign_ins_of_a_removed_label_bring_back_one_account_and_neither_is_a_duplicate() {
    let rig = Rig::new();
    let record = rig.had(AccountStatus::Ready);
    let (one, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    let (two, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    rig.answers(Answer::HoldsReAdds);
    rig.finishes();
    rig.re_adds().await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    for id in [one, two] {
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
    }
    rig.answers(Answer::Takes);

    assert_eq!(rig.outcome(one).await, signed_in());
    assert_eq!(rig.outcome(two).await, signed_in());
    let back = AccountRecord {
        removed: false,
        ..record.clone()
    };
    assert_eq!(rig.records(), [back]);
    assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
    assert!(rig.codex_settings().removed.is_empty());
}

#[tokio::test]
async fn another_label_signs_in_while_a_removed_one_waits_on_the_fleet() {
    let rig = Rig::new();
    rig.had(AccountStatus::Ready);
    rig.answers(Answer::HoldsReAdds);
    rig.finishes();
    let (work, _) = rig.sign_ins.start_codex("Work", false).await.unwrap();
    rig.re_adds().await;

    let (home, _) = rig.sign_ins.start_codex("Home", false).await.unwrap();

    assert_eq!(
        rig.outcome(home).await,
        Outcome::SignedIn {
            email: "Home".into(),
            plan: Plan::default(),
        }
    );
    assert_eq!(rig.sign_ins.outcome(work), Some(Outcome::Pending));
    rig.answers(Answer::Takes);
    assert_eq!(rig.outcome(work).await, signed_in());
    assert_eq!(rig.records().iter().filter(|r| !r.removed).count(), 2);
}

#[tokio::test]
async fn a_label_whose_re_add_goes_unanswered_goes_back_to_codexs_removed_accounts() {
    let rig = Rig::timed(Timing {
        settle: Duration::from_millis(500),
        ..quick()
    });
    let record = rig.had(AccountStatus::Ready);
    rig.answers(Answer::LosesReAdds);
    rig.finishes();

    assert_eq!(rig.signed().await.1, failed(NOT_KEPT));

    assert_eq!(rig.records(), std::slice::from_ref(&record));
    assert_eq!(rig.codex_settings().removed, BTreeSet::from([work()]));
    let settings = lock(&rig.store).settings().unwrap();
    assert!(!settings.accounts.providers.contains_key(&Provider::Claude));
    let folder = PathBuf::from(&record.directory);
    assert!(folder.join("sessions").join("one.jsonl").exists());
    for marker in [SIGNING_IN, ADDING, REMOVING] {
        assert!(!folder.join(marker).exists(), "{marker}");
    }
}

#[tokio::test]
async fn a_removed_label_comes_back_with_its_folder_its_conversations_and_its_status() {
    for (held, wanted) in [
        (AccountStatus::Ready, AccountStatus::Ready),
        (AccountStatus::SignedOut, AccountStatus::Ready),
        (AccountStatus::Failed, AccountStatus::Failed),
        (AccountStatus::AtLimit, AccountStatus::AtLimit),
    ] {
        let rig = Rig::new();
        let record = rig.had(held);
        rig.finishes();

        assert_eq!(rig.signed().await.1, signed_in());

        let back = AccountRecord {
            removed: false,
            status: wanted,
            ..record.clone()
        };
        assert_eq!(rig.records(), [back]);
        assert!(rig.codex_settings().removed.is_empty());
        assert_eq!(rig.codex_settings().order, [work()]);
        let folder = PathBuf::from(&record.directory);
        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        assert!(folder.join("sessions").join("one.jsonl").exists());
        assert_eq!(
            std::fs::read_to_string(folder.join("config.toml")).unwrap(),
            "kept = true\n"
        );
        for marker in [SIGNING_IN, ADDING, REMOVING] {
            assert!(!folder.join(marker).exists(), "{marker}");
        }
    }
}

#[tokio::test]
async fn a_removed_label_whose_folder_lost_its_config_comes_back_with_a_fresh_one() {
    for whole_folder in [false, true] {
        let rig = Rig::new();
        let record = rig.had(AccountStatus::Ready);
        let folder = PathBuf::from(&record.directory);
        if whole_folder {
            std::fs::remove_dir_all(&folder).unwrap();
        } else {
            std::fs::remove_file(folder.join("config.toml")).unwrap();
            std::fs::remove_file(folder.join("auth.json")).unwrap();
        }
        rig.finishes();

        assert_eq!(rig.signed().await.1, signed_in());

        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        assert_eq!(
            std::fs::read_to_string(folder.join("config.toml")).unwrap(),
            codex_auth::CONFIG
        );
        assert!(folder.join("auth.json").exists());
        assert_eq!(
            folder.join("sessions").join("one.jsonl").exists(),
            !whole_folder
        );
    }
}

#[tokio::test]
async fn a_removed_label_that_is_not_signed_in_stays_removed_with_its_folder() {
    let rig = Rig::new();
    let record = AccountRecord {
        removed: true,
        ..rig.has(AccountStatus::Ready, true)
    };
    rig.write(&record);
    let before = contents(Path::new(&record.directory));
    rig.go();

    assert_eq!(rig.signed().await.1, failed(NOT_FINISHED));
    assert_eq!(rig.records(), std::slice::from_ref(&record));
    assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
    assert_eq!(contents(Path::new(&record.directory)), before);
}

#[tokio::test]
async fn a_claude_account_with_the_labels_identity_is_not_the_codex_account() {
    let rig = Rig::new();
    let claude = AccountRecord {
        provider: Provider::Claude,
        ..rig.has(AccountStatus::Ready, false)
    };
    rig.write(&claude);
    rig.finishes();

    let (id, outcome) = rig.signed().await;

    assert_eq!(outcome, signed_in());
    let records = rig.records();
    assert_eq!(records.len(), 2);
    assert!(records.contains(&claude));
    assert!(records.iter().any(|record| record.id == id));
}

#[tokio::test]
async fn no_codex_runs_without_a_home_under_foundrys_accounts() {
    let rig = Rig::new();
    rig.finishes();
    rig.signed().await;
    rig.signed().await;

    let ran = rig.ran();

    assert_eq!(ran.len(), 4);
    for (argv, home) in ran {
        assert!(home.starts_with(rig.accounts()), "{argv}: {home:?}");
    }
}

#[tokio::test]
async fn the_order_keeper_sends_what_a_codex_folder_owes_past_an_older_coordinator() {
    struct OlderOnce {
        fleet: Arc<Fleet>,
        tries: AtomicUsize,
    }
    impl Orders for OlderOnce {
        fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
            if self.tries.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                return Box::pin(async { Err(NotOrdered::Older("older".into())) });
            }
            self.fleet.edit(edit)
        }
    }

    let mut rig = Rig::new();
    let first = rig.has(AccountStatus::Ready, true);
    let second = AccountRecord {
        identity: IdentityKey::new("chatgpt", "Home"),
        ..rig.has(AccountStatus::Ready, true)
    };
    rig.write(&second);
    for (record, marker) in [(&first, ADDING), (&second, ADDING)] {
        std::fs::write(Path::new(&record.directory).join(marker), "").unwrap();
    }
    let orders = Arc::new(OlderOnce {
        fleet: rig.fleet.clone(),
        tries: AtomicUsize::new(0),
    });
    rig.sign_ins = SignIns::build(
        rig.me,
        &rig.data.path().join("home"),
        Vec::new(),
        rig.store.clone(),
        rig.plain.clone(),
        orders,
        quick(),
    );

    rig.sign_ins.inner.reconcile().await;

    assert_eq!(rig.codex_settings().order.len(), 1);

    for record in [&first, &second] {
        let removed = AccountRecord {
            removed: true,
            ..record.clone()
        };
        rig.write(&removed);
        std::fs::write(Path::new(&record.directory).join(REMOVING), "").unwrap();
    }

    rig.sign_ins.inner.re_remove().await;

    assert_eq!(rig.codex_settings().removed.len(), 1);
}

#[test]
fn a_codex_subscription_of_this_machine_is_live_for_codex_alone() {
    let rig = Rig::new();
    let record = rig.has(AccountStatus::Ready, false);
    let live = |record: &AccountRecord| live_of(rig.me, Provider::Codex)(record);
    assert!(live(&record));
    assert!(live_any(rig.me)(&record));
    assert!(live_any(rig.me)(&AccountRecord {
        provider: Provider::Claude,
        ..record.clone()
    }));
    assert!(!live_any(rig.me)(&AccountRecord {
        removed: true,
        ..record.clone()
    }));
    assert!(!live_here(rig.me)(&record));
    assert!(!live_of(rig.me, Provider::Claude)(&record));
    assert!(!live(&AccountRecord {
        kind: AccountKind::ApiKey,
        ..record.clone()
    }));
    assert!(!live(&AccountRecord {
        removed: true,
        ..record.clone()
    }));
    assert!(!live(&AccountRecord {
        owner: MachineId::random(),
        ..record
    }));
}
