use std::os::unix::fs::PermissionsExt as _;
use std::process::Stdio;

use bytes::Bytes;
use futures::{StreamExt as _, stream};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::AsyncWriteExt as _;

use super::*;
use crate::sign_in_terminal::Watched;
use crate::terminals::Output;
use crate::test_log::Logged;

#[path = "antigravity_accounts.rs"]
pub(crate) mod added_accounts;

const WAIT: Duration = Duration::from_secs(20);

pub(crate) const EMAIL: &str = "someone.private@example.test";

pub(crate) struct StandIn(PathBuf);

impl StandIn {
    pub(crate) fn new(dir: &Path) -> Self {
        let here = dir.canonicalize().unwrap().join("agy-stand-in");
        std::fs::create_dir(&here).unwrap();
        let stand_in = Self(here);
        stand_in.write("version", "agy 1.4.2");
        stand_in.write("models", "gemini-a\tGemini A\ngemini-b\tGemini B\n");
        stand_in.write(
            "agy",
            &format!(
                "#!/bin/sh\n\
                     here='{}'\n\
                     case \"$1\" in\n\
                     login)\n\
                       code=1\n\
                       if [ -f \"$here/signed-in\" ]; then code=0; fi\n\
                       if [ -f \"$here/code\" ]; then code=$(cat \"$here/code\"); fi\n\
                       echo x >> \"$here/asked\"\n\
                       while [ -f \"$here/held\" ]; do sleep 0.02; done\n\
                       echo 'Signed in as {EMAIL}'\n\
                       echo 'Signed in as {EMAIL}' >&2\n\
                       exit \"$code\" ;;\n\
                     --version)\n\
                       cat \"$here/version\" ;;\n\
                     models)\n\
                       [ -f \"$here/signed-in\" ] && cat \"$here/models\" ;;\n\
                     --no-server)\n\
                       pwd > \"$here/cwd\"\n\
                       ls -A > \"$here/listing\"\n\
                       printf '%s\\n' \"$@\" > \"$here/args\"\n\
                       echo \"${{SSH_CONNECTION-none}}\" > \"$here/ssh\"\n\
                       cp \"$3\" \"$here/settings\"\n\
                       echo 'Signed in as {EMAIL}'\n\
                       touch \"$here/up\"\n\
                       while read -r line; do\n\
                         case \"$line\" in /exit) exit 0 ;; esac\n\
                       done ;;\n\
                     esac\n",
                stand_in.0.display()
            ),
        );
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(stand_in.0.join("agy"), executable).unwrap();
        stand_in
    }

    pub(crate) fn command(&self) -> Vec<String> {
        vec![self.0.join("agy").display().to_string()]
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn wrote(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    pub(crate) fn signs_in(&self) {
        self.write("signed-in", "");
    }

    pub(crate) fn signs_out(&self) {
        std::fs::remove_file(self.0.join("signed-in")).unwrap();
    }

    pub(crate) fn status_exits(&self, code: i32) {
        self.write("code", &code.to_string());
    }

    pub(crate) fn holds_its_answer(&self) {
        self.write("held", "");
    }

    pub(crate) fn answers(&self) {
        std::fs::remove_file(self.0.join("held")).unwrap();
    }

    pub(crate) fn loses_its_models(&self) {
        std::fs::rename(self.0.join("models"), self.0.join("lost")).unwrap();
    }

    pub(crate) fn finds_its_models(&self) {
        std::fs::rename(self.0.join("lost"), self.0.join("models")).unwrap();
    }

    pub(crate) fn prints_version(&self, version: &str) {
        self.write("version", version);
    }

    pub(crate) fn is_removed(&self) {
        std::fs::rename(self.0.join("agy"), self.0.join("away")).unwrap();
    }

    pub(crate) fn asked(&self) -> usize {
        self.wrote("asked").lines().count()
    }

    pub(crate) async fn is_up(&self) {
        until("the stand-in is up", || self.0.join("up").exists()).await;
    }

    pub(crate) async fn is_asked_again(&self) {
        let before = self.asked();
        until("the status is read twice more", || {
            self.asked() >= before + 2 * TRIES
        })
        .await;
    }
}

const TRIES: usize = if cfg!(target_os = "linux") { 2 } else { 1 };

pub(crate) async fn until(what: &str, done: impl Fn() -> bool) {
    let waited = tokio::time::timeout(WAIT, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    waited.await.unwrap_or_else(|_| panic!("never: {what}"));
}

struct Seat {
    child: Option<tokio::process::Child>,
    keyboard: Option<tokio::process::ChildStdin>,
    group: i32,
}

#[derive(Default)]
pub(crate) struct Desk {
    seats: Mutex<HashMap<TerminalId, Seat>>,
    envs: Mutex<Vec<Vec<(String, String)>>>,
    refuses: AtomicBool,
    codes: Arc<Mutex<HashMap<TerminalId, i32>>>,
}

impl Desk {
    pub(crate) async fn types_exit(&self, terminal: TerminalId) {
        let keyboard = lock(&self.seats)
            .get_mut(&terminal)
            .unwrap()
            .keyboard
            .take();
        keyboard.unwrap().write_all(b"/exit\n").await.unwrap();
    }

    pub(crate) fn opened_nothing(&self) -> bool {
        lock(&self.envs).is_empty()
    }

    pub(crate) fn holds_open(&self, terminal: TerminalId) -> bool {
        lock(&self.seats).contains_key(&terminal)
    }

    pub(crate) fn ends(&self, terminal: TerminalId) {
        let group = lock(&self.seats)[&terminal].group;
        killpg(Pid::from_raw(group), Signal::SIGKILL).unwrap();
    }
}

impl Holds for Desk {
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
            lock(&self.envs).push(env.to_vec());
            let mut child = tokio::process::Command::new(&argv[0])
                .args(&argv[1..])
                .env("SSH_CONNECTION", "the daemon's own")
                .envs(env.iter().cloned())
                .stdin(Stdio::piped())
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let seat = Seat {
                keyboard: child.stdin.take(),
                group: i32::try_from(child.id().unwrap()).unwrap(),
                child: Some(child),
            };
            lock(&self.seats).insert(id, seat);
            Ok(id)
        })
    }
}

impl Watched for Desk {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
        Box::pin(async move {
            let mut child = lock(&self.seats)
                .get_mut(&terminal)
                .and_then(|seat| seat.child.take())
                .ok_or(TerminalError::Unknown(terminal))?;
            let codes = self.codes.clone();
            let output: Output = stream::once(async move {
                if let Some(code) = child.wait().await.ok().and_then(|ended| ended.code()) {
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
            if let Some(seat) = lock(&self.seats).remove(&terminal) {
                let _ = killpg(Pid::from_raw(seat.group), Signal::SIGKILL);
            }
            Ok(())
        })
    }

    fn exit_code(&self, terminal: TerminalId) -> Option<i32> {
        lock(&self.codes).get(&terminal).copied()
    }
}

struct NoOrders;

impl Orders for NoOrders {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        panic!("an Antigravity sign-in asked for an order: {edit:?}")
    }
}

pub(crate) struct Rig {
    pub(crate) data: tempfile::TempDir,
    pub(crate) me: MachineId,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) desk: Arc<Desk>,
    pub(crate) agy: StandIn,
    pub(crate) sign_ins: SignIns,
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self::timed(Timing {
            status: Duration::from_millis(50),
            ..Timing::DAEMON
        })
    }

    fn timed(timing: Timing) -> Self {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Store::open(data.path().join("foundry.db")).unwrap();
        let store = Arc::new(Mutex::new(store));
        let desk = Arc::new(Desk::default());
        let agy = StandIn::new(data.path());
        let sign_ins = SignIns::build(
            me,
            &data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            store.clone(),
            desk.clone(),
            Arc::new(NoOrders),
            timing,
        )
        .with_installers(Installers::stand_in(&data.path().join("install.sh")))
        .with_agy(agy.command());
        Self {
            data,
            me,
            store,
            desk,
            agy,
            sign_ins,
        }
    }

    fn running(&self, agy: &str) -> SignIns {
        SignIns::build(
            self.me,
            &self.data.path().join("home"),
            vec!["a-claude-nobody-runs-here".to_owned()],
            self.store.clone(),
            self.desk.clone(),
            Arc::new(NoOrders),
            Timing::DAEMON,
        )
        .with_installers(Installers::stand_in(&self.data.path().join("install.sh")))
        .with_agy(vec![agy.to_owned()])
    }

    fn installs(&self, script: &str) {
        std::fs::write(
            self.data.path().join("install.sh"),
            format!("here='{}'\n{script}\n", self.agy.0.display()),
        )
        .unwrap();
    }

    async fn started(&self) -> (AccountId, TerminalId) {
        let started = self.sign_ins.start_antigravity().await.unwrap();
        self.agy.is_up().await;
        started
    }

    pub(crate) async fn outcome(&self, id: AccountId) -> Outcome {
        until("the sign-in has an outcome", || {
            self.sign_ins.outcome(id) != Some(Outcome::Pending)
        })
        .await;
        self.sign_ins.outcome(id).expect("the sign-in is known")
    }

    pub(crate) fn assert_nothing_kept(&self) {
        assert_eq!(lock(&self.store).accounts().unwrap(), []);
        let folders = std::fs::read_dir(self.data.path().join("home").join("accounts"));
        assert_eq!(folders.map(Iterator::count).unwrap_or_default(), 0);
    }

    fn signalled(&self) -> bool {
        self.sign_ins.agy_changed().swap(false, Ordering::SeqCst)
    }
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed {
        reason: reason.to_owned(),
    }
}

#[test]
fn the_daemon_reads_the_status_every_ten_seconds() {
    assert_eq!(Timing::DAEMON.status, Duration::from_secs(10));
}

#[tokio::test]
async fn it_runs_agy_alone_in_an_empty_folder_its_settings_trust() {
    let rig = Rig::new();

    let (_, terminal) = rig.started().await;

    let cwd = rig.agy.wrote("cwd").trim_end().to_owned();
    let accounts = rig.data.path().canonicalize().unwrap();
    assert!(Path::new(&cwd).starts_with(accounts.join("home").join("accounts")));
    assert_eq!(rig.agy.wrote("listing"), "");
    let args = rig.agy.wrote("args");
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(args.len(), 3, "{args:?}");
    assert_eq!(args[..2], ["--no-server", "--settings"]);
    assert!(!Path::new(args[2]).starts_with(&cwd), "{args:?}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&rig.agy.wrote("settings")).unwrap(),
        serde_json::json!({ "trustedWorkspaces": [cwd] })
    );
    rig.desk.ends(terminal);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn on_linux_it_always_runs_as_over_ssh() {
    let rig = Rig::new();

    let (_, terminal) = rig.started().await;

    assert_eq!(
        *lock(&rig.desk.envs),
        [[("SSH_CONNECTION".to_owned(), "1".to_owned())]]
    );
    assert_eq!(rig.agy.wrote("ssh"), "1\n");
    rig.desk.ends(terminal);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn on_macos_it_never_runs_as_over_ssh() {
    let rig = Rig::new();

    let (_, terminal) = rig.started().await;

    assert_eq!(rig.agy.wrote("ssh"), "none\n");
    rig.desk.ends(terminal);
}

mod a_machine_without_agy {
    use super::*;

    const FAILED: &str = "Antigravity could not be installed on this machine, so nothing changed. Its terminal says why.";

    #[tokio::test]
    async fn installs_it_and_then_signs_in() {
        let rig = Rig::new();
        rig.agy.is_removed();
        rig.installs("mv \"$here/away\" \"$here/agy\"");

        let (id, terminal) = rig.started().await;

        assert_eq!(rig.agy.wrote("args").lines().next(), Some("--no-server"));
        assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        rig.agy.signs_in();
        rig.desk.types_exit(terminal).await;
        assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
        rig.assert_nothing_kept();
    }

    #[tokio::test]
    async fn says_that_the_install_failed_once_enter_is_pressed() {
        let rig = Rig::new();
        rig.agy.is_removed();
        for (script, sign_ins) in [
            ("exit 3", rig.sign_ins.clone()),
            ("exit 0", rig.running("an-agy-nobody-installed")),
        ] {
            rig.installs(script);

            let (id, terminal) = sign_ins.start_antigravity().await.unwrap();

            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(sign_ins.outcome(id), Some(Outcome::Pending));
            rig.desk.types_exit(terminal).await;
            until("the sign-in has an outcome", || {
                sign_ins.outcome(id) != Some(Outcome::Pending)
            })
            .await;
            assert_eq!(sign_ins.outcome(id), Some(failed(FAILED)));
            assert_eq!(rig.agy.wrote("args"), "");
            rig.assert_nothing_kept();
        }
    }

    #[tokio::test]
    async fn a_cancel_during_or_after_the_install_leaves_nothing() {
        for script in ["sleep 600", "exit 3"] {
            let rig = Rig::new();
            rig.agy.is_removed();
            rig.installs(&format!("touch \"$here/installing\"\n{script}"));
            let (id, terminal) = rig.sign_ins.start_antigravity().await.unwrap();
            until("the installer runs", || {
                rig.agy.0.join("installing").exists()
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

            assert!(!rig.desk.holds_open(terminal));
            assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
            rig.assert_nothing_kept();
        }
    }
}

#[tokio::test]
async fn an_install_cut_off_by_the_daemons_death_leaves_only_what_the_sweep_removes() {
    let rig = Rig::new();
    rig.agy.is_removed();
    rig.installs("touch \"$here/installing\"\nsleep 600");
    let (_, terminal) = rig.sign_ins.start_antigravity().await.unwrap();
    until("the installer runs", || {
        rig.agy.0.join("installing").exists()
    })
    .await;
    let accounts = rig.data.path().join("home").join("accounts");
    assert_eq!(std::fs::read_dir(&accounts).unwrap().count(), 2);

    sweep(&accounts, &rig.store);

    rig.assert_nothing_kept();
    rig.desk.ends(terminal);
}

#[tokio::test]
async fn an_install_not_finished_in_time_is_ended_with_its_own_reason() {
    for (script, reason) in [
        ("sleep 600", ANTIGRAVITY_TOO_LATE),
        (
            "exit 3",
            "Antigravity could not be installed on this machine, so nothing changed. Its terminal says why.",
        ),
    ] {
        let rig = Rig::timed(Timing {
            deadline: Duration::from_secs(2),
            ..Timing::DAEMON
        });
        rig.agy.is_removed();
        rig.installs(script);

        let (id, terminal) = rig.sign_ins.start_antigravity().await.unwrap();

        assert_eq!(rig.outcome(id).await, failed(reason), "{script}");
        assert!(!rig.desk.holds_open(terminal), "{script}");
        rig.assert_nothing_kept();
    }
}

#[tokio::test]
async fn an_agy_on_the_daemons_path_is_not_called_missing() {
    let rig = Rig::new();

    let (_, terminal) = rig.running("true").start_antigravity().await.unwrap();

    assert!(rig.desk.holds_open(terminal));
}

#[tokio::test]
async fn it_is_pending_while_the_terminal_is_open_and_signed_in_when_it_has_ended() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    rig.agy.is_asked_again().await;
    assert!(!rig.signalled(), "signed out is no news");

    rig.agy.signs_in();
    rig.agy.is_asked_again().await;

    assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
    assert!(rig.signalled(), "the machine's entry is read again at once");
    rig.agy.is_asked_again().await;
    assert!(!rig.signalled(), "it is said once");

    rig.desk.types_exit(terminal).await;

    assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
    assert!(rig.signalled(), "and read again when the sign-in ends");
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_terminal_that_ends_signed_out_says_that_nothing_changed() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;

    rig.desk.types_exit(terminal).await;

    assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
    assert!(ANTIGRAVITY_NOT_SIGNED_IN.contains("nothing changed"));
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_sign_in_that_is_undone_before_the_terminal_ends_is_signed_out() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    rig.agy.signs_in();
    rig.agy.is_asked_again().await;
    rig.agy.signs_out();

    rig.desk.types_exit(terminal).await;

    assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_cancel_ends_the_terminal_and_says_that_nothing_changed() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    assert!(rig.desk.holds_open(terminal));

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

    assert!(!rig.desk.holds_open(terminal));
    assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_cancelled_sign_in_that_had_signed_in_is_signed_in() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    rig.agy.signs_in();

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

    assert!(!rig.desk.holds_open(terminal));
    assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
    assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::MachineSignedIn));
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_status_that_cannot_be_read_keeps_a_signed_in_that_was() {
    let rig = Rig::new();
    rig.agy.signs_in();
    let (id, terminal) = rig.started().await;
    rig.agy.is_asked_again().await;
    rig.agy.status_exits(7);

    rig.desk.types_exit(terminal).await;

    assert_eq!(rig.outcome(id).await, Outcome::MachineSignedIn);
}

#[tokio::test]
async fn a_status_that_cannot_be_read_after_a_signed_out_one_is_not_called_signed_out() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    rig.agy.is_asked_again().await;
    rig.agy.status_exits(7);

    rig.desk.types_exit(terminal).await;

    assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_CHECKED));
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_status_never_read_is_not_known_however_the_terminal_ends() {
    for in_time in [true, false] {
        let rig = Rig::timed(Timing {
            deadline: Duration::from_secs(if in_time { 600 } else { 2 }),
            ..Timing::DAEMON
        });
        rig.agy.status_exits(7);
        let (id, terminal) = rig.started().await;
        if in_time {
            rig.desk.types_exit(terminal).await;
        }

        assert_eq!(
            rig.outcome(id).await,
            failed(ANTIGRAVITY_NOT_CHECKED),
            "in time: {in_time}"
        );
        assert!(!rig.desk.holds_open(terminal), "it is closed");
        rig.assert_nothing_kept();
    }
    assert!(ANTIGRAVITY_NOT_CHECKED.contains("may or may not be signed in"));
    assert!(ANTIGRAVITY_NOT_CHECKED.contains("Nothing changed in Foundry"));
}

#[tokio::test]
async fn a_sign_in_not_finished_in_time_is_ended_and_checked() {
    for (signs_in, wanted) in [
        (false, failed(ANTIGRAVITY_TOO_LATE)),
        (true, Outcome::MachineSignedIn),
    ] {
        let rig = Rig::timed(Timing {
            deadline: Duration::from_secs(2),
            ..Timing::DAEMON
        });
        if signs_in {
            rig.agy.signs_in();
        }
        let (id, terminal) = rig.started().await;

        assert_eq!(rig.outcome(id).await, wanted);
        assert!(!rig.desk.holds_open(terminal), "it is closed");
        rig.assert_nothing_kept();
    }
}

#[tokio::test]
async fn a_terminal_that_cannot_open_leaves_no_folder() {
    let rig = Rig::new();
    rig.desk.refuses.store(true, Ordering::SeqCst);

    let started = rig.sign_ins.start_antigravity().await;

    assert!(
        matches!(started, Err(SignInError::Terminal(_))),
        "{started:?}"
    );
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn an_outcome_is_forgotten_after_it_was_kept() {
    let rig = Rig::timed(Timing {
        kept: Duration::from_secs(1),
        ..Timing::DAEMON
    });
    let (id, terminal) = rig.started().await;
    rig.desk.types_exit(terminal).await;
    rig.outcome(id).await;

    until("it is forgotten", || rig.sign_ins.outcome(id).is_none()).await;
}

#[tokio::test]
async fn a_folder_left_by_a_daemon_that_died_carries_the_mark_the_sweep_reads() {
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;

    let dir = rig.data.path().join("home").join("accounts");
    assert!(dir.join(id.to_string()).join(SIGNING_IN).exists());
    rig.desk.ends(terminal);
}

#[tokio::test]
async fn no_email_address_is_logged() {
    let logged = Logged::everywhere();
    let rig = Rig::new();
    let (id, terminal) = rig.started().await;
    rig.agy.signs_in();
    rig.agy.is_asked_again().await;
    rig.desk.types_exit(terminal).await;

    let outcome = rig.outcome(id).await;

    assert_eq!(
        serde_json::to_value(outcome).unwrap(),
        serde_json::json!({ "state": "machine_signed_in" })
    );
    assert!(!logged.text().contains(EMAIL));
}
