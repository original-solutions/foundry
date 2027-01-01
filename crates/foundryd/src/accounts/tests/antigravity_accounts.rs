use foundry_proto::factory::AtLimit;
use foundry_proto::ids::SessionId;

use super::*;

const TOKEN: &str = "antigravity-oauth-token-unified";
const SECRET: &str = "a-token-only-agy-may-read";
const NOT_INSTALLED: &str = "Antigravity could not be installed on this machine, so no account was added. Its terminal says why.";
const NOT_INSTALLED_AGAIN: &str = "Antigravity could not be installed on this machine, so nothing changed. Its terminal says why.";

pub(crate) struct Rig(super::Rig);

impl std::ops::Deref for Rig {
    type Target = super::Rig;

    fn deref(&self) -> &super::Rig {
        &self.0
    }
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self::timed(Timing::DAEMON)
    }

    fn timed(timing: Timing) -> Self {
        let rig = super::Rig::timed(timing);
        rig.agy.write(
            "agy",
            &format!(
                "#!/bin/sh\n\
                     here='{}'\n\
                     case \"$1\" in\n\
                     login)\n\
                       env > \"$here/status-env\"\n\
                       echo x >> \"$here/asked\"\n\
                       while [ -f \"$here/held\" ]; do sleep 0.02; done\n\
                       echo 'Signed in as {EMAIL}'\n\
                       if [ -f \"$here/code\" ]; then exit \"$(cat \"$here/code\")\"; fi\n\
                       case \"$HOME\" in\n\
                       '{}'/*) ls \"$HOME\"/.gemini/antigravity-cli/{TOKEN} > /dev/null 2>&1 ;;\n\
                       *) exit 1 ;;\n\
                       esac ;;\n\
                     --no-server)\n\
                       pwd > \"$here/cwd\"\n\
                       env > \"$here/env\"\n\
                       printf '%s\\n' \"$@\" > \"$here/args\"\n\
                       cp \"$3\" \"$here/settings\"\n\
                       touch \"$here/up\"\n\
                       while read -r line; do\n\
                         case \"$line\" in /exit) exit 0 ;; esac\n\
                       done ;;\n\
                     esac\n",
                rig.agy.0.display(),
                rig.data.path().join("home").join("accounts").display()
            ),
        );
        Self(rig)
    }

    fn accounts(&self) -> PathBuf {
        self.data.path().join("home").join("accounts")
    }

    fn folders(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.accounts())
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    fn records(&self) -> Vec<AccountRecord> {
        lock(&self.store).accounts().unwrap()
    }

    pub(crate) fn only(&self) -> AccountRecord {
        let records = self.records();
        assert_eq!(records.len(), 1, "{records:?}");
        records[0].clone()
    }

    fn write(&self, record: &AccountRecord) {
        lock(&self.store)
            .write_own_factory(record.owner, FactoryBody::Account(record.clone()))
            .unwrap();
    }

    fn has(&self, provider: Provider, status: AccountStatus) -> AccountRecord {
        let id = AccountId::random();
        let directory = self.accounts().join(id.to_string());
        private_folder::make_own(&directory).unwrap();
        let record = AccountRecord {
            kind: AccountKind::Subscription,
            id,
            owner: self.me,
            provider,
            identity: IdentityKey::new(provider.as_str(), &id.to_string()),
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

    async fn begins(&self) -> (AccountId, TerminalId) {
        let _ = std::fs::remove_file(self.agy.0.join("up"));
        let begun = self.sign_ins.start_antigravity_account("Work").await;
        let begun = begun.unwrap();
        self.agy.is_up().await;
        begun
    }

    fn env(&self, name: &str) -> HashMap<String, String> {
        self.agy
            .wrote(name)
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    pub(crate) async fn signs_in(&self) {
        self.agy.is_up().await;
        let home = PathBuf::from(&self.env("env")["HOME"]);
        assert!(home.starts_with(self.accounts()), "{}", home.display());
        signed_in_at(&home, SECRET);
    }

    async fn exits(&self, (id, terminal): (AccountId, TerminalId)) -> Outcome {
        self.desk.types_exit(terminal).await;
        self.outcome(id).await
    }
}

fn signed_in_at(home: &Path, token: &str) {
    let folder = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(TOKEN), token).unwrap();
}

fn added() -> Outcome {
    Outcome::SignedIn {
        email: "Work".into(),
        plan: Plan::default(),
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn a_new_label_runs_agy_in_a_private_home_of_its_own_and_a_trusted_empty_folder() {
    let rig = Rig::new();

    let (id, terminal) = rig.begins().await;

    let home = rig.accounts().join(id.to_string());
    assert_eq!(mode(&home), 0o700);
    let env = rig.env("env");
    assert_eq!(env["HOME"], home.display().to_string());
    if cfg!(target_os = "linux") {
        assert_eq!(env["SSH_CONNECTION"], "1");
        assert!(!env.contains_key("DBUS_SESSION_BUS_ADDRESS"));
        assert!(!env.contains_key("XDG_RUNTIME_DIR"));
    } else {
        assert!(!env.contains_key("SSH_CONNECTION"));
    }
    let cwd = rig.agy.wrote("cwd").trim_end().to_owned();
    assert!(!Path::new(&cwd).starts_with(home.canonicalize().unwrap()));
    assert!(
        rig.agy
            .wrote("args")
            .starts_with("--no-server\n--settings\n")
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&rig.agy.wrote("settings")).unwrap(),
        serde_json::json!({ "trustedWorkspaces": [cwd] })
    );
    assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
    rig.desk.ends(terminal);
}

#[tokio::test]
async fn a_ready_sign_in_writes_its_record_and_keeps_only_its_own_folder() {
    let rig = Rig::new();
    let logged = Logged::everywhere();
    let begun = rig.begins().await;
    rig.signs_in().await;

    assert_eq!(rig.exits(begun).await, added());

    let directory = rig.accounts().join(begun.0.to_string());
    assert_eq!(
        rig.records(),
        [AccountRecord {
            kind: AccountKind::Subscription,
            id: begun.0,
            owner: rig.me,
            provider: Provider::Antigravity,
            identity: IdentityKey::new("antigravity", &begun.0.to_string()),
            email: "Work".into(),
            plan: Plan::default(),
            directory: directory.display().to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }]
    );
    assert_eq!(
        rig.env("status-env")["HOME"],
        directory.display().to_string()
    );
    assert_eq!(rig.folders(), [directory]);
    for secret in [EMAIL, SECRET] {
        assert!(!logged.text().contains(secret), "{}", logged.text());
    }
}

#[tokio::test]
async fn nothing_is_added_while_the_terminal_is_open() {
    let rig = Rig::new();
    let (id, terminal) = rig.begins().await;
    rig.signs_in().await;

    tokio::time::sleep(Duration::from_millis(300)).await;

    assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
    assert!(rig.desk.holds_open(terminal));
    assert_eq!(rig.records(), []);
    assert_eq!(rig.agy.asked(), 0);
    rig.desk.ends(terminal);
}

#[tokio::test]
async fn a_cancel_adds_nothing_also_when_the_sign_in_file_is_there() {
    for signed_in in [false, true] {
        let rig = Rig::new();
        let (id, terminal) = rig.begins().await;
        if signed_in {
            rig.signs_in().await;
        }

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);

        assert!(!rig.desk.holds_open(terminal));
        assert_eq!(
            rig.outcome(id).await,
            failed(ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN)
        );
        rig.assert_nothing_kept();
    }
}

#[tokio::test]
async fn a_cancel_while_the_status_is_read_adds_nothing() {
    let rig = Rig::new();
    rig.agy.holds_its_answer();
    let (id, terminal) = rig.begins().await;
    rig.signs_in().await;
    rig.desk.types_exit(terminal).await;
    until("the status is asked", || rig.agy.asked() == 1).await;

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
    rig.agy.answers();

    assert_eq!(
        rig.outcome(id).await,
        failed(ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN)
    );
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn an_end_that_is_not_ready_adds_nothing() {
    let cases = [
        (None, Some("1"), ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN),
        (None, Some("0"), ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN),
        (Some(""), Some("0"), ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN),
        (Some(SECRET), Some("1"), ANTIGRAVITY_ACCOUNT_NOT_SIGNED_IN),
        (Some(SECRET), Some("2"), NOT_CHECKED),
    ];
    for (token, code, why) in cases {
        let rig = Rig::new();
        let begun = rig.begins().await;
        if let Some(token) = token {
            signed_in_at(&rig.accounts().join(begun.0.to_string()), token);
        }
        if let Some(code) = code {
            rig.agy.write("code", code);
        }

        assert_eq!(rig.exits(begun).await, failed(why), "{token:?} {code:?}");
        rig.assert_nothing_kept();
    }
}

#[tokio::test]
async fn a_sign_in_past_its_deadline_adds_nothing_also_when_the_file_is_there() {
    let rig = Rig::timed(Timing {
        deadline: Duration::from_millis(600),
        ..Timing::DAEMON
    });
    let (id, _) = rig.begins().await;
    rig.signs_in().await;

    assert_eq!(rig.outcome(id).await, failed(TOO_LATE));
    rig.assert_nothing_kept();
}

#[tokio::test]
async fn a_label_the_machine_has_signs_in_again_in_its_folder() {
    let rig = Rig::new();
    let mut record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    record.at_limit = Some(AtLimit {
        session: SessionId::random(),
        name: "one".into(),
    });
    rig.write(&record);
    let begun = rig.begins().await;
    assert_eq!(rig.env("env")["HOME"], record.directory);
    rig.signs_in().await;

    assert_eq!(rig.exits(begun).await, added());

    let again = rig.only();
    assert_eq!(again.status, AccountStatus::Ready);
    assert_eq!((again.id, &again.directory), (record.id, &record.directory));
    assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
}

#[tokio::test]
async fn a_sign_in_again_that_is_not_ready_changes_nothing() {
    for (code, why) in [
        ("1", ANTIGRAVITY_NOT_SIGNED_IN),
        ("2", AGAIN_UNCHANGED_NOT_CHECKED),
    ] {
        let rig = Rig::new();
        let record = rig.has(Provider::Antigravity, AccountStatus::Ready);
        rig.agy.write("code", code);
        let begun = rig.begins().await;

        assert_eq!(rig.exits(begun).await, failed(why));
        assert_eq!(rig.records(), std::slice::from_ref(&record));
        assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
    }
}

#[tokio::test]
async fn a_sign_in_again_that_is_cancelled_or_late_says_what_became_of_the_login() {
    const NEW: &str = "another-token-only-agy-may-read";
    let cases = [
        (None, None, None),
        (Some(SECRET), None, None),
        (None, Some(NEW), Some(ANTIGRAVITY_AGAIN_NOT_CONFIRMED)),
        (
            Some(SECRET),
            Some(NEW),
            Some(ANTIGRAVITY_AGAIN_NOT_CONFIRMED),
        ),
        (Some(SECRET), Some(""), Some(ANTIGRAVITY_AGAIN_LOGIN_GONE)),
    ];
    for (before, written, why) in cases {
        for late in [false, true] {
            let rig = Rig::timed(Timing {
                deadline: Duration::from_millis(if late { 600 } else { 60_000 }),
                ..Timing::DAEMON
            });
            let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
            let home = Path::new(&record.directory);
            if let Some(token) = before {
                signed_in_at(home, token);
            }
            let (id, _) = rig.begins().await;
            if let Some(token) = written {
                signed_in_at(home, token);
            }
            if !late {
                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            }

            let unchanged = if late {
                ANTIGRAVITY_TOO_LATE
            } else {
                ANTIGRAVITY_NOT_SIGNED_IN
            };
            assert_eq!(
                rig.outcome(id).await,
                failed(why.unwrap_or(unchanged)),
                "{before:?} then {written:?}, late: {late}"
            );
            assert_eq!(rig.records(), std::slice::from_ref(&record));
            assert_eq!(rig.folders(), [PathBuf::from(&record.directory)]);
        }
    }
}

#[tokio::test]
async fn a_sign_in_again_whose_files_cannot_be_looked_at_says_it_was_not_checked() {
    for end in ["cancel", "deadline", "exit"] {
        let rig = Rig::timed(Timing {
            deadline: Duration::from_millis(if end == "deadline" { 600 } else { 60_000 }),
            ..Timing::DAEMON
        });
        let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
        let home = Path::new(&record.directory);
        signed_in_at(home, SECRET);
        rig.agy.write("code", "0");
        let (id, terminal) = rig.begins().await;
        let folder = home.join(".gemini/antigravity-cli");
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, "not a folder").unwrap();
        match end {
            "cancel" => assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended),
            "exit" => rig.desk.types_exit(terminal).await,
            _ => {}
        }

        assert_eq!(
            rig.outcome(id).await,
            failed(ANTIGRAVITY_AGAIN_NOT_CHECKED),
            "{end}"
        );
        assert_eq!(rig.records(), [record]);
    }
}

#[tokio::test]
async fn a_new_login_antigravity_does_not_confirm_is_not_called_unchanged() {
    for code in ["1", "2"] {
        let rig = Rig::new();
        let record = rig.has(Provider::Antigravity, AccountStatus::Ready);
        rig.agy.write("code", code);
        let begun = rig.begins().await;
        rig.signs_in().await;

        assert_eq!(
            rig.exits(begun).await,
            failed(ANTIGRAVITY_AGAIN_NOT_CONFIRMED)
        );
        assert_eq!(rig.records(), [record]);
    }
}

#[tokio::test]
async fn a_sign_in_again_the_person_had_finished_is_too_late_to_cancel() {
    let rig = Rig::new();
    let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    rig.agy.holds_its_answer();
    let (id, terminal) = rig.begins().await;
    rig.signs_in().await;
    rig.desk.types_exit(terminal).await;
    until("the status is asked", || rig.agy.asked() == 1).await;

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
    rig.agy.answers();

    assert_eq!(rig.outcome(id).await, added());
    assert_eq!(
        rig.records(),
        [AccountRecord {
            status: AccountStatus::Ready,
            ..record
        }]
    );
}

#[tokio::test]
async fn a_cancel_while_the_status_of_an_unchanged_login_is_read_changes_nothing() {
    let rig = Rig::new();
    let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    signed_in_at(Path::new(&record.directory), SECRET);
    rig.agy.holds_its_answer();
    let (id, terminal) = rig.begins().await;
    rig.desk.types_exit(terminal).await;
    until("the status is asked", || rig.agy.asked() == 1).await;

    assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
    rig.agy.answers();

    assert_eq!(rig.outcome(id).await, failed(ANTIGRAVITY_NOT_SIGNED_IN));
    assert_eq!(rig.records(), [record]);
}

#[tokio::test]
async fn an_unchanged_login_frees_no_account_a_turn_stopped() {
    for status in [AccountStatus::Failed, AccountStatus::AtLimit] {
        let rig = Rig::new();
        let record = rig.has(Provider::Antigravity, status);
        signed_in_at(Path::new(&record.directory), SECRET);

        let begun = rig.begins().await;
        assert_eq!(
            rig.exits(begun).await,
            failed(ANTIGRAVITY_AGAIN_UNCHANGED),
            "{status:?}"
        );
        assert_eq!(rig.records(), std::slice::from_ref(&record));

        let begun = rig.begins().await;
        signed_in_at(Path::new(&record.directory), "a new login");
        assert_eq!(rig.exits(begun).await, added());
        assert_eq!(rig.only().status, AccountStatus::Ready);
    }
}

#[tokio::test]
async fn a_token_file_whose_mode_is_set_again_frees_a_stopped_account_and_is_too_late_to_cancel() {
    for status in [AccountStatus::Failed, AccountStatus::AtLimit] {
        for cancelled in [false, true] {
            let rig = Rig::new();
            let record = rig.has(Provider::Antigravity, status);
            let home = Path::new(&record.directory);
            signed_in_at(home, SECRET);
            rig.agy.holds_its_answer();
            let (id, terminal) = rig.begins().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let token = home.join(".gemini/antigravity-cli").join(TOKEN);
            let same = std::fs::metadata(&token).unwrap().permissions();
            std::fs::set_permissions(&token, same).unwrap();
            rig.desk.types_exit(terminal).await;
            until("the status is asked", || rig.agy.asked() == 1).await;

            if cancelled {
                assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            }
            rig.agy.answers();

            assert_eq!(rig.outcome(id).await, added(), "{status:?} {cancelled}");
            assert_eq!(rig.only().status, AccountStatus::Ready);
        }
    }
}

#[tokio::test]
async fn a_login_agy_says_works_signs_a_signed_out_account_in_without_a_new_one() {
    let rig = Rig::new();
    let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    signed_in_at(Path::new(&record.directory), SECRET);
    let begun = rig.begins().await;

    assert_eq!(rig.exits(begun).await, added());

    assert_eq!(rig.only().status, AccountStatus::Ready);
}

#[tokio::test]
async fn a_sign_in_again_makes_a_missing_folder_again_for_its_person_alone() {
    let rig = Rig::new();
    let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    let home = Path::new(&record.directory);
    std::fs::remove_dir_all(home).unwrap();

    let begun = rig.begins().await;

    assert_eq!(rig.env("env")["HOME"], record.directory);
    assert!(home.is_dir());
    assert_eq!(mode(home), 0o700);
    rig.signs_in().await;
    assert_eq!(rig.exits(begun).await, added());
    let again = rig.only();
    assert_eq!((again.id, again.status), (record.id, AccountStatus::Ready));
}

#[tokio::test]
async fn remove_keeps_the_folder_and_the_label_comes_back_with_it() {
    for status in [
        AccountStatus::Ready,
        AccountStatus::Failed,
        AccountStatus::AtLimit,
    ] {
        let rig = Rig::new();
        let record = rig.has(Provider::Antigravity, status);
        signed_in_at(Path::new(&record.directory), SECRET);

        assert_eq!(
            rig.sign_ins.remove_account(record.id).await.unwrap(),
            AccountRemoval::Removed
        );

        assert_eq!(
            rig.records(),
            [AccountRecord {
                removed: true,
                ..record.clone()
            }]
        );
        let token = Path::new(&record.directory)
            .join(".gemini/antigravity-cli")
            .join(TOKEN);
        assert_eq!(std::fs::read_to_string(token).unwrap(), SECRET);

        let begun = rig.begins().await;
        assert_eq!(rig.env("env")["HOME"], record.directory);
        assert_eq!(rig.exits(begun).await, added(), "{status:?}");
        assert_eq!(
            rig.records(),
            [AccountRecord {
                status: AccountStatus::Ready,
                ..record
            }]
        );
    }
}

#[tokio::test]
async fn an_account_removed_while_it_signs_in_again_stays_removed() {
    let rig = Rig::new();
    let record = rig.has(Provider::Antigravity, AccountStatus::SignedOut);
    let begun = rig.begins().await;
    rig.signs_in().await;
    rig.sign_ins.remove_account(record.id).await.unwrap();

    assert_eq!(rig.exits(begun).await, failed(NOT_KEPT));
    assert!(rig.only().removed);
}

#[tokio::test]
async fn two_new_sign_ins_with_one_label_keep_one_account() {
    let rig = Rig::new();
    let first = rig.begins().await;
    rig.signs_in().await;
    let second = rig.begins().await;
    rig.signs_in().await;

    assert_eq!(rig.exits(first).await, added());
    assert_ne!(rig.exits(second).await, added());

    let kept = rig.only();
    assert_eq!(kept.id, first.0);
    assert_eq!(rig.folders(), [PathBuf::from(&kept.directory)]);
}

#[tokio::test]
async fn a_label_another_agent_or_another_machine_has_is_a_new_account() {
    let rig = Rig::new();
    let grok = rig.has(Provider::Grok, AccountStatus::Ready);
    let there = AccountRecord {
        owner: MachineId::random(),
        ..rig.has(Provider::Codex, AccountStatus::Ready)
    };
    let there = AccountRecord {
        id: AccountId::random(),
        provider: Provider::Antigravity,
        ..there
    };
    rig.write(&there);
    let begun = rig.begins().await;
    rig.signs_in().await;

    assert_eq!(rig.exits(begun).await, added());

    let records = rig.records();
    assert_eq!(records.len(), 4);
    assert!(records.contains(&grok) && records.contains(&there));
    assert!(records.iter().any(|record| record.id == begun.0));
}

#[tokio::test]
async fn a_terminal_that_does_not_open_leaves_nothing_new() {
    for known in [false, true] {
        let rig = Rig::new();
        let held: Vec<_> = known
            .then(|| rig.has(Provider::Antigravity, AccountStatus::Ready))
            .into_iter()
            .collect();
        rig.desk.refuses.store(true, Ordering::SeqCst);

        let refused = rig.sign_ins.start_antigravity_account("Work").await;

        assert!(matches!(refused, Err(SignInError::Terminal(_))));
        assert_eq!(rig.records(), held);
        let folders: Vec<_> = held
            .iter()
            .map(|record| PathBuf::from(&record.directory))
            .collect();
        assert_eq!(rig.folders(), folders);
    }
}

#[tokio::test]
async fn a_missing_agy_is_installed_with_the_persons_home_and_then_signs_in() {
    let rig = Rig::new();
    rig.agy.is_removed();
    rig.installs("env > \"$here/install-env\"\nmv \"$here/away\" \"$here/agy\"");

    let begun = rig.begins().await;

    let installer = rig.env("install-env");
    assert_eq!(installer["HOME"], std::env::var("HOME").unwrap());
    assert_eq!(installer["SSH_CONNECTION"], "the daemon's own");
    assert_ne!(rig.env("env")["HOME"], installer["HOME"]);
    rig.signs_in().await;
    assert_eq!(rig.exits(begun).await, added());
}

#[tokio::test]
async fn a_failed_install_adds_nothing_and_changes_nothing() {
    for known in [false, true] {
        let rig = Rig::new();
        rig.agy.is_removed();
        rig.installs("exit 1");
        let held: Vec<_> = known
            .then(|| rig.has(Provider::Antigravity, AccountStatus::Ready))
            .into_iter()
            .collect();

        let begun = rig.sign_ins.start_antigravity_account("Work").await;
        let (id, terminal) = begun.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(1), rig.agy.is_up()).await;
        if rig.sign_ins.outcome(id) == Some(Outcome::Pending) {
            rig.desk.ends(terminal);
        }

        let why = if known {
            NOT_INSTALLED_AGAIN
        } else {
            NOT_INSTALLED
        };
        assert_eq!(rig.outcome(id).await, failed(why));
        assert_eq!(rig.records(), held);
        assert_eq!(rig.folders().len(), held.len());
    }
}

#[test]
fn the_stand_in_looks_for_a_sign_in_only_in_the_homes_of_its_own_rig() {
    let rig = Rig::new();
    let person = tempfile::tempdir().unwrap();
    let added = rig.accounts().join("added");
    for home in [person.path(), &added] {
        signed_in_at(home, SECRET);
    }

    let finds = |home: &Path| {
        let mut status = std::process::Command::new(&rig.agy.command()[0]);
        status.args(["login", "--status"]).env("HOME", home);
        status.output().unwrap().status.success()
    };

    assert!(finds(&added));
    assert!(!finds(person.path()));
}

#[tokio::test]
async fn the_machines_own_sign_in_writes_no_record_and_keeps_its_environment() {
    let rig = Rig::new();
    let own = rig.sign_ins.start_antigravity().await.unwrap();
    rig.agy.is_up().await;

    assert_eq!(rig.env("env")["HOME"], std::env::var("HOME").unwrap());
    assert_eq!(rig.sign_ins.cancel(own.0).await, Cancelled::Ended);
    rig.outcome(own.0).await;
    rig.assert_nothing_kept();
}
