use super::*;
use crate::coordinator::codex_behind;
use crate::secrets::{Edit as Change, MemorySecrets};
use crate::store::Op;
use foundry_proto::settings::Machine;
use std::sync::atomic::{AtomicUsize, Ordering};

const MARKER: &str = "sk-marker-7f3a9c51d2e84b06";
const PROXY: &str = "https://proxy-marker.test/v1";

#[derive(Default)]
struct Flaky {
    held: MemorySecrets,
    sets: AtomicUsize,
    removes: AtomicUsize,
    unnamed: AtomicUsize,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

fn spend(left: &AtomicUsize) -> Result<(), SecretsError> {
    left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .map_or(Ok(()), |_| Err(SecretsError::NotMoved))
}

impl Secrets for Flaky {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        self.held.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        if name.starts_with(PROVIDER_URL_PREFIX) {
            spend(&self.sets)?;
        }
        self.held.set(name, value)?;
        if let Some(gate) = lock(&self.gate).take() {
            gate.recv().unwrap();
        }
        Ok(())
    }

    fn update(&self, name: &str, edit: Change<'_>) -> Result<(), SecretsError> {
        self.held.update(name, edit)
    }

    fn remove(&self, name: &str) -> Result<Option<String>, SecretsError> {
        spend(&self.removes)?;
        self.held.remove(name)
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        spend(&self.unnamed)?;
        self.held.names()
    }
}

struct Fixture {
    data: tempfile::TempDir,
    me: MachineId,
    peer: MachineId,
    store: Arc<Mutex<Store>>,
    secrets: Arc<Flaky>,
    keys: Arc<Keys>,
}

fn machine(id: MachineId, name: &str) -> Machine {
    Machine {
        id,
        name: name.to_owned(),
        address: "100.64.0.1".to_owned(),
        key: Default::default(),
    }
}

impl Fixture {
    fn speaking(peer_speaks: Option<u16>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let (me, peer) = (MachineId::random(), MachineId::random());
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines = vec![machine(me, "studio"), machine(peer, "laptop")];
        store.apply_settings(settings).unwrap();
        if let Some(protocol) = peer_speaks {
            store.note_factory_link(peer, protocol).unwrap();
        }
        let store = Arc::new(Mutex::new(store));
        let secrets = Arc::new(Flaky::default());
        let keys = Arc::new(Keys::new(
            me,
            data.path(),
            store.clone(),
            secrets.clone(),
            codex_behind,
        ));
        Self {
            data,
            me,
            peer,
            store,
            secrets,
            keys,
        }
    }

    fn new() -> Self {
        Self::speaking(Some(AGENT_PROVIDERS_SINCE))
    }

    fn settings(&self, change: impl FnOnce(&mut SharedSettings)) {
        let mut store = lock(&self.store);
        let mut held = store.settings().unwrap();
        held.seq += 1;
        change(&mut held);
        store.apply_settings(held).unwrap();
    }

    fn removed(&self, provider: Provider, identity: &IdentityKey) {
        self.settings(|held| {
            held.accounts
                .providers
                .entry(provider)
                .or_default()
                .removed
                .insert(identity.clone());
        });
    }

    fn records(&self) -> Vec<AccountRecord> {
        lock(&self.store).accounts().unwrap()
    }

    fn mark_removed(&self, record: &AccountRecord) {
        let gone = AccountRecord {
            removed: true,
            ..record.clone()
        };
        lock(&self.store)
            .write_own_factory(self.me, FactoryBody::Account(gone))
            .unwrap();
    }

    fn names(&self) -> Vec<String> {
        self.secrets.held.names().unwrap()
    }

    fn folders(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.data.path().join("accounts"))
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default()
    }

    fn holds_nothing(&self) {
        assert_eq!(self.names(), Vec::<String>::new());
        assert_eq!(self.records(), vec![]);
        assert_eq!(self.folders(), Vec::<PathBuf>::new());
    }

    fn write_row(&self, id: AccountId, record: &str) {
        let conn = rusqlite::Connection::open(self.data.path().join("foundry.db")).unwrap();
        let changed = conn
            .execute(
                "UPDATE factory_records SET record = ?1 WHERE kind = 'account' AND id = ?2",
                rusqlite::params![record, id.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    async fn tidied(&self) {
        self.keys.clone().after(async {}).await;
    }
}

fn who(id: &str) -> IdentityKey {
    IdentityKey::new("key", id)
}

fn claude(id: &str) -> NewKey {
    NewKey {
        provider: Provider::Claude,
        identity: who(id),
        label: "Work key".to_owned(),
        key: Hidden::new(MARKER.to_owned()),
        url: None,
    }
}

fn endpoint(id: &str) -> NewKey {
    NewKey {
        provider: Provider::Codex,
        url: Some(Hidden::new(PROXY.to_owned())),
        ..claude(id)
    }
}

#[tokio::test]
async fn a_claude_key_is_stored_with_its_folder_and_a_failed_record() {
    use std::os::unix::fs::PermissionsExt as _;
    let on = Fixture::new();
    let added = on.keys.clone().add(claude("a")).await.unwrap();
    assert_eq!(on.records(), vec![added.clone()]);
    assert_eq!(added.kind, AccountKind::ApiKey);
    assert_eq!(added.provider, Provider::Claude);
    assert_eq!(added.identity.as_str(), "key/a");
    assert_eq!(added.email, "Work key");
    assert_eq!(added.status, AccountStatus::Failed);
    assert_eq!(added.owner, on.me);
    assert!(!added.default_login);
    let folder = on.data.path().join("accounts").join(added.id.to_string());
    assert_eq!(added.directory, folder.display().to_string());
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    assert_eq!(on.names(), vec![format!("provider-key:{}", added.id)]);
    assert_eq!(
        on.secrets.get(&key_name(added.id)).unwrap().as_deref(),
        Some(MARKER)
    );
}

#[tokio::test]
async fn a_codex_key_and_an_endpoint_are_ready_and_keep_the_credential_store_in_a_file() {
    let on = Fixture::new();
    let mut key = endpoint("a");
    key.url = None;
    let key = on.keys.clone().add(key).await.unwrap();
    assert_eq!(
        (key.kind, key.status),
        (AccountKind::ApiKey, AccountStatus::Ready)
    );
    let held = on.keys.clone().add(endpoint("b")).await.unwrap();
    assert_eq!(
        (held.kind, held.status),
        (AccountKind::Endpoint, AccountStatus::Ready)
    );
    assert_eq!(
        on.secrets.get(&url_name(held.id)).unwrap().as_deref(),
        Some(PROXY)
    );
    assert_eq!(on.names().len(), 3);
    for record in [&key, &held] {
        let folder = Path::new(&record.directory);
        assert_eq!(
            std::fs::read_to_string(folder.join("config.toml")).unwrap(),
            "cli_auth_credentials_store = \"file\"\n"
        );
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn no_key_and_no_url_is_in_a_record_or_a_debug_line() {
    let on = Fixture::new();
    let new = endpoint("a");
    let shown = format!("{new:?}");
    assert!(shown.contains("<redacted>"), "{shown}");
    let record = on.keys.clone().add(new).await.unwrap();
    let wire = serde_json::to_string(&record).unwrap();
    for text in [shown, wire, format!("{record:?}")] {
        assert!(
            !text.contains(MARKER) && !text.contains("proxy-marker"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_machine_too_old_or_not_heard_from_refuses_the_add_and_leaves_nothing() {
    for (speaks, says) in [
        (
            Some(AGENT_PROVIDERS_SINCE - 1),
            "laptop runs an older Foundry, which cannot run Codex. Update it, or remove it from \
             the fleet, then try again.",
        ),
        (
            None,
            "Foundry cannot tell yet whether laptop can run Codex. Bring it online, or remove it \
             from the fleet, then try again.",
        ),
    ] {
        let on = Fixture::speaking(speaks);
        let refused = on.keys.clone().add(claude("a")).await.unwrap_err();
        assert!(matches!(refused, KeyError::Behind(_)));
        assert_eq!(refused.to_string(), says);
        on.holds_nothing();
    }
}

#[tokio::test]
async fn an_identity_this_machine_holds_is_refused_and_its_key_kept() {
    let on = Fixture::new();
    let first = on.keys.clone().add(claude("a")).await.unwrap();
    let mut second = claude("a");
    second.label = "Other".to_owned();
    second.key = Hidden::new("sk-other".to_owned());
    let refused = on.keys.clone().add(second).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Work key is already on studio. Remove it to use another key."
    );
    assert_eq!(
        on.secrets.get(&key_name(first.id)).unwrap().as_deref(),
        Some(MARKER)
    );
    assert_eq!(on.names().len(), 1);
    assert_eq!(on.folders().len(), 1);
    assert_eq!(on.records(), vec![first]);
}

#[tokio::test]
async fn another_machine_holding_the_identity_does_not_refuse_it() {
    let on = Fixture::new();
    let mut other = on.keys.clone().add(claude("a")).await.unwrap();
    other.owner = on.peer;
    let elsewhere = Fixture::new();
    lock(&elsewhere.store)
        .write_own_factory(on.peer, FactoryBody::Account(other))
        .unwrap();
    elsewhere.keys.clone().add(claude("a")).await.unwrap();
    assert_eq!(elsewhere.records().len(), 2);
}

#[tokio::test]
async fn a_removed_identity_is_refused_for_either_provider() {
    for provider in [Provider::Claude, Provider::Codex] {
        let on = Fixture::new();
        on.removed(provider, &who("a"));
        let refused = on.keys.clone().add(claude("a")).await.unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Work key was removed. Add the key as a new account."
        );
        on.holds_nothing();
    }
}

#[tokio::test]
async fn a_removed_row_refuses_its_identity() {
    let on = Fixture::new();
    let first = on.keys.clone().add(claude("a")).await.unwrap();
    on.mark_removed(&first);
    let refused = on.keys.clone().add(claude("a")).await.unwrap_err();
    assert!(matches!(refused, KeyError::Removed(_)));
}

#[tokio::test]
async fn an_add_that_fails_leaves_no_folder_secret_or_record() {
    let on = Fixture::new();
    on.secrets.sets.store(1, Ordering::SeqCst);
    let failed = on.keys.clone().add(endpoint("a")).await.unwrap_err();
    assert!(matches!(failed, KeyError::Secrets(_)));
    on.holds_nothing();

    lock(&on.store).fail(Op::ApplyFactory, 1);
    let failed = on.keys.clone().add(endpoint("a")).await.unwrap_err();
    assert!(matches!(failed, KeyError::Store(_)));
    on.holds_nothing();

    on.keys.clone().add(endpoint("a")).await.unwrap();
}

#[tokio::test]
async fn an_add_that_fails_on_one_machine_leaves_the_others_key_and_both_settings_as_they_were() {
    let (kept, failing) = (Fixture::new(), Fixture::new());
    let settings = |on: &Fixture| lock(&on.store).settings().unwrap();
    let first = kept.keys.clone().add(endpoint("a")).await.unwrap();
    let before = (settings(&kept), settings(&failing));
    lock(&failing.store).fail(Op::ApplyFactory, 1);

    let failed = failing.keys.clone().add(endpoint("a")).await.unwrap_err();

    assert!(matches!(failed, KeyError::Store(_)));
    failing.holds_nothing();
    kept.tidied().await;
    assert_eq!(kept.records(), vec![first.clone()]);
    for (name, value) in [(key_name(first.id), MARKER), (url_name(first.id), PROXY)] {
        assert_eq!(kept.secrets.get(&name).unwrap().as_deref(), Some(value));
    }
    assert!(Path::new(&first.directory).join("config.toml").exists());
    assert_eq!((settings(&kept), settings(&failing)), before);

    let again = failing.keys.clone().add(endpoint("a")).await.unwrap();
    assert_eq!(again.identity, first.identity);
}

#[tokio::test]
async fn an_endpoint_is_disabled_and_removed_as_a_key_is_and_its_url_is_in_no_record() {
    let on = Fixture::new();
    let held = on.keys.clone().add(endpoint("a")).await.unwrap();
    let both = vec![key_name(held.id), url_name(held.id)];
    on.settings(|settings| {
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .disabled
            .insert(held.identity.clone());
    });
    on.tidied().await;
    assert_eq!(
        on.names(),
        both,
        "a disabled endpoint keeps its key and URL"
    );

    on.removed(Provider::Codex, &held.identity);
    on.mark_removed(&held);
    on.tidied().await;

    assert_eq!(on.names(), Vec::<String>::new());
    let refused = on.keys.clone().add(endpoint("a")).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Work key was removed. Add the key as a new account."
    );
    let settings = lock(&on.store).settings().unwrap();
    let kept = serde_json::to_string(&(on.records(), settings)).unwrap();
    assert!(kept.contains(held.identity.as_str()), "{kept}");
    for text in [MARKER, "proxy-marker"] {
        assert!(!kept.contains(text), "{kept}");
    }
}

#[tokio::test]
async fn an_add_leaves_the_order_and_the_settings_alone() {
    let on = Fixture::new();
    let before = lock(&on.store).settings().unwrap();
    let added = on.keys.clone().add(claude("a")).await.unwrap();
    assert_eq!(lock(&on.store).settings().unwrap(), before);
    assert!(!Path::new(&added.directory).join(ADDING).exists());
}

#[tokio::test]
async fn a_stored_key_with_no_live_record_is_deleted_and_every_other_secret_kept() {
    let on = Fixture::new();
    let live = on.keys.clone().add(endpoint("a")).await.unwrap();
    let gone = on.keys.clone().add(endpoint("b")).await.unwrap();
    on.mark_removed(&gone);
    let mut theirs = live.clone();
    theirs.owner = on.peer;
    theirs.id = AccountId::random();
    lock(&on.store)
        .write_own_factory(on.peer, FactoryBody::Account(theirs.clone()))
        .unwrap();
    let orphan = AccountId::random();
    for name in [
        key_name(orphan),
        url_name(orphan),
        key_name(theirs.id),
        "provider-key:not-an-id".to_owned(),
        "gateway".to_owned(),
    ] {
        on.secrets.held.set(&name, "x").unwrap();
    }
    on.tidied().await;
    let mut kept = vec![key_name(live.id), url_name(live.id), "gateway".to_owned()];
    kept.sort();
    assert_eq!(on.names(), kept);
}

#[tokio::test]
async fn a_crash_between_the_key_and_the_record_is_cleaned_at_start_and_the_key_added_again() {
    let on = Fixture::new();
    let id = AccountId::random();
    let folder = on.data.path().join("accounts").join(id.to_string());
    key_folder(&folder, Provider::Codex).unwrap();
    on.secrets.held.set(&key_name(id), MARKER).unwrap();
    on.secrets.held.set(&url_name(id), PROXY).unwrap();

    sweep(&on.data.path().join("accounts"), &on.store);
    on.tidied().await;
    on.holds_nothing();
    on.keys.clone().add(endpoint("a")).await.unwrap();
}

#[tokio::test]
async fn a_delete_that_fails_is_tried_again() {
    let on = Fixture::new();
    let gone = on.keys.clone().add(claude("a")).await.unwrap();
    on.mark_removed(&gone);
    on.secrets.removes.store(1, Ordering::SeqCst);
    on.tidied().await;
    assert_eq!(on.names(), vec![key_name(gone.id)]);
    on.tidied().await;
    assert_eq!(on.names(), Vec::<String>::new());
}

#[tokio::test]
async fn names_that_cannot_be_read_delete_nothing() {
    let on = Fixture::new();
    on.keys.clone().add(claude("a")).await.unwrap();
    on.secrets.unnamed.store(1, Ordering::SeqCst);
    on.tidied().await;
    assert_eq!(on.names().len(), 1);
}

#[tokio::test]
async fn a_record_this_build_cannot_read_keeps_its_key_and_url_until_it_reads_as_removed() {
    let on = Fixture::new();
    let kept = on.keys.clone().add(endpoint("a")).await.unwrap();
    let orphan = AccountId::random();
    on.secrets.held.set(&key_name(orphan), "x").unwrap();
    on.write_row(kept.id, r#"{"from":"a later build"}"#);
    assert_eq!(on.records(), vec![]);

    on.tidied().await;
    assert_eq!(on.names(), vec![key_name(kept.id), url_name(kept.id)]);

    on.mark_removed(&kept);
    on.tidied().await;
    assert_eq!(on.names(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_adds_of_one_identity_at_the_same_time_store_one_key() {
    let on = Fixture::new();
    let (open, gate) = std::sync::mpsc::channel();
    *lock(&on.secrets.gate) = Some(gate);
    let first = tokio::spawn(on.keys.clone().add(claude("a")));
    while on.names().is_empty() {
        tokio::task::yield_now().await;
    }
    let mut second = tokio::spawn(on.keys.clone().add(claude("a")));
    let early = tokio::time::timeout(Duration::from_millis(200), &mut second).await;
    assert!(early.is_err(), "the second add ran during the first");
    open.send(()).unwrap();
    let added = first.await.unwrap().unwrap();
    let refused = second.await.unwrap().unwrap_err();
    assert!(matches!(refused, KeyError::Held { .. }), "{refused}");
    assert_eq!(on.names(), vec![key_name(added.id)]);
    assert_eq!(on.folders().len(), 1);
    assert_eq!(on.records(), vec![added]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_between_the_key_and_the_record_waits_and_the_new_key_stays() {
    let on = Fixture::new();
    let (open, gate) = std::sync::mpsc::channel();
    *lock(&on.secrets.gate) = Some(gate);
    let adding = tokio::spawn(on.keys.clone().add(claude("a")));
    while on.names().is_empty() {
        tokio::task::yield_now().await;
    }
    let mut removal = Box::pin(on.tidied());
    let early = tokio::time::timeout(Duration::from_millis(200), &mut removal).await;
    assert!(early.is_err(), "the removal ran during the add");
    open.send(()).unwrap();
    let added = adding.await.unwrap().unwrap();
    removal.await;
    assert_eq!(on.names(), vec![key_name(added.id)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_add_whose_request_is_dropped_still_ends_whole() {
    let on = Fixture::new();
    let (open, gate) = std::sync::mpsc::channel();
    *lock(&on.secrets.gate) = Some(gate);
    let adding = tokio::spawn(on.keys.clone().add(claude("a")));
    while on.names().is_empty() {
        tokio::task::yield_now().await;
    }
    adding.abort();
    assert!(adding.await.unwrap_err().is_cancelled());
    open.send(()).unwrap();
    on.tidied().await;
    assert_eq!(on.names().len(), 1);
    assert_eq!(on.records().len(), 1);
}

#[test]
fn each_provider_has_its_own_removed_set_and_live_rows() {
    let on = Fixture::new();
    on.removed(Provider::Claude, &who("a"));
    on.removed(Provider::Codex, &who("b"));
    let settings = lock(&on.store).settings().unwrap();
    assert_eq!(removed_claude(&settings), BTreeSet::from([who("a")]));
    assert_eq!(
        removed_of(&settings, Provider::Codex),
        BTreeSet::from([who("b")])
    );
    let row = |owner, provider, removed| AccountRecord {
        kind: AccountKind::ApiKey,
        id: AccountId::random(),
        owner,
        provider,
        identity: who("a"),
        email: "Work key".to_owned(),
        plan: Plan::default(),
        directory: String::new(),
        default_login: false,
        status: AccountStatus::Ready,
        at_limit: None,
        removed,
    };
    let kept = kept_of(on.me, Provider::Codex);
    assert!(kept(&row(on.me, Provider::Codex, false)));
    assert!(!kept(&row(on.me, Provider::Codex, true)));
    assert!(!kept(&row(on.me, Provider::Claude, false)));
    assert!(!kept(&row(on.peer, Provider::Codex, false)));
    assert!(!live_of(on.me, Provider::Codex)(&row(
        on.me,
        Provider::Codex,
        false
    )));
    assert!(!live_here(on.me)(&row(on.me, Provider::Claude, false)));
}
