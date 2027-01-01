use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bytes::Bytes;
use foundry_proto::factory::AccountKind;
use futures::{StreamExt as _, stream};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::*;
use crate::sessions::grok;
use crate::sign_in_terminal::Watched;
use crate::terminals::Output;

const WAIT: Duration = Duration::from_secs(20);

pub(crate) const SECRET: &str = "a-token-only-grok-may-read";

pub(crate) struct Opened {
    pub(crate) argv: Vec<String>,
    env: Set,
    pub(crate) home: PathBuf,
    marked: bool,
    hooks: bool,
    mode: u32,
}

#[derive(Default)]
pub(crate) struct Screens {
    pub(crate) opened: Mutex<Vec<Opened>>,
    running: Mutex<HashMap<TerminalId, tokio::process::Child>>,
    groups: Mutex<HashMap<TerminalId, i32>>,
    codes: Arc<Mutex<HashMap<TerminalId, i32>>>,
    refuses: AtomicBool,
    loses_codes: AtomicBool,
}

impl Holds for Screens {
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
                .find(|(name, _)| name == "GROK_HOME")
                .map(|(_, value)| PathBuf::from(value))
                .expect("a Grok terminal has a GROK_HOME");
            lock(&self.opened).push(Opened {
                argv: argv.to_vec(),
                env: env.to_vec(),
                marked: home.join(SIGNING_IN).exists(),
                hooks: ["foundry.json", "foundry.sh"]
                    .iter()
                    .all(|name| home.join("hooks").join(name).is_file()),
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

impl Watched for Screens {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
        Box::pin(async move {
            let mut child = lock(&self.running)
                .remove(&terminal)
                .ok_or(TerminalError::Unknown(terminal))?;
            let codes = self.codes.clone();
            let output: Output = stream::once(async move {
                if let Some(code) = child.wait().await.ok().and_then(|exit| exit.code()) {
                    lock(&codes).insert(terminal, code);
                }
                Ok(Bytes::new())
            })
            .boxed();
            Ok(output)
        })
    }

    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
        Box::pin(async move {
            if let Some(group) = lock(&self.groups).remove(&terminal) {
                let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
            }
            Ok(())
        })
    }

    fn exit_code(&self, terminal: TerminalId) -> Option<i32> {
        if self.loses_codes.load(Ordering::SeqCst) {
            return None;
        }
        lock(&self.codes).get(&terminal).copied()
    }
}

#[derive(Default)]
struct NoOrder {
    asked: AtomicUsize,
}

impl Orders for NoOrder {
    fn edit(&self, _edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

type Case = (&'static str, fn(&Rig));

pub(crate) struct Rig {
    data: tempfile::TempDir,
    pub(crate) me: MachineId,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) screens: Arc<Screens>,
    orders: Arc<NoOrder>,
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

fn grok_home() -> GrokHome {
    GrokHome {
        env: grok::env,
        wrapped: grok::wrapped,
        write_hooks: |home| grok::write_hooks(home).map_err(io::Error::other),
    }
}

fn no_hooks() -> GrokHome {
    GrokHome {
        write_hooks: |_| Err(io::ErrorKind::StorageFull.into()),
        ..grok_home()
    }
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self::with(quick(), grok_home())
    }

    fn with(timing: Timing, home: GrokHome) -> Self {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let bin = data.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let grok = bin.join("grok");
        std::fs::write(
            &grok,
            "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     case \"$*\" in\n\
                     'login --oauth'|'login --device-auth') ;;\n\
                     *) exit 9 ;;\n\
                     esac\n\
                     env > \"$here/login-env\"\n\
                     while [ ! -f \"$here/go\" ]; do sleep 0.02; done\n\
                     if [ -f \"$here/writes\" ]; then\n\
                       rm -f \"$GROK_HOME/auth.json\"\n\
                       cp \"$here/writes\" \"$GROK_HOME/auth.json\"\n\
                       chmod 000 \"$GROK_HOME/auth.json\"\n\
                     fi\n\
                     while [ -f \"$here/lingers\" ]; do sleep 0.02; done\n\
                     if [ -f \"$here/exit\" ]; then exit \"$(cat \"$here/exit\")\"; fi\n\
                     exit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (screens, orders) = (Arc::new(Screens::default()), Arc::new(NoOrder::default()));
        let sign_ins = SignIns::build(
            me,
            &data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            store.clone(),
            screens.clone(),
            orders.clone(),
            timing,
        )
        .with_grok(vec![grok.display().to_string()], home)
        .with_installers(Installers::stand_in(&data.path().join("install.sh")));
        Self {
            data,
            me,
            store,
            screens,
            orders,
            sign_ins,
        }
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.data.path().join("bin").join(name)
    }

    fn accounts(&self) -> PathBuf {
        self.data.path().join("home").join("accounts")
    }

    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.accounts())
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn has_no_grok(&self) {
        std::fs::rename(self.bin("grok"), self.bin("away")).unwrap();
    }

    pub(crate) fn installs(&self, script: &str) {
        let bin = self.data.path().join("bin");
        std::fs::write(
            self.data.path().join("install.sh"),
            format!("bin='{}'\n{script}\n", bin.display()),
        )
        .unwrap();
    }

    pub(crate) fn installs_grok(&self) {
        self.installs("env > \"$bin/installer-env\"\nmv \"$bin/away\" \"$bin/grok\"");
    }

    pub(crate) fn finishes(&self) {
        self.writes(SECRET);
        self.go();
    }

    fn writes(&self, content: &str) {
        std::fs::write(self.bin("writes"), content).unwrap();
    }

    pub(crate) fn go(&self) {
        std::fs::write(self.bin("go"), "").unwrap();
    }

    #[cfg_attr(macos_check, allow(dead_code))]
    pub(crate) fn waits(&self) {
        std::fs::remove_file(self.bin("go")).unwrap();
    }

    fn replaces(&self, folder: &Path, content: Option<&str>) {
        let sign_in = folder.join("auth.json");
        if sign_in.exists() {
            std::fs::remove_file(&sign_in).unwrap();
        }
        if let Some(content) = content {
            std::fs::write(&sign_in, content).unwrap();
        }
    }

    fn lingers(&self) {
        std::fs::write(self.bin("lingers"), "").unwrap();
    }

    fn exits(&self, code: i32) {
        std::fs::write(self.bin("exit"), code.to_string()).unwrap();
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

    async fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        tokio::time::timeout(WAIT, async {
            while !holds(self) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} within the wait"));
    }

    async fn signs(&self) -> (AccountId, Outcome) {
        let (id, _) = self.sign_ins.start_grok("Work", false).await.unwrap();
        (id, self.outcome(id).await)
    }

    pub(crate) fn records(&self) -> Vec<AccountRecord> {
        lock(&self.store).accounts().unwrap()
    }

    pub(crate) fn version(&self) -> Option<u64> {
        lock(&self.store).highest_factory_version(self.me).unwrap()
    }

    fn write(&self, record: &AccountRecord) {
        lock(&self.store)
            .write_own_factory(self.me, FactoryBody::Account(record.clone()))
            .unwrap();
    }

    pub(crate) fn has(&self, provider: Provider, status: AccountStatus) -> AccountRecord {
        let id = AccountId::random();
        let directory = self.accounts().join(id.to_string());
        crate::private_folder::make_own(&directory).unwrap();
        std::fs::create_dir(directory.join("sessions")).unwrap();
        std::fs::write(directory.join("sessions").join("one.json"), "a talk").unwrap();
        let sign_in = directory.join("auth.json");
        std::fs::write(&sign_in, "an-old-token-only-grok-may-read").unwrap();
        std::fs::set_permissions(&sign_in, std::fs::Permissions::from_mode(0o000)).unwrap();
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: self.me,
            provider,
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

    fn is_in_no_order(&self) {
        assert_eq!(self.orders.asked.load(Ordering::SeqCst), 0);
        let settings = lock(&self.store).settings().unwrap();
        assert!(!settings.accounts.providers.contains_key(&Provider::Grok));
    }

    fn never_began(&self) {
        assert!(self.folders().is_empty());
        assert!(self.records().is_empty());
        assert_eq!(self.version(), None);
    }
}

fn signed_in() -> Outcome {
    Outcome::SignedIn {
        email: "Work".into(),
        plan: Plan::default(),
    }
}

fn details(folder: &Path) -> Option<SignInFile> {
    grok_auth::sign_in_file(folder).unwrap()
}

mod a_machine_without_grok {
    use super::*;

    const FAILED: &str = "Grok could not be installed on this machine, so no account was added. Its terminal says why.";

    const FAILED_AGAIN: &str =
        "Grok could not be installed on this machine, so nothing changed. Its terminal says why.";

    const WAITS_AFTER_FAILING: &str =
        "rm -rf \"$(dirname \"$0\")\"\ntouch \"$bin/installing\"\nexec sleep 600";

    fn failed(reason: &str) -> Outcome {
        Outcome::Failed {
            reason: reason.into(),
        }
    }

    fn read_env(file: &Path) -> HashMap<String, String> {
        std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    fn hurried() -> Rig {
        Rig::with(
            Timing {
                deadline: Duration::from_millis(700),
                ..quick()
            },
            grok_home(),
        )
    }

    async fn installing(rig: &Rig) {
        rig.until("the installer runs", |rig| rig.bin("installing").exists())
            .await;
    }

    #[tokio::test]
    async fn installs_it_and_then_signs_in_by_browser_or_device_code() {
        for (device_auth, way) in [(false, "--oauth"), (true, "--device-auth")] {
            let rig = Rig::new();
            rig.has_no_grok();
            rig.installs_grok();
            rig.finishes();

            let (id, _) = rig.sign_ins.start_grok("Work", device_auth).await.unwrap();

            assert_eq!(rig.outcome(id).await, signed_in());
            let folder = rig.accounts().join(id.to_string());
            assert_eq!(rig.folders(), [folder]);
            assert_eq!(rig.records().len(), 1);
            let argv = lock(&rig.screens.opened)[0].argv.clone();
            let grok = rig.bin("grok").display().to_string();
            assert!(
                argv.ends_with(&[grok, "login".into(), way.into()]),
                "{argv:?}"
            );
            let script = format!("file://{}", rig.data.path().join("install.sh").display());
            let said = ["Grok".to_owned(), script, "bash".to_owned()];
            assert!(argv.windows(3).any(|words| words == said), "{argv:?}");
        }
    }

    #[tokio::test]
    async fn the_installer_gets_no_name_the_sign_in_sets_and_grok_login_gets_each() {
        let rig = Rig::new();
        rig.has_no_grok();
        rig.installs_grok();
        rig.finishes();

        let (id, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        let installer = read_env(&rig.bin("installer-env"));
        let login = read_env(&rig.bin("login-env"));
        let set = grok::env(&rig.accounts().join(id.to_string()));
        assert!(set.iter().any(|(name, _)| name == "GROK_HOME"), "{set:?}");
        for (name, value) in &set {
            assert_eq!(installer.get(name), None, "{name}");
            assert_eq!(login.get(name), Some(value), "{name}");
        }
        let local_bin = format!("{}/.local/bin", std::env::var("HOME").unwrap());
        assert_eq!(installer.get("GROK_BIN_DIR"), Some(&local_bin));
        assert_eq!(login.get("GROK_BIN_DIR"), None);
    }

    #[tokio::test]
    async fn nothing_the_daemon_keeps_from_grok_reaches_the_installer() {
        let rig = Rig::new();
        rig.has_no_grok();
        rig.installs_grok();
        rig.finishes();

        rig.signs().await;

        let argv = lock(&rig.screens.opened)[0].argv.clone();
        let shell = argv.iter().position(|word| word == "sh").unwrap();
        assert_eq!(argv[0], "/usr/bin/env");
        assert!(
            argv[..shell]
                .windows(2)
                .any(|pair| pair == ["-u", "OPENAI_API_KEY"]),
            "{argv:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_install_leaves_no_folder_and_no_record() {
        for script in [Some("exit 5"), Some("true"), None] {
            let rig = Rig::new();
            rig.has_no_grok();
            if let Some(script) = script {
                rig.installs(script);
            }

            let (_, outcome) = rig.signs().await;

            assert_eq!(outcome, failed(FAILED), "{script:?}");
            rig.never_began();
            assert!(!rig.bin("login-env").exists());
        }
    }

    #[tokio::test]
    async fn a_failed_install_leaves_an_account_already_there_untouched() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::SignedOut);
        let folder = PathBuf::from(&record.directory);
        let (before, version) = (details(&folder), rig.version());
        rig.has_no_grok();
        rig.installs("exit 5");

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(FAILED_AGAIN));
        assert_eq!(details(&folder), before);
        assert!(folder.join("sessions").join("one.json").exists());
        assert_eq!(rig.folders(), [folder]);
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }

    #[tokio::test]
    async fn a_cancel_during_or_after_the_install_leaves_nothing() {
        for script in [
            "touch \"$bin/installing\"\nexec sleep 600",
            WAITS_AFTER_FAILING,
        ] {
            let rig = Rig::new();
            rig.has_no_grok();
            rig.installs(script);
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            installing(&rig).await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
            rig.never_began();
        }
    }

    #[tokio::test]
    async fn a_cancel_during_the_install_leaves_an_account_already_there_untouched() {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::SignedOut);
        let folder = PathBuf::from(&record.directory);
        let (before, version) = (details(&folder), rig.version());
        rig.has_no_grok();
        rig.installs("touch \"$bin/installing\"\nexec sleep 600");
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        installing(&rig).await;

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_NOT_SIGNED_IN));
        assert_eq!(details(&folder), before);
        assert_eq!(rig.folders(), [folder]);
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }

    #[tokio::test]
    async fn an_install_still_running_at_the_limit_is_a_sign_in_that_took_too_long() {
        let rig = hurried();
        rig.has_no_grok();
        rig.installs("exec sleep 600");

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(TOO_LATE));
        rig.never_began();
    }

    #[tokio::test]
    async fn a_failed_install_left_open_until_the_limit_still_says_it_failed() {
        let rig = hurried();
        rig.has_no_grok();
        rig.installs(WAITS_AFTER_FAILING);

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(FAILED));
        rig.never_began();
    }

    #[tokio::test]
    async fn a_terminal_that_does_not_open_leaves_no_folder() {
        let rig = Rig::new();
        rig.has_no_grok();
        rig.screens.refuses.store(true, Ordering::SeqCst);

        let error = rig.sign_ins.start_grok("Work", false).await.unwrap_err();

        assert!(matches!(error, SignInError::Terminal(_)), "{error}");
        rig.never_began();
    }
}

#[tokio::test]
async fn a_new_label_opens_grok_login_in_a_new_folder_of_its_own() {
    for (device_auth, way) in [(false, "--oauth"), (true, "--device-auth")] {
        let rig = Rig::new();

        let (id, _) = rig.sign_ins.start_grok("Work", device_auth).await.unwrap();

        let folder = rig.accounts().join(id.to_string());
        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        let opened = lock(&rig.screens.opened);
        assert_eq!(opened.len(), 1);
        let terminal = &opened[0];
        assert_eq!(terminal.home, folder);
        assert_eq!(terminal.env, grok::env(&folder));
        assert_eq!(terminal.argv[0], "/usr/bin/env");
        assert!(
            terminal
                .argv
                .windows(2)
                .any(|pair| pair == ["-u", "OPENAI_API_KEY"])
        );
        let run = [rig.bin("grok").display().to_string()];
        assert!(
            terminal
                .argv
                .ends_with(&[&run[..], &["login".into(), way.into()]].concat())
        );
        assert!(terminal.marked);
        assert!(terminal.hooks);
        assert_eq!(terminal.mode, 0o700);
        assert!(rig.records().is_empty());
    }
}

#[tokio::test]
async fn a_ready_sign_in_writes_its_record_and_joins_no_order() {
    let rig = Rig::new();
    rig.finishes();

    let (id, outcome) = rig.signs().await;

    assert_eq!(outcome, signed_in());
    let folder = rig.accounts().join(id.to_string());
    assert_eq!(
        rig.records(),
        [AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: rig.me,
            provider: Provider::Grok,
            identity: IdentityKey::new("grok", &id.to_string()),
            email: "Work".into(),
            plan: Plan::default(),
            directory: folder.display().to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }]
    );
    assert!(details(&folder).is_some());
    rig.until("the marker is cleared", |_| {
        !folder.join(SIGNING_IN).exists()
    })
    .await;
    rig.is_in_no_order();
    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
}

#[tokio::test]
async fn a_new_sign_in_that_is_not_ready_leaves_no_folder_and_no_record() {
    let cases: [Case; 5] = [
        ("another code than 0 with a new file", |rig| {
            rig.writes(SECRET);
            rig.exits(3);
        }),
        ("no file", |_| {}),
        ("an empty file", |rig| rig.writes("")),
        ("a file of 2 bytes", |rig| rig.writes("{}")),
        ("a code nobody could read", |rig| {
            rig.writes(SECRET);
            rig.screens.loses_codes.store(true, Ordering::SeqCst);
        }),
    ];
    for (case, set) in cases {
        let rig = Rig::new();
        set(&rig);
        rig.go();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(GROK_NOT_SIGNED_IN), "{case}");
        rig.never_began();
    }
}

#[tokio::test]
async fn a_cancelled_new_sign_in_leaves_no_folder_and_no_record() {
    let rig = Rig::new();
    let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

    assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
    rig.never_began();
}

#[tokio::test]
async fn a_new_sign_in_cancelled_before_grok_ended_is_not_kept() {
    let rig = Rig::new();
    rig.lingers();
    rig.finishes();
    let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    let folder = rig.accounts().join(id.to_string());
    rig.until("the new file is there", |_| details(&folder).is_some())
        .await;

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

    assert_eq!(rig.outcome(id).await, failed(GROK_NOT_SIGNED_IN));
    rig.never_began();
}

#[tokio::test]
async fn a_new_sign_in_past_its_deadline_is_ended() {
    let timing = Timing {
        deadline: Duration::from_millis(200),
        ..quick()
    };
    for content in [None, Some(SECRET)] {
        let rig = Rig::with(timing, grok_home());
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        rig.replaces(&rig.accounts().join(id.to_string()), content);

        assert_eq!(rig.outcome(id).await, failed(TOO_LATE), "{content:?}");
        rig.never_began();
    }
}

#[tokio::test]
async fn a_label_the_machine_has_signs_in_again_in_the_same_folder() {
    for status in [
        AccountStatus::Ready,
        AccountStatus::Failed,
        AccountStatus::SignedOut,
    ] {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, status);
        let folder = PathBuf::from(&record.directory);
        rig.finishes();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        assert_eq!(rig.folders(), std::slice::from_ref(&folder));
        assert_eq!(
            rig.records(),
            [AccountRecord {
                status: AccountStatus::Ready,
                ..record
            }]
        );
        let opened = lock(&rig.screens.opened);
        assert_eq!(opened[0].home, folder);
        assert!(opened[0].hooks);
        assert!(!opened[0].marked);
        assert_eq!(
            std::fs::read_to_string(folder.join("sessions").join("one.json")).unwrap(),
            "a talk"
        );
        rig.is_in_no_order();
    }
}

#[tokio::test]
async fn a_sign_in_again_that_is_not_ready_changes_nothing() {
    let cases = [
        ("the login that was there", SECRET, None),
        ("2 bytes before and 2 bytes after", "{}", Some("{}")),
        ("an empty file before and 2 bytes after", "", Some("{}")),
    ];
    for (case, before, after) in cases {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Failed);
        rig.replaces(Path::new(&record.directory), Some(before));
        let version = rig.version();
        if let Some(after) = after {
            rig.writes(after);
        }
        rig.go();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(GROK_AGAIN_NOT_SIGNED_IN), "{case}");
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }
}

#[tokio::test]
async fn a_sign_in_again_that_lost_the_old_login_says_it_is_gone() {
    for left in [None, Some(""), Some("{}")] {
        for code in [0, 130] {
            let rig = Rig::new();
            let record = rig.has(Provider::Grok, AccountStatus::Ready);
            let version = rig.version();
            rig.exits(code);
            let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
            rig.replaces(Path::new(&record.directory), left);
            rig.go();

            assert_eq!(
                rig.outcome(id).await,
                failed(GROK_AGAIN_LOGIN_GONE),
                "{left:?} with code {code}"
            );
            assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
            assert_eq!(rig.records(), [record]);
            assert_eq!(rig.version(), version);
        }
    }
}

#[tokio::test]
async fn a_sign_in_again_cancelled_after_the_old_login_was_lost_says_it_is_gone() {
    let rig = Rig::new();
    let record = rig.has(Provider::Grok, AccountStatus::Ready);
    let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    rig.replaces(Path::new(&record.directory), Some("{}"));

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

    assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_LOGIN_GONE));
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn a_cancelled_sign_in_again_changes_nothing() {
    for removed in [false, true] {
        let rig = Rig::new();
        let record = AccountRecord {
            removed,
            ..rig.has(Provider::Grok, AccountStatus::Failed)
        };
        rig.write(&record);
        let folder = PathBuf::from(&record.directory);
        let (version, before) = (rig.version(), details(&folder));
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert_eq!(rig.outcome(id).await, failed(GROK_AGAIN_NOT_SIGNED_IN));
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
        assert_eq!(details(&folder), before);
    }
}

#[tokio::test]
async fn a_sign_in_again_that_wrote_a_login_grok_did_not_confirm_says_so() {
    let cases: [Case; 2] = [
        ("another code than 0", |rig| rig.exits(1)),
        ("a code nobody could read", |rig| {
            rig.screens.loses_codes.store(true, Ordering::SeqCst);
        }),
    ];
    for (case, set) in cases {
        let rig = Rig::new();
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        let version = rig.version();
        set(&rig);
        rig.finishes();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, failed(GROK_AGAIN_NOT_CONFIRMED), "{case}");
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }
}

async fn cancelled_after_the_new_file(code: Option<i32>) -> (Rig, AccountRecord, Outcome) {
    let rig = Rig::new();
    let record = rig.has(Provider::Grok, AccountStatus::Failed);
    let folder = PathBuf::from(&record.directory);
    let before = details(&folder);
    rig.lingers();
    rig.finishes();
    let (id, terminal) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    rig.until("the new file is there", |_| {
        let now = details(&folder);
        grok_auth::signed_in(before, now, Some(0))
    })
    .await;
    let answer = if let Some(code) = code {
        lock(&rig.screens.codes).insert(terminal, code);
        Cancelled::TooLate
    } else {
        Cancelled::Ended
    };

    assert_eq!(rig.sign_ins.cancel(id).await, answer);

    let outcome = rig.outcome(id).await;
    (rig, record, outcome)
}

#[tokio::test]
async fn a_sign_in_again_grok_had_finished_is_too_late_to_cancel() {
    let (rig, record, outcome) = cancelled_after_the_new_file(Some(0)).await;

    assert_eq!(outcome, signed_in());
    assert_eq!(
        rig.records(),
        [AccountRecord {
            status: AccountStatus::Ready,
            ..record
        }]
    );
}

#[tokio::test]
async fn a_sign_in_again_cancelled_before_grok_ended_says_there_is_a_new_login() {
    let (rig, record, outcome) = cancelled_after_the_new_file(None).await;

    assert_eq!(outcome, failed(GROK_AGAIN_NOT_CONFIRMED));
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn a_label_a_removed_and_a_live_account_have_signs_in_the_live_one() {
    for live_at in [0, 1] {
        let rig = Rig::new();
        for _ in 0..2 {
            rig.has(Provider::Grok, AccountStatus::SignedOut);
        }
        let listed = rig.records();
        let live = listed[live_at].clone();
        let removed = AccountRecord {
            removed: true,
            ..listed[1 - live_at].clone()
        };
        rig.write(&removed);
        assert_eq!(rig.records()[live_at], live);
        rig.finishes();

        let (_, outcome) = rig.signs().await;

        assert_eq!(outcome, signed_in());
        assert_eq!(
            lock(&rig.screens.opened)[0].home,
            PathBuf::from(&live.directory)
        );
        let records = rig.records();
        assert_eq!(records.len(), 2);
        assert!(records.contains(&removed));
        assert!(records.contains(&AccountRecord {
            status: AccountStatus::Ready,
            ..live
        }));
    }
}

#[tokio::test]
async fn a_sign_in_again_past_its_deadline_keeps_the_account_and_its_folder() {
    let timing = Timing {
        deadline: Duration::from_millis(200),
        ..quick()
    };
    let rig = Rig::with(timing, grok_home());
    let record = rig.has(Provider::Grok, AccountStatus::Failed);
    let folder = PathBuf::from(&record.directory);

    let (_, outcome) = rig.signs().await;

    assert_eq!(outcome, failed(TOO_LATE));
    assert_eq!(rig.records(), [record]);
    assert!(folder.join("sessions").join("one.json").is_file());
}

#[tokio::test]
async fn a_sign_in_again_past_its_deadline_says_what_became_of_the_login() {
    let timing = Timing {
        deadline: Duration::from_millis(200),
        ..quick()
    };
    for (left, reason) in [
        (Some(SECRET), GROK_AGAIN_NOT_CONFIRMED),
        (Some("{}"), GROK_AGAIN_LOGIN_GONE),
        (None, GROK_AGAIN_LOGIN_GONE),
    ] {
        let rig = Rig::with(timing, grok_home());
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        let version = rig.version();
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        rig.replaces(Path::new(&record.directory), left);

        assert_eq!(rig.outcome(id).await, failed(reason), "{left:?}");
        assert_eq!(rig.records(), [record]);
        assert_eq!(rig.version(), version);
    }
}

#[tokio::test]
async fn a_sign_in_whose_folder_cannot_be_looked_at_says_it_was_not_checked() {
    for (again, reason) in [(false, NOT_CHECKED), (true, GROK_AGAIN_NOT_CHECKED)] {
        let rig = Rig::new();
        if again {
            rig.has(Provider::Grok, AccountStatus::Failed);
        }
        let records = rig.records();
        let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
        let folder = rig.folders().remove(0);
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, "not a folder").unwrap();
        rig.go();

        assert_eq!(rig.outcome(id).await, failed(reason));
        assert_eq!(rig.records(), records);
    }
}

#[tokio::test]
async fn a_removed_label_comes_back_with_its_old_folder() {
    let rig = Rig::new();
    let record = rig.has(Provider::Grok, AccountStatus::Ready);
    assert_eq!(
        rig.sign_ins.remove_account(record.id).await.unwrap(),
        AccountRemoval::Removed
    );
    rig.finishes();

    let (_, outcome) = rig.signs().await;

    assert_eq!(outcome, signed_in());
    assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn an_account_removed_while_it_signs_in_again_stays_removed() {
    let rig = Rig::new();
    let record = rig.has(Provider::Grok, AccountStatus::Failed);
    let (id, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    rig.sign_ins.remove_account(record.id).await.unwrap();
    rig.finishes();

    assert_eq!(rig.outcome(id).await, failed(NOT_KEPT));
    assert_eq!(
        rig.records(),
        [AccountRecord {
            removed: true,
            ..record
        }]
    );
}

#[tokio::test]
async fn two_new_sign_ins_with_one_label_keep_one_account() {
    let rig = Rig::new();
    let (first, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    let (second, _) = rig.sign_ins.start_grok("Work", false).await.unwrap();
    assert_eq!(rig.folders().len(), 2);
    rig.finishes();

    let outcomes = [rig.outcome(first).await, rig.outcome(second).await];

    let twice = Outcome::Duplicate {
        email: "Work".into(),
    };
    assert!(outcomes.contains(&signed_in()));
    assert!(outcomes.contains(&twice));
    assert_eq!(rig.records().len(), 1);
    assert_eq!(rig.folders(), [PathBuf::from(&rig.records()[0].directory)]);
}

#[tokio::test]
async fn a_label_another_machine_or_another_agent_has_is_a_new_account() {
    let rig = Rig::new();
    let codex = rig.has(Provider::Codex, AccountStatus::Ready);
    let other = MachineId::random();
    let there = AccountRecord {
        id: AccountId::random(),
        owner: other,
        identity: IdentityKey::new("grok", "there"),
        provider: Provider::Grok,
        ..codex.clone()
    };
    lock(&rig.store)
        .write_own_factory(other, FactoryBody::Account(there.clone()))
        .unwrap();
    rig.finishes();

    let (id, outcome) = rig.signs().await;

    assert_eq!(outcome, signed_in());
    let records = rig.records();
    assert_eq!(records.len(), 3);
    assert!(records.contains(&codex) && records.contains(&there));
    let made = records.iter().find(|record| record.id == id).unwrap();
    assert_eq!(made.identity, IdentityKey::new("grok", &id.to_string()));
    assert_eq!(made.owner, rig.me);
}

#[tokio::test]
async fn a_sign_in_that_cannot_start_says_why_and_leaves_nothing_new() {
    let unset = Rig::new();
    let none = SignIns::build(
        unset.me,
        &unset.data.path().join("home"),
        vec!["a-claude-nobody-runs-here".to_owned()],
        unset.store.clone(),
        unset.screens.clone(),
        unset.orders.clone(),
        quick(),
    );
    assert!(matches!(
        none.start_grok("Work", false).await,
        Err(SignInError::GrokUnset)
    ));
    unset.never_began();

    let hookless = Rig::with(quick(), no_hooks());
    assert!(matches!(
        hookless.sign_ins.start_grok("Work", false).await,
        Err(SignInError::Folder(io::ErrorKind::StorageFull))
    ));
    hookless.never_began();

    let full = Rig::new();
    full.screens.refuses.store(true, Ordering::SeqCst);
    assert!(matches!(
        full.sign_ins.start_grok("Work", false).await,
        Err(SignInError::Terminal(_))
    ));
    full.never_began();
}

#[tokio::test]
async fn a_sign_in_again_that_cannot_start_keeps_the_account_and_its_folder() {
    for (home, refuses) in [(no_hooks(), false), (grok_home(), true)] {
        let rig = Rig::with(quick(), home);
        rig.screens.refuses.store(refuses, Ordering::SeqCst);
        let record = rig.has(Provider::Grok, AccountStatus::Ready);
        let folder = PathBuf::from(&record.directory);
        let before = details(&folder);

        assert!(rig.sign_ins.start_grok("Work", false).await.is_err());

        assert_eq!(rig.records(), [record]);
        assert_eq!(details(&folder), before);
        assert!(folder.join("sessions").join("one.json").is_file());
    }
}

#[tokio::test]
async fn remove_marks_a_grok_record_removed_and_keeps_its_folder() {
    let rig = Rig::new();
    let record = rig.has(Provider::Grok, AccountStatus::Ready);
    let folder = PathBuf::from(&record.directory);
    let before = details(&folder);

    for _ in 0..2 {
        assert_eq!(
            rig.sign_ins.remove_account(record.id).await.unwrap(),
            AccountRemoval::Removed
        );
        assert_eq!(rig.version(), Some(2));
    }

    assert_eq!(
        rig.records(),
        [AccountRecord {
            removed: true,
            ..record
        }]
    );
    assert_eq!(details(&folder), before);
    assert!(folder.join("sessions").join("one.json").is_file());
    rig.is_in_no_order();
}

#[tokio::test]
async fn remove_refuses_an_account_that_is_not_groks_or_not_here() {
    let rig = Rig::new();
    let kept: Vec<_> = [Provider::Claude, Provider::Codex]
        .map(|provider| rig.has(provider, AccountStatus::Ready))
        .into();
    let other = MachineId::random();
    let there = AccountRecord {
        id: AccountId::random(),
        owner: other,
        provider: Provider::Grok,
        ..kept[0].clone()
    };
    lock(&rig.store)
        .write_own_factory(other, FactoryBody::Account(there.clone()))
        .unwrap();

    for record in &kept {
        assert_eq!(
            rig.sign_ins.remove_account(record.id).await.unwrap(),
            AccountRemoval::OtherProvider
        );
    }
    for account in [there.id, AccountId::random()] {
        assert_eq!(
            rig.sign_ins.remove_account(account).await.unwrap(),
            AccountRemoval::Unknown
        );
    }

    assert!(rig.records().iter().all(|record| !record.removed));
}
