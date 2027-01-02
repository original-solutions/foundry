use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{
    AccountRecord, AccountStatus, AtLimit, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::{AccountId, MachineId, SessionId};
use foundry_proto::settings::SharedSettings;

use super::*;
use crate::store::Store;

const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000002";

fn identity(email: &str) -> IdentityKey {
    IdentityKey::new(ORG, email)
}

fn signed_in(email: &str) -> String {
    format!(
        r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","orgName":"Org","subscriptionType":"max","planTier":"default_claude_max_5x"}}"#
    )
}

struct Rig {
    root: tempfile::TempDir,
    me: MachineId,
    store: Arc<std::sync::Mutex<Store>>,
    login: Arc<Login>,
}

impl Rig {
    fn new(gateway: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(root.path().join("foundry.db")).unwrap();
        let mut held: SharedSettings = store.settings().unwrap();
        held.seq += 1;
        store.apply_settings(held).unwrap();
        let store = Arc::new(std::sync::Mutex::new(store));
        let script = root.path().join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
                 here=$(dirname \"$0\")\n\
                 [ \"$*\" = 'auth status --json' ] || exit 7\n\
                 case \"$CLAUDE_CONFIG_DIR\" in\n\
                   \"$here\"/*) at=\"$CLAUDE_CONFIG_DIR\" name=\"$at\" ;;\n\
                   *) at=\"$here/default\" name=default ;;\n\
                 esac\n\
                 echo \"start $name\" >> \"$here/asked\"\n\
                 sleep 0.1\n\
                 echo \"end $name\" >> \"$here/asked\"\n\
                 if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
                 printf '%s' '{\"loggedIn\": false}'\n\
                 exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut login = Login::new(
            vec![script.to_string_lossy().into_owned()],
            gateway.map(str::to_owned),
        );
        login.every = Duration::from_millis(50);
        let default = root.path().join("default");
        std::fs::create_dir_all(&default).unwrap();
        login.hold(me, store.clone(), Some(default));
        Self {
            root,
            me,
            store,
            login: Arc::new(login),
        }
    }

    fn default_location(&self) -> PathBuf {
        self.root.path().join("default")
    }

    fn answer(&self, at: &Path, text: Option<&str>) {
        let file = at.join("status.json");
        match text {
            Some(text) => std::fs::write(file, text).unwrap(),
            None => {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    fn asked(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("asked"))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn account(&self, email: &str, status: AccountStatus) -> AccountRecord {
        let id = AccountId::random();
        let directory = self.root.path().join("accounts").join(id.to_string());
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
            status,
            at_limit: None,
            removed: false,
        }
    }

    fn write(&self, record: &AccountRecord) {
        self.store
            .lock()
            .unwrap()
            .write_own_factory(self.me, FactoryBody::Account(record.clone()))
            .unwrap();
    }

    fn records(&self) -> Vec<AccountRecord> {
        self.store.lock().unwrap().accounts().unwrap()
    }

    fn record(&self, id: AccountId) -> AccountRecord {
        self.records()
            .into_iter()
            .find(|record| record.id == id)
            .unwrap()
    }

    fn version(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .highest_factory_version(self.me)
            .unwrap()
            .unwrap_or(0)
    }

    fn removed_set(&self, emails: &[&str]) {
        let mut store = self.store.lock().unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .removed = emails.iter().map(|email| identity(email)).collect();
        store.apply_settings(held).unwrap();
    }

    fn other_setting_changed(&self) {
        let mut store = self.store.lock().unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .disabled
            .insert(identity("unrelated@example.com"));
        store.apply_settings(held).unwrap();
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "waited for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn an_unreadable_check_keeps_the_previous_status_and_writes_nothing() {
    let rig = Rig::new(Some("http://gateway"));
    for (status, answer) in [
        (AccountStatus::Ready, "not json"),
        (AccountStatus::SignedOut, "{}"),
        (
            AccountStatus::Ready,
            r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
        ),
    ] {
        let record = rig.account("a@example.com", status);
        rig.answer(Path::new(&record.directory), Some(answer));
        rig.write(&record);
        let before = rig.version();

        rig.login.round().await;

        assert_eq!(rig.record(record.id).status, status, "{answer}");
        assert_eq!(rig.version(), before, "{answer}");
        let mut gone = record;
        gone.removed = true;
        rig.write(&gone);
    }
}

#[tokio::test]
async fn not_logged_in_sets_signed_out_with_a_new_version() {
    let rig = Rig::new(Some("http://gateway"));
    let record = rig.account("a@example.com", AccountStatus::Ready);
    rig.write(&record);
    let before = rig.version();

    rig.login.round().await;

    assert_eq!(rig.record(record.id).status, AccountStatus::SignedOut);
    assert!(rig.version() > before);
    let again = rig.version();
    rig.login.round().await;
    assert_eq!(rig.version(), again);
}

#[tokio::test]
async fn a_directory_signed_in_again_as_its_identity_is_ready_and_as_another_is_signed_out() {
    let rig = Rig::new(Some("http://gateway"));
    let back = rig.account("a@example.com", AccountStatus::SignedOut);
    rig.answer(
        Path::new(&back.directory),
        Some(&signed_in("a@example.com")),
    );
    rig.write(&back);
    let other = rig.account("b@example.com", AccountStatus::Ready);
    rig.answer(
        Path::new(&other.directory),
        Some(&signed_in("c@example.com")),
    );
    rig.write(&other);

    rig.login.round().await;

    assert_eq!(rig.record(back.id).status, AccountStatus::Ready);
    assert_eq!(rig.record(other.id).status, AccountStatus::SignedOut);
}

fn logged_out_listed(rig: &Rig) -> bool {
    let settings = rig.store.lock().unwrap().settings().unwrap();
    let fleet = crate::raise::Fleet {
        me: rig.me,
        accounts: rig.records(),
        records: Vec::new(),
        settings,
        online: BTreeSet::from([rig.me]),
    };
    !crate::raise::Source::items(&*rig.login, &fleet).is_empty()
}

#[tokio::test]
async fn an_account_removed_and_signed_in_again_hides_the_logged_out_item_before_a_check() {
    for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", status);
        rig.write(&record);
        rig.login.round().await;
        assert!(logged_out_listed(&rig), "{status:?}");

        rig.write(&AccountRecord {
            removed: true,
            ..record.clone()
        });
        rig.login.removals().await;
        rig.write(&record);

        assert!(!logged_out_listed(&rig), "{status:?}");
    }
}

#[tokio::test]
async fn a_default_login_record_hides_the_item_only_away_from_the_default_location() {
    let rig = Rig::new(None);
    let away = AccountRecord {
        default_login: true,
        ..rig.account("a@example.com", AccountStatus::Ready)
    };
    let answer = signed_in("a@example.com");
    rig.answer(Path::new(&away.directory), Some(&answer));
    rig.write(&away);
    rig.login.round().await;
    assert!(!logged_out_listed(&rig));

    rig.write(&AccountRecord {
        directory: rig.default_location().display().to_string(),
        ..away
    });

    assert!(logged_out_listed(&rig));
}

#[tokio::test]
async fn only_a_default_login_at_the_default_location_leaves_the_machine_with_no_account() {
    let rig = Rig::new(None);
    for (at_location, expected) in [(true, true), (false, false)] {
        for status in [
            AccountStatus::Ready,
            AccountStatus::SignedOut,
            AccountStatus::AtLimit,
        ] {
            let mut record = AccountRecord {
                default_login: true,
                ..rig.account("a@example.com", status)
            };
            if at_location {
                record.directory = rig.default_location().display().to_string();
            }
            let settings = rig.store.lock().unwrap().settings().unwrap();
            let only = rig.login.has_only_default(&[record], &settings, rig.me);
            assert_eq!(only, expected, "{at_location} {status:?}");
        }
    }
}

#[tokio::test]
async fn a_resume_at_the_default_location_names_the_command_that_signs_it_in() {
    let rig = Rig::new(None);
    let on = SessionAccount {
        identity: identity("a@example.com"),
        directory: rig.default_location().display().to_string(),
        past_gateway: false,
    };
    let another = signed_in("b@example.com");
    for (answer, expected) in [
        (None, "account_signed_out"),
        (Some(another.as_str()), "account_changed"),
    ] {
        rig.answer(&rig.default_location(), answer);

        let error = rig.login.resume(&on).await.unwrap_err();

        let SessionError::Account { reason, said } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, expected);
        assert_eq!(
            said,
            "a@example.com is not signed in as Claude Code's default login on this machine, which this session runs on. Run `claude auth login` there as the user foundryd runs as, or start a new session."
        );
    }
}

#[tokio::test]
async fn an_account_at_its_limit_hides_the_logged_out_item_only_while_its_own_login_works() {
    let rig = Rig::new(None);
    let record = rig.account("a@example.com", AccountStatus::AtLimit);
    rig.write(&record);
    let (works, another) = (signed_in("a@example.com"), signed_in("b@example.com"));
    for (answer, expected) in [
        (Some(works.as_str()), false),
        (None, true),
        (Some("not json"), true),
        (Some(works.as_str()), false),
        (Some("not json"), false),
        (Some(another.as_str()), true),
    ] {
        rig.answer(Path::new(&record.directory), answer);

        rig.login.round().await;

        assert_eq!(logged_out_listed(&rig), expected, "{answer:?}");
        assert_eq!(rig.record(record.id).status, AccountStatus::AtLimit);
    }
}

#[tokio::test]
async fn a_check_never_clears_at_limit() {
    let rig = Rig::new(Some("http://gateway"));
    let at_limit = Some(AtLimit {
        session: SessionId::random(),
        name: "work".into(),
    });
    for answer in [Some(signed_in("a@example.com")), None] {
        let mut record = rig.account("a@example.com", AccountStatus::AtLimit);
        record.at_limit.clone_from(&at_limit);
        rig.answer(Path::new(&record.directory), answer.as_deref());
        rig.write(&record);
        let before = rig.version();

        rig.login.round().await;

        let held = rig.record(record.id);
        assert_eq!(held.status, AccountStatus::AtLimit, "{answer:?}");
        assert_eq!(held.at_limit, at_limit, "{answer:?}");
        assert_eq!(rig.version(), before, "{answer:?}");
        let mut gone = record;
        gone.removed = true;
        rig.write(&gone);
    }
}

#[tokio::test]
async fn each_live_directory_of_this_machine_is_checked_in_turn_under_its_own_folder() {
    let rig = Rig::new(Some("http://gateway"));
    let first = rig.account("a@example.com", AccountStatus::Ready);
    let second = rig.account("b@example.com", AccountStatus::Ready);
    let mut gone = rig.account("c@example.com", AccountStatus::Ready);
    gone.removed = true;
    for record in [&first, &second, &gone] {
        rig.write(record);
    }

    rig.login.round().await;

    let asked = rig.asked();
    assert_eq!(asked.len(), 4, "{asked:?}");
    for pair in asked.chunks(2) {
        let at = pair[0].strip_prefix("start ").unwrap();
        assert_eq!(pair[1], format!("end {at}"), "{asked:?}");
    }
    let checked: BTreeSet<&str> = asked
        .iter()
        .filter_map(|line| line.strip_prefix("start "))
        .collect();
    assert_eq!(
        checked,
        BTreeSet::from([first.directory.as_str(), second.directory.as_str()])
    );
}

#[tokio::test]
async fn with_a_gateway_the_default_location_is_neither_checked_nor_published() {
    let rig = Rig::new(Some("http://gateway"));
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

    rig.login.round().await;

    assert!(rig.asked().is_empty());
    assert!(rig.records().is_empty());
    assert_eq!(rig.login.logged_out(), None);
}

#[tokio::test]
async fn with_no_gateway_the_default_sign_in_is_published_once_as_the_default_login() {
    let rig = Rig::new(None);
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

    let task = tokio::spawn(rig.login.clone().run());
    until("the default login", || !rig.records().is_empty()).await;
    until("a second round", || rig.asked().len() >= 4).await;
    task.abort();

    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert!(record.default_login);
    assert!(!record.removed);
    assert_eq!(record.owner, rig.me);
    assert_eq!(record.provider, Provider::Claude);
    assert_eq!(record.identity, identity("a@example.com"));
    assert_eq!(record.email, "a@example.com");
    assert_eq!(record.plan.subscription.as_deref(), Some("max"));
    assert_eq!(record.status, AccountStatus::Ready);
    assert_eq!(
        record.directory,
        rig.default_location().display().to_string()
    );
    assert!(
        rig.asked().iter().all(|line| line.ends_with(" default")),
        "the default login is checked once a round, in the daemon's own environment"
    );
}

#[tokio::test]
async fn the_default_login_signing_out_marks_its_record_and_raises_the_item_while_a_directory_does_not()
 {
    let rig = Rig::new(None);
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
    rig.login.round().await;
    let default = rig.records().pop().unwrap();
    let account = rig.account("b@example.com", AccountStatus::Ready);
    rig.write(&account);

    rig.login.round().await;

    assert_eq!(rig.login.logged_out(), None);
    assert_eq!(rig.record(account.id).status, AccountStatus::SignedOut);
    assert_eq!(rig.record(default.id).status, AccountStatus::Ready);

    rig.answer(&rig.default_location(), None);
    rig.login.round().await;

    assert_eq!(rig.login.logged_out(), Some(LoggedOut::NotLoggedIn));
    assert_eq!(rig.record(default.id).status, AccountStatus::SignedOut);
    assert_eq!(rig.records().len(), 2);

    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
    rig.login.round().await;

    assert_eq!(rig.login.logged_out(), None);
    assert_eq!(rig.record(default.id).status, AccountStatus::Ready);
    assert_eq!(rig.records().len(), 2);
}

#[tokio::test]
async fn a_default_location_signed_in_as_another_identity_publishes_it_in_place_of_the_old() {
    let rig = Rig::new(None);
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
    rig.login.round().await;
    let old = rig.records().pop().unwrap();
    rig.answer(&rig.default_location(), None);
    rig.login.round().await;
    let before = rig.version();

    rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
    rig.login.round().await;

    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    let new = &records[0];
    assert_eq!(new.id, old.id);
    assert_eq!(new.identity, identity("b@example.com"));
    assert_eq!(new.email, "b@example.com");
    assert!(new.default_login);
    assert_eq!(new.status, AccountStatus::Ready);
    assert!(rig.version() > before);
}

#[tokio::test]
async fn a_default_sign_in_already_held_here_or_in_the_removed_set_is_not_published() {
    let rig = Rig::new(None);
    let held = rig.account("a@example.com", AccountStatus::Ready);
    rig.answer(
        Path::new(&held.directory),
        Some(&signed_in("a@example.com")),
    );
    rig.write(&held);
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));

    rig.login.round().await;

    assert_eq!(rig.records().len(), 1);

    rig.removed_set(&["b@example.com"]);
    rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
    rig.login.round().await;

    assert!(
        rig.records()
            .iter()
            .all(|record| record.identity != identity("b@example.com"))
    );
}

#[tokio::test]
async fn the_removed_set_marks_this_machines_records_and_keeps_every_directory() {
    let rig = Rig::new(None);
    rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
    rig.login.round().await;
    let default = rig.records().pop().unwrap();
    let mut moved = rig.account("a@example.com", AccountStatus::SignedOut);
    moved.default_login = false;
    let kept = rig.account("b@example.com", AccountStatus::Ready);
    rig.answer(
        Path::new(&kept.directory),
        Some(&signed_in("b@example.com")),
    );
    rig.write(&moved);
    rig.write(&kept);
    rig.login.removals().await;
    let before = rig.version();

    rig.removed_set(&["a@example.com"]);
    rig.login.removals().await;

    assert!(rig.record(default.id).removed);
    assert!(rig.record(moved.id).removed);
    assert!(!rig.record(kept.id).removed);
    assert!(rig.version() > before);
    assert!(rig.default_location().join("status.json").is_file());
    assert!(Path::new(&moved.directory).is_dir());
    assert_eq!(rig.record(default.id).directory, default.directory);

    let marked = rig.version();
    rig.login.round().await;
    rig.login.removals().await;
    assert_eq!(rig.version(), marked);
    assert_eq!(
        rig.records()
            .iter()
            .filter(|record| record.default_login)
            .count(),
        1
    );
}

mod key_accounts {
    use foundry_proto::factory::AccountKind;

    use super::*;
    use crate::sessions::claude::{KEY_RIVALS, KEY_VAR, without};

    fn codex(rig: &Rig, id: &str) -> AccountRecord {
        let record = AccountRecord {
            kind: AccountKind::ApiKey,
            provider: Provider::Codex,
            identity: IdentityKey::new("key", id),
            ..rig.account("Codex key", AccountStatus::Ready)
        };
        rig.write(&record);
        record
    }

    fn claude(rig: &Rig, id: &str) -> AccountRecord {
        let record = AccountRecord {
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", id),
            ..rig.account("Claude key", AccountStatus::Failed)
        };
        rig.write(&record);
        record
    }

    fn remove(rig: &Rig, provider: Provider, identity: &IdentityKey) {
        let mut store = rig.store.lock().unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.accounts
            .providers
            .entry(provider)
            .or_default()
            .removed
            .insert(identity.clone());
        store.apply_settings(held).unwrap();
    }

    #[tokio::test]
    async fn the_removed_set_of_each_provider_marks_only_that_providers_rows() {
        let rig = Rig::new(Some("http://gateway"));
        let (ours, theirs) = (claude(&rig, "one"), codex(&rig, "one"));

        remove(&rig, Provider::Codex, &theirs.identity);
        rig.login.removals().await;

        assert!(rig.record(theirs.id).removed);
        assert!(!rig.record(ours.id).removed);

        remove(&rig, Provider::Claude, &ours.identity);
        rig.login.removals().await;

        assert!(rig.record(ours.id).removed);
    }

    #[test]
    fn an_identity_is_barred_by_its_own_providers_settings() {
        let rig = Rig::new(None);
        let record = codex(&rig, "one");
        remove(&rig, Provider::Codex, &record.identity);
        let settings = rig.store.lock().unwrap().settings().unwrap();

        assert!(matches!(
            barred(&settings, Provider::Codex, &record.identity),
            Some(Refusal::Removed)
        ));
        assert!(barred(&settings, Provider::Claude, &record.identity).is_none());
    }

    #[tokio::test]
    async fn an_endpoint_is_barred_when_disabled_and_marked_when_removed_as_a_key_is() {
        let rig = Rig::new(Some("http://gateway"));
        let key = codex(&rig, "one");
        let endpoint = AccountRecord {
            kind: AccountKind::Endpoint,
            ..codex(&rig, "two")
        };
        rig.write(&endpoint);
        for record in [&key, &endpoint] {
            let mut store = rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Codex)
                .or_default()
                .disabled
                .insert(record.identity.clone());
            store.apply_settings(held).unwrap();
        }
        rig.login.removals().await;
        let settings = rig.store.lock().unwrap().settings().unwrap();
        for record in [&key, &endpoint] {
            assert!(matches!(
                barred(&settings, Provider::Codex, &record.identity),
                Some(Refusal::Disabled)
            ));
            assert!(!rig.record(record.id).removed);
        }

        remove(&rig, Provider::Codex, &endpoint.identity);
        rig.login.removals().await;

        let settings = rig.store.lock().unwrap().settings().unwrap();
        assert!(matches!(
            barred(&settings, Provider::Codex, &endpoint.identity),
            Some(Refusal::Removed)
        ));
        assert!(rig.record(endpoint.id).removed);
        assert!(!rig.record(key.id).removed);
    }

    #[test]
    fn a_key_sessions_command_sees_its_key_and_no_rival_the_daemon_holds() {
        let show = "echo \"[$ANTHROPIC_API_KEY][${ANTHROPIC_AUTH_TOKEN-unset}]\
                        [${ANTHROPIC_BASE_URL-unset}]\"";
        let ran = |names: &[&str]| {
            let argv = without(names, ["sh", "-c", show].map(str::to_owned).to_vec());
            let out = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .env("ANTHROPIC_AUTH_TOKEN", "daemon-token")
                .env("ANTHROPIC_BASE_URL", "http://daemon")
                .env(KEY_VAR, "account-key")
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        assert_eq!(ran(&KEY_RIVALS), "[account-key][unset][unset]");
        assert_eq!(ran(&[]), "[account-key][daemon-token][http://daemon]");
    }

    #[test]
    fn a_command_that_drops_nothing_is_unchanged() {
        let argv = vec!["claude".to_owned(), "--model".to_owned()];
        assert_eq!(without(&[], argv.clone()), argv);
    }
}

#[tokio::test]
async fn the_removed_set_held_at_start_is_applied_by_a_machine_that_was_offline() {
    let rig = Rig::new(Some("http://gateway"));
    let record = rig.account("a@example.com", AccountStatus::Ready);
    rig.write(&record);
    rig.removed_set(&["a@example.com"]);

    let task = tokio::spawn(rig.login.clone().run());
    until("the record marked", || rig.record(record.id).removed).await;
    task.abort();
}

#[tokio::test]
async fn a_running_check_marks_records_when_the_removed_set_changes() {
    let rig = Rig::new(Some("http://gateway"));
    let record = rig.account("a@example.com", AccountStatus::Ready);
    rig.write(&record);
    let login = Login::new(rig.login.claude.clone(), Some("http://gateway".into()));
    login.hold(rig.me, rig.store.clone(), Some(rig.default_location()));
    let login = Arc::new(login);

    let task = tokio::spawn(login.run());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!rig.record(record.id).removed);
    rig.removed_set(&["a@example.com"]);
    until("the record marked", || rig.record(record.id).removed).await;
    task.abort();
}

mod review_round_one {
    use foundry_proto::factory::FactoryRecord;

    use super::*;

    fn fresh(rig: &Rig) -> Login {
        let login = Login::new(rig.login.claude.clone(), Some("http://gateway".into()));
        login.hold(rig.me, rig.store.clone(), Some(rig.default_location()));
        login
    }

    fn live_defaults(rig: &Rig) -> Vec<AccountRecord> {
        rig.records()
            .into_iter()
            .filter(|record| record.default_login && !record.removed)
            .collect()
    }

    #[tokio::test]
    async fn a_default_login_record_whose_folder_is_not_the_default_location_is_checked_in_its_own_folder()
     {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
        let mut moved = rig.account("a@example.com", AccountStatus::SignedOut);
        moved.default_login = true;
        rig.answer(
            Path::new(&moved.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&moved);

        rig.login.round().await;

        assert_eq!(rig.record(moved.id).status, AccountStatus::Ready);
        assert!(
            rig.asked().contains(&format!("start {}", moved.directory)),
            "{:?}",
            rig.asked()
        );
    }

    #[tokio::test]
    async fn a_live_record_the_removed_set_names_is_marked_by_a_running_check_as_by_one_just_started()
     {
        let rig = Rig::new(Some("http://gateway"));
        rig.removed_set(&["a@example.com"]);
        rig.login.removals().await;
        let running = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&running);

        rig.other_setting_changed();
        rig.login.removals().await;

        assert!(rig.record(running.id).removed);

        let restarted = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&restarted);
        fresh(&rig).removals().await;

        assert!(rig.record(restarted.id).removed);
    }

    #[tokio::test]
    async fn a_removal_that_lands_with_a_re_add_in_one_settings_change_still_marks_the_record() {
        let rig = Rig::new(Some("http://gateway"));
        rig.removed_set(&["a@example.com"]);
        rig.login.removals().await;
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&record);
        rig.removed_set(&[]);
        rig.removed_set(&["a@example.com"]);

        rig.login.removals().await;

        assert!(rig.record(record.id).removed);
    }

    #[tokio::test]
    async fn another_machines_records_are_neither_checked_nor_marked() {
        let rig = Rig::new(Some("http://gateway"));
        let other = MachineId::random();
        let theirs = AccountRecord {
            owner: other,
            ..rig.account("a@example.com", AccountStatus::Ready)
        };
        rig.store
            .lock()
            .unwrap()
            .apply_factory(
                &FactoryRecord {
                    owner: other,
                    version: 1,
                    body: FactoryBody::Account(theirs.clone()),
                },
                other,
            )
            .unwrap();
        rig.removed_set(&["a@example.com"]);

        rig.login.round().await;
        rig.login.removals().await;
        fresh(&rig).removals().await;

        assert!(rig.asked().is_empty(), "{:?}", rig.asked());
        assert_eq!(rig.record(theirs.id), theirs);
        assert_eq!(
            rig.store
                .lock()
                .unwrap()
                .highest_factory_version(other)
                .unwrap(),
            Some(1)
        );
    }

    #[tokio::test]
    async fn the_default_location_signed_in_as_one_identity_after_another_keeps_one_default_login()
    {
        let rig = Rig::new(None);
        for email in ["a@example.com", "b@example.com", "c@example.com"] {
            rig.answer(&rig.default_location(), Some(&signed_in(email)));
            rig.login.round().await;
            rig.login.round().await;

            let defaults = live_defaults(&rig);
            assert_eq!(defaults.len(), 1, "{defaults:?}");
            assert_eq!(defaults[0].identity, identity(email));
            assert_eq!(defaults[0].email, email);
            assert_eq!(defaults[0].status, AccountStatus::Ready);
            assert_eq!(
                defaults[0].directory,
                rig.default_location().display().to_string()
            );
        }
        assert_eq!(rig.records().len(), 1, "{:?}", rig.records());
    }

    #[tokio::test]
    async fn the_default_location_signed_in_as_an_identity_held_elsewhere_signs_its_record_out_and_adds_none()
     {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("a@example.com")));
        rig.login.round().await;
        let default = live_defaults(&rig).pop().unwrap();
        let held = rig.account("b@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&held.directory),
            Some(&signed_in("b@example.com")),
        );
        rig.write(&held);

        rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
        rig.login.round().await;

        assert_eq!(rig.records().len(), 2, "{:?}", rig.records());
        let after = rig.record(default.id);
        assert_eq!(after.identity, identity("a@example.com"));
        assert_eq!(after.status, AccountStatus::SignedOut);
    }

    #[tokio::test]
    async fn a_record_going_at_limit_while_its_check_runs_stays_at_limit() {
        let rig = Rig::new(Some("http://gateway"));
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&record.directory),
            Some(&signed_in("b@example.com")),
        );
        rig.write(&record);
        let at_limit = AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(AtLimit {
                session: SessionId::random(),
                name: "work".into(),
            }),
            ..record.clone()
        };

        let round = rig.login.round();
        let hit = async {
            until("the check to start", || !rig.asked().is_empty()).await;
            rig.write(&at_limit);
            rig.version()
        };
        let ((), written) = tokio::join!(round, hit);

        assert_eq!(rig.record(record.id), at_limit);
        assert_eq!(rig.version(), written);
    }
}

mod codex_factory_work {
    use foundry_proto::factory::AccountKind;

    use super::*;
    use crate::accounts::{key_name, url_name};
    use crate::secrets::MemorySecrets;

    struct Keys {
        rig: Rig,
        secrets: Arc<MemorySecrets>,
    }

    impl Keys {
        fn new() -> Self {
            let rig = Rig::new(None);
            let secrets = Arc::new(MemorySecrets::default());
            rig.login.set_secrets(secrets.clone());
            let script = rig.root.path().join("codex");
            std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            rig.login
                .set_codex(vec![script.to_string_lossy().into_owned()]);
            Self { rig, secrets }
        }

        fn plan(&self, label: &str, status: AccountStatus) -> AccountRecord {
            let record = AccountRecord {
                provider: Provider::Codex,
                identity: IdentityKey::new("chatgpt", label),
                ..self.rig.account(label, status)
            };
            self.rig.write(&record);
            record
        }

        fn account(&self, kind: AccountKind, label: &str, status: AccountStatus) -> AccountRecord {
            let record = AccountRecord {
                provider: Provider::Codex,
                kind,
                identity: IdentityKey::new("key", label),
                ..self.rig.account(label, status)
            };
            self.secrets
                .set(&key_name(record.id), &format!("sk-{label}"))
                .unwrap();
            self.secrets
                .set(&url_name(record.id), "https://models.test/v1")
                .unwrap();
            self.rig.write(&record);
            record
        }

        fn ordered(&self, first: &[&AccountRecord]) {
            let mut store = self.rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Codex)
                .or_default()
                .order = first.iter().map(|record| record.identity.clone()).collect();
            store.apply_settings(held).unwrap();
        }

        async fn named(&self, account: &IdentityKey) -> Result<String, String> {
            match self.rig.login.choose_codex(Some(account), false).await {
                Ok(bound) => Ok(bound.account.directory),
                Err(SessionError::Account { reason, .. }) => Err(reason.to_owned()),
                Err(other) => panic!("not an account refusal: {other}"),
            }
        }

        async fn chosen(
            &self,
            try_again: bool,
        ) -> Result<(String, Option<Paid>), (&'static str, String)> {
            match self.rig.login.choose_codex(None, try_again).await {
                Ok(bound) => Ok((
                    bound.account.directory,
                    bound.key.map(|key| (key.value, key.base_url)),
                )),
                Err(SessionError::Account { reason, said }) => Err((reason, said)),
                Err(other) => panic!("not an account refusal: {other}"),
            }
        }
    }

    type Paid = (String, Option<String>);

    const NONE: &str = "No Codex account is on this machine.";

    #[tokio::test]
    async fn the_first_account_in_the_order_pays_whatever_its_kind() {
        for (kind, base_url) in [
            (AccountKind::ApiKey, None),
            (
                AccountKind::Endpoint,
                Some("https://models.test/v1".to_owned()),
            ),
        ] {
            let keys = Keys::new();
            let plan = keys.plan("plan", AccountStatus::Ready);
            let ours = keys.account(kind, "ours", AccountStatus::Ready);
            keys.ordered(&[&plan, &ours]);
            assert_eq!(keys.chosen(false).await, Ok((plan.directory.clone(), None)));
            keys.ordered(&[&ours, &plan]);
            assert_eq!(
                keys.chosen(false).await,
                Ok((ours.directory, Some(("sk-ours".to_owned(), base_url))))
            );
        }
    }

    #[tokio::test]
    async fn a_start_that_names_an_account_takes_that_key_or_that_plan() {
        let keys = Keys::new();
        let plan = keys.plan("plan", AccountStatus::Ready);
        let first = keys.account(AccountKind::ApiKey, "first", AccountStatus::Ready);
        let next = keys.account(AccountKind::ApiKey, "next", AccountStatus::Ready);
        keys.ordered(&[&first, &next]);

        for named in [&next, &plan] {
            assert_eq!(
                keys.named(&named.identity).await,
                Ok(named.directory.clone())
            );
        }
    }

    #[tokio::test]
    async fn a_machine_with_no_codex_account_is_refused_with_the_sentence_and_a_plan_is_one() {
        let keys = Keys::new();
        assert_eq!(
            keys.chosen(false).await,
            Err(("no_account", NONE.to_owned()))
        );
        let plan = keys.plan("plan", AccountStatus::Ready);
        assert_eq!(keys.chosen(false).await, Ok((plan.directory, None)));
    }

    #[tokio::test]
    async fn a_failed_plan_is_refused_and_the_key_after_it_is_not_tried() {
        let keys = Keys::new();
        let plan = keys.plan("plan", AccountStatus::Failed);
        let ours = keys.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);
        keys.ordered(&[&plan, &ours]);

        let (reason, said) = keys.chosen(false).await.unwrap_err();

        assert_eq!(reason, "account_turn_failed");
        assert!(said.starts_with("plan "), "{said}");
        assert_eq!(keys.rig.record(plan.id).status, AccountStatus::Failed);
        assert_eq!(keys.chosen(true).await, Ok((plan.directory, None)));
    }

    #[tokio::test]
    async fn a_first_key_that_is_not_ready_is_refused_and_the_next_is_not_tried() {
        for (status, refused) in [
            (AccountStatus::Failed, "account_turn_failed"),
            (AccountStatus::AtLimit, "account_at_limit"),
        ] {
            let keys = Keys::new();
            let first = keys.account(AccountKind::ApiKey, "first", status);
            let next = keys.account(AccountKind::ApiKey, "next", AccountStatus::Ready);
            keys.ordered(&[&first, &next]);
            let (reason, said) = keys.chosen(false).await.unwrap_err();
            assert_eq!(reason, refused);
            assert!(said.starts_with("first "), "{said}");
            assert!(!said.contains("sk-"), "{said}");
            assert_eq!(keys.chosen(true).await.unwrap().1.unwrap().0, "sk-first");
        }
    }
}

mod codex_checks {
    use foundry_proto::factory::AccountKind;

    use super::*;

    mod grok {
        use super::*;

        fn grok(codex: &Codex) -> AccountRecord {
            let record = AccountRecord {
                provider: Provider::Grok,
                identity: IdentityKey::new("grok", "work"),
                ..codex.rig.account("work", AccountStatus::Ready)
            };
            codex.exits(&record, 1);
            std::fs::write(Path::new(&record.directory).join("auth.json"), "{ }").unwrap();
            codex.rig.write(&record);
            record
        }

        fn claude(codex: &Codex) -> AccountRecord {
            let record = codex.rig.account("a@example.com", AccountStatus::Ready);
            codex.rig.answer(
                Path::new(&record.directory),
                Some(&signed_in("a@example.com")),
            );
            codex.rig.write(&record);
            record
        }

        async fn picked(codex: &Codex, pick: Option<&IdentityKey>) -> [Option<String>; 2] {
            let login = &codex.rig.login;
            let claude = login.choose(pick, false).await;
            let bound = login.choose_codex(pick, false).await;
            [
                claude.map(|bound| bound.map(|bound| bound.account.directory)),
                bound.map(|bound| Some(bound.account.directory)),
            ]
            .map(|chosen| match chosen {
                Ok(directory) => directory,
                Err(error) => Some(reason(error).to_owned()),
            })
        }

        #[test]
        fn grok_is_not_one_of_the_providers_the_factory_chooses_from() {
            assert!(!crate::accounts::PROVIDERS.contains(&Provider::Grok));
        }

        #[tokio::test]
        async fn a_ready_grok_account_is_asked_nothing_and_never_written_by_a_round() {
            let codex = Codex::new();
            let grok = grok(&codex);
            let claude = claude(&codex);
            let work = codex.account("Work", AccountStatus::SignedOut, 0);

            codex.rig.login.round().await;

            assert_eq!(codex.rig.record(grok.id), grok);
            assert_eq!(codex.status(&claude), AccountStatus::Ready);
            assert_eq!(codex.status(&work), AccountStatus::Ready);
            assert_eq!(codex.asked(), [format!("login status {}", work.directory)]);
            let asked = codex.rig.asked();
            assert!(
                asked.iter().any(|line| line.contains(&claude.directory)),
                "{asked:?}"
            );
            assert!(
                !asked.iter().any(|line| line.contains(&grok.directory)),
                "{asked:?}"
            );
        }

        #[tokio::test]
        async fn a_ready_grok_account_changes_no_choice_for_claude_or_codex() {
            let codex = Codex::new();
            grok(&codex);
            let claude = claude(&codex);
            let work = codex.account("Work", AccountStatus::Ready, 0);

            assert_eq!(
                picked(&codex, None).await,
                [Some(claude.directory), Some(work.directory)]
            );
        }

        #[tokio::test]
        async fn a_machine_with_only_a_grok_account_has_none_for_claude_or_codex() {
            let codex = Codex::new();
            let grok = grok(&codex);
            let none = |provider| Some(Refusal::NoAccount(provider).reason().to_owned());

            for pick in [None, Some(&grok.identity)] {
                assert_eq!(
                    picked(&codex, pick).await,
                    [none(Provider::Claude), none(Provider::Codex)],
                    "{pick:?}"
                );
            }
            assert_eq!(codex.rig.records(), [grok]);
        }
    }

    struct Codex {
        rig: Rig,
    }

    impl Codex {
        fn new() -> Self {
            let rig = Rig::new(Some("http://gateway"));
            let script = rig.root.path().join("codex");
            std::fs::write(
                &script,
                "#!/bin/sh\n\
                     here=$(dirname \"$0\")\n\
                     echo \"$* $CODEX_HOME\" >> \"$here/codex-asked\"\n\
                     until [ -s \"$CODEX_HOME/exit\" ]; do sleep 0.02; done\n\
                     exit \"$(cat \"$CODEX_HOME/exit\")\"\n",
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            rig.login
                .set_codex(vec![script.to_string_lossy().into_owned()]);
            Self { rig }
        }

        fn account(&self, label: &str, status: AccountStatus, exit: i32) -> AccountRecord {
            let record = AccountRecord {
                provider: Provider::Codex,
                identity: IdentityKey::new("chatgpt", label),
                ..self.rig.account(label, status)
            };
            self.exits(&record, exit);
            self.rig.write(&record);
            record
        }

        fn exits(&self, record: &AccountRecord, exit: i32) {
            std::fs::write(Path::new(&record.directory).join("exit"), exit.to_string()).unwrap();
        }

        fn asked(&self) -> Vec<String> {
            std::fs::read_to_string(self.rig.root.path().join("codex-asked"))
                .map(|text| text.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        }

        fn status(&self, record: &AccountRecord) -> AccountStatus {
            self.rig.record(record.id).status
        }

        fn set(&self, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
            let mut store = self.rig.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(held.accounts.providers.entry(Provider::Codex).or_default());
            store.apply_settings(held).unwrap();
        }

        async fn resumed(&self, record: &AccountRecord) -> Result<String, &'static str> {
            let account = SessionAccount {
                identity: record.identity.clone(),
                directory: record.directory.clone(),
                past_gateway: false,
            };
            let resumed = self.rig.login.resume_codex(&account).await;
            resumed.map(|bound| bound.account.directory).map_err(reason)
        }

        async fn chosen(&self, record: &AccountRecord) -> Result<String, &'static str> {
            let pick = Some(&record.identity);
            let chosen = self.rig.login.choose_codex(pick, false).await;
            chosen.map(|bound| bound.account.directory).map_err(reason)
        }
    }

    fn reason(error: SessionError) -> &'static str {
        match error {
            SessionError::Account { reason, .. } => reason,
            other => panic!("not an account refusal: {other}"),
        }
    }

    const CASES: [(AccountStatus, i32, AccountStatus); 8] = [
        (AccountStatus::SignedOut, 0, AccountStatus::Ready),
        (AccountStatus::Ready, 1, AccountStatus::SignedOut),
        (AccountStatus::Ready, 3, AccountStatus::Ready),
        (AccountStatus::SignedOut, 3, AccountStatus::SignedOut),
        (AccountStatus::Failed, 0, AccountStatus::Failed),
        (AccountStatus::Failed, 1, AccountStatus::Failed),
        (AccountStatus::AtLimit, 0, AccountStatus::AtLimit),
        (AccountStatus::AtLimit, 1, AccountStatus::AtLimit),
    ];

    #[tokio::test]
    async fn the_round_a_resume_and_a_start_each_write_what_the_exit_code_says() {
        for (before, exit, after) in CASES {
            for at in ["round", "resume", "start"] {
                let codex = Codex::new();
                let record = codex.account("Work", before, exit);

                match at {
                    "round" => codex.rig.login.round().await,
                    "resume" => drop(codex.resumed(&record).await),
                    _ => drop(codex.chosen(&record).await),
                }

                assert_eq!(
                    codex.status(&record),
                    after,
                    "{at}: {before:?}, exit {exit}"
                );
                assert_eq!(
                    codex.asked(),
                    [format!("login status {}", record.directory)],
                    "{at}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_resume_answers_from_the_check() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        let there = record.directory.clone();
        assert_eq!(codex.resumed(&record).await, Ok(there));

        codex.exits(&record, 1);
        assert_eq!(
            codex.resumed(&record).await,
            Err(Refusal::SignedOut.reason())
        );

        codex.exits(&record, 3);
        assert_eq!(codex.resumed(&record).await, Err(Refusal::Failed.reason()));
    }

    #[tokio::test]
    async fn a_start_answers_from_the_check_and_binds_the_accounts_folder() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        let there = record.directory.clone();
        assert_eq!(codex.chosen(&record).await, Ok(there));

        codex.exits(&record, 1);
        assert_eq!(
            codex.chosen(&record).await,
            Err(Refusal::SignedOut.reason())
        );

        codex.exits(&record, 3);
        assert_eq!(codex.chosen(&record).await, Err(Refusal::Failed.reason()));
    }

    #[tokio::test]
    async fn an_account_disabled_while_it_is_checked_does_not_start() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        let exit = Path::new(&record.directory).join("exit");
        std::fs::remove_file(&exit).unwrap();

        let (chosen, ()) = tokio::join!(codex.chosen(&record), async {
            while codex.asked().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            codex.set(|held| {
                held.disabled.insert(record.identity.clone());
            });
            codex.exits(&record, 0);
        });

        assert_eq!(chosen, Err(Refusal::SignedOut.reason()));
    }

    #[tokio::test]
    async fn a_start_binds_the_account_it_picks_and_not_the_first_in_the_order() {
        let codex = Codex::new();
        let first = codex.account("First", AccountStatus::Ready, 0);
        let picked = codex.account("Picked", AccountStatus::Ready, 0);
        codex.set(|held| {
            held.order = vec![first.identity.clone(), picked.identity.clone()];
        });

        assert_eq!(codex.chosen(&picked).await, Ok(picked.directory.clone()));
        assert_eq!(
            codex.asked(),
            [format!("login status {}", picked.directory)]
        );
    }

    #[tokio::test]
    async fn an_account_signed_in_again_elsewhere_while_it_is_checked_does_not_start() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        let exit = Path::new(&record.directory).join("exit");
        std::fs::remove_file(&exit).unwrap();

        let (chosen, ()) = tokio::join!(codex.chosen(&record), async {
            while codex.asked().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            codex.rig.write(&AccountRecord {
                removed: true,
                ..record.clone()
            });
            let again = codex.account("Work", AccountStatus::Ready, 0);
            assert_ne!(again.id, record.id);
            codex.exits(&record, 0);
        });

        assert_eq!(chosen, Err(Refusal::SignedOut.reason()));
    }

    #[tokio::test]
    async fn a_disabled_or_removed_account_is_refused_unchecked() {
        for (removed, refusal) in [(false, Refusal::Disabled), (true, Refusal::Removed)] {
            let codex = Codex::new();
            let record = codex.account("Work", AccountStatus::Ready, 0);
            codex.set(|held| {
                let bars = if removed {
                    &mut held.removed
                } else {
                    &mut held.disabled
                };
                bars.insert(record.identity.clone());
            });

            assert_eq!(codex.resumed(&record).await, Err(refusal.reason()));
            assert_eq!(
                codex.chosen(&record).await,
                Err(Refusal::NoAccount(Provider::Codex).reason())
            );
            assert!(codex.asked().is_empty());
        }
    }

    #[tokio::test]
    async fn a_folder_that_is_gone_is_refused_unchecked() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        std::fs::remove_dir_all(&record.directory).unwrap();

        assert_eq!(codex.resumed(&record).await, Err(Refusal::Gone.reason()));
        assert!(codex.asked().is_empty());
    }

    #[tokio::test]
    async fn an_account_that_is_not_a_subscription_is_never_checked() {
        for kind in [
            AccountKind::ApiKey,
            AccountKind::Endpoint,
            AccountKind::Unknown,
        ] {
            let codex = Codex::new();
            let record = AccountRecord {
                kind,
                ..codex.account("Work", AccountStatus::Ready, 1)
            };
            codex.rig.write(&record);

            codex.rig.login.round().await;
            let _ = codex.resumed(&record).await;
            let _ = codex.chosen(&record).await;

            assert_eq!(codex.status(&record), AccountStatus::Ready);
            assert!(codex.asked().is_empty());
        }
    }

    #[tokio::test]
    async fn an_account_removed_during_a_check_keeps_its_removal_and_its_status() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 1);
        let exit = Path::new(&record.directory).join("exit");
        std::fs::remove_file(&exit).unwrap();
        let removed = AccountRecord {
            removed: true,
            ..record.clone()
        };

        tokio::join!(codex.rig.login.round(), async {
            while codex.asked().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            codex.rig.write(&removed);
            codex.exits(&record, 1);
        });

        assert_eq!(codex.rig.record(record.id), removed);
    }

    #[tokio::test]
    async fn a_removed_label_marks_the_codex_record_alone_and_keeps_its_folder() {
        let codex = Codex::new();
        let record = codex.account("Work", AccountStatus::Ready, 0);
        let other = codex.account("Home", AccountStatus::Ready, 0);
        let claude = AccountRecord {
            identity: record.identity.clone(),
            ..codex.rig.account("Work", AccountStatus::Ready)
        };
        codex.rig.write(&claude);
        codex.set(|held| {
            held.removed.insert(record.identity.clone());
        });

        codex.rig.login.removals().await;

        assert!(codex.rig.record(record.id).removed);
        assert!(!codex.rig.record(other.id).removed);
        assert!(!codex.rig.record(claude.id).removed);
        assert!(Path::new(&record.directory).join("exit").exists());
    }
}

mod accounts_by_key {
    use foundry_proto::factory::AccountKind;

    use super::*;

    const KINDS: [AccountKind; 2] = [AccountKind::ApiKey, AccountKind::Endpoint];
    const BY_TOKEN: &str = r#"{"loggedIn":true,"authMethod":"oauth_token"}"#;
    const DEFAULT_ASKED: [&str; 2] = ["start default", "end default"];
    const TURN_FAILED: &str = "Team key has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.";

    fn held_key(rig: &Rig, kind: AccountKind, status: AccountStatus) -> AccountRecord {
        let record = rig.account("Team key", status);
        let record = AccountRecord {
            kind,
            identity: IdentityKey::new("key", &record.id.to_string()),
            ..record
        };
        rig.write(&record);
        record
    }

    fn signed_in_here(rig: &Rig, email: &str) -> AccountRecord {
        let record = rig.account(email, AccountStatus::Ready);
        rig.answer(Path::new(&record.directory), Some(&signed_in(email)));
        rig.write(&record);
        record
    }

    fn settled(rig: &Rig, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
        let mut store = rig.store.lock().unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        change(held.accounts.providers.entry(Provider::Claude).or_default());
        store.apply_settings(held).unwrap();
    }

    fn on(record: &AccountRecord) -> SessionAccount {
        SessionAccount {
            identity: record.identity.clone(),
            directory: record.directory.clone(),
            past_gateway: false,
        }
    }

    fn bound_to(record: &AccountRecord) -> Option<Bound> {
        Some(Bound {
            account: on(record),
            config_dir: Some(PathBuf::from(&record.directory)),
        })
    }

    fn refusal(error: SessionError) -> (&'static str, String) {
        match error {
            SessionError::Account { reason, said } => (reason, said),
            other => panic!("not an account refusal: {other}"),
        }
    }

    async fn refused(rig: &Rig, pick: Option<&IdentityKey>) -> (&'static str, String) {
        refusal(rig.login.choose(pick, false).await.unwrap_err())
    }

    #[tokio::test]
    async fn a_machine_whose_only_account_is_the_key_starts_on_it_with_no_check_of_the_key() {
        for kind in KINDS {
            let rig = Rig::new(None);
            let key = held_key(&rig, kind, AccountStatus::Ready);
            let before = rig.version();

            let got = rig.login.choose(None, false).await.unwrap();

            assert_eq!(got, bound_to(&key), "{kind:?}");
            assert_eq!(rig.asked(), DEFAULT_ASKED, "{kind:?}");
            assert_eq!(rig.version(), before, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_default_login_with_no_record_is_found_and_used_before_the_key() {
        for kind in KINDS {
            for status in [
                AccountStatus::Ready,
                AccountStatus::Failed,
                AccountStatus::AtLimit,
            ] {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, status);
                rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

                let got = rig.login.choose(None, false).await.unwrap().unwrap();

                assert_eq!(got.account.identity, identity("d@example.com"));
                assert_eq!(got.config_dir, None);
                assert_eq!(rig.record(key.id), key);
                assert_eq!(rig.records().len(), 2);
            }
        }
    }

    #[tokio::test]
    async fn a_default_login_found_disabled_or_removed_leaves_the_key_to_start() {
        for removed in [false, true] {
            let rig = Rig::new(None);
            let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
            rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
            settled(&rig, |held| {
                if removed {
                    held.removed.insert(identity("d@example.com"));
                } else {
                    held.disabled.insert(identity("d@example.com"));
                }
            });

            let got = rig.login.choose(None, false).await.unwrap();

            assert_eq!(got, bound_to(&key), "removed {removed}");
        }
    }

    #[tokio::test]
    async fn a_default_login_with_no_identity_starts_there_and_not_on_the_key() {
        let rig = Rig::new(None);
        held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        rig.answer(&rig.default_location(), Some(BY_TOKEN));

        assert_eq!(rig.login.choose(None, false).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_default_login_check_that_did_not_run_is_refused_and_the_key_is_not_used() {
        let rig = Rig::new(None);
        held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        rig.answer(&rig.default_location(), Some("not json"));

        let (reason, said) = refused(&rig, None).await;

        assert_eq!(reason, "no_account");
        assert_eq!(said, "No Claude account is signed in on this machine.");
        assert_eq!(rig.asked(), DEFAULT_ASKED);
    }

    #[tokio::test]
    async fn a_default_login_whose_record_cannot_be_written_is_refused_and_the_key_is_not_used() {
        let rig = Rig::new(None);
        held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
        rig.store
            .lock()
            .unwrap()
            .fail(crate::store::Op::ApplyFactory, 1);

        assert_eq!(refused(&rig, None).await.0, "no_account");
    }

    #[tokio::test]
    async fn a_sign_in_held_here_is_used_before_the_key_and_the_default_login_is_not_asked() {
        let rig = Rig::new(None);
        held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        let sign_in = signed_in_here(&rig, "z@example.com");

        let got = rig.login.choose(None, false).await.unwrap();

        assert_eq!(got, bound_to(&sign_in));
        assert!(!rig.asked().contains(&DEFAULT_ASKED[0].to_owned()));
    }

    #[tokio::test]
    async fn a_save_of_the_order_that_puts_the_key_first_starts_on_it_and_asks_for_no_login() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        signed_in_here(&rig, "a@example.com");
        rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
        settled(&rig, |held| {
            held.order = vec![key.identity.clone(), identity("a@example.com")];
        });

        let got = rig.login.choose(None, false).await.unwrap();

        assert_eq!(got, bound_to(&key));
        assert_eq!(rig.asked(), Vec::<String>::new());
    }

    #[derive(Clone, Copy, Debug)]
    enum Arrival {
        KeyFirst,
        LoginFirst,
        KeyAfterAStart,
    }

    const ARRIVALS: [Arrival; 3] = [
        Arrival::KeyFirst,
        Arrival::LoginFirst,
        Arrival::KeyAfterAStart,
    ];

    async fn starts_at_its_default_login(rig: &Rig, email: &str) {
        let got = rig.login.choose(None, false).await.unwrap().unwrap();
        assert_eq!(got.account.identity, identity(email));
        assert_eq!(got.config_dir, None);
    }

    fn peers_records(rig: &Rig, records: Vec<AccountRecord>) {
        let peer = MachineId::random();
        let mut store = rig.store.lock().unwrap();
        for (version, record) in (1..).zip(records) {
            store
                .apply_factory(
                    &foundry_proto::factory::FactoryRecord {
                        owner: peer,
                        version,
                        body: FactoryBody::Account(AccountRecord {
                            id: AccountId::random(),
                            owner: peer,
                            ..record
                        }),
                    },
                    peer,
                )
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_key_beside_each_machines_own_login_starts_nothing_until_the_order_puts_it_first() {
        for (kind, arrival) in KINDS.into_iter().flat_map(|k| ARRIVALS.map(|a| (k, a))) {
            let rig = Rig::new(None);
            rig.answer(&rig.default_location(), Some(&signed_in("b@example.com")));
            let shared = IdentityKey::new("key", "shared");
            let arrives = || {
                let key = AccountRecord {
                    kind,
                    identity: shared.clone(),
                    ..rig.account("Team key", AccountStatus::Ready)
                };
                rig.write(&key);
                peers_records(
                    &rig,
                    vec![
                        key.clone(),
                        rig.account("a@example.com", AccountStatus::Ready),
                    ],
                );
                key
            };
            let key = match arrival {
                Arrival::KeyFirst => {
                    let key = arrives();
                    rig.login.round().await;
                    key
                }
                Arrival::LoginFirst => {
                    rig.login.round().await;
                    arrives()
                }
                Arrival::KeyAfterAStart => {
                    starts_at_its_default_login(&rig, "b@example.com").await;
                    arrives()
                }
            };

            starts_at_its_default_login(&rig, "b@example.com").await;

            settled(&rig, |held| held.order = vec![shared.clone()]);
            assert_eq!(
                rig.login.choose(None, false).await.unwrap(),
                bound_to(&key),
                "{kind:?} {arrival:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_start_just_after_the_gateway_is_cleared_uses_the_login_and_not_the_key() {
        use crate::secrets::{GATEWAY_URL, MemorySecrets};

        let rig = Rig::new(None);
        let secrets = Arc::new(MemorySecrets::default());
        rig.login.set_secrets(secrets.clone());
        secrets
            .set(GATEWAY_URL, "http://stored.test/gateway")
            .unwrap();
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));
        rig.login.round().await;
        assert_eq!(rig.asked(), Vec::<String>::new());
        assert_eq!(rig.records(), vec![key]);

        secrets.set(GATEWAY_URL, "").unwrap();

        starts_at_its_default_login(&rig, "d@example.com").await;
    }

    #[tokio::test]
    async fn a_subscription_whose_check_did_not_run_is_account_failed_and_try_again_starts_none() {
        let rig = Rig::new(None);
        held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        let sign_in = signed_in_here(&rig, "a@example.com");
        rig.answer(Path::new(&sign_in.directory), Some("not json"));

        for try_again in [false, true] {
            let error = rig.login.choose(None, try_again).await.unwrap_err();
            assert_eq!(
                refusal(error),
                (
                    "account_failed",
                    "a@example.com could not be checked on this machine; see the daemon log."
                        .to_owned()
                ),
                "try_again {try_again}"
            );
        }
    }

    #[tokio::test]
    async fn a_sign_in_at_its_limit_refuses_the_start_and_the_key_beside_it_is_not_used() {
        for kind in KINDS {
            let rig = Rig::new(None);
            let key = held_key(&rig, kind, AccountStatus::Ready);
            let sign_in = signed_in_here(&rig, "a@example.com");
            let at_limit = AccountRecord {
                status: AccountStatus::AtLimit,
                ..sign_in
            };
            rig.write(&at_limit);

            let (reason, said) = refused(&rig, None).await;

            assert_eq!(reason, "account_at_limit", "{kind:?}");
            assert_eq!(
                said,
                "a@example.com hit its usage limit on this machine. Try again, or pick another account."
            );
            assert_eq!(rig.record(at_limit.id), at_limit);
            assert_eq!(rig.record(key.id), key);
        }
    }

    #[tokio::test]
    async fn a_sign_in_found_logged_out_refuses_the_start_and_the_key_beside_it_is_not_used() {
        for kind in KINDS {
            let rig = Rig::new(None);
            let key = held_key(&rig, kind, AccountStatus::Ready);
            let sign_in = signed_in_here(&rig, "a@example.com");
            rig.answer(Path::new(&sign_in.directory), None);

            assert_eq!(
                refused(&rig, None).await.0,
                "account_signed_out",
                "{kind:?}"
            );
            assert_eq!(rig.record(sign_in.id).status, AccountStatus::SignedOut);
            assert_eq!(
                refused(&rig, None).await.0,
                "account_signed_out",
                "{kind:?}"
            );
            assert_eq!(rig.record(key.id), key);
        }
    }

    #[tokio::test]
    async fn the_folder_of_every_kind_of_account_held_here_is_closed_to_a_factory_session() {
        let rig = Rig::new(None);
        let mut held: Vec<PathBuf> = [
            AccountKind::Subscription,
            AccountKind::ApiKey,
            AccountKind::Endpoint,
            AccountKind::Unknown,
        ]
        .map(|kind| PathBuf::from(held_key(&rig, kind, AccountStatus::Ready).directory))
        .into();
        held.push(rig.default_location());
        held.sort();
        let removed = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        rig.write(&AccountRecord {
            removed: true,
            ..removed
        });

        let mut closed = rig.login.config_dirs().await.unwrap();

        closed.sort();
        assert_eq!(closed, held);
    }

    #[tokio::test]
    async fn a_picked_key_starts_past_the_sign_ins_and_asks_for_no_login() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::Endpoint, AccountStatus::Ready);
        signed_in_here(&rig, "a@example.com");

        let got = rig.login.choose(Some(&key.identity), false).await.unwrap();

        assert_eq!(got, bound_to(&key));
        assert_eq!(rig.asked(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_key_of_a_kind_this_build_does_not_know_starts_nothing() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::Unknown, AccountStatus::Ready);

        assert_eq!(refused(&rig, None).await.0, "no_account");
        assert_eq!(refused(&rig, Some(&key.identity)).await.0, "no_account");
    }

    #[tokio::test]
    async fn a_failed_key_is_refused_with_try_again_and_one_try_leaves_it_failed() {
        for kind in KINDS {
            let rig = Rig::new(None);
            let key = held_key(&rig, kind, AccountStatus::Failed);
            let refusal = ("account_turn_failed", TURN_FAILED.to_owned());

            assert_eq!(refused(&rig, None).await, refusal, "{kind:?}");
            assert_eq!(refused(&rig, Some(&key.identity)).await, refusal);
            assert_eq!(
                rig.login.choose(Some(&key.identity), true).await.unwrap(),
                bound_to(&key)
            );
            assert_eq!(rig.record(key.id), key);
            assert_eq!(refused(&rig, None).await, refusal);
        }
    }

    #[tokio::test]
    async fn a_failed_key_first_in_the_order_holds_the_start_and_does_not_move_it() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Failed);
        signed_in_here(&rig, "a@example.com");
        settled(&rig, |held| held.order = vec![key.identity.clone()]);

        assert_eq!(refused(&rig, None).await.0, "account_turn_failed");
        assert_eq!(rig.asked(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_key_the_vendor_refused_is_ready_again_after_try_again_completes_a_turn() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        let by = AtLimit {
            session: SessionId::random(),
            name: "build".into(),
        };
        let spent = on(&key);
        let turn = |end| rig.login.turn_ended(Provider::Claude, &spent, end, &by);

        turn(TurnEnd::Refused).await.unwrap();
        assert_eq!(rig.record(key.id).status, AccountStatus::Failed);
        assert_eq!(refused(&rig, None).await.0, "account_turn_failed");
        assert_eq!(rig.login.choose(None, true).await.unwrap(), bound_to(&key));

        turn(TurnEnd::Completed).await.unwrap();
        assert_eq!(rig.record(key.id), key);
        assert_eq!(rig.login.choose(None, false).await.unwrap(), bound_to(&key));
    }

    #[tokio::test]
    async fn a_rate_limited_key_is_at_limit_until_try_again_completes_a_turn() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        let by = AtLimit {
            session: SessionId::random(),
            name: "build".into(),
        };
        let spent = on(&key);
        let turn = |end| rig.login.turn_ended(Provider::Claude, &spent, end, &by);

        turn(TurnEnd::RateLimited).await.unwrap();
        assert_eq!(rig.record(key.id).at_limit, Some(by.clone()));
        let (reason, said) = refused(&rig, None).await;
        assert_eq!(reason, "account_at_limit");
        assert_eq!(
            said,
            "Team key hit its usage limit on this machine. Try again, or pick another account."
        );
        assert_eq!(rig.login.choose(None, true).await.unwrap(), bound_to(&key));
        assert_eq!(rig.record(key.id).status, AccountStatus::AtLimit);

        turn(TurnEnd::Completed).await.unwrap();
        assert_eq!(rig.record(key.id), key);
    }

    #[tokio::test]
    async fn a_turn_on_a_claude_key_leaves_a_codex_account_of_its_identity_alone() {
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);
        let codex = AccountRecord {
            id: AccountId::random(),
            provider: Provider::Codex,
            ..key.clone()
        };
        rig.write(&codex);
        let by = AtLimit {
            session: SessionId::random(),
            name: "build".into(),
        };

        rig.login
            .turn_ended(Provider::Claude, &on(&key), TurnEnd::Refused, &by)
            .await
            .unwrap();

        assert_eq!(rig.record(key.id).status, AccountStatus::Failed);
        assert_eq!(rig.record(codex.id), codex);
    }

    #[tokio::test]
    async fn a_turn_on_a_codex_key_leaves_a_claude_account_of_its_identity_alone() {
        let rig = Rig::new(None);
        let claude = held_key(&rig, AccountKind::ApiKey, AccountStatus::AtLimit);
        let codex = AccountRecord {
            id: AccountId::random(),
            provider: Provider::Codex,
            status: AccountStatus::Failed,
            ..claude.clone()
        };
        rig.write(&codex);
        let by = AtLimit {
            session: SessionId::random(),
            name: "build".into(),
        };

        rig.login
            .turn_ended(Provider::Codex, &on(&codex), TurnEnd::Completed, &by)
            .await
            .unwrap();

        assert_eq!(rig.record(codex.id).status, AccountStatus::Ready);
        assert_eq!(rig.record(claude.id), claude);
    }

    #[tokio::test]
    async fn a_resume_on_a_key_goes_on_whatever_its_status_with_no_check() {
        for kind in KINDS {
            for status in [
                AccountStatus::Ready,
                AccountStatus::Failed,
                AccountStatus::AtLimit,
            ] {
                let rig = Rig::new(None);
                let key = held_key(&rig, kind, status);

                let got = rig.login.resume(&on(&key)).await.unwrap();

                assert_eq!(got, Some(PathBuf::from(&key.directory)), "{status:?}");
                assert_eq!(rig.asked(), Vec::<String>::new());
                assert_eq!(rig.record(key.id), key);
            }
        }
    }

    #[tokio::test]
    async fn a_resume_on_a_key_that_is_disabled_removed_gone_or_another_is_refused_by_its_name() {
        let resumed = async |rig: &Rig, account: &SessionAccount| {
            refusal(rig.login.resume(account).await.unwrap_err())
        };
        let rig = Rig::new(None);
        let key = held_key(&rig, AccountKind::ApiKey, AccountStatus::Ready);

        let another = SessionAccount {
            identity: IdentityKey::new("key", "another"),
            ..on(&key)
        };
        assert_eq!(resumed(&rig, &another).await.0, "account_changed");

        settled(&rig, |held| {
            held.disabled.insert(key.identity.clone());
        });
        let (reason, said) = resumed(&rig, &on(&key)).await;
        assert_eq!(reason, "account_disabled");
        assert!(said.starts_with("Team key is disabled in "), "{said}");
        settled(&rig, |held| held.disabled.clear());

        std::fs::remove_dir_all(&key.directory).unwrap();
        assert_eq!(resumed(&rig, &on(&key)).await.0, "account_gone");
        std::fs::create_dir_all(&key.directory).unwrap();

        rig.write(&AccountRecord {
            removed: true,
            ..key.clone()
        });
        assert_eq!(resumed(&rig, &on(&key)).await.0, "account_removed");
        assert_eq!(rig.asked(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_round_checks_a_sign_in_and_never_a_key_and_leaves_each_key_as_it_was() {
        let rig = Rig::new(None);
        let keys: Vec<AccountRecord> = KINDS
            .into_iter()
            .flat_map(|kind| {
                [
                    AccountStatus::Ready,
                    AccountStatus::Failed,
                    AccountStatus::AtLimit,
                ]
                .map(|status| held_key(&rig, kind, status))
            })
            .collect();
        let sign_in = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&sign_in);

        rig.login.round().await;

        assert_eq!(rig.record(sign_in.id).status, AccountStatus::SignedOut);
        for key in keys {
            assert_eq!(rig.record(key.id), key);
            assert!(!rig.asked().iter().any(|line| line.contains(&key.directory)));
        }
    }
}

mod choosing_at_start {
    use super::*;

    fn refusal(error: SessionError) -> (&'static str, String) {
        match error {
            SessionError::Account { reason, said } => (reason, said),
            other => panic!("not an account refusal: {other}"),
        }
    }

    fn ordered(rig: &Rig, emails: &[&str]) {
        let mut store = rig.store.lock().unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        held.accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .order = emails.iter().map(|email| identity(email)).collect();
        store.apply_settings(held).unwrap();
    }

    #[tokio::test]
    async fn a_ready_account_starts_in_its_directory_after_a_check_there_alone() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&record.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&record);

        let got = rig
            .login
            .choose(None, false)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, Some(PathBuf::from(&record.directory)));
        assert_eq!(
            rig.asked(),
            [
                format!("start {}", record.directory),
                format!("end {}", record.directory)
            ]
        );
    }

    #[tokio::test]
    async fn the_default_login_starts_with_no_directory_and_is_listed_first_time() {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

        let got = rig
            .login
            .choose(None, false)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, None);
        let records = rig.records();
        assert_eq!(records.len(), 1);
        assert!(records[0].default_login);
        assert_eq!(records[0].status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn a_default_login_by_token_with_no_identity_starts_there_with_no_directory() {
        let rig = Rig::new(None);
        rig.answer(
            &rig.default_location(),
            Some(r#"{"loggedIn":true,"authMethod":"oauth_token"}"#),
        );

        let got = rig
            .login
            .choose(None, false)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, None);
        assert!(rig.records().is_empty(), "{:?}", rig.records());
    }

    #[tokio::test]
    async fn a_pick_on_a_machine_signed_in_by_token_alone_is_refused_as_no_account() {
        let rig = Rig::new(None);
        rig.answer(
            &rig.default_location(),
            Some(r#"{"loggedIn":true,"authMethod":"oauth_token"}"#),
        );

        let (reason, _) = refusal(
            rig.login
                .choose(Some(&identity("a@example.com")), false)
                .await
                .unwrap_err(),
        );

        assert_eq!(reason, "no_account");
    }

    #[tokio::test]
    async fn no_account_and_no_default_login_is_refused_as_no_account() {
        let rig = Rig::new(None);

        let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

        assert_eq!(reason, "no_account");
        assert_eq!(said, "No Claude account is signed in on this machine.");
    }

    #[tokio::test]
    async fn a_ready_record_whose_check_says_logged_out_is_refused_and_marked_signed_out() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.write(&record);

        let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

        assert_eq!(reason, "account_signed_out");
        assert_eq!(
            said,
            "a@example.com is signed out on this machine. Sign in again from Settings › AI accounts, or pick another account."
        );
        assert_eq!(rig.record(record.id).status, AccountStatus::SignedOut);
    }

    #[tokio::test]
    async fn a_directory_now_holding_another_identity_is_refused_as_signed_out() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&record.directory),
            Some(&signed_in("b@example.com")),
        );
        rig.write(&record);

        let (reason, _) = refusal(rig.login.choose(None, false).await.unwrap_err());

        assert_eq!(reason, "account_signed_out");
    }

    #[tokio::test]
    async fn an_unreadable_check_is_refused_as_failed_and_keeps_the_status() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::Ready);
        rig.answer(Path::new(&record.directory), Some("not json"));
        rig.write(&record);
        let before = rig.version();

        let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

        assert_eq!(reason, "account_failed");
        assert_eq!(
            said,
            "a@example.com could not be checked on this machine; see the daemon log."
        );
        assert_eq!(rig.record(record.id).status, AccountStatus::Ready);
        assert_eq!(rig.version(), before);
    }

    #[tokio::test]
    async fn a_signed_out_record_whose_check_now_says_signed_in_starts_and_is_ready() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::SignedOut);
        rig.answer(
            Path::new(&record.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&record);

        let got = rig
            .login
            .choose(None, false)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, Some(PathBuf::from(&record.directory)));
        assert_eq!(rig.record(record.id).status, AccountStatus::Ready);
    }

    #[tokio::test]
    async fn the_first_at_limit_and_the_second_ready_is_refused_and_never_checks_the_second() {
        let rig = Rig::new(None);
        let first = rig.account("a@example.com", AccountStatus::AtLimit);
        let second = rig.account("b@example.com", AccountStatus::Ready);
        for (record, email) in [(&first, "a@example.com"), (&second, "b@example.com")] {
            rig.answer(Path::new(&record.directory), Some(&signed_in(email)));
            rig.write(record);
        }
        ordered(&rig, &["a@example.com", "b@example.com"]);

        let (reason, said) = refusal(rig.login.choose(None, false).await.unwrap_err());

        assert_eq!(reason, "account_at_limit");
        assert_eq!(
            said,
            "a@example.com hit its usage limit on this machine. Try again, or pick another account."
        );
        assert!(
            rig.asked()
                .iter()
                .all(|line| !line.contains(&second.directory)),
            "{:?}",
            rig.asked()
        );
    }

    #[tokio::test]
    async fn try_again_starts_one_session_at_limit_and_leaves_it_at_limit() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::AtLimit);
        rig.answer(
            Path::new(&record.directory),
            Some(&signed_in("a@example.com")),
        );
        rig.write(&record);

        let got = rig
            .login
            .choose(None, true)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, Some(PathBuf::from(&record.directory)));
        assert_eq!(rig.record(record.id).status, AccountStatus::AtLimit);
        let again = rig.login.choose(None, false).await.unwrap_err();
        assert_eq!(refusal(again).0, "account_at_limit");
    }

    #[tokio::test]
    async fn try_again_on_a_directory_that_is_logged_out_is_still_refused() {
        let rig = Rig::new(None);
        let record = rig.account("a@example.com", AccountStatus::AtLimit);
        rig.write(&record);

        let (reason, _) = refusal(rig.login.choose(None, true).await.unwrap_err());

        assert_eq!(reason, "account_signed_out");
    }

    #[tokio::test]
    async fn a_pick_starts_on_the_picked_identity_past_an_earlier_one() {
        let rig = Rig::new(None);
        let first = rig.account("a@example.com", AccountStatus::SignedOut);
        let second = rig.account("b@example.com", AccountStatus::Ready);
        rig.answer(
            Path::new(&second.directory),
            Some(&signed_in("b@example.com")),
        );
        rig.write(&first);
        rig.write(&second);
        ordered(&rig, &["a@example.com", "b@example.com"]);

        let got = rig
            .login
            .choose(Some(&identity("b@example.com")), false)
            .await
            .unwrap()
            .and_then(|bound| bound.config_dir);

        assert_eq!(got, Some(PathBuf::from(&second.directory)));
    }

    #[tokio::test]
    async fn a_pick_held_nowhere_here_is_refused_as_no_account_without_listing_the_default() {
        let rig = Rig::new(None);
        rig.answer(&rig.default_location(), Some(&signed_in("d@example.com")));

        let (reason, _) = refusal(
            rig.login
                .choose(Some(&identity("b@example.com")), false)
                .await
                .unwrap_err(),
        );

        assert_eq!(reason, "no_account");
    }
}
