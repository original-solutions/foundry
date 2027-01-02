use std::time::{SystemTime, UNIX_EPOCH};

use foundry_proto::factory::{AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider};
use foundry_proto::ids::TerminalId;
use foundry_proto::record::SessionAccount;

use super::start_on_an_account::{Held, ORG, SCRIPT, account, chosen, held_login, seen, signed_in};
use super::*;

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

pub(super) fn bound(identity: &IdentityKey, directory: &str) -> Option<SessionAccount> {
    Some(SessionAccount {
        identity: identity.clone(),
        directory: directory.to_owned(),
        past_gateway: false,
    })
}

pub(super) fn settled(f: &Fixture, account: Option<SessionAccount>) -> SessionId {
    let transcript = f.data.path().join("conv-a.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let body = Session {
        id: SessionId::random(),
        workspace: WorkspaceId::random(),
        terminal: TerminalId::random(),
        model: "old-model".into(),
        state: SessionState::Finished,
        name: Some("kept".into()),
        since: Some(now_ms()),
        folder: Some(f.worktree.path().to_string_lossy().into_owned()),
        conversation: Some("conv-a".into()),
        transcript: Some(transcript.to_string_lossy().into_owned()),
        account,
        ..Session::fixture()
    };
    let id = body.id;
    let mut store = f.store.lock().unwrap();
    let record = Record {
        owner: f.me,
        version: store.own_next_version().unwrap(),
        deleted: false,
        body,
    };
    store.apply(&AnyRecord::Session(record), f.me).unwrap();
    id
}

pub(super) async fn resumed(f: &Fixture, old: SessionId) -> Result<Unsettled, SessionError> {
    let worktree = f.worktree.path().to_path_buf();
    f.sessions
        .unsettle(old, no_restore, |resume| async move {
            f.sessions.start_resumed(&worktree, &resume).await
        })
        .await
}

async fn no_restore(_: WorkspaceId, _: Option<String>) -> Result<Result<(), String>, SessionError> {
    panic!("nothing is restored");
}

pub(super) fn replacement(f: &Fixture, old: SessionId) -> Option<Record<Session>> {
    f.store
        .lock()
        .unwrap()
        .sessions_of(f.me)
        .unwrap()
        .into_iter()
        .find(|r| r.body.resumed_from == Some(old))
}

fn put_first(f: &Fixture, identity: &IdentityKey) {
    let mut store = f.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default()
        .order = vec![identity.clone()];
    store.apply_settings(settings).unwrap();
}

pub(super) fn asked(held: &Held) -> String {
    std::fs::read_to_string(&held.asked).unwrap_or_default()
}

#[tokio::test]
async fn a_start_on_an_account_records_its_identity_and_directory() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    assert_eq!(
        f.record(id).unwrap().body.account,
        bound(&record.identity, &record.directory)
    );
}

#[tokio::test]
async fn a_default_login_start_records_the_default_location_and_sets_no_directory() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    assert_eq!(
        f.record(id).unwrap().body.account,
        bound(
            &IdentityKey::new(ORG, "d@example.com"),
            &held.default.display().to_string()
        )
    );
    let seen = seen(&f, id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
}

#[tokio::test]
async fn a_gateway_start_records_no_account() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
    account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    assert_eq!(f.record(id).unwrap().body.account, None);
}

#[tokio::test]
async fn a_resume_runs_on_the_recorded_directory_whatever_the_order_now_picks() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let first = account(&f, "a@example.com", AccountStatus::Ready);
    let other = account(&f, "b@example.com", AccountStatus::Ready);
    put_first(&f, &other.identity);
    let old = settled(&f, bound(&first.identity, &first.directory));

    let outcome = resumed(&f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = replacement(&f, old).unwrap();
    assert_eq!(new.body.account, bound(&first.identity, &first.directory));
    let seen = seen(&f, new.body.id).await;
    assert!(
        seen.contains(&format!("CLAUDE_CONFIG_DIR={}", first.directory)),
        "{seen}"
    );
    assert!(asked(&held).contains(&first.directory));
    assert!(!asked(&held).contains(&other.directory));
}

mod on_a_key {
    use foundry_proto::factory::AccountKind;

    use super::super::start_on_an_account::key;
    use super::*;

    #[tokio::test]
    async fn a_resume_on_a_key_runs_there_whatever_its_status_and_checks_nothing() {
        for (kind, status) in [
            (AccountKind::ApiKey, AccountStatus::Ready),
            (AccountKind::ApiKey, AccountStatus::Failed),
            (AccountKind::ApiKey, AccountStatus::AtLimit),
            (AccountKind::Endpoint, AccountStatus::Failed),
        ] {
            let mut f = Fixture::new(SCRIPT).await;
            let held = held_login(&mut f, None);
            let key = key(&f, kind, status);
            let old = settled(&f, bound(&key.identity, &key.directory));

            let outcome = resumed(&f, old).await;

            assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
            let new = replacement(&f, old).unwrap();
            assert_eq!(new.body.account, bound(&key.identity, &key.directory));
            let seen = seen(&f, new.body.id).await;
            assert!(
                seen.contains(&format!("CLAUDE_CONFIG_DIR={}", key.directory)),
                "{seen}"
            );
            assert_eq!(asked(&held), "", "{kind:?} {status:?}");
            assert_eq!(stored(&f, &key), key);
        }
    }
}

mod a_seat_past_the_gateway {
    use super::*;

    #[test]
    fn a_start_or_a_resume_on_a_named_account_is_past_the_gateway_and_any_other_is_not() {
        let named = IdentityKey::new(ORG, "a@example.com");
        let resume = |past_gateway| {
            let mut account = bound(&named, "/a").unwrap();
            account.past_gateway = past_gateway;
            Resume {
                workspace: WorkspaceId::random(),
                model: "m".into(),
                from: SessionId::random(),
                name: None,
                folder: None,
                conversation: "c".into(),
                transcript: None,
                account: Some(account),
                provider: Provider::Claude,
                review: None,
                gate: None,
            }
        };

        assert!(past_the_gateway(Some(&named), None));
        assert!(past_the_gateway(None, Some(&resume(true))));
        assert!(!past_the_gateway(None, Some(&resume(false))));
        assert!(!past_the_gateway(None, None));
    }

    #[tokio::test]
    async fn a_seat_resumed_on_a_machine_with_a_gateway_stays_on_its_account() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let mut on = bound(&record.identity, &record.directory).unwrap();
        on.past_gateway = true;
        let old = settled(&f, Some(on.clone()));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let again = replacement(&f, old).unwrap().body;
        assert_eq!(again.account, Some(on));
        let seen = seen(&f, again.id).await;
        assert!(
            seen.contains(&format!("CLAUDE_CONFIG_DIR={}", record.directory)),
            "{seen}"
        );
    }
}

#[tokio::test]
async fn a_resume_on_the_default_location_sets_no_directory() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
    let identity = IdentityKey::new(ORG, "d@example.com");
    let default = held.default.display().to_string();
    let old = settled(&f, bound(&identity, &default));

    let outcome = resumed(&f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = replacement(&f, old).unwrap();
    assert_eq!(new.body.account, bound(&identity, &default));
    let seen = seen(&f, new.body.id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
}

mod skills_hub {
    use super::super::skills_hub::{args, hub_in, rules, stage_of, trusted};
    use super::*;

    fn hub_at_home(f: &Fixture) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let hub = hub_in(home.path());
        f.sessions
            .inner
            .git_home
            .set(home.path().to_path_buf())
            .unwrap();
        (home, hub)
    }

    #[tokio::test]
    async fn a_resume_on_another_account_gets_the_stage_trusted_there_and_the_hub_rules() {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, None);
        let record = account(&f, "a@example.com", AccountStatus::Ready);
        let (_home, hub) = hub_at_home(&f);
        let old = settled(&f, bound(&record.identity, &record.directory));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap().body.id;
        let args = args(&seen(&f, new).await);
        let at = args.iter().position(|a| a == "--add-dir").unwrap();
        let stage = stage_of(&f);
        assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
        assert!(trusted(
            &Path::new(&record.directory).join(".claude.json"),
            &stage
        ));
        assert!(
            rules(&f, new, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
            "{:?}",
            rules(&f, new, "deny")
        );
        assert!(rules(&f, new, "allow").contains(&format!("Read(/{}/**)", stage.display())));
    }

    #[tokio::test]
    async fn a_resume_on_the_default_account_gets_no_stage_but_keeps_the_hub_rules() {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
        let identity = IdentityKey::new(ORG, "d@example.com");
        let (_home, hub) = hub_at_home(&f);
        let old = settled(&f, bound(&identity, &held.default.display().to_string()));

        let outcome = resumed(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacement(&f, old).unwrap().body.id;
        let seen = seen(&f, new).await;
        assert!(!args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
        assert!(!trusted(&f.claude_json(), &stage_of(&f)));
        assert!(
            rules(&f, new, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
            "{:?}",
            rules(&f, new, "deny")
        );
    }
}

#[tokio::test]
async fn a_resume_whose_directory_is_gone_is_refused_naming_the_email_and_machine() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    account(&f, "b@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    std::fs::remove_dir_all(&record.directory).unwrap();

    let error = resumed(&f, old).await.unwrap_err();

    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(reason, "account_gone");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert_eq!(replacement(&f, old), None);
    assert!(!f.record(old).unwrap().deleted);
}

#[tokio::test]
async fn a_resume_whose_directory_now_holds_another_identity_is_refused_naming_the_email_and_machine()
 {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    std::fs::write(
        Path::new(&record.directory).join("status.json"),
        signed_in("b@example.com"),
    )
    .unwrap();

    let error = resumed(&f, old).await.unwrap_err();

    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(reason, "account_changed");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert!(!said.contains("b@example.com"), "{said}");
    assert_eq!(replacement(&f, old), None);
    assert!(asked(&held).contains(&record.directory));
}

#[tokio::test]
async fn a_resume_refusal_names_the_machine_by_its_listed_name() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(Machine {
            id: f.me,
            name: "studio".into(),
            address: String::new(),
            key: foundry_proto::hex::Hex::default(),
        });
        store.apply_settings(settings).unwrap();
    }
    let old = settled(&f, bound(&record.identity, &record.directory));
    std::fs::remove_dir_all(&record.directory).unwrap();

    let error = resumed(&f, old).await.unwrap_err();

    let SessionError::Account { said, .. } = error else {
        panic!("{error:?}");
    };
    assert!(said.contains(" on studio"), "{said}");
}

#[tokio::test]
async fn a_session_with_no_recorded_account_resumes_as_today() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();
    let other = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, None);

    let outcome = resumed(&f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = replacement(&f, old).unwrap();
    assert_eq!(new.body.account, None);
    let seen = seen(&f, new.body.id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    assert!(!asked(&held).contains(&other.directory));
}

pub(super) fn bar(f: &Fixture, identity: &IdentityKey, removed: bool) {
    let mut store = f.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    let held = settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default();
    if removed {
        held.removed.insert(identity.clone());
    } else {
        held.disabled.insert(identity.clone());
    }
    store.apply_settings(settings).unwrap();
}

fn stored(f: &Fixture, record: &AccountRecord) -> AccountRecord {
    f.store
        .lock()
        .unwrap()
        .accounts()
        .unwrap()
        .into_iter()
        .find(|held| held.id == record.id)
        .unwrap()
}

pub(super) async fn refused(f: &Fixture, old: SessionId) -> (&'static str, String) {
    let error = resumed(f, old).await.unwrap_err();
    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(replacement(f, old), None);
    assert!(!f.record(old).unwrap().deleted);
    (reason, said)
}

#[tokio::test]
async fn a_resume_on_a_disabled_account_is_refused_naming_the_email_and_machine() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    bar(&f, &record.identity, false);

    let (reason, said) = refused(&f, old).await;

    assert_eq!(reason, "account_disabled");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert!(!asked(&held).contains(&record.directory));
}

#[tokio::test]
async fn a_resume_on_a_removed_account_is_refused_naming_the_email_and_machine() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    bar(&f, &record.identity, true);

    let (reason, said) = refused(&f, old).await;

    assert_eq!(reason, "account_removed");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert!(!asked(&held).contains(&record.directory));
}

#[tokio::test]
async fn a_resume_whose_directory_no_live_account_holds_is_refused_as_removed() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    f.store
        .lock()
        .unwrap()
        .write_own_factory(
            f.me,
            FactoryBody::Account(AccountRecord {
                removed: true,
                ..record.clone()
            }),
        )
        .unwrap();

    let (reason, said) = refused(&f, old).await;

    assert_eq!(reason, "account_removed");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(!asked(&held).contains(&record.directory));
}

#[tokio::test]
async fn a_resume_whose_directory_is_signed_out_is_refused_and_marks_the_account_signed_out() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    std::fs::remove_file(Path::new(&record.directory).join("status.json")).unwrap();

    let (reason, said) = refused(&f, old).await;

    assert_eq!(reason, "account_signed_out");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert!(asked(&held).contains(&record.directory));
    assert_eq!(stored(&f, &record).status, AccountStatus::SignedOut);
}

#[tokio::test]
async fn a_resume_whose_check_cannot_be_read_is_refused_and_leaves_the_status_as_it_was() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));
    std::fs::write(
        Path::new(&record.directory).join("status.json"),
        r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
    )
    .unwrap();

    let (reason, said) = refused(&f, old).await;

    assert_eq!(reason, "account_failed");
    assert!(said.starts_with("a@example.com "), "{said}");
    assert!(said.contains(" on this machine"), "{said}");
    assert!(asked(&held).contains(&record.directory));
    assert_eq!(stored(&f, &record), record);
}

#[tokio::test]
async fn a_gateway_resume_of_a_session_bound_to_an_account_records_no_account() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, bound(&record.identity, &record.directory));

    let outcome = resumed(&f, old).await;

    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let new = replacement(&f, old).unwrap();
    assert_eq!(new.body.account, None);
    let seen = seen(&f, new.body.id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    assert!(!asked(&held).contains(&record.directory));
}

#[tokio::test]
async fn a_session_with_no_recorded_account_is_refused_as_today_when_logged_out() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);
    let old = settled(&f, None);

    let error = resumed(&f, old).await.unwrap_err();

    assert!(matches!(error, SessionError::Refused(_)), "{error:?}");
    assert_eq!(replacement(&f, old), None);
}
